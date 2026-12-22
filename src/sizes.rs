//! What each folder takes in all: the size of every file at or beneath it,
//! added up from the index alone. Nothing here reads the disk.
//!
//! A folder's total is kept under a 64-bit hash of its path, sixteen bytes
//! a folder, in small sorted parts beside the blocks, which never change. A
//! change on disk replaces a listing, and the difference is added to every
//! folder above it, so only the parts holding those are made again. Whoever
//! holds an earlier table still reads it whole.
use crate::{
    folders::{Block, Paths, Run},
    index::{Entry, Kind, Snapshot},
};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

/// Where everything indexed adds up, above every location.
const TOP: u64 = 0x9e37_79b9_7f4a_7c15;

// Folders in a part when the table is laid out, and the most it may grow to
// on average before it is laid out again.
const PART: usize = 256;

// Fold a 128-bit product back into 64 bits, so every bit counts everywhere.
fn mix(a: u64, b: u64) -> u64 {
    let wide = u128::from(a) * u128::from(b);
    wide as u64 ^ (wide >> 64) as u64
}

/// The hash of the folder `name` in the folder hashed as `above`.
fn beneath(above: u64, name: &[u8]) -> u64 {
    let mut hash = above;
    for eight in name.chunks(8) {
        let mut word = [0; 8];
        word[..eight.len()].copy_from_slice(eight);
        hash = mix(
            hash ^ u64::from_le_bytes(word) ^ 0xa076_1d64_78bd_642f,
            0xe703_7ed1_a0b4_28db,
        );
    }
    mix(hash ^ name.len() as u64, 0x8ebc_6af0_9c88_c6e3)
}

fn separator(b: u8) -> bool {
    b == b'/' || (cfg!(windows) && b == b'\\')
}

fn hash_of(path: &[u8]) -> u64 {
    path.split(|&b| separator(b))
        .filter(|part| !part.is_empty())
        .fold(TOP, beneath)
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Slot {
    key: u64,
    bytes: u64,
}

/// The totals of every folder of one state of the index.
#[derive(Clone)]
pub struct Totals {
    // Slots in order of their keys. A part holds those whose key starts with
    // its number, so there is always a power of two of them.
    parts: Vec<Arc<[Slot]>>,
    count: usize,
}

impl Totals {
    // `slots` in order of their keys, each key once.
    fn laid_out(count: usize, slots: impl Iterator<Item = Slot>) -> Self {
        let parts = (count / PART).next_power_of_two();
        let mut all = Vec::with_capacity(parts);
        let mut slots = slots.peekable();
        let mut part = vec![];
        for n in 0..parts {
            while let Some(s) = slots.next_if(|s| place(s.key, parts) == n) {
                part.push(s);
            }
            all.push(Arc::from(part.as_slice()));
            part.clear();
        }
        Self { parts: all, count }
    }

    fn get(&self, key: u64) -> Option<u64> {
        let part = &*self.parts[place(key, self.parts.len())];
        if part.is_empty() {
            return None;
        }
        // Hashes lie evenly, so where one is can be told within a few.
        let rest = key << self.parts.len().ilog2();
        let guess = ((u128::from(rest) * part.len() as u128) >> 64) as usize;
        let slot = if part[guess].key < key {
            part[guess..].iter().find(|s| s.key >= key)
        } else {
            part[..=guess].iter().rev().find(|s| s.key <= key)
        }?;
        (slot.key == key).then_some(slot.bytes)
    }

    /// Everything indexed.
    pub fn all(&self) -> u64 {
        self.get(TOP).unwrap_or(0)
    }

    /// What the folder at `path` takes, or None when it is not indexed, as
    /// one that is excluded or cannot be read is not.
    pub fn folder(&self, path: &Path) -> Option<u64> {
        self.get(hash_of(path.as_os_str().as_encoded_bytes()))
    }

    /// Folders with a total.
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Memory the table takes.
    pub fn memory(&self) -> usize {
        self.count * size_of::<Slot>() + self.parts.len() * (16 + size_of::<Arc<[Slot]>>())
    }

    // Add up every live folder of `runs`.
    fn of(runs: &[Run]) -> Self {
        let blocks: Vec<(&Run, usize)> = runs
            .iter()
            .flat_map(|run| (0..run.blocks().len()).map(move |b| (run, b)))
            .collect();
        let folders: usize = runs.iter().map(Run::folders).sum();
        // Beside its folders each block tells of the few above its first.
        let mut all: Vec<Slot> = Vec::with_capacity(folders + folders / 8 + 64);
        let threads = crate::system::cores();
        for some in blocks.chunks(threads * 8) {
            let told = crate::system::spread(some, threads, |&(run, b)| {
                let (block, start) = (&*run.blocks()[b], run.start(b));
                let mut slots = Vec::with_capacity(block.len() + 32);
                let live = (0..block.len()).filter(|&i| !run.dead(start + i));
                tally(block, live, |key, bytes, _| slots.push(Slot { key, bytes }));
                slots
            });
            told.iter().for_each(|slots| all.extend_from_slice(slots));
        }
        all.sort_unstable_by_key(|s| s.key);
        all.dedup_by(|next, kept| {
            let same = next.key == kept.key;
            if same {
                kept.bytes = kept.bytes.wrapping_add(next.bytes);
            }
            same
        });
        Self::laid_out(all.len(), all.iter().copied())
    }

    // The table once these changes are made, in order of their keys.
    fn with(&self, changes: &[Change]) -> Self {
        let mut next = self.clone();
        let mut at = 0;
        while at < changes.len() {
            let n = place(changes[at].key, self.parts.len());
            let here = changes[at..].partition_point(|c| place(c.key, self.parts.len()) == n);
            let mut news = changes[at..at + here].iter().peekable();
            let mut part = Vec::with_capacity(self.parts[n].len() + here);
            for slot in self.parts[n].iter() {
                while let Some(c) = news.next_if(|c| c.key < slot.key) {
                    part.extend(c.applied(None));
                }
                match news.next_if(|c| c.key == slot.key) {
                    Some(c) => part.extend(c.applied(Some(slot.bytes))),
                    None => part.push(*slot),
                }
            }
            part.extend(news.filter_map(|c| c.applied(None)));
            next.count = next.count + part.len() - self.parts[n].len();
            next.parts[n] = part.into();
            at += here;
        }
        if next.count > next.parts.len() * PART * 4 {
            let slots = next.parts.iter().flat_map(|p| p.iter().copied());
            return Self::laid_out(next.count, slots);
        }
        next
    }
}

// The part of `parts` a key goes in.
fn place(key: u64, parts: usize) -> usize {
    // Shifted twice, since a shift by all 64 bits is none.
    (key >> 1 >> (63 - parts.ilog2())) as usize
}

struct Change {
    key: u64,
    // Added as if signed: what leaves is what comes, taken from zero.
    bytes: u64,
    // Whether the folder itself came, went, or stayed.
    there: i32,
}

impl Change {
    fn applied(&self, before: Option<u64>) -> Option<Slot> {
        let bytes = before.unwrap_or(0).wrapping_add(self.bytes);
        let keep = match before {
            // One that went takes its place along, unless something of it is
            // still held.
            Some(_) => self.there >= 0 || bytes != 0,
            None => self.there > 0 || self.bytes != 0,
        };
        keep.then_some(Slot {
            key: self.key,
            bytes,
        })
    }
}

/// Tell `each` what these folders of a block, given in order, add to their
/// own totals and to those of every folder above them, each folder once.
/// The last says whether it is one of these folders itself.
fn tally(
    block: &Block,
    folders: impl Iterator<Item = usize>,
    mut each: impl FnMut(u64, u64, bool),
) {
    // The folders the last path leads through.
    struct Level {
        end: usize,
        key: u64,
        bytes: u64,
        own: bool,
    }
    let level = |end, key| Level {
        end,
        key,
        bytes: 0,
        own: false,
    };
    let mut open = vec![level(0, TOP)];
    let mut close = |open: &mut Vec<Level>| {
        let done = open.pop().unwrap();
        each(done.key, done.bytes, done.own);
        if let Some(above) = open.last_mut() {
            above.bytes = above.bytes.wrapping_add(done.bytes);
        }
    };
    let mut last: Vec<u8> = vec![];
    block.paths_of(folders, |i, path| {
        let same = last.iter().zip(path).take_while(|(a, b)| a == b).count();
        // Shut the folders this one is not in.
        while open.last().is_some_and(|l| {
            l.end > same || (l.end > 0 && path.get(l.end).is_some_and(|&b| !separator(b)))
        }) {
            close(&mut open);
        }
        let mut at = open.last().unwrap().end;
        while at < path.len() {
            let part = path[at..].iter().position(|&b| !separator(b));
            let Some(from) = part.map(|n| at + n) else {
                break;
            };
            let end = path[from..]
                .iter()
                .position(|&b| separator(b))
                .map_or(path.len(), |n| from + n);
            let key = beneath(open.last().unwrap().key, &path[from..end]);
            open.push(level(end, key));
            at = end;
        }
        let here = open.last_mut().unwrap();
        here.own = true;
        here.bytes = block
            .entries(i)
            .iter()
            .filter(|e| e.kind() != Kind::Folder)
            .fold(here.bytes, |sum, e| sum.wrapping_add(e.size()));
        last.clear();
        last.extend_from_slice(path);
    });
    while !open.is_empty() {
        close(&mut open);
    }
}

// The folders of a block that are in one state of the index and not in the
// other.
struct Turned<'a> {
    block: &'a Block,
    folders: Vec<usize>,
    came: bool,
}

// What changed between two states: only blocks one of them lacks, and those
// where other folders are marked dead, are looked at.
fn turned<'a>(old: &'a [Run], new: &'a [Run]) -> Vec<Turned<'a>> {
    let live = |run: &Run, b: usize| -> Vec<usize> {
        let start = run.start(b);
        (0..run.blocks()[b].len())
            .filter(|&i| !run.dead(start + i))
            .collect()
    };
    let mut before: HashMap<*const Block, (&Run, usize)> = old
        .iter()
        .flat_map(|run| {
            let blocks = run.blocks().iter().enumerate();
            blocks.map(move |(b, block)| (Arc::as_ptr(block), (run, b)))
        })
        .collect();
    let mut all = vec![];
    let mut add = |block, folders: Vec<usize>, came| {
        if !folders.is_empty() {
            all.push(Turned {
                block,
                folders,
                came,
            });
        }
    };
    for run in new {
        for (b, block) in run.blocks().iter().enumerate() {
            let Some((was, o)) = before.remove(&Arc::as_ptr(block)) else {
                add(block, live(run, b), true);
                continue;
            };
            let (there, here) = (was.start(o), run.start(b));
            if was.same_dead(there, run, here, block.len()) {
                continue;
            }
            let (mut came, mut went) = (vec![], vec![]);
            for i in 0..block.len() {
                match (was.dead(there + i), run.dead(here + i)) {
                    (true, false) => came.push(i),
                    (false, true) => went.push(i),
                    _ => {}
                }
            }
            add(block, came, true);
            add(block, went, false);
        }
    }
    // In their order, so that the work is the same each time.
    for run in old {
        for (b, block) in run.blocks().iter().enumerate() {
            if before.contains_key(&Arc::as_ptr(block)) {
                add(block, live(run, b), false);
            }
        }
    }
    all
}

/// The totals of an index as it changes, shared by all its snapshots.
#[derive(Default)]
pub struct Sizes {
    latest: Mutex<Option<Arc<Totals>>>,
    // The runs `latest` is of.
    held: Mutex<Vec<Run>>,
}

impl Sizes {
    /// The totals as last added up, for showing. None until someone has
    /// asked for them with `at`.
    pub fn latest(&self) -> Option<Arc<Totals>> {
        self.latest.lock().unwrap().clone()
    }

    /// The totals of exactly this snapshot: added up the first time, and
    /// from then on brought along by what has changed since. None while a
    /// first scan has yet to find everything.
    pub fn at(&self, snapshot: &Snapshot) -> Option<Arc<Totals>> {
        if snapshot.scanning && !snapshot.restored {
            return None;
        }
        let mut held = self.held.lock().unwrap();
        let latest = self.latest();
        // None when nothing that counts has changed.
        let next = match &latest {
            None => Some(Totals::of(&snapshot.runs)),
            Some(before) => {
                let all = turned(&held, &snapshot.runs);
                let folders: usize = all.iter().map(|t| t.folders.len()).sum();
                let live: usize = snapshot.runs.iter().map(Run::folders).sum();
                if folders > live {
                    // As when every run became one: no more work afresh.
                    Some(Totals::of(&snapshot.runs)).filter(|now| now.parts != before.parts)
                } else {
                    let changes = changes(&all);
                    (!changes.is_empty()).then(|| before.with(&changes))
                }
            }
        };
        *held = snapshot.runs.clone();
        let Some(next) = next else {
            return latest;
        };
        let next = Some(Arc::new(next));
        self.latest.lock().unwrap().clone_from(&next);
        next
    }
}

fn changes(all: &[Turned<'_>]) -> Vec<Change> {
    let mut changes: Vec<Change> = vec![];
    for t in all {
        let sign = if t.came { 1 } else { -1 };
        tally(t.block, t.folders.iter().copied(), |key, bytes, own| {
            changes.push(Change {
                key,
                bytes: if t.came { bytes } else { bytes.wrapping_neg() },
                there: if own { sign } else { 0 },
            });
        });
    }
    changes.sort_unstable_by_key(|c| c.key);
    changes.dedup_by(|next, kept| {
        let same = next.key == kept.key;
        if same {
            kept.bytes = kept.bytes.wrapping_add(next.bytes);
            kept.there += next.there;
        }
        same
    });
    // A folder read again to the same end is no change.
    changes.retain(|c| c.bytes != 0 || c.there != 0);
    changes
}

/// Totals of the folders one block lists, asked for in the order they are
/// kept or near it.
pub(crate) struct Listed<'a> {
    totals: &'a Totals,
    block: &'a Block,
    // The folder last asked about, by its entries, its hash once that is
    // needed, and what it takes, or none where that no longer matters.
    entries: std::ops::Range<usize>,
    folder: usize,
    key: Option<u64>,
    all: Option<u64>,
    // The path of a folder ruled out with everything beneath it.
    cut: Option<Vec<u8>>,
    // Its path, and where the next one is read.
    path: Vec<u8>,
    walk: Option<Paths<'a>>,
    name: Vec<u8>,
}

impl<'a> Listed<'a> {
    pub(crate) fn new(totals: &'a Totals, block: &'a Block) -> Self {
        Self {
            totals,
            block,
            entries: 0..0,
            folder: 0,
            key: None,
            all: None,
            cut: None,
            path: vec![],
            walk: None,
            name: vec![],
        }
    }

    // Go to the folder that lists entry `e`.
    fn enter(&mut self, e: usize) {
        if !self.entries.contains(&e) {
            let before = self.folder;
            self.folder = if e >= self.entries.end {
                self.block.holder_after(self.folder, e)
            } else {
                self.block.holder(e)
            };
            self.entries = self.block.range(self.folder);
            // The next few paths are read on from the last one.
            match &mut self.walk {
                Some(walk) if (1..8).contains(&self.folder.wrapping_sub(before)) => {
                    for _ in before..self.folder {
                        walk.next_into(&mut self.path);
                    }
                }
                walk => *walk = Some(self.block.paths_after(self.folder, &mut self.path)),
            }
            let cut = self.cut.as_ref();
            if cut.is_some_and(|cut| crate::folders::within(&self.path, cut)) {
                (self.key, self.all) = (None, Some(0));
            } else {
                let key = hash_of(&self.path);
                (self.key, self.all) = (Some(key), self.totals.get(key));
            }
        }
    }

    /// The most the folder at entry `e` can take, which is what the folder
    /// listing it does.
    pub(crate) fn most(&mut self, e: usize) -> Option<u64> {
        self.enter(e);
        self.all
    }

    /// Say that nothing in the folder just asked about matters any more, nor
    /// anything beneath it. `most` is none for all of that from now on.
    pub(crate) fn rule_out(&mut self) {
        if self.all != Some(0) {
            self.all = Some(0);
            self.cut = Some(self.path.clone());
        }
    }

    /// What the folder at entry `e` of the block takes.
    pub(crate) fn of(&mut self, e: usize) -> Option<u64> {
        self.enter(e);
        let key = *self.key.get_or_insert_with(|| hash_of(&self.path));
        let entry: &Entry = &self.block.entries[e];
        crate::index::spell(&self.block.names, entry, &mut self.name);
        self.totals.get(beneath(key, &self.name))
    }
}
