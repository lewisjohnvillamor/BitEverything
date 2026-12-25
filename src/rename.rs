//! Give a file or folder another name where it lies, and never write over
//! what already has that name.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// What is wrong with a name typed for a file, or nothing.
fn problem(name: &str, windows: bool) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("Type a name.");
    }
    if name == "." || name == ".." {
        return Some("That name is reserved.");
    }
    if name.contains(['/', '\0']) {
        return Some("A name cannot contain /.");
    }
    if windows {
        if name.contains(['<', '>', ':', '"', '\\', '|', '?', '*']) {
            return Some("A name cannot contain < > : \" / \\ | ? or *.");
        }
        if name.chars().any(|c| c < ' ') {
            return Some("A name cannot contain control characters.");
        }
        // Windows drops these at the end without a word.
        if drops_end(name) {
            return Some("A name cannot end with a dot or a space.");
        }
        // Devices, with or without an extension.
        let stem = name.split('.').next().unwrap_or_default().trim_end();
        let stem = stem.to_ascii_uppercase();
        let port = |s: &str| {
            s.strip_prefix("COM")
                .or_else(|| s.strip_prefix("LPT"))
                .is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        };
        if matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || port(&stem)
        {
            return Some("Windows keeps that name for a device.");
        }
    }
    if cfg!(target_os = "macos") && name.contains(':') {
        return Some("A name cannot contain a colon.");
    }
    let long = if windows || cfg!(target_os = "macos") {
        name.encode_utf16().count() > 255
    } else {
        name.len() > 255
    };
    long.then_some("That name is too long.")
}

/// Rename `path` to `name` in the folder it is in, and return where it is
/// then. A problem is said in words for the person.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    if let Some(problem) = problem(name, cfg!(windows)) {
        return Err(problem.into());
    }
    let to = path.with_file_name(name);
    if to == path {
        return Ok(to);
    }
    if exact(path).symlink_metadata().is_err() {
        return Err("This item has moved or been deleted.".into());
    }
    let moved = match move_new(path, &to) {
        // On a disk that does not tell upper case from lower, a.txt is in
        // the way of A.txt. It is the same file, so it may take the name.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && only_case(path, &to) => {
            fs::rename(path, &to)
        }
        done => done,
    };
    match moved {
        Ok(()) => Ok(to),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(format!("There is already an item named “{name}” here."))
        }
        Err(e) => Err(why(&e, path)),
    }
}

/// The path as Windows takes it to the letter. It drops a dot or a space at
/// the end of any other, and would find `report.txt` for `report.txt.`,
/// which the index can hold where another system wrote the disk. Such a path
/// may also be longer than 260 characters.
fn exact(path: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        let mut whole = std::ffi::OsString::from(r"\\?\");
        match parts.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(_) => whole.push(prefix.as_os_str()),
                Prefix::UNC(server, share) => {
                    whole.push(r"UNC\");
                    whole.push(server);
                    whole.push(r"\");
                    whole.push(share);
                }
                // To the letter already.
                _ => return path.into(),
            },
            _ => return path.into(),
        }
        for part in parts {
            match part {
                Component::Normal(name) => {
                    whole.push(r"\");
                    whole.push(name);
                }
                Component::RootDir => {}
                _ => return path.into(),
            }
        }
        PathBuf::from(whole).into()
    }
    #[cfg(not(windows))]
    path.into()
}

/// Whether the system's own windows and other programs find this item by its
/// path. On Windows not all do, and may take another for it. See `exact`.
pub fn reachable(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    if !cfg!(windows) {
        return true;
    }
    let mut verbatim = false;
    let kept = path.components().all(|part| match part {
        Component::Prefix(prefix) => {
            verbatim = matches!(
                prefix.kind(),
                Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
            );
            true
        }
        // Windows itself tells below which names are devices, and which are
        // not differs between its versions. Of a verbatim path it does not.
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            !drops_end(&name) && (!verbatim || problem(&name, true).is_none())
        }
        _ => true,
    });
    // It takes away a dot or spaces at the very end, and one dot of a folder,
    // but passes on a folder that ends in a space or several dots. Programs
    // may still trim that, so every part is looked at above.
    kept && std::path::absolute(path).is_ok_and(|p| p == path)
}

// Whether Windows, or a program on it, may drop the end of this name.
fn drops_end(name: &str) -> bool {
    name.ends_with(['.', ' '])
}

/// Why nothing is done with an item that is not `reachable`.
pub const UNREACHABLE: &str = "A name in its path ends in a dot or a space, or is reserved.";

/// Why a file could not be moved, in plain words where there are any.
pub fn reason(e: &io::Error) -> String {
    if cfg!(windows) && in_use(e) {
        return IN_USE.into();
    }
    match e.kind() {
        io::ErrorKind::NotFound => "It has moved or been deleted.".into(),
        io::ErrorKind::PermissionDenied => {
            "You do not have permission to change this folder.".into()
        }
        io::ErrorKind::ReadOnlyFilesystem if flatpak() => {
            "The Flatpak version can read your files but not change them.".into()
        }
        io::ErrorKind::ReadOnlyFilesystem => "This disk is read-only.".into(),
        _ => e.to_string(),
    }
}

/// The same, with the name of the program that has `path` open if one does.
/// Asking who that is can take a few seconds.
pub fn why(e: &io::Error, path: &Path) -> String {
    #[cfg(windows)]
    if in_use(e)
        && let Some(named) = crate::holders::of(path)
    {
        return named;
    }
    let _ = path;
    reason(e)
}

/// What is said when nothing is known of which program that is.
pub const IN_USE: &str = "It is open in another program. Close it there and try again.";

// What Windows says of a file another program has open, or a part of it.
fn in_use(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33))
}

fn flatpak() -> bool {
    cfg!(target_os = "linux") && biteverything::share::flatpak().is_some()
}

/// Whether `to` is `from` under another spelling and not a file of its own.
/// Two names of one file on a disk that tells case apart are listed side by
/// side, so the folder is asked and not just the file's number.
#[cfg(unix)]
fn only_case(from: &Path, to: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| p.symlink_metadata().map(|m| (m.dev(), m.ino())).ok();
    let listed = || {
        fs::read_dir(to.parent()?)
            .ok()?
            .collect::<io::Result<Vec<_>>>()
            .ok()
            .map(|all| all.iter().any(|e| Some(&*e.file_name()) == to.file_name()))
    };
    id(from).is_some() && id(from) == id(to) && listed() == Some(false)
}

/// Windows renames a file to its own name in another case by itself.
#[cfg(not(unix))]
fn only_case(_: &Path, _: &Path) -> bool {
    false
}

#[cfg(unix)]
fn look_and_move(from: &Path, to: &Path) -> io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(gone) if gone.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// Move `from` to `to` on the same disk, unless there is something at `to`.
/// The system checks and moves in one step, so nothing is written over even
/// when another program creates the same name at that moment.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    // Android has such a call since version 11, and may end an app that makes
    // it before that. Its shared storage cannot do both in one step anyway.
    #[cfg(target_os = "android")]
    {
        look_and_move(from, to)
    }
    #[cfg(all(unix, not(target_os = "android")))]
    {
        use std::{
            ffi::{CString, c_char, c_int, c_uint},
            os::unix::ffi::OsStrExt,
        };
        #[cfg(target_os = "linux")]
        unsafe extern "C" {
            // Both paths are NUL terminated. In glibc since 2.28.
            fn renameat2(
                a: c_int,
                from: *const c_char,
                b: c_int,
                to: *const c_char,
                flags: c_uint,
            ) -> c_int;
        }
        #[cfg(target_os = "macos")]
        unsafe extern "C" {
            // The same on a Mac, since 10.12.
            fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
        }
        let text = |p: &Path| CString::new(p.as_os_str().as_bytes());
        let (a, b) = (text(from)?, text(to)?);
        #[cfg(target_os = "linux")]
        // -100 is the current folder, unused by absolute paths; 1 is
        // RENAME_NOREPLACE.
        let status = unsafe { renameat2(-100, a.as_ptr(), -100, b.as_ptr(), 1) };
        #[cfg(target_os = "macos")]
        // 4 is RENAME_EXCL.
        let status = unsafe { renamex_np(a.as_ptr(), b.as_ptr(), 4) };
        if status == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // Some network and FUSE disks cannot do both in one step. There it
        // is a look and then a move.
        let unknown = matches!(
            e.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
        )
        // ENOTSUP, which a Mac says and the standard library has no word for.
        || cfg!(target_os = "macos") && e.raw_os_error() == Some(45);
        if !unknown {
            return Err(e);
        }
        look_and_move(from, to)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let text = |p: &Path| -> Vec<u16> {
            let path = exact(p);
            path.as_os_str().encode_wide().chain([0]).collect()
        };
        let (a, b) = (text(from), text(to));
        // Without a flag the call neither replaces a file nor copies one to
        // another disk. Both paths are NUL terminated.
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bit-rename-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn names(dir: &Path) -> Vec<String> {
        let mut all: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn bad_names_are_refused() {
        for name in ["", "   ", ".", "..", "a/b", "a\0b"] {
            assert!(problem(name, false).is_some(), "{name:?}");
            assert!(problem(name, true).is_some(), "{name:?}");
        }
        for name in [
            "a:b", "a?", "a\\b", "a.", "a ", "con", "NUL.txt", "Com1.log", "lpt9", "a\tb",
        ] {
            assert!(problem(name, true).is_some(), "{name:?}");
        }
        for name in [
            "a.txt",
            ".hidden",
            "résumé 2026.pdf",
            "console",
            "com10",
            "日本",
        ] {
            assert_eq!(problem(name, true), None, "{name:?}");
            assert_eq!(problem(name, false), None, "{name:?}");
        }
        assert!(problem(&"é".repeat(300), true).is_some());
        assert!(problem(&"a".repeat(256), false).is_some());
        assert!(problem(&"a".repeat(255), false).is_none());
    }

    #[test]
    fn a_rename_never_writes_over_another_file() {
        let dir = folder("over");
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        fs::create_dir(dir.join("empty")).unwrap();
        for taken in ["b.txt", "empty"] {
            assert!(rename(&a, taken).unwrap_err().contains("already"));
        }
        assert!(rename(&dir.join("empty"), "b.txt").is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "one");
        assert_eq!(fs::read_to_string(&b).unwrap(), "two");
        // The same name is no change, and a new one is taken.
        assert_eq!(rename(&a, "a.txt").unwrap(), a);
        let c = rename(&a, "c.txt").unwrap();
        assert_eq!(fs::read_to_string(&c).unwrap(), "one");
        assert_eq!(names(&dir), ["b.txt", "c.txt", "empty"]);
        assert!(rename(&a, "d.txt").unwrap_err().contains("deleted"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_change_of_case_alone_is_a_rename() {
        let dir = folder("case");
        let a = dir.join("notes.txt");
        fs::write(&a, "one").unwrap();
        let b = rename(&a, "Notes.TXT").unwrap();
        assert_eq!(names(&dir), ["Notes.TXT"]);
        // Where case counts, the other spelling can be another file.
        if !a.exists() {
            fs::write(&a, "two").unwrap();
            assert!(rename(&b, "notes.txt").is_err());
            assert_eq!(fs::read_to_string(&a).unwrap(), "two");
            assert_eq!(fs::read_to_string(&b).unwrap(), "one");
            // Or a second name of the same file, which the system would
            // call a success without doing anything.
            fs::remove_file(&a).unwrap();
            fs::hard_link(&b, &a).unwrap();
            assert!(rename(&b, "notes.txt").is_err());
            assert_eq!(names(&dir), ["Notes.TXT", "notes.txt"]);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_open_elsewhere_is_told_by_its_code() {
        assert!(
            [32, 33]
                .map(io::Error::from_raw_os_error)
                .iter()
                .all(in_use)
        );
        assert!(!in_use(&io::Error::from_raw_os_error(5)));
        assert!(!in_use(&io::ErrorKind::PermissionDenied.into()));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_open_elsewhere_is_said_to_be_so() {
        let dir = folder("open");
        let file = dir.join("budget.xlsx");
        fs::write(&file, "one").unwrap();
        let held = crate::holders::tests::Held::new(&file);
        let said = rename(&file, "b.xlsx").unwrap_err();
        assert!(said.starts_with("It is open in "), "{said}");
        assert_ne!(said, IN_USE, "the program is not named");
        // Of a folder Windows says nothing.
        let e = io::Error::from_raw_os_error(32);
        assert_eq!(why(&e, &dir), IN_USE);
        drop(held);
        rename(&file, "b.xlsx").unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    /// On a real Windows. WSL, git and network shares write such names.
    #[cfg(windows)]
    #[test]
    fn a_dot_at_the_end_never_leads_to_the_file_without() {
        let dir = folder("dot");
        let (plain, dotted) = (dir.join("report.txt"), dir.join("report.txt."));
        fs::write(&plain, "plain").unwrap();
        fs::write(exact(&dotted), "dotted").unwrap();
        assert!(reachable(&plain) && !reachable(&dotted));
        // Nor any folder on the way, whatever the ending and wherever it is.
        for end in [".", "..", "...", " ", "  ", ". ", " ."] {
            let odd = format!("a{end}");
            assert!(!reachable(&dir.join(&odd)), "{odd:?}");
            assert!(!reachable(&dir.join(&odd).join("b.txt")), "{odd:?}");
            assert!(!reachable(&dir.join(&odd).join("c").join("b.txt")));
            assert!(!reachable(&exact(&dir.join(&odd).join("b.txt"))));
        }
        for fine in [".git", "a b", "a.b", " a", "..a"] {
            assert!(reachable(&dir.join(fine).join("b.txt")), "{fine:?}");
        }
        assert!(reachable(&exact(&plain)) && !reachable(&exact(&dir.join("NUL"))));
        // Two folders a space apart, each with a file of one name. The one
        // asked for is refused and the other stays.
        let (near, spaced) = (dir.join("a"), dir.join("a "));
        for (at, text) in [(&near, "near"), (&spaced, "spaced")] {
            fs::create_dir(exact(at)).unwrap();
            fs::write(exact(&at.join("b.txt")), text).unwrap();
        }
        assert!(crate::trash::trash(&spaced.join("b.txt")).is_err());
        for (at, text) in [(&near, "near"), (&spaced, "spaced")] {
            let kept = fs::read_to_string(exact(&at.join("b.txt"))).unwrap();
            assert_eq!(kept, text);
            fs::remove_dir_all(exact(at)).unwrap();
        }
        assert!(crate::trash::trash(&dotted).is_err());
        assert_eq!(names(&dir), ["report.txt", "report.txt."]);
        let to = rename(&dotted, "second.txt").unwrap();
        assert_eq!(fs::read_to_string(to).unwrap(), "dotted");
        assert_eq!(fs::read_to_string(&plain).unwrap(), "plain");
        // Nor is a path too long for the plain call.
        let deep = dir.join("d".repeat(120)).join("e".repeat(120));
        fs::create_dir_all(exact(&deep)).unwrap();
        fs::write(exact(&deep.join("a.txt")), "deep").unwrap();
        let to = rename(&deep.join("a.txt"), "b.txt").unwrap();
        assert_eq!(fs::read_to_string(exact(&to)).unwrap(), "deep");
        fs::remove_dir_all(exact(&dir)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_renamed_and_not_what_it_points_to() {
        let dir = folder("link");
        fs::write(dir.join("real"), "one").unwrap();
        std::os::unix::fs::symlink("real", dir.join("link")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.join("broken")).unwrap();
        let to = rename(&dir.join("link"), "link2").unwrap();
        assert_eq!(fs::read_link(to).unwrap(), Path::new("real"));
        rename(&dir.join("broken"), "broken2").unwrap();
        // A link that leads nowhere still has its name.
        assert!(rename(&dir.join("real"), "broken2").is_err());
        assert_eq!(names(&dir), ["broken2", "link2", "real"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
