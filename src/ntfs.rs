//! NTFS logs every change on a volume to a journal any process may follow,
//! and keeps one record per file in a table an administrator may read whole.
//! Following the journal turns a rescan at each launch into a replay of what
//! changed. Reading the table turns a visit to every folder into one
//! sequential read.

/// One journal record, reduced to what the index acts on. Windows withholds
/// names from processes without administrator rights, so a record only says
/// which folders to list again.
pub struct Change {
    /// Where the record sits in the journal.
    pub usn: i64,
    /// When it was written, in 100 ns ticks since 1601.
    pub time: i64,
    /// File reference of what changed.
    pub id: u64,
    /// File reference of the folder holding its name.
    pub parent: u64,
}

// Reasons a record matters: a name appeared, vanished, moved or changed what
// it points at, or a file's size, date or attributes changed. The latter
// repeat while a file is written and are final once it is closed.
const NAMES: u32 = 0x100 | 0x200 | 0x1000 | 0x2000 | 0x1_0000 | 0x10_0000;
const CONTENT: u32 = 0x1 | 0x2 | 0x4 | 0x8000;
const CLOSE: u32 = 0x8000_0000;

/// Split one journal read into the position to continue from and the records
/// worth acting on. Malformed input ends the records early.
pub fn decode(buffer: &[u8]) -> Option<(i64, impl Iterator<Item = Change> + '_)> {
    let (next, mut rest) = buffer.split_first_chunk::<8>()?;
    let records = std::iter::from_fn(move || {
        loop {
            let len = u32::from_le_bytes(*rest.first_chunk()?) as usize;
            let record = rest.get(..len).filter(|_| len >= 8)?;
            // Records start on 8-byte boundaries.
            rest = rest.get(len.next_multiple_of(8)..).unwrap_or(&[]);
            let at = |i: usize| Some(u64::from_le_bytes(*record.get(i..)?.first_chunk()?));
            // Version 3 widens both references to 128 bits. NTFS fills the low 64.
            let (parent, usn) = match u16::from_le_bytes([record[4], record[5]]) {
                2 => (16, 24),
                3 => (24, 40),
                _ => continue,
            };
            let (Some(id), Some(parent), Some(usn), Some(time), Some(reason)) =
                (at(8), at(parent), at(usn), at(usn + 8), at(usn + 16))
            else {
                continue;
            };
            let reason = reason as u32;
            if reason & NAMES != 0 || (reason & CLOSE != 0 && reason & CONTENT != 0) {
                return Some(Change {
                    usn: usn as i64,
                    time: time as i64,
                    id,
                    parent,
                });
            }
        }
    });
    Some((i64::from_le_bytes(*next), records))
}

#[cfg(windows)]
pub use live::Volume;

#[cfg(windows)]
mod live {
    use super::{CLOSE, Change, NAMES, decode};
    use crate::{
        index::{Directory, Settings},
        mft,
        system::*,
    };
    use std::{
        fs::File,
        io,
        os::windows::io::AsRawHandle,
        path::{Path, PathBuf},
        sync::atomic::AtomicBool,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    /// An NTFS volume and whatever this process is allowed to read of it.
    pub struct Volume {
        // The volume beneath its filesystem, as `\\?\Volume{...}`.
        device: PathBuf,
        // A handle the journal answers on, with the read call and the input
        // form that this system and this process's rights accept.
        journal: Option<(File, u32, bool)>,
        // Journal reads land here. Records are aligned to 8 bytes.
        buffer: Vec<u64>,
    }

    fn read(
        (file, code, ranged): &(File, u32, bool),
        buffer: &mut [u64],
        id: u64,
        from: i64,
    ) -> io::Result<usize> {
        let input = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: from,
            ReasonMask: NAMES | CLOSE,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: id,
            MinMajorVersion: 2,
            MaxMajorVersion: 3,
        };
        // Older systems take the same input without its closing version range.
        let size = if *ranged {
            size_of::<READ_USN_JOURNAL_DATA_V1>()
        } else {
            size_of::<READ_USN_JOURNAL_DATA_V0>()
        };
        let mut got = 0;
        // Both buffers are plain data of the stated sizes and outlive the call.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle() as HANDLE,
                *code,
                (&raw const input).cast(),
                size as u32,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer) as u32,
                &mut got,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(got as usize)
    }

    impl Volume {
        pub fn open(root: &Path) -> Option<Self> {
            let (name, kind) = volume(root)?;
            if kind != "NTFS" {
                return None;
            }
            // With its closing separator the name is the volume's top folder,
            // without it the volume itself.
            let device = PathBuf::from(name.strip_suffix('\\')?);
            let folder = PathBuf::from(&name);
            let mut buffer = vec![0; 8192];
            let mut journal = None;
            // Which handle and which call the journal answers to depends on
            // the Windows version and on administrator rights, so ask each
            // for the newest position until one replies.
            'found: for (path, access) in [(&device, FILE_TRAVERSE), (&folder, GENERIC_READ)] {
                let Ok(file) = open(path, access, FILE_FLAG_BACKUP_SEMANTICS) else {
                    continue;
                };
                let state: Option<USN_JOURNAL_DATA_V0> = ask(&file, FSCTL_QUERY_USN_JOURNAL, &());
                let Some(state) = state else {
                    continue;
                };
                let mut way = (file, 0, false);
                for code in [FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL] {
                    for ranged in [true, false] {
                        (way.1, way.2) = (code, ranged);
                        if read(&way, &mut buffer, state.UsnJournalID, state.NextUsn).is_ok() {
                            journal = Some(way);
                            break 'found;
                        }
                    }
                }
            }
            Some(Self {
                device,
                journal,
                buffer,
            })
        }

        fn state(&self) -> Option<USN_JOURNAL_DATA_V0> {
            ask(&self.journal.as_ref()?.0, FSCTL_QUERY_USN_JOURNAL, &())
        }

        /// The journal's identity and the position after its newest record.
        pub fn journal(&self) -> Option<(u64, i64)> {
            self.state().map(|s| (s.UsnJournalID, s.NextUsn))
        }

        /// Whether journal `id` still holds every record from `from` onward.
        pub fn holds(&self, id: u64, from: i64) -> bool {
            self.state().is_some_and(|s| {
                s.UsnJournalID == id
                    && (s.FirstUsn.max(s.LowestValidUsn)..=s.NextUsn).contains(&from)
            })
        }

        /// Pass on the records after `from`. Returns the position reached
        /// and whether more may be waiting.
        pub fn changes(
            &mut self,
            id: u64,
            from: i64,
            each: impl FnMut(Change),
        ) -> io::Result<(i64, bool)> {
            let way = self.journal.as_ref().ok_or(io::ErrorKind::Unsupported)?;
            let got = read(way, &mut self.buffer, id, from)?.min(size_of_val(&*self.buffer));
            // The buffer is initialised plain data at least `got` bytes long.
            let bytes = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast(), got) };
            let (next, records) = decode(bytes).ok_or(io::ErrorKind::InvalidData)?;
            records.for_each(each);
            Ok((next, next != from))
        }

        /// Where the journal stood `ago`: the position of the first change
        /// recorded since then.
        pub fn since(&mut self, id: u64, ago: Duration) -> io::Result<i64> {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(ago);
            let time = (now.saturating_sub(ago).as_nanos() / 100) as i64 + EPOCH;
            let mut from = 0;
            loop {
                let mut first = None;
                let (next, more) = self.changes(id, from, |c| {
                    if first.is_none() && c.time >= time {
                        first = Some(c.usn);
                    }
                })?;
                match first {
                    Some(usn) => return Ok(usn),
                    None if !more => return Ok(next),
                    None => from = next,
                }
            }
        }

        /// Read the whole file table and lay out the folders beneath `root`.
        pub fn survey(
            &self,
            root: &Path,
            settings: &Settings,
            stop: &AtomicBool,
        ) -> Option<(Vec<Directory>, usize)> {
            let id = stamp(root)?.id;
            // Reading beneath the filesystem is an administrator's right.
            let raw = open(&self.device, GENERIC_READ, 0).ok()?;
            mft::survey(&raw, root, id, settings, stop).ok()
        }
    }
}

/// Only Windows hands out what this module reads.
#[cfg(not(windows))]
pub enum Volume {}

#[cfg(not(windows))]
impl Volume {
    pub fn open(_: &std::path::Path) -> Option<Self> {
        None
    }
    pub fn journal(&self) -> Option<(u64, i64)> {
        match *self {}
    }
    pub fn holds(&self, _: u64, _: i64) -> bool {
        match *self {}
    }
    pub fn changes(
        &mut self,
        _: u64,
        _: i64,
        _: impl FnMut(Change),
    ) -> std::io::Result<(i64, bool)> {
        match *self {}
    }
    pub fn since(&mut self, _: u64, _: std::time::Duration) -> std::io::Result<i64> {
        match *self {}
    }
    pub fn survey(
        &self,
        _: &std::path::Path,
        _: &crate::index::Settings,
        _: &std::sync::atomic::AtomicBool,
    ) -> Option<(Vec<crate::index::Directory>, usize)> {
        match *self {}
    }
}
