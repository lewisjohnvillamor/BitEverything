//! The words recognised in pictures, in one file beside the index.
//!
//! The file is a header and then one frame a picture, each with a check of
//! its own, added at the end. In memory there are only 24 bytes a picture.
//! The words stay on the disk and are read when a search asks for them. A
//! picture that goes has its frame blanked where it lies, so its words are
//! gone at once, and the file is written anew when much of it is blank.
//!
//! What is in the file is not trusted: a frame that is not sound counts as
//! not there, and its picture is read again.
use crate::store::{self, Claim, sum};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

/// How the file starts. A search inside files passes over one that does.
pub const MAGIC: &[u8; 8] = b"BitEvWrd";
const VERSION: u32 = 1;
const HEADER: usize = 32;
/// The largest the file gets. Then no more pictures are taken.
pub const MOST: u64 = 256 << 20;
/// The most words kept of one picture, in bytes.
pub const MOST_WORDS: usize = 16 << 10;

// Before each frame's payload: its length in 4 bytes and its sum in 8.
const HEAD: usize = 12;
// In a payload before the path: what was found, the key, the file, the size
// and time of the picture and the length of the path. The words follow the
// path.
const FIXED: usize = 37;
const MOST_PAYLOAD: usize = 128 << 10;

// How much has to be of no use before a full file is written anew for it. For
// less, one near its limit would be written over and over.
const LEAST_WASTE: u64 = 1 << 20;
// The same for once after each start, as what was due is not kept: a small
// folder may have been taken off the list just before the app was closed.
const LEAST_AT_START: u64 = 1 << 16;

// The most earlier frames blanked one by one when opening. A crash leaves one
// or two. Of a file with more it is quicker to write a new one.
const MOST_LEFT: usize = 1000;

// What a payload starts with.
const WORDS: u8 = 0;
const NOTHING: u8 = 1;
const UNREADABLE: u8 = 2;
const BLANK: u8 = 3;

/// A picture as the index tells of it. One that was changed has another key,
/// so words found by key are never those of an earlier picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(u64);

impl Key {
    /// `path` as the index spells it, `size` and `modified` as its `Entry`
    /// has them.
    pub fn new(path: &Path, size: u64, modified: i64) -> Self {
        let mut of = path.as_os_str().as_encoded_bytes().to_vec();
        of.push(0);
        of.extend_from_slice(&size.to_le_bytes());
        of.extend_from_slice(&modified.to_le_bytes());
        Self(sum(&of))
    }
}

/// What reading a picture came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found<'a> {
    Words(&'a str),
    Nothing,
    Unreadable,
}

// One picture. `place` is where its frame starts, the length of its payload
// in 18 bits and what was found in 2.
#[derive(Clone, Copy)]
struct Row {
    key: u64,
    file: u64,
    place: u64,
}

impl Row {
    fn new(frame: &Frame, at: u64, len: usize) -> Self {
        Self {
            key: frame.key,
            file: frame.file,
            place: at << 20 | (len as u64) << 2 | u64::from(frame.kind),
        }
    }
    fn at(&self) -> u64 {
        self.place >> 20
    }
    fn len(&self) -> usize {
        (self.place >> 2) as usize & 0x3ffff
    }
    fn size(&self) -> u64 {
        (HEAD + self.len()) as u64
    }
    fn kind(&self) -> u8 {
        self.place as u8 & 3
    }
}

struct Frame<'a> {
    kind: u8,
    key: u64,
    file: u64,
    size: u64,
    modified: i64,
    path: &'a str,
    words: &'a str,
}

impl<'a> Frame<'a> {
    fn parse(payload: &'a [u8]) -> Option<Self> {
        let (fixed, rest) = payload.split_at_checked(FIXED)?;
        let number = |at: usize| u64::from_le_bytes(fixed[at..at + 8].try_into().unwrap());
        let len = u32::from_le_bytes(fixed[33..].try_into().unwrap());
        let (path, words) = rest.split_at_checked(len as usize)?;
        Some(Self {
            kind: Some(fixed[0]).filter(|&k| k < BLANK)?,
            key: number(1),
            file: number(9),
            size: number(17),
            modified: number(25) as i64,
            path: std::str::from_utf8(path).ok()?,
            words: std::str::from_utf8(words).ok()?,
        })
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = vec![0; HEAD];
        out.push(self.kind);
        out.extend_from_slice(&self.key.to_le_bytes());
        out.extend_from_slice(&self.file.to_le_bytes());
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.modified.to_le_bytes());
        out.extend_from_slice(&(self.path.len() as u32).to_le_bytes());
        out.extend_from_slice(self.path.as_bytes());
        out.extend_from_slice(self.words.as_bytes());
        seal(&mut out);
        out
    }
}

// Fill in the length and sum before a payload.
fn seal(frame: &mut [u8]) {
    let (head, payload) = frame.split_at_mut(HEAD);
    head[..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    head[4..].copy_from_slice(&sum(payload).to_le_bytes());
}

// The payload's length and sum, as the bytes before it say.
fn head(bytes: &[u8]) -> (usize, u64) {
    (
        u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize,
        u64::from_le_bytes(bytes[4..HEAD].try_into().unwrap()),
    )
}

fn header() -> [u8; HEADER] {
    let mut out = [0; HEADER];
    out[..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&VERSION.to_le_bytes());
    let check = sum(&out[..24]);
    out[24..].copy_from_slice(&check.to_le_bytes());
    out
}

#[derive(Default)]
struct Held {
    // None once closed, and while there is no file to be had.
    file: Option<File>,
    // The right to write, which only one program has at a time.
    claim: Option<Claim>,
    closed: bool,
    // In the order of their keys.
    rows: Vec<Row>,
    // Where the last frame ends, and how much before that is of no use.
    end: u64,
    waste: u64,
    // How much was added since the file was last in the order of the paths.
    // Pictures are read newest first, so a search would go back and forth.
    loose: u64,
    // To be written anew whatever the waste.
    due: bool,
    // Frames of pictures that are gone, but which could not be blanked, and
    // whether words that should be gone may be in other places too. Tried
    // again until they are gone.
    left: Vec<Row>,
    unclean: bool,
    // How much was waste or loose when writing anew last failed. Only to be
    // tidy, it is not tried again for as little: on a full disk it would
    // fail every time.
    failed: u64,
    // As a disk that takes no blank frames.
    #[cfg(test)]
    stuck: bool,
}

impl Held {
    // Walk the file once. What follows the last sound frame, as a crash
    // leaves it, is cut off.
    fn load(file: File, claim: Claim) -> io::Result<Self> {
        let mut held = Self {
            claim: Some(claim),
            end: HEADER as u64,
            ..Self::default()
        };
        let total = file.metadata()?.len();
        let mut from = BufReader::with_capacity(1 << 18, &file);
        let mut payload = vec![0; HEADER];
        if total < HEADER as u64 || {
            from.read_exact(&mut payload)?;
            payload != header()
        } {
            file.set_len(0)?;
            write_at(&file, &header(), 0)?;
            held.file = Some(file);
            return Ok(held);
        }
        let last = total.min(MOST);
        let mut at = held.end;
        let mut furthest = String::new();
        while at + HEAD as u64 <= last {
            let mut start = [0; HEAD];
            from.read_exact(&mut start)?;
            let (len, check) = head(&start);
            let size = (HEAD + len) as u64;
            if len > MOST_PAYLOAD || at + size > last {
                break;
            }
            payload.resize(len, 0);
            from.read_exact(&mut payload)?;
            let sound = sum(&payload) == check;
            let frame = Frame::parse(&payload).filter(|_| sound);
            if frame.is_some() || sound && payload.first() == Some(&BLANK) {
                // A frame that is not sound with a sound one after it was
                // damaged, or its blanking was cut short. Words may be left
                // in it.
                if at > held.end {
                    held.waste += at - held.end;
                    held.unclean = true;
                }
                match frame {
                    Some(frame) => {
                        held.rows.push(Row::new(&frame, at, len));
                        if frame.path < furthest.as_str() {
                            held.loose += size;
                        } else {
                            furthest.clear();
                            furthest.push_str(frame.path);
                        }
                    }
                    None => held.waste += size,
                }
                held.end = at + size;
            }
            at += size;
        }
        if total > held.end {
            file.set_len(held.end)?;
        }
        held.file = Some(file);
        // Of two frames for one picture the later counts.
        held.rows.sort_unstable_by_key(|r| (r.key, r.place));
        let (rows, left, waste) = (&mut held.rows, &mut held.left, &mut held.waste);
        rows.dedup_by(|later, earlier| {
            let same = later.key == earlier.key;
            if same {
                let old = std::mem::replace(earlier, *later);
                *waste += old.size();
                if left.len() <= MOST_LEFT {
                    left.push(old);
                }
            }
            same
        });
        rows.shrink_to_fit();
        if left.len() > MOST_LEFT {
            held.left = vec![];
            held.unclean = true;
        }
        held.due = held.end + MOST_PAYLOAD as u64 > MOST && held.waste >= LEAST_AT_START;
        Ok(held)
    }

    fn find(&self, key: Key) -> Result<usize, usize> {
        self.rows.binary_search_by_key(&key.0, |r| r.key)
    }

    fn file(&self) -> io::Result<&File> {
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::other("The saved words are not open."))
    }

    // The whole frame of `row` into `buffer`, if it is still as written.
    fn read(&self, row: &Row, buffer: &mut Vec<u8>) -> Option<()> {
        buffer.resize(HEAD + row.len(), 0);
        read_at(self.file.as_ref()?, buffer, row.at()).ok()?;
        (head(buffer) == (row.len(), sum(&buffer[HEAD..]))).then_some(())
    }

    fn blank(&self, row: &Row) -> io::Result<()> {
        let mut frame = vec![0; HEAD + row.len()];
        frame[HEAD] = BLANK;
        seal(&mut frame);
        #[cfg(test)]
        if self.stuck {
            return Err(io::ErrorKind::StorageFull.into());
        }
        write_at(self.file()?, &frame, row.at())
    }
}

/// The saved words. Shared between the thread that reads pictures, which
/// calls what changes the file, and searches, which only wait for a change in
/// memory and never for one on the disk.
pub struct Words {
    path: PathBuf,
    // Held by whoever changes the file, for as long as that takes. Taken
    // before `held`.
    writing: Mutex<()>,
    held: RwLock<Held>,
    stop: AtomicBool,
    revision: AtomicU64,
    // Called after each change, and never to ask anything of the words.
    watch: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

// The very same ones, and not only as many words.
impl PartialEq for Words {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Words {
    /// Open the words kept at `path`, or begin with none. Fails while another
    /// program has them open. Reads the whole file, so not for the window's
    /// own thread.
    pub fn open(path: &Path) -> io::Result<Self> {
        let words = Self {
            path: path.to_owned(),
            writing: Mutex::new(()),
            held: RwLock::default(),
            stop: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            watch: OnceLock::new(),
        };
        words.begin()?;
        Ok(words)
    }

    /// Calls `tell` for each change from now on, just before it can be seen.
    /// It must be quick and not ask the words anything. Only the first one
    /// that is set counts.
    pub fn watch(&self, tell: impl Fn() + Send + Sync + 'static) {
        let _ = self.watch.set(Box::new(tell));
    }

    // Take what is at `path`, or begin with none. Until that is done nothing
    // is found or taken.
    fn begin(&self) -> io::Result<()> {
        // The claim goes first: it may be on a lock file that was deleted,
        // which keeps nobody out.
        *self.change() = Held::default();
        let claim = store::claim(&self.path)?;
        let held = Held::load(open(&self.path)?, claim)?;
        *self.change() = held;
        // Both are tried again by `sync`.
        if self.clean().is_err() || self.read().unclean {
            let _ = self.rewrite();
        }
        Ok(())
    }

    /// Whether `within` finds what it looks for in the words of a picture, by
    /// its path, size and time as in the index. None if the picture was not
    /// read, or was changed since. `buffer` is memory to keep between calls.
    pub fn holds(
        &self,
        path: &Path,
        size: u64,
        modified: i64,
        buffer: &mut Vec<u8>,
        cancel: &dyn Fn() -> bool,
        within: impl FnOnce(&str) -> bool,
    ) -> Option<bool> {
        {
            let held = self.read();
            let row = held.rows[held.find(Key::new(path, size, modified)).ok()?];
            if row.kind() != WORDS || cancel() {
                return Some(false);
            }
            held.read(&row, buffer)?;
        }
        let frame = Frame::parse(&buffer[HEAD..])?;
        (Path::new(frame.path) == path).then(|| within(frame.words))
    }

    /// Whether a picture was read, and if so whether it could be.
    pub fn known(&self, key: Key) -> Option<bool> {
        let held = self.read();
        let at = held.find(key).ok()?;
        Some(held.rows[at].kind() != UNREADABLE)
    }

    /// Goes up with every change to the words. While it stays, they are what
    /// they were.
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Relaxed)
    }

    /// How many pictures were read.
    pub fn len(&self) -> usize {
        self.read().rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How large the file is.
    pub fn bytes(&self) -> u64 {
        self.read().end
    }

    /// Keep what was found in a picture. `file` is its `identity`, taken
    /// before it was read. False when the file has no room left. On an error
    /// the file is as it was.
    pub fn add(
        &self,
        path: &Path,
        size: u64,
        modified: i64,
        file: Option<u64>,
        found: Found,
    ) -> io::Result<bool> {
        let (kind, words) = match found {
            Found::Words(words) if !words.trim().is_empty() => (WORDS, words),
            Found::Unreadable => (UNREADABLE, ""),
            _ => (NOTHING, ""),
        };
        let _writing = self.write_to_file();
        self.append(&Frame {
            kind,
            key: Key::new(path, size, modified).0,
            file: file.unwrap_or(0),
            size,
            modified,
            // The index has no such names either.
            path: path.to_str().ok_or(io::ErrorKind::InvalidInput)?,
            words: &words[..words.floor_char_boundary(MOST_WORDS)],
        })
    }

    /// Give a picture the words it had under another name or in another
    /// folder. False if its `identity` is not known.
    pub fn carry(&self, path: &Path, size: u64, modified: i64, file: u64) -> io::Result<bool> {
        let _writing = self.write_to_file();
        let mut buffer = vec![];
        {
            let held = self.read();
            let Some(row) = held.rows.iter().find(|r| file != 0 && r.file == file) else {
                return Ok(false);
            };
            if held.read(row, &mut buffer).is_none() {
                return Ok(false);
            }
        }
        let Some(old) = Frame::parse(&buffer[HEAD..]) else {
            return Ok(false);
        };
        self.append(&Frame {
            key: Key::new(path, size, modified).0,
            size,
            modified,
            path: path.to_str().ok_or(io::ErrorKind::InvalidInput)?,
            ..old
        })
    }

    fn append(&self, frame: &Frame) -> io::Result<bool> {
        let bytes = frame.bytes();
        if bytes.len() > HEAD + MOST_PAYLOAD {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let size = bytes.len() as u64;
        let full = |h: &Held| h.end + size > MOST;
        // When a folder was taken off the list, for however little that gives:
        // to be told to do so and then see nothing go on would be a riddle.
        // That happens once, as `due` ends with it.
        let room = {
            let held = self.read();
            let fits = held.end - held.waste + size <= MOST;
            let worth = held.due || held.waste >= LEAST_WASTE;
            // Not again for every picture where the disk has no room for it.
            let may = held.waste + held.loose >= held.failed * 2;
            full(&held) && fits && worth && may
        };
        if room {
            self.rewrite()?;
        }
        let end = {
            let held = self.read();
            if full(&held) {
                return Ok(false);
            }
            let file = held.file()?;
            if let Err(error) = write_at(file, &bytes, held.end) {
                let _ = file.set_len(held.end);
                return Err(error);
            }
            held.end
        };
        let row = Row::new(frame, end, bytes.len() - HEAD);
        {
            let mut held = self.change();
            held.end += bytes.len() as u64;
            held.loose += bytes.len() as u64;
            match held.find(Key(row.key)) {
                Ok(at) => {
                    let old = std::mem::replace(&mut held.rows[at], row);
                    held.waste += old.size();
                    held.left.push(old);
                }
                Err(at) => {
                    // Not twice the room, as a list otherwise takes.
                    if held.rows.len() == held.rows.capacity() {
                        held.rows.reserve_exact(4096);
                    }
                    held.rows.insert(at, row);
                }
            }
        }
        // The new words are kept. The old ones are tried again by `sync`.
        let _ = self.clean();
        Ok(true)
    }

    /// Calls `each` for every picture that `met` does not know, with where it
    /// was, its size and its time: those that are gone, or on a drive that is
    /// not there.
    pub fn missing(&self, met: impl Fn(Key) -> bool, mut each: impl FnMut(Key, &Path, (u64, i64))) {
        let mut rows = self.read().rows.clone();
        rows.retain(|r| !met(Key(r.key)));
        rows.sort_unstable_by_key(|r| r.place);
        let mut buffer = vec![];
        for row in rows {
            // Not one that was moved or removed since.
            let there = self.read().read(&row, &mut buffer);
            if let Some(frame) = there.and_then(|()| Frame::parse(&buffer[HEAD..]))
                && frame.key == row.key
            {
                let as_it_was = (frame.size, frame.modified);
                each(Key(row.key), Path::new(frame.path), as_it_was);
            }
        }
    }

    /// Delete the words of these pictures. On an error they are no longer
    /// found, but may still be in the file until a `sync` succeeds.
    pub fn remove(&self, keys: &[Key]) -> io::Result<()> {
        let _writing = self.write_to_file();
        self.take_out(keys)
    }

    /// Delete the words of all pictures but those in `folders` and below them.
    /// On an error it is as with `remove`.
    pub fn remove_outside(&self, folders: &[PathBuf]) -> io::Result<()> {
        let _writing = self.write_to_file();
        let mut keys = vec![];
        self.missing(
            |_| false,
            |key, path, _| {
                if !folders.iter().any(|f| path.starts_with(f)) {
                    keys.push(key);
                }
            },
        );
        if !keys.is_empty() {
            let mut held = self.change();
            held.due = true;
            held.failed = 0;
        }
        self.take_out(&keys)?;
        self.read().file()?.sync_data()
    }

    fn take_out(&self, keys: &[Key]) -> io::Result<()> {
        let keys: HashSet<u64> = keys.iter().map(|k| k.0).collect();
        let mut out = vec![];
        {
            let mut held = self.change();
            held.file()?;
            held.rows.retain(|row| {
                let stays = !keys.contains(&row.key);
                if !stays {
                    out.push(*row);
                }
                stays
            });
            held.waste += out.iter().map(Row::size).sum::<u64>();
            out.sort_unstable_by_key(|r| r.place);
            held.left.append(&mut out);
        }
        self.clean()
    }

    // Blank what is left of pictures that are gone. What cannot be blanked
    // stays on the list. The rest are blanked all the same.
    fn clean(&self) -> io::Result<()> {
        if self.read().left.is_empty() {
            return Ok(());
        }
        let mut left = std::mem::take(&mut self.change().left);
        let mut done = Ok(());
        left.retain(|row| {
            let blanked = self.read().blank(row);
            let stays = blanked.is_err();
            if done.is_ok() {
                done = blanked;
            }
            stays
        });
        self.change().left = left;
        done
    }

    /// Make sure of what was added, for the thread that reads pictures to
    /// call about once a minute and when it pauses. Also writes the file anew
    /// when a quarter of it is of no use or out of order, or words that should
    /// be gone could not be blanked, which can take a second or two. An error
    /// is no reason to stop: the next call tries again.
    pub fn sync(&self) -> io::Result<()> {
        let _writing = self.write_to_file();
        if self.stop.load(Relaxed) {
            return Err(io::Error::other("The saved words are closed."));
        }
        let ours = {
            let held = self.read();
            let there =
                |file: Option<&File>, path: &Path| file.is_some_and(|file| still_at(file, path));
            let lock = held.claim.as_ref().map(Claim::file);
            there(held.file.as_ref(), &self.path) && there(lock, &self.path.with_extension("lock"))
        };
        // Deleted under the app, by a cleaning tool or by hand: then those
        // words are not wanted, and what comes after needs a file. Without
        // the lock another program may have begun one by now.
        if !ours {
            return self.begin();
        }
        let cleaned = self.clean().is_ok();
        let (due, synced) = {
            let held = self.read();
            let wrong = held.waste + held.loose;
            let much = wrong >= 1 << 20 && wrong * 4 >= held.end;
            let tidy = (held.due || much) && wrong >= held.failed * 2;
            (!cleaned || held.unclean || tidy, held.file()?.sync_data())
        };
        if due { self.rewrite() } else { synced }
    }

    // Write the file anew without what is of no use, in the order of the
    // paths, which is about the order a search asks in. Searches go on
    // meanwhile. If it fails, the file is as it was.
    fn rewrite(&self) -> io::Result<()> {
        let mut live = vec![];
        self.missing(
            |_| false,
            |key, path, _| live.push((path.as_os_str().to_owned(), key)),
        );
        live.sort_unstable();
        let mut rows = Vec::with_capacity(live.len());
        let mut at = HEADER as u64;
        let mut swapping = None;
        let done = store::replace(&self.path, &self.stop, |new, at_first| {
            start(new, at_first)?;
            let mut out = BufWriter::with_capacity(1 << 20, &mut *new);
            let mut buffer = vec![];
            for (_, key) in &live {
                if self.stop.load(Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let held = self.read();
                let Ok(found) = held.find(*key) else { continue };
                let row = held.rows[found];
                // Read a moment ago. If not now, the disk is failing.
                held.read(&row, &mut buffer)
                    .ok_or(io::ErrorKind::InvalidData)?;
                drop(held);
                out.write_all(&buffer)?;
                rows.push(Row {
                    place: at << 20 | row.place & 0xfffff,
                    ..row
                });
                at += row.size();
            }
            out.flush()?;
            drop(out);
            new.sync_data()?;
            // Windows does not replace a file that is open.
            let mut held = self.change();
            held.file = None;
            swapping = Some(held);
            Ok(())
        });
        let mut held = swapping.unwrap_or_else(|| self.change());
        match done {
            Ok(()) => {
                rows.sort_unstable_by_key(|r| r.key);
                held.rows = rows;
                held.end = at;
                (held.waste, held.loose, held.failed) = (0, 0, 0);
                (held.due, held.unclean) = (false, false);
                held.left = vec![];
            }
            Err(_) => held.failed = held.waste + held.loose,
        }
        if held.file.is_none() {
            // Where this fails, `sync` begins from the file again.
            held.file = Some(open(&self.path)?);
        }
        drop(held);
        drop(live);
        crate::system::hand_back();
        done
    }

    /// Let go of the file, so another program may have it. Nothing is found
    /// or taken after that.
    pub fn close(&self) -> io::Result<()> {
        let (_writing, mut held) = self.end();
        // The last try at words that should be gone.
        let mut cleaned = Ok(());
        for row in &held.left {
            cleaned = cleaned.and(held.blank(row));
        }
        held.left = vec![];
        let synced = held.file.take().map_or(Ok(()), |f| f.sync_data());
        held.claim = None;
        held.closed = true;
        cleaned.and(synced)
    }

    /// Delete all words and the file. Nothing is found or taken after that:
    /// a picture just being read does not bring the file back. On an error it
    /// may be called again.
    pub fn forget(&self) -> io::Result<()> {
        let (_writing, mut held) = self.end();
        // Not after `close`: another program may have the file by now.
        if held.closed {
            return Ok(());
        }
        held.file = None;
        if held.claim.is_some() {
            delete(&self.path)?;
        } else {
            forget(&self.path)?;
        }
        held.claim = None;
        held.closed = true;
        Ok(())
    }

    fn end(&self) -> (MutexGuard<'_, ()>, RwLockWriteGuard<'_, Held>) {
        // Also ends writing anew.
        self.stop.store(true, Relaxed);
        let writing = self.write_to_file();
        let mut held = self.change();
        held.rows = vec![];
        (writing, held)
    }

    // A panic elsewhere leaves nothing half done that a check would not find.
    fn read(&self) -> RwLockReadGuard<'_, Held> {
        self.held.read().unwrap_or_else(PoisonError::into_inner)
    }
    fn change(&self) -> RwLockWriteGuard<'_, Held> {
        let held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        // Before the change, so whoever reads the words after it has seen this
        // too, and whoever saw less looks again.
        self.revision.fetch_add(1, Relaxed);
        // Whoever it wakes waits for this change to be done.
        if let Some(tell) = self.watch.get() {
            tell();
        }
        held
    }
    fn write_to_file(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Delete the words kept at `path` without opening them. Fails while another
/// program has them open.
pub fn forget(path: &Path) -> io::Result<()> {
    // Where there never were any, nothing is made to delete them.
    if !path.exists() && !path.with_extension("lock").exists() {
        return Ok(());
    }
    // Where no lock can be had, on a drive without them, nobody holds one, and
    // the words must not stay for that.
    let _claim = match store::claim(path) {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(e),
        claim => claim,
    };
    // What an interrupted write left.
    store::clear(path, false);
    delete(path)
}

// Emptied first: on Windows a file another program looks at can stay for a
// while after it is deleted.
fn delete(path: &Path) -> io::Result<()> {
    let regular = fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let emptied = regular
        && File::options()
            .write(true)
            .truncate(true)
            .open(path)
            .is_ok();
    match fs::remove_file(path) {
        Err(e) if !emptied && e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What stays the same when a picture is renamed or moved on its drive, and
/// changes with its contents. None where the system cannot tell.
pub fn identity(file: &File) -> Option<u64> {
    let all: Vec<u8> = facts(file)?.iter().flat_map(|n| n.to_le_bytes()).collect();
    // 0 stands for not known.
    Some(sum(&all).max(1))
}

// Whether `file` is what is at `path` now. Yes where the system cannot tell.
fn still_at(file: &File, path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(e) => e.kind() != io::ErrorKind::NotFound,
        // A pipe put there would be waited on for ever.
        Ok(now) if !now.is_file() => false,
        Ok(_) => {
            let now = File::open(path).ok().and_then(|now| facts(&now));
            now.zip(facts(file)).is_none_or(|(a, b)| a[..2] == b[..2])
        }
    }
}

// The drive's number and the file's own, then its size and time.
fn facts(file: &File) -> Option<[u64; 5]> {
    #[cfg(unix)]
    let of = {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().ok()?;
        let time = [m.mtime() as u64, m.mtime_nsec() as u64];
        [m.dev(), m.ino(), m.size(), time[0], time[1]]
    };
    #[cfg(windows)]
    let of = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::*;
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // The handle is open and the structure is writable.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
            return None;
        }
        let whole = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
        let time = i.ftLastWriteTime;
        [
            i.dwVolumeSerialNumber.into(),
            whole(i.nFileIndexHigh, i.nFileIndexLow),
            whole(i.nFileSizeHigh, i.nFileSizeLow),
            whole(time.dwHighDateTime, time.dwLowDateTime),
            0,
        ]
    };
    // Some network drives number no files.
    (of[1] != 0).then_some(of)
}

fn open(path: &Path) -> io::Result<File> {
    // A pipe put there would be waited on for ever.
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // Also where it was put back from a backup. Some drives keep no such
    // rights, which is no reason to do without the words.
    let _ = private(path, &file);
    Ok(file)
}

// Begin a new file, which only the user may read before there are words in it.
fn start(file: &mut File, path: &Path) -> io::Result<()> {
    let _ = private(path, file);
    file.rewind()?;
    file.write_all(&header())
}

#[cfg(unix)]
fn private(_: &Path, file: &File) -> io::Result<()> {
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))
}

// For this user and the system alone, whatever the folder would pass on.
#[cfg(windows)]
fn private(path: &Path, _: &File) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{Authorization::*, *},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let ok = |done: i32| {
        (done != 0)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // As u64 so that it is aligned for the structure at its start.
    let mut user = [0_u64; 32];
    // Every pointer is to memory of the size stated, and what the system
    // allocates is freed once.
    unsafe {
        let mut token = null_mut();
        ok(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let (into, room) = (user.as_mut_ptr().cast(), size_of_val(&user) as u32);
        let told = ok(GetTokenInformation(token, TokenUser, into, room, &mut 0));
        CloseHandle(token);
        told?;
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let mut text = null_mut();
        ok(ConvertSidToStringSidW(sid, &mut text))?;
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        let rights = format!("D:P(A;;FA;;;{name})(A;;FA;;;SY)\0");
        let rights: Vec<u16> = rights.encode_utf16().collect();
        let mut made = null_mut();
        ok(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rights.as_ptr(),
            SDDL_REVISION_1,
            &mut made,
            null_mut(),
        ))?;
        let set = ok(SetFileSecurityW(
            path.as_ptr(),
            DACL_SECURITY_INFORMATION,
            made,
        ));
        LocalFree(made);
        set
    }
}

// Many searches read at once, so no read may move a place they share.
#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, at)
}
#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, at)
}
#[cfg(windows)]
fn read_at(file: &File, mut buffer: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, buffer, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                buffer = &mut buffer[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}
#[cfg(windows)]
fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_write(file, bytes, at)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => {
                bytes = &bytes[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("bit-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }
        fn file(&self) -> PathBuf {
            self.0.join("pictures.bin")
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn add(words: &Words, path: &str, text: &str) {
        let found = Found::Words(text);
        assert!(words.add(path.as_ref(), 10, 20, None, found).unwrap());
    }
    // The words of a picture as a search is given them.
    fn text(words: &Words, path: &str) -> Option<String> {
        let mut text = String::new();
        let take = |t: &str| {
            text = t.to_owned();
            true
        };
        let held = words.holds(path.as_ref(), 10, 20, &mut vec![], &|| false, take)?;
        held.then_some(text)
    }
    fn has(path: &Path, text: &str) -> bool {
        let all = fs::read(path).unwrap();
        memchr::memmem::find(&all, text.as_bytes()).is_some()
    }

    #[test]
    fn come_back_after_closing() {
        let temp = Temp::new("words-back");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "Résumé\nInvoice 48213");
        add(&words, "/p/b.png", " \n");
        let c = Path::new("/p/c.png");
        words.add(c, 10, 20, None, Found::Unreadable).unwrap();
        // The same picture read again has its later words, and no others.
        add(&words, "/p/d.png", "before");
        add(&words, "/p/d.png", "after");
        for _ in 0..2 {
            words.close().unwrap();
            assert_eq!(text(&words, "/p/a.png"), None);
            let words = Words::open(&temp.file()).unwrap();
            assert_eq!(words.len(), 4);
            assert_eq!(text(&words, "/p/a.png").unwrap(), "Résumé\nInvoice 48213");
            assert_eq!(text(&words, "/p/d.png").unwrap(), "after");
            assert!(!has(&temp.file(), "before"));
            assert_eq!(words.known(Key::new(c, 10, 20)), Some(false));
            assert_eq!(words.known(Key::new(c, 11, 20)), None);
            let within = |_: &str| unreachable!();
            let ask = |path: &str, size, time| {
                words.holds(path.as_ref(), size, time, &mut vec![], &|| false, within)
            };
            assert_eq!(ask("/p/b.png", 10, 20), Some(false));
            assert_eq!(ask("/p/c.png", 10, 20), Some(false));
            // Changed since, and never read.
            assert_eq!(ask("/p/a.png", 10, 21), None);
            assert_eq!(ask("/p/e.png", 10, 20), None);
            // Given up on without a look at the disk.
            let a = Path::new("/p/a.png");
            let given_up = words.holds(a, 10, 20, &mut vec![], &|| true, within);
            assert_eq!(given_up, Some(false));
        }
    }

    #[test]
    fn a_torn_end_is_dropped() {
        let temp = Temp::new("words-torn");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        let sound = words.bytes() as usize;
        add(&words, "/p/b.png", "second");
        words.close().unwrap();
        let whole = fs::read(temp.file()).unwrap();
        for cut in 0..whole.len() {
            fs::write(temp.file(), &whole[..cut]).unwrap();
            let words = Words::open(&temp.file()).unwrap();
            assert_eq!(words.len(), usize::from(cut >= sound), "{cut}");
            add(&words, "/p/c.png", "third");
            words.close().unwrap();
            let words = Words::open(&temp.file()).unwrap();
            assert_eq!(text(&words, "/p/c.png").unwrap(), "third");
            assert_eq!(text(&words, "/p/a.png").is_some(), cut >= sound);
            words.close().unwrap();
        }
    }

    #[test]
    fn damage_costs_only_the_picture_it_is_in() {
        let temp = Temp::new("words-flip");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        let (from, to) = (words.bytes() as usize, "/p/b.png");
        add(&words, to, "second");
        let end = words.bytes() as usize;
        add(&words, "/p/c.png", "third");
        words.close().unwrap();
        let whole = fs::read(temp.file()).unwrap();
        for at in 0..whole.len() {
            for bit in [0, 7] {
                let mut bytes = whole.clone();
                bytes[at] ^= 1 << bit;
                fs::write(temp.file(), &bytes).unwrap();
                let words = Words::open(&temp.file()).unwrap();
                for (path, right) in [("a", "first"), ("b", "second"), ("c", "third")] {
                    let found = text(&words, &format!("/p/{path}.png"));
                    assert!(found.is_none_or(|t| t == right));
                }
                // Beyond its length, which leads to the next.
                if (from + 4..end).contains(&at) {
                    assert!(text(&words, "/p/a.png").is_some());
                    assert!(text(&words, "/p/c.png").is_some());
                    // What was left of it is not kept.
                    assert!(!has(&temp.file(), "/p/b.png") && !has(&temp.file(), "second"));
                }
                words.close().unwrap();
            }
        }
        // Damaged while open.
        fs::write(temp.file(), &whole).unwrap();
        let words = Words::open(&temp.file()).unwrap();
        write_at(words.read().file().unwrap(), b"x", end as u64 - 1).unwrap();
        assert_eq!(text(&words, "/p/b.png"), None);
        assert_eq!(text(&words, "/p/c.png").unwrap(), "third");
    }

    #[test]
    fn strange_files_start_empty() {
        let temp = Temp::new("words-strange");
        let mut long = header().to_vec();
        long.extend_from_slice(&[0xff; 40]);
        let mut newer = header();
        newer[8] = 2;
        let check = sum(&newer[..24]);
        newer[24..].copy_from_slice(&check.to_le_bytes());
        // A sound sum over a payload that is none.
        let mut nonsense = header().to_vec();
        for payload in [&[][..], &[0; 5], &[0xff; 60], &[WORDS; FIXED], &[9; FIXED]] {
            let mut frame = vec![0; HEAD];
            frame.extend_from_slice(payload);
            seal(&mut frame);
            nonsense.extend_from_slice(&frame);
        }
        let mut zeros = header().to_vec();
        zeros.resize(5000, 0);
        for bytes in [
            &b"not ours"[..],
            &[0; 5000],
            &long,
            &newer,
            &zeros,
            &nonsense,
        ] {
            fs::write(temp.file(), bytes).unwrap();
            let words = Words::open(&temp.file()).unwrap();
            assert!(text(&words, "/p/a.png").is_none());
            add(&words, "/p/a.png", "first");
            words.close().unwrap();
            let words = Words::open(&temp.file()).unwrap();
            assert_eq!(text(&words, "/p/a.png").unwrap(), "first");
            words.close().unwrap();
        }
        fs::remove_file(temp.file()).unwrap();
        fs::create_dir(temp.file()).unwrap();
        assert!(Words::open(&temp.file()).is_err());
    }

    #[test]
    fn removed_words_are_not_in_the_file() {
        let temp = Temp::new("words-gone");
        let words = Words::open(&temp.file()).unwrap();
        for n in 0..50 {
            add(&words, &format!("/one/{n}.png"), &format!("apple{n}."));
            add(&words, &format!("/one two/{n}.png"), &format!("pear{n}."));
        }
        // One picture: gone at once, from the bytes too.
        let key = Key::new("/one/7.png".as_ref(), 10, 20);
        words.remove(&[key]).unwrap();
        assert_eq!(text(&words, "/one/7.png"), None);
        assert!(!has(&temp.file(), "apple7.") && has(&temp.file(), "apple8."));
        // A folder, and not one whose name starts the same.
        let before = words.bytes();
        words.remove_outside(&["/one two".into()]).unwrap();
        assert!(!has(&temp.file(), "apple") && !has(&temp.file(), "/one/"));
        assert_eq!(words.len(), 50);
        // Then the file shrinks, and goes on.
        words.sync().unwrap();
        assert!(words.bytes() < before * 6 / 10);
        assert_eq!(fs::metadata(temp.file()).unwrap().len(), words.bytes());
        add(&words, "/one/new.png", "plum");
        words.close().unwrap();
        let words = Words::open(&temp.file()).unwrap();
        assert_eq!(words.len(), 51);
        assert_eq!(text(&words, "/one two/7.png").unwrap(), "pear7.");
        assert_eq!(text(&words, "/one/new.png").unwrap(), "plum");
        // What a look over the index did not meet.
        let mut gone = vec![];
        let met = |key| key != Key::new("/one two/3.png".as_ref(), 10, 20);
        words.missing(met, |key, path, _| gone.push((key, path.to_owned())));
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].1, Path::new("/one two/3.png"));
    }

    #[test]
    fn forgetting_leaves_nothing() {
        let temp = Temp::new("words-forget");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "secret");
        words.forget().unwrap();
        assert!(!temp.file().exists());
        assert_eq!(text(&words, "/p/a.png"), None);
        // A picture that was being read does not bring it back.
        let late = words.add("/p/b.png".as_ref(), 1, 2, None, Found::Words("late"));
        assert!(late.is_err() && words.sync().is_err() && !temp.file().exists());
        // Without opening it, with what an interrupted write left.
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "secret");
        assert!(forget(&temp.file()).is_err());
        words.close().unwrap();
        fs::write(temp.0.join("pictures.77-0.tmp"), "secret").unwrap();
        // One that let go does not delete what another may have by now.
        words.forget().unwrap();
        assert!(temp.file().exists());
        forget(&temp.file()).unwrap();
        let left: Vec<_> = fs::read_dir(&temp.0).unwrap().flatten().collect();
        assert!(left.len() == 1 && left[0].file_name() == "pictures.lock");
        // Where there never was one, nothing is made.
        forget(&temp.0.join("other/pictures.bin")).unwrap();
        assert!(!temp.0.join("other").exists());
    }

    #[test]
    fn one_writer_at_a_time() {
        let temp = Temp::new("words-two");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        let second = Words::open(&temp.file()).err().unwrap();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        // Also after the file was replaced.
        words.rewrite().unwrap();
        assert!(Words::open(&temp.file()).is_err());
        words.close().unwrap();
        assert_eq!(Words::open(&temp.file()).unwrap().len(), 1);
    }

    #[test]
    fn a_moved_picture_keeps_its_words() {
        let temp = Temp::new("words-move");
        let words = Words::open(&temp.file()).unwrap();
        let (old, new) = (temp.0.join("old.png"), temp.0.join("new.png"));
        fs::write(&old, "picture").unwrap();
        let of = |path: &Path| identity(&File::open(path).unwrap()).unwrap();
        let file = of(&old);
        let found = Found::Words("invoice");
        words.add(&old, 10, 20, Some(file), found).unwrap();
        fs::rename(&old, &new).unwrap();
        assert_eq!(of(&new), file);
        assert!(words.carry(&new, 10, 20, file).unwrap());
        words.remove(&[Key::new(&old, 10, 20)]).unwrap();
        assert_eq!(text(&words, new.to_str().unwrap()).unwrap(), "invoice");
        assert_eq!(text(&words, old.to_str().unwrap()), None);
        // Other contents or a copy are another picture. So is one of a drive
        // that numbers no files.
        fs::copy(&new, &old).unwrap();
        fs::write(&new, "pictures").unwrap();
        assert!(!words.carry(&old, 10, 20, of(&old)).unwrap());
        assert!(!words.carry(&new, 10, 20, of(&new)).unwrap());
        add(&words, "/p/a.png", "first");
        assert!(!words.carry("/p/b.png".as_ref(), 10, 20, 0).unwrap());
    }

    #[test]
    fn long_words_are_cut_and_a_full_file_takes_no_more() {
        let temp = Temp::new("words-cap");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", &format!("x{}", "é".repeat(MOST_WORDS)));
        let kept = text(&words, "/p/a.png").unwrap();
        assert!(kept.len() == MOST_WORDS - 1 && kept.ends_with('é'));
        let long = "/".repeat(MOST_PAYLOAD);
        let refused = words.add(long.as_ref(), 1, 2, None, Found::Nothing);
        assert!(refused.is_err());
        let end = std::mem::replace(&mut words.change().end, MOST - 40);
        let full = words.add("/p/b.png".as_ref(), 1, 2, None, Found::Words("more"));
        assert!(!full.unwrap());
        assert_eq!(words.len(), 1);
        words.change().end = end;
        add(&words, "/p/b.png", "more");
        assert_eq!(fs::metadata(temp.file()).unwrap().len(), words.bytes());
    }

    #[test]
    fn a_full_file_makes_room_for_what_was_removed() {
        let temp = Temp::new("words-room");
        let words = Words::open(&temp.file()).unwrap();
        let long = "word ".repeat(2000);
        for folder in ["one", "two", "three"] {
            add(&words, &format!("/{folder}/a.png"), &long);
        }
        let near = MOST - 40;
        let fill = || words.change().end = near;
        let taken = |path: &str| {
            let some = Found::Words("some");
            words.add(path.as_ref(), 10, 20, None, some).unwrap()
        };
        fill();
        assert!(!taken("/one/b.png") && words.bytes() == near);
        // One picture gone is no reason to write it all anew.
        let key = Key::new("/three/a.png".as_ref(), 10, 20);
        words.remove(&[key]).unwrap();
        assert!(!taken("/one/b.png") && words.bytes() == near);
        // A folder off the list is, however small, and before the next save.
        words.remove_outside(&["/one".into()]).unwrap();
        assert!(taken("/one/b.png") && words.bytes() < near);
        assert_eq!(text(&words, "/one/a.png").unwrap(), long);
        // Once. Full again, it stays as it is.
        fill();
        assert!(!taken("/one/c.png") && words.bytes() == near);
        // Nor for a folder that had no words, or too few to help.
        words.remove_outside(&["/one".into()]).unwrap();
        assert!(!taken("/one/c.png") && words.bytes() == near);
        words.change().due = true;
        assert!(!taken("/one/c.png") && words.bytes() == near);
        words.change().due = false;
        // As after the app was started again, which forgets what was due.
        words.change().waste = LEAST_WASTE - 1;
        assert!(!taken("/one/c.png") && words.bytes() == near);
        words.change().waste = LEAST_WASTE;
        // Where writing it anew failed, not again for each picture.
        words.change().failed = LEAST_WASTE;
        assert!(!taken("/one/c.png") && words.bytes() == near);
        // But again for the next folder.
        words.remove_outside(&["/one".into()]).unwrap();
        assert!(!taken("/one/c.png") && words.bytes() == near);
        words.remove_outside(&["/none".into()]).unwrap();
        assert!(taken("/one/c.png") && words.bytes() < near);
    }

    #[test]
    fn a_full_file_is_made_smaller_once_after_a_start() {
        let temp = Temp::new("words-start");
        let words = Words::open(&temp.file()).unwrap();
        for n in 0..8 {
            add(&words, &format!("/one/{n}.png"), &"word ".repeat(2000));
        }
        add(&words, "/two/a.png", "kept");
        words.remove_outside(&["/two".into()]).unwrap();
        // Closed before the next save, and as long as a full file.
        words.close().unwrap();
        let open = || {
            let file = fs::OpenOptions::new().read(true).write(true).clone();
            file.open(temp.file()).unwrap()
        };
        let due = || {
            Held::load(open(), store::claim(&temp.file()).unwrap())
                .unwrap()
                .due
        };
        assert!(!due());
        // Blank frames up to near the end, as removal leaves them.
        let size = HEAD + MOST_PAYLOAD;
        let payload = vec![BLANK; MOST_PAYLOAD];
        let mut frame = (MOST_PAYLOAD as u32).to_le_bytes().to_vec();
        frame.extend(sum(&payload).to_le_bytes());
        frame.extend(payload);
        let file = open();
        let mut at = file.metadata().unwrap().len();
        while at + size as u64 <= MOST {
            write_at(&file, &frame, at).unwrap();
            at += size as u64;
        }
        assert!(due());
        let words = Words::open(&temp.file()).unwrap();
        words.sync().unwrap();
        assert!(words.bytes() < 1000 && !words.read().due);
        assert_eq!(text(&words, "/two/a.png").unwrap(), "kept");
    }

    #[test]
    fn a_file_deleted_under_the_app_begins_again() {
        let temp = Temp::new("words-cleaned");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        fs::remove_file(temp.file()).unwrap();
        words.sync().unwrap();
        assert!(words.is_empty() && temp.file().exists());
        add(&words, "/p/a.png", "again");
        words.close().unwrap();
        assert_eq!(Words::open(&temp.file()).unwrap().len(), 1);
    }

    // Every write to the file fails after this, as on a drive that has turned
    // read-only, until it is opened again.
    fn no_writes(words: &Words) {
        words.change().file = Some(File::open(&words.path).unwrap());
    }

    #[test]
    fn words_that_could_not_be_blanked_go_later() {
        let temp = Temp::new("words-stuck");
        let words = Words::open(&temp.file()).unwrap();
        for n in 0..9 {
            add(&words, &format!("/one/{n}.png"), &format!("secret{n}."));
        }
        add(&words, "/two/a.png", "first");
        no_writes(&words);
        // Not Ok either when asked again, with no such picture known by now.
        assert!(words.remove_outside(&["/two".into()]).is_err());
        assert!(words.remove_outside(&["/two".into()]).is_err());
        assert_eq!(words.len(), 1);
        assert!(has(&temp.file(), "secret7."));
        // The new file cannot be written yet either, twice over.
        for _ in 0..2 {
            words.stop.store(true, Relaxed);
            assert!(words.rewrite().is_err());
            words.stop.store(false, Relaxed);
        }
        words.sync().unwrap();
        assert!(!has(&temp.file(), "secret") && !has(&temp.file(), "/one/"));
        // Writing works again before the file is closed.
        no_writes(&words);
        assert!(
            words
                .remove(&[Key::new("/two/a.png".as_ref(), 10, 20)])
                .is_err()
        );
        words.change().file = Some(open(&temp.file()).unwrap());
        words.close().unwrap();
        assert!(!has(&temp.file(), "first"));
        assert!(Words::open(&temp.file()).unwrap().is_empty());
    }

    #[test]
    fn words_read_again_count_where_the_old_stay_for_now() {
        let temp = Temp::new("words-again");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "before");
        words.change().stuck = true;
        add(&words, "/p/a.png", "after");
        assert_eq!(text(&words, "/p/a.png").unwrap(), "after");
        assert!(has(&temp.file(), "before"));
        words.sync().unwrap();
        assert!(!has(&temp.file(), "before"));
        assert_eq!(text(&words, "/p/a.png").unwrap(), "after");
    }

    #[test]
    fn damaged_words_go_however_often_that_fails() {
        let temp = Temp::new("words-unclean");
        let words = Words::open(&temp.file()).unwrap();
        for n in 0..30 {
            add(&words, &format!("/p/{n:02}.png"), &format!("secret{n:02}."));
        }
        words.close().unwrap();
        let mut bytes = fs::read(temp.file()).unwrap();
        let at = memchr::memmem::find(&bytes, b"secret07.").unwrap();
        bytes[at + 8] = b'!';
        fs::write(temp.file(), &bytes).unwrap();
        // The new file cannot be written when opening.
        words.stop.store(true, Relaxed);
        words.begin().unwrap();
        assert!(words.rewrite().is_err());
        assert!(words.len() == 29 && has(&temp.file(), "secret07"));
        words.stop.store(false, Relaxed);
        words.sync().unwrap();
        assert!(!has(&temp.file(), "secret07") && has(&temp.file(), "secret08"));
        assert_eq!(words.len(), 29);
    }

    #[test]
    fn many_frames_for_one_picture_are_not_blanked_one_by_one() {
        let temp = Temp::new("words-same");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        words.close().unwrap();
        let mut bytes = fs::read(temp.file()).unwrap();
        let (one, frame) = (bytes.len(), bytes[HEADER..].to_vec());
        for _ in 0..MOST_LEFT + 1 {
            bytes.extend_from_slice(&frame);
        }
        fs::write(temp.file(), &bytes).unwrap();
        let words = Words::open(&temp.file()).unwrap();
        assert_eq!(text(&words, "/p/a.png").unwrap(), "first");
        assert_eq!(fs::read(temp.file()).unwrap().len(), one);
    }

    #[test]
    fn a_folder_deleted_under_the_app_begins_again() {
        let temp = Temp::new("words-folder");
        let path = temp.0.join("cache").join("pictures.bin");
        let words = Words::open(&path).unwrap();
        add(&words, "/p/a.png", "first");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        // There can be no file at first. Then nothing counts as read.
        fs::create_dir_all(&path).unwrap();
        for _ in 0..2 {
            assert!(words.sync().is_err());
            assert_eq!(words.known(Key::new("/p/a.png".as_ref(), 10, 20)), None);
            assert!(words.is_empty());
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        words.sync().unwrap();
        add(&words, "/p/a.png", "again");
        // As where the new file could not be opened after writing it.
        words.change().file = None;
        words.sync().unwrap();
        assert_eq!(text(&words, "/p/a.png").unwrap(), "again");
        // Forgotten with no file open, it is deleted all the same.
        words.change().file = None;
        words.change().claim = None;
        words.forget().unwrap();
        assert!(!path.exists());
        assert!(words.sync().is_err() && !path.exists());
    }

    #[test]
    fn one_writer_also_after_the_lock_was_deleted() {
        let temp = Temp::new("words-lock");
        let lock = temp.0.join("pictures.lock");
        let first = Words::open(&temp.file()).unwrap();
        add(&first, "/p/a.png", "first");
        fs::remove_file(temp.file()).unwrap();
        fs::remove_file(&lock).unwrap();
        first.sync().unwrap();
        let refused = Words::open(&temp.file()).err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::WouldBlock);
        // The lock alone: the words stay.
        add(&first, "/p/a.png", "again");
        fs::remove_file(&lock).unwrap();
        first.sync().unwrap();
        assert!(Words::open(&temp.file()).is_err());
        assert_eq!(text(&first, "/p/a.png").unwrap(), "again");
        // Another was quicker: it has the file, and the first lets it be.
        fs::remove_file(temp.file()).unwrap();
        fs::remove_file(&lock).unwrap();
        let second = Words::open(&temp.file()).unwrap();
        add(&second, "/p/b.png", "second");
        let refused = first.sync().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::WouldBlock);
        assert!(first.is_empty() && first.forget().is_err());
        assert_eq!(text(&second, "/p/b.png").unwrap(), "second");
        second.close().unwrap();
        assert_eq!(Words::open(&temp.file()).unwrap().len(), 1);
    }

    #[test]
    fn without_a_lock_the_reason_is_told_and_words_can_go() {
        let temp = Temp::new("words-unlocked");
        fs::write(temp.file(), "secret").unwrap();
        // It cannot be opened, as on a drive without locks.
        fs::create_dir(temp.0.join("pictures.lock")).unwrap();
        let refused = Words::open(&temp.file()).err().unwrap();
        assert_ne!(refused.kind(), io::ErrorKind::WouldBlock);
        fs::write(temp.0.join("pictures.77-0.tmp"), "secret").unwrap();
        forget(&temp.file()).unwrap();
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
    }

    #[test]
    fn the_file_is_put_in_order() {
        let temp = Temp::new("words-order");
        let words = Words::open(&temp.file()).unwrap();
        let long = "word ".repeat(3000);
        for n in (10..99).rev() {
            add(&words, &format!("/p/{n}.png"), &long);
        }
        words.close().unwrap();
        let words = Words::open(&temp.file()).unwrap();
        assert!(words.read().loose > 1 << 20);
        words.sync().unwrap();
        let held = words.read();
        let first = held.find(Key::new("/p/10.png".as_ref(), 10, 20)).unwrap();
        assert_eq!(held.rows[first].at(), HEADER as u64);
        drop(held);
        words.close().unwrap();
        assert_eq!(Words::open(&temp.file()).unwrap().read().loose, 0);
    }

    #[test]
    fn a_rewrite_that_fails_leaves_the_words() {
        let temp = Temp::new("words-fail");
        let words = Words::open(&temp.file()).unwrap();
        for n in 0..10 {
            add(&words, &format!("/p/{n}.png"), "words");
        }
        words
            .remove(&[Key::new("/p/0.png".as_ref(), 10, 20)])
            .unwrap();
        words.stop.store(true, Relaxed);
        assert!(words.rewrite().is_err());
        assert_eq!(words.len(), 9);
        assert_eq!(text(&words, "/p/9.png").unwrap(), "words");
        add(&words, "/p/10.png", "more");
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2);
        // Not tried again for as little.
        words.change().due = true;
        words.stop.store(false, Relaxed);
        let before = words.bytes();
        words.sync().unwrap();
        assert_eq!(words.bytes(), before);
    }

    #[test]
    fn searches_go_on_while_the_file_changes() {
        let temp = Temp::new("words-both");
        let words = Arc::new(Words::open(&temp.file()).unwrap());
        for n in 0..300 {
            add(&words, &format!("/keep/{n}.png"), &format!("word{n}"));
        }
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !done.load(Relaxed) {
                        for n in 0..300 {
                            let found = text(&words, &format!("/keep/{n}.png"));
                            assert_eq!(found.unwrap(), format!("word{n}"));
                        }
                    }
                });
            }
            for round in 0..20 {
                for n in 0..30 {
                    add(&words, &format!("/go/{n}.png"), &format!("round {round}"));
                }
                words.remove_outside(&["/keep".into()]).unwrap();
                words.sync().unwrap();
            }
            done.store(true, Relaxed);
        });
        assert_eq!(words.len(), 300);
        assert_eq!(words.read().waste, 0);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_may_read_it() {
        use std::os::unix::fs::PermissionsExt;
        let temp = Temp::new("words-mode");
        let mode = || fs::metadata(temp.file()).unwrap().permissions().mode() & 0o777;
        let words = Words::open(&temp.file()).unwrap();
        assert_eq!(mode(), 0o600);
        add(&words, "/p/a.png", "first");
        words.rewrite().unwrap();
        assert_eq!(mode(), 0o600);
        words.close().unwrap();
        // As a backup may put it back.
        fs::set_permissions(temp.file(), fs::Permissions::from_mode(0o644)).unwrap();
        Words::open(&temp.file()).unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[cfg(windows)]
    #[test]
    fn only_the_user_may_read_it() {
        let temp = Temp::new("words-rights");
        let words = Words::open(&temp.file()).unwrap();
        add(&words, "/p/a.png", "first");
        words.rewrite().unwrap();
        words.close().unwrap();
        // One line a right: this user and the system, and none passed on by
        // the folder.
        let narrow = |path: &Path| {
            let told = std::process::Command::new("icacls").arg(path).output();
            let told = String::from_utf8_lossy(&told.unwrap().stdout).into_owned();
            assert_eq!(told.matches(":(F)").count(), 2, "{told}");
            assert!(!told.contains("(I)"), "{told}");
        };
        narrow(&temp.file());
        assert_eq!(Words::open(&temp.file()).unwrap().len(), 1);
        // A new file has them before there are words in it.
        store::replace(&temp.file(), &AtomicBool::new(false), |new, at_first| {
            start(new, at_first)?;
            narrow(at_first);
            Ok(())
        })
        .unwrap();
    }
}
