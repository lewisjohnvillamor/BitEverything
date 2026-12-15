//! Replay NTFS metadata changes after the recursive watcher is attached.
//! The journal is read only. A gap or unsupported record triggers a full walk.
use biteverything::index::{Settings, Snapshot};
use std::sync::Arc;

#[cfg(not(windows))]
pub fn checkpoint(_: &Settings) -> Option<[u64; 2]> {
    None
}
#[cfg(not(windows))]
pub fn replay(_: &Settings, _: [u64; 2], _: Arc<Snapshot>) -> Option<Arc<Snapshot>> {
    None
}
#[cfg(windows)]
pub use ntfs::{checkpoint, replay};

#[cfg(any(windows, test))]
#[derive(Default)]
struct Changes {
    parents: std::collections::HashSet<u64>,
    moved: std::collections::HashSet<u64>,
}

#[cfg(any(windows, test))]
impl Changes {
    // V2 fixed fields are little-endian. We need only file and parent references.
    fn batch(&mut self, buf: &[u8], start: i64) -> Option<i64> {
        let next = i64::from_le_bytes(buf.get(..8)?.try_into().ok()?);
        if next <= start {
            return None;
        }
        let mut records = &buf[8..];
        while !records.is_empty() {
            let n = u32::from_le_bytes(records.get(..4)?.try_into().ok()?) as usize;
            if n < 60 || !n.is_multiple_of(8) {
                return None;
            }
            let (record, tail) = records.split_at_checked(n)?;
            if record[4..6] != 2u16.to_le_bytes() {
                return None;
            }
            let id = u64::from_le_bytes(record[8..16].try_into().ok()?);
            let parent = u64::from_le_bytes(record[16..24].try_into().ok()?);
            let usn = i64::from_le_bytes(record[24..32].try_into().ok()?);
            let reason = u32::from_le_bytes(record[40..44].try_into().ok()?);
            let attrs = u32::from_le_bytes(record[52..56].try_into().ok()?);
            // Multiple links can change metadata in a second parent. Never infer
            // completeness from a truncated, redacted or unsupported batch.
            if id == 0 || parent == 0 || usn < start || usn >= next || reason & 0x10000 != 0 {
                return None;
            }
            self.parents.insert(parent);
            if attrs & 0x10 != 0
                && reason & (0x100 | 0x200 | 0x1000 | 0x2000 | 0x100000 | 0x800) != 0
            {
                self.moved.insert(id);
            }
            if self.parents.len() + self.moved.len() > 65536 {
                return None;
            }
            records = tail;
        }
        Some(next)
    }
}

#[cfg(windows)]
mod ntfs {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::{Component, Path, Prefix},
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            GetFileInformationByHandle,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V1, USN_JOURNAL_DATA_V0,
            },
        },
    };

    fn open(settings: &Settings) -> Option<(File, u32)> {
        let [root] = settings.roots.as_slice() else {
            return None;
        };
        let Component::Prefix(prefix) = root.components().next()? else {
            return None;
        };
        let Prefix::Disk(drive) = prefix.kind() else {
            return None;
        };
        let path = format!(r"\\.\{}:", drive as char);
        if let Ok(file) = OpenOptions::new().read(true).share_mode(7).open(&path) {
            return Some((file, FSCTL_READ_USN_JOURNAL));
        }
        let file = OpenOptions::new()
            .access_mode(0)
            .share_mode(7)
            .open(path)
            .ok()?;
        Some((file, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL))
    }
    fn info(volume: &File) -> Option<USN_JOURNAL_DATA_V0> {
        let mut data = USN_JOURNAL_DATA_V0::default();
        let mut bytes = 0;
        // Synchronous call, file and typed buffer valid until return.
        let ok = unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                (&mut data as *mut USN_JOURNAL_DATA_V0).cast(),
                std::mem::size_of_val(&data) as u32,
                &mut bytes,
                null_mut(),
            )
        };
        (ok != 0 && bytes >= 32 && data.UsnJournalID != 0 && data.NextUsn > 0).then_some(data)
    }
    pub fn checkpoint(settings: &Settings) -> Option<[u64; 2]> {
        let data = info(&open(settings)?.0)?;
        Some([data.UsnJournalID, data.NextUsn as u64])
    }
    fn reference(path: &Path) -> Option<u64> {
        let dir = OpenOptions::new()
            .access_mode(1)
            .share_mode(7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let mut metadata = BY_HANDLE_FILE_INFORMATION::default();
        // The owned handle is live and metadata is a writable output struct.
        if unsafe { GetFileInformationByHandle(dir.as_raw_handle(), &mut metadata) } == 0
            || metadata.dwFileAttributes & 0x410 != 0x10
        {
            return None;
        }
        Some(((metadata.nFileIndexHigh as u64) << 32) | metadata.nFileIndexLow as u64)
    }
    fn read(settings: &Settings, stamp: [u64; 2]) -> Option<Changes> {
        let (volume, code) = open(settings)?;
        let data = info(&volume)?;
        let mut start = i64::try_from(stamp[1]).ok()?;
        if stamp[0] != data.UsnJournalID
            || start < data.FirstUsn.max(data.LowestValidUsn)
            || start > data.NextUsn
        {
            return None;
        }
        let mut changes = Changes::default();
        let mut buf = vec![0u8; 65536];
        for _ in 0..512 {
            if start >= data.NextUsn {
                return Some(changes);
            }
            let request = READ_USN_JOURNAL_DATA_V1 {
                StartUsn: start,
                ReasonMask: u32::MAX,
                UsnJournalID: stamp[0],
                MinMajorVersion: 2,
                MaxMajorVersion: 2,
                ..Default::default()
            };
            let mut bytes = 0;
            // No overlapped I/O. Windows receives exact buffer sizes and returns a
            // cursor followed by zero or more variable-length records.
            let ok = unsafe {
                DeviceIoControl(
                    volume.as_raw_handle(),
                    code,
                    (&request as *const READ_USN_JOURNAL_DATA_V1).cast(),
                    std::mem::size_of_val(&request) as u32,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut bytes,
                    null_mut(),
                )
            };
            if ok == 0 || bytes <= 8 {
                return None;
            }
            start = changes.batch(buf.get(..bytes as usize)?, start)?;
        }
        None
    }
    pub fn replay(
        settings: &Settings,
        stamp: [u64; 2],
        data: Arc<Snapshot>,
    ) -> Option<Arc<Snapshot>> {
        let changes = read(settings, stamp)?;
        if changes.parents.is_empty() {
            return Some(data);
        }
        let mut snapshot = Snapshot::default();
        let mut moved = std::collections::HashSet::new();
        for dir in &data.dirs {
            let Some(id) = reference(&dir.path) else {
                continue;
            };
            if changes.moved.contains(&id) {
                moved.insert(dir.path.clone());
                continue;
            }
            if !changes.parents.contains(&id) {
                snapshot.dirs.push(dir.clone());
            }
        }
        // A rename may replace a tree at the same path, including its descendants.
        snapshot
            .dirs
            .retain(|d| !d.path.ancestors().any(|p| moved.contains(p)));
        snapshot.count = snapshot.dirs.iter().map(|d| d.entries.len()).sum();
        Some(Arc::new(snapshot))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn journal_records() {
        let mut b = [0u8; 72];
        b[..8].copy_from_slice(&200i64.to_le_bytes());
        b[8] = 64;
        b[12] = 2;
        b[16] = 5;
        b[24] = 7;
        b[32] = 100;
        b[49] = 0x20;
        b[60] = 16;
        let mut changes = Changes::default();
        assert_eq!(changes.batch(&b, 99), Some(200));
        assert!(changes.parents.contains(&7));
        assert!(changes.moved.contains(&5));
        for n in 0..72 {
            if n != 8 {
                assert_eq!(changes.batch(&b[..n], 99), None)
            }
        }
        assert_eq!(changes.batch(&b, 200), None);
        b[12] = 3;
        assert_eq!(changes.batch(&b, 99), None);
        b[12] = 2;
        b[50] = 1;
        assert_eq!(changes.batch(&b, 99), None)
    }
    #[cfg(windows)]
    #[test]
    fn native_replay() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("bit-usn-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let settings = Settings {
            roots: vec![root.clone()],
            hidden: false,
            excluded: vec![],
        };
        if let Some(stamp) = checkpoint(&settings) {
            fs::write(root.join("new.txt"), b"change").unwrap();
            let mut data = Snapshot::default();
            data.dirs
                .push(Arc::new(biteverything::index::Directory::new(Arc::from(
                    root.clone(),
                ))));
            if let Some(result) = replay(&settings, stamp, Arc::new(data)) {
                assert!(result.dirs.is_empty());
                println!("USN replay detected changed directory");
            } else {
                println!("USN read unavailable, full scan required")
            }
        } else {
            println!("USN checkpoint unavailable, full scan required")
        }
        fs::remove_dir_all(root).unwrap();
    }
}
