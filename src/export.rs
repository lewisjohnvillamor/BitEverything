//! Write every match of a search to a file, not only the part of them the
//! window has loaded.
use biteverything::{
    index::{Kind, Snapshot},
    search::{Query, Results},
};
use std::{
    fs,
    io::{self, BufWriter, Write},
    path::Path,
    sync::Arc,
};
use time::{OffsetDateTime, UtcOffset};

/// Search again without a page limit and write what is found to `file`:
/// paths alone, one a line, when it ends in .txt, and a table otherwise.
/// Returns how many were written. `shown` is what the window has of it.
pub fn export(
    file: &Path,
    asked: Query,
    snapshot: Arc<Snapshot>,
    shown: &Results,
) -> io::Result<usize> {
    let query = Query {
        limit: usize::MAX,
        ..asked.clone()
    };
    // Close matches are what the window shows when nothing has the words.
    let found = if let Some(corrected) = &shown.corrected {
        query.search_as(&corrected.shown, snapshot, || false)
    } else if shown.loose {
        query.loosely(snapshot, || false)
    } else if query.inside || query.pictures {
        // What was found inside files is what the window lists, and not what
        // looking into them once more would find by now.
        query.follow(&asked, shown, snapshot, || false)
    } else {
        query.search(snapshot, || false)
    };
    let found = found.unwrap_or_default();
    let plain = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    // A link is written through: the file it leads to gets the list, and the
    // link stays.
    let file = &*fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    // Beside the file first, so that a full disk leaves an older export as it
    // was. Where nothing can be made beside it, as in a folder a sandbox was
    // lent one file of, it is written in place.
    let mut beside = file.as_os_str().to_owned();
    beside.push(format!(".{}.part", std::process::id()));
    let beside = Path::new(&beside);
    let fill = |out: fs::File| -> io::Result<()> {
        let mut out = BufWriter::new(out);
        if plain {
            list(&found, &mut out)?;
        } else {
            table(&found, &mut out)?;
        }
        out.into_inner()?.sync_all()
    };
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    // Whoever may not read the file it replaces may not read this one.
    #[cfg(unix)]
    let older = fs::metadata(file).ok();
    #[cfg(unix)]
    if older.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    match open.open(beside) {
        Ok(out) => {
            let done = fill(out);
            #[cfg(unix)]
            if let (Ok(()), Some(older)) = (&done, older) {
                pass_on(&older, file, beside);
            }
            if let Err(e) = done.and_then(|()| fs::rename(beside, file)) {
                let _ = fs::remove_file(beside);
                return Err(e);
            }
        }
        Err(_) => fill(fs::File::create(file)?)?,
    }
    Ok(found.hits.len())
}

/// Let those read `new` who may read `old`, which it is to replace, and nobody
/// else. Until then only its owner may.
#[cfg(unix)]
fn pass_on(older: &fs::Metadata, old: &Path, new: &Path) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    let mut mode = older.mode() & 0o777;
    // Only root may give a file away, and others only to a group of theirs.
    let kept = chown(new, Some(older.uid()), Some(older.gid())).is_ok()
        || chown(new, None, Some(older.gid())).is_ok()
        || fs::metadata(new).is_ok_and(|m| m.gid() == older.gid());
    if !kept {
        mode = without_group(mode);
    }
    // With a list of its own the group's part of the mode is the most anyone
    // on that list may do, and not what the group may.
    if !pass_on_list(old, new) {
        mode &= 0o700;
    }
    // Some disks keep no rights and refuse. What is there then is no more
    // open than it was.
    let _ = fs::set_permissions(new, fs::Permissions::from_mode(mode));
}

/// The rights of a file whose group could not be kept. Those of the old group
/// are now anyone, and those of the new one were, so both get only what both
/// had.
#[cfg(unix)]
fn without_group(mode: u32) -> u32 {
    let both = mode >> 3 & mode & 0o7;
    mode & 0o700 | both << 3 | both
}

/// Copy the list of people and groups with rights of their own, and tell
/// whether `new` now has the same as `old`, be it none.
#[cfg(target_os = "linux")]
fn pass_on_list(old: &Path, new: &Path) -> bool {
    match lists::get(old) {
        // A new file may have taken one from its folder.
        Ok(None) => lists::clear(new).is_ok(),
        Ok(Some(list)) => lists::set(new, &list).is_ok(),
        Err(_) => false,
    }
}

/// Its shared storage has no such lists to look at.
#[cfg(target_os = "android")]
fn pass_on_list(_: &Path, _: &Path) -> bool {
    false
}

/// The access list of a file, as the kernel lays it out.
#[cfg(target_os = "linux")]
mod lists {
    use std::{
        ffi::{CStr, CString, c_char, c_int, c_void},
        io,
        os::unix::ffi::OsStrExt,
        path::Path,
    };
    unsafe extern "C" {
        // Paths and names are NUL terminated. The first returns how many
        // bytes it wrote to `value`, at most `size`, or -1.
        fn getxattr(
            path: *const c_char,
            name: *const c_char,
            value: *mut c_void,
            size: usize,
        ) -> isize;
        fn setxattr(
            path: *const c_char,
            name: *const c_char,
            value: *const c_void,
            size: usize,
            flags: c_int,
        ) -> c_int;
        fn removexattr(path: *const c_char, name: *const c_char) -> c_int;
    }
    const NAME: &CStr = c"system.posix_acl_access";
    const ENODATA: i32 = 61;
    const EOPNOTSUPP: i32 = 95;

    pub fn get(path: &Path) -> io::Result<Option<Vec<u8>>> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        // The most the kernel hands out.
        let mut list = vec![0_u8; 1 << 16];
        let value = list.as_mut_ptr().cast();
        let size = unsafe { getxattr(path.as_ptr(), NAME.as_ptr(), value, list.len()) };
        if size >= 0 {
            list.truncate(size as usize);
            return Ok(Some(list));
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            // There is none, or the disk does not know of any.
            Some(ENODATA | EOPNOTSUPP) => Ok(None),
            _ => Err(e),
        }
    }

    pub fn set(path: &Path, list: &[u8]) -> io::Result<()> {
        put(path, NAME, list)
    }

    pub fn put(path: &Path, name: &CStr, list: &[u8]) -> io::Result<()> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let value = list.as_ptr().cast();
        match unsafe { setxattr(path.as_ptr(), name.as_ptr(), value, list.len(), 0) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub fn clear(path: &Path) -> io::Result<()> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        if unsafe { removexattr(path.as_ptr(), NAME.as_ptr()) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(ENODATA | EOPNOTSUPP) => Ok(()),
            _ => Err(e),
        }
    }
}

/// Copy the list of people and groups with rights of their own, and tell
/// whether `new` now has the same as `old`, be it none.
#[cfg(target_os = "macos")]
fn pass_on_list(old: &Path, new: &Path) -> bool {
    use std::{
        ffi::{CString, c_char, c_int, c_void},
        os::unix::ffi::OsStrExt,
    };
    unsafe extern "C" {
        // Paths are NUL terminated. A list handed out is ours to free, and
        // null when there is none or it cannot be read.
        fn acl_get_file(path: *const c_char, kind: c_int) -> *mut c_void;
        fn acl_init(count: c_int) -> *mut c_void;
        fn acl_set_file(path: *const c_char, kind: c_int, list: *mut c_void) -> c_int;
        fn acl_free(list: *mut c_void) -> c_int;
    }
    const EXTENDED: c_int = 0x100;
    const ENOENT: i32 = 2;
    let text = |p: &Path| CString::new(p.as_os_str().as_bytes());
    let (Ok(old), Ok(new)) = (text(old), text(new)) else {
        return false;
    };
    unsafe {
        let mut list = acl_get_file(old.as_ptr(), EXTENDED);
        if list.is_null() {
            // The file is there, so this says that it has no list. The new one
            // may have taken one from its folder, which an empty one replaces.
            if io::Error::last_os_error().raw_os_error() != Some(ENOENT) {
                return false;
            }
            list = acl_init(1);
            if list.is_null() {
                return false;
            }
        }
        let done = acl_set_file(new.as_ptr(), EXTENDED, list) == 0;
        acl_free(list);
        done
    }
}

fn list(found: &Results, out: &mut impl Write) -> io::Result<()> {
    for i in 0..found.hits.len() {
        writeln!(out, "{}", found.path(i).display())?;
    }
    Ok(())
}

pub(crate) fn table(found: &Results, out: &mut impl Write) -> io::Result<()> {
    // The mark Excel needs to read the file as UTF-8.
    out.write_all("\u{feff}Name,Folder,Type,Size in bytes,Modified\r\n".as_bytes())?;
    let totals = found.snapshot.sizes.latest();
    for i in 0..found.hits.len() {
        let (folder, e) = found.row(i);
        let kind = e.kind();
        // Of a folder what it takes in all, where that is known.
        let size = match kind {
            Kind::Folder => totals.as_ref().and_then(|t| t.folder(&found.path(i))),
            _ => Some(e.size()),
        };
        let size = size.map_or_else(String::new, |bytes| bytes.to_string());
        writeln!(
            out,
            "{},{},{},{size},{}\r",
            cell(&folder.name(e)),
            cell(&folder.path().to_string_lossy()),
            match kind {
                Kind::Folder => "Folder",
                Kind::Document => "Document",
                Kind::Image => "Image",
                Kind::Video => "Video",
                Kind::Audio => "Audio",
                Kind::Archive => "Archive",
                Kind::Code => "Code",
                Kind::Other => "Other",
            },
            date(e.modified())
        )?;
    }
    Ok(())
}

/// Why nothing was written to `file`, in plain words where there are any.
pub fn reason(e: &io::Error, file: &Path) -> String {
    match e.kind() {
        // Windows can say the same of a file that is only open elsewhere.
        io::ErrorKind::PermissionDenied if cfg!(windows) && file.exists() => {
            "It may be open in another program, or you do not have permission to write there."
                .into()
        }
        io::ErrorKind::PermissionDenied => "You do not have permission to write there.".into(),
        _ => crate::rename::reason(e),
    }
}

/// Text as a cell of its own. A spreadsheet takes a cell that begins with one
/// of these signs for a formula and runs it, and anyone can name a file so.
/// An apostrophe before it makes it text.
pub(crate) fn cell(text: &str) -> String {
    let formula = text
        .trim_start_matches([' ', '\u{a0}'])
        .starts_with(['=', '+', '-', '@', '\t', '\r', '\n', '＝', '＋', '－', '＠']);
    format!(
        "\"{}{}\"",
        if formula { "'" } else { "" },
        text.replace('"', "\"\"")
    )
}

/// A date spreadsheets read, in local time. Empty when it is not known.
pub(crate) fn date(seconds: i64) -> String {
    let Some(date) = (seconds != 0)
        .then(|| OffsetDateTime::from_unix_timestamp(seconds).ok())
        .flatten()
    else {
        return String::new();
    };
    let date = date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(UtcOffset::UTC));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.year(),
        date.month() as u8,
        date.day(),
        date.hour(),
        date.minute(),
        date.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use biteverything::index::Directory;

    #[test]
    fn cells_are_text_and_never_formulas() {
        assert_eq!(cell("a, b.txt"), "\"a, b.txt\"");
        assert_eq!(cell("say \"hi\"\nnow"), "\"say \"\"hi\"\"\nnow\"");
        for name in [
            "=1+1",
            "+1",
            "-draft",
            "@sum",
            "\t=1",
            " =1",
            "＝1",
            "=cmd|' /C calc'!A0",
        ] {
            assert_eq!(cell(name), format!("\"'{name}\""));
        }
        assert_eq!(cell("a=1"), "\"a=1\"");
    }

    #[cfg(unix)]
    #[test]
    fn a_group_that_is_lost_opens_the_file_to_nobody() {
        for (had, has) in [
            (0o640, 0o600),
            (0o644, 0o644),
            (0o604, 0o600),
            (0o664, 0o644),
            (0o600, 0o600),
            (0o666, 0o666),
            (0o755, 0o755),
        ] {
            assert_eq!(without_group(had), has, "{had:o}");
        }
    }

    /// Root may give a file to any group, as the tests on Linux often run.
    /// Anyone else can only try with the groups they are in.
    #[cfg(unix)]
    #[test]
    fn a_file_written_over_keeps_its_owner_and_group() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
        let folder = std::env::temp_dir().join(format!("bit-group-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        fs::write(&file, "older").unwrap();
        let given = chown(&file, Some(4321), Some(1234)).is_ok();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        let old = fs::metadata(&file).unwrap();
        let snapshot = Arc::new(Snapshot::from_dirs(vec![]));
        export(&file, Query::default(), snapshot, &Results::default()).unwrap();
        let new = fs::metadata(&file).unwrap();
        assert_ne!((new.ino(), new.len()), (old.ino(), old.len()));
        assert_eq!(new.mode(), old.mode());
        assert_eq!((new.uid(), new.gid()), (old.uid(), old.gid()));
        assert!(!given || (new.uid(), new.gid()) == (4321, 1234));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A list as the kernel has it: version 2, then what, which rights and
    /// whose.
    #[cfg(target_os = "linux")]
    fn rights(of: [(u16, u16, u32); 5]) -> Vec<u8> {
        let mut list = 2_u32.to_le_bytes().to_vec();
        for (what, rights, whose) in of {
            list.extend(what.to_le_bytes());
            list.extend(rights.to_le_bytes());
            list.extend(whose.to_le_bytes());
        }
        list
    }

    /// Someone with a right of their own keeps it, and the group does not get
    /// what only they had.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_written_over_keeps_its_list_of_rights() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let folder = std::env::temp_dir().join(format!("bit-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let (old, new) = (folder.join("old"), folder.join("new"));
        fs::write(&old, "").unwrap();
        fs::write(&new, "").unwrap();
        // The owner writes, user 4321 reads, the group and all others do
        // nothing, and nobody listed may do more than read.
        let list = rights([
            (1, 6, u32::MAX),
            (2, 4, 4321),
            (4, 0, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ]);
        // Not every disk has such lists.
        if lists::set(&old, &list).is_ok() {
            let older = fs::metadata(&old).unwrap();
            // The mode alone would let the group read.
            assert_eq!(older.permissions().mode() & 0o777, 0o640);
            pass_on(&older, &old, &new);
            assert_eq!(lists::get(&new).unwrap().unwrap(), list);
            assert_eq!(fs::metadata(&new).unwrap().mode(), older.mode());
        } else {
            println!("Export: no lists of rights on this disk");
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A folder may give every new file in it a list. A file that had none is
    /// not opened to those on it by being written over.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_written_over_takes_no_list_from_its_folder() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let folder = std::env::temp_dir().join(format!("bit-taken-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        fs::write(&file, "older").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        // User 4321 may read whatever is made here.
        let list = rights([
            (1, 6, u32::MAX),
            (2, 4, 4321),
            (4, 4, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ]);
        let given = lists::put(&folder, c"system.posix_acl_default", &list).is_ok();
        if given {
            let other = folder.join("other");
            fs::write(&other, "").unwrap();
            assert!(lists::get(&other).unwrap().is_some());
        } else {
            println!("Export: no lists of rights on this disk, so none to take");
        }
        let snapshot = Arc::new(Snapshot::from_dirs(vec![]));
        export(&file, Query::default(), snapshot, &Results::default()).unwrap();
        assert!(lists::get(&file).unwrap().is_none());
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// The same on a Mac, and a file with a list keeps it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_written_over_keeps_its_own_list_and_takes_no_other() {
        use std::process::Command;
        let folder = std::env::temp_dir().join(format!("bit-taken-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let (plain, listed) = (folder.join("plain.txt"), folder.join("listed.txt"));
        fs::write(&plain, "older").unwrap();
        fs::write(&listed, "older").unwrap();
        let allow = |rule: &str, path: &Path| {
            let done = Command::new("chmod").args(["+a", rule]).arg(path).status();
            assert!(done.unwrap().success());
        };
        let shown = |path: &Path| {
            let out = Command::new("ls").arg("-le").arg(path).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        allow("staff allow read", &listed);
        allow("everyone allow read,file_inherit", &folder);
        let other = folder.join("other");
        fs::write(&other, "").unwrap();
        assert!(shown(&other).contains("everyone"), "{}", shown(&other));
        for file in [&plain, &listed] {
            let snapshot = Arc::new(Snapshot::from_dirs(vec![]));
            export(file, Query::default(), snapshot, &Results::default()).unwrap();
            assert!(!shown(file).contains("everyone"), "{}", shown(file));
            assert_eq!(
                shown(file).contains("staff allow read"),
                file == &listed,
                "{}",
                shown(file)
            );
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_was_found_inside_files_is_written_as_it_is_shown() {
        // Windows and macOS keep the temporary folder where no file is looked
        // into.
        let place = match cfg!(any(windows, target_os = "macos")) {
            true => Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
            false => std::env::temp_dir(),
        };
        let folder = place.join(format!("bit-export-inside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let mut dir = Directory::new(Arc::from(&*folder));
        for i in 0..30 {
            dir.push(&format!("report {i}.txt"), false, 7, i);
        }
        dir.push("other.txt", false, 7, 1);
        fs::write(folder.join("other.txt"), "a report").unwrap();
        let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
        let asked = Query {
            text: "report".into(),
            limit: 10,
            inside: true,
            ..Query::default()
        };
        let shown = asked.search(snapshot.clone(), || false).unwrap();
        assert_eq!((shown.total, shown.hits.len()), (31, 10));
        // What the window counted is written, whatever is in the file by now.
        fs::write(folder.join("other.txt"), "").unwrap();
        let file = folder.join("list.txt");
        assert_eq!(export(&file, asked, snapshot, &shown).unwrap(), 31);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.trim_end().ends_with("other.txt"), "{text}");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_was_meant_is_written_as_it_is_shown() {
        let mut dir = Directory::new(Arc::from(Path::new("/data")));
        for i in 0..5 {
            dir.push(&format!("invoice {i}.txt"), false, 1, 1);
        }
        let data = Arc::new(Snapshot::from_dirs(vec![dir]));
        let query = Query {
            text: "invocie".into(),
            limit: 2,
            ..Query::default()
        };
        let shown = query.meant(data.clone(), || false).unwrap().basis();
        assert_eq!((shown.total, shown.hits.len()), (5, 2));
        let file = std::env::temp_dir().join(format!("bit-meant-{}.txt", std::process::id()));
        assert_eq!(export(&file, query, data, &shown).unwrap(), 5);
        let written = fs::read_to_string(&file).unwrap();
        assert_eq!(written.matches("invoice").count(), 5);
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn every_match_is_written_not_only_the_page() {
        let mut dir = Directory::new(Arc::from(Path::new("/data")));
        for i in 0..5000 {
            dir.push(&format!("report {i}.pdf"), false, i, 1_700_000_000);
        }
        dir.push("=report.csv", false, 7, 0);
        dir.push("other", true, 0, 0);
        let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
        let query = Query {
            text: "report".into(),
            limit: 10,
            ..Query::default()
        };
        let folder = std::env::temp_dir().join(format!("bit-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        for name in ["a.csv", "a.TXT"] {
            let file = folder.join(name);
            fs::write(&file, "older").unwrap();
            let n = export(&file, query.clone(), snapshot.clone(), &Results::default()).unwrap();
            assert_eq!(n, 5001);
            let text = fs::read_to_string(&file).unwrap();
            assert_eq!(
                text.lines().count(),
                if name == "a.csv" { 5002 } else { 5001 }
            );
            if name == "a.csv" {
                assert!(text.contains("\r\n\"'=report.csv\",\"/data\",Document,7,\r\n"));
                assert!(text.contains("\"report 42.pdf\",\"/data\",Document,42,2023-11-1"));
            } else {
                let path = Path::new("/data").join("report 42.pdf");
                assert!(text.lines().any(|l| l == path.to_str().unwrap()));
            }
        }
        // A folder has the size of all it holds once that is added up.
        let mut top = Directory::new(Arc::from(Path::new("/")));
        top.push("data", true, 0, 0);
        let mut data = Directory::new(Arc::from(Path::new("/data")));
        data.push("one", false, 40, 0);
        data.push("two", false, 2, 0);
        let sized = Arc::new(Snapshot::from_dirs(vec![top, data]));
        let file = folder.join("a.csv");
        let folders = Query {
            text: "folder:data".into(),
            ..Query::default()
        };
        for size in ["", "42"] {
            export(&file, folders.clone(), sized.clone(), &Results::default()).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains(&format!(",Folder,{size},\r\n")), "{text}");
            sized.sizes.at(&sized);
        }
        // A file written over keeps who may read it, and a link its file.
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let link = folder.join("link.csv");
            symlink("a.csv", &link).unwrap();
            fs::write(&file, "old").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            export(&link, folders, sized, &Results::default()).unwrap();
            assert_eq!(fs::read_link(&link).unwrap(), Path::new("a.csv"));
            assert!(fs::read_to_string(&file).unwrap().contains(",Folder,"));
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            fs::remove_file(link).unwrap();
        }
        let denied = io::ErrorKind::PermissionDenied.into();
        assert_eq!(
            reason(&denied, &folder.join("new.csv")),
            "You do not have permission to write there."
        );
        // As a spreadsheet has it open.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = fs::OpenOptions::new().read(true).share_mode(1).open(&file);
            let shown = Results::default();
            let e = export(&file, query.clone(), snapshot.clone(), &shown).unwrap_err();
            let why = reason(&e, &file);
            assert!(why.contains("open in another program"), "{why}");
            drop(held.unwrap());
        }
        // Nothing else is left there.
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        assert!(
            export(
                &folder.join("no/a.csv"),
                query,
                snapshot,
                &Results::default()
            )
            .is_err()
        );
        fs::remove_dir_all(&folder).unwrap();
    }
}
