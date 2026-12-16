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
const VERSION: u32 = 2;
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
fn decode(r: &mut Reader, previous: &mut String, budget: &mut usize) -> Option<Directory> {
    let shared = r.size()?;
    let suffix = r.text()?;
    if !previous.is_char_boundary(shared) {
        return None;
    }
    previous.truncate(shared);
    previous.push_str(suffix);
    *budget = budget.checked_sub(previous.len())?;
    let mut dir = Directory::new(Arc::from(Path::new(previous.as_str())));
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
    (start == dir.names.len()).then_some(dir)
}

fn text(out: &mut Vec<u8>, path: &Path) {
    let path = path.to_string_lossy();
    put(out, path.len() as u64);
    out.extend_from_slice(path.as_bytes());
}

/// Write the index beside its previous copy, then swap it in. Nothing is
/// replaced once `stop` is set, so a superseded indexer cannot overwrite the
/// file its successor has already written.
pub fn save<'a>(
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
    let held: std::collections::HashSet<&Path, Keyed> = dirs.iter().map(|d| &*d.1.path).collect();
    let unread = dirs.iter().flat_map(|d| d.1.folders());
    let unread: Vec<_> = unread.filter(|p| !held.contains(p.as_path())).collect();
    let mut out = vec![0; HEADER];
    for paths in [&settings.roots, &settings.excluded] {
        put(&mut out, paths.len() as u64);
        for path in paths {
            text(&mut out, path);
        }
    }
    put(&mut out, cursors.len() as u64);
    for c in cursors {
        text(&mut out, &c.root);
        out.extend_from_slice(&c.journal.to_le_bytes());
        out.extend_from_slice(&c.next.to_le_bytes());
    }
    put(&mut out, unread.len() as u64);
    for path in &unread {
        text(&mut out, path);
    }
    // A run starts from a whole path and holds a count, then its folders.
    let (mut runs, mut run, mut count, mut previous) = (vec![], vec![], 0_u64, "");
    for (i, (text, dir)) in dirs.iter().enumerate() {
        encode(dir, text, previous, &mut run);
        (count, previous) = (count + 1, text);
        if run.len() >= RUN || i + 1 == dirs.len() {
            let mut whole = vec![];
            put(&mut whole, count);
            whole.append(&mut run);
            runs.push(whole);
            (count, previous) = (0, "");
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
        file.write_all(&out)?;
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
    for _ in 0..r.size()? {
        saved.roots.push(r.text()?.into());
    }
    for _ in 0..r.size()? {
        saved.excluded.push(r.text()?.into());
    }
    for _ in 0..r.size()? {
        saved.cursors.push(Cursor {
            root: r.text()?.into(),
            journal: r.fixed()?,
            next: r.fixed()? as i64,
        });
    }
    for _ in 0..r.size()? {
        saved.unread.push(r.text()?.into());
    }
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
    let decoded = spread(&runs, cores(), |run| {
        let mut r = Reader(run);
        let count = r.size()?;
        let (mut previous, mut budget) = (String::new(), (run.len() << 8) + (1 << 16));
        // A folder takes more than a byte, which bounds the allocation.
        let mut dirs = Vec::with_capacity(count.min(run.len()));
        for _ in 0..count {
            dirs.push(decode(&mut r, &mut previous, &mut budget)?);
        }
        r.0.is_empty().then_some(dirs)
    });
    for dirs in decoded {
        saved.dirs.append(&mut dirs?);
    }
    Some(saved)
}

pub fn load(path: &Path, hidden: bool) -> Option<Saved> {
    clear(path, false);
    parse(&fs::read(path).ok()?, hidden)
}

/// Remove what an interrupted save left beside the index and, with `all`,
/// the index itself.
pub fn clear(path: &Path, all: bool) {
    if all {
        let _ = fs::remove_file(path);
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
