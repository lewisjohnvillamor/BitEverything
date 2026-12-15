//! One sequential file restores the whole index, so a launch costs a single
//! read instead of a seek per folder. The layout is explicit little-endian
//! and versioned. A file this build cannot prove sound is ignored and rebuilt.
use crate::index::{Directory, Entry, Kind, Settings};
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
const VERSION: u32 = 1;
const HEADER: usize = 32;

/// Where a volume's change journal had been applied up to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub root: PathBuf,
    pub journal: u64,
    pub next: i64,
}

#[derive(Default)]
pub struct Saved {
    pub dirs: Vec<Directory>,
    pub cursors: Vec<Cursor>,
    /// The exclusions the listings were read under.
    pub excluded: Vec<PathBuf>,
}

// Fold a 128-bit product back into 64 bits. Two words per multiply keeps
// the check near memory speed without tables or CPU-specific instructions.
fn fold(a: u64, b: u64) -> u64 {
    let wide = u128::from(a) * u128::from(b);
    wide as u64 ^ (wide >> 64) as u64
}

pub fn checksum(bytes: &[u8]) -> u64 {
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

fn decode(r: &mut Reader, previous: &mut String) -> Option<Directory> {
    let shared = r.size()?;
    let suffix = r.text()?;
    if !previous.is_char_boundary(shared) {
        return None;
    }
    previous.truncate(shared);
    previous.push_str(suffix);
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
    let mut out = vec![0; HEADER];
    put(&mut out, settings.excluded.len() as u64);
    for path in &settings.excluded {
        text(&mut out, path);
    }
    put(&mut out, cursors.len() as u64);
    for c in cursors {
        text(&mut out, &c.root);
        out.extend_from_slice(&c.journal.to_le_bytes());
        out.extend_from_slice(&c.next.to_le_bytes());
    }
    put(&mut out, dirs.len() as u64);
    let mut previous = "";
    for (text, dir) in dirs {
        encode(dir, text, previous, &mut out);
        previous = text;
    }
    let body = out.len() - HEADER;
    let check = checksum(&out[HEADER..]);
    out[..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&u32::from(settings.hidden).to_le_bytes());
    out[16..24].copy_from_slice(&(body as u64).to_le_bytes());
    out[24..32].copy_from_slice(&check.to_le_bytes());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Readers only ever see a complete file. A crash leaves the old one.
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{serial}.tmp", std::process::id()));
    let written = fs::File::create(&tmp).and_then(|mut file| {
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
        saved.excluded.push(r.text()?.into());
    }
    for _ in 0..r.size()? {
        saved.cursors.push(Cursor {
            root: r.text()?.into(),
            journal: r.fixed()?,
            next: r.fixed()? as i64,
        });
    }
    let count = r.size()?;
    let mut previous = String::new();
    for _ in 0..count {
        saved.dirs.push(decode(&mut r, &mut previous)?);
    }
    r.0.is_empty().then_some(saved)
}

pub fn load(path: &Path, hidden: bool) -> Option<Saved> {
    parse(&fs::read(path).ok()?, hidden)
}
