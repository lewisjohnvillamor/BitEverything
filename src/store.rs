//! One sequential file restores the whole index, so a launch costs a single
//! read instead of a seek per folder. The layout is explicit little-endian
//! and versioned. A file this build cannot prove sound is ignored and rebuilt.
use crate::{
    folders::{Folder, Folders, Run, RunBuilder, View, merged, merged_all},
    index::{Directory, Entry, Kind, MASK, ORIGINAL, PLAIN, Settings, Snapshot, TITLE, mask_len},
    system::{cores, spread},
};
use std::{
    fs, io,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

pub(crate) const MAGIC: &[u8; 8] = b"BitEvIdx";
// Goes up with every change to the layout, so no build misreads another's file.
// 5 writes each run behind its own length, so a file can be written and
// read without holding it whole. 6 keeps a name's own spelling as a case
// mask where it can. 7 lists folders in path order, part by part, so they
// go straight into blocks as they are read. 8 folds names without accents
// and composes letters with combining accents. 9 folds ł to l, ß to ss and
// the like, joins Korean and Japanese letters kept in parts, and makes curly
// quotes and long dashes plain. Names from 4 on are still read, and those
// from before 9 folded again as this build folds them.
const VERSION: u32 = 9;
const HEADER: usize = 32;
// Folders are written in runs of about this many bytes. Each run can be
// checked and decoded without the others, so a launch uses every core.
const RUN: usize = 1 << 18;

/// Where a volume's change journal had been applied up to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub root: PathBuf,
    pub journal: u64,
    pub next: i64,
}

#[derive(Default)]
pub struct Saved {
    /// Every folder that had been read, in path order, as the copy holds them.
    pub run: Run,
    /// The changes logged since the copy was written, newest last. Folders
    /// they replace or remove are marked so in `run`.
    pub extra: Vec<Run>,
    pub cursors: Vec<Cursor>,
    /// The locations and exclusions the listings were read under.
    pub roots: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    /// Folders a listing names that had not been read, or could not be.
    pub unread: Vec<PathBuf>,
    /// What the file on disk holds, for the next save to add to.
    pub ledger: Ledger,
}

impl Saved {
    /// Every saved folder as a listing of its own.
    pub fn listings(&self) -> Vec<Directory> {
        let mut all = vec![];
        merged(&self.runs(), |f, _| all.push(f.block.directory(f.index)));
        all
    }

    /// Whether every saved folder is one these settings allow. Each was
    /// allowed when it was read, and only a location taken away or an
    /// exclusion added since can have changed that.
    pub fn covered(&self, settings: &Settings) -> bool {
        self.roots.iter().all(|r| settings.roots.contains(r))
            && settings.excluded.iter().all(|e| self.excluded.contains(e))
    }

    /// The copy and the changes after it, oldest first.
    pub fn runs(&self) -> Vec<Run> {
        std::iter::once(self.run.clone())
            .chain(self.extra.iter().cloned())
            .collect()
    }
}

// Fold a 128-bit product back into 64 bits. Two words per multiply keeps
// the check near memory speed without tables or CPU-specific instructions.
fn fold(a: u64, b: u64) -> u64 {
    let wide = u128::from(a) * u128::from(b);
    wide as u64 ^ (wide >> 64) as u64
}

pub(crate) fn sum(bytes: &[u8]) -> u64 {
    const A: u64 = 0x9e37_79b9_7f4a_7c15;
    const B: u64 = 0xd6e8_feb8_6659_fd93;
    let word = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let mut state = A ^ bytes.len() as u64;
    let mut pairs = bytes.chunks_exact(16);
    for pair in &mut pairs {
        state = fold(word(&pair[..8]) ^ B, word(&pair[8..]) ^ state);
    }
    let mut tail = [0; 16];
    let rest = pairs.remainder();
    tail[..rest.len()].copy_from_slice(rest);
    fold(
        fold(word(&tail[..8]) ^ B, word(&tail[8..]) ^ state) ^ A,
        bytes.len() as u64 ^ B,
    )
}

/// The check over a file's body: the sums of its megabytes, taken side by
/// side and then chained in order.
pub fn checksum(bytes: &[u8]) -> u64 {
    let pieces: Vec<_> = bytes.chunks(1 << 20).collect();
    let sums = spread(&pieces, cores(), |piece| sum(piece));
    chain(bytes.len() as u64, &sums)
}

fn put(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }
    fn byte(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }
    fn fixed(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    fn number(&mut self) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                // The tenth byte may only carry the final bit.
                return (shift < 63 || byte < 2).then_some(value);
            }
        }
        None
    }
    fn size(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok()
    }
    fn text(&mut self) -> Option<&'a str> {
        let len = self.size()?;
        std::str::from_utf8(self.bytes(len)?).ok()
    }
}

fn encode(dir: &Directory, path: &str, previous: &str, out: &mut Vec<u8>) {
    // Sorted paths repeat their parent. Store only what differs.
    let mut shared = path
        .bytes()
        .zip(previous.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !path.is_char_boundary(shared) {
        shared -= 1;
    }
    put(out, shared as u64);
    put(out, (path.len() - shared) as u64);
    out.extend_from_slice(&path.as_bytes()[shared..]);
    body(dir, out);
}

// What a folder holds, after its path. Equal bytes mean an equal listing,
// so their sum tells which folders changed since the file was written.
fn body(dir: &Directory, out: &mut Vec<u8>) {
    body_of(dir.id, dir.stamp, &dir.entries, &dir.names, out);
}

// The same for a folder held in a block.
fn encode_folder(f: Folder<'_>, path: &str, previous: &str, out: &mut Vec<u8>) {
    let mut shared = path
        .bytes()
        .zip(previous.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !path.is_char_boundary(shared) {
        shared -= 1;
    }
    put(out, shared as u64);
    put(out, (path.len() - shared) as u64);
    out.extend_from_slice(&path.as_bytes()[shared..]);
    let (block, i) = (f.block, f.index);
    let names = &block.names[block.names_of(i)];
    body_of(block.id(i), block.stamp(i), f.entries(), names, out);
}

fn body_of(id: u64, stamp: i64, entries: &[Entry], names: &str, out: &mut Vec<u8>) {
    put(out, id);
    out.extend_from_slice(&stamp.to_le_bytes());
    put(out, entries.len() as u64);
    put(out, names.len() as u64);
    let mut last = 0_i64;
    for e in entries {
        out.push(u8::from(e.kind() == Kind::Folder) | e.case() << 1);
        put(out, e.len() as u64);
        put(out, e.size());
        // Neighbours in a folder tend to share a date. Zigzag the difference
        // so a small step in either direction stays one or two bytes.
        let delta = e.modified().wrapping_sub(last);
        put(out, (delta << 1 ^ delta >> 63) as u64);
        last = e.modified();
    }
    out.extend_from_slice(names.as_bytes());
}

// `budget` is how many more bytes of paths a run may unfold to. A crafted
// run could otherwise repeat one long path for a few bytes each time.
fn decode(
    r: &mut Reader,
    previous: &mut String,
    budget: &mut usize,
    version: u32,
) -> Option<(Directory, u64)> {
    let shared = r.size()?;
    let suffix = r.text()?;
    if !previous.is_char_boundary(shared) {
        return None;
    }
    previous.truncate(shared);
    previous.push_str(suffix);
    *budget = budget.checked_sub(previous.len())?;
    let mut dir = Directory::new(Arc::from(Path::new(previous.as_str())));
    let whole = r.0;
    dir.fresh = AtomicBool::new(false);
    dir.id = r.number()?;
    dir.stamp = r.fixed()? as i64;
    let count = r.size()?;
    let len = r.size()?;
    // Every entry takes at least four bytes, which bounds the allocation
    // by the bytes actually present.
    if count > r.0.len() / 4 || len > u32::MAX as usize {
        return None;
    }
    let mut listed = Vec::with_capacity(count);
    let mut modified = 0_i64;
    for _ in 0..count {
        let flags = r.byte()?;
        let folded = r.size()?;
        let size = r.number()?;
        let delta = r.number()?;
        modified = modified.wrapping_add((delta >> 1) as i64 ^ -((delta & 1) as i64));
        if flags > if version < 6 { 3 } else { 7 } || folded > 0x7ff {
            return None;
        }
        listed.push((flags, folded, size, modified));
    }
    let names = std::str::from_utf8(r.bytes(len)?).ok()?;
    let digest = sum(&whole[..whole.len() - r.0.len()]);
    // Prove every slice the search will take, so a damaged file can never
    // index out of bounds. Types are derived again, so a later build may
    // classify more extensions.
    let mut start = 0;
    if version < 6 {
        // Each name folded, then its own spelling and a NUL where that
        // differs. Taken in as this build keeps names.
        for &(flags, folded, size, modified) in &listed {
            let end = start + folded;
            names.get(start..end)?;
            start = end;
            let own = if flags & 2 != 0 {
                let rest = names.get(start..)?;
                let cut = memchr::memchr(0, rest.as_bytes())?;
                start += cut + 1;
                &rest[..cut]
            } else {
                &names[end - folded..end]
            };
            dir.push(own, flags & 1 != 0, size, modified);
        }
        dir.entries.shrink_to_fit();
        dir.names.shrink_to_fit();
        return (start == names.len()).then_some((dir, digest));
    }
    dir.entries.reserve_exact(count);
    for &(flags, folded, size, modified) in &listed {
        let end = start + folded;
        let name = names.get(start..end)?;
        let case = flags >> 1;
        let kind = if flags & 1 != 0 {
            Kind::Folder
        } else {
            Kind::of(name)
        };
        let plain = name.is_ascii() && !name.bytes().any(|b| b.is_ascii_uppercase());
        let after = match case {
            PLAIN => 0,
            TITLE if plain && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase) => 0,
            MASK if plain => {
                let mask = names.as_bytes().get(end..end + mask_len(folded))?;
                if mask.iter().any(|&b| b >= 0x80) {
                    return None;
                }
                mask.len()
            }
            ORIGINAL => memchr::memchr(0, names.as_bytes().get(end..)?)? + 1,
            _ => return None,
        };
        dir.entries
            .push(Entry::new(start, folded, kind, case, size, modified));
        start = end + after;
    }
    dir.names = names.to_owned();
    if start != dir.names.len() {
        return None;
    }
    // Before 9, names beyond ASCII were folded in another way.
    if version < VERSION && !dir.names.is_ascii() {
        let mut again = Directory::new(dir.path.clone());
        (again.id, again.stamp) = (dir.id, dir.stamp);
        again.fresh = AtomicBool::new(false);
        for e in &dir.entries {
            let folder = e.kind() == Kind::Folder;
            again.push(&dir.name(e), folder, e.size(), e.modified());
        }
        again.entries.shrink_to_fit();
        again.names.shrink_to_fit();
        dir = again;
    }
    Some((dir, digest))
}

/// What the index file on disk holds, and how long the whole copy and the
/// log of changes after it are. A save appends to the log only the folders
/// that changed since, as each location's own log of changes names them.
/// The whole file is written again once the log reaches a quarter of it, so
/// the bytes written over time stay within five times the bytes that changed.
#[derive(Default)]
pub struct Ledger {
    // Ties the log to the copy it follows. Zero before anything is written.
    generation: u64,
    base: u64,
    log: u64,
    // How far each location's changes are in the file. Empty before a
    // save: a launch's locations start from what the file holds.
    seqs: Vec<u64>,
    cursors: Vec<Cursor>,
    unread: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
    hidden: bool,
    // The layout the copy and its log were written in.
    version: u32,
}

/// The log of changes beside an index file.
pub fn log_path(path: &Path) -> PathBuf {
    path.with_extension("log")
}

fn text(out: &mut Vec<u8>, path: &Path) {
    let path = path.to_string_lossy();
    put(out, path.len() as u64);
    out.extend_from_slice(path.as_bytes());
}

fn cursors_and_unread(out: &mut Vec<u8>, cursors: &[Cursor], unread: &[PathBuf]) {
    put(out, cursors.len() as u64);
    for c in cursors {
        text(out, &c.root);
        out.extend_from_slice(&c.journal.to_le_bytes());
        out.extend_from_slice(&c.next.to_le_bytes());
    }
    put(out, unread.len() as u64);
    for path in unread {
        text(out, path);
    }
}

fn read_cursors_and_unread(
    r: &mut Reader,
    cursors: &mut Vec<Cursor>,
    unread: &mut Vec<PathBuf>,
) -> Option<()> {
    cursors.clear();
    unread.clear();
    for _ in 0..r.size()? {
        cursors.push(Cursor {
            root: r.text()?.into(),
            journal: r.fixed()?,
            next: r.fixed()? as i64,
        });
    }
    for _ in 0..r.size()? {
        unread.push(r.text()?.into());
    }
    Some(())
}

// Folders as one run: a count, then each with its path shortened against
// the one before.
fn run_of<'a>(dirs: impl Iterator<Item = (&'a str, &'a Directory)>, out: &mut Vec<u8>) {
    let mut run = vec![];
    let (mut count, mut previous) = (0_u64, "");
    for (text, dir) in dirs {
        encode(dir, text, previous, &mut run);
        (count, previous) = (count + 1, text);
    }
    put(out, count);
    out.append(&mut run);
}

// The folders of one run, with the sum of each.
fn read_run(run: &[u8], version: u32) -> Option<Vec<(Directory, u64)>> {
    let mut r = Reader(run);
    let count = r.size()?;
    let (mut previous, mut budget) = (String::new(), (run.len() << 8) + (1 << 16));
    // A folder takes more than a byte, which bounds the allocation.
    let mut dirs = Vec::with_capacity(count.min(run.len()));
    for _ in 0..count {
        dirs.push(decode(&mut r, &mut previous, &mut budget, version)?);
    }
    r.0.is_empty().then_some(dirs)
}

// Write a file beside `path` with `fill`, then swap it in. Nothing is
// replaced once `stop` is set, so a superseded indexer cannot overwrite the
// file its successor has already written. `fill` starts past a header it
// leaves zeroed for now, and may seek back to write it.
pub(crate) fn replace<T>(
    path: &Path,
    stop: &AtomicBool,
    // Given the new file and where it is until it takes the place of the old.
    fill: impl FnOnce(&mut fs::File, &Path) -> io::Result<T>,
) -> io::Result<T> {
    // The names of someone's files are for their eyes only.
    let (mut folder, mut file) = (fs::DirBuilder::new(), fs::OpenOptions::new());
    folder.recursive(true);
    file.write(true).create_new(true);
    #[cfg(unix)]
    {
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    }
    if let Some(parent) = path.parent() {
        folder.create(parent)?;
    }
    // Readers only ever see a complete file. A crash leaves the old one.
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{serial}.tmp", std::process::id()));
    let written = file.open(&tmp).and_then(|mut file| {
        file.write_all(&[0; HEADER])?;
        let done = fill(&mut file, &tmp)?;
        file.sync_data()?;
        Ok(done)
    });
    let swapped = written.and_then(|done| {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        fs::rename(&tmp, path).map(|()| done)
    });
    if swapped.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    swapped
}

// A writer that keeps the file's check as bytes pass: the sum of each
// megabyte, chained in order once the length is known, as `checksum` does.
struct Summed<W> {
    out: W,
    piece: Vec<u8>,
    sums: Vec<u64>,
    len: u64,
}

impl<W: Write> Summed<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            piece: Vec::with_capacity(1 << 20),
            sums: vec![],
            len: 0,
        }
    }
    fn write_all(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.len += bytes.len() as u64;
        while !bytes.is_empty() {
            let take = bytes.len().min((1 << 20) - self.piece.len());
            self.piece.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.piece.len() == 1 << 20 {
                self.sums.push(sum(&self.piece));
                self.piece.clear();
            }
        }
        Ok(())
    }
    // The length written, its check, and the writer.
    fn finish(mut self) -> io::Result<(u64, u64, W)> {
        if !self.piece.is_empty() {
            self.sums.push(sum(&self.piece));
        }
        self.out.flush()?;
        Ok((self.len, chain(self.len, &self.sums), self.out))
    }
}

fn chain(len: u64, sums: &[u64]) -> u64 {
    sums.iter()
        .fold(len, |all, &one| fold(all ^ one, 0x9e37_79b9_7f4a_7c15))
}

impl Ledger {
    /// Bring the file up to `snapshot` and `settings`, writing as little as
    /// that takes.
    pub fn save(
        &mut self,
        path: &Path,
        settings: &Settings,
        snapshot: &Snapshot,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let parts: Vec<&View> = snapshot.views.iter().chain(&snapshot.parked).collect();
        let cursors = &snapshot.cursors;
        // Naming the folders still to be read spares the next launch from
        // following every listing to find them. A scan leaves some, and so
        // does a stop between finding a folder and reading it.
        let unread = if snapshot.scanning || snapshot.unread {
            unread(&parts)
        } else {
            vec![]
        };
        let seqs: Vec<u64> = parts.iter().map(|v| v.seq).collect();
        let same_settings = self.generation != 0
            && self.roots == settings.roots
            && self.excluded == settings.excluded
            && self.hidden == settings.hidden;
        let since = if self.seqs.is_empty() {
            vec![0; parts.len()]
        } else {
            self.seqs.clone()
        };
        // Every change since the last save is still named in a log.
        let logged =
            since.len() == parts.len() && parts.iter().zip(&since).all(|(v, &s)| v.lost <= s);
        if same_settings && logged {
            let mut paths = std::collections::BTreeSet::new();
            for (view, &from) in parts.iter().zip(&since) {
                paths.extend(
                    view.log
                        .iter()
                        .filter(|(_, s)| *s > from)
                        .map(|(p, _)| p.clone()),
                );
            }
            if paths.is_empty() && self.cursors == *cursors && self.unread == unread {
                self.seqs = seqs;
                return Ok(());
            }
            // Each changed path as it is now, wherever it is held, or gone.
            let (mut gone, mut changed) = (vec![], vec![]);
            let mut twice = false;
            for p in &paths {
                // A path that is not Unicode cannot round-trip through this
                // format on every platform. Its folder is read again instead.
                let Some(text) = p.to_str() else {
                    continue;
                };
                if parts.iter().filter(|v| v.find(p).is_some()).count() > 1 {
                    twice = true;
                    break;
                }
                match parts.iter().find_map(|v| v.find(p)) {
                    Some(f) => changed.push(f.block.directory(f.index)),
                    None => gone.push(text),
                }
            }
            let mut record = vec![];
            record.extend_from_slice(&self.generation.to_le_bytes());
            cursors_and_unread(&mut record, cursors, &unread);
            put(&mut record, gone.len() as u64);
            for path in &gone {
                put(&mut record, path.len() as u64);
                record.extend_from_slice(path.as_bytes());
            }
            run_of(
                changed
                    .iter()
                    .map(|d| (d.path.to_str().unwrap_or_default(), d)),
                &mut record,
            );
            let framed = 16 + record.len() as u64;
            // A log that is not as this ledger left it, cut short by a crash or
            // written by someone else, is not added to: the whole file is
            // written again instead.
            let as_left = fs::metadata(log_path(path)).map_or(0, |m| m.len()) == self.log;
            if !twice && as_left && (self.log + framed) * 4 <= self.base {
                if stop.load(Ordering::Relaxed) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let mut open = fs::OpenOptions::new();
                open.write(true).create(true).truncate(false);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
                let mut file = open.open(log_path(path))?;
                // Whatever a crash left after the last whole record goes.
                file.set_len(self.log)?;
                io::Seek::seek(&mut file, io::SeekFrom::Start(self.log))?;
                let mut out = Vec::with_capacity(framed as usize);
                out.extend_from_slice(&(record.len() as u64).to_le_bytes());
                out.extend_from_slice(&checksum(&record).to_le_bytes());
                out.extend_from_slice(&record);
                file.write_all(&out)?;
                file.sync_data()?;
                self.log += framed;
                self.seqs = seqs;
                self.cursors = cursors.to_vec();
                self.unread = unread;
                return Ok(());
            }
        }
        // The whole file, under a new generation, written in path order as
        // it is encoded, so it is never held in memory whole.
        let generation = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), path) | 1;
        let mut prefix = vec![];
        prefix.extend_from_slice(&generation.to_le_bytes());
        for paths in [&settings.roots, &settings.excluded] {
            put(&mut prefix, paths.len() as u64);
            for path in paths {
                text(&mut prefix, path);
            }
        }
        cursors_and_unread(&mut prefix, cursors, &unread);
        let runs: Vec<Run> = parts.iter().flat_map(|v| v.runs.iter().cloned()).collect();
        let total = replace(path, stop, |file, _| {
            let mut out = Encoder::new(file, &prefix)?;
            merged_all(&runs, |f, p| {
                // A path that is not Unicode cannot round-trip through this
                // format on every platform. Its folder is read again instead.
                if let Ok(text) = std::str::from_utf8(p) {
                    out.add(|run, previous| encode_folder(f, text, previous, run), text);
                }
            });
            out.finish(settings.hidden)
        })?;
        // The old log belongs to the old generation and is never read again.
        let _ = fs::remove_file(log_path(path));
        *self = Ledger {
            generation,
            base: total,
            log: 0,
            seqs,
            cursors: cursors.to_vec(),
            unread,
            roots: settings.roots.clone(),
            excluded: settings.excluded.clone(),
            hidden: settings.hidden,
            version: VERSION,
        };
        Ok(())
    }
}

// Writes the whole file in path order as folders come: runs of about RUN
// bytes, each decodable on its own and each behind its length, then a
// length of nothing to end. The header is written last, over the start.
struct Encoder<'a> {
    body: Summed<io::BufWriter<&'a mut fs::File>>,
    run: Vec<u8>,
    count: u64,
    previous: String,
    failed: Option<io::Error>,
}

impl<'a> Encoder<'a> {
    fn new(file: &'a mut fs::File, prefix: &[u8]) -> io::Result<Self> {
        let mut body = Summed::new(io::BufWriter::with_capacity(1 << 20, file));
        body.write_all(prefix)?;
        Ok(Self {
            body,
            run: vec![],
            count: 0,
            previous: String::new(),
            failed: None,
        })
    }

    // Add a folder at `path`, encoded against the path before it.
    fn add(&mut self, encode: impl FnOnce(&mut Vec<u8>, &str), path: &str) {
        if self.failed.is_some() {
            return;
        }
        encode(&mut self.run, &self.previous);
        self.count += 1;
        self.previous.clear();
        self.previous.push_str(path);
        if self.run.len() >= RUN
            && let Err(e) = self.emit()
        {
            self.failed = Some(e);
        }
    }

    fn emit(&mut self) -> io::Result<()> {
        let mut head = vec![];
        put(&mut head, self.count);
        let mut length = vec![];
        put(&mut length, (head.len() + self.run.len()) as u64);
        self.body.write_all(&length)?;
        self.body.write_all(&head)?;
        self.body.write_all(&self.run)?;
        self.run.clear();
        self.count = 0;
        // A run is read on its own, so it starts from no path.
        self.previous.clear();
        Ok(())
    }

    // The file's length.
    fn finish(mut self, hidden: bool) -> io::Result<u64> {
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        if self.count > 0 {
            self.emit()?;
        }
        self.body.write_all(&[0])?;
        let (len, check, out) = self.body.finish()?;
        let file = out.into_inner().map_err(|e| e.into_error())?;
        let mut head = [0_u8; HEADER];
        head[..8].copy_from_slice(MAGIC);
        head[8..12].copy_from_slice(&VERSION.to_le_bytes());
        head[12..16].copy_from_slice(&u32::from(hidden).to_le_bytes());
        head[16..24].copy_from_slice(&len.to_le_bytes());
        head[24..32].copy_from_slice(&check.to_le_bytes());
        io::Seek::seek(&mut *file, io::SeekFrom::Start(0))?;
        file.write_all(&head)?;
        Ok(HEADER as u64 + len)
    }
}

/// Write a whole index from listings given one at a time in path order, as
/// `fill` passes them to its argument, never holding them all.
pub fn write_sorted(
    path: &Path,
    settings: &Settings,
    fill: impl FnOnce(&mut dyn FnMut(&Directory)),
) -> io::Result<()> {
    let generation = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), path) | 1;
    let mut prefix = vec![];
    prefix.extend_from_slice(&generation.to_le_bytes());
    for paths in [&settings.roots, &settings.excluded] {
        put(&mut prefix, paths.len() as u64);
        for path in paths {
            text(&mut prefix, path);
        }
    }
    cursors_and_unread(&mut prefix, &[], &[]);
    replace(path, &AtomicBool::new(false), |file, _| {
        let mut out = Encoder::new(file, &prefix)?;
        fill(&mut |dir: &Directory| {
            if let Some(text) = dir.path.to_str() {
                out.add(|run, previous| encode(dir, text, previous, run), text);
            }
        });
        out.finish(settings.hidden)
    })?;
    let _ = fs::remove_file(log_path(path));
    Ok(())
}

// Folders a listing names that are not held: what a scan has still to read.
// Walking in path order, each folder's subfolders follow it, so those not
// seen by the time the walk leaves it were never read.
fn unread(views: &[&View]) -> Vec<PathBuf> {
    let mut out = vec![];
    for view in views {
        let mut stack: Vec<(PathBuf, std::collections::BTreeSet<String>)> = vec![];
        let pop = |stack: &mut Vec<(PathBuf, std::collections::BTreeSet<String>)>,
                   out: &mut Vec<PathBuf>| {
            if let Some((path, left)) = stack.pop() {
                out.extend(left.into_iter().map(|name| path.join(name)));
            }
        };
        view.each(|f, p| {
            let path = crate::folders::path_of(p);
            while stack.last().is_some_and(|(top, _)| !path.starts_with(top)) {
                pop(&mut stack, &mut out);
            }
            if let Some((top, names)) = stack.last_mut()
                && path.parent() == Some(top.as_path())
                && let Some(name) = path.file_name().and_then(|n| n.to_str())
            {
                names.remove(name);
            }
            let names = f
                .entries()
                .iter()
                .filter(|e| e.kind() == Kind::Folder)
                .map(|e| f.name(e).into_owned())
                .collect();
            stack.push((path, names));
        });
        while !stack.is_empty() {
            pop(&mut stack, &mut out);
        }
    }
    out
}

/// Write the whole index at once from these listings.
pub fn save<'a>(
    path: &Path,
    settings: &Settings,
    dirs: impl Iterator<Item = &'a Directory>,
    cursors: &[Cursor],
    stop: &AtomicBool,
) -> io::Result<()> {
    let copies: Vec<Directory> = dirs.map(Directory::copy).collect();
    let mut snapshot = Snapshot::from_dirs(copies);
    snapshot.cursors = cursors.to_vec();
    // Whether a scan is still going is not known here: name what is unread.
    snapshot.scanning = true;
    Ledger::default().save(path, settings, &snapshot, stop)
}

/// The whole copy alone, without the log of changes after it.
pub fn parse(bytes: &[u8], hidden: bool) -> Option<Saved> {
    read(bytes, bytes.len() as u64, hidden, None)
}

// How much of the file is read at a time: whole megabytes, so the check is
// taken over the same pieces it was written with.
const BLOCK: usize = if cfg!(test) { 1 << 20 } else { 32 << 20 };

// The body of a file, read a block at a time, with the sums of what has
// been read so far.
struct Body<R> {
    from: R,
    buffer: Vec<u8>,
    // Where the unread part of the buffer starts.
    at: usize,
    left: u64,
    sums: Vec<u64>,
}

impl<R: Read> Body<R> {
    // Read the next block. Returns false at the end of the body.
    fn more(&mut self) -> Option<bool> {
        if self.left == 0 {
            return Some(false);
        }
        self.buffer.drain(..self.at);
        self.at = 0;
        let start = self.buffer.len();
        let take = self.left.min(BLOCK as u64) as usize;
        self.buffer.resize(start + take, 0);
        self.from.read_exact(&mut self.buffer[start..]).ok()?;
        self.left -= take as u64;
        let pieces: Vec<_> = self.buffer[start..].chunks(1 << 20).collect();
        self.sums
            .extend(spread(&pieces, cores(), |piece| sum(piece)));
        Some(true)
    }
    fn rest(&self) -> &[u8] {
        &self.buffer[self.at..]
    }
    // Read until `parse` succeeds on what is buffered, and step past what it took.
    fn take<T>(&mut self, mut parse: impl FnMut(&mut Reader) -> Option<T>) -> Option<T> {
        loop {
            let mut r = Reader(self.rest());
            if let Some(found) = parse(&mut r) {
                self.at = self.buffer.len() - r.0.len();
                return Some(found);
            }
            // Twice as much each time, so a long part is parsed a few
            // times rather than once per block.
            let mut read = false;
            for _ in 0..(self.rest().len() / BLOCK).max(1) {
                read |= self.more()?;
            }
            if !read {
                return None;
            }
        }
    }
}

// Read a copy from `from`, `total` bytes long, a block at a time. Folders
// are decoded as their runs arrive, so the file is never held whole.
// With `kept`, the copy's folders are taken from the map file there when it
// maps this very copy, and nothing more of the file is read. Otherwise they
// are read and the map file written as they are, for the next launch.
fn read(mut from: impl Read, total: u64, hidden: bool, kept: Option<&Path>) -> Option<Saved> {
    let mut head = [0_u8; HEADER];
    from.read_exact(&mut head).ok()?;
    let word = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    let version = u32::from_le_bytes(head[8..12].try_into().unwrap());
    let len = word(16);
    if &head[..8] != MAGIC
        || !(4..=VERSION).contains(&version)
        || head[12..16] != u32::from(hidden).to_le_bytes()
        || Some(len) != total.checked_sub(HEADER as u64)
    {
        return None;
    }
    let mut body = Body {
        from,
        buffer: vec![],
        at: 0,
        left: len,
        sums: vec![],
    };
    let mut saved = Saved::default();
    let (roots, excluded, cursors, unread) = body.take(|r| {
        let generation = r.fixed()?;
        let mut roots = vec![];
        for _ in 0..r.size()? {
            roots.push(PathBuf::from(r.text()?));
        }
        let mut excluded = vec![];
        for _ in 0..r.size()? {
            excluded.push(PathBuf::from(r.text()?));
        }
        let (mut cursors, mut unread) = (vec![], vec![]);
        read_cursors_and_unread(r, &mut cursors, &mut unread)?;
        saved.ledger.generation = generation;
        Some((roots, excluded, cursors, unread))
    })?;
    (saved.roots, saved.excluded, saved.cursors, saved.unread) = (roots, excluded, cursors, unread);
    let finish = |mut saved: Saved| {
        let ledger = &mut saved.ledger;
        ledger.base = total;
        ledger.version = version;
        ledger.cursors = saved.cursors.clone();
        ledger.unread = saved.unread.clone();
        ledger.roots = saved.roots.clone();
        ledger.excluded = saved.excluded.clone();
        ledger.hidden = hidden;
        Some(saved)
    };
    let kept = kept.filter(|_| version == VERSION);
    if let Some(run) = kept.and_then(|p| crate::folders::open_map(p, saved.ledger.generation)) {
        saved.run = run;
        return finish(saved);
    }
    // Version 4 lists the lengths of its runs first. Version 5 puts each
    // length before its run and ends with a length of nothing.
    let listed = if version == 4 {
        let count = body.take(|r| r.size())?;
        if count as u64 > len {
            return None;
        }
        Some(body.take(|r| (0..count).map(|_| r.size()).collect::<Option<Vec<_>>>())?)
    } else {
        None
    };
    let mut next = 0;
    // Since 7 folders come in path order and go straight into blocks.
    // Before, they came in the order of their text and are sorted first.
    let built = match kept {
        Some(p) => RunBuilder::to_file(p, saved.ledger.generation),
        None => RunBuilder::default(),
    };
    let (mut built, mut unsorted, mut last) = (built, vec![], vec![]);
    loop {
        // Every run whole in the buffer, decoded side by side.
        let mut runs = vec![];
        let mut r = Reader(body.rest());
        let ended = loop {
            let before = r.0;
            let length = match &listed {
                Some(all) => match all.get(next) {
                    Some(&length) => length,
                    None => break true,
                },
                None => match r.size() {
                    Some(0) => break true,
                    Some(length) => length,
                    None => break false,
                },
            };
            let Some(run) = r.bytes(length) else {
                r.0 = before;
                break false;
            };
            next += 1;
            runs.push(run);
        };
        let used = body.rest().len() - r.0.len();
        let decoded = spread(&runs, cores(), |run| read_run(run, version));
        for dirs in decoded {
            for (dir, _) in dirs? {
                if version < 7 {
                    unsorted.push(dir);
                    continue;
                }
                // In path order, or the file is not one this build wrote.
                let key = dir.path.as_os_str().as_encoded_bytes();
                if crate::folders::order(&last, key) == std::cmp::Ordering::Greater {
                    return None;
                }
                last.clear();
                last.extend_from_slice(key);
                built.push(&dir);
            }
        }
        body.at += used;
        if ended {
            break;
        }
        if !body.more()? {
            return None;
        }
    }
    // Nothing may follow, and every byte must be as written.
    if !body.rest().is_empty() || body.left != 0 {
        return None;
    }
    if chain(len, &body.sums) != word(24) {
        return None;
    }
    saved.run = if version < 7 {
        crate::folders::build(unsorted)
    } else {
        built.finish()
    };
    finish(saved)
}

// Apply the records of `log` that follow the copy in `saved`, in order,
// until one is missing, damaged or of another generation.
fn replay(saved: &mut Saved, log: &[u8]) {
    let mut at = 0;
    let mut records = vec![];
    while let Some(head) = log.get(at..at + 16) {
        let len = u64::from_le_bytes(head[..8].try_into().unwrap());
        let check = u64::from_le_bytes(head[8..].try_into().unwrap());
        let Some(record) = usize::try_from(len)
            .ok()
            .and_then(|n| log.get(at + 16..(at + 16).checked_add(n)?))
        else {
            break;
        };
        if checksum(record) != check
            || record.get(..8) != Some(&saved.ledger.generation.to_le_bytes()[..])
        {
            break;
        }
        records.push(&record[8..]);
        at += 16 + record.len();
    }
    if records.is_empty() {
        return;
    }
    let mut folders = Folders::from_run(std::mem::take(&mut saved.run), false);
    let mut cursors = saved.cursors.clone();
    let mut unread = saved.unread.clone();
    let mut valid = 0;
    for (n, record) in records.iter().enumerate() {
        let mut r = Reader(record);
        let applied = (|| {
            let (mut c, mut u) = (vec![], vec![]);
            read_cursors_and_unread(&mut r, &mut c, &mut u)?;
            let mut gone = vec![];
            for _ in 0..r.size()? {
                gone.push(r.text()?.to_owned());
            }
            let dirs = read_run(r.0, saved.ledger.version)?;
            Some((c, u, gone, dirs))
        })();
        let Some((c, u, gone, dirs)) = applied else {
            break;
        };
        for path in gone {
            folders.remove_one(Path::new(&path));
        }
        for (dir, _) in dirs {
            folders.insert(Arc::new(dir));
        }
        (cursors, unread) = (c, u);
        valid = n + 1;
    }
    let length: usize = records[..valid].iter().map(|r| 24 + r.len()).sum();
    // The changes stay a run of their own beside the copy: merging them in
    // would rewrite the whole index at every launch.
    let mut runs = folders.into_runs().into_iter();
    saved.run = runs.next().unwrap_or_default();
    saved.extra = runs.collect();
    saved.cursors = cursors.clone();
    saved.unread = unread.clone();
    saved.ledger.cursors = cursors;
    saved.ledger.unread = unread;
    saved.ledger.log = length as u64;
}

/// The copy and every change logged after it.
pub fn load(path: &Path, hidden: bool) -> Option<Saved> {
    let file = fs::File::open(path).ok()?;
    let total = file.metadata().ok()?.len();
    // In the low-memory mode the copy is kept as a map file beside it too.
    let kept = crate::folders::spilling().then(|| path.with_extension("map"));
    let mut saved = read(
        io::BufReader::with_capacity(1 << 16, file),
        total,
        hidden,
        kept.as_deref(),
    )?;
    if let Ok(log) = fs::read(log_path(path)) {
        replay(&mut saved, &log);
    }
    // A copy in an earlier layout is written whole in this one next time,
    // rather than logging this layout's changes after it.
    if saved.ledger.version < VERSION {
        saved.ledger.generation = 0;
    }
    // Before 8 the names to leave out were written down but not left out.
    if saved.ledger.version < 8 {
        saved.excluded.retain(|p| !crate::rules::is_pattern(p));
    }
    Some(saved)
}

#[cfg(not(target_os = "android"))]
fn hold(file: &fs::File) -> io::Result<()> {
    Ok(file.try_lock()?)
}

#[cfg(not(target_os = "android"))]
fn let_go(file: &fs::File) {
    let _ = file.unlock();
}

// The standard library has no file locks for Android, though its kernel does.
#[cfg(target_os = "android")]
fn hold(file: &fs::File) -> io::Result<()> {
    const EXCLUSIVE: std::ffi::c_int = 2;
    const NO_WAIT: std::ffi::c_int = 4;
    lock(file, EXCLUSIVE | NO_WAIT)
}

#[cfg(target_os = "android")]
fn let_go(file: &fs::File) {
    const UNLOCK: std::ffi::c_int = 8;
    let _ = lock(file, UNLOCK);
}

#[cfg(target_os = "android")]
fn lock(file: &fs::File, how: std::ffi::c_int) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn flock(fd: std::ffi::c_int, how: std::ffi::c_int) -> std::ffi::c_int;
    }
    // The descriptor is open for as long as the call takes.
    match unsafe { flock(file.as_raw_fd(), how) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// A lock file that is held, until this is dropped.
pub struct Claim(fs::File);

impl Claim {
    pub fn file(&self) -> &fs::File {
        &self.0
    }
}

impl Drop for Claim {
    // Closing the file alone is not enough: a program that another thread
    // starts just now has it open too until it runs, and with it the lock.
    fn drop(&mut self) {
        let_go(&self.0);
    }
}

/// The right to write the index at `path`, held until what is returned is
/// dropped. Two writers would each cut off the other's changes, so a
/// second program, or a second copy of the app, only reads. The error is
/// `WouldBlock` only where another program has it.
pub fn claim(path: &Path) -> io::Result<Claim> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    hold(&lock)?;
    let lock = Claim(lock);
    // Only the writer may clear what an interrupted save left: another
    // program's file in progress is not litter.
    clear(path, false);
    Ok(lock)
}

/// Remove what an interrupted save left beside the index and, with `all`,
/// the index itself and its log.
pub fn clear(path: &Path, all: bool) {
    if all {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(log_path(path));
        let _ = fs::remove_file(path.with_extension("map"));
    }
    let (Some(folder), Some(stem)) = (path.parent(), path.file_stem()) else {
        return;
    };
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = PathBuf::from(item.file_name());
        let ours = name
            .file_stem()
            .is_some_and(|s| Path::new(s).file_stem() == Some(stem));
        if ours && name.extension().is_some_and(|e| e == "tmp") {
            let _ = fs::remove_file(item.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A program being started has what is open here until it runs, and so has
    // the lock as well for that moment.
    #[cfg(unix)]
    #[test]
    fn what_is_let_go_of_can_be_had_again_while_programs_start() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let folder = std::env::temp_dir().join(format!("bit-claim-{}", std::process::id()));
        let path = folder.join("pictures.bin");
        let done = AtomicBool::new(false);
        let refused = std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !done.load(Relaxed) {
                        let _ = std::process::Command::new("true").status();
                    }
                });
            }
            let refused = (0..3000).filter(|_| claim(&path).is_err()).count();
            done.store(true, Relaxed);
            refused
        });
        let held = claim(&path).unwrap();
        assert!(claim(&path).is_err());
        drop(held);
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(refused, 0);
    }

    fn folders() -> Vec<Directory> {
        let mut all = vec![];
        for n in 0..3000 {
            let mut dir = Directory::new(Arc::from(
                PathBuf::from(format!("/data/{:05}/inner", n)).as_path(),
            ));
            // One folder far larger than a block, the rest small.
            let count = if n == 1500 { 120_000 } else { n % 40 };
            for i in 0..count {
                dir.push(
                    &format!("File-{n}-{i}.Txt"),
                    i % 7 == 0,
                    i as u64,
                    1_700_000_000 + i as i64,
                );
            }
            all.push(dir);
        }
        all
    }

    fn settings() -> Settings {
        Settings {
            roots: vec!["/data".into()],
            hidden: false,
            excluded: vec!["/data/skip".into()],
        }
    }

    type Listing = (PathBuf, Vec<(String, u64, i64, Kind)>);

    // What each folder lists, folders by path and entries by name.
    fn listing(d: &Directory) -> Listing {
        let mut entries: Vec<_> = d
            .entries
            .iter()
            .map(|e| (d.name(e).into_owned(), e.size(), e.modified(), e.kind()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        (d.path.to_path_buf(), entries)
    }

    fn listed(run: &Run) -> Vec<Listing> {
        let mut all = vec![];
        run.each(|f, _| all.push(listing(&f.block.directory(f.index))));
        all
    }

    fn of<'a>(dirs: impl IntoIterator<Item = &'a Directory>) -> Vec<Listing> {
        let mut all: Vec<_> = dirs.into_iter().map(listing).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    fn same(a: &Saved, b: &[Directory]) {
        assert_eq!(listed(&a.run), of(b));
    }

    #[test]
    fn a_file_written_and_read_in_pieces_is_whole() {
        let dirs = folders();
        let place = std::env::temp_dir().join(format!("bit-stream-{}", std::process::id()));
        let file = place.join("index.bin");
        let stop = AtomicBool::new(false);
        save(&file, &settings(), dirs.iter(), &[], &stop).unwrap();
        let bytes = fs::read(&file).unwrap();
        assert!(bytes.len() > 4 * BLOCK, "the test spans several blocks");
        // The check written as the file streamed out is the one over its body.
        assert_eq!(
            u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
            checksum(&bytes[HEADER..])
        );
        let back = load(&file, false).unwrap();
        same(&back, &dirs);
        assert_eq!(back.ledger.base, bytes.len() as u64);
        assert_eq!(back.excluded, settings().excluded);
        // Cut anywhere, or changed anywhere, it is refused.
        for at in [HEADER, HEADER + 9, bytes.len() / 3, bytes.len() - 1] {
            assert!(parse(&bytes[..at], false).is_none());
            let mut bad = bytes.clone();
            bad[at] ^= 0x10;
            assert!(parse(&bad, false).is_none());
        }
        let _ = fs::remove_dir_all(&place);
    }

    // Before 8 a name kept its accents folded; it is folded again on reading.
    #[test]
    fn names_from_version_seven_are_folded_again() {
        let mut dir = Directory::new(Arc::from(Path::new("/data")));
        for own in ["Résumé.pdf", "Re\u{301}sume\u{301}.txt"] {
            let old = own.to_lowercase();
            let start = dir.names.len();
            dir.names.push_str(&old);
            dir.entries
                .push(Entry::new(start, old.len(), Kind::of(&old), ORIGINAL, 1, 2));
            dir.names.push_str(own);
            dir.names.push('\0');
        }
        (dir.id, dir.stamp) = (5, 6);
        let mut out = vec![];
        encode(&dir, "/data", "", &mut out);
        let (back, _) = decode(
            &mut Reader(&out),
            &mut String::new(),
            &mut { usize::MAX },
            7,
        )
        .unwrap();
        // So that a folder which stands as it did is not read again.
        assert_eq!((back.id, back.stamp), (5, 6));
        let read: Vec<_> = back
            .entries
            .iter()
            .map(|e| (back.folded(e).to_owned(), back.name(e).into_owned()))
            .collect();
        assert_eq!(
            read,
            [
                ("resume.pdf".to_owned(), "Résumé.pdf".to_owned()),
                (
                    "resume.txt".to_owned(),
                    "Re\u{301}sume\u{301}.txt".to_owned()
                )
            ]
        );
    }

    // The layout written before 5 lists every run's length first.
    #[test]
    fn a_file_of_version_four_is_still_read() {
        let dirs = folders();
        let mut sorted: Vec<_> = dirs.iter().map(|d| (d.path.to_str().unwrap(), d)).collect();
        sorted.sort_unstable_by_key(|d| d.0);
        let mut body = vec![];
        body.extend_from_slice(&7_u64.to_le_bytes());
        for paths in [&settings().roots, &settings().excluded] {
            put(&mut body, paths.len() as u64);
            for path in paths {
                text(&mut body, path);
            }
        }
        cursors_and_unread(&mut body, &[], &[]);
        // Folders as that layout kept them: each name folded, then its own
        // spelling and a NUL where that differs.
        let old = |dir: &Directory, path: &str, previous: &str, out: &mut Vec<u8>| {
            let shared = path
                .bytes()
                .zip(previous.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            put(out, shared as u64);
            put(out, (path.len() - shared) as u64);
            out.extend_from_slice(&path.as_bytes()[shared..]);
            put(out, dir.id);
            out.extend_from_slice(&dir.stamp.to_le_bytes());
            let mut names = String::new();
            let mut entries = vec![];
            for e in &dir.entries {
                let (own, folded) = (dir.name(e), dir.folded(e));
                names.push_str(folded);
                let differs = *own != *folded;
                if differs {
                    names.push_str(&own);
                    names.push('\0');
                }
                entries.push((
                    u8::from(e.kind() == Kind::Folder) | u8::from(differs) << 1,
                    folded.len(),
                    e.size(),
                    e.modified(),
                ));
            }
            put(out, entries.len() as u64);
            put(out, names.len() as u64);
            let mut last = 0_i64;
            for (flags, len, size, modified) in entries {
                out.push(flags);
                put(out, len as u64);
                put(out, size);
                let delta = modified.wrapping_sub(last);
                put(out, (delta << 1 ^ delta >> 63) as u64);
                last = modified;
            }
            out.extend_from_slice(names.as_bytes());
        };
        let runs: Vec<Vec<u8>> = sorted
            .chunks(97)
            .map(|chunk| {
                let mut run = vec![];
                put(&mut run, chunk.len() as u64);
                let mut previous = "";
                for (path, dir) in chunk {
                    old(dir, path, previous, &mut run);
                    previous = path;
                }
                run
            })
            .collect();
        put(&mut body, runs.len() as u64);
        for run in &runs {
            put(&mut body, run.len() as u64);
        }
        runs.iter().for_each(|run| body.extend_from_slice(run));
        let mut file = vec![0; HEADER];
        file[..8].copy_from_slice(MAGIC);
        file[8..12].copy_from_slice(&4_u32.to_le_bytes());
        file[16..24].copy_from_slice(&(body.len() as u64).to_le_bytes());
        file[24..32].copy_from_slice(&checksum(&body).to_le_bytes());
        file.extend_from_slice(&body);
        let back = parse(&file, false).unwrap();
        assert_eq!(back.ledger.generation, 7);
        assert_eq!(listed(&back.run), of(sorted.iter().map(|d| d.1)));
        assert!(parse(&file[..file.len() - 1], false).is_none());
    }

    // Every spelling comes back as given, from memory and from the file.
    #[test]
    fn every_spelling_survives() {
        let long: String = (0..700)
            .map(|i| if i % 3 == 0 { 'Q' } else { 'q' })
            .collect();
        let names = [
            "readme",
            "Readme",
            "ReadMe.TXT",
            "a",
            "A",
            "AB",
            "Ab1",
            "x-Y_z",
            "ÄBC",
            "café",
            "Café",
            "İstanbul",
            "ẞdata",
            "ΣΊΣΥΦΟΣ",
            "日本語.txt",
            "1234567",
            "ABCDEFGH",
            &long,
        ];
        let mut dir = Directory::new(Arc::from(Path::new("/s")));
        for (i, name) in names.iter().enumerate() {
            dir.push(
                name,
                i % 4 == 0,
                i as u64 * 1_000_000_007,
                i as i64 * 86_400,
            );
        }
        let check = |dir: &Directory| {
            for (e, name) in dir.entries.iter().zip(names) {
                assert_eq!(dir.name(e), name);
                assert_eq!(dir.folded(e), crate::index::fold(name));
            }
        };
        check(&dir);
        let place = std::env::temp_dir().join(format!("bit-spell-{}", std::process::id()));
        let file = place.join("index.bin");
        save(
            &file,
            &settings(),
            [&dir].into_iter(),
            &[],
            &AtomicBool::new(false),
        )
        .unwrap();
        let back = load(&file, false).unwrap();
        assert_eq!(listed(&back.run), of([&dir]));
        let _ = fs::remove_dir_all(&place);
        assert_eq!(std::mem::size_of::<Entry>(), 16);
    }

    fn mk(path: &str, names: &[(&str, bool)], id: u64) -> Directory {
        let mut d = Directory::new(Arc::from(Path::new(path)));
        for (n, f) in names {
            d.push(n, *f, 1, 1_700_000_000);
        }
        d.id = id;
        d
    }

    fn snap(tree: &mut Folders, dormant: &mut Folders) -> Snapshot {
        Snapshot {
            views: vec![tree.view()],
            parked: vec![dormant.view()],
            ..Snapshot::default()
        }
    }

    // A location retired while an empty folder took its place: the tree holds
    // the empty folder at R, what was set aside holds the full R. An
    // incremental save keeps only one of them.
    #[test]
    fn rv_parked_root_survives_incremental_save() {
        let place = std::env::temp_dir().join(format!("bit-rv1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&place);
        let file = place.join("index.bin");
        let settings = Settings {
            roots: vec!["/data".into(), "/r".into()],
            hidden: false,
            excluded: vec![],
        };
        let mut dirs = vec![
            mk("/r", &[("a", true), ("f.txt", false)], 1),
            mk("/r/a", &[("g.txt", false)], 2),
        ];
        // Filler so the log may be appended to.
        let mut names = vec![];
        for n in 0..2000 {
            names.push(format!("file{n}.txt"));
        }
        let named: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), false)).collect();
        for n in 0..50 {
            dirs.push(mk(&format!("/data/{n:03}"), &named, 100 + n));
        }
        let mut tree = Folders::from_run(crate::folders::build(dirs), false);
        let mut dormant = Folders::default();
        let mut ledger = Ledger::default();
        let stop = AtomicBool::new(false);
        ledger
            .save(&file, &settings, &snap(&mut tree, &mut dormant), &stop)
            .unwrap();
        let s0 = tree.view().seq;
        tree.saved(s0);
        // retire(/r), as Shard::retire does, then the empty folder read at /r.
        let copy = tree.copy_off(Path::new("/r"));
        dormant.remove(Path::new("/r"), |_, _| {});
        dormant.join(copy);
        tree.remove(Path::new("/r/a"), |_, _| {});
        tree.insert(Arc::new(mk("/r", &[], 9)));
        ledger
            .save(&file, &settings, &snap(&mut tree, &mut dormant), &stop)
            .unwrap();
        // (fixed: falls back to a full write)
        let back = load(&file, false).unwrap();
        let copies = back.run.copies(Path::new("/r"));
        let ids: Vec<u64> = copies.iter().map(|&o| back.run.id_at(o)).collect();
        // A full save would write both: the empty one (9) and the set-aside one (1).
        let _ = fs::remove_dir_all(&place);
        assert_eq!(ids.len(), 2, "copies of /r after reload: {ids:?}");
    }

    // A file holding two copies of a path (a location set aside beside the
    // folder now in its place). When the first copy is the one dropped, the
    // second can no longer be found.
    #[test]
    fn rv_second_copy_found_after_first_removed() {
        let settings = Settings {
            roots: vec!["/r".into()],
            hidden: false,
            excluded: vec![],
        };
        let mut tree = Folders::from_run(crate::folders::build(vec![mk("/r", &[], 9)]), false);
        let mut dormant = Folders::from_run(
            crate::folders::build(vec![
                mk("/r", &[("a", true)], 1),
                mk("/r/a", &[("g", false)], 2),
            ]),
            false,
        );
        let place = std::env::temp_dir().join(format!("bit-rv2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&place);
        let file = place.join("index.bin");
        Ledger::default()
            .save(
                &file,
                &settings,
                &snap(&mut tree, &mut dormant),
                &AtomicBool::new(false),
            )
            .unwrap();
        let mut back = load(&file, false).unwrap();
        let _ = fs::remove_dir_all(&place);
        let copies = back.run.copies(Path::new("/r"));
        assert_eq!(copies.len(), 2);
        // The disk now has id 1 again: keep the second, drop the first (shard()).
        let keep = copies
            .iter()
            .copied()
            .find(|&o| back.run.id_at(o) == 1)
            .unwrap();
        for &o in copies.iter().filter(|&&o| o != keep) {
            back.run.remove_at(o);
        }
        assert_eq!(back.run.find_path(Path::new("/r")), Some(keep));
    }

    #[test]
    fn rv_copies_across_restart() {
        let mut dirs = vec![];
        for n in 0..15 {
            dirs.push(mk(&format!("/a{n:02}"), &[], n));
        }
        dirs.push(mk("/r", &[], 100));
        dirs.push(mk("/r", &[("x", false)], 101));
        let run = crate::folders::build(dirs);
        assert_eq!(run.copies(Path::new("/r")).len(), 2);
    }

    #[test]
    fn rv_dead_first_copy_leads_to_two_live() {
        let mut run = crate::folders::build(vec![mk("/r", &[], 9), mk("/r", &[("a", true)], 1)]);
        run.remove_at(0);
        let mut tree = Folders::from_run(run, false);
        assert!(tree.contains(Path::new("/r")));
        tree.insert(Arc::new(mk("/r", &[("a", true), ("b", false)], 1)));
        let mut n = 0;
        tree.view().each(|_, p| {
            if p == b"/r" {
                n += 1
            }
        });
        assert_eq!(n, 1, "live copies of /r");
    }

    #[test]
    fn rv_copies_across_block() {
        let mut dirs = vec![];
        for n in 0..crate::folders::FOLDERS_FOR_TEST - 1 {
            dirs.push(mk(&format!("/a{n:05}"), &[], n as u64));
        }
        dirs.push(mk("/r", &[], 100000));
        dirs.push(mk("/r", &[("x", false)], 100001));
        let mut run = crate::folders::build(dirs);
        let c = run.copies(Path::new("/r"));
        assert_eq!(c.len(), 2);
        run.remove_at(c[0]);
        assert_eq!(run.find_path(Path::new("/r")), Some(c[1]));
        run.remove_at(c[1]);
        assert_eq!(run.find_path(Path::new("/r")), None);
    }

    // After an update of the app, the map file 1.0 kept is not trusted to be
    // laid out as now: the first load reads the copy and writes a new one,
    // which the next load maps.
    #[test]
    fn a_map_kept_by_an_earlier_version_is_written_again() {
        let _turn = crate::folders::TURNS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dirs = folders();
        let place = std::env::temp_dir().join(format!("bit-upgrade-{}", std::process::id()));
        let _ = fs::remove_dir_all(&place);
        let file = place.join("index.bin");
        let map = file.with_extension("map");
        let stop = AtomicBool::new(false);
        save(&file, &settings(), dirs.iter(), &[], &stop).unwrap();
        crate::folders::spill_to(Some(place.clone()));
        let mut saved = load(&file, false).unwrap();
        let generation = saved.ledger.generation;
        saved.run = Run::default();
        let now = fs::read(&map).unwrap();
        crate::folders::as_version_2(&map);
        let old = fs::read(&map).unwrap();
        assert_ne!(old, now);
        assert!(crate::folders::open_map(&map, generation).is_none());
        for _ in 0..2 {
            let loaded = load(&file, false).unwrap();
            same(&loaded, &dirs);
            assert!(fs::read(&map).unwrap() == now);
        }
        assert!(crate::folders::open_map(&map, generation).is_some());
        crate::folders::spill_to(None);
        let _ = fs::remove_dir_all(&place);
    }

    // In the low-memory mode the copy is kept as a map file: the next load
    // maps it instead of reading, one that is damaged is written again, and
    // changes logged since sit on top either way.
    #[test]
    fn a_kept_map_is_reused_and_a_damaged_one_written_again() {
        let _turn = crate::folders::TURNS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dirs = folders();
        let place = std::env::temp_dir().join(format!("bit-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&place);
        let file = place.join("index.bin");
        let map = file.with_extension("map");
        save(
            &file,
            &settings(),
            dirs.iter(),
            &[],
            &AtomicBool::new(false),
        )
        .unwrap();
        crate::folders::spill_to(Some(place.clone()));
        let first = load(&file, false).unwrap();
        assert!(map.exists(), "no map file kept");
        same(&first, &dirs);
        let size = fs::metadata(&map).unwrap().len();
        let second = load(&file, false).unwrap();
        same(&second, &dirs);
        assert!(matches!(
            second.run.blocks()[0].ids,
            crate::map::Slab::Mapped(..)
        ));
        // Damaged: cut short. Read again from the copy, and kept anew.
        let bytes = fs::read(&map).unwrap();
        drop((first, second));
        fs::write(&map, &bytes[..bytes.len() / 2]).unwrap();
        let third = load(&file, false).unwrap();
        same(&third, &dirs);
        assert_eq!(fs::metadata(&map).unwrap().len(), size);
        // Damaged inside, its end intact: every byte of what it maps counts.
        drop(third);
        for at in [bytes.len() / 5, bytes.len() / 3, bytes.len() / 2] {
            let mut flipped = bytes.clone();
            flipped[at] ^= 0x40;
            fs::write(&map, &flipped).unwrap();
            same(&load(&file, false).unwrap(), &dirs);
        }
        // A map of another copy is not used.
        let mut ledger = Ledger::default();
        let mut snapshot = Snapshot::from_dirs(dirs[..10].iter().map(Directory::copy).collect());
        snapshot.scanning = true;
        ledger
            .save(&file, &settings(), &snapshot, &AtomicBool::new(false))
            .unwrap();
        let fourth = load(&file, false).unwrap();
        assert_eq!(fourth.listings().len(), 10);
        crate::folders::spill_to(None);
        let _ = fs::remove_dir_all(&place);
    }
}
