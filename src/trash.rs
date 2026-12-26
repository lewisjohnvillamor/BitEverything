//! Move files and folders to the system's trash. Nothing here asks for an
//! item to be deleted: when the trash cannot take it, it stays where it is
//! and the reason is returned. Windows alone may delete one for good all the
//! same, such as a file larger than the Recycle Bin, and that is told.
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

/// Where an item went that is no longer in its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Went {
    ToTrash,
    /// Deleted by Windows, which did not put it in the Recycle Bin.
    #[cfg_attr(not(windows), allow(dead_code))]
    ForGood,
}

/// Whether it can be had back, for whoever is asked before it goes.
pub fn promise(one: bool) -> String {
    let it = if one { "it" } else { "them" };
    // Windows is to ask before it deletes such an item for good, but nowhere
    // says that it always will.
    let but = match (cfg!(windows), one) {
        (false, _) => "",
        (true, true) => ", unless it is too large to fit there",
        (true, false) => ", except any too large to fit there",
    };
    format!("You can bring {it} back from the {TRASH}{but}.")
}

/// Move `path` to the trash. A link goes there itself, not what it leads to.
pub fn trash(path: &Path) -> Result<Went, String> {
    // The shell would take the file beside it.
    if !crate::rename::reachable(path) {
        return Err(crate::rename::UNREACHABLE.into());
    }
    if path.symlink_metadata().is_err() {
        return Err("It has moved or been deleted.".into());
    }
    // Nothing is claimed that did not happen.
    #[cfg(windows)]
    return system::trash(path).verdict(path.symlink_metadata().is_ok());
    #[cfg(not(windows))]
    {
        system::trash(path)?;
        if path.symlink_metadata().is_ok() {
            return Err(format!("The {TRASH} did not take it."));
        }
        Ok(Went::ToTrash)
    }
}

/// What `trash` said of `path`, with the program that has it open if that is
/// why it stays. Asking can take a few seconds, so only for what is shown.
pub fn named(path: &Path, said: String) -> String {
    #[cfg(windows)]
    return name_holder(said, || crate::holders::of(path));
    #[cfg(not(windows))]
    {
        let _ = path;
        said
    }
}

/// Puts the program that has the item open into what is said of it, if that is
/// why it stays and `who` knows the program.
#[cfg(any(windows, test))]
fn name_holder(said: String, who: impl FnOnce() -> Option<String>) -> String {
    let named = said.strip_suffix(crate::rename::IN_USE);
    let named = named.and_then(|before| Some(format!("{before}{}", who()?)));
    named.unwrap_or(said)
}

/// What Windows told of one item it was to recycle.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Told {
    // How the whole call ended, and whether something was called off.
    status: i32,
    aborted: bool,
    // It was about to be deleted for good, which was refused.
    refused: bool,
    // How the last thing it dealt with ended, and whether that is in the
    // bin. The item comes after what is in it.
    last: Option<(i32, bool)>,
    // Something was deleted for good, be it only a file in the folder.
    lost: bool,
}

#[cfg(any(windows, test))]
impl Told {
    fn done(&mut self, status: i32, in_bin: bool) {
        // Other codes that are no failure say that it was passed over.
        const CHILDREN_TOO: i32 = 0x0027_0008;
        self.last = Some((status, in_bin));
        self.lost |= !in_bin && matches!(status, 0 | CHILDREN_TOO);
    }

    fn verdict(self, there: bool) -> Result<Went, String> {
        if !there {
            return match self.last {
                Some((0.., true)) => Ok(Went::ToTrash),
                // Gone, and not a word of the bin.
                Some((0.., false)) => Ok(Went::ForGood),
                _ if self.status >= 0 && !self.aborted => Ok(Went::ForGood),
                _ => Err(self.reason()),
            };
        }
        let reason = self.reason();
        Err(if self.lost {
            format!("Some of what was in it was deleted for good. {reason}")
        } else {
            reason
        })
    }

    // Whether nothing here says why it is still there.
    fn unclear(&self) -> bool {
        let told = |l: (i32, bool)| l.0 < 0 || l.0 == USER_IGNORED;
        !self.refused
            && !self.last.is_some_and(told)
            && (self.status >= 0 || self.status == ABORTED)
    }

    fn reason(self) -> String {
        match (self.last, self.status) {
            _ if self.refused => "The Recycle Bin is not available for it.".into(),
            (Some((USER_IGNORED, _)), _) => words(CANCELLED),
            (Some((status @ ..0, _)), _) | (_, status @ ..0) => words(status),
            _ if self.aborted => words(ABORTED),
            _ => format!("The {TRASH} did not take it."),
        }
    }
}

#[cfg(any(windows, test))]
const CANCELLED: i32 = 0x8027_0000_u32 as i32;
#[cfg(any(windows, test))]
const USER_IGNORED: i32 = 0x0027_0005;
// E_ABORT, with which a call is given up for any reason at all.
#[cfg(any(windows, test))]
const ABORTED: i32 = 0x8000_4004_u32 as i32;

/// What a code of the shell says, which has no words of its own for most of
/// them. They are those of sherrors.h that a file going to the bin may meet.
#[cfg(any(windows, test))]
fn words(code: i32) -> String {
    match code as u32 {
        // By the person, in a question Windows asked. The last is the
        // system's own code for it.
        0x8027_0000 | 0x8027_0001 | 0x8007_04c7 => "You cancelled it.",
        0x8000_4004 => "The move was cancelled.",
        // The file, or one in the folder. Then the system's codes for that.
        0x8027_0027 | 0x8027_0028 | 0x8007_0020 | 0x8007_0021 => crate::rename::IN_USE,
        0x8027_0002 | 0x8027_0021 | 0x8027_0022 | 0x8027_003f | 0x8007_0005 => {
            "You do not have permission to move it."
        }
        0x8027_0036 | 0x8027_003a => "The Recycle Bin is not available for it.",
        0x8027_0037 => "It is too large for the Recycle Bin.",
        0x8027_001d | 0x8027_001e | 0x8027_0038 => "Its path is too long for the Recycle Bin.",
        0x8027_0023 | 0x8027_0024 | 0x8007_0002 | 0x8007_0003 => "It has moved or been deleted.",
        0x8027_0025 | 0x8027_0026 => "The network drive is not connected.",
        0x8027_0032 | 0x8027_0033 => "The disk is full.",
        // A code of the system's inside one of the shell's.
        0x8007_0000..=0x8007_ffff => {
            let e = std::io::Error::from_raw_os_error(code & 0xffff);
            return crate::rename::reason(&e);
        }
        code => return format!("Windows could not move it. Error 0x{code:08X}."),
    }
    .into()
}

/// The trash as freedesktop.org describes it, which every Linux file manager
/// reads: the item goes to a `files` folder, and a note of where it was and
/// when it left goes to an `info` folder beside that.
#[cfg(target_os = "linux")]
mod system {
    use crate::rename::{move_new, reason};
    use biteverything::NO_FOLLOW;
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
        // It would go along, and emptying the trash could delete what is on it.
        if meta.is_dir()
            && let Some(point) = biteverything::mounted_in(&path)
        {
            let point = point.strip_prefix(&path).unwrap_or(&point);
            return Err(format!(
                "A disk or share is mounted in this folder, at “{}”. \
                 Eject or unmount it first, then try again.",
                point.display()
            ));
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
        let meta = path.symlink_metadata().map_err(|e| reason(&e))?;
        let file = if meta.is_file() {
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(NO_FOLLOW)
                .open(path)
        } else {
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(O_PATH | NO_FOLLOW)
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
    use super::{ABORTED as E_ABORT, Told};
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
        path::Path,
        ptr::null_mut,
        sync::{
            Mutex, MutexGuard, PoisonError,
            atomic::{AtomicU32, Ordering},
        },
    };
    use windows_sys::{
        Win32::{
            Storage::FileSystem::{
                DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            },
            System::Com::*,
            UI::Shell::*,
        },
        core::{GUID, HRESULT, PCWSTR},
    };

    const S_OK: HRESULT = 0;
    const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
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
        if known {
            unsafe { add(this) };
            S_OK
        } else {
            E_NOINTERFACE
        }
    }

    /// The sink of one item: its table of calls, how many hold it, and what
    /// it has heard so far, on whichever thread.
    #[repr(C)]
    struct Sink {
        table: &'static SinkTable,
        held: AtomicU32,
        told: Mutex<Told>,
    }
    impl Sink {
        // Held once, by what is returned.
        fn made() -> Owned {
            let sink = Self {
                table: &SINK,
                held: AtomicU32::new(1),
                told: Mutex::default(),
            };
            Owned(Box::into_raw(Box::new(sink)).cast())
        }
        // `this` has to be a sink, held for as long as the answer is.
        unsafe fn told<'a>(this: This) -> MutexGuard<'a, Told> {
            let sink = unsafe { &*this.cast::<Self>() };
            sink.told.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }
    unsafe extern "system" fn add(this: This) -> u32 {
        // Whoever calls holds it.
        unsafe { &*this.cast::<Sink>() }
            .held
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
    unsafe extern "system" fn release(this: This) -> u32 {
        // Whoever calls held it until now.
        let left = unsafe { &*this.cast::<Sink>() }
            .held
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            // It came out of a box, and nobody has it any more.
            drop(unsafe { Box::from_raw(this.cast::<Sink>()) });
        }
        left
    }
    unsafe extern "system" fn pass(_: This) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn pre_delete(this: This, flags: u32, _: This) -> HRESULT {
        // Without this flag the item would be gone for good.
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE as u32 != 0 {
            S_OK
        } else {
            unsafe { Sink::told(this) }.refused = true;
            E_ABORT
        }
    }
    unsafe extern "system" fn post_delete(
        this: This,
        _: u32,
        _: This,
        status: HRESULT,
        in_bin: This,
    ) -> HRESULT {
        // The item as it is in the bin, or none when it was deleted for good.
        unsafe { Sink::told(this) }.done(status, !in_bin.is_null());
        S_OK
    }

    static SINK: SinkTable = SinkTable {
        query,
        add,
        release,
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
        post_delete,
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
    };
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

    fn ok(status: HRESULT) -> Result<(), HRESULT> {
        if status >= 0 { Ok(()) } else { Err(status) }
    }

    pub fn trash(path: &Path) -> Told {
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
        let sink = Sink::made();
        let aborted = recycle(&name, &sink);
        if began >= 0 {
            unsafe { CoUninitialize() };
        }
        // Copied out while `sink` still holds it.
        let mut told = *unsafe { Sink::told(sink.0) };
        told.status = aborted.err().unwrap_or(S_OK);
        told.aborted = aborted == Ok(true);
        // The system says what stands in the way when the shell does not.
        if told.unclear()
            && let Err(e) = std::fs::OpenOptions::new()
                .access_mode(DELETE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
            && let Some(code) = e.raw_os_error()
            && path.symlink_metadata().is_ok()
        {
            told.done(0x8007_0000_u32 as i32 | code & 0xffff, false);
        }
        told
    }

    /// Whether some of it was called off, or how it failed.
    fn recycle(name: &[u16], sink: &Owned) -> Result<bool, HRESULT> {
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
        // the last call made on it, and so is the sink by whoever made it.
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
            ok((calls.delete)(operation.0, item.0, sink.0))?;
            ok((calls.perform)(operation.0))?;
            let mut aborted = 0;
            ok((calls.aborted)(operation.0, &mut aborted))?;
            Ok(aborted != 0)
        }
    }

    #[test]
    fn only_what_goes_to_the_bin_may_go() {
        let made = Sink::made();
        let sink = made.0;
        // The calls the shell makes, through the table as it does. The sink
        // is held by `made` until the end.
        unsafe {
            assert_eq!((SINK.pre_delete)(sink, 0x80, null_mut()), S_OK);
            assert_eq!(*Sink::told(sink), Told::default());
            assert_eq!((SINK.pre_delete)(sink, 0, null_mut()), E_ABORT);
            assert!(Sink::told(sink).refused);
            for (in_bin, lost) in [(sink, false), (null_mut(), true)] {
                (SINK.post_delete)(sink, 0x80, sink, S_OK, in_bin);
                assert_eq!(Sink::told(sink).last, Some((S_OK, !lost)));
                assert_eq!(Sink::told(sink).lost, lost);
            }
            let mut out = null_mut();
            assert_eq!((SINK.query)(sink, &PROGRESS_SINK, &mut out), S_OK);
            assert_eq!(out, sink);
            assert_eq!((SINK.release)(out), 1);
            assert_eq!((SINK.query)(sink, &ITEM, &mut out), E_NOINTERFACE);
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

    #[test]
    fn what_windows_tells_is_what_is_said() {
        let kept = |mut told: Told| {
            told.done(0, true);
            told
        };
        let gone = |mut told: Told| {
            told.done(0, false);
            told
        };
        let no = Told::default();
        assert_eq!(kept(no).verdict(false), Ok(Went::ToTrash));
        // Deleted for good, whether or not that was said, is never moved.
        assert_eq!(gone(no).verdict(false), Ok(Went::ForGood));
        assert_eq!(no.verdict(false), Ok(Went::ForGood));
        // A folder deleted for good after what was in it, then one recycled.
        assert_eq!(gone(gone(no)).verdict(false), Ok(Went::ForGood));
        assert_eq!(kept(gone(no)).verdict(false), Ok(Went::ToTrash));

        let failed = |status: u32| {
            let mut told = no;
            told.done(status as i32, false);
            told.aborted = true;
            // The item's own code says more than that of the whole.
            told.status = 0x8000_4004_u32 as i32;
            told.verdict(true).unwrap_err()
        };
        let refused = Told {
            refused: true,
            status: 0x8000_4004_u32 as i32,
            aborted: true,
            ..no
        };
        let says = |told: Told| told.verdict(true).unwrap_err();
        assert_eq!(says(refused), "The Recycle Bin is not available for it.");
        let stopped = Told {
            aborted: true,
            ..no
        };
        // Called off, but by whom was not said.
        assert_eq!(says(stopped), "The move was cancelled.");
        assert!(stopped.unclear() && !refused.unclear());
        let mut in_use = stopped;
        in_use.done(0x8007_0020_u32 as i32, false);
        assert!(!in_use.unclear() && says(in_use).starts_with("It is open"));
        assert_eq!(failed(0x8027_0000), "You cancelled it.");
        assert_eq!(failed(0x0027_0005), "You cancelled it.");
        for code in [0x8027_0027, 0x8007_0020] {
            assert!(failed(code).starts_with("It is open in another program."));
        }
        for code in [0x8027_0021, 0x8007_0005, 0x8027_003f] {
            assert_eq!(failed(code), "You do not have permission to move it.");
        }
        assert_eq!(failed(0x8027_0037), "It is too large for the Recycle Bin.");
        assert_eq!(
            failed(0x8027_0046),
            "Windows could not move it. Error 0x80270046."
        );
        // A call that failed before anything was done, and one that did
        // nothing without a word.
        let early = Told {
            status: 0x8007_0002_u32 as i32,
            ..no
        };
        assert_eq!(says(early), "It has moved or been deleted.");
        assert!(says(no).ends_with("did not take it."));
        // Part of a folder went before the rest was found to be in use.
        let mut part = gone(no);
        part.done(0x8027_0027_u32 as i32, false);
        let said = says(part);
        assert!(said.starts_with("Some of what was in it was deleted for good. It is open"));
        // By name, where that is known.
        let word = || Some("It is open in Word.".to_owned());
        assert_eq!(
            name_holder(said.clone(), word),
            "Some of what was in it was deleted for good. It is open in Word."
        );
        assert_eq!(name_holder(said.clone(), || None), said);
        let gone = says(early);
        assert_eq!(name_holder(gone.clone(), || panic!("not in use")), gone);
    }

    /// A file held open by another program stays, and that is said.
    #[cfg(windows)]
    #[test]
    fn a_file_in_use_stays() {
        let dir = folder("use");
        let file = dir.join("open.txt");
        fs::write(&file, "keep me").unwrap();
        let held = crate::holders::tests::Held::new(&file);
        let said = named(&file, trash(&file).unwrap_err());
        println!("Recycle Bin: a file in use, {said}");
        assert!(said.starts_with("It is open in "), "{said}");
        assert_ne!(said, crate::rename::IN_USE, "the program is not named");
        drop(held);
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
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
            // A drive set to have no bin.
            Ok(Went::ForGood) => {
                assert!(!file.exists() && find(&tag).is_none());
                println!("Recycle Bin: deleted for good here, and says so");
            }
            Ok(Went::ToTrash) => {
                assert!(!file.exists());
                let kept = find(&tag).expect("the file is in the bin");
                assert_eq!(fs::read_to_string(&kept).unwrap(), "keep me");
                assert_eq!(trash(&full), Ok(Went::ToTrash));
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
            Ok(went) => {
                assert_eq!(went, Went::ToTrash);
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
        use std::os::unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt, symlink},
        };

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

        /// Mounts something where only this test sees it. Where the system
        /// does not let a person do that it is skipped.
        #[test]
        fn a_folder_with_a_disk_mounted_in_it_stays() {
            const APART: [&str; 2] = ["--mount", "--map-root-user"];
            let run = |program: &str| std::process::Command::new(program);
            if std::env::var_os("BIT_MOUNTS").is_none() {
                let able = run("unshare").args(APART).arg("true").output();
                if !able.is_ok_and(|o| o.status.success()) {
                    println!("skipped: nothing can be mounted here");
                    return;
                }
                let test = "trash::tests::linux::a_folder_with_a_disk_mounted_in_it_stays";
                let again = run("unshare")
                    .args(APART)
                    .arg(std::env::current_exe().unwrap())
                    .args(["--exact", test, "--nocapture"])
                    .env("BIT_MOUNTS", "1")
                    .status();
                assert!(again.unwrap().success());
                return;
            }
            let dir = folder("mounted");
            let (bin, up) = (dir.join("Trash"), dir.join("up"));
            // One not named in UTF-8, as an old stick may be, comes first.
            let odd = dir.join(std::ffi::OsStr::from_bytes(b"old \xe9"));
            let disk = up.join("my disk/a");
            for point in [&odd, &disk] {
                fs::create_dir_all(point).unwrap();
                let mut mount = run("mount");
                let mount = mount.args(["-t", "tmpfs", "none"]).arg(point).status();
                assert!(mount.unwrap().success());
            }
            fs::write(disk.join("a.txt"), "keep me").unwrap();
            for item in [&up, &up.join("my disk")] {
                let said = place(item, &bin, user(&dir)).unwrap_err();
                assert!(said.contains("a”. Eject or unmount it first"), "{said}");
            }
            assert_eq!(fs::read_to_string(disk.join("a.txt")).unwrap(), "keep me");
            assert!(!bin.exists());
            // One beside it whose name begins alike goes, and so does the
            // folder once nothing is mounted in it.
            let beside = dir.join("up 2");
            fs::create_dir(&beside).unwrap();
            place(&beside, &bin, user(&dir)).unwrap();
            for point in [&odd, &disk] {
                assert!(run("umount").arg(point).status().unwrap().success());
            }
            place(&up, &bin, user(&dir)).unwrap();
            assert!(!up.exists() && bin.join("files/up").exists());
            fs::remove_dir_all(&dir).unwrap();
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
