//! What a person does with files, and that none is ever lost by it.
use bite::files::{OWN, delete, place, rename, restore, thrown, tidy, trash};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let at = std::env::temp_dir().join(format!("bite-files-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(&at).unwrap();
        Self(at)
    }
    fn put(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
    fn roots(&self) -> Vec<PathBuf> {
        vec![self.0.clone()]
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

const GO: &dyn Fn() -> bool = &|| false;

#[test]
fn renames_and_never_over_another() {
    let p = Place::new();
    let (a, b) = (p.put("a.txt", "a"), p.put("b.txt", "b"));
    assert!(
        rename(&a, "b.txt", &p.roots())
            .unwrap_err()
            .contains("already")
    );
    assert!(rename(&a, "x/y", &p.roots()).is_err());
    assert!(rename(&a, " ", &p.roots()).is_err());
    assert_eq!((read(&a), read(&b)), ("a".into(), "b".into()));
    let c = rename(&a, "c.txt", &p.roots()).unwrap();
    assert_eq!((read(c), a.exists()), ("a".into(), false));
}

#[test]
fn trash_and_back() {
    let p = Place::new();
    let one = p.put("docs/note.txt", "one");
    let gone = trash(&one, &p.roots()).unwrap();
    assert!(!one.exists());
    // Another of that name, thrown away as well.
    let two = p.put("docs/note.txt", "two!");
    let gone2 = trash(&two, &p.roots()).unwrap();
    let all = thrown(&p.roots());
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|t| t.from == one && t.time > 0 && !t.folder));
    assert_eq!(all.iter().map(|t| t.size).sum::<u64>(), 7);
    // Even its folder is gone meanwhile.
    fs::remove_dir(p.0.join("docs")).unwrap();
    assert_eq!(restore(&gone, &p.roots()).unwrap(), one);
    assert_eq!(read(&one), "one");
    // The name is taken now, so the other gets its own.
    let back = restore(&gone2, &p.roots()).unwrap();
    assert_eq!(back, p.0.join("docs/note (2).txt"));
    assert_eq!((read(&one), read(back)), ("one".into(), "two!".into()));
    assert!(thrown(&p.roots()).is_empty());
    let left = fs::read_dir(p.0.join(OWN).join("trash")).unwrap();
    assert_eq!(left.count(), 0);
}

#[test]
fn a_folder_goes_whole() {
    let p = Place::new();
    p.put("trip/a/1.jpg", "123");
    p.put("trip/2.jpg", "45");
    let trip = p.0.join("trip");
    let gone = trash(&trip, &p.roots()).unwrap();
    let all = thrown(&p.roots());
    assert_eq!((all.len(), all[0].size, all[0].folder), (1, 5, true));
    restore(&gone, &p.roots()).unwrap();
    assert_eq!(read(trip.join("a/1.jpg")), "123");
    let gone = trash(&trip, &p.roots()).unwrap();
    delete(&gone, &p.roots()).unwrap();
    assert!(!trip.exists() && thrown(&p.roots()).is_empty());
}

#[test]
fn only_what_is_in_the_trash_is_deleted_for_good() {
    let p = Place::new();
    let a = p.put("a.txt", "a");
    let gone = trash(&p.put("b.txt", "b"), &p.roots()).unwrap();
    let own = gone.parent().unwrap();
    for not in [
        &*a,
        &p.0,
        own,
        own.parent().unwrap(),
        &own.join(".."),
        &own.join("../../../a.txt"),
    ] {
        assert!(delete(not, &p.roots()).is_err(), "{not:?}");
        assert!(restore(not, &p.roots()).is_err(), "{not:?}");
    }
    assert!(a.exists() && gone.exists());
}

#[test]
fn a_false_note_leads_nowhere_else() {
    let p = Place::new();
    let gone = trash(&p.put("a.txt", "a"), &p.roots()).unwrap();
    let note = gone.parent().unwrap().with_extension("json");
    for from in ["/etc/a.txt".into(), format!("{}/../a.txt", p.0.display())] {
        fs::write(&note, serde_json::to_vec(&(from, 1)).unwrap()).unwrap();
        assert!(restore(&gone, &p.roots()).is_err());
        assert!(gone.exists());
    }
    // Without a note it goes back to the top.
    fs::remove_file(note).unwrap();
    assert_eq!(restore(&gone, &p.roots()).unwrap(), p.0.join("a.txt"));
}

#[test]
fn what_the_phone_needs_stays() {
    let p = Place::new();
    p.put("Android/data/app/x", "x");
    trash(&p.put("a", "a"), &p.roots()).unwrap();
    for not in ["", "Android", "Android/data", OWN, ".BitEverything/trash"] {
        let not = match not {
            "" => p.0.clone(),
            _ => p.0.join(not),
        };
        assert!(trash(&not, &p.roots()).is_err(), "{not:?}");
        assert!(rename(&not, "x", &p.roots()).is_err(), "{not:?}");
        assert!(place(&not, &p.0, true, &p.roots(), GO).is_err(), "{not:?}");
    }
    assert!(trash(Path::new("/etc/hostname"), &p.roots()).is_err());
}

#[test]
fn copies_and_moves_beside_what_is_there() {
    let p = Place::new();
    let a = p.put("a.tar.gz", "new");
    p.put("to/a.tar.gz", "old");
    let to = p.0.join("to");
    let copy = place(&a, &to, false, &p.roots(), GO).unwrap();
    assert_eq!(copy, to.join("a.tar (2).gz"));
    let moved = place(&a, &to, true, &p.roots(), GO).unwrap();
    assert_eq!(
        (read(to.join("a.tar.gz")), read(moved)),
        ("old".into(), "new".into())
    );
    assert!(!a.exists());
    // A copy beside itself.
    let twin = place(&copy, &to, false, &p.roots(), GO).unwrap();
    assert_eq!(read(twin), "new");
    let date = |p: &Path| p.metadata().unwrap().modified().unwrap();
    let old = to.join("a.tar.gz");
    let again = place(&old, &p.0, false, &p.roots(), GO).unwrap();
    assert_eq!(date(&old), date(&again));
}

#[test]
fn folders_copy_whole_and_not_into_themselves() {
    let p = Place::new();
    p.put("v1.2/in/deep.txt", "deep");
    let (from, to) = (p.0.join("v1.2"), p.0.join("to"));
    fs::create_dir_all(to.join("v1.2")).unwrap();
    assert!(place(&from, &from.join("in"), true, &p.roots(), GO).is_err());
    assert!(place(&from, &from.join("in"), false, &p.roots(), GO).is_err());
    let copy = place(&from, &to, false, &p.roots(), GO).unwrap();
    assert_eq!(copy, to.join("v1.2 (2)"));
    assert_eq!(read(copy.join("in/deep.txt")), "deep");
    assert!(from.exists());
}

#[test]
fn a_copy_stopped_leaves_nothing() {
    let p = Place::new();
    let a = p.put("a", "a");
    fs::create_dir(p.0.join("to")).unwrap();
    let end = place(&a, &p.0.join("to"), false, &p.roots(), &|| true);
    assert_eq!(end.unwrap_err(), "Stopped.");
    assert_eq!(fs::read_dir(p.0.join("to")).unwrap().count(), 0);
    assert_eq!(
        fs::read_dir(p.0.join(OWN).join("copying")).unwrap().count(),
        0
    );
    p.put(".BitEverything/copying/1-0/half", "h");
    tidy(&p.roots());
    assert!(!p.0.join(OWN).join("copying").exists() && a.exists());
}

/// Between two disks a move is a copy first.
#[test]
fn moves_to_another_disk() {
    let far = Path::new("/dev/shm");
    let p = Place::new();
    use std::os::unix::fs::MetadataExt;
    if !far.is_dir() || far.metadata().unwrap().dev() == p.0.metadata().unwrap().dev() {
        eprintln!("only one disk here");
        return;
    }
    let far = far.join(format!("bite-far-{}", std::process::id()));
    fs::create_dir(&far).unwrap();
    let roots = vec![p.0.clone(), far.clone()];
    p.put("trip/a.txt", "a");
    let to = place(&p.0.join("trip"), &far, true, &roots, GO);
    let text = fs::read_to_string(far.join("trip/a.txt"));
    let left = thrown(&roots).len();
    fs::remove_dir_all(&far).unwrap();
    assert_eq!((to.unwrap(), text.unwrap()), (far.join("trip"), "a".into()));
    // The first one can still be had back.
    assert!(!p.0.join("trip").exists() && left == 1);
}
