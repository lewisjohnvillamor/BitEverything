//! The few facts about a folder that the standard library does not expose.
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// How many threads to give work that divides. More stop paying off.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(8))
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
    // Attribute access alone opens folders this user cannot list.
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let folder = open(path, FILE_READ_ATTRIBUTES, flags).ok()?;
    let handle = folder.as_raw_handle() as HANDLE;
    let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    let mut times = FILE_BASIC_INFO::default();
    // The handle is open and both structures are writable and sized as stated.
    let ok = unsafe {
        GetFileInformationByHandle(handle, &mut info) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&raw mut times).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0
    };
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

/// Whether every create, delete and rename inside a folder moves the
/// folder's own times. FAT and exFAT make no such promise and a network
/// server may answer from a cache, so those are always read again. None
/// for what a kernel makes up as it is asked, such as /proc, which is not
/// for indexing at all.
// The mount a folder lies on, from the system's mount table.
#[cfg(target_os = "linux")]
struct Mount {
    kind: String,
    source: String,
}

// Found by the folder's device number, which links cannot mislead, and
// otherwise by the longest mount point its real path lies under.
#[cfg(target_os = "linux")]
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
        // The kernel writes space, tab, newline and backslash as octal.
        let mut point = point.to_string();
        for (code, plain) in [
            ("\\040", " "),
            ("\\011", "\t"),
            ("\\012", "\n"),
            ("\\134", "\\"),
        ] {
            point = point.replace(code, plain);
        }
        let same = device.as_deref() == Some(*id);
        if !same && !real.starts_with(&point) {
            continue;
        }
        // A later line for the same place is mounted on top of an earlier one.
        let rank = (same, point.len());
        if best.as_ref().is_none_or(|b| (b.0, b.1) <= rank) {
            let source = tail.next().unwrap_or_default().to_owned();
            best = Some((
                same,
                point.len(),
                Mount {
                    kind: kind.to_owned(),
                    source,
                },
            ));
        }
    }
    best.map(|b| b.2)
}

#[cfg(target_os = "linux")]
pub fn dated(path: &Path) -> Option<bool> {
    let kind = mount(path).map(|m| m.kind);
    match kind.as_deref().unwrap_or_default() {
        "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "f2fs" | "bcachefs" | "ntfs3"
        | "tmpfs" | "overlay" => Some(true),
        "proc" | "sysfs" | "devtmpfs" | "devpts" | "cgroup" | "cgroup2" | "tracefs" | "debugfs"
        | "securityfs" | "pstore" | "bpf" | "autofs" | "configfs" | "fusectl" | "hugetlbfs"
        | "mqueue" | "binfmt_misc" | "efivarfs" | "rpc_pipefs" | "nsfs" | "selinuxfs" => None,
        _ => Some(false),
    }
}

#[cfg(target_os = "macos")]
pub fn dated(path: &Path) -> Option<bool> {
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
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return Some(false);
    };
    let mut out = std::mem::MaybeUninit::<Mounted>::zeroed();
    // The path is NUL terminated and the buffer has the size the call fills.
    if unsafe { statfs(path.as_ptr(), out.as_mut_ptr()) } != 0 {
        return Some(false);
    }
    let kind = unsafe { out.assume_init() }.kind;
    let kind = &kind[..kind.iter().position(|&b| b == 0).unwrap_or(0)];
    match kind {
        b"apfs" | b"hfs" => Some(true),
        b"devfs" | b"autofs" => None,
        _ => Some(false),
    }
}

#[cfg(windows)]
pub fn dated(path: &Path) -> Option<bool> {
    Some(volume(path).is_some_and(|(_, kind)| matches!(kind.as_str(), "NTFS" | "ReFS")))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn dated(_: &Path) -> Option<bool> {
    Some(false)
}

/// The mechanical disk under a folder, when there is one. Two volumes on
/// the same platters are scanned in turn so their heads do not fight. A
/// virtual disk often claims to spin. One that also takes discards does not.
#[cfg(target_os = "linux")]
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

#[cfg(not(any(target_os = "linux", windows)))]
pub fn spindle(_: &Path) -> Option<u64> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::Path;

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
