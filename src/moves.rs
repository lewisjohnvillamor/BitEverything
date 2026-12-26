//! Which folder it is that a path leads to, so that the same folder is known
//! again under another name or in another place on its drive.
use crate::{
    eject,
    index::Snapshot,
    system::{self, Ids},
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// What a folder keeps when it is renamed or moved on its drive, and no other
/// has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    volume: u64,
    /// The system's number for it, which the index has too.
    pub id: u64,
    // When it was made, in nanoseconds. A number is given again once its
    // folder was deleted.
    made: u64,
}

/// The mark of the folder at `path`. None where the drive cannot tell one
/// folder from another for certain, as FAT, exFAT and some network drives
/// cannot. Asks the disk.
pub fn mark(path: &Path) -> Option<Mark> {
    let _pass = eject::pass(path)?;
    if !matches!(system::ids(path), Ids::Disk | Ids::Volume) {
        return None;
    }
    let id = system::stamp(path)?.id;
    let made = fs::symlink_metadata(path).ok()?.created().ok()?;
    let made = made.duration_since(UNIX_EPOCH).ok()?.as_nanos() as u64;
    let volume = system::device(path)?;
    // Nor was another put in its place meanwhile.
    let still = system::stamp(path)?.id == id;
    (still && id != 0 && made != 0).then_some(Mark { volume, id, made })
}

/// Where the index has a folder by the number of the one that was at `from`,
/// on the same drive and not in the trash. A move never leads to another
/// drive, and one that does not answer is not to be asked in vain.
pub fn alike(snapshot: &Snapshot, from: &Path, was: &Mark) -> Vec<PathBuf> {
    let mut there = numbered(snapshot, was.id);
    if !there.is_empty() {
        let drive = system::drive(from);
        there.retain(|p| p != from && !in_trash(p) && system::drive(p) == drive);
    }
    there
}

/// Which of the folders at `there`, from `alike`, is the one that was at
/// `from`, if it was renamed or moved. Asks the disk.
pub fn moved(from: &Path, was: &Mark, there: Vec<PathBuf>) -> Option<PathBuf> {
    // Not one that only cannot be reached just now.
    let gone = || match fs::symlink_metadata(from) {
        Err(e) => e.kind() == io::ErrorKind::NotFound && !eject::leaving(from),
        // The same folder, where capitals make no other name.
        Ok(_) => mark(from).as_ref() == Some(was),
    };
    let mut there = there.into_iter();
    there.find(|p| mark(p).as_ref() == Some(was) && gone())
}

// The folders with this number, one on each volume at the most.
fn numbered(snapshot: &Snapshot, id: u64) -> Vec<PathBuf> {
    let mut found = vec![];
    for shelf in &snapshot.shelves {
        let run = &snapshot.runs[shelf.run as usize];
        for i in 0..shelf.block.len() {
            if shelf.block.id(i) == id && !run.dead(shelf.start + i) {
                found.push(shelf.block.path(i));
            }
        }
    }
    found
}

/// Whether what is at `path` was deleted and waits in the trash of its drive.
fn in_trash(path: &Path) -> bool {
    let names: Vec<_> = path.iter().map(|n| n.to_string_lossy()).collect();
    let own = |n: &str| {
        let bins = [".trash", ".trashes", "$recycle.bin", "recycler"];
        let n = n.to_lowercase();
        bins.contains(&&*n) || n.starts_with(".trash-")
    };
    // Linux keeps that of the home folder in ~/.local/share/Trash.
    let home = names.windows(2).any(|n| n[0] == "Trash" && n[1] == "files");
    home || names.iter().any(|n| own(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Directory;
    use std::sync::Arc;

    fn moved(snapshot: &Snapshot, from: &Path, was: &Mark) -> Option<PathBuf> {
        super::moved(from, was, alike(snapshot, from, was))
    }

    // The folders below `top` as the index has them.
    fn index(top: &Path) -> Snapshot {
        let (mut all, mut left) = (vec![], vec![top.to_owned()]);
        while let Some(path) = left.pop() {
            let mut dir = Directory::new(Arc::from(&*path));
            dir.id = system::stamp(&path).unwrap().id;
            for item in fs::read_dir(&path).unwrap().flatten() {
                dir.push(&item.file_name().to_string_lossy(), true, 0, 1);
                left.push(item.path());
            }
            all.push(dir);
        }
        all.sort_by(|a, b| a.path.cmp(&b.path));
        Snapshot::from_dirs(all)
    }

    #[test]
    fn a_folder_is_known_by_another_name_and_a_new_one_is_not_taken_for_it() {
        let top = std::env::temp_dir().join(format!("bit-moves-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (old, deep) = (top.join("Reports"), top.join("a/b"));
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(old.join("2026")).unwrap();
        let Some(was) = mark(&old) else {
            println!("moves: folders cannot be told apart here");
            return fs::remove_dir_all(&top).unwrap();
        };
        assert_eq!(mark(&old), Some(was));
        assert_eq!(moved(&index(&top), &old, &was), None);
        // Another name in another folder, both at once.
        let new = deep.join("Papers");
        let inside = mark(&old.join("2026")).unwrap();
        fs::rename(&old, &new).unwrap();
        let now = index(&top);
        assert_eq!(moved(&now, &old, &was), Some(new.clone()));
        let year = moved(&now, &old.join("2026"), &inside);
        assert_eq!(year, Some(new.join("2026")));
        // What the index has is not believed when the disk says otherwise.
        fs::rename(&new, top.join("Else")).unwrap();
        assert_eq!(moved(&now, &old, &was), None);
        // Another folder with the old name is what the name stands for.
        fs::create_dir(&old).unwrap();
        assert_eq!(moved(&index(&top), &old, &was), None);
        fs::remove_dir(&old).unwrap();
        // Deleted, its number may go to the next folder.
        let bin = top.join(".Trash-1000/files");
        fs::create_dir_all(&bin).unwrap();
        fs::rename(top.join("Else"), bin.join("Reports")).unwrap();
        assert_eq!(moved(&index(&top), &old, &was), None);
        fs::remove_dir_all(bin.join("Reports")).unwrap();
        let mut again = false;
        for i in 0..50 {
            let next = top.join(format!("next {i}"));
            fs::create_dir(&next).unwrap();
            again |= system::stamp(&next).unwrap().id == was.id;
        }
        println!("moves: the number was given again: {again}");
        assert_eq!(moved(&index(&top), &old, &was), None);
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn the_trash_is_no_place_a_folder_moved_to() {
        for path in [
            "/home/ana/.local/share/Trash/files/Reports",
            "/media/stick/.Trash-1000/files/Reports",
            "/media/stick/.Trash/1000/files/Reports",
            "/Users/ana/.Trash/Reports",
            "/C:/$Recycle.Bin/S-1-5/$R1/2026",
        ] {
            assert!(in_trash(Path::new(path)), "{path}");
        }
        for path in ["/home/ana/Trash/Reports", "/home/ana/files", "/"] {
            assert!(!in_trash(Path::new(path)), "{path}");
        }
    }
}
