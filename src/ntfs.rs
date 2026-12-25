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
    /// What happened, as the bits Windows defines.
    pub reason: u32,
}

impl Change {
    /// Whether anything the index holds can differ after this record.
    pub fn matters(&self) -> bool {
        self.reason & NAMES != 0 || (self.reason & CLOSE != 0 && self.reason & CONTENT != 0)
    }
}

// Reasons a record matters: a name appeared, vanished, moved or changed what
// it points at, or a file's size, date or attributes changed. The latter
// repeat while a file is written and are final once it is closed.
const NAMES: u32 = 0x100 | 0x200 | 0x1000 | 0x2000 | 0x1_0000 | 0x10_0000;
const CONTENT: u32 = 0x1 | 0x2 | 0x4 | 0x8000;
const CLOSE: u32 = 0x8000_0000;

/// Split one journal read into the position to continue from and its
/// records. Malformed input ends the records early.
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
            return Some(Change {
                usn: usn as i64,
                time: time as i64,
                id,
                parent,
                reason: reason as u32,
            });
        }
    });
    Some((i64::from_le_bytes(*next), records))
}

/// Follow a journal from `from` to `until`, where it stood when the turn
/// began, with `read` as `Volume::changes`. What is written meanwhile is for
/// the next turn, or a busy disk would never let this one end. Returns how
/// far it came and whether nothing went wrong on the way.
pub fn follow(
    mut from: i64,
    until: i64,
    stop: &std::sync::atomic::AtomicBool,
    mut read: impl FnMut(i64) -> std::io::Result<(i64, bool)>,
) -> (i64, bool) {
    while from < until && !stop.load(std::sync::atomic::Ordering::Relaxed) {
        match read(from) {
            Ok((next, more)) => {
                from = from.max(next);
                if !more {
                    break;
                }
            }
            Err(_) => return (from, false),
        }
    }
    (from, true)
}

/// What to do about a journal that could not be read.
#[derive(Debug, PartialEq)]
pub enum Mend {
    /// Try again from the same position.
    Again,
    /// Go on from this journal and position. What came before is lost.
    Anew(u64, i64),
    /// Do without a journal.
    Without,
}

// Turns are half a second apart.
const TRIES: u32 = 20;

/// `was` could not be read, now for the `tries`th time in a row. `now` is the
/// journal the volume, opened again, has and its newest position, and `holds`
/// whether that one can still be read from `was`.
pub fn mend(tries: u32, was: (u64, i64), now: Option<(u64, i64)>, holds: bool) -> Mend {
    match now {
        _ if tries >= 2 * TRIES => Mend::Without,
        Some((id, _)) if id == was.0 && holds && tries < TRIES => Mend::Again,
        Some((id, next)) => Mend::Anew(id, next),
        None if tries < TRIES => Mend::Again,
        None => Mend::Without,
    }
}

/// Where to go on from in the journal of a volume that is back, or None when
/// every folder has to be compared. `held` is the journal and the position its
/// folders were exact for when it went away, `now` the journal it has and its
/// newest position, and `holds` whether that one still has every record from
/// `held` on.
///
/// This is as safe as going on at a launch. Windows gives a journal its
/// number as it is made, so another volume, or one formatted or whose journal
/// was made anew, has another number. A position past the newest one means
/// the volume was set back to an earlier state. Another computer with Windows
/// writes to the same journal, and its changes are among the records. Other
/// systems write none, or do away with the journal. What they changed, and
/// the rare rest, such as an exact copy of a volume, only the folders
/// themselves can tell, so whoever goes on from here owes a comparison of
/// their times and then, for files rewritten in place, a reading of each.
pub fn resume(held: Option<(u64, i64)>, now: Option<(u64, i64)>, holds: bool) -> Option<i64> {
    let ((was, from), (id, newest)) = (held?, now?);
    (holds && id == was && from <= newest).then_some(from)
}

#[cfg(windows)]
pub use live::Volume;

#[cfg(windows)]
mod live {
    use super::{CLOSE, Change, NAMES, decode};

    const PAGE: i64 = 4096;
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
        sync::{Mutex, atomic::AtomicBool},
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
        mask: u32,
    ) -> io::Result<usize> {
        let input = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: from,
            ReasonMask: mask,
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
                        let (id, next) = (state.UsnJournalID, state.NextUsn);
                        if read(&way, &mut buffer, id, next, NAMES | CLOSE).is_ok() {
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

        // One read of the journal: the position to continue from and the
        // records from `from` on that carry any reason in `mask`.
        fn records(
            &mut self,
            id: u64,
            from: i64,
            mask: u32,
        ) -> io::Result<(i64, impl Iterator<Item = Change> + '_)> {
            let way = self.journal.as_ref().ok_or(io::ErrorKind::Unsupported)?;
            let got = read(way, &mut self.buffer, id, from, mask)?.min(size_of_val(&*self.buffer));
            // The buffer is initialised plain data at least `got` bytes long.
            let bytes = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast(), got) };
            Ok(decode(bytes).ok_or(io::ErrorKind::InvalidData)?)
        }

        /// Pass on the records after `from` that matter. Returns the position
        /// reached and whether more may be waiting.
        pub fn changes(
            &mut self,
            id: u64,
            from: i64,
            each: impl FnMut(Change),
        ) -> io::Result<(i64, bool)> {
            let (next, records) = self.records(id, from, NAMES | CLOSE)?;
            records.filter(Change::matters).for_each(each);
            Ok((next, next != from))
        }

        /// Where the journal stood `ago`: a position at or shortly before the
        /// first change recorded since then.
        pub fn since(&mut self, id: u64, ago: Duration) -> io::Result<i64> {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(ago);
            let time = (now.saturating_sub(ago).as_nanos() / 100) as i64 + EPOCH;
            let state = self.state().ok_or(io::ErrorKind::NotFound)?;
            let first = state.FirstUsn.max(state.LowestValidUsn);
            // Records never cross the journal's 4096-byte pages, so every
            // page starts with one, whose time can be read without the rest.
            // Halve the span of pages until the first written since then is
            // found.
            let start = (first + PAGE - 1) / PAGE;
            let (mut low, mut high) = (start, state.NextUsn / PAGE);
            while low < high {
                let middle = low + (high - low) / 2;
                let head = self.records(id, middle * PAGE, u32::MAX);
                match head.ok().and_then(|(_, mut records)| records.next()) {
                    Some(c) if c.usn == middle * PAGE && c.time >= time => high = middle,
                    Some(c) if c.usn == middle * PAGE => low = middle + 1,
                    // Not what a page should start with. Read the journal through.
                    _ => return self.walked(id, time),
                }
            }
            // The page before can end with records newer than its first.
            Ok(if low > start { (low - 1) * PAGE } else { first })
        }

        // The position of the first change that matters recorded at or after
        // `time`, found by reading every record.
        fn walked(&mut self, id: u64, time: i64) -> io::Result<i64> {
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
            threads: usize,
        ) -> Option<(Vec<Directory>, usize)> {
            let id = stamp(root)?.id;
            // Reading beneath the filesystem is an administrator's right.
            let raw = Raw(
                root,
                &self.device,
                Mutex::new(vec![open(&self.device, GENERIC_READ, 0).ok()?]),
            );
            mft::survey(&raw, root, id, settings, stop, threads).ok()
        }
    }

    // A volume read from several threads. Windows completes one read at a
    // time on a handle, so each thread borrows a handle of its own.
    // The location comes first, whose drive may be ejected meanwhile.
    struct Raw<'a>(&'a Path, &'a Path, Mutex<Vec<File>>);

    impl mft::Source for Raw<'_> {
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
            if crate::eject::leaving(self.0) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let spare = self.2.lock().unwrap().pop();
            let file = match spare {
                Some(file) => file,
                None => open(self.1, GENERIC_READ, 0)?,
            };
            let read = file.read_at(offset, buf);
            self.2.lock().unwrap().push(file);
            read
        }
    }
}

/// Only Windows hands out what this module reads.
#[cfg(not(any(windows, test)))]
pub enum Volume {}

#[cfg(not(any(windows, test)))]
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
        _: usize,
    ) -> Option<(Vec<crate::index::Directory>, usize)> {
        match *self {}
    }
}

#[cfg(all(test, not(windows)))]
pub use made::Volume;

/// A journal a test writes itself, so that what follows one can be tested
/// where there is none.
#[cfg(all(test, not(windows)))]
pub mod made {
    use super::{Change, NAMES};
    use std::{
        io,
        path::{Path, PathBuf},
        sync::Mutex,
        time::Duration,
    };

    pub struct Journal {
        /// The top folder of the volume it is on.
        pub root: PathBuf,
        pub id: u64,
        /// The oldest position still held, and the folder each record names,
        /// by its position.
        pub first: i64,
        pub records: Vec<u64>,
    }

    pub static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);

    /// Write down that something in `folder` changed.
    pub fn record(folder: &Path) {
        let folder = std::fs::symlink_metadata(folder).unwrap();
        let id = std::os::unix::fs::MetadataExt::ino(&folder);
        let mut journal = JOURNAL.lock().unwrap();
        journal.as_mut().unwrap().records.push(id);
    }

    pub struct Volume;

    // What `ask` finds out from the journal, if its volume is there.
    fn with<T>(ask: impl FnOnce(&Journal) -> T) -> Option<T> {
        // A test that failed must not take the others with it.
        let journal = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
        journal.as_ref().filter(|j| j.root.exists()).map(ask)
    }

    impl Volume {
        pub fn open(root: &Path) -> Option<Self> {
            with(|j| root.starts_with(&j.root))?.then_some(Self)
        }
        pub fn journal(&self) -> Option<(u64, i64)> {
            with(|j| (j.id, j.records.len() as i64))
        }
        pub fn holds(&self, id: u64, from: i64) -> bool {
            let newest = |j: &Journal| j.records.len() as i64;
            with(|j| id == j.id && (j.first..=newest(j)).contains(&from)) == Some(true)
        }
        pub fn changes(
            &mut self,
            id: u64,
            from: i64,
            mut each: impl FnMut(Change),
        ) -> io::Result<(i64, bool)> {
            if !self.holds(id, from) {
                return Err(io::ErrorKind::NotFound.into());
            }
            let records = with(|j| j.records[from as usize..].to_vec()).unwrap_or_default();
            let next = from + records.len() as i64;
            for (usn, parent) in (from..).zip(records) {
                each(Change {
                    usn,
                    time: 0,
                    id: 0,
                    parent,
                    reason: NAMES,
                });
            }
            Ok((next, false))
        }
        pub fn since(&mut self, _: u64, _: Duration) -> io::Result<i64> {
            Err(io::ErrorKind::Unsupported.into())
        }
        pub fn survey(
            &self,
            _: &Path,
            _: &crate::index::Settings,
            _: &std::sync::atomic::AtomicBool,
            _: usize,
        ) -> Option<(Vec<crate::index::Directory>, usize)> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io, sync::atomic::AtomicBool};

    #[test]
    fn a_turn_ends_where_the_journal_stood_when_it_began() {
        let stop = AtomicBool::new(false);
        // Something writes as fast as it is read.
        let reads = Cell::new(0);
        let read = |from: i64| {
            reads.set(reads.get() + 1);
            Ok((from + 10, true))
        };
        assert_eq!(follow(5, 100, &stop, read), (105, true));
        assert_eq!(reads.get(), 10);
        // Nothing new, nothing read.
        assert_eq!(follow(105, 105, &stop, read), (105, true));
        assert_eq!(reads.get(), 10);
        assert_eq!(follow(5, 100, &stop, |f| Ok((f, false))), (5, true));
        // What was read before an error counts.
        let fails = |from: i64| match from {
            25 => Err(io::ErrorKind::Other.into()),
            _ => Ok((from + 10, true)),
        };
        assert_eq!(follow(5, 100, &stop, fails), (25, false));
    }

    #[test]
    fn a_volume_that_is_back_goes_on_only_in_its_own_journal() {
        let (held, now) = (Some((1, 50)), Some((1, 90)));
        assert_eq!(resume(held, now, true), Some(50));
        assert_eq!(resume(held, held, true), Some(50));
        // The records in between are gone.
        assert_eq!(resume(held, now, false), None);
        // Another volume or another journal, or one set back.
        assert_eq!(resume(held, Some((2, 90)), true), None);
        assert_eq!(resume(held, Some((1, 40)), true), None);
        // It was not exact when it went, or its journal cannot be read.
        assert_eq!(resume(None, now, true), None);
        assert_eq!(resume(held, None, true), None);
    }

    #[test]
    fn a_journal_is_given_up_only_when_it_stays_away() {
        let was = (1, 50);
        // An error that passes.
        assert_eq!(mend(1, was, Some((1, 90)), true), Mend::Again);
        assert_eq!(mend(1, was, None, false), Mend::Again);
        // It outran us, or was made anew: nothing before now can be had.
        assert_eq!(mend(1, was, Some((1, 90)), false), Mend::Anew(1, 90));
        assert_eq!(mend(1, was, Some((2, 9)), false), Mend::Anew(2, 9));
        // A stretch that cannot be read is stepped over.
        assert_eq!(mend(TRIES, was, Some((1, 90)), true), Mend::Anew(1, 90));
        assert_eq!(mend(TRIES, was, None, false), Mend::Without);
        assert_eq!(mend(2 * TRIES, was, Some((1, 90)), true), Mend::Without);
    }
}
