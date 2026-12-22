//! Move files and folders to the system's trash. Nothing here deletes: when
//! the trash cannot take an item, it stays where it is and the reason is
//! returned.
use std::path::Path;

/// What the system calls it.
pub const TRASH: &str = if cfg!(windows) {
    "Recycle Bin"
} else if cfg!(target_os = "macos") {
    "Trash"
} else {
    "trash"
};
pub const MOVE_TO_TRASH: &str = if cfg!(windows) {
    "Move to Recycle Bin"
} else if cfg!(target_os = "macos") {
    "Move to Trash"
} else {
    "Move to trash"
};

/// Move `path` to the trash. A link goes there itself, not what it leads to.
pub fn trash(path: &Path) -> Result<(), String> {
    // The shell would take the file beside it.
    if !crate::rename::reachable(path) {
        return Err(crate::rename::UNREACHABLE.into());
    }
    if path.symlink_metadata().is_err() {
        return Err("It has moved or been deleted.".into());
    }
    system::trash(path)?;
    // Nothing is claimed that did not happen.
    if path.symlink_metadata().is_ok() {
        return Err(format!("The {TRASH} did not take it."));
    }
    Ok(())
}

/// The trash as freedesktop.org describes it, which every Linux file manager
/// reads: the item goes to a `files` folder, and a note of where it was and
/// when it left goes to an `info` folder beside that.
#[cfg(target_os = "linux")]
mod system {
    use crate::rename::{move_new, reason};
    use std::{
        fs, io,
        os::unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
        path::{Path, PathBuf},
    };
    use time::{OffsetDateTime, UtcOffset};

    unsafe extern "C" {
        // Always succeeds and touches nothing.
        fn getuid() -> u32;
    }

    pub fn trash(path: &Path) -> Result<(), String> {
        if biteverything::share::flatpak().is_some() {
            return portal(path);
        }
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(crate::platform::home()?.join(".local/share")))
            .ok_or("No home folder was found, so there is no trash.")?;
        place(path, &data.join("Trash"), unsafe { getuid() })
    }

    /// Move `path` to `home`, the trash of the home folder, or when it is on
    /// another disk to that disk's own.
    pub(super) fn place(path: &Path, home: &Path, user: u32) -> Result<(), String> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err("A whole disk cannot go to the trash.".into());
        };
        // Links on the way there are followed, the item itself is not.
        let parent = fs::canonicalize(parent).map_err(|e| reason(&e))?;
        let path = parent.join(name);
        let meta = path.symlink_metadata().map_err(|e| reason(&e))?;
        let disk = parent.metadata().map_err(|e| reason(&e))?.dev();
        if meta.is_dir() && meta.dev() != disk {
            return Err("This folder is a disk of its own, so it cannot go to the trash.".into());
        }
        // The trash may not exist yet. It will be on the disk of the nearest
        // folder above it that does.
        let near = home.ancestors().find_map(|p| fs::canonicalize(p).ok());
        let real = fs::canonicalize(home).unwrap_or_else(|_| home.to_owned());
        if path.starts_with(&real) || in_volume_trash(&path, user) {
            return Err("It is already in the trash.".into());
        }
        if real.starts_with(&path) {
            return Err("The trash is inside this folder.".into());
        }
        if near.and_then(|p| p.metadata().ok()).map(|m| m.dev()) == Some(disk) {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(home)
                .map_err(|e| format!("The trash could not be opened. {}", reason(&e)))?;
            return put(&path, home, &path).map_err(|e| failed(&e));
        }
        // The top folder of the disk the item is on.
        let top = parent
            .ancestors()
            .take_while(|p| p.metadata().is_ok_and(|m| m.dev() == disk))
            .last()
            .unwrap_or(&parent);
        let trash = volume(top, user)
            .map_err(|_| "This disk has no trash, and none could be made there.".to_owned())?;
        // Paths there are kept from the top of the disk, which may be mounted
        // elsewhere the next time.
        let from_top = path.strip_prefix(top).unwrap_or(&path);
        put(&path, &trash, from_top).map_err(|e| failed(&e))
    }

    fn failed(e: &io::Error) -> String {
        if e.kind() == io::ErrorKind::CrossesDevices {
            "This disk has no trash.".into()
        } else {
            reason(e)
        }
    }

    fn in_volume_trash(path: &Path, user: u32) -> bool {
        let own = format!(".Trash-{user}");
        path.components().any(|c| c.as_os_str() == own.as_str())
            || path
                .ancestors()
                .any(|p| p.ends_with(format!(".Trash/{user}")))
    }

    /// The trash of the disk whose top folder is `top`: a shared `.Trash`
    /// that an administrator made, or else one for this user alone.
    pub(super) fn volume(top: &Path, user: u32) -> io::Result<PathBuf> {
        let shared = top.join(".Trash");
        // The shared one counts only as a real folder with the sticky bit,
        // so that no other user can swap what is in it.
        if let Ok(meta) = shared.symlink_metadata()
            && meta.is_dir()
            && meta.permissions().mode() & 0o1000 != 0
            && let Ok(own) = private(shared.join(user.to_string()), user)
        {
            return Ok(own);
        }
        private(top.join(format!(".Trash-{user}")), user)
    }

    /// `dir`, made if need be, when it is a folder and this user's own.
    fn private(dir: PathBuf, user: u32) -> io::Result<PathBuf> {
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let meta = dir.symlink_metadata()?;
        if meta.is_dir() && meta.uid() == user {
            Ok(dir)
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    /// Move `path` into `trash`, noting `was` as where it came from.
    fn put(path: &Path, trash: &Path, was: &Path) -> io::Result<()> {
        let (files, info) = (trash.join("files"), trash.join("info"));
        for dir in [&files, &info] {
            match fs::DirBuilder::new().mode(0o700).create(dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        let now = OffsetDateTime::now_utc();
        let now = now.to_offset(UtcOffset::local_offset_at(now).unwrap_or(UtcOffset::UTC));
        let note = format!(
            "[Trash Info]\nPath={}\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}\n",
            crate::platform::escaped(was),
            now.year(),
            now.month() as u8,
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let name = path.file_name().unwrap_or_default();
        for attempt in 1_u32..1000 {
            // A plain number first. With many of one name there already, the
            // clock finds a free one sooner than counting does.
            let mark = match attempt {
                1 => String::new(),
                2..20 => format!(" {attempt}"),
                _ => format!(" {}", OffsetDateTime::now_utc().unix_timestamp_nanos()),
            };
            let name = numbered(Path::new(name), &mark);
            let mut noted = info.join(&name).into_os_string();
            noted.push(".trashinfo");
            // The note is written first and only where there is none, which
            // is how programs agree on who has a name.
            let written = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&noted)
                .and_then(|mut f| {
                    io::Write::write_all(&mut f, note.as_bytes()).inspect_err(|_| {
                        let _ = fs::remove_file(&noted);
                    })
                });
            match written {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                other => other?,
            }
            match move_new(path, &files.join(&name)) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    // Only the note just written is taken back.
                    let _ = fs::remove_file(&noted);
                    // Something without a note has the name.
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
                }
            }
        }
        Err(io::Error::other(
            "The trash has too many items of this name.",
        ))
    }

    /// `name` with `mark` before its extension, cut so that the name of its
    /// note still fits in the 255 bytes a file name can have.
    pub(super) fn numbered(name: &Path, mark: &str) -> std::ffi::OsString {
        let most = 255 - ".trashinfo".len();
        let stem = name.file_stem().unwrap_or_default().as_bytes();
        let mut end = mark.as_bytes().to_vec();
        if let Some(ext) = name.extension() {
            end.push(b'.');
            end.extend_from_slice(ext.as_bytes());
        }
        // An extension too long to be one is cut as well.
        end.truncate(most / 2);
        let mut keep = stem.len().min(most - end.len());
        // Not in the middle of a letter.
        while keep < stem.len() && keep > 0 && stem[keep] & 0xc0 == 0x80 {
            keep -= 1;
        }
        let mut all = stem[..keep].to_vec();
        all.extend(end);
        std::ffi::OsString::from_vec(all)
    }

    /// The sandbox cannot see the computer's trash, so the desktop is asked.
    /// It takes an open file, and only one this app may write to.
    fn portal(path: &Path) -> Result<(), String> {
        const O_PATH: i32 = 0o10_000_000;
        const O_NOFOLLOW: i32 = if cfg!(any(target_arch = "aarch64", target_arch = "arm")) {
            0o100_000
        } else {
            0o400_000
        };
        let meta = path.symlink_metadata().map_err(|e| reason(&e))?;
        let file = if meta.is_file() {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(O_NOFOLLOW)
                .open(path)
        } else {
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(O_PATH | O_NOFOLLOW)
                .open(path)
        };
        let file = file.map_err(|e| reason(&e))?;
        pollster::block_on(ashpd::desktop::trash::trash_file(&file))
            .map_err(|_| "The desktop's trash is not available to the Flatpak version.".to_owned())
    }
}

/// The Trash of macOS, through the call Finder's own command uses.
#[cfg(target_os = "macos")]
mod system {
    use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
    use std::{
        ffi::{CStr, CString, c_char},
        os::unix::ffi::OsStrExt,
        path::Path,
        ptr::null_mut,
    };

    pub fn trash(path: &Path) -> Result<(), String> {
        let folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
        let text =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| "The name is not valid.")?;
        // Every object is the system's or released with the pool. The path
        // is NUL terminated and outlives the call, and the text of an error
        // is copied before the pool goes.
        autoreleasepool(|_| unsafe {
            let url: *mut AnyObject = msg_send![
                class!(NSURL),
                fileURLWithFileSystemRepresentation: text.as_ptr(),
                isDirectory: folder,
                relativeToURL: null_mut::<AnyObject>()
            ];
            let manager: *mut AnyObject = msg_send![class!(NSFileManager), defaultManager];
            if url.is_null() || manager.is_null() {
                return Err("The Trash is not available.".into());
            }
            let mut error: *mut AnyObject = null_mut();
            let moved: bool = msg_send![
                manager,
                trashItemAtURL: url,
                resultingItemURL: null_mut::<*mut AnyObject>(),
                error: &mut error
            ];
            if moved {
                return Ok(());
            }
            if !error.is_null() {
                let words: *mut AnyObject = msg_send![error, localizedDescription];
                if !words.is_null() {
                    let words: *const c_char = msg_send![words, UTF8String];
                    if !words.is_null() {
                        return Err(CStr::from_ptr(words).to_string_lossy().into_owned());
                    }
                }
            }
            Err("The Trash did not take it.".into())
        })
    }
}

/// The Recycle Bin, through the shell's IFileOperation, as File Explorer
/// does. Told to delete, it may delete for good where there is no bin, such
/// as on a network drive. So each item is watched by a sink that the shell
/// asks beforehand, and that calls it off unless the item is to be recycled.
#[cfg(windows)]
mod system {
    use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
    use windows_sys::{
        Win32::{System::Com::*, UI::Shell::*},
        core::{GUID, HRESULT, PCWSTR},
    };

    const S_OK: HRESULT = 0;
    const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
    const E_ABORT: HRESULT = 0x8000_4004_u32 as i32;
    const UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
    const OPERATION: GUID = GUID::from_u128(0x947aab5f_0a5c_4c13_b4d6_4bf7836fc9f8);
    const PROGRESS_SINK: GUID = GUID::from_u128(0x04b0f1a7_9490_44bc_96e1_4296a31252e2);
    const ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);

    type This = *mut c_void;

    /// The calls of IFileOperation in the order shobjidl_core.h lists them.
    /// Those not made here only keep their places.
    #[repr(C)]
    struct OperationTable {
        _query: usize,
        _add: usize,
        release: unsafe extern "system" fn(This) -> u32,
        _advise: [usize; 2],
        set_flags: unsafe extern "system" fn(This, u32) -> HRESULT,
        _message_to_copy: [usize; 12],
        delete: unsafe extern "system" fn(This, item: This, sink: This) -> HRESULT,
        _delete_items: usize,
        _new_item: usize,
        perform: unsafe extern "system" fn(This) -> HRESULT,
        aborted: unsafe extern "system" fn(This, *mut i32) -> HRESULT,
    }

    /// The part every COM object shares.
    #[repr(C)]
    struct UnknownTable {
        _query: usize,
        _add: usize,
        release: unsafe extern "system" fn(This) -> u32,
    }

    /// A COM pointer this module owns, given back when it goes.
    struct Owned(This);
    impl Drop for Owned {
        fn drop(&mut self) {
            // The first word of a COM object points to its table of calls.
            unsafe { ((**self.0.cast::<*const UnknownTable>()).release)(self.0) };
        }
    }

    /// The calls of IFileOperationProgressSink, in order. The arguments that
    /// are not looked at are declared all the same: the shell passes them.
    #[repr(C)]
    struct SinkTable {
        query: unsafe extern "system" fn(This, *const GUID, *mut This) -> HRESULT,
        add: unsafe extern "system" fn(This) -> u32,
        release: unsafe extern "system" fn(This) -> u32,
        start: unsafe extern "system" fn(This) -> HRESULT,
        finish: unsafe extern "system" fn(This, HRESULT) -> HRESULT,
        pre_rename: unsafe extern "system" fn(This, u32, This, PCWSTR) -> HRESULT,
        post_rename: unsafe extern "system" fn(This, u32, This, PCWSTR, HRESULT, This) -> HRESULT,
        pre_move: unsafe extern "system" fn(This, u32, This, This, PCWSTR) -> HRESULT,
        post_move:
            unsafe extern "system" fn(This, u32, This, This, PCWSTR, HRESULT, This) -> HRESULT,
        pre_copy: unsafe extern "system" fn(This, u32, This, This, PCWSTR) -> HRESULT,
        post_copy:
            unsafe extern "system" fn(This, u32, This, This, PCWSTR, HRESULT, This) -> HRESULT,
        pre_delete: unsafe extern "system" fn(This, u32, This) -> HRESULT,
        post_delete: unsafe extern "system" fn(This, u32, This, HRESULT, This) -> HRESULT,
        pre_new: unsafe extern "system" fn(This, u32, This, PCWSTR) -> HRESULT,
        post_new: unsafe extern "system" fn(
            This,
            u32,
            This,
            PCWSTR,
            PCWSTR,
            u32,
            HRESULT,
            This,
        ) -> HRESULT,
        progress: unsafe extern "system" fn(This, u32, u32) -> HRESULT,
        reset: unsafe extern "system" fn(This) -> HRESULT,
        pause: unsafe extern "system" fn(This) -> HRESULT,
        resume: unsafe extern "system" fn(This) -> HRESULT,
    }

    unsafe extern "system" fn query(this: This, id: *const GUID, out: *mut This) -> HRESULT {
        // The shell passes a valid id and a place for the answer.
        let id = unsafe { &*id };
        let same = |g: &GUID| {
            (id.data1, id.data2, id.data3, id.data4) == (g.data1, g.data2, g.data3, g.data4)
        };
        let known = same(&UNKNOWN) || same(&PROGRESS_SINK);
        unsafe { *out = if known { this } else { null_mut() } };
        if known { S_OK } else { E_NOINTERFACE }
    }
    // The one sink is never freed, so there is nothing to count.
    unsafe extern "system" fn count(_: This) -> u32 {
        1
    }
    unsafe extern "system" fn pass(_: This) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn pre_delete(_: This, flags: u32, _: This) -> HRESULT {
        // Without this flag the item would be gone for good.
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE as u32 != 0 {
            S_OK
        } else {
            E_ABORT
        }
    }

    // Nothing but a pointer to constant functions, shared by every call.
    #[repr(C)]
    struct Sink(&'static SinkTable);
    static SINK: Sink = Sink(&SinkTable {
        query,
        add: count,
        release: count,
        start: pass,
        finish: {
            unsafe extern "system" fn f(_: This, _: HRESULT) -> HRESULT {
                S_OK
            }
            f
        },
        pre_rename: {
            unsafe extern "system" fn f(_: This, _: u32, _: This, _: PCWSTR) -> HRESULT {
                S_OK
            }
            f
        },
        post_rename: {
            unsafe extern "system" fn f(
                _: This,
                _: u32,
                _: This,
                _: PCWSTR,
                _: HRESULT,
                _: This,
            ) -> HRESULT {
                S_OK
            }
            f
        },
        pre_move: pre_transfer,
        post_move: post_transfer,
        pre_copy: pre_transfer,
        post_copy: post_transfer,
        pre_delete,
        post_delete: {
            unsafe extern "system" fn f(_: This, _: u32, _: This, _: HRESULT, _: This) -> HRESULT {
                S_OK
            }
            f
        },
        pre_new: {
            unsafe extern "system" fn f(_: This, _: u32, _: This, _: PCWSTR) -> HRESULT {
                S_OK
            }
            f
        },
        post_new: {
            unsafe extern "system" fn f(
                _: This,
                _: u32,
                _: This,
                _: PCWSTR,
                _: PCWSTR,
                _: u32,
                _: HRESULT,
                _: This,
            ) -> HRESULT {
                S_OK
            }
            f
        },
        progress: {
            unsafe extern "system" fn f(_: This, _: u32, _: u32) -> HRESULT {
                S_OK
            }
            f
        },
        reset: pass,
        pause: pass,
        resume: pass,
    });
    unsafe extern "system" fn pre_transfer(
        _: This,
        _: u32,
        _: This,
        _: This,
        _: PCWSTR,
    ) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn post_transfer(
        _: This,
        _: u32,
        _: This,
        _: This,
        _: PCWSTR,
        _: HRESULT,
        _: This,
    ) -> HRESULT {
        S_OK
    }

    fn ok(status: HRESULT) -> Result<(), String> {
        if status >= 0 {
            Ok(())
        } else if status == E_ABORT {
            Err("The Recycle Bin is not available for it.".into())
        } else {
            Err(crate::rename::reason(&io::Error::from_raw_os_error(status)))
        }
    }

    pub fn trash(path: &Path) -> Result<(), String> {
        // The shell reads / as a separator only at times, and wants a full
        // path that ends in NUL.
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // This runs on a thread of its own, set up for COM here and left as
        // it was found.
        let began = unsafe {
            CoInitializeEx(
                null_mut(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        };
        let done = recycle(&name);
        if began >= 0 {
            unsafe { CoUninitialize() };
        }
        done
    }

    fn recycle(name: &[u16]) -> Result<(), String> {
        // Windows itself asks before it would delete something for good, such
        // as a file larger than the bin.
        let flags = FOFX_RECYCLEONDELETE
            | FOFX_ADDUNDORECORD
            | FOFX_EARLYFAILURE
            | FOF_WANTNUKEWARNING
            | FOF_NOCONFIRMATION
            | FOF_NOERRORUI
            | FOF_SILENT;
        // Each pointer is checked before use and released by Owned, after
        // the last call made on it. The sink outlives everything.
        unsafe {
            let mut raw = null_mut();
            ok(CoCreateInstance(
                &FileOperation,
                null_mut(),
                CLSCTX_ALL,
                &OPERATION,
                &mut raw,
            ))?;
            let operation = Owned(raw);
            let calls = &**operation.0.cast::<*const OperationTable>();
            ok((calls.set_flags)(operation.0, flags))?;
            let mut raw = null_mut();
            ok(SHCreateItemFromParsingName(
                name.as_ptr(),
                null_mut(),
                &ITEM,
                &mut raw,
            ))?;
            let item = Owned(raw);
            let sink = (&raw const SINK).cast_mut().cast();
            ok((calls.delete)(operation.0, item.0, sink))?;
            ok((calls.perform)(operation.0))?;
            let mut aborted = 0;
            ok((calls.aborted)(operation.0, &mut aborted))?;
            if aborted != 0 {
                return ok(E_ABORT);
            }
        }
        Ok(())
    }

    #[test]
    fn only_what_goes_to_the_bin_may_go() {
        let sink = (&raw const SINK).cast_mut().cast();
        unsafe {
            assert_eq!(pre_delete(sink, 0x80, null_mut()), S_OK);
            assert_eq!(pre_delete(sink, 0, null_mut()), E_ABORT);
            let mut out = null_mut();
            assert_eq!(query(sink, &PROGRESS_SINK, &mut out), S_OK);
            assert_eq!(out, sink);
            assert_eq!(query(sink, &ITEM, &mut out), E_NOINTERFACE);
            assert!(out.is_null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bit-trash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // On a Mac the temporary folder is reached through a link.
        if cfg!(windows) {
            dir
        } else {
            fs::canonicalize(dir).unwrap()
        }
    }

    #[test]
    fn a_vanished_file_is_reported() {
        let dir = folder("gone");
        assert!(trash(&dir.join("never")).unwrap_err().contains("deleted"));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The bin itself, on a real Windows. A file and a full folder go to it
    /// and are still there, or nothing happens to them.
    #[cfg(windows)]
    #[test]
    fn the_recycle_bin_keeps_what_it_takes() {
        let dir = folder("bin");
        let tag = format!("bit{}", std::process::id());
        let file = dir.join(format!("a file.{tag}"));
        fs::write(&file, "keep me").unwrap();
        let full = dir.join(format!("full.{tag}d"));
        fs::create_dir(&full).unwrap();
        fs::write(full.join("inside.txt"), "me too").unwrap();
        // $Recycle.Bin on the same drive holds a folder for each user, and
        // items there keep their extension.
        let root = dir.ancestors().last().unwrap().to_owned();
        let find = |ext: &str| -> Option<PathBuf> {
            fs::read_dir(root.join("$Recycle.Bin"))
                .ok()?
                .flatten()
                .filter_map(|user| fs::read_dir(user.path()).ok())
                .flat_map(|items| items.flatten())
                .map(|item| item.path())
                .find(|p| {
                    p.extension().is_some_and(|e| e == ext)
                        && p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("$R"))
                })
        };
        match trash(&file) {
            Ok(()) => {
                assert!(!file.exists());
                let kept = find(&tag).expect("the file is in the bin");
                assert_eq!(fs::read_to_string(&kept).unwrap(), "keep me");
                trash(&full).unwrap();
                assert!(!full.exists());
                let kept = find(&format!("{tag}d")).expect("the folder is in the bin");
                assert_eq!(
                    fs::read_to_string(kept.join("inside.txt")).unwrap(),
                    "me too"
                );
                println!("Recycle Bin: took a file and a folder");
            }
            Err(e) => {
                println!("Recycle Bin: not available here, {e}");
                assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The same on a Mac, whose Trash keeps the name.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_trash_keeps_what_it_takes() {
        let dir = folder("mac");
        let name = format!("bit trash test {}.txt", std::process::id());
        // The temporary folder has a trash of its own at times, so a file in
        // the home folder it is.
        let home = crate::platform::home().unwrap();
        let file = home.join(&name);
        fs::write(&file, "keep me").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        // The link goes, or stays, without what it points to.
        println!("Trash: link {:?}", trash(&link));
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
        match trash(&file) {
            Ok(()) => {
                assert!(!file.exists());
                let kept = home.join(".Trash").join(&name);
                println!("Trash: kept there, {}", kept.exists());
                let _ = fs::remove_file(kept);
            }
            Err(e) => {
                println!("Trash: not available here, {e}");
                assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
                fs::remove_file(&file).unwrap();
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::{
            super::system::{numbered, place, volume},
            *,
        };
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        fn user(dir: &Path) -> u32 {
            dir.metadata().unwrap().uid()
        }
        fn names(dir: &Path) -> Vec<String> {
            let mut all: Vec<_> = fs::read_dir(dir)
                .map(|d| {
                    d.map(|e| e.unwrap().file_name().into_string().unwrap())
                        .collect()
                })
                .unwrap_or_default();
            all.sort();
            all
        }

        #[test]
        fn a_file_goes_to_the_trash_with_a_note() {
            let dir = folder("note");
            let bin = dir.join("data/Trash");
            let file = dir.join("été 100%.txt");
            fs::write(&file, "keep me").unwrap();
            place(&file, &bin, user(&dir)).unwrap();
            assert!(!file.exists());
            assert_eq!(
                fs::read_to_string(bin.join("files/été 100%.txt")).unwrap(),
                "keep me"
            );
            let note = fs::read_to_string(bin.join("info/été 100%.txt.trashinfo")).unwrap();
            let lines: Vec<_> = note.lines().collect();
            assert_eq!(lines[0], "[Trash Info]");
            assert_eq!(
                lines[1],
                format!(
                    "Path={}/%C3%A9t%C3%A9%20100%25.txt",
                    crate::platform::escaped(&dir)
                )
            );
            let date = lines[2].strip_prefix("DeletionDate=").unwrap();
            assert_eq!(date.len(), 19);
            assert_eq!(date.as_bytes()[10], b'T');
            // Nobody else may look in.
            let mode = bin.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn links_go_themselves_and_leave_what_they_point_to() {
            let dir = folder("links");
            let bin = dir.join("Trash");
            fs::create_dir(dir.join("real")).unwrap();
            fs::write(dir.join("real/a.txt"), "keep me").unwrap();
            for (to, name) in [
                ("real", "folder"),
                ("real/a.txt", "file"),
                ("nowhere", "broken"),
            ] {
                symlink(to, dir.join(name)).unwrap();
                place(&dir.join(name), &bin, user(&dir)).unwrap();
                assert!(dir.join(name).symlink_metadata().is_err());
                let kept = bin.join("files").join(name);
                assert_eq!(fs::read_link(kept).unwrap(), Path::new(to));
            }
            assert_eq!(
                fs::read_to_string(dir.join("real/a.txt")).unwrap(),
                "keep me"
            );
            // Through a linked folder, the file's real place is noted.
            symlink("real", dir.join("way")).unwrap();
            place(&dir.join("way/a.txt"), &bin, user(&dir)).unwrap();
            let note = fs::read_to_string(bin.join("info/a.txt.trashinfo")).unwrap();
            assert!(note.contains("/real/a.txt\n"), "{note}");
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn a_name_already_in_the_trash_is_kept() {
            let dir = folder("taken");
            let bin = dir.join("Trash");
            for text in ["one", "two", "three"] {
                fs::write(dir.join("a.tar.gz"), text).unwrap();
                place(&dir.join("a.tar.gz"), &bin, user(&dir)).unwrap();
            }
            for (name, text) in [
                ("a.tar.gz", "one"),
                ("a.tar 2.gz", "two"),
                ("a.tar 3.gz", "three"),
            ] {
                assert_eq!(
                    fs::read_to_string(bin.join("files").join(name)).unwrap(),
                    text
                );
            }
            // Something put there without a note is not written over, and
            // leaves no note behind.
            fs::write(bin.join("files/b"), "other").unwrap();
            fs::create_dir(bin.join("files/b 2")).unwrap();
            fs::write(dir.join("b"), "mine").unwrap();
            place(&dir.join("b"), &bin, user(&dir)).unwrap();
            assert_eq!(fs::read_to_string(bin.join("files/b")).unwrap(), "other");
            assert_eq!(fs::read_to_string(bin.join("files/b 3")).unwrap(), "mine");
            assert_eq!(
                names(&bin.join("info")),
                [
                    "a.tar 2.gz.trashinfo",
                    "a.tar 3.gz.trashinfo",
                    "a.tar.gz.trashinfo",
                    "b 3.trashinfo"
                ]
            );
            // Many of one name.
            for _ in 0..40 {
                fs::write(dir.join("c"), "").unwrap();
                place(&dir.join("c"), &bin, user(&dir)).unwrap();
            }
            assert_eq!(names(&bin.join("files")).len(), 46);
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn long_names_fit() {
            let dir = folder("long");
            let bin = dir.join("Trash");
            let name = format!("{}.txt", "é".repeat(125));
            for _ in 0..2 {
                fs::write(dir.join(&name), "").unwrap();
                place(&dir.join(&name), &bin, user(&dir)).unwrap();
            }
            let kept = names(&bin.join("files"));
            assert_eq!(kept.len(), 2);
            assert!(kept.iter().all(|n| n.ends_with(".txt") && n.len() <= 245));
            assert_eq!(numbered(Path::new(".bashrc"), " 2"), ".bashrc 2");
            assert!(numbered(Path::new(&format!("a.{}", "x".repeat(250))), " 2").len() <= 245);
            fs::remove_dir_all(&dir).unwrap();
        }

        unsafe extern "C" {
            fn setfsuid(id: u32) -> i32;
        }

        #[test]
        fn a_read_only_folder_keeps_its_files() {
            let dir = folder("locked");
            let (locked, bin) = (dir.join("locked"), dir.join("Trash"));
            fs::create_dir(&locked).unwrap();
            fs::write(locked.join("a.txt"), "keep me").unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
            // An administrator may write anywhere. This thread, and it alone,
            // goes on with the rights of nobody.
            if user(&dir) == 0 {
                unsafe { setfsuid(65534) };
            }
            let failed = place(&locked.join("a.txt"), &bin, 65534).unwrap_err();
            unsafe { setfsuid(0) };
            assert!(failed.contains("permission"), "{failed}");
            assert_eq!(fs::read_to_string(locked.join("a.txt")).unwrap(), "keep me");
            // No note of something that did not happen.
            assert!(names(&bin.join("info")).is_empty());
            assert!(names(&bin.join("files")).is_empty());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn the_trash_itself_stays_out_of_the_trash() {
            let dir = folder("itself");
            let bin = dir.join("data/Trash");
            fs::write(dir.join("a"), "").unwrap();
            place(&dir.join("a"), &bin, user(&dir)).unwrap();
            for inside in ["data/Trash/files/a", "data/Trash", "data"] {
                assert!(place(&dir.join(inside), &bin, user(&dir)).is_err());
            }
            assert!(bin.join("files/a").exists());
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn another_disk_has_a_trash_of_its_own() {
            let top = folder("disk");
            let me = user(&top);
            // Nothing prepared: one for this user, which stays the same one.
            let own = top.join(format!(".Trash-{me}"));
            assert_eq!(volume(&top, me).unwrap(), own);
            assert_eq!(volume(&top, me).unwrap(), own);
            assert_eq!(own.metadata().unwrap().permissions().mode() & 0o777, 0o700);
            // A shared one without the sticky bit is not used, with it it is.
            let shared = top.join(".Trash");
            fs::create_dir(&shared).unwrap();
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
            assert_eq!(volume(&top, me).unwrap(), own);
            fs::set_permissions(&shared, fs::Permissions::from_mode(0o1777)).unwrap();
            assert_eq!(volume(&top, me).unwrap(), shared.join(me.to_string()));
            // Nor is one that is a link, or belongs to someone else.
            fs::remove_dir_all(&shared).unwrap();
            symlink(&own, &shared).unwrap();
            assert_eq!(volume(&top, me).unwrap(), own);
            fs::remove_dir_all(&own).unwrap();
            symlink("/tmp", &own).unwrap();
            assert!(volume(&top, me).is_err());
            fs::remove_dir_all(&top).unwrap();
        }

        /// A real second disk, where this computer has one: the shared memory
        /// that most Linux systems mount at /dev/shm.
        #[test]
        fn a_file_on_another_disk_stays_on_it() {
            let dir = folder("home");
            let shm = Path::new("/dev/shm");
            let disk = |p: &Path| p.metadata().map(|m| m.dev()).ok();
            let there = shm.join(format!("bit-trash-{}", std::process::id()));
            if disk(shm) == disk(&dir) || fs::create_dir(&there).is_err() {
                println!("No second disk to try");
                return;
            }
            let me = user(&dir);
            let bin = shm.join(format!(".Trash-{me}"));
            let new = !bin.exists();
            let name = format!("bit {}.txt", std::process::id());
            fs::write(there.join(&name), "keep me").unwrap();
            // Without the right to make a trash there, nothing happens.
            assert!(place(&there.join(&name), &dir.join("Trash"), me + 1).is_err());
            assert!(there.join(&name).exists());
            let _ = fs::remove_dir(shm.join(format!(".Trash-{}", me + 1)));
            place(&there.join(&name), &dir.join("Trash"), me).unwrap();
            assert!(!there.join(&name).exists() && !dir.join("Trash").exists());
            let (kept, note) = (
                bin.join("files").join(&name),
                bin.join("info").join(format!("{name}.trashinfo")),
            );
            assert_eq!(fs::read_to_string(&kept).unwrap(), "keep me");
            // From the top of the disk, not of the computer.
            let text = fs::read_to_string(&note).unwrap();
            let want = format!("\nPath=bit-trash-{0}/bit%20{0}.txt\n", std::process::id());
            assert!(text.contains(&want), "{text}");
            // The disk's top folder cannot go anywhere.
            assert!(place(shm, &dir.join("Trash"), me).is_err());
            fs::remove_file(kept).unwrap();
            fs::remove_file(note).unwrap();
            fs::remove_dir_all(there).unwrap();
            if new {
                fs::remove_dir_all(bin).unwrap();
            }
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
