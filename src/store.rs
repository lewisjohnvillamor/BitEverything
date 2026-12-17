//! One sequential file restores the whole index, so a launch costs a single
//! read instead of a seek per folder. The layout is explicit little-endian
//! and versioned. A file this build cannot prove sound is ignored and rebuilt.
use crate::{
    index::{Directory, Entry, Kind, Settings},
    system::{cores, spread},
};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

const MAGIC: &[u8; 8] = b"BitEvIdx";
// Goes up with every change to the layout, so no build reads another's file.
const VERSION: u32 = 4;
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
    /// Every folder that had been read, each after the folder that holds it.
    pub dirs: Vec<Directory>,
    pub cursors: Vec<Cursor>,
    /// The locations and exclusions the listings were read under.
    pub roots: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    /// Folders a listing names that had not been read, or could not be.
    pub unread: Vec<PathBuf>,
    /// What the file on disk holds, for the next save to add to.
    pub ledger: Ledger,
}

// Fold a 128-bit product back into 64 bits. Two words per multiply keeps
// the check near memory speed without tables or CPU-specific instructions.
fn fold(a: u64, b: u64) -> u64 {
    let wide = u128::from(a) * u128::from(b);
    wide as u64 ^ (wide >> 64) as u64
}

/// Hashes for the index's own tables with the same step. Folder paths are
/// hashed by the million, and this takes a fraction of the standard
/// hasher's time. Each table draws its own secret, so names chosen to
/// collide in one build of one table collide nowhere else.
#[derive(Clone)]
pub(crate) struct Keyed(u64);

impl Default for Keyed {
    fn default() -> Self {
        Self(std::hash::BuildHasher::hash_one(
            &std::hash::RandomState::new(),
            0,
        ))
    }
}

impl std::hash::BuildHasher for Keyed {
    type Hasher = Folding;
    fn build_hasher(&self) -> Folding {
        Folding(self.0)
    }
}

pub(crate) struct Folding(u64);

impl std::hash::Hasher for Folding {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word) ^ (chunk.len() as u64) << 56);
        }
    }
    fn write_u64(&mut self, word: u64) {
        self.0 = fold(self.0 ^ word, 0x9e37_79b9_7f4a_7c15);
    }
    fn finish(&self) -> u64 {
        fold(self.0, 0xd6e8_feb8_6659_fd93)
    }
}

fn sum(bytes: &[u8]) -> u64 {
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
    sums.iter().fold(bytes.len() as u64, |all, &one| {
        fold(all ^ one, 0x9e37_79b9_7f4a_7c15)
    })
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
    put(out, dir.id);
    out.extend_from_slice(&dir.stamp.to_le_bytes());
    put(out, dir.entries.len() as u64);
    put(out, dir.names.len() as u64);
    let mut last = 0_i64;
    for e in &dir.entries {
        out.push(u8::from(e.kind == Kind::Folder) | u8::from(e.has_original) << 1);
        put(out, u64::from(e.folded_len));
        put(out, e.size);
        // Neighbours in a folder tend to share a date. Zigzag the difference
        // so a small step in either direction stays one or two bytes.
        let delta = e.modified.wrapping_sub(last);
        put(out, (delta << 1 ^ delta >> 63) as u64);
        last = e.modified;
    }
    out.extend_from_slice(dir.names.as_bytes());
}

// `budget` is how many more bytes of paths a run may unfold to. A crafted
// run could otherwise repeat one long path for a few bytes each time.
fn decode(r: &mut Reader, previous: &mut String, budget: &mut usize) -> Option<(Directory, u64)> {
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
    dir.entries.reserve_exact(count);
    let mut modified = 0_i64;
    for _ in 0..count {
        let flags = r.byte()?;
        let folded_len = u16::try_from(r.number()?).ok()?;
        let size = r.number()?;
        let delta = r.number()?;
        modified = modified.wrapping_add((delta >> 1) as i64 ^ -((delta & 1) as i64));
        if flags > 3 {
            return None;
        }
        dir.entries.push(Entry {
            size,
            modified,
            start: 0,
            folded_len,
            has_original: flags & 2 != 0,
            kind: if flags & 1 != 0 {
                Kind::Folder
            } else {
                Kind::Other
            },
        });
    }
    dir.names = String::from_utf8(r.bytes(len)?.to_vec()).ok()?;
    let digest = sum(&whole[..whole.len() - r.0.len()]);
    // Rebuild offsets from the lengths and prove every slice the search
    // will take, so a damaged file can never index out of bounds. Types are
    // derived again, so a later build may classify more extensions.
    let mut start = 0;
    for e in &mut dir.entries {
        let end = start + usize::from(e.folded_len);
        let name = dir.names.get(start..end)?;
        if e.kind != Kind::Folder {
            e.kind = Kind::of(name);
        }
        let [a, b] = crate::index::pairs(name.as_bytes());
        dir.pairs[0] |= a;
        dir.pairs[1] |= b;
        e.start = start as u32;
        start = end;
        if e.has_original {
            let original = dir.names.as_bytes().get(start..)?;
            start += memchr::memchr(0, original)? + 1;
        }
    }
    (start == dir.names.len()).then_some((dir, digest))
}

/// What the index file on disk holds: the folders and a sum of each, and
/// how long the whole copy and the log of changes after it are. A save
/// appends to the log only the folders that changed since. The whole file
/// is written again once the log reaches a quarter of it, so the bytes
/// written over time stay within five times the bytes that changed.
#[derive(Default)]
pub struct Ledger {
    // Ties the log to the copy it follows. Zero before anything is written.
    generation: u64,
    base: u64,
    log: u64,
    // Paths and their folders' sums, sorted as their text sorts.
    held: Vec<(Arc<Path>, u64)>,
    cursors: Vec<Cursor>,
    unread: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
    hidden: bool,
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
fn read_run(run: &[u8]) -> Option<Vec<(Directory, u64)>> {
    let mut r = Reader(run);
    let count = r.size()?;
    let (mut previous, mut budget) = (String::new(), (run.len() << 8) + (1 << 16));
    // A folder takes more than a byte, which bounds the allocation.
    let mut dirs = Vec::with_capacity(count.min(run.len()));
    for _ in 0..count {
        dirs.push(decode(&mut r, &mut previous, &mut budget)?);
    }
    r.0.is_empty().then_some(dirs)
}

// Write `bytes` beside `path`, then swap them in. Nothing is replaced once
// `stop` is set, so a superseded indexer cannot overwrite the file its
// successor has already written.
fn replace(path: &Path, bytes: &[u8], stop: &AtomicBool) -> io::Result<()> {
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
        file.write_all(bytes)?;
        file.sync_data()
    });
    let swapped = written.and_then(|()| {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        fs::rename(&tmp, path)
    });
    if swapped.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    swapped
}

impl Ledger {
    /// Bring the file up to `dirs`, `cursors` and `settings`, writing as
    /// little as that takes.
    pub fn save<'a>(
        &mut self,
        path: &Path,
        settings: &Settings,
        dirs: impl Iterator<Item = &'a Directory>,
        cursors: &[Cursor],
        stop: &AtomicBool,
    ) -> io::Result<()> {
        // A path that is not Unicode cannot round-trip through this format on
        // every platform. Its folder is scanned again on the next launch instead.
        let mut dirs: Vec<_> = dirs.filter_map(|d| Some((d.path.to_str()?, d))).collect();
        dirs.sort_unstable_by_key(|d| d.0);
        // Naming the folders still to be read spares the next launch from
        // following every listing to find them.
        let held: std::collections::HashSet<&Path, Keyed> =
            dirs.iter().map(|d| &*d.1.path).collect();
        let unread = dirs.iter().flat_map(|d| d.1.folders());
        let unread: Vec<_> = unread.filter(|p| !held.contains(p.as_path())).collect();
        let mut scratch = vec![];
        let sums: Vec<u64> = dirs
            .iter()
            .map(|(_, d)| {
                scratch.clear();
                body(d, &mut scratch);
                sum(&scratch)
            })
            .collect();
        let now: Vec<(Arc<Path>, u64)> = dirs
            .iter()
            .zip(&sums)
            .map(|((_, d), &s)| (d.path.clone(), s))
            .collect();
        let same_settings = self.generation != 0
            && self.roots == settings.roots
            && self.excluded == settings.excluded
            && self.hidden == settings.hidden;
        if same_settings {
            // Walk both sorted lists together: what is new or different, and
            // what is gone.
            let (mut changed, mut gone) = (vec![], vec![]);
            let (mut i, mut j) = (0, 0);
            let key = |p: &Path| p.to_str().unwrap_or_default().to_owned();
            while i < dirs.len() || j < self.held.len() {
                let order = match (dirs.get(i), self.held.get(j)) {
                    (Some(d), Some(h)) => d.0.cmp(h.0.to_str().unwrap_or_default()),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    _ => std::cmp::Ordering::Greater,
                };
                match order {
                    std::cmp::Ordering::Less => {
                        changed.push(dirs[i]);
                        i += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        gone.push(key(&self.held[j].0));
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        if sums[i] != self.held[j].1 {
                            changed.push(dirs[i]);
                        }
                        (i, j) = (i + 1, j + 1);
                    }
                }
            }
            if changed.is_empty()
                && gone.is_empty()
                && self.cursors == cursors
                && self.unread == unread
            {
                return Ok(());
            }
            let mut record = vec![];
            record.extend_from_slice(&self.generation.to_le_bytes());
            cursors_and_unread(&mut record, cursors, &unread);
            put(&mut record, gone.len() as u64);
            for path in &gone {
                put(&mut record, path.len() as u64);
                record.extend_from_slice(path.as_bytes());
            }
            run_of(changed.into_iter(), &mut record);
            let framed = 16 + record.len() as u64;
            // A log that is not as this ledger left it, cut short by a crash or
            // written by someone else, is not added to: the whole file is
            // written again instead.
            let as_left = fs::metadata(log_path(path)).map_or(0, |m| m.len()) == self.log;
            if as_left && (self.log + framed) * 4 <= self.base {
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
                self.held = now;
                self.cursors = cursors.to_vec();
                self.unread = unread;
                return Ok(());
            }
        }
        // The whole file, under a new generation.
        let generation = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), path) | 1;
        let mut out = vec![0; HEADER];
        out.extend_from_slice(&generation.to_le_bytes());
        for paths in [&settings.roots, &settings.excluded] {
            put(&mut out, paths.len() as u64);
            for path in paths {
                text(&mut out, path);
            }
        }
        cursors_and_unread(&mut out, cursors, &unread);
        // Runs of about RUN bytes, each decodable on its own.
        let mut runs = vec![];
        let mut from = 0;
        let mut size = 0;
        for (i, (_, dir)) in dirs.iter().enumerate() {
            size += dir.names.len() + dir.entries.len() * 6 + 16;
            if size >= RUN || i + 1 == dirs.len() {
                let mut run = vec![];
                run_of(dirs[from..=i].iter().copied(), &mut run);
                runs.push(run);
                (from, size) = (i + 1, 0);
            }
        }
        put(&mut out, runs.len() as u64);
        for run in &runs {
            put(&mut out, run.len() as u64);
        }
        runs.iter().for_each(|run| out.extend_from_slice(run));
        let body = out.len() - HEADER;
        let check = checksum(&out[HEADER..]);
        out[..8].copy_from_slice(MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&u32::from(settings.hidden).to_le_bytes());
        out[16..24].copy_from_slice(&(body as u64).to_le_bytes());
        out[24..32].copy_from_slice(&check.to_le_bytes());
        replace(path, &out, stop)?;
        // The old log belongs to the old generation and is never read again.
        let _ = fs::remove_file(log_path(path));
        *self = Ledger {
            generation,
            base: out.len() as u64,
            log: 0,
            held: now,
            cursors: cursors.to_vec(),
            unread,
            roots: settings.roots.clone(),
            excluded: settings.excluded.clone(),
            hidden: settings.hidden,
        };
        Ok(())
    }
}

/// Write the whole index at once.
pub fn save<'a>(
    path: &Path,
    settings: &Settings,
    dirs: impl Iterator<Item = &'a Directory>,
    cursors: &[Cursor],
    stop: &AtomicBool,
) -> io::Result<()> {
    Ledger::default().save(path, settings, dirs, cursors, stop)
}

/// The whole copy alone, without the log of changes after it.
pub fn parse(bytes: &[u8], hidden: bool) -> Option<Saved> {
    let (head, body) = bytes.split_at_checked(HEADER)?;
    let word = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    if &head[..8] != MAGIC
        || head[8..12] != VERSION.to_le_bytes()
        || head[12..16] != u32::from(hidden).to_le_bytes()
        || word(16) != body.len() as u64
        || word(24) != checksum(body)
    {
        return None;
    }
    let mut r = Reader(body);
    let mut saved = Saved::default();
    saved.ledger.generation = r.fixed()?;
    for _ in 0..r.size()? {
        saved.roots.push(r.text()?.into());
    }
    for _ in 0..r.size()? {
        saved.excluded.push(r.text()?.into());
    }
    read_cursors_and_unread(&mut r, &mut saved.cursors, &mut saved.unread)?;
    // The lengths of the runs, which together make up the rest of the file.
    let count = r.size()?;
    if count > r.0.len() {
        return None;
    }
    let lens: Vec<_> = (0..count).map(|_| r.size()).collect::<Option<_>>()?;
    let mut runs = Vec::with_capacity(count);
    for len in lens {
        runs.push(r.bytes(len)?);
    }
    if !r.0.is_empty() {
        return None;
    }
    let decoded = spread(&runs, cores(), |run| read_run(run));
    for dirs in decoded {
        for (dir, digest) in dirs? {
            saved.ledger.held.push((dir.path.clone(), digest));
            saved.dirs.push(dir);
        }
    }
    let ledger = &mut saved.ledger;
    ledger.base = bytes.len() as u64;
    ledger.cursors = saved.cursors.clone();
    ledger.unread = saved.unread.clone();
    ledger.roots = saved.roots.clone();
    ledger.excluded = saved.excluded.clone();
    ledger.hidden = hidden;
    Some(saved)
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
    // The copy is in path order. A change lands in its place by binary
    // search, and only folders the copy lacks go into a map of their own,
    // so the copy is neither hashed nor sorted again.
    let mut base: Vec<Option<(Directory, u64)>> = std::mem::take(&mut saved.dirs)
        .into_iter()
        .zip(std::mem::take(&mut saved.ledger.held))
        .map(|(d, (_, s))| Some((d, s)))
        .collect();
    let keys: Vec<Arc<Path>> = base.iter().flatten().map(|(d, _)| d.path.clone()).collect();
    // Every place the copy holds a path, as a range: two listings share one
    // while a location is set aside.
    let places = |p: &str| {
        let from = keys.partition_point(|k| k.to_str().unwrap_or_default() < p);
        let to = keys.partition_point(|k| k.to_str().unwrap_or_default() <= p);
        from..to
    };
    let mut added: std::collections::BTreeMap<String, (Directory, u64)> = Default::default();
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
            let dirs = read_run(r.0)?;
            Some((c, u, gone, dirs))
        })();
        let Some((c, u, gone, dirs)) = applied else {
            break;
        };
        for path in gone {
            base[places(&path)].fill_with(|| None);
            added.remove(&path);
        }
        for (dir, digest) in dirs {
            let at = places(&dir.path.to_string_lossy());
            if at.is_empty() {
                added.insert(dir.path.to_string_lossy().into_owned(), (dir, digest));
            } else {
                base[at.clone()].fill_with(|| None);
                base[at.start] = Some((dir, digest));
            }
        }
        (cursors, unread) = (c, u);
        valid = n + 1;
    }
    let length: usize = records[..valid].iter().map(|r| 24 + r.len()).sum();
    let mut added = added.into_iter().peekable();
    let mut push = |(dir, digest): (Directory, u64)| {
        saved.ledger.held.push((dir.path.clone(), digest));
        saved.dirs.push(dir);
    };
    for (at, slot) in keys.iter().zip(base) {
        let at = at.to_str().unwrap_or_default();
        while let Some((_, one)) = added.next_if(|(k, _)| k.as_str() < at) {
            push(one);
        }
        if let Some(one) = slot {
            push(one);
        }
    }
    added.for_each(|(_, one)| push(one));
    saved.cursors = cursors.clone();
    saved.unread = unread.clone();
    saved.ledger.cursors = cursors;
    saved.ledger.unread = unread;
    saved.ledger.log = length as u64;
}

/// The copy and every change logged after it.
pub fn load(path: &Path, hidden: bool) -> Option<Saved> {
    let mut saved = parse(&fs::read(path).ok()?, hidden)?;
    if let Ok(log) = fs::read(log_path(path)) {
        replay(&mut saved, &log);
    }
    Some(saved)
}

/// The right to write the index at `path`, held until the file returned is
/// dropped. Two writers would each cut off the other's changes, so a
/// second program, or a second copy of the app, only reads.
pub fn claim(path: &Path) -> Option<fs::File> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .ok()?;
    lock.try_lock().ok()?;
    // Only the writer may clear what an interrupted save left: another
    // program's file in progress is not litter.
    clear(path, false);
    Some(lock)
}

/// Remove what an interrupted save left beside the index and, with `all`,
/// the index itself and its log.
pub fn clear(path: &Path, all: bool) {
    if all {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(log_path(path));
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
