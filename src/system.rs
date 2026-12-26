//! The few facts about a folder that the standard library does not expose.
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How many threads to give work that divides. More stop paying off.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
}

/// Read a file, asking again for half a second while it cannot be opened. A
/// backup or a virus scanner may hold it for a moment at sign-in.
pub fn patient(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut tries = 0;
    loop {
        match std::fs::read(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            read => return read,
        }
    }
}

/// The flag that opens no link, as each system and processor numbers it.
#[cfg(unix)]
pub const NO_FOLLOW: i32 = if cfg!(target_os = "macos") {
    0x100
} else if cfg!(any(target_arch = "aarch64", target_arch = "arm")) {
    0o100_000
} else {
    0o400_000
};

/// Open a file to read it, not through a link put in its place since it was
/// looked at, and never waiting on a pipe.
pub fn open_plain(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        const NONBLOCK: i32 = if cfg!(target_os = "macos") {
            0x4
        } else {
            0o4000
        };
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, NO_FOLLOW | NONBLOCK);
    }
    open.open(path)
}

/// The same, and on Windows nobody can write to the file, delete or move it
/// until it is closed.
pub fn hold(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
    }
    #[cfg(not(windows))]
    open_plain(path)
}

/// Which file an open one is, and how it was when last changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub volume: u64,
    /// Inode or NTFS file reference.
    pub id: u64,
    pub size: u64,
    /// When it was written, by the time programs may set, and when it was
    /// changed in any way, by the one they may not. Both in nanoseconds.
    pub modified: i64,
    pub changed: i64,
    /// How many names it has.
    pub links: u64,
}

#[cfg(unix)]
pub fn mark(file: &std::fs::File) -> Option<Mark> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    let nanos = |secs: i64, rest: i64| secs.saturating_mul(1_000_000_000).saturating_add(rest);
    Some(Mark {
        volume: meta.dev(),
        id: meta.ino(),
        size: meta.len(),
        modified: nanos(meta.mtime(), meta.mtime_nsec()),
        changed: nanos(meta.ctime(), meta.ctime_nsec()),
        links: meta.nlink(),
    })
}

#[cfg(windows)]
pub fn mark(file: &std::fs::File) -> Option<Mark> {
    use std::os::windows::io::AsRawHandle;
    let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    // The handle is open and the structure is writable.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    let times = times(file)?;
    let both = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    (ok != 0).then(|| Mark {
        volume: info.dwVolumeSerialNumber.into(),
        id: both(info.nFileIndexHigh, info.nFileIndexLow),
        size: both(info.nFileSizeHigh, info.nFileSizeLow),
        modified: nanos(times.LastWriteTime),
        changed: nanos(times.ChangeTime),
        links: info.nNumberOfLinks.into(),
    })
}

/// How far the ids of files on a volume tell two files from one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ids {
    /// A disk of this computer. Files on two of them are two files.
    Disk,
    /// The same, but the disk may keep no time of the last change that
    /// programs cannot set, as FAT does not. Linux and macOS then show the
    /// one they can set in its place.
    Untimed,
    /// Within the volume. Another may show the same files, as a network drive
    /// does that leads back to this computer.
    #[cfg_attr(windows, allow(dead_code))]
    Volume,
    /// Not at all: they may be made up anew for each path.
    Unsure,
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn ids(path: &Path) -> Ids {
    let Some(Mount { kind, options, .. }) = mount(path) else {
        return Ids::Unsure;
    };
    ids_of(&kind, &options)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn ids_of(kind: &str, options: &str) -> Ids {
    match kind {
        "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "f2fs" | "bcachefs" | "jfs"
        | "ntfs" | "ntfs3" | "hfsplus" | "tmpfs" | "udf" | "iso9660" | "squashfs" => Ids::Disk,
        // The last may be NTFS or exFAT.
        "vfat" | "msdos" | "exfat" | "fuseblk" => Ids::Untimed,
        "nfs" | "nfs4" | "overlay" => Ids::Volume,
        // Those of the server, where it has any.
        "cifs" | "smb3" if options.split(',').any(|o| o == "serverino") => Ids::Volume,
        _ => Ids::Unsure,
    }
}

#[cfg(target_os = "macos")]
pub fn ids(path: &Path) -> Ids {
    match mounted(path).as_deref() {
        Some(b"apfs" | b"hfs") => Ids::Disk,
        Some(b"exfat" | b"msdos") => Ids::Untimed,
        Some(b"nfs") => Ids::Volume,
        _ => Ids::Unsure,
    }
}

#[cfg(windows)]
pub fn ids(path: &Path) -> Ids {
    // A network drive, and one that subst made, have no name of their own.
    let folder = path.parent().unwrap_or(path);
    match volume(folder).map(|v| v.1).as_deref() {
        Some("NTFS" | "ReFS") => Ids::Disk,
        Some("FAT" | "FAT32" | "exFAT") => Ids::Untimed,
        _ => Ids::Unsure,
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
pub fn ids(_: &Path) -> Ids {
    Ids::Unsure
}

/// Let the window and other programs go before this thread when they want a
/// core it is on. On a Mac the window's thread goes first already.
pub fn give_way() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, priority: i32) -> i32;
        }
        // Of the calling thread alone, on Linux.
        unsafe { setpriority(0, 0, 10) };
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::*;
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    }
}

/// Map over a slice on several threads, keeping its order.
pub fn spread<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    each: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if threads < 2 || items.len() < 2 {
        return items.iter().map(each).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = vec![];
        while let Some((i, item)) =
            Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, items.get(i)?)))
        {
            done.push((i, each(item)));
        }
        done
    };
    let mut all: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(items.len()))
            .map(|_| scope.spawn(work))
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    all.sort_unstable_by_key(|r| r.0);
    all.into_iter().map(|r| r.1).collect()
}

/// Whether the file at `path` was last written, or put there, before `since`,
/// by the times the system keeps. Allows for the coarse ones of some disks.
pub fn unchanged(path: &Path, since: SystemTime) -> bool {
    let Some((last, since)) = last_change(path).zip(since.checked_sub(Duration::from_secs(3)))
    else {
        return false;
    };
    last < since
}

// Whatever a program sets the other times to, as one that unpacks files over
// older ones does, the time of the last change of any kind tells.
#[cfg(unix)]
fn last_change(path: &Path) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let last = u64::try_from(meta.ctime().max(meta.mtime())).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(last))
}

#[cfg(windows)]
fn last_change(path: &Path) -> Option<SystemTime> {
    let file = open(path, FILE_READ_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT).ok()?;
    let times = times(&file)?;
    // FAT keeps no such time, so nothing is sure there.
    if times.ChangeTime <= EPOCH {
        return None;
    }
    let last = times.ChangeTime.max(times.LastWriteTime);
    UNIX_EPOCH.checked_add(Duration::from_nanos(u64::try_from(nanos(last)).ok()?))
}

#[cfg(windows)]
fn times(file: &std::fs::File) -> Option<FILE_BASIC_INFO> {
    use std::os::windows::io::AsRawHandle;
    let mut times = FILE_BASIC_INFO::default();
    // The handle is open and the structure is writable and sized as stated.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileBasicInfo,
            (&raw mut times).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    (ok != 0).then_some(times)
}

pub struct Stamp {
    /// Inode or NTFS file reference. Ascending order follows the disk.
    pub id: u64,
    /// When the listing last changed in nanoseconds, or 0 when a later
    /// change could still land on the same clock tick. This is the later of
    /// the time a program may set, which an unpacked archive rewinds, and
    /// the time only the system sets.
    pub time: i64,
    /// The filesystem holding the folder.
    pub volume: u64,
}

// The coarsest clock among filesystems whose folder times are trusted is
// one second. A folder written this recently is read again next launch.
const RACY: i64 = 2_000_000_000;

pub fn settled(time: i64) -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_nanos() as i64);
    if time > now - RACY { 0 } else { time }
}

#[cfg(unix)]
pub fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    if crate::eject::leaving(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    let nanos = |secs: i64, rest: i64| secs.saturating_mul(1_000_000_000).saturating_add(rest);
    meta.is_dir().then(|| Stamp {
        id: meta.ino(),
        time: settled(
            nanos(meta.mtime(), meta.mtime_nsec()).max(nanos(meta.ctime(), meta.ctime_nsec())),
        ),
        volume: meta.dev(),
    })
}

#[cfg(windows)]
mod win {
    use std::{os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
    pub use windows_sys::Win32::{
        Foundation::{GENERIC_READ, HANDLE, MAX_PATH},
        Storage::FileSystem::*,
        System::{IO::DeviceIoControl, Ioctl::*},
    };

    /// 1970 in the 100 ns ticks since 1601 that Windows counts time in.
    pub const EPOCH: i64 = 116_444_736_000_000_000;

    pub fn nanos(ticks: i64) -> i64 {
        ticks.saturating_sub(EPOCH).saturating_mul(100)
    }

    pub fn open(path: &Path, access: u32, flags: u32) -> std::io::Result<std::fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(flags)
            .open(path)
    }

    /// The folder that the volume holding `path` is mounted at.
    pub fn top(path: &Path) -> Option<std::path::PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut top = vec![0_u16; wide.len().max(MAX_PATH as usize) + 1];
        // Both are NUL terminated and the buffer is sized as declared.
        let ok =
            unsafe { GetVolumePathNameW(wide.as_ptr(), top.as_mut_ptr(), top.len() as u32) } != 0;
        let end = top.iter().position(|&c| c == 0)?;
        ok.then(|| std::ffi::OsString::from_wide(&top[..end]).into())
    }

    /// The volume holding `path`, named `\\?\Volume{...}\` after its top
    /// folder, and its filesystem. A network drive has no such name.
    pub fn volume(path: &Path) -> Option<(String, String)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut mount = vec![0_u16; wide.len().max(MAX_PATH as usize) + 1];
        let (mut name, mut kind, mut serial) = ([0_u16; 64], [0_u16; 16], 0);
        // Every string is NUL terminated and every buffer sized as declared.
        let ok = unsafe {
            GetVolumePathNameW(wide.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) != 0
                && GetVolumeNameForVolumeMountPointW(mount.as_ptr(), name.as_mut_ptr(), 64) != 0
                && GetVolumeInformationW(
                    name.as_ptr(),
                    null_mut(),
                    0,
                    &mut serial,
                    null_mut(),
                    null_mut(),
                    kind.as_mut_ptr(),
                    16,
                ) != 0
        };
        // A path that leads through a link onto another volume would be
        // named after the wrong one. The folder itself knows where it is.
        let here = ok && super::stamp(path).is_some_and(|s| s.volume == u64::from(serial));
        let text = |s: &[u16]| String::from_utf16_lossy(s.split(|&c| c == 0).next().unwrap());
        here.then(|| (text(&name), text(&kind)))
    }

    /// One fixed-size device query on an open volume.
    pub fn ask<I, O: Copy>(volume: &std::fs::File, code: u32, input: &I) -> Option<O> {
        use std::os::windows::io::AsRawHandle;
        let mut out = std::mem::MaybeUninit::<O>::zeroed();
        let mut got = 0;
        // The buffers are plain data of the stated sizes and outlive the call.
        let ok = unsafe {
            DeviceIoControl(
                volume.as_raw_handle() as HANDLE,
                code,
                (input as *const I).cast(),
                size_of::<I>() as u32,
                out.as_mut_ptr().cast(),
                size_of::<O>() as u32,
                &mut got,
                null_mut(),
            )
        };
        // Zero-initialised plain data stays valid however much was written.
        (ok != 0).then(|| unsafe { out.assume_init() })
    }
}
#[cfg(windows)]
pub(crate) use win::*;

#[cfg(windows)]
pub fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::windows::io::AsRawHandle;
    // To the index a drive being ejected is away.
    if crate::eject::leaving(path) {
        return None;
    }
    // Attribute access alone opens folders this user cannot list.
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let folder = open(path, FILE_READ_ATTRIBUTES, flags).ok()?;
    let handle = folder.as_raw_handle() as HANDLE;
    let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    // The handle is open and the structure is writable.
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) } != 0;
    let times = times(&folder)?;
    let attributes = info.dwFileAttributes;
    // A junction or symbolic link stands in for another place and is never
    // followed. Any other tag marks an ordinary folder that a driver fills
    // in, as a cloud folder is.
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    let linked = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && (unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileAttributeTagInfo,
                (&raw mut tag).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        } == 0
            || tag.ReparseTag & 0x2000_0000 != 0);
    if !ok || attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || linked {
        return None;
    }
    Some(Stamp {
        id: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        time: settled(nanos(times.LastWriteTime.max(times.ChangeTime))),
        volume: info.dwVolumeSerialNumber.into(),
    })
}

/// The filesystem holding a folder, for telling volumes apart. Windows
/// volumes copied from one another share a serial number, so there it is
/// the volume's own name that counts.
pub fn device(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    if let Some((name, _)) = volume(path) {
        return Some(std::hash::BuildHasher::hash_one(
            &std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default(),
            name,
        ));
    }
    stamp(path).map(|s| s.volume)
}

/// What tells the volume at a location from any other, also after it was
/// away: the number Windows gives it as it is formatted, on Linux the one the
/// system lists a disk by or the server a share is on, and otherwise when its
/// top folder was made. None when nothing does.
pub fn identity(path: &Path) -> Option<u64> {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    let hash = |name: &std::ffi::OsStr| {
        BuildHasherDefault::<DefaultHasher>::default().hash_one(name.as_encoded_bytes())
    };
    #[cfg(windows)]
    return stamp(path).map(|s| hash(format!("{:x}", s.volume).as_ref()));
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(source) = mount(path).map(|m| m.source) {
        if source.contains(':') || source.starts_with("//") {
            return Some(hash(source.as_ref()));
        }
        let disk = std::fs::canonicalize(&source).ok();
        let known = std::fs::read_dir("/dev/disk/by-uuid").into_iter().flatten();
        let this = |link: &std::fs::DirEntry| {
            disk.is_some() && std::fs::canonicalize(link.path()).ok() == disk
        };
        if let Some(link) = known.flatten().find(this) {
            return Some(hash(&link.file_name()));
        }
    }
    #[cfg(not(windows))]
    {
        let made = std::fs::metadata(path).ok()?.created().ok()?;
        let made = made.duration_since(UNIX_EPOCH).ok()?;
        (!made.is_zero()).then(|| hash(format!("{made:?}").as_ref()))
    }
}

/// Whether every create, delete and rename inside a folder moves the
/// folder's own times. FAT and exFAT make no such promise and a network
/// server may answer from a cache, so those are always read again. None
/// for what a kernel makes up as it is asked, such as /proc, which is not
/// for indexing at all.
// The mount a folder lies on, from the system's mount table.
#[cfg(any(target_os = "linux", target_os = "android"))]
struct Mount {
    kind: String,
    source: String,
    options: String,
}

// Found by the folder's device number, which links cannot mislead, and
// otherwise by the longest mount point its real path lies under.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn mount(path: &Path) -> Option<Mount> {
    use std::os::unix::fs::MetadataExt;
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
    let dev = std::fs::metadata(path).ok().map(|m| m.dev());
    let device = dev.map(|d| {
        let major = (d >> 8 & 0xfff) | (d >> 32 & !0xfff);
        let minor = (d & 0xff) | (d >> 12 & !0xff);
        format!("{major}:{minor}")
    });
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut best: Option<(bool, usize, Mount)> = None;
    for line in mounts.lines() {
        let Some((head, tail)) = line.split_once(" - ") else {
            continue;
        };
        let head: Vec<_> = head.split(' ').collect();
        let mut tail = tail.split(' ');
        let (Some(id), Some(point), Some(kind)) = (head.get(2), head.get(4), tail.next()) else {
            continue;
        };
        let point = mount_point(point.as_bytes());
        let same = device.as_deref() == Some(*id);
        if !same && !real.starts_with(&point) {
            continue;
        }
        // A later line for the same place is mounted on top of an earlier one.
        let len = point.as_os_str().len();
        let rank = (same, len);
        if best.as_ref().is_none_or(|b| (b.0, b.1) <= rank) {
            let source = tail.next().unwrap_or_default().to_owned();
            best = Some((
                same,
                len,
                Mount {
                    kind: kind.to_owned(),
                    source,
                    options: tail.next().unwrap_or_default().to_owned(),
                },
            ));
        }
    }
    best.map(|b| b.2)
}

// A place as mountinfo has it. The kernel writes space, tab, newline and
// backslash as octal.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn mount_point(written: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut point = Vec::with_capacity(written.len());
    let mut rest = written;
    while let Some((&first, after)) = rest.split_first() {
        let (byte, after) = match rest {
            [b'\\', b'0', b'4', b'0', after @ ..] => (b' ', after),
            [b'\\', b'0', b'1', b'1', after @ ..] => (b'\t', after),
            [b'\\', b'0', b'1', b'2', after @ ..] => (b'\n', after),
            [b'\\', b'1', b'3', b'4', after @ ..] => (b'\\', after),
            _ => (first, after),
        };
        point.push(byte);
        rest = after;
    }
    std::ffi::OsString::from_vec(point).into()
}

/// A name for the drive that `path`, a real path, is on, by the path alone:
/// the drive is not asked, as it may not answer.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn drive(path: &Path) -> std::path::PathBuf {
    let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    let points = mounts
        .split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(mount_point);
    let over = points.filter(|p| path.starts_with(p));
    let nearest = over.max_by_key(|p| p.as_os_str().len());
    nearest.unwrap_or_else(|| "/".into())
}

/// The same by its letter or its place in the network. A drive that is mounted
/// in a folder of another counts as that one.
#[cfg(windows)]
pub fn drive(path: &Path) -> std::path::PathBuf {
    use std::path::{Component, Prefix::*};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Default::default();
    };
    match prefix.kind() {
        Disk(letter) | VerbatimDisk(letter) => {
            format!("{}:", char::from(letter.to_ascii_uppercase())).into()
        }
        UNC(server, share) | VerbatimUNC(server, share) => {
            let (server, share) = (server.to_string_lossy(), share.to_string_lossy());
            format!(r"\\{server}\{share}").to_lowercase().into()
        }
        _ => prefix.as_os_str().into(),
    }
}

/// The same by its folder in /Volumes, where a Mac has all but its own.
#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
pub fn drive(path: &Path) -> std::path::PathBuf {
    match path.strip_prefix("/Volumes") {
        Ok(rest) => Path::new("/Volumes").join(rest.iter().next().unwrap_or_default()),
        Err(_) => "/".into(),
    }
}

#[test]
fn a_drive_is_known_by_the_path_alone() {
    let same = |a: &str, b: &str| drive(Path::new(a)) == drive(Path::new(b));
    #[cfg(windows)]
    {
        assert!(same(r"C:\a", r"\\?\c:\b\c") && !same(r"C:\a", r"D:\a"));
        assert!(same(r"\\NAS\Work\a", r"\\?\UNC\nas\work\b"));
        assert!(!same(r"\\nas\work\a", r"\\nas\home\a"));
    }
    #[cfg(target_os = "linux")]
    assert!(same("/proc/none/a", "/proc/b") && !same("/proc/a", "/a"));
    #[cfg(target_os = "macos")]
    {
        assert!(same("/Volumes/One/a", "/Volumes/One/b/c") && same("/a", "/Users/ana"));
        assert!(!same("/Volumes/One/a", "/Volumes/Two/a"));
    }
}

/// Where in the folder at `path`, a real path, something is mounted, if
/// anything is.
#[cfg(target_os = "linux")]
pub fn mounted_in(path: &Path) -> Option<std::path::PathBuf> {
    // Not as text: one name that is not UTF-8 would hide them all.
    let mounts = std::fs::read("/proc/self/mountinfo").ok()?;
    let points = mounts
        .split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4));
    let mut inside = points
        .map(mount_point)
        .filter(|p| p != path && p.starts_with(path));
    inside.next()
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn dated(path: &Path) -> Option<bool> {
    let kind = mount(path).map(|m| m.kind);
    match kind.as_deref().unwrap_or_default() {
        "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "f2fs" | "bcachefs" | "ntfs3"
        | "tmpfs" | "overlay" => Some(true),
        // Shared storage on Android passes on what the phone's own ext4 or
        // f2fs says. A memory card is often FAT, which does not date folders.
        "fuse" | "sdcardfs" if cfg!(target_os = "android") => Some(emulated(path)),
        "proc" | "sysfs" | "devtmpfs" | "devpts" | "cgroup" | "cgroup2" | "tracefs" | "debugfs"
        | "securityfs" | "pstore" | "bpf" | "autofs" | "configfs" | "fusectl" | "hugetlbfs"
        | "mqueue" | "binfmt_misc" | "efivarfs" | "rpc_pipefs" | "nsfs" | "selinuxfs" => None,
        _ => Some(false),
    }
}

// Whether `path` is on the phone's own shared storage, not a memory card.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn emulated(path: &Path) -> bool {
    std::fs::canonicalize(path).is_ok_and(|p| p.starts_with("/storage/emulated"))
}

#[cfg(target_os = "macos")]
pub fn dated(path: &Path) -> Option<bool> {
    match mounted(path).as_deref() {
        Some(b"apfs" | b"hfs") => Some(true),
        Some(b"devfs" | b"autofs") => None,
        _ => Some(false),
    }
}

// The kind of filesystem a file or folder is on.
#[cfg(target_os = "macos")]
fn mounted(path: &Path) -> Option<Vec<u8>> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    // Matches <sys/mount.h> for the 64-bit inode ABI on both architectures.
    #[repr(C)]
    struct Mounted {
        sizes: [u64; 6],
        ids: [u32; 6],
        kind: [u8; 16],
        names: [u8; 2048],
        spare: [u32; 8],
    }
    unsafe extern "C" {
        #[cfg_attr(target_arch = "x86_64", link_name = "statfs$INODE64")]
        fn statfs(path: *const std::ffi::c_char, out: *mut Mounted) -> std::ffi::c_int;
    }
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut out = std::mem::MaybeUninit::<Mounted>::zeroed();
    // The path is NUL terminated and the buffer has the size the call fills.
    if unsafe { statfs(path.as_ptr(), out.as_mut_ptr()) } != 0 {
        return None;
    }
    let kind = unsafe { out.assume_init() }.kind;
    Some(kind[..kind.iter().position(|&b| b == 0).unwrap_or(0)].to_vec())
}

#[cfg(windows)]
pub fn dated(path: &Path) -> Option<bool> {
    Some(volume(path).is_some_and(|(_, kind)| matches!(kind.as_str(), "NTFS" | "ReFS")))
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
pub fn dated(_: &Path) -> Option<bool> {
    Some(false)
}

/// The mechanical disk under a folder, when there is one. Two volumes on
/// the same platters are scanned in turn so their heads do not fight. A
/// virtual disk often claims to spin. One that also takes discards does not.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn spindle(path: &Path) -> Option<u64> {
    use std::{
        hash::{BuildHasher, BuildHasherDefault, DefaultHasher},
        os::unix::fs::MetadataExt,
    };
    let mut dev = std::fs::metadata(path).ok()?.dev();
    let split = |dev: u64| {
        (
            (dev >> 8 & 0xfff) | (dev >> 32 & !0xfff),
            (dev & 0xff) | (dev >> 12 & !0xff),
        )
    };
    // Btrfs and overlays give folders a device of their own that no disk
    // backs. The device the mount came from does.
    if split(dev).0 == 0 {
        use std::os::unix::fs::FileTypeExt;
        let source = mount(path)?.source;
        let meta = std::fs::metadata(&source).ok()?;
        if !meta.file_type().is_block_device() {
            return None;
        }
        dev = meta.rdev();
    }
    let (major, minor) = split(dev);
    let mut node = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
    // A mapped device (LVM, encryption) sits on others. Follow the first
    // down to a disk.
    for _ in 0..8 {
        let Some(below) = std::fs::read_dir(node.join("slaves"))
            .ok()
            .and_then(|mut d| d.next())
            .and_then(|e| e.ok())
            .and_then(|e| std::fs::canonicalize(e.path()).ok())
        else {
            break;
        };
        node = below;
    }
    let disk = if node.join("partition").exists() {
        node.parent()?
    } else {
        &node
    };
    let says = |what: &str| std::fs::read_to_string(disk.join("queue").join(what));
    let spins = says("rotational").ok()?.trim() == "1";
    let discards = says("discard_max_bytes").is_ok_and(|bytes| bytes.trim() != "0");
    // The buses a virtual machine's disks sit on.
    let place = disk.to_string_lossy().to_ascii_lowercase();
    let hosted = place.contains("virtio") || place.contains("vmbus");
    (spins && !(hosted && discards))
        .then(|| BuildHasherDefault::<DefaultHasher>::default().hash_one(disk))
}

#[cfg(windows)]
pub fn spindle(path: &Path) -> Option<u64> {
    let (name, _) = volume(path)?;
    // Without its closing separator the name is the volume, not its top folder.
    let volume = open(Path::new(name.strip_suffix('\\')?), 0, 0).ok()?;
    let query = |property| STORAGE_PROPERTY_QUERY {
        PropertyId: property,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let seeks: Option<DEVICE_SEEK_PENALTY_DESCRIPTOR> = ask(
        &volume,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query(StorageDeviceSeekPenaltyProperty),
    );
    let trim = query(StorageDeviceTrimProperty);
    let trims: Option<DEVICE_TRIM_DESCRIPTOR> = ask(&volume, IOCTL_STORAGE_QUERY_PROPERTY, &trim);
    let device = query(StorageDeviceProperty);
    let device: Option<STORAGE_DEVICE_DESCRIPTOR> =
        ask(&volume, IOCTL_STORAGE_QUERY_PROPERTY, &device);
    let disk: STORAGE_DEVICE_NUMBER = ask(&volume, IOCTL_STORAGE_GET_DEVICE_NUMBER, &())?;
    let bus = device.map_or(0, |d| d.BusType);
    // Flash by its nature, and the buses that carry a virtual machine's disks.
    let flash = [BusTypeNvme, BusTypeSd, BusTypeMmc, BusTypeSCM, BusTypeUfs].contains(&bus);
    let hosted = [
        BusTypeSas,
        BusTypeiScsi,
        BusTypeVirtual,
        BusTypeFileBackedVirtual,
        BusTypeSpaces,
    ]
    .contains(&bus);
    // A disk that will not say is taken to seek, as a hard disk behind a
    // USB bridge often will not.
    let seeks = seeks.is_none_or(|s| s.IncursSeekPenalty);
    let trims = trims.is_some_and(|t| t.TrimEnabled);
    (seeks && !flash && !(hosted && trims)).then_some(disk.DeviceNumber.into())
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
pub fn spindle(_: &Path) -> Option<u64> {
    None
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use std::path::Path;

    #[test]
    fn a_disk_that_may_keep_no_time_of_a_change_is_known() {
        use super::{Ids, ids_of};
        for kind in ["vfat", "msdos", "exfat", "fuseblk"] {
            assert_eq!(ids_of(kind, "rw"), Ids::Untimed, "{kind}");
        }
        assert_eq!(ids_of("ext4", "rw"), Ids::Disk);
        assert_eq!(ids_of("cifs", "rw,serverino"), Ids::Volume);
        assert_eq!(ids_of("fuse.sshfs", "rw"), Ids::Unsure);
    }

    // The kernel's own folders are left out however they are reached.
    #[test]
    fn made_up_folders_are_known_through_links() {
        assert_eq!(super::dated(Path::new("/proc/1")), None);
        let place = std::env::temp_dir().join(format!("bit-dated-{}", std::process::id()));
        let _ = std::fs::remove_file(&place);
        std::os::unix::fs::symlink("/proc", &place).unwrap();
        let through = super::dated(&place.join("1"));
        std::fs::remove_file(&place).unwrap();
        assert_eq!(through, None);
        assert!(super::dated(Path::new("/")).is_some());
    }
}

/// Give memory that was freed, but that the allocator keeps for later, back
/// to the system. Takes a few milliseconds, so it is for after a lot of work.
pub fn hand_back() {
    // Neither call takes or keeps a pointer of ours. The macOS one goes over
    // every zone when given none, and frees as much as it can when given 0.
    #[cfg(all(any(target_os = "linux", target_os = "android"), target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        unsafe { malloc_trim(0) };
    }
    #[cfg(target_os = "android")]
    {
        unsafe extern "C" {
            fn mallopt(option: i32, value: i32) -> i32;
        }
        const M_PURGE: i32 = -101;
        unsafe { mallopt(M_PURGE, 0) };
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
}

/// What this process takes: memory of its own held in RAM, counted as Task
/// Manager and Activity Monitor count it, and processor time used so far.
/// Pages of files it maps, as in the low-memory mode, are not its own.
pub fn usage() -> Option<(u64, std::time::Duration)> {
    Some((memory()?, cpu_time()?))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn memory() -> Option<u64> {
    memory_of("self")
}

/// The same for the process of that number.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn memory_of(process: &str) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{process}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("RssAnon:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(target_os = "macos")]
fn memory() -> Option<u64> {
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut u32, count: *mut u32) -> i32;
    }
    const TASK_VM_INFO: u32 = 22;
    // Room for every revision of the structure; the kernel says how much
    // it filled. What Activity Monitor shows is its twentieth field.
    let mut info = [0_u32; 256];
    let mut count = info.len() as u32;
    let ok = unsafe { task_info(mach_task_self_, TASK_VM_INFO, info.as_mut_ptr(), &mut count) };
    if ok != 0 || count < 38 {
        return None;
    }
    Some(u64::from(info[36]) | u64::from(info[37]) << 32)
}

#[cfg(windows)]
fn memory() -> Option<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
        Threading::GetCurrentProcess,
    };
    let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // The structure is the size it says; older systems fill the part they know.
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), counters.cb)
    };
    if ok == 0 {
        return None;
    }
    // Before Windows 10 1809 the private part is not counted apart.
    let own = match counters.PrivateWorkingSetSize {
        0 => counters.WorkingSetSize,
        n => n,
    };
    Some(own as u64)
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
fn memory() -> Option<u64> {
    None
}

#[cfg(unix)]
fn cpu_time() -> Option<std::time::Duration> {
    // Two times, each seconds and microseconds, open the structure on every
    // Unix this builds for. The rest is room for what follows.
    #[repr(C)]
    struct Usage {
        times: [[i64; 2]; 2],
        rest: [i64; 32],
    }
    unsafe extern "C" {
        fn getrusage(who: std::ffi::c_int, usage: *mut Usage) -> std::ffi::c_int;
    }
    let mut usage = Usage {
        times: [[0; 2]; 2],
        rest: [0; 32],
    };
    if unsafe { getrusage(0, &mut usage) } != 0 {
        return None;
    }
    // macOS keeps microseconds in the low half of the second word.
    let time = |[sec, usec]: [i64; 2]| {
        std::time::Duration::from_secs(sec.max(0) as u64)
            + std::time::Duration::from_micros((usec & 0xffff_ffff) as u64)
    };
    Some(time(usage.times[0]) + time(usage.times[1]))
}

#[cfg(windows)]
fn cpu_time() -> Option<std::time::Duration> {
    // SAFETY: a stand-in for this process, always there.
    unsafe { cpu_time_of(windows_sys::Win32::System::Threading::GetCurrentProcess()) }
}

/// The same for another process.
///
/// # Safety
/// The handle has to be one of a process.
#[cfg(windows)]
pub(crate) unsafe fn cpu_time_of(
    process: windows_sys::Win32::Foundation::HANDLE,
) -> Option<std::time::Duration> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe { GetProcessTimes(process, &mut made, &mut ended, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let ticks = |t: FILETIME| u64::from(t.dwLowDateTime) | u64::from(t.dwHighDateTime) << 32;
    Some(std::time::Duration::from_nanos(
        (ticks(kernel) + ticks(user)).saturating_mul(100),
    ))
}

#[cfg(not(any(unix, windows)))]
fn cpu_time() -> Option<std::time::Duration> {
    None
}

#[cfg(test)]
mod usage {
    #[test]
    fn this_process_reports_what_it_takes() {
        let before = super::usage().unwrap();
        let busy = std::time::Instant::now();
        let mut spin = 0_u64;
        while busy.elapsed() < std::time::Duration::from_millis(60) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let held = vec![1_u8; 32 << 20];
        let after = super::usage().unwrap();
        std::hint::black_box(&held);
        assert!(after.0 >= 32 << 20, "{} bytes", after.0);
        assert!(after.1 > before.1, "{:?} then {:?}", before.1, after.1);
    }
}

#[cfg(all(test, unix))]
mod links {
    // On ARM too, where the flag has another number.
    #[test]
    fn a_picture_behind_a_link_is_not_opened() {
        use std::{fs, os::unix::fs::OpenOptionsExt};
        let folder = std::env::temp_dir().join(format!("bit-no-follow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        let (file, link) = (folder.join("a.png"), folder.join("b.png"));
        fs::write(&file, "picture").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let mut open = fs::OpenOptions::new();
        open.read(true).custom_flags(super::NO_FOLLOW);
        let (file, link) = (open.open(&file).is_ok(), open.open(&link).is_ok());
        fs::remove_dir_all(&folder).unwrap();
        assert!(file && !link);
    }
}
