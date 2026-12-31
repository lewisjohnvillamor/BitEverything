//! Folders in path order, packed into blocks of a few thousand.
//!
//! A folder costs a few dozen bytes here instead of a few hundred as a heap
//! object of its own: its path shares what it has in common with the one
//! before it, and its names, entries, id and time sit in arrays shared by
//! the whole block. A block never changes once built, so a published
//! snapshot holds blocks by reference and only blocks that change are made
//! again.
//!
//! The order compares paths part by part, so everything beneath a folder
//! directly follows it. A location, a subtree or a scope is then a range.
//!
//! Changes go to a small table first. Once that is large enough it becomes a
//! run of its own, and runs of similar size are merged, so there are only
//! ever a few. A folder replaced or removed is marked dead in its run.
use crate::{
    index::{Directory, Entry, Kind, Snapshot},
    map::{Map, Slab, Spill, Text},
};
use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BinaryHeap, HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

// A block holds about this many folders, and no more than about this many
// entries unless one folder alone has more.
const FOLDERS: usize = 4096;
const ENTRIES: usize = 16384;
// Every so many folders a path is written out whole, so finding one decodes
// at most this many.
const RESTART: usize = 16;
// Folders per piece of the dead marks, which are copied when a published
// snapshot still shares them.
const CHUNK: usize = 1 << 16;
// Changes held as folders of their own before they become a run.
const TABLE: usize = 1 << 16;
// A table this large, in folders or in entries, is made a run for good when
// it is next shown. A smaller one is built anew for each showing instead.
const SHOWN: (usize, usize) = (4096, 1 << 16);

fn separator(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

/// Compare two paths part by part, as `Path` does: a separator sorts before
/// any other byte, so a folder's subtree directly follows it.
pub fn order(a: &[u8], b: &[u8]) -> Ordering {
    let map = |b: &u8| if separator(*b) { 0 } else { *b };
    a.iter().map(map).cmp(b.iter().map(map))
}

fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

pub(crate) fn path_of(bytes: &[u8]) -> PathBuf {
    path_ref(bytes).to_owned()
}

/// The path these bytes spell, borrowed.
pub(crate) fn path_ref(bytes: &[u8]) -> &Path {
    #[cfg(unix)]
    {
        Path::new(std::os::unix::ffi::OsStrExt::from_bytes(bytes) as &OsStr)
    }
    #[cfg(not(unix))]
    {
        // Every path here is an exact copy of bytes `as_encoded_bytes` gave.
        Path::new(unsafe { OsStr::from_encoded_bytes_unchecked(bytes) })
    }
}

/// Whether `path` is `root` or lies beneath it.
pub fn within(path: &[u8], root: &[u8]) -> bool {
    path.strip_prefix(root).is_some_and(|rest| {
        rest.is_empty() || separator(rest[0]) || root.last().is_some_and(|&b| separator(b))
    })
}

fn put(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn take(bytes: &[u8], at: &mut usize) -> usize {
    let mut value = 0;
    let mut shift = 0;
    loop {
        let b = bytes[*at];
        *at += 1;
        value |= usize::from(b & 0x7f) << shift;
        if b < 0x80 {
            return value;
        }
        shift += 7;
    }
}

/// Folders in path order and everything they list.
pub struct Block {
    // Each path as the length it shares with the one before, then the rest.
    paths: Slab<u8>,
    // Where every RESTART-th path starts. Those share nothing.
    restarts: Slab<u32>,
    // The entries of folder i are first[i]..first[i + 1].
    first: Slab<u32>,
    pub(crate) entries: Slab<Entry>,
    pub(crate) names: Text,
    pub(crate) ids: Slab<u64>,
    stamps: Slab<i64>,
    // Which three bytes in a row its folded names hold, hashed to a bit
    // each, as `trigrams` tells. Only a block in a mapped file has it: there
    // it saves reading the names back from the disk. Empty in memory.
    grams: Slab<u64>,
    // A bit per folder: listed by this process rather than restored.
    fresh: Box<[AtomicU64]>,
    // A bit per folder: one of `noisy` ones. Where any lies in a `vendor`
    // folder, as many bits again for that. Found when first asked for.
    noise: OnceLock<Box<[u64]>>,
    // The entries that are themselves such folders, wherever they are listed.
    // Found when first asked for.
    doors: OnceLock<Box<[u32]>>,
}

/// Follows paths in order and tells which lie where programs, not people,
/// keep files: packages, build output, caches, the system's own folders.
#[derive(Default)]
struct Noise {
    // Up to where in the path a part decided, and what it decided.
    decided: usize,
    noisy: bool,
    // Where the first part that is `VENDOR` ends, if one is.
    vendor: usize,
}

// Where Rust, Go, PHP and Ruby projects keep a copy of the code of others,
// and what lies beside it then. Without that it may be anyone's folder.
const VENDOR: &[u8] = b"vendor";
const PROJECT: [&str; 5] = [
    "cargo.toml",
    "go.mod",
    "composer.json",
    "package.json",
    "gemfile",
];

impl Noise {
    /// Whether `path` is noisy, of which the first `shared` bytes are those
    /// of the path asked about before.
    fn next(&mut self, path: &[u8], shared: usize) -> bool {
        let ends = |at: usize| path.get(at).is_none_or(|&b| separator(b));
        if self.vendor > shared || !ends(self.vendor) {
            self.vendor = 0;
        }
        let mut at = if self.decided > 0 && (self.decided > shared || !ends(self.decided)) {
            (self.decided, self.noisy) = (0, false);
            0
        } else {
            // The part that starts at or before the change.
            path[..shared.min(path.len())]
                .iter()
                .rposition(|&b| separator(b))
                .map_or(0, |p| p + 1)
                .max(self.decided)
        };
        while at < path.len() {
            let end = path[at..]
                .iter()
                .position(|&b| separator(b))
                .map_or(path.len(), |n| at + n);
            if let Some(noisy) = judge(&path[..at], &path[at..end]) {
                (self.decided, self.noisy) = (end, noisy);
            }
            if self.vendor == 0 && &path[at..end] == VENDOR {
                self.vendor = end;
            }
            at = end + 1;
        }
        self.noisy
    }
}

/// Whether `path` is or may be where programs keep files, by its name alone.
pub(crate) fn of_programs(path: &Path) -> bool {
    let mut noise = Noise::default();
    noise.next(bytes(path), 0) || noise.vendor > 0
}

// How many of these are of Windows. They come first.
const WINDOWS: usize = 4;
/// Folders of a system and its programs, at the top of the disk it is on.
pub(crate) const SYSTEM: [&str; 21] = [
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "system",
    "usr",
    "var",
    "etc",
    "opt",
    "lib",
    "lib32",
    "lib64",
    "bin",
    "sbin",
    "boot",
    "dev",
    "proc",
    "sys",
    "run",
    "snap",
    "nix",
];

// Whether a folder named `part` in `before`, which ends in a separator,
// holds what programs keep, or, inside such a place, what people do.
fn judge(before: &[u8], part: &[u8]) -> Option<bool> {
    let is = |name: &str| part.eq_ignore_ascii_case(name.as_bytes());
    let any = |names: &[&str]| names.iter().any(|n| is(n));
    // The folder holding this one.
    let parent = || {
        let inner = &before[..before.len().saturating_sub(1)];
        let from = inner.iter().rposition(|&b| separator(b));
        &inner[from.map_or(0, |p| p + 1)..]
    };
    let under = |name: &str| parent().eq_ignore_ascii_case(name.as_bytes());
    // Directly in a drive such as C: or at the top of a Unix system.
    let top = || matches!(before, [b'/'] | [_, b':', _]);
    // A Mac's Library, for everyone or for one person.
    let library = || {
        part == b"Library"
            && (top()
                || before.starts_with(b"/Users/")
                    && before.iter().filter(|&&b| separator(b)).count() == 3)
    };
    // Hidden by its name, as tools and settings are on Unix, .git anywhere.
    let noisy = part.len() > 1 && part[0] == b'.' && part != b".."
        || any(&[
            "node_modules",
            "__pycache__",
            "site-packages",
            "venv",
            "cache",
            "caches",
            "code cache",
            "winsxs",
            "$recycle.bin",
        ])
        || any(&["local", "locallow", "roaming"]) && under("AppData")
        || any(&["debug", "release"]) && under("target")
        || is("contents") && parent().ends_with(b".app")
        || library()
        // The other names are anyone's on a drive of Windows, such as D:/dev.
        || top() && any(&SYSTEM[..WINDOWS])
        || before == b"/" && any(&SYSTEM)
        // Where /var, /tmp and /etc of a Mac really are.
        || before == b"/private/" && matches!(part, b"var" | b"tmp" | b"etc");
    if noisy {
        return Some(true);
    }
    // Shortcuts to programs, iCloud and other synced files on a Mac, and on
    // Linux drives plugged in and homes that lie there.
    let own = any(&["start menu", "mobile documents", "cloudstorage"])
        || before == b"/run/" && part == b"media"
        || before == b"/var/" && part == b"home";
    own.then_some(false)
}

// The hash of each three bytes in a row.
fn trigrams(text: &[u8]) -> impl Iterator<Item = u32> {
    text.windows(3).map(|w| {
        (u32::from(w[0]) | u32::from(w[1]) << 8 | u32::from(w[2]) << 16).wrapping_mul(0x9E37_79B1)
    })
}

/// What a block has to hold for a name in it to hold every one of some
/// needles. A set bit may stand for several trigrams, so this can only rule
/// a block out, never in.
pub(crate) struct Needs(Vec<u32>);

impl Needs {
    pub(crate) fn of<'a>(needles: impl Iterator<Item = &'a [u8]>) -> Self {
        let mut all: Vec<u32> = needles.flat_map(trigrams).collect();
        all.sort_unstable();
        all.dedup();
        Self(all)
    }

    pub(crate) fn may_be_in(&self, block: &Block) -> bool {
        let grams = &*block.grams;
        // The top bits of the hash pick one of a power of two.
        let shift = 32 - (grams.len() * 64).max(1).ilog2();
        grams.is_empty()
            || self.0.iter().all(|h| {
                let bit = (h >> shift) as usize;
                grams[bit / 64] >> (bit % 64) & 1 != 0
            })
    }
}

impl Block {
    // About two bits an entry. More would let hardly fewer blocks through:
    // most that pass wrongly do hold every trigram, in different names.
    fn trigrams(&self) -> Vec<u64> {
        let words = (self.entries.len() / 32)
            .next_power_of_two()
            .clamp(16, 1 << 14);
        let shift = 32 - (words * 64).ilog2();
        let mut set = vec![0_u64; words];
        let names = self.names.as_bytes();
        for e in self.entries.iter() {
            let start = e.start as usize;
            for h in trigrams(&names[start..start + e.len()]) {
                let bit = (h >> shift) as usize;
                set[bit / 64] |= 1 << (bit % 64);
            }
        }
        set
    }

    fn noise(&self) -> &[u64] {
        self.noise.get_or_init(|| {
            let mut bits = vec![0_u64; self.len().div_ceil(64)];
            let mut vendored = vec![];
            let mut state = Noise::default();
            let mut path = Vec::new();
            let mut at = 0;
            for i in 0..self.len() {
                let shared = take(&self.paths, &mut at);
                let len = take(&self.paths, &mut at);
                let rest = &self.paths[at..at + len];
                // A path written out whole still starts as the last one did.
                let same = match shared {
                    0 => path.iter().zip(rest).take_while(|(a, b)| a == b).count(),
                    n => n,
                };
                path.truncate(shared);
                path.extend_from_slice(rest);
                at += len;
                bits[i / 64] |= u64::from(state.next(&path, same)) << (i % 64);
                if state.vendor > 0 {
                    vendored.resize(bits.len(), 0);
                    vendored[i / 64] |= 1_u64 << (i % 64);
                }
            }
            bits.extend(vendored);
            bits.into()
        })
    }

    /// Whether folder `i` lies where programs, not people, keep files, by
    /// its path alone.
    pub(crate) fn noisy(&self, i: usize) -> bool {
        self.noise()[i / 64] >> (i % 64) & 1 != 0
    }

    /// Whether folder `i` is or lies in one named `vendor`.
    pub(crate) fn vendored(&self, i: usize) -> bool {
        let bits = &self.noise()[self.len().div_ceil(64)..];
        bits.get(i / 64).is_some_and(|b| b >> (i % 64) & 1 != 0)
    }

    /// Whether any folder here is `vendored`.
    pub(crate) fn any_vendored(&self) -> bool {
        self.noise().len() > self.len().div_ceil(64)
    }

    /// The folders listed here that are where programs keep files, as entries
    /// and in their order: `node_modules` in the folder that has it.
    pub(crate) fn doors(&self) -> &[u32] {
        self.doors.get_or_init(|| {
            let mut doors = vec![];
            let mut before = vec![];
            self.each_path(|i, path| {
                let listed = self.range(i);
                let folder = |e: &usize| self.entries[*e].kind() == Kind::Folder;
                before.clear();
                for e in listed.clone().filter(folder) {
                    if before.is_empty() {
                        before.extend_from_slice(path);
                        if !path.last().is_some_and(|&b| separator(b)) {
                            before.push(std::path::MAIN_SEPARATOR as u8);
                        }
                    }
                    let name = crate::index::spelled(&self.names, &self.entries[e]);
                    // The code of others, beside the sign of a project.
                    let copied = || {
                        name.as_bytes() == VENDOR
                            && listed.clone().any(|e| {
                                let e = &self.entries[e];
                                let start = e.start as usize;
                                let name = &self.names[start..start + e.len()];
                                e.kind() != Kind::Folder && PROJECT.contains(&name)
                            })
                    };
                    if judge(&before, name.as_bytes()) == Some(true) || copied() {
                        doors.push(e as u32);
                    }
                }
                true
            });
            doors.into()
        })
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// The path of folder `i` into `into`, and where the next path starts.
    pub(crate) fn path_into(&self, i: usize, into: &mut Vec<u8>) -> usize {
        let mut at = self.restarts[i / RESTART] as usize;
        into.clear();
        for _ in i / RESTART * RESTART..=i {
            let shared = take(&self.paths, &mut at);
            let len = take(&self.paths, &mut at);
            into.truncate(shared);
            into.extend_from_slice(&self.paths[at..at + len]);
            at += len;
        }
        at
    }

    pub fn path(&self, i: usize) -> PathBuf {
        let mut buffer = vec![];
        self.path_into(i, &mut buffer);
        path_of(&buffer)
    }

    /// Every path in order, decoded one after another.
    fn each_path(&self, mut each: impl FnMut(usize, &[u8]) -> bool) {
        let mut buffer = Vec::new();
        let mut at = 0;
        for i in 0..self.len() {
            let shared = take(&self.paths, &mut at);
            let len = take(&self.paths, &mut at);
            buffer.truncate(shared);
            buffer.extend_from_slice(&self.paths[at..at + len]);
            at += len;
            if !each(i, &buffer) {
                return;
            }
        }
    }

    /// The path of folder `i` into `into`, and those after it to follow.
    pub(crate) fn paths_after(&self, i: usize, into: &mut Vec<u8>) -> Paths<'_> {
        let at = self.path_into(i, into);
        Paths { block: self, at }
    }

    /// The paths of `folders`, which are given in order.
    pub(crate) fn paths_of(
        &self,
        folders: impl Iterator<Item = usize>,
        mut each: impl FnMut(usize, &[u8]),
    ) {
        let mut path = Vec::new();
        // The next path to decode, and where it starts.
        let (mut next, mut at) = (0, 0);
        for i in folders {
            if i / RESTART > next / RESTART {
                at = self.path_into(i, &mut path);
            } else {
                let mut walk = Paths { block: self, at };
                for _ in next..=i {
                    walk.next_into(&mut path);
                }
                at = walk.at;
            }
            next = i + 1;
            each(i, &path);
        }
    }

    /// The first folder at or after `path` in order, and whether it is `path`.
    fn seek(&self, path: &[u8]) -> (usize, bool) {
        let mut buffer = vec![];
        // The last restart at or before it.
        let (mut lo, mut hi) = (0, self.restarts.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            self.path_into(mid * RESTART, &mut buffer);
            if order(&buffer, path) != Ordering::Less {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let mut at = self.restarts[lo] as usize;
        buffer.clear();
        for i in lo * RESTART..self.len() {
            let shared = take(&self.paths, &mut at);
            let len = take(&self.paths, &mut at);
            buffer.truncate(shared);
            buffer.extend_from_slice(&self.paths[at..at + len]);
            at += len;
            match order(&buffer, path) {
                Ordering::Less => {}
                Ordering::Equal => return (i, true),
                Ordering::Greater => return (i, false),
            }
        }
        (self.len(), false)
    }

    /// Paths in order, one at a time.
    pub(crate) fn paths(&self) -> Paths<'_> {
        Paths { block: self, at: 0 }
    }

    pub fn entries(&self, i: usize) -> &[Entry] {
        &self.entries[self.first[i] as usize..self.first[i + 1] as usize]
    }

    pub(crate) fn range(&self, i: usize) -> std::ops::Range<usize> {
        self.first[i] as usize..self.first[i + 1] as usize
    }

    /// The folder holding entry `e`.
    pub(crate) fn holder(&self, e: usize) -> usize {
        self.first.partition_point(|&f| f as usize <= e) - 1
    }

    /// The same for an entry in folder `from` or after it, most often soon
    /// after.
    pub(crate) fn holder_after(&self, from: usize, e: usize) -> usize {
        let next = &self.first[from + 1..];
        let mut step = 1;
        while step <= next.len() && next[step - 1] as usize <= e {
            step *= 2;
        }
        let (a, b) = (step / 2, step.min(next.len()));
        from + a + next[a..b].partition_point(|&f| f as usize <= e)
    }

    pub fn id(&self, i: usize) -> u64 {
        self.ids[i]
    }

    pub fn stamp(&self, i: usize) -> i64 {
        self.stamps[i]
    }

    pub fn fresh(&self, i: usize) -> bool {
        self.fresh[i / 64].load(Relaxed) >> (i % 64) & 1 != 0
    }

    pub fn set_fresh(&self, i: usize, fresh: bool) {
        let bit = 1 << (i % 64);
        if fresh {
            self.fresh[i / 64].fetch_or(bit, Relaxed);
        } else {
            self.fresh[i / 64].fetch_and(!bit, Relaxed);
        }
    }

    // Where folder i's names start and end in the block's names.
    pub(crate) fn names_of(&self, i: usize) -> std::ops::Range<usize> {
        let r = self.range(i);
        let start = |e: usize| {
            self.entries
                .get(e)
                .map_or(self.names.len(), |e| e.start as usize)
        };
        if r.is_empty() {
            return 0..0;
        }
        start(r.start)..start(r.end)
    }

    /// Folder `i` as a listing of its own.
    pub fn directory(&self, i: usize) -> Directory {
        let mut dir = Directory::new(Arc::from(self.path(i).as_path()));
        let names = self.names_of(i);
        dir.names = self.names[names.clone()].to_owned();
        dir.entries = self
            .entries(i)
            .iter()
            .map(|e| {
                let mut e = *e;
                e.start -= names.start as u32;
                e
            })
            .collect();
        dir.id = self.ids[i];
        dir.stamp = self.stamps[i];
        dir.fresh = self.fresh(i).into();
        dir
    }
}

/// Which folders with a `vendor` folder are projects, once looked at.
#[derive(Default)]
pub(crate) struct Vendors(HashMap<Vec<u8>, bool>);

impl Vendors {
    /// Whether folder `i` of `block`, which is `vendored`, lies in the
    /// `vendor` folder of a project.
    pub(crate) fn hold(&mut self, snapshot: &Snapshot, block: &Block, i: usize) -> bool {
        let mut path = vec![];
        block.path_into(i, &mut path);
        let mut from = 0;
        path.split(|&b| separator(b)).any(|part| {
            let start = from;
            from += part.len() + 1;
            if part != VENDOR || start == 0 {
                return false;
            }
            // Without the separator, unless that is all there is.
            let above = &path[..(start - 1).max(1)];
            if let Some(&known) = self.0.get(above) {
                return known;
            }
            let project = snapshot.find(path_ref(above)).is_some_and(|f| {
                let sign = |e: &Entry| e.kind() != Kind::Folder && PROJECT.contains(&f.folded(e));
                f.entries().iter().any(sign)
            });
            self.0.insert(above.to_owned(), project);
            project
        })
    }

    /// Whether folder `f` at `path` lies where programs keep files, by what
    /// comes below `top` alone. That one a person chose, wherever it lies.
    pub(crate) fn noisy_below(
        &mut self,
        snapshot: &Snapshot,
        f: Folder<'_>,
        path: &Path,
        top: &Path,
    ) -> bool {
        let top = bytes(top).len();
        let mut noise = Noise {
            decided: top,
            ..Noise::default()
        };
        noise.next(bytes(path), top) || noise.vendor > 0 && self.hold(snapshot, f.block, f.index)
    }
}

pub(crate) struct Paths<'a> {
    block: &'a Block,
    at: usize,
}

impl Paths<'_> {
    /// The next path, into `into`, which holds the one before, and how much
    /// of it the two share.
    pub(crate) fn next_into(&mut self, into: &mut Vec<u8>) -> usize {
        let paths = &self.block.paths;
        let shared = take(paths, &mut self.at);
        let len = take(paths, &mut self.at);
        into.truncate(shared);
        into.extend_from_slice(&paths[self.at..self.at + len]);
        self.at += len;
        shared
    }
}

/// A folder in a block, as search and display see it.
#[derive(Clone, Copy)]
pub struct Folder<'a> {
    pub(crate) block: &'a Block,
    pub(crate) index: usize,
}

impl<'a> Folder<'a> {
    pub fn path(&self) -> PathBuf {
        self.block.path(self.index)
    }

    /// The system's number for it, or 0.
    pub fn id(&self) -> u64 {
        self.block.id(self.index)
    }

    pub fn entries(&self) -> &'a [Entry] {
        self.block.entries(self.index)
    }

    pub fn folded(&self, e: &Entry) -> &'a str {
        let start = e.start as usize;
        &self.block.names[start..start + e.len()]
    }

    pub fn name(&self, e: &Entry) -> Cow<'a, str> {
        crate::index::spelled(&self.block.names, e)
    }
}

/// Builds blocks from folders given in path order.
#[derive(Default)]
struct Builder {
    paths: Vec<u8>,
    restarts: Vec<u32>,
    first: Vec<u32>,
    entries: Vec<Entry>,
    names: String,
    ids: Vec<u64>,
    stamps: Vec<i64>,
    fresh: Vec<u64>,
    last: Vec<u8>,
    done: Vec<Sealed>,
    // The file a large run goes to, in the low-memory mode.
    spill: Option<Spill>,
    // A file kept for later launches instead, and the copy it maps.
    kept: Option<(PathBuf, u64)>,
}

// A finished block, in memory or written to the spill file.
enum Sealed {
    Held(Arc<Block>),
    Spilled(Layout),
}

// Where a spilled block's arrays are in the file, and its fresh marks.
struct Layout {
    at: [(usize, usize); ARRAYS],
    // The trigrams, until every block is written: they go together at the
    // end, so that a search reads them in one sweep.
    grams: Slab<u64>,
    fresh: Box<[AtomicU64]>,
    // A check over its arrays, for a file kept for later launches.
    sum: u64,
}

// The arrays of a block in a file, and the bytes an item of each takes.
const ARRAYS: usize = 8;
const SIZES: [usize; ARRAYS] = [1, 4, 4, 16, 1, 8, 8, 8];

/// Tests that set where runs go take turns: the place is the process's.
#[cfg(test)]
pub(crate) static TURNS: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Where large runs are written to be mapped, in the low-memory mode.
static SPILL: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Keep large runs in mapped files in `folder` from now on, or, with
/// `None`, in memory.
pub fn spill_to(folder: Option<PathBuf>) {
    *SPILL.lock().unwrap() = folder;
}

/// Whether large runs go to mapped files, as in the low-memory mode.
pub fn spilling() -> bool {
    SPILL.lock().unwrap().is_some()
}

// What a kept map file ends with: a mark, its layout's version, the copy
// it maps, how many blocks, and where their table is. The table gives each
// block's arrays and a check over them.
const KEPT: u64 = u64::from_le_bytes(*b"BitEvMap");
const KEPT_VERSION: u64 = 3;

/// The run a kept map file holds, if it maps the copy `generation` and is
/// sound. Every name is checked to be text before any is used.
pub fn open_map(path: &Path, generation: u64) -> Option<Run> {
    let map = Map::open(path).ok()?;
    let bytes = map.bytes();
    let words = |at: usize, n: usize| -> Option<Vec<u64>> {
        let end = at.checked_add(n.checked_mul(8)?)?;
        let raw = bytes.get(at..end)?;
        Some(
            raw.chunks_exact(8)
                .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
                .collect(),
        )
    };
    let tail = bytes.len().checked_sub(48)?;
    let t = words(tail, 6)?;
    if t[0] != KEPT || t[1] != KEPT_VERSION || t[2] != generation {
        return None;
    }
    let (count, table) = (usize::try_from(t[3]).ok()?, usize::try_from(t[4]).ok()?);
    let row = ARRAYS * 2 + 1;
    let table = words(table, count.checked_mul(row)?)?;
    let end = usize::try_from(t[4]).ok()?;
    let mut layouts = Vec::with_capacity(count);
    for b in 0..count {
        let mut at = [(0, 0); ARRAYS];
        // Each array whole before the table, on a boundary its items allow.
        for (k, size) in SIZES.into_iter().enumerate() {
            let (place, len) = (
                table[b * row + k * 2] as usize,
                table[b * row + k * 2 + 1] as usize,
            );
            if place % size.min(8) != 0 || place.checked_add(len.checked_mul(size)?)? > end {
                return None;
            }
            at[k] = (place, len);
        }
        let folders = at[5].1;
        if !at[7].1.is_power_of_two() || at[7].1 > 1 << 14 {
            return None;
        }
        if at[2].1 != folders + 1 || at[6].1 != folders || at[1].1 != folders.div_ceil(RESTART) {
            return None;
        }
        let fresh = (0..folders.div_ceil(64))
            .map(|_| AtomicU64::new(0))
            .collect();
        let sum = table[b * row + ARRAYS * 2];
        layouts.push(Layout {
            at,
            grams: vec![].into(),
            fresh,
            sum,
        });
    }
    // Damage anywhere in a block, which the checks below could miss, shows
    // as a check that no longer matches.
    let sound = crate::system::spread(&layouts, crate::system::cores(), |l| {
        let (n, len) = l.at[4];
        digest(l.at, bytes) == l.sum && std::str::from_utf8(&bytes[n..n + len]).is_ok()
    });
    if sound.contains(&false) {
        return None;
    }
    let blocks: Vec<Arc<Block>> = layouts
        .into_iter()
        .map(|l| Arc::new(Block::mapped(&map, l)))
        .collect();
    // Where a folder's entries are must agree with the entries there are.
    if blocks.iter().any(|b| {
        b.first.first() != Some(&0)
            || b.first.last().map(|&f| f as usize) != Some(b.entries.len())
            || b.first.windows(2).any(|w| w[0] > w[1])
    }) {
        return None;
    }
    Some(Run::new(blocks))
}

// The bytes of a block's arrays, by where each starts and how many items it
// holds, checked as one.
fn digest(at: [(usize, usize); ARRAYS], bytes: &[u8]) -> u64 {
    combine(
        at.iter()
            .zip(SIZES)
            .map(|(&(place, len), size)| &bytes[place..place + len * size]),
    )
}

fn combine<'a>(parts: impl Iterator<Item = &'a [u8]>) -> u64 {
    parts.fold(0, |state, part| {
        crate::store::sum(part).rotate_left(17) ^ state.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    })
}

/// Write the kept map file at `path` as version 2 had it, which knew no
/// trigrams: seven arrays a block, and a check over those.
#[cfg(test)]
pub(crate) fn as_version_2(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let word = |bytes: &[u8], at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let tail = bytes.len() - 48;
    let mut end: Vec<u64> = (0..6).map(|i| word(&bytes, tail + i * 8)).collect();
    assert_eq!(end[..2], [KEPT, KEPT_VERSION]);
    let table = end[4] as usize;
    let mut rows = vec![];
    for b in 0..end[3] as usize {
        let row = table + b * (ARRAYS * 2 + 1) * 8;
        let arrays: Vec<u64> = (0..14).map(|i| word(&bytes, row + i * 8)).collect();
        let parts = arrays.chunks_exact(2).zip(SIZES);
        let sum = combine(parts.map(|(a, size)| &bytes[a[0] as usize..][..a[1] as usize * size]));
        rows.extend(arrays);
        rows.push(sum);
    }
    end[1] = 2;
    bytes.truncate(table);
    bytes.extend(rows.iter().chain(&end).flat_map(|w| w.to_le_bytes()));
    std::fs::write(path, bytes).unwrap();
}

// Blocks a run holds in memory before it goes to a file. Small runs, such
// as the latest changes, stay in memory.
const SPILL_AFTER: usize = 32;

impl Block {
    // All but the trigrams.
    fn write(&self, spill: &mut Spill) -> std::io::Result<[(usize, usize); ARRAYS]> {
        Ok([
            (spill.put(&self.paths)?, self.paths.len()),
            (spill.put(&self.restarts)?, self.restarts.len()),
            (spill.put(&self.first)?, self.first.len()),
            (spill.put(&self.entries)?, self.entries.len()),
            (spill.put(self.names.as_bytes())?, self.names.len()),
            (spill.put(&self.ids)?, self.ids.len()),
            (spill.put(&self.stamps)?, self.stamps.len()),
            (0, 0),
        ])
    }

    // The check `digest` takes over the same arrays once written.
    fn digest(&self, grams: &[u64]) -> u64 {
        fn raw<T>(items: &[T]) -> &[u8] {
            // Plain data, as it is written to the file.
            unsafe { std::slice::from_raw_parts(items.as_ptr() as *const u8, size_of_val(items)) }
        }
        let parts = [
            raw(&self.paths),
            raw(&self.restarts),
            raw(&self.first),
            raw(&self.entries),
            self.names.as_bytes(),
            raw(&self.ids),
            raw(&self.stamps),
            raw(grams),
        ];
        combine(parts.into_iter())
    }

    fn mapped(map: &Arc<Map>, layout: Layout) -> Block {
        let [p, r, f, e, n, i, s, g] = layout.at;
        Block {
            paths: Slab::Mapped(map.clone(), p.0, p.1),
            restarts: Slab::Mapped(map.clone(), r.0, r.1),
            first: Slab::Mapped(map.clone(), f.0, f.1),
            entries: Slab::Mapped(map.clone(), e.0, e.1),
            names: Text::mapped(map.clone(), n.0, n.1),
            ids: Slab::Mapped(map.clone(), i.0, i.1),
            stamps: Slab::Mapped(map.clone(), s.0, s.1),
            grams: match g.1 {
                0 => layout.grams,
                len => Slab::Mapped(map.clone(), g.0, len),
            },
            fresh: layout.fresh,
            noise: OnceLock::new(),
            doors: OnceLock::new(),
        }
    }
}

impl Builder {
    fn begin(&mut self, path: &[u8], id: u64, stamp: i64, fresh: bool, entries: usize) {
        if !self.ids.is_empty()
            && (self.ids.len() >= FOLDERS || self.entries.len() + entries > ENTRIES)
        {
            self.seal();
        }
        let i = self.ids.len();
        let shared = if i.is_multiple_of(RESTART) {
            self.restarts.push(self.paths.len() as u32);
            0
        } else {
            path.iter()
                .zip(&self.last)
                .take_while(|(a, b)| a == b)
                .count()
        };
        put(&mut self.paths, shared);
        put(&mut self.paths, path.len() - shared);
        self.paths.extend_from_slice(&path[shared..]);
        self.last.clear();
        self.last.extend_from_slice(path);
        self.first.push(self.entries.len() as u32);
        self.ids.push(id);
        self.stamps.push(stamp);
        if i.is_multiple_of(64) {
            self.fresh.push(0);
        }
        *self.fresh.last_mut().unwrap() |= u64::from(fresh) << (i % 64);
    }

    /// Take in a listing. Its entries go in name order.
    fn push(&mut self, dir: &Directory) {
        self.begin(
            bytes(&dir.path),
            dir.id,
            dir.stamp,
            dir.fresh.load(Relaxed),
            dir.entries.len(),
        );
        let span = |i: usize| {
            let end = dir
                .entries
                .get(i + 1)
                .map_or(dir.names.len(), |n| n.start as usize);
            dir.entries[i].start as usize..end
        };
        let mut sorted: Vec<usize> = (0..dir.entries.len()).collect();
        sorted.sort_by(|&a, &b| {
            let (ea, eb) = (&dir.entries[a], &dir.entries[b]);
            dir.folded(ea)
                .cmp(dir.folded(eb))
                .then_with(|| dir.name(ea).cmp(&dir.name(eb)))
        });
        for i in sorted {
            let mut e = dir.entries[i];
            e.start = self.names.len() as u32;
            self.entries.push(e);
            self.names.push_str(&dir.names[span(i)]);
        }
    }

    /// Copy folder `i` of another block as it is.
    fn copy(&mut self, block: &Block, i: usize, path: &[u8]) {
        let r = block.range(i);
        self.begin(path, block.ids[i], block.stamps[i], block.fresh(i), r.len());
        let names = block.names_of(i);
        let shift = self.names.len() as i64 - names.start as i64;
        self.entries.extend(block.entries[r].iter().map(|e| {
            let mut e = *e;
            e.start = (i64::from(e.start) + shift) as u32;
            e
        }));
        self.names.push_str(&block.names[names]);
    }

    fn seal(&mut self) {
        if self.ids.is_empty() {
            return;
        }
        self.first.push(self.entries.len() as u32);
        let block = Block {
            paths: std::mem::take(&mut self.paths).into(),
            restarts: std::mem::take(&mut self.restarts).into(),
            first: std::mem::take(&mut self.first).into(),
            entries: std::mem::take(&mut self.entries).into(),
            names: std::mem::take(&mut self.names).into(),
            ids: std::mem::take(&mut self.ids).into(),
            stamps: std::mem::take(&mut self.stamps).into(),
            grams: vec![].into(),
            fresh: std::mem::take(&mut self.fresh)
                .into_iter()
                .map(AtomicU64::new)
                .collect(),
            noise: OnceLock::new(),
            doors: OnceLock::new(),
        };
        self.last.clear();
        self.done.push(Sealed::Held(Arc::new(block)));
        self.spill();
    }

    // Once a run is large, in the low-memory mode, write its blocks to a
    // file and let them go from memory.
    fn spill(&mut self) {
        if self.spill.is_none()
            && let Some((path, _)) = &self.kept
        {
            match Spill::create_kept(path) {
                Ok(spill) => self.spill = Some(spill),
                Err(_) => self.kept = None,
            }
        }
        if self.spill.is_none() {
            if self.done.len() < SPILL_AFTER {
                return;
            }
            let Some(folder) = SPILL.lock().unwrap().clone() else {
                return;
            };
            match Spill::create(&folder) {
                Ok(spill) => self.spill = Some(spill),
                Err(_) => return,
            }
        }
        let spill = self.spill.as_mut().unwrap();
        for sealed in &mut self.done {
            let Sealed::Held(block) = sealed else {
                continue;
            };
            // A block that cannot be written whole stays in memory, and so
            // does every block after it.
            let Ok(at) = block.write(spill).and_then(|at| spill.flush().map(|()| at)) else {
                break;
            };
            let fresh = block
                .fresh
                .iter()
                .map(|w| AtomicU64::new(w.load(Relaxed)))
                .collect();
            let grams = block.trigrams();
            let sum = if self.kept.is_some() {
                block.digest(&grams)
            } else {
                0
            };
            *sealed = Sealed::Spilled(Layout {
                at,
                grams: grams.into(),
                fresh,
                sum,
            });
        }
    }

    fn finish(mut self) -> Run {
        self.seal();
        let mut whole = self.done.iter().all(|s| matches!(s, Sealed::Spilled(_)));
        if let Some(spill) = self.spill.as_mut() {
            let mut places = vec![];
            for sealed in &self.done {
                if let Sealed::Spilled(l) = sealed {
                    places.push(spill.put(&l.grams).map(|at| (at, l.grams.len())));
                }
            }
            // Those not in the file for sure stay in memory.
            if spill.flush().is_ok() {
                let mut places = places.into_iter();
                for sealed in &mut self.done {
                    if let Sealed::Spilled(l) = sealed
                        && let Some(Ok(at)) = places.next()
                    {
                        l.at[ARRAYS - 1] = at;
                    }
                }
            } else {
                whole = false;
            }
        }
        // A file kept for later launches ends with the table of its blocks,
        // once every block is in it.
        if let (Some((_, generation)), Some(spill)) = (self.kept, self.spill.as_mut())
            && spill.is_kept()
            && whole
        {
            let mut table = vec![];
            for sealed in &self.done {
                if let Sealed::Spilled(l) = sealed {
                    for (at, len) in l.at {
                        table.extend([at as u64, len as u64]);
                    }
                    table.push(l.sum);
                }
            }
            let written = spill.put(&table).and_then(|at| {
                spill.put(&[
                    KEPT,
                    KEPT_VERSION,
                    generation,
                    self.done.len() as u64,
                    at as u64,
                    0,
                ])
            });
            if written.is_err() {
                spill.unkeep();
            }
        } else if let Some(spill) = self.spill.as_mut() {
            // Some block stayed in memory: not a file a later launch can use.
            spill.unkeep();
        }
        let map = match self.spill.take().map(Spill::finish) {
            Some(Ok(map)) => Some(map),
            Some(Err(e)) => panic!("could not read back the index's blocks: {e}"),
            None => None,
        };
        let blocks = self
            .done
            .into_iter()
            .map(|sealed| match sealed {
                Sealed::Held(block) => block,
                Sealed::Spilled(layout) => Arc::new(Block::mapped(map.as_ref().unwrap(), layout)),
            })
            .collect();
        Run::new(blocks)
    }
}

/// Builds a run from folders in path order, a block at a time.
#[derive(Default)]
pub struct RunBuilder(Builder);

impl RunBuilder {
    /// Build into a file kept at `path` for later launches, mapping the
    /// copy `generation`, so the next launch can map it instead of reading.
    pub fn to_file(path: &Path, generation: u64) -> Self {
        RunBuilder(Builder {
            kept: Some((path.to_owned(), generation)),
            ..Builder::default()
        })
    }

    pub fn push(&mut self, dir: &Directory) {
        self.0.push(dir);
    }

    pub fn finish(self) -> Run {
        self.0.finish()
    }
}

// Marks set on folders of a run that were replaced or removed since.
type Chunk = Arc<[u64]>;

fn dead_in(dead: &[Chunk], i: usize) -> bool {
    dead.get(i / CHUNK)
        .is_some_and(|c| c[i % CHUNK / 64] >> (i % 64) & 1 != 0)
}

impl Default for Run {
    fn default() -> Self {
        Self::new(vec![])
    }
}

/// Blocks in path order, with the folders since replaced or removed.
#[derive(Clone)]
pub struct Run {
    blocks: Arc<[Arc<Block>]>,
    // The ordinal of each block's first folder, and the total at the end.
    starts: Arc<[usize]>,
    dead: Vec<Chunk>,
    // Folders and entries not marked dead.
    live: usize,
    count: usize,
    // Folders by id, when a journal names them that way: the low half of
    // each id, which on NTFS is its place in the file table and tells nearly
    // all apart, above the folder's ordinal, sorted. The block has the rest.
    ids: Option<Arc<[u64]>>,
}

impl Run {
    fn new(blocks: Vec<Arc<Block>>) -> Self {
        let mut starts = Vec::with_capacity(blocks.len() + 1);
        let mut total = 0;
        let mut count = 0;
        for b in &blocks {
            starts.push(total);
            total += b.len();
            count += b.entries.len();
        }
        starts.push(total);
        Self {
            blocks: blocks.into(),
            starts: starts.into(),
            dead: vec![],
            live: total,
            count,
            ids: None,
        }
    }

    pub fn folders(&self) -> usize {
        self.live
    }

    pub fn count(&self) -> usize {
        self.count
    }

    fn total(&self) -> usize {
        *self.starts.last().unwrap()
    }

    fn locate(&self, ordinal: usize) -> (usize, usize) {
        let b = self.starts.partition_point(|&s| s <= ordinal) - 1;
        (b, ordinal - self.starts[b])
    }

    pub(crate) fn dead(&self, ordinal: usize) -> bool {
        dead_in(&self.dead, ordinal)
    }

    /// Whether any folder of these ordinals is marked dead.
    pub(crate) fn any_dead(&self, ordinals: std::ops::Range<usize>) -> bool {
        self.live < self.total() && ordinals.into_iter().any(|o| self.dead(o))
    }

    /// Whether the same of `len` folders are marked dead here from `at` and
    /// in `other` from `there`.
    pub(crate) fn same_dead(&self, at: usize, other: &Run, there: usize, len: usize) -> bool {
        let clean = |run: &Run| run.live == run.total();
        if clean(self) && clean(other) {
            return true;
        }
        if at == there {
            // Marks not touched since are shared.
            let chunks = at / CHUNK..(at + len).div_ceil(CHUNK);
            if chunks
                .into_iter()
                .all(|c| match (self.dead.get(c), other.dead.get(c)) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                })
            {
                return true;
            }
        }
        (0..len).all(|i| self.dead(at + i) == other.dead(there + i))
    }

    fn kill(&mut self, ordinal: usize) -> bool {
        if self.dead(ordinal) {
            return false;
        }
        let chunks = self.total().div_ceil(CHUNK);
        while self.dead.len() < chunks {
            self.dead.push(vec![0; CHUNK / 64].into());
        }
        let chunk = &mut self.dead[ordinal / CHUNK];
        if Arc::get_mut(chunk).is_none() {
            *chunk = chunk.iter().copied().collect();
        }
        Arc::get_mut(chunk).unwrap()[ordinal % CHUNK / 64] |= 1 << (ordinal % 64);
        let (b, i) = self.locate(ordinal);
        self.live -= 1;
        self.count -= self.blocks[b].entries(i).len();
        true
    }

    /// The first ordinal at or after `path`, and whether it holds `path`.
    fn seek(&self, path: &[u8]) -> (usize, bool) {
        // The last block starting at or before it.
        let mut buffer = vec![];
        let (mut lo, mut hi) = (0, self.blocks.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            self.blocks[mid].path_into(0, &mut buffer);
            if order(&buffer, path) != Ordering::Less {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        if self.blocks.is_empty() {
            return (0, false);
        }
        let b = lo.saturating_sub(1);
        let (i, found) = self.blocks[b].seek(path);
        if !found && i == self.blocks[b].len() && b + 1 < self.blocks.len() {
            let (j, found) = self.blocks[b + 1].seek(path);
            return (self.starts[b + 1] + j, found);
        }
        (self.starts[b] + i, found)
    }

    /// The live folder at `path`, by ordinal.
    fn find(&self, path: &[u8]) -> Option<usize> {
        let (mut at, found) = self.seek(path);
        if !found {
            return None;
        }
        let mut buffer = vec![];
        while at < self.total() {
            if !self.dead(at) {
                return Some(at);
            }
            at += 1;
            if at == self.total() {
                break;
            }
            let f = self.folder(at);
            f.block.path_into(f.index, &mut buffer);
            if buffer != path {
                break;
            }
        }
        None
    }

    /// The ordinals of `path` and everything beneath it.
    fn subtree(&self, path: &[u8]) -> std::ops::Range<usize> {
        let (from, _) = self.seek(path);
        let (to, _) = self.seek(&beyond(path));
        from..to
    }

    /// The ordinals of `path` and everything beneath it.
    pub(crate) fn subtree_of(&self, path: &Path) -> std::ops::Range<usize> {
        // As held: no trailing separator, no `.` and no doubled separators.
        let plain: PathBuf = path.components().collect();
        self.subtree(bytes(&plain))
    }

    /// Every ordinal holding exactly `path`, live or not. A location set
    /// aside can be saved beside the folder that took its place.
    pub fn copies(&self, path: &Path) -> Vec<usize> {
        let key = bytes(path);
        let (mut o, _) = self.seek(key);
        let mut all = vec![];
        let mut buffer = vec![];
        while o < self.total() {
            let f = self.folder(o);
            f.block.path_into(f.index, &mut buffer);
            if buffer != key {
                break;
            }
            all.push(o);
            o += 1;
        }
        all
    }

    pub fn id_at(&self, ordinal: usize) -> u64 {
        let f = self.folder(ordinal);
        f.block.ids[f.index]
    }

    pub fn entries_at(&self, ordinal: usize) -> usize {
        self.folder(ordinal).entries().len()
    }

    pub fn directory(&self, ordinal: usize) -> Directory {
        let f = self.folder(ordinal);
        f.block.directory(f.index)
    }

    /// Mark a folder as no longer there.
    pub fn remove_at(&mut self, ordinal: usize) {
        self.kill(ordinal);
    }

    /// The live folder at `path`.
    pub fn find_path(&self, path: &Path) -> Option<usize> {
        self.find(bytes(path))
    }

    pub(crate) fn folder(&self, ordinal: usize) -> Folder<'_> {
        let (b, i) = self.locate(ordinal);
        Folder {
            block: &self.blocks[b],
            index: i,
        }
    }

    fn index_ids(&mut self) {
        let mut ids = Vec::with_capacity(self.total());
        for (b, block) in self.blocks.iter().enumerate() {
            for i in 0..block.len() {
                ids.push(block.ids[i] << 32 | (self.starts[b] + i) as u64);
            }
        }
        ids.sort_unstable();
        self.ids = Some(ids.into());
    }

    fn by_id(&self, id: u64) -> Option<usize> {
        let ids = self.ids.as_ref()?;
        let low = id & u64::from(u32::MAX);
        let from = ids.partition_point(|&i| i >> 32 < low);
        ids[from..]
            .iter()
            .take_while(|&&i| i >> 32 == low)
            .map(|&i| i as u32 as usize)
            .find(|&o| !self.dead(o) && self.id_at(o) == id)
    }

    pub(crate) fn blocks(&self) -> &[Arc<Block>] {
        &self.blocks
    }

    pub(crate) fn start(&self, block: usize) -> usize {
        self.starts[block]
    }

    /// The live folders whose path `keep` accepts, as a run of their own.
    pub fn filter(&self, mut keep: impl FnMut(&Path) -> bool) -> Run {
        let mut b = Builder::default();
        let mut all = true;
        self.each(|f, p| {
            if keep(path_ref(p)) {
                b.copy(f.block, f.index, p);
            } else {
                all = false;
            }
        });
        if all && self.live == self.total() {
            return self.clone();
        }
        b.finish()
    }

    /// The live folders, each as `change` makes it, or as it is where that
    /// says nothing.
    pub(crate) fn rewrite(
        &self,
        mut change: impl FnMut(Folder<'_>, &Path) -> Option<Directory>,
    ) -> Run {
        let mut b = Builder::default();
        let mut same = true;
        self.each(|f, p| match change(f, path_ref(p)) {
            Some(dir) => {
                b.push(&dir);
                same = false;
            }
            None => b.copy(f.block, f.index, p),
        });
        if same {
            return self.clone();
        }
        b.finish()
    }

    /// The live folders beneath each group of roots, as a run for each.
    /// One group holding everything takes the run as it is.
    pub fn split(&self, groups: &[Vec<PathBuf>]) -> Vec<Run> {
        let ranges = |roots: &[PathBuf]| {
            let mut all: Vec<_> = roots.iter().map(|r| self.subtree_of(r)).collect();
            all.sort_by_key(|r| r.start);
            all
        };
        if let [only] = groups {
            let covered: usize = ranges(only)
                .iter()
                .map(|r| r.clone().filter(|&o| !self.dead(o)).count())
                .sum();
            if covered == self.live {
                return vec![self.clone()];
            }
        }
        groups
            .iter()
            .map(|roots| {
                let mut b = Builder::default();
                let mut path = vec![];
                for range in ranges(roots) {
                    for o in range {
                        if !self.dead(o) {
                            let f = self.folder(o);
                            f.block.path_into(f.index, &mut path);
                            b.copy(f.block, f.index, &path);
                        }
                    }
                }
                b.finish()
            })
            .collect()
    }

    /// Live folders in order, each with its path.
    pub fn each(&self, mut each: impl FnMut(Folder<'_>, &[u8])) {
        for (b, block) in self.blocks.iter().enumerate() {
            let start = self.starts[b];
            block.each_path(|i, path| {
                if !self.dead(start + i) {
                    each(Folder { block, index: i }, path);
                }
                true
            });
        }
    }
}

/// One location's folders: runs oldest first, and the latest changes.
#[derive(Default)]
pub struct Folders {
    runs: Vec<Run>,
    table: BTreeMap<Key, Arc<Directory>>,
    table_count: usize,
    // Folders of the table by id, while a journal names them that way.
    table_ids: Option<HashMap<u64, Arc<Path>>>,
    ids: bool,
    // The table as last made into a run for a snapshot.
    frozen: Option<Run>,
    // Every path changed since the last save, and when.
    log: BTreeMap<Key, u64>,
    seq: u64,
    // Changes before this one have been forgotten: the next save writes all.
    lost: u64,
    // Runs that may not be merged, by count from the start, while folders
    // are being visited by ordinal.
    pinned: usize,
}

/// A path in folder order.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(pub Arc<Path>);

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        order(bytes(&self.0), bytes(&other.0))
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::borrow::Borrow<Path> for Key {
    fn borrow(&self) -> &Path {
        &self.0
    }
}

// The bound just past every path beneath `path`: the separator, which sorts
// lowest, raised by one. A root such as `/` or `C:\` ends in its separator.
fn beyond(path: &[u8]) -> Vec<u8> {
    let mut end = path.strip_suffix(b"/").unwrap_or(path).to_vec();
    if cfg!(windows)
        && let Some(stripped) = path.strip_suffix(b"\\")
    {
        end = stripped.to_vec();
    }
    end.push(1);
    end
}

fn past(path: &Path) -> Key {
    Key(Arc::from(path_of(&beyond(bytes(path))).as_path()))
}

// A folder to copy: from the table, or a run and its ordinal there.
type Taken = Result<Arc<Directory>, (usize, usize)>;

/// Where a folder is: a run and its ordinal there, or the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Run(u32, u32),
    Table,
}

/// The longest log kept before the next save is made whole instead.
const LOG: usize = 1 << 16;

impl Folders {
    /// Start from a run read from a file.
    pub fn from_run(run: Run, ids: bool) -> Self {
        Self::from_runs(vec![run], ids)
    }

    /// Start from runs oldest first, such as a saved copy and the changes
    /// logged after it.
    pub fn from_runs(runs: Vec<Run>, ids: bool) -> Self {
        let mut folders = Self {
            ids,
            table_ids: ids.then(HashMap::new),
            ..Self::default()
        };
        for run in runs {
            if run.total() > 0 {
                folders.add_run(run);
            }
        }
        folders
    }

    pub fn with_ids(ids: bool) -> Self {
        Self::from_run(Run::new(vec![]), ids)
    }

    fn add_run(&mut self, mut run: Run) {
        if self.ids {
            run.index_ids();
        }
        self.runs.push(run);
    }

    /// Entries in every folder.
    pub fn count(&self) -> usize {
        self.runs.iter().map(Run::count).sum::<usize>() + self.table_count
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(Run::folders).sum::<usize>() + self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn note(&mut self, path: &Arc<Path>) {
        self.seq += 1;
        if self.log.len() >= LOG && !self.log.contains_key(&**path) {
            self.log.clear();
            self.lost = self.seq;
        }
        self.log.insert(Key(path.clone()), self.seq);
    }

    /// Where the live folder at `path` is.
    pub fn place(&self, path: &Path) -> Option<Place> {
        if self.table.contains_key(path) {
            return Some(Place::Table);
        }
        let key = bytes(path);
        self.runs
            .iter()
            .enumerate()
            .rev()
            .find_map(|(r, run)| run.find(key).map(|o| Place::Run(r as u32, o as u32)))
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.place(path).is_some()
    }

    /// The listing at `path`, as a folder of its own.
    pub fn get(&self, path: &Path) -> Option<Arc<Directory>> {
        match self.place(path)? {
            Place::Table => self.table.get(path).cloned(),
            Place::Run(r, o) => {
                let run = &self.runs[r as usize];
                let (b, i) = run.locate(o as usize);
                Some(Arc::new(run.blocks[b].directory(i)))
            }
        }
    }

    pub fn id(&self, path: &Path) -> Option<u64> {
        match self.place(path)? {
            Place::Table => self.table.get(path).map(|d| d.id),
            Place::Run(r, o) => {
                let run = &self.runs[r as usize];
                let (b, i) = run.locate(o as usize);
                Some(run.blocks[b].ids[i])
            }
        }
    }

    pub fn fresh(&self, path: &Path) -> Option<bool> {
        match self.place(path)? {
            Place::Table => self.table.get(path).map(|d| d.fresh.load(Relaxed)),
            Place::Run(r, o) => {
                let run = &self.runs[r as usize];
                let (b, i) = run.locate(o as usize);
                Some(run.blocks[b].fresh(i))
            }
        }
    }

    pub fn set_fresh(&self, path: &Path) {
        match self.place(path) {
            Some(Place::Table) => {
                if let Some(d) = self.table.get(path) {
                    d.fresh.store(true, Relaxed);
                }
                if let Some(frozen) = &self.frozen
                    && let Some(o) = frozen.find(bytes(path))
                {
                    let (b, i) = frozen.locate(o);
                    frozen.blocks[b].set_fresh(i, true);
                }
            }
            Some(Place::Run(r, o)) => {
                let run = &self.runs[r as usize];
                let (b, i) = run.locate(o as usize);
                run.blocks[b].set_fresh(i, true);
            }
            None => {}
        }
    }

    /// Mark every folder at or beneath `roots` as not to be trusted before it
    /// is compared with the disk or read.
    pub fn stale(&mut self, roots: &[PathBuf]) {
        self.flush();
        for run in &self.runs {
            for o in roots.iter().flat_map(|root| run.subtree_of(root)) {
                let (b, i) = run.locate(o);
                run.blocks[b].set_fresh(i, false);
            }
        }
    }

    /// The folders at or beneath `root` that most likely changed while it was
    /// away: itself, and `most` each of the folders in it that changed last,
    /// of those with the newest file, and of those whose list changed last.
    /// Never more than one folder in thirty, so that a drive that does not stay
    /// long gets on with the rest. Times after `now`, in seconds, are no
    /// guide, and lists without a time get no more than half of the places
    /// where others have one. Call it after `stale`.
    pub fn foremost(&self, root: &Path, most: usize, now: i64) -> Vec<PathBuf> {
        let Some(top) = self.get(root) else {
            return vec![];
        };
        let held: usize = self.runs.iter().map(|run| run.subtree_of(root).len()).sum();
        let most = most.min(held / 100);
        let time = |e: &Entry| Some(e.modified()).filter(|&t| t <= now).unwrap_or(0);
        let mut near: Vec<_> = (top.entries.iter())
            .filter(|e| e.kind() == Kind::Folder)
            .map(|e| (Reverse(time(e)), root.join(&*top.name(e))))
            .collect();
        near.sort_unstable();
        near.truncate(most);
        let (mut files, mut lists) = (BinaryHeap::new(), BinaryHeap::new());
        let mut undated = BinaryHeap::new();
        let keep = |heap: &mut BinaryHeap<_>, at| {
            heap.push(Reverse(at));
            if heap.len() > most {
                heap.pop();
            }
        };
        for (r, run) in self.runs.iter().enumerate() {
            for o in run.subtree_of(root).filter(|&o| !run.dead(o)) {
                let (b, i) = run.locate(o);
                let all = run.blocks[b].entries(i).iter();
                let newest = all.filter(|e| e.kind() != Kind::Folder).map(time).max();
                let newest = newest.unwrap_or(0);
                keep(&mut files, (newest, r, o));
                // One without a time changed just as it was read, or by a
                // clock that is ahead, as all on a drive may have.
                match run.blocks[b].stamp(i) {
                    0 => keep(&mut undated, (newest, r, o)),
                    time => keep(&mut lists, (time, r, o)),
                }
            }
        }
        let some = undated.len().min((most / 2).max(most - lists.len()));
        while undated.len() > some {
            undated.pop();
        }
        while lists.len() > most - some {
            lists.pop();
        }
        let path = |Reverse((_, r, o)): Reverse<(i64, usize, usize)>| {
            let run: &Run = &self.runs[r];
            let (b, i) = run.locate(o);
            run.blocks[b].path(i)
        };
        let mut all = vec![root.to_owned()];
        all.extend(near.into_iter().map(|n| n.1));
        all.extend(files.into_iter().chain(undated).chain(lists).map(path));
        let mut seen = HashSet::new();
        all.retain(|path| seen.insert(path.clone()));
        all
    }

    /// The folders at or beneath `roots` that a listing names and that are
    /// not held themselves.
    pub fn unheld(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut all = vec![];
        for run in &self.runs {
            for o in roots.iter().flat_map(|root| run.subtree_of(root)) {
                if !run.dead(o) {
                    all.extend(run.directory(o).folders());
                }
            }
        }
        for dir in self.table.values() {
            if roots.iter().any(|root| dir.path.starts_with(root)) {
                all.extend(dir.folders());
            }
        }
        all.retain(|path| !self.contains(path));
        all
    }

    /// The path of the live folder with this id.
    pub fn by_id(&self, id: u64) -> Option<PathBuf> {
        if let Some(path) = self.table_ids.as_ref().and_then(|ids| ids.get(&id))
            && self.table.get(&**path).is_some_and(|d| d.id == id)
        {
            return Some(path.to_path_buf());
        }
        self.runs.iter().rev().find_map(|run| {
            let o = run.by_id(id)?;
            Some(run.folder(o).path()).filter(|p| !self.table.contains_key(p.as_path()))
        })
    }

    fn kill(&mut self, path: &Path) -> Option<u64> {
        if let Some(old) = self.table.remove(path) {
            self.table_count -= old.entries.len();
            if let Some(ids) = &mut self.table_ids
                && ids.get(&old.id).is_some_and(|p| **p == *path)
            {
                ids.remove(&old.id);
            }
            return Some(old.id);
        }
        let key = bytes(path);
        for run in self.runs.iter_mut().rev() {
            if let Some(o) = run.find(key) {
                let (b, i) = run.locate(o);
                let id = run.blocks[b].ids[i];
                run.kill(o);
                return Some(id);
            }
        }
        None
    }

    /// Put a listing in place of whatever was at its path. Returns the id
    /// the folder there had.
    pub fn insert(&mut self, dir: Arc<Directory>) -> Option<u64> {
        let old = self.kill(&dir.path);
        self.note(&dir.path);
        self.table_count += dir.entries.len();
        if let Some(ids) = &mut self.table_ids {
            ids.insert(dir.id, dir.path.clone());
        }
        self.table.insert(Key(dir.path.clone()), dir);
        self.frozen = None;
        if self.table.len() >= TABLE {
            self.flush();
        }
        old
    }

    /// Remove `path` and everything beneath it. Each folder removed is
    /// passed on with its id.
    pub fn remove(&mut self, path: &Path, mut each: impl FnMut(&Path, u64)) -> bool {
        let mut removed = vec![];
        let end = past(path);
        let keys: Vec<Key> = self
            .table
            .range(Key(Arc::from(path))..end)
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            let old = self.table.remove(&key).unwrap();
            self.table_count -= old.entries.len();
            if let Some(ids) = &mut self.table_ids
                && ids.get(&old.id).is_some_and(|p| *p == key.0)
            {
                ids.remove(&old.id);
            }
            removed.push((key.0, old.id));
        }
        let key = bytes(path);
        for run in &mut self.runs {
            let range = run.subtree(key);
            for o in range {
                if run.dead(o) {
                    continue;
                }
                let f = run.folder(o);
                let (p, id) = (f.path(), f.block.ids[f.index]);
                run.kill(o);
                removed.push((Arc::from(p.as_path()), id));
            }
        }
        if removed.is_empty() {
            return false;
        }
        self.frozen = None;
        for (p, id) in &removed {
            self.note(p);
            each(p, *id);
        }
        true
    }

    /// Make the table a run, and merge runs of similar size.
    pub fn flush(&mut self) {
        if !self.table.is_empty() {
            let run = self.frozen.take().unwrap_or_else(|| self.freeze());
            self.table.clear();
            self.table_count = 0;
            if let Some(ids) = &mut self.table_ids {
                ids.clear();
            }
            self.add_run(run);
        }
        // Like a binary counter: the newest two merge while the older is at
        // most four times the newer, so sizes grow geometrically and runs stay
        // few. Runs pinned for a visit by ordinal stay as they are.
        while self.runs.len() >= 2 && self.runs.len() - 2 >= self.pinned {
            let n = self.runs.len();
            let (older, newer) = (&self.runs[n - 2], &self.runs[n - 1]);
            if older.folders() > newer.folders() * 4 && older.live * 2 > older.total() {
                break;
            }
            let newer = self.runs.pop().unwrap();
            let older = self.runs.pop().unwrap();
            let merged = merge(&[older, newer]);
            self.add_run(merged);
        }
        self.runs.retain(|r| r.total() > 0);
    }

    /// Merge every run and the table into one.
    pub fn compact(&mut self) {
        self.flush();
        if self.runs.len() > 1 && self.pinned == 0 {
            let all = std::mem::take(&mut self.runs);
            let merged = merge(&all);
            drop(all);
            self.add_run(merged);
        }
    }

    fn freeze(&self) -> Run {
        let mut b = Builder::default();
        for dir in self.table.values() {
            b.push(dir);
        }
        b.finish()
    }

    /// Hold runs as they are while folders are visited by ordinal.
    pub fn pin(&mut self) {
        self.flush();
        self.pinned = self.runs.len();
    }

    pub fn unpin(&mut self) {
        self.pinned = 0;
    }

    /// Every live folder by place, with its id, in run order.
    pub fn places(&self) -> Vec<(u64, Place)> {
        let mut all = Vec::with_capacity(self.len());
        for (r, run) in self.runs.iter().enumerate() {
            for (b, block) in run.blocks.iter().enumerate() {
                for i in 0..block.len() {
                    let o = run.starts[b] + i;
                    if !run.dead(o) {
                        all.push((block.ids[i], Place::Run(r as u32, o as u32)));
                    }
                }
            }
        }
        all
    }

    /// The path at a place, if the folder there is still live.
    pub fn path_at(&self, place: Place) -> Option<PathBuf> {
        match place {
            Place::Run(r, o) => {
                let run = self.runs.get(r as usize)?;
                (!run.dead(o as usize)).then(|| run.folder(o as usize).path())
            }
            Place::Table => None,
        }
    }

    pub fn fresh_at(&self, place: Place) -> bool {
        match place {
            Place::Run(r, o) => self.runs.get(r as usize).is_some_and(|run| {
                let (b, i) = run.locate(o as usize);
                run.blocks[b].fresh(i)
            }),
            Place::Table => true,
        }
    }

    /// Whether any folder was restored rather than read.
    pub fn any_stale(&self) -> bool {
        self.runs.iter().any(|run| {
            run.blocks.iter().enumerate().any(|(b, block)| {
                (0..block.len()).any(|i| !block.fresh(i) && !run.dead(run.starts[b] + i))
            })
        }) || self.table.values().any(|d| !d.fresh.load(Relaxed))
    }

    /// The folders held without a time, so that nothing vouches for what they
    /// list.
    pub fn undated(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = (self.table.values())
            .filter(|d| d.stamp == 0)
            .map(|d| d.path.to_path_buf())
            .collect();
        for run in &self.runs {
            for (b, block) in run.blocks.iter().enumerate() {
                let live = |&i: &usize| block.stamp(i) == 0 && !run.dead(run.starts[b] + i);
                all.extend((0..block.len()).filter(live).map(|i| block.path(i)));
            }
        }
        all
    }

    /// Take out `root` and everything beneath, as folders in a run of their own.
    pub fn split_off(&mut self, root: &Path) -> Run {
        let out = self.copy_off(root);
        self.remove(root, |_, _| {});
        out
    }

    /// Put back folders taken out with `split_off`.
    pub fn join(&mut self, run: Run) {
        let mut runs = std::mem::take(&mut self.runs);
        if !self.table.is_empty() {
            runs.push(self.frozen.take().unwrap_or_else(|| self.freeze()));
            self.table.clear();
            self.table_count = 0;
            if let Some(ids) = &mut self.table_ids {
                ids.clear();
            }
        }
        runs.push(run);
        let merged = merge(&runs);
        drop(runs);
        self.add_run(merged);
        self.pinned = 0;
    }

    /// Remove the folder at `path` alone, as a log of changes names it.
    pub fn remove_one(&mut self, path: &Path) -> bool {
        let gone = self.kill(path).is_some();
        if gone {
            self.frozen = None;
            self.note(&Arc::from(path));
        }
        gone
    }

    /// Everything as one run.
    pub fn into_run(mut self) -> Run {
        self.compact();
        self.runs.pop().unwrap_or_default()
    }

    /// The runs as they are, oldest first, with the table made one more.
    /// A large copy is not merged with a few changes.
    pub fn into_runs(mut self) -> Vec<Run> {
        self.flush();
        self.runs
    }

    /// Whether folders are known by id here.
    pub fn ids(&self) -> bool {
        self.ids
    }

    /// Know folders by id from here on, as when a journal can be read again.
    pub fn keep_ids(&mut self) {
        self.flush();
        self.ids = true;
        self.table_ids = Some(HashMap::new());
        self.runs.iter_mut().for_each(Run::index_ids);
    }

    /// Stop knowing folders by id, as when the journal is lost.
    pub fn drop_ids(&mut self) {
        self.ids = false;
        self.table_ids = None;
        for run in &mut self.runs {
            run.ids = None;
        }
    }

    /// Whether a live folder has this id, without its path.
    pub fn has_id(&self, id: u64) -> bool {
        if let Some(path) = self.table_ids.as_ref().and_then(|ids| ids.get(&id))
            && self.table.get(&**path).is_some_and(|d| d.id == id)
        {
            return true;
        }
        self.runs.iter().any(|run| run.by_id(id).is_some())
    }

    /// A copy of `root` and everything beneath, left in place here.
    pub fn copy_off(&self, root: &Path) -> Run {
        let mut out = Builder::default();
        let key = bytes(root);
        let mut taken: Vec<(Vec<u8>, Taken)> = vec![];
        for (r, run) in self.runs.iter().enumerate() {
            for o in run.subtree(key) {
                if !run.dead(o) {
                    let f = run.folder(o);
                    let mut p = vec![];
                    f.block.path_into(f.index, &mut p);
                    taken.push((p, Err((r, o))));
                }
            }
        }
        for (k, dir) in self.table.range(Key(Arc::from(root))..past(root)) {
            taken.push((bytes(&k.0).to_vec(), Ok(dir.clone())));
        }
        taken.sort_by(|a, b| order(&a.0, &b.0));
        for (p, from) in &taken {
            match from {
                Ok(dir) => out.push(dir),
                Err((r, o)) => {
                    let f = self.runs[*r].folder(*o);
                    out.copy(f.block, f.index, p);
                }
            }
        }
        out.finish()
    }

    /// Every live folder at or beneath `roots` in the order its id gives, as
    /// on a disk. The runs are held as they are until `unpin`, so each place
    /// stays valid.
    pub fn disk_order(&mut self, mask: u64, roots: &[PathBuf]) -> Vec<Place> {
        self.pin();
        let mut all = self.places();
        let within = |run: &Run| roots.iter().map(|root| run.subtree_of(root)).collect();
        let within: Vec<Vec<_>> = self.runs.iter().map(within).collect();
        all.retain(|(_, place)| match place {
            Place::Run(r, o) => (within[*r as usize].iter()).any(|w| w.contains(&(*o as usize))),
            Place::Table => false,
        });
        all.sort_unstable_by_key(|p| p.0 & mask);
        all.into_iter().map(|p| p.1).collect()
    }

    /// The live folders at or beneath `root` in path order, those from `from` on
    /// and those before it. Held like those of `disk_order`.
    pub fn path_order(&mut self, root: &Path, from: &Path) -> (Vec<Place>, Vec<Place>) {
        self.pin();
        let (mut all, mut before) = (vec![], 0);
        walk_within(&self.runs, true, Some(bytes(root)), |r, block, i, path| {
            before += usize::from(order(path, bytes(from)) == Ordering::Less);
            let o = self.runs[r].starts[block] + i;
            all.push(Place::Run(r as u32, o as u32));
        });
        let ahead = all.split_off(before);
        (ahead, all)
    }

    /// Take in a run read whole, such as a volume's file table, where none
    /// of its folders is held. The next save writes everything.
    pub fn adopt(&mut self, run: Run) {
        self.add_run(run);
        self.frozen = None;
        self.seq += 1;
        self.lost = self.seq;
        self.log.clear();
    }

    /// Drop every folder whose parent is not held, other than `roots`.
    /// Nothing leads to it, so it would never be read again.
    pub fn drop_orphans(&mut self, roots: &[PathBuf]) {
        self.flush();
        let mut doomed = vec![];
        let mut stack: Vec<Vec<u8>> = vec![];
        walk(&self.runs, true, |r, b, i, path| {
            while stack.last().is_some_and(|top| !within(path, top)) {
                stack.pop();
            }
            let root = roots.iter().any(|root| bytes(root) == path);
            let parent = path_of(path).parent().map(|p| bytes(p).to_vec());
            let held = stack.last().is_some_and(|top| Some(top) == parent.as_ref());
            if root || held {
                stack.push(path.to_vec());
            } else {
                doomed.push((r, self.runs[r].starts[b] + i));
            }
        });
        for (r, o) in doomed {
            self.runs[r].kill(o);
        }
    }

    /// What a snapshot holds of these folders.
    pub fn view(&mut self) -> View {
        // Kept as a table, everything in it would be held twice, and every
        // change after a first scan would copy all that the scan had found.
        if self.table.len() >= SHOWN.0 || self.table_count >= SHOWN.1 {
            self.flush();
        }
        let mut runs = self.runs.clone();
        if !self.table.is_empty() {
            let frozen = self.frozen.get_or_insert_with(|| {
                let mut b = Builder::default();
                for dir in self.table.values() {
                    b.push(dir);
                }
                b.finish()
            });
            runs.push(frozen.clone());
        }
        // Ids are for finding folders, not for snapshots.
        for run in &mut runs {
            run.ids = None;
        }
        View {
            runs,
            log: Arc::new(self.log.iter().map(|(k, &s)| (k.0.clone(), s)).collect()),
            seq: self.seq,
            lost: self.lost,
        }
    }

    /// Forget changes a save has written. Returns how many there were.
    pub fn saved(&mut self, seq: u64) -> usize {
        let before = self.log.len();
        if self.log.values().any(|&s| s <= seq) {
            self.log.retain(|_, s| *s > seq);
        }
        before - self.log.len()
    }

    pub fn runs(&self) -> &[Run] {
        &self.runs
    }
}

// Walk the live folders of several runs together in path order. Runs are
// few, so the next is found by looking at each.
fn walk(runs: &[Run], newest: bool, each: impl FnMut(usize, usize, usize, &[u8])) {
    walk_within(runs, newest, None, each);
}

// As `walk`, but only `scope` and the folders beneath it when given.
fn walk_within(
    runs: &[Run],
    newest: bool,
    scope: Option<&[u8]>,
    mut each: impl FnMut(usize, usize, usize, &[u8]),
) {
    struct Cursor {
        run: usize,
        block: usize,
        index: usize,
        path: Vec<u8>,
        at: usize,
        // The ordinal it stops before.
        end: usize,
    }
    let advance = |c: &mut Cursor| -> bool {
        let run = &runs[c.run];
        loop {
            let Some(block) = run.blocks.get(c.block) else {
                return false;
            };
            if c.index >= block.len() {
                (c.block, c.index, c.at) = (c.block + 1, 0, 0);
                c.path.clear();
                continue;
            }
            if run.starts[c.block] + c.index >= c.end {
                return false;
            }
            let shared = take(&block.paths, &mut c.at);
            let len = take(&block.paths, &mut c.at);
            c.path.truncate(shared);
            c.path.extend_from_slice(&block.paths[c.at..c.at + len]);
            c.at += len;
            c.index += 1;
            if !run.dead(run.starts[c.block] + c.index - 1) {
                return true;
            }
        }
    };
    let mut cursors: Vec<Cursor> = vec![];
    for (r, run) in runs.iter().enumerate() {
        let range = match scope {
            Some(scope) => run.subtree(scope),
            None => 0..run.total(),
        };
        if range.is_empty() {
            continue;
        }
        // Positioned on the range's first folder, decoded, so that the
        // first advance from there reads the one after it, unless it is dead.
        let (block, index) = run.locate(range.start);
        let mut c = Cursor {
            run: r,
            block,
            index,
            path: vec![],
            at: 0,
            end: range.end,
        };
        if index > 0 {
            c.at = run.blocks[block].path_into(index - 1, &mut c.path);
        }
        if advance(&mut c) {
            cursors.push(c);
        }
    }
    while !cursors.is_empty() {
        // Among runs at the same path the newest comes first.
        let next = (0..cursors.len())
            .min_by(|&a, &b| {
                order(&cursors[a].path, &cursors[b].path).then(cursors[b].run.cmp(&cursors[a].run))
            })
            .unwrap();
        let c = &cursors[next];
        each(c.run, c.block, c.index - 1, &c.path);
        // A path still live in an older run was replaced there: only the
        // newest copy stands. Later cursors first, so removing one never
        // moves another still to be advanced.
        let same: Vec<usize> = (0..cursors.len())
            .filter(|&i| i == next || (newest && cursors[i].path == cursors[next].path))
            .collect();
        for &i in same.iter().rev() {
            if !advance(&mut cursors[i]) {
                cursors.swap_remove(i);
            }
        }
    }
}

// Merge runs into one, dropping what is dead.
fn merge(runs: &[Run]) -> Run {
    let mut b = Builder::default();
    walk(runs, true, |r, block, i, path| {
        b.copy(&runs[r].blocks[block], i, path)
    });
    b.finish()
}

/// Folders as a snapshot holds them: runs, oldest first, and the changes
/// since the last save.
#[derive(Clone, Default)]
pub struct View {
    pub(crate) runs: Vec<Run>,
    pub(crate) log: Arc<Vec<(Arc<Path>, u64)>>,
    pub(crate) seq: u64,
    pub(crate) lost: u64,
}

impl View {
    pub fn of(run: Run) -> Self {
        Self::of_runs(vec![run])
    }

    pub fn of_runs(runs: Vec<Run>) -> Self {
        Self {
            runs,
            ..Self::default()
        }
    }

    pub fn count(&self) -> usize {
        self.runs.iter().map(Run::count).sum()
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(Run::folders).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The live folder at `path`.
    pub fn find(&self, path: &Path) -> Option<Folder<'_>> {
        let key = bytes(path);
        self.runs
            .iter()
            .rev()
            .find_map(|run| run.find(key).map(|o| run.folder(o)))
    }

    /// Every live folder in path order, with its path.
    pub fn each(&self, each: impl FnMut(Folder<'_>, &[u8])) {
        merged(&self.runs, each);
    }

    /// The live folder at `root` and every live folder beneath it, in path
    /// order, with its path. Only that part of the runs is read.
    pub fn each_within(&self, root: &Path, mut each: impl FnMut(Folder<'_>, &Path)) {
        // As held: no trailing separator, no `.` and no doubled separators.
        let plain: PathBuf = root.components().collect();
        let runs = &self.runs;
        walk_within(runs, true, Some(bytes(&plain)), |r, block, index, path| {
            each(
                Folder {
                    block: &runs[r].blocks[block],
                    index,
                },
                path_ref(path),
            )
        });
    }
}

/// Live folders of one location's runs in path order, newest copy only.
pub fn merged(runs: &[Run], each: impl FnMut(Folder<'_>, &[u8])) {
    visit(runs, true, each);
}

/// Every live folder of runs from several places in path order, including
/// two at one path, as a location set aside and the folder now in its place.
pub fn merged_all(runs: &[Run], each: impl FnMut(Folder<'_>, &[u8])) {
    visit(runs, false, each);
}

fn visit(runs: &[Run], newest: bool, mut each: impl FnMut(Folder<'_>, &[u8])) {
    walk(runs, newest, |r, block, index, path| {
        each(
            Folder {
                block: &runs[r].blocks[block],
                index,
            },
            path,
        )
    });
}

/// Build a run from listings in any order.
pub fn build(mut dirs: Vec<Directory>) -> Run {
    dirs.sort_by(|a, b| order(bytes(&a.path), bytes(&b.path)));
    let mut b = Builder::default();
    for d in &dirs {
        b.push(d);
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(path: &str, names: &[(&str, bool)], id: u64) -> Directory {
        let mut d = Directory::new(Arc::from(Path::new(path)));
        for (n, folder) in names {
            d.push(n, *folder, 7, 1_700_000_000);
        }
        d.id = id;
        d.stamp = id as i64 * 3;
        d
    }

    #[test]
    fn where_programs_keep_files_is_noisy() {
        let places = [
            ("/", false),
            ("/etc/fonts", true),
            ("/home/me", false),
            ("/home/me/.config/app", true),
            ("/home/me/code/app", false),
            ("/home/me/code/app/node_modules", true),
            ("/home/me/code/app/node_modules/a/b", true),
            ("/home/me/code/app/node_modules2", false),
            ("/home/me/code/app/src", false),
            ("/home/me/code/target", false),
            ("/home/me/code/target/debug/deps", true),
            ("/home/me/code/target/practice", false),
            ("/home/me/code/usr", false),
            ("/Library/Fonts", true),
            ("/Users/me/Documents/Library", false),
            ("/Users/me/Library/Caches/x", true),
            (
                "/Users/me/Library/Mobile Documents/com~apple~CloudDocs",
                false,
            ),
            ("/Users/me/Library/Preferences", true),
            (
                "C:/ProgramData/Microsoft/Windows/Start Menu/Programs",
                false,
            ),
            ("C:/ProgramData/Microsoft/Windows/Templates", true),
            ("C:/Users/me/AppData/Local/App", true),
            ("C:/Users/me/Local/App", false),
            ("/run/media/me/Stick/Photos", false),
            ("/run/user/1000", true),
            ("/var/home/me/Documents", false),
            ("/var/home/me/.cache/x", true),
            ("/var/lib/app", true),
            ("C:/Windows/System32", true),
            ("C:/Work/Windows", false),
            ("C:/dev/app", false),
            ("D:/System/x", false),
            ("D:/bin/x", false),
            ("D:/run", false),
            ("D:/Windows/Temp", true),
            ("/dev/shm", true),
            ("/private/letters", false),
            ("/private/var/folders/x", true),
            ("/home/private/var", false),
        ];
        // Alike whether asked about alone or after any others.
        for skip in 1..places.len() {
            let mut dirs: Vec<_> = places.iter().step_by(skip).collect();
            dirs.sort_by(|a, b| order(a.0.as_bytes(), b.0.as_bytes()));
            let run = build(dirs.iter().map(|(p, _)| dir(p, &[], 1)).collect());
            for (i, (path, noisy)) in dirs.iter().enumerate() {
                assert_eq!(run.blocks()[0].noisy(i), *noisy, "{path}");
            }
        }
    }

    #[test]
    fn a_vendor_folder_is_a_projects_only_beside_a_sign_of_one() {
        // Whether by its path it may be one, and whether it is.
        let places = [
            ("/home/vendor", true, false),
            ("/home/vendor/app/vendor/x", true, true),
            ("/home/vendor/letters", true, false),
            ("/me/Vendor/2026", false, false),
            ("/me/app", false, false),
            ("/me/app/src", false, false),
            ("/me/app/vendor", true, true),
            ("/me/app/vendor/a", true, true),
            ("/me/app/vendor/a/b/c", true, true),
            ("/me/app/vendors", false, false),
            ("/me/shop/vendor/2026", true, false),
            ("/me/site/vendor/.github/x", true, true),
            ("/me/site/vendor/z", true, true),
        ];
        for skip in 1..places.len() {
            let some: Vec<_> = places.iter().step_by(skip).collect();
            let dirs = some.iter().map(|(p, ..)| dir(p, &[], 1)).chain([
                dir("/me/app", &[("Cargo.toml", false), ("vendor", true)], 1),
                dir("/home/vendor/app", &[("go.mod", false)], 1),
                dir("/me/shop", &[("package.json", true), ("a.txt", false)], 1),
                dir("/me/site", &[("Gemfile", false)], 1),
            ]);
            let mut folders = Folders::default();
            for d in dirs {
                folders.insert(Arc::new(d));
            }
            folders.flush();
            let snapshot = Snapshot::of_view(folders.view());
            let mut vendors = Vendors::default();
            for (path, may, is) in some {
                let f = snapshot.find(Path::new(path)).unwrap();
                assert_eq!(f.block.vendored(f.index), *may, "{path}");
                let held = *may && vendors.hold(&snapshot, f.block, f.index);
                assert_eq!(held, *is, "{path}");
            }
        }
    }

    #[test]
    fn order_keeps_subtrees_together() {
        let mut paths = vec!["/a", "/a-b", "/a/b", "/a/b/c", "/a.b", "/a/a", "/ab", "/"];
        paths.sort_by(|a, b| order(a.as_bytes(), b.as_bytes()));
        assert_eq!(
            paths,
            ["/", "/a", "/a/a", "/a/b", "/a/b/c", "/a-b", "/a.b", "/ab"]
        );
        let mut real: Vec<_> = paths.iter().map(Path::new).collect();
        real.sort();
        assert_eq!(real, paths.iter().map(Path::new).collect::<Vec<_>>());
    }

    // A simple model: a sorted map from path to listing names.
    fn check(folders: &Folders, model: &std::collections::BTreeMap<String, Vec<String>>) {
        assert_eq!(folders.len(), model.len());
        let count: usize = model.values().map(Vec::len).sum();
        assert_eq!(folders.count(), count);
        let mut view = folders_view(folders);
        let mut seen = vec![];
        view.each(|f, p| {
            let names: Vec<String> = f.entries().iter().map(|e| f.name(e).into_owned()).collect();
            seen.push((String::from_utf8(p.to_vec()).unwrap(), names));
        });
        let mut want: Vec<_> = model
            .iter()
            .map(|(k, v)| {
                let mut v = v.clone();
                v.sort_by(|a, b| {
                    crate::index::fold(a)
                        .cmp(&crate::index::fold(b))
                        .then(a.cmp(b))
                });
                (k.clone(), v)
            })
            .collect();
        want.sort_by(|a, b| order(a.0.as_bytes(), b.0.as_bytes()));
        assert_eq!(seen, want);
        for (k, v) in model {
            let got = folders.get(Path::new(k)).unwrap();
            assert_eq!(got.entries.len(), v.len());
        }
        view = folders_view(folders);
        assert_eq!(view.len(), model.len());
    }

    fn folders_view(folders: &Folders) -> View {
        let mut copy = Folders {
            runs: folders.runs.clone(),
            table: folders.table.clone(),
            table_count: folders.table_count,
            ..Folders::default()
        };
        copy.view()
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    #[test]
    fn inserts_removes_and_merges_agree_with_a_plain_map() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut model = std::collections::BTreeMap::new();
        let mut folders = Folders::with_ids(true);
        let parts = ["a", "b", "a-b", "a.b", "Zed", "é", "ab", "a b"];
        for step in 0..6000 {
            let depth = 1 + rng.below(4) as usize;
            let path: String = (0..depth)
                .map(|_| format!("/{}", parts[rng.below(parts.len() as u64) as usize]))
                .collect();
            match rng.below(10) {
                0..=6 => {
                    let names: Vec<String> = (0..rng.below(5))
                        .map(|i| format!("{}{}.TxT", parts[rng.below(8) as usize], i))
                        .collect();
                    let list: Vec<(&str, bool)> =
                        names.iter().map(|n| (n.as_str(), false)).collect();
                    folders.insert(Arc::new(dir(&path, &list, step)));
                    model.insert(path, names);
                }
                7 | 8 => {
                    folders.remove(Path::new(&path), |_, _| {});
                    model.retain(|k, _| !within(k.as_bytes(), path.as_bytes()));
                }
                _ => folders.flush(),
            }
            if step % 500 == 0 {
                check(&folders, &model);
            }
        }
        check(&folders, &model);
        folders.compact();
        assert!(folders.runs.len() <= 1);
        check(&folders, &model);
        // Every folder can be found by its id.
        for k in model.keys() {
            let id = folders.id(Path::new(k)).unwrap();
            assert_eq!(folders.by_id(id).unwrap(), Path::new(k));
        }
    }

    #[test]
    fn blocks_split_and_find_every_folder() {
        let mut dirs = vec![];
        for i in 0..20_000 {
            let names: Vec<String> = (0..(i % 7)).map(|j| format!("F{j}")).collect();
            let list: Vec<(&str, bool)> = names.iter().map(|n| (n.as_str(), j_folder(n))).collect();
            dirs.push(dir(&format!("/r/{:05}/x", i), &list, i));
        }
        let run = build(dirs);
        assert!(run.blocks.len() > 4);
        for i in (0..20_000).step_by(97) {
            let p = format!("/r/{:05}/x", i);
            let o = run.find(p.as_bytes()).unwrap();
            assert_eq!(run.folder(o).path(), Path::new(&p));
        }
        assert!(run.find(b"/r/00001").is_none());
        assert_eq!(run.subtree(b"/r/00010").len(), 1);
        assert_eq!(run.subtree(b"/r").len(), 20_000);
    }

    fn j_folder(n: &str) -> bool {
        n.ends_with('3')
    }

    #[test]
    fn a_split_off_location_comes_back_whole() {
        let mut folders = Folders::with_ids(false);
        for i in 0..300 {
            let list = [("one", false), ("Two", true)];
            let base = if i % 2 == 0 { "/x" } else { "/y" };
            folders.insert(Arc::new(dir(&format!("{base}/{i}"), &list, i)));
        }
        folders.flush();
        let before = folders.len();
        let away = folders.split_off(Path::new("/x"));
        assert_eq!(away.folders(), 150);
        assert_eq!(folders.len(), before - 150);
        folders.join(away);
        assert_eq!(folders.len(), before);
        assert!(folders.contains(Path::new("/x/4")));
    }
}

#[cfg(test)]
pub(crate) const FOLDERS_FOR_TEST: usize = FOLDERS;

#[cfg(test)]
mod duplicate_paths {
    use super::*;

    fn dir(path: &str, names: &[&str], id: u64) -> Directory {
        let mut d = Directory::new(Arc::from(Path::new(path)));
        for n in names {
            d.push(n, false, 7, 1_700_000_000);
        }
        d.id = id;
        d
    }

    // Two copies of /m (as a full save writes a root beside its set-aside
    // twin) straddling a restart: copies() must see both.
    #[test]
    fn copies_across_a_restart() {
        let mut dirs = vec![];
        for i in 0..15 {
            dirs.push(dir(&format!("/a{i:02}"), &[], i));
        }
        dirs.push(dir("/m", &[], 100));
        dirs.push(dir("/m", &["x"], 200));
        let run = build(dirs);
        let c = run.copies(Path::new("/m"));
        assert_eq!(c.len(), 2, "copies = {c:?}");
    }

    // Two copies in one block; the first is removed, the second kept. The
    // kept one must still be found.
    #[test]
    fn kept_second_copy_is_found() {
        let mut run = build(vec![dir("/m", &[], 100), dir("/m", &["x"], 200)]);
        let c = run.copies(Path::new("/m"));
        assert_eq!(c.len(), 2);
        run.remove_at(c[0]);
        assert!(run.find_path(Path::new("/m")).is_some(), "live copy hidden");
        let mut folders = Folders::from_run(run, false);
        assert!(folders.contains(Path::new("/m")));
        folders.insert(Arc::new(dir("/m", &["y"], 300)));
        assert_eq!(folders.len(), 1);
    }

    // Same across a block boundary.
    #[test]
    fn copies_across_a_block() {
        let mut dirs = vec![];
        for i in 0..(FOLDERS - 1) {
            dirs.push(dir(&format!("/a{i:05}"), &[], i as u64));
        }
        dirs.push(dir("/m", &[], 100));
        dirs.push(dir("/m", &["x"], 200));
        let run = build(dirs);
        assert!(run.blocks.len() == 2);
        let c = run.copies(Path::new("/m"));
        assert_eq!(c.len(), 2, "copies = {c:?}");
    }
}

#[cfg(all(test, unix))]
mod duplicate_restart {
    use crate::index::{self, Directory, Settings};
    use std::{
        fs,
        os::unix::fs::MetadataExt,
        path::Path,
        sync::{Arc, atomic::AtomicBool, mpsc},
        time::{Duration, Instant},
    };

    // A full save writes a root twice when an empty folder stood in its
    // place and the location was set aside. The location then comes back
    // while the app is closed: the copy the disk has now is the second.
    #[test]
    fn a_set_aside_location_back_while_closed_is_held_once() {
        // Runs the index, which takes watches the app's share counts.
        let _alone = crate::watch::ALONE.lock();
        let tmp = std::env::temp_dir().join(format!("rv-back-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let root = index::real(&{
            fs::create_dir_all(tmp.join("root/old")).unwrap();
            tmp.join("root")
        });
        fs::write(root.join("old/ghost.txt"), b"1").unwrap();
        fs::write(root.join("top.txt"), b"1").unwrap();
        let ino = |p: &Path| fs::metadata(p).unwrap().ino();
        let mut empty = Directory::new(Arc::from(root.as_path()));
        empty.id = ino(&root) + 999_999;
        let mut back = Directory::new(Arc::from(root.as_path()));
        back.push("old", true, 0, 1_700_000_000);
        back.push("top.txt", false, 1, 1_700_000_000);
        back.id = ino(&root);
        let mut old = Directory::new(Arc::from(root.join("old").as_path()));
        old.push("ghost.txt", false, 1, 1_700_000_000);
        old.id = ino(&root.join("old"));
        let cache = tmp.join("cache/index.bin");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        let settings = Settings {
            roots: vec![root.clone()],
            hidden: false,
            excluded: vec![],
        };
        let stop = AtomicBool::new(false);
        crate::store::save(&cache, &settings, [empty, back, old].iter(), &[], &stop).unwrap();
        let parsed = crate::store::parse(&fs::read(&cache).unwrap(), false).unwrap();
        assert_eq!(parsed.run.copies(&root).len(), 2);

        let quit = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (s2, c2, q2) = (settings.clone(), cache.clone(), quit.clone());
        let t = std::thread::spawn(move || {
            index::run(s2, Some(c2), q2, move |s| {
                let _ = tx.send(s);
            })
        });
        let mut last = None;
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            if let Ok(s) = rx.recv_timeout(Duration::from_millis(200)) {
                last = Some(s);
            }
        }
        quit.store(true, std::sync::atomic::Ordering::Relaxed);
        drop(rx);
        let _ = t.join();
        let s = last.unwrap();
        let listings = s.listings();
        let roots = listings.iter().filter(|d| *d.path == *root).count();
        let tops: usize = listings
            .iter()
            .map(|d| d.entries.iter().filter(|e| d.name(e) == "top.txt").count())
            .sum();
        let _ = fs::remove_dir_all(&tmp);
        assert_eq!(roots, 1);
        assert_eq!(tops, 1);
    }
}

#[cfg(test)]
mod frozen_marks {
    use super::*;

    // A distrust after a published view: every folder must read as stale.
    #[test]
    fn stale_reaches_the_frozen_table() {
        let mut folders = Folders::with_ids(false);
        let d = Directory::new(Arc::from(Path::new("/r")));
        d.fresh.store(true, Relaxed);
        folders.insert(Arc::new(d));
        let _published = folders.view();
        folders.stale(&["/r".into()]);
        assert_eq!(folders.fresh(Path::new("/r")), Some(false));
        let order = folders.disk_order(u64::MAX, &["/r".into()]);
        assert!(!folders.fresh_at(order[0]), "frozen copy still fresh");
        assert!(folders.disk_order(u64::MAX, &["/s".into()]).is_empty());
    }

    #[test]
    fn what_changed_last_comes_first() {
        let mut dirs = Folders::default();
        // Folder i has the list of time i and a file that is older the higher i.
        for i in 0..300_i64 {
            let mut dir = Directory::new(Arc::from(Path::new(&format!("/d/{i:03}"))));
            dir.push("a", false, 1, 1000 - i);
            (dir.id, dir.stamp) = (i as u64, i + 1);
            dirs.insert(Arc::new(dir));
        }
        // One has a file from the future, which is no guide.
        let mut odd = Directory::new(Arc::from(Path::new("/d/050")));
        odd.push("a", false, 1, 9000);
        odd.stamp = 1;
        dirs.insert(Arc::new(odd));
        let mut top = Directory::new(Arc::from(Path::new("/d")));
        for i in 0..300 {
            let time = if i == 40 { 1500 } else { i };
            top.push(&format!("{i:03}"), true, 0, time);
        }
        top.stamp = 1;
        dirs.insert(Arc::new(top));
        dirs.stale(&["/d".into()]);
        let mut first = dirs.foremost(Path::new("/d"), 2, 2000);
        assert_eq!(first[0], Path::new("/d"));
        first.sort();
        // Two by the time the top has for them, two by their files and two by
        // their own time, which are the same as one of the first.
        let wanted = ["/d", "/d/000", "/d/001", "/d/040", "/d/298", "/d/299"];
        assert_eq!(first, wanted.map(PathBuf::from));
        assert!(dirs.foremost(Path::new("/e"), 2, 2000).is_empty());
        let mut top = Directory::new(Arc::from(Path::new("/d")));
        for i in 0..300 {
            top.push(&format!("{i:03}"), true, 0, 0);
        }
        dirs.insert(Arc::new(top));
        // Lists dated in the future have no time here, and leave room for
        // those that have one.
        for i in 100..200_i64 {
            let mut dir = Directory::new(Arc::from(Path::new(&format!("/d/{i:03}"))));
            dir.push("a", false, 1, i);
            dir.id = i as u64;
            dirs.insert(Arc::new(dir));
        }
        dirs.stale(&["/d".into()]);
        let first = dirs.foremost(Path::new("/d"), 2, 2000);
        assert!(first.contains(&"/d/299".into()), "{first:?}");
        // The one with the newest file goes first among them.
        assert!(first.contains(&"/d/199".into()), "{first:?}");
        for i in 0..300_i64 {
            let mut dir = Directory::new(Arc::from(Path::new(&format!("/d/{i:03}"))));
            dir.push("a", false, 1, i);
            dirs.insert(Arc::new(dir));
        }
        dirs.stale(&["/d".into()]);
        let first = dirs.foremost(Path::new("/d"), 2, 2000);
        assert!(first.contains(&"/d/298".into()), "{first:?}");
    }

    #[test]
    fn a_visit_goes_on_where_the_last_one_was_cut_short() {
        let mut folders = Folders::with_ids(false);
        for path in ["/r/b", "/r", "/s", "/r/a", "/r/c", "/r/a/x"] {
            folders.insert(Arc::new(Directory::new(Arc::from(Path::new(path)))));
        }
        let mut visit = |from: &str| -> Vec<String> {
            let (mut all, before) = folders.path_order(Path::new("/r"), Path::new(from));
            all.extend(before);
            let path = |&place: &Place| folders.path_at(place).unwrap();
            let text = |p: PathBuf| p.to_str().unwrap().to_owned();
            all.iter().map(path).map(text).collect()
        };
        assert_eq!(visit("/r"), ["/r", "/r/a", "/r/a/x", "/r/b", "/r/c"]);
        assert_eq!(visit("/r/b"), ["/r/b", "/r/c", "/r", "/r/a", "/r/a/x"]);
        // That folder is gone by now, and so are all after it.
        assert_eq!(visit("/r/aa"), ["/r/b", "/r/c", "/r", "/r/a", "/r/a/x"]);
        assert_eq!(visit("/r/d")[0], "/r");
    }
}

#[cfg(test)]
mod joined_copies {
    use super::*;

    #[test]
    fn join_keeps_one_live_copy_per_path() {
        let mut dormant = Folders::default();
        let mut vol = Directory::new(Arc::from(Path::new("/m")));
        vol.push("x", true, 0, 0);
        dormant.insert(Arc::new(vol));
        let away = build(vec![
            Directory::new(Arc::from(Path::new("/m"))),
            Directory::new(Arc::from(Path::new("/m/x"))),
        ]);
        dormant.join(away);
        assert_eq!(dormant.len(), 2, "two live /m");
    }
}

#[cfg(test)]
mod spilled {
    use super::*;

    // A run large enough to go to a mapped file reads back exactly as one
    // held in memory: paths, entries, names, lookups and fresh marks.

    fn listing(n: usize) -> Vec<Directory> {
        (0..n)
            .map(|i| {
                let mut d = Directory::new(Arc::from(
                    PathBuf::from(format!("/s/{i:06}/Leaf")).as_path(),
                ));
                for j in 0..(i % 5) {
                    d.push(&format!("File-{j}.Txt"), false, j as u64, 1_700_000_000);
                }
                d.id = i as u64;
                d
            })
            .collect()
    }

    fn left(folder: &Path) -> usize {
        std::fs::read_dir(folder).map_or(0, |r| r.count())
    }

    // A run kept whole, or a build given up, leaves no file behind.
    #[test]
    fn nothing_is_left_behind() {
        let _one = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        let folder = std::env::temp_dir().join(format!("bit-spill-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let run = build(listing((SPILL_AFTER + 2) * FOLDERS));
        spill_to(Some(folder.clone()));
        let same = run.filter(|_| true);
        {
            let mut b = RunBuilder::default();
            for d in listing((SPILL_AFTER + 2) * FOLDERS) {
                b.push(&d);
            }
        }
        spill_to(None);
        assert_eq!(same.folders(), run.folders());
        assert_eq!(left(&folder), 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_spilled_run_reads_as_one_in_memory() {
        let _one = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        let dirs = || {
            (0..(SPILL_AFTER + 8) * FOLDERS)
                .map(|i| {
                    let mut d = Directory::new(Arc::from(
                        PathBuf::from(format!("/s/{i:06}/Leaf")).as_path(),
                    ));
                    for j in 0..(i % 5) {
                        d.push(&format!("File-{j}.Txt"), j == 3, j as u64, 1_700_000_000);
                    }
                    d.id = i as u64;
                    d
                })
                .collect::<Vec<_>>()
        };
        let folder = std::env::temp_dir().join(format!("bit-spill-{}", std::process::id()));
        let held = build(dirs());
        spill_to(Some(folder.clone()));
        let mapped = build(dirs());
        spill_to(None);
        assert!(matches!(mapped.blocks[0].ids, Slab::Mapped(..)));
        assert_eq!(held.folders(), mapped.folders());
        assert_eq!(held.count(), mapped.count());
        let mut a = vec![];
        held.each(|f, p| {
            a.push((
                p.to_vec(),
                f.entries()
                    .iter()
                    .map(|e| f.name(e).into_owned())
                    .collect::<Vec<_>>(),
            ))
        });
        let mut b = vec![];
        mapped.each(|f, p| {
            b.push((
                p.to_vec(),
                f.entries()
                    .iter()
                    .map(|e| f.name(e).into_owned())
                    .collect::<Vec<_>>(),
            ))
        });
        assert!(a == b);
        let o = mapped.find_path(Path::new("/s/000123/Leaf")).unwrap();
        assert_eq!(mapped.id_at(o), 123);
        let folders = Folders::from_run(mapped, true);
        assert_eq!(folders.by_id(77).unwrap(), Path::new("/s/000077/Leaf"));
        folders.set_fresh(Path::new("/s/000077/Leaf"));
        assert_eq!(folders.fresh(Path::new("/s/000077/Leaf")), Some(true));
        let _ = std::fs::remove_dir_all(&folder);
    }

    // The trigrams of mapped blocks rule out blocks, and never one that
    // holds a match.
    #[test]
    fn mapped_blocks_are_passed_over_without_losing_matches() {
        use crate::{index::Snapshot, search::Query};
        let _turn = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        let mut seed = 88_172_645_463_325_252_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % n
        };
        let words = ["invoice", "Résumé", "日本", "atlas", "x", "Budget", "ab"];
        let dirs: Vec<Directory> = (0..4000)
            .map(|i| {
                let mut d = Directory::new(Arc::from(PathBuf::from(format!("/s/{i:06}"))));
                for _ in 0..150 {
                    let (a, b) = (words[next(7)], words[next(7)]);
                    // Some words in only a few blocks each.
                    let part = i / 200;
                    d.push(&format!("{a}{part}q{b}.pdf"), next(9) == 0, 1, 1);
                }
                d.push(&format!("only{i}here.txt"), false, 1, 1);
                d
            })
            .collect();
        let folder = std::env::temp_dir().join(format!("bit-grams-{}", std::process::id()));
        let held = build(dirs.iter().map(Directory::copy).collect());
        spill_to(Some(folder.clone()));
        let mapped = build(dirs);
        spill_to(None);
        assert!(held.blocks.iter().all(|b| b.grams.is_empty()));
        assert!(matches!(mapped.blocks[0].grams, Slab::Mapped(..)));
        let passed = |text: &str| {
            let needs = Needs::of([text.as_bytes()].into_iter());
            mapped.blocks.iter().filter(|b| needs.may_be_in(b)).count()
        };
        assert_eq!(passed("wholly absent"), 0);
        assert_eq!(passed("ab"), mapped.blocks.len());
        assert!((1..=4).contains(&passed("only1234here")));
        let (held, mapped) = (
            Arc::new(Snapshot::of_run(held)),
            Arc::new(Snapshot::of_run(mapped)),
        );
        for text in [
            "only1234here",
            "only77",
            "invoice7q",
            "résumé12qatlas",
            "日本3q",
            "本1",
            "q",
            "zzqx",
            "atlas ext:txt",
            "ext:txt 99here",
            "regex:^only12\\d+here",
            "-invoice only5",
            "x19qx path:0039",
        ] {
            let q = Query {
                text: text.into(),
                limit: 100,
                ..Query::default()
            };
            let a = q.search(held.clone(), || false).unwrap();
            let b = q.search(mapped.clone(), || false).unwrap();
            assert_eq!(a.total, b.total, "{text}");
            let paths = |r: &crate::search::Results| -> Vec<PathBuf> {
                (0..r.hits.len()).map(|i| r.path(i)).collect()
            };
            assert_eq!(paths(&a), paths(&b), "{text}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    // A reused file record keeps its number under a new sequence.
    #[test]
    fn ids_alike_in_their_low_half_are_told_apart() {
        let dirs = (0..300_u64)
            .map(|i| {
                let mut d = Directory::new(Arc::from(PathBuf::from(format!("/s/{i:03}"))));
                d.id = (i % 3 + 1) << 48 | (i / 3);
                d
            })
            .collect();
        let folders = Folders::from_run(build(dirs), true);
        for i in 0..300_u64 {
            let id = (i % 3 + 1) << 48 | (i / 3);
            assert_eq!(
                folders.by_id(id).unwrap(),
                PathBuf::from(format!("/s/{i:03}"))
            );
            assert!(!folders.has_id(id | 1 << 60));
        }
    }
}
