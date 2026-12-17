//! Immutable per-directory blocks let searches keep reading while a folder changes.
use crate::{
    ntfs::{self, Volume},
    store::{self, Cursor, Keyed},
    system::{self, Stamp, spread},
    watch::{self, Watcher},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub roots: Vec<PathBuf>,
    pub hidden: bool,
    #[serde(default)]
    pub excluded: Vec<PathBuf>,
}

impl Settings {
    /// The same settings with every folder under the spelling it is known by.
    pub fn spelled(mut self) -> Self {
        for path in self.roots.iter_mut().chain(&mut self.excluded) {
            *path = real(path);
        }
        self
    }

    pub fn allows(&self, path: &Path) -> bool {
        self.roots.iter().any(|p| path.starts_with(p))
            && !self.excluded.iter().any(|p| path.starts_with(p))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Other,
    Folder,
    Document,
    Image,
    Video,
    Audio,
    Archive,
    Code,
}

impl Kind {
    const ALL: [Kind; 8] = [
        Kind::Other,
        Kind::Folder,
        Kind::Document,
        Kind::Image,
        Kind::Video,
        Kind::Audio,
        Kind::Archive,
        Kind::Code,
    ];

    pub fn of(name: &str) -> Self {
        match name.rsplit_once('.').map(|p| p.1).unwrap_or("") {
            "txt" | "pdf" | "md" | "rtf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx"
            | "csv" | "pages" | "numbers" | "key" | "odt" | "ods" | "epub" => Self::Document,
            "jpg" | "jpeg" | "png" | "gif" | "avif" | "webp" | "tif" | "tiff" | "heic" | "svg"
            | "bmp" | "ico" | "psd" | "raw" | "dng" => Self::Image,
            "mov" | "mp4" | "mkv" | "webm" | "wmv" | "avi" | "m4v" | "mpeg" => Self::Video,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "aiff" => Self::Audio,
            "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "tgz" => Self::Archive,
            "rs" | "py" | "js" | "ts" | "go" | "java" | "cpp" | "c" | "h" | "cs" | "rb"
            | "swift" | "kt" | "css" | "html" | "json" | "toml" | "yaml" | "sh" | "tsx" | "jsx"
            | "vue" => Self::Code,
            _ => Self::Other,
        }
    }
}

// 16 bytes. A name lives in the parent block, so the index never needs an
// allocation or a full path per result. Sizes up to 256 TiB and times in
// whole seconds from 1970 to 2106 are kept exactly; beyond, they saturate.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub(crate) start: u32,
    time: u32,
    low: u32,
    high: u16,
    // The folded name's length, the kind, and how its own spelling is kept.
    bits: u16,
}

// How a name's spelling differs from its folded form, kept after it.
// Lower case as folded: nothing.
pub(crate) const PLAIN: u8 = 0;
// Plain letters in other cases: one bit per byte, seven to a byte.
pub(crate) const MASK: u8 = 1;
// Anything else: the name as given, then a NUL.
pub(crate) const ORIGINAL: u8 = 2;
// Plain letters with only the first one capital: nothing.
pub(crate) const TITLE: u8 = 3;

const LEN: u16 = 0x7ff;

impl Entry {
    pub(crate) fn new(
        start: usize,
        len: usize,
        kind: Kind,
        case: u8,
        size: u64,
        modified: i64,
    ) -> Self {
        let size = size.min((1 << 48) - 1);
        Self {
            start: u32::try_from(start).expect("directory name block exceeds 4 GiB"),
            time: modified.clamp(0, i64::from(u32::MAX)) as u32,
            low: size as u32,
            high: (size >> 32) as u16,
            bits: u16::try_from(len)
                .ok()
                .filter(|&l| l <= LEN)
                .expect("oversize filename")
                | (kind as u16) << 11
                | u16::from(case) << 14,
        }
    }
    pub fn size(&self) -> u64 {
        u64::from(self.low) | u64::from(self.high) << 32
    }
    /// Seconds since 1970.
    pub fn modified(&self) -> i64 {
        i64::from(self.time)
    }
    pub fn kind(&self) -> Kind {
        Kind::ALL[usize::from(self.bits >> 11 & 7)]
    }
    pub(crate) fn len(&self) -> usize {
        usize::from(self.bits & LEN)
    }
    pub(crate) fn case(&self) -> u8 {
        (self.bits >> 14) as u8
    }
}

// Bytes of case mask after a plain name of `len` bytes.
pub(crate) fn mask_len(len: usize) -> usize {
    len.div_ceil(7)
}

pub struct Directory {
    pub path: Arc<Path>,
    pub entries: Vec<Entry>,
    pub(crate) names: String,
    // Inode or NTFS file reference. Sorting by it revisits folders in
    // roughly the order they lie on a disk.
    pub(crate) id: u64,
    // When the listing last changed, or 0 if that cannot be relied on.
    pub(crate) stamp: i64,
    // Read from the filesystem by this process, not restored from a file.
    pub(crate) fresh: AtomicBool,
    // Which pairs of adjacent bytes occur in the folded names, hashed to
    // 128 bits. A search skips a folder lacking a pair of its term.
    pub(crate) pairs: [u64; 2],
}

/// A name as search compares it: lower case, with a final sigma as any
/// other. Rust lowercases a capital sigma at the end of a word to ς but a
/// lone one, as typed into the search, to σ; folded alike, they meet.
pub fn fold(text: &str) -> String {
    text.to_lowercase().replace('ς', "σ")
}

/// The 128-bit set of adjacent byte pairs in `bytes`. A set bit may stand
/// for several pairs, so it can only rule a folder out, never in wrongly.
pub(crate) fn pairs(bytes: &[u8]) -> [u64; 2] {
    let mut set = [0; 2];
    for w in bytes.windows(2) {
        // Multiplicative hashing: the top seven bits of the product.
        let h = (u32::from(w[0]) | u32::from(w[1]) << 8).wrapping_mul(0x9E37_79B1) >> 25;
        set[(h >> 6) as usize] |= 1 << (h & 63);
    }
    set
}

impl Directory {
    pub fn new(path: Arc<Path>) -> Self {
        Self {
            path,
            entries: vec![],
            names: String::new(),
            id: 0,
            stamp: 0,
            fresh: AtomicBool::new(true),
            pairs: [0; 2],
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.stamp == other.stamp
            && self.names == other.names
            && self.entries == other.entries
    }

    pub fn folded(&self, e: &Entry) -> &str {
        let start = e.start as usize;
        &self.names[start..start + e.len()]
    }

    /// The name as the filesystem spells it.
    pub fn name(&self, e: &Entry) -> std::borrow::Cow<'_, str> {
        let folded = self.folded(e);
        let after = &self.names.as_bytes()[e.start as usize + e.len()..];
        match e.case() {
            PLAIN => folded.into(),
            TITLE => {
                let mut name = folded.to_owned();
                name[..1].make_ascii_uppercase();
                name.into()
            }
            MASK => {
                let mut name = folded.as_bytes().to_vec();
                for (i, byte) in name.iter_mut().enumerate() {
                    if after[i / 7] >> (i % 7) & 1 != 0 {
                        byte.make_ascii_uppercase();
                    }
                }
                // Only ASCII letters changed case.
                String::from_utf8(name).unwrap().into()
            }
            _ => {
                // File names cannot contain NUL.
                let end = memchr::memchr(0, after).unwrap();
                std::str::from_utf8(&after[..end]).unwrap().into()
            }
        }
    }

    /// Add a name. Only its folded form is searched; its own spelling,
    /// where different, is kept after it as compactly as it allows.
    pub fn push(&mut self, name: &str, folder: bool, size: u64, modified: i64) {
        let start = self.names.len();
        let case = if name.is_ascii() {
            self.names.push_str(name);
            self.names[start..].make_ascii_lowercase();
            let bytes = name.as_bytes();
            let upper = bytes.iter().filter(|b| b.is_ascii_uppercase()).count();
            match upper {
                0 => PLAIN,
                1 if bytes[0].is_ascii_uppercase() => TITLE,
                _ => MASK,
            }
        } else {
            let folded = fold(name);
            self.names.push_str(&folded);
            if folded == name { PLAIN } else { ORIGINAL }
        };
        let len = self.names.len() - start;
        let folded = &self.names[start..];
        let [a, b] = pairs(folded.as_bytes());
        self.pairs[0] |= a;
        self.pairs[1] |= b;
        let kind = if folder {
            Kind::Folder
        } else {
            Kind::of(folded)
        };
        self.entries
            .push(Entry::new(start, len, kind, case, size, modified));
        match case {
            MASK => {
                for chunk in name.as_bytes().chunks(7) {
                    let bits = chunk
                        .iter()
                        .enumerate()
                        .fold(0_u8, |m, (i, b)| m | u8::from(b.is_ascii_uppercase()) << i);
                    self.names.push(char::from(bits));
                }
            }
            ORIGINAL => {
                self.names.push_str(name);
                self.names.push('\0');
            }
            _ => {}
        }
    }

    // Resolve a batch of file events from their final state. A rename can
    // generate create, write and delete notifications for the same name.
    // Return None to fall back to enumeration for a directory change, an
    // ambiguous event, or a large burst. Never read file contents.
    fn patch_files(&self, changes: &HashSet<String>, settings: &Settings) -> Option<Directory> {
        // A burst large next to the folder is cheaper to list again. One
        // that is small next to it is not, however many names it brings,
        // or a folder that keeps growing would be listed in full each time.
        if changes.is_empty() || (changes.len() > 128 && changes.len() * 2 > self.entries.len()) {
            return None;
        }
        let stamp = system::stamp(&self.path).filter(|s| s.id == self.id)?;
        // On case-insensitive volumes two paths from a case-only rename
        // can both resolve to the new file. Enumerate to get its actual name.
        if cfg!(any(windows, target_os = "macos")) && changes.len() > 1 {
            let mut folded = HashSet::new();
            if changes.iter().any(|n| !folded.insert(fold(n))) {
                return None;
            }
        }
        let mut updates = Vec::with_capacity(changes.len());
        for name in changes {
            let meta = match fs::symlink_metadata(self.path.join(name)) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if meta.is_dir() {
                return None;
            }
            if is_visible(&meta, settings.hidden) {
                updates.push((name, meta.len(), modified(&meta)));
            }
        }

        // Copy untouched spans verbatim, without looking up sibling metadata
        // or normalizing their names again. Old readers keep their snapshot.
        let mut next = Directory::new(self.path.clone());
        next.id = self.id;
        // Events account for the listing only while the folder's own time
        // stands still. Once it moves, the next launch reads the folder again.
        next.stamp = if stamp.time == self.stamp {
            self.stamp
        } else {
            0
        };
        next.fresh = AtomicBool::new(self.fresh.load(Ordering::Relaxed));
        // What the old names held covers those kept; new names add theirs.
        next.pairs = self.pairs;
        next.entries
            .reserve_exact(self.entries.len() + updates.len());
        let extra: usize = updates.iter().map(|(name, _, _)| name.len() * 2 + 1).sum();
        next.names.reserve_exact(self.names.len() + extra);
        let single = if changes.len() == 1 {
            changes.iter().next()
        } else {
            None
        };
        for (i, e) in self.entries.iter().enumerate() {
            let name = self.name(e);
            if single.map_or_else(|| changes.contains(&*name), |s| *s == name) {
                if e.kind() == Kind::Folder {
                    return None;
                }
                continue;
            }
            let end = self
                .entries
                .get(i + 1)
                .map_or(self.names.len(), |n| n.start as usize);
            let mut kept = *e;
            kept.start = next.names.len() as u32;
            next.entries.push(kept);
            next.names.push_str(&self.names[e.start as usize..end]);
        }
        for (name, size, time) in updates {
            next.push(name, false, size, time);
        }
        next.entries.shrink_to_fit();
        next.names.shrink_to_fit();
        Some(next)
    }

    pub(crate) fn folders(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.entries
            .iter()
            .filter(|e| e.kind() == Kind::Folder)
            .map(|e| self.path.join(&*self.name(e)))
    }
}

fn is_visible(meta: &fs::Metadata, _hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if !_hidden && meta.file_attributes() & 2 != 0 {
            return false;
        }
    }
    // A link is neither. A cloud or compressed system file, though it
    // carries link data on Windows, is the ordinary file it looks like.
    meta.is_file() || meta.is_dir()
}

fn modified(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs() as i64)
}

// Returns whether the entry listed is a folder.
fn add(
    dir: &mut Directory,
    file: &fs::DirEntry,
    excluded: &[&std::ffi::OsStr],
    settings: &Settings,
    skipped: &mut usize,
) -> bool {
    let os_name = file.file_name();
    // Do not offer an action on a different path via lossy UTF-8 conversion.
    let Some(name) = os_name.to_str() else {
        *skipped += 1;
        return false;
    };
    if (!settings.hidden && name.starts_with('.')) || excluded.contains(&os_name.as_os_str()) {
        return false;
    }
    let Ok(meta) = file.metadata() else {
        *skipped += 1;
        return false;
    };
    let listed = is_visible(&meta, settings.hidden);
    if listed {
        dir.push(name, meta.is_dir(), meta.len(), modified(&meta));
    }
    listed && meta.is_dir()
}

// Returns the listing and, for each folder in it, where that folder lies on
// the disk when the listing itself says so.
fn read(
    path: Arc<Path>,
    stamp: &Stamp,
    settings: &Settings,
    skipped: &mut usize,
    stop: &AtomicBool,
) -> io::Result<(Directory, Vec<u64>)> {
    let mut dir = Directory::new(path.clone());
    let mut folders = vec![];
    dir.id = stamp.id;
    dir.stamp = stamp.time;
    // Filter exclusions once per directory, avoiding full paths in the file loop.
    let excluded: Vec<_> = settings
        .excluded
        .iter()
        .filter(|p| p.parent() == Some(path.as_ref()))
        .filter_map(|p| p.file_name())
        .collect();
    #[cfg(unix)]
    let mut listed = Vec::new();
    for item in fs::read_dir(&path)? {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(file) = item else {
            *skipped += 1;
            continue;
        };
        #[cfg(unix)]
        listed.push((std::os::unix::fs::DirEntryExt::ino(&file), file));
        #[cfg(not(unix))]
        if add(&mut dir, &file, &excluded, settings, skipped) {
            folders.push(0);
        }
    }
    // Each name needs its inode for a size and date. Inode tables lie in
    // number order, so asking in that order sweeps a disk head one way
    // instead of seeking back and forth in the order names hash to.
    #[cfg(unix)]
    {
        listed.sort_unstable_by_key(|f| f.0);
        for (inode, file) in &listed {
            if add(&mut dir, file, &excluded, settings, skipped) {
                folders.push(*inode);
            }
        }
    }
    dir.entries.shrink_to_fit();
    dir.names.shrink_to_fit();
    Ok((dir, folders))
}

#[derive(Default)]
pub struct Snapshot {
    pub dirs: Vec<Arc<Directory>>,
    pub count: usize,
    pub scanning: bool,
    pub skipped: usize,
    pub watch_failed: bool,
    /// Results came from the saved index and are being checked against the disk.
    pub restored: bool,
    /// Change journal positions this state is exact for.
    pub cursors: Vec<Cursor>,
    /// Saved folders of locations that are not there now, such as an
    /// unplugged drive. They are kept, unsearched, for when it returns.
    pub dormant: Vec<Arc<Directory>>,
}

// Record numbers order an NTFS file table. The top 16 bits count reuse.
const RECORD: u64 = (1 << 48) - 1;
const TICK: Duration = Duration::from_millis(500);
const PROGRESS: Duration = Duration::from_millis(400);
// Longer than Windows keeps a changed file record in memory before writing it.
const LAG: Duration = Duration::from_secs(300);
const PATIENCE: Duration = Duration::from_secs(3);
// How often an idle index looks whether its locations are where they were.
const LOOK: Duration = Duration::from_secs(5);

// Folders waiting to be read. They are taken in the order they lie on the
// disk, turning back only at the end, as a lift serves floors. A mechanical
// disk then sweeps across once instead of seeking between folders in the
// order they happened to be found.
#[derive(Default)]
struct Queue {
    waiting: BTreeMap<(u64, u64), PathBuf>,
    at: u64,
    pushed: u64,
}

impl Queue {
    // Position 0 stands for unknown and is served in arrival order.
    fn push(&mut self, id: u64, path: PathBuf) {
        self.pushed += 1;
        self.waiting.insert((id & RECORD, self.pushed), path);
    }
    fn pop(&mut self) -> Option<PathBuf> {
        let ahead = self.waiting.range((self.at, 0)..).next();
        let key = *ahead.or_else(|| self.waiting.iter().next())?.0;
        self.at = key.0;
        self.waiting.remove(&key)
    }
}

struct Tree {
    dirs: HashMap<Arc<Path>, Arc<Directory>, Keyed>,
    watcher: Option<Watcher>,
    skipped: usize,
    watch_failed: bool,
    // Folders by NTFS file reference, kept only while a change journal
    // reports changes that way.
    ids: Option<HashMap<u64, Arc<Path>, Keyed>>,
    // Whether a filesystem keeps folder times current, asked once each.
    // None for one that is not to be indexed at all.
    dated: Mutex<HashMap<u64, Option<bool>>>,
    // Folders that could not be read, each counted as skipped once however
    // often it is tried again.
    closed: HashSet<Arc<Path>>,
    count: usize,
}

impl Tree {
    // Returns the path a folder has left when it turns up at a new one.
    // What is held there describes nothing any more, and whatever sits
    // there now has yet to be read.
    fn insert(&mut self, dir: Arc<Directory>) -> Option<Arc<Path>> {
        let mut left = None;
        if let Some(ids) = &mut self.ids
            && let Some(was) = ids.insert(dir.id, dir.path.clone())
            && was != dir.path
            && self.dirs.get(&was).is_some_and(|d| d.id == dir.id)
        {
            self.remove(&was);
            left = Some(was);
        }
        self.count += dir.entries.len();
        if let Some(old) = self.dirs.insert(dir.path.clone(), dir.clone()) {
            self.count -= old.entries.len();
            if old.id != dir.id {
                self.forget(&old);
            }
        }
        left
    }
    fn forget(&mut self, dir: &Directory) {
        if let Some(ids) = &mut self.ids
            && ids.get(&dir.id).is_some_and(|p| *p == dir.path)
        {
            ids.remove(&dir.id);
        }
    }
    fn remove(&mut self, path: &Path) -> bool {
        let Some(dir) = self.dirs.remove(path) else {
            return false;
        };
        self.count -= dir.entries.len();
        self.forget(&dir);
        // Linux keeps watching a folder moved out of the tree under its old
        // name. Elsewhere a watch covers a location and is let go with it.
        #[cfg(target_os = "linux")]
        if let Some(w) = &self.watcher {
            w.unwatch(path);
        }
        for child in dir.folders() {
            self.remove(&child);
        }
        true
    }
    // Take in what `load` found. Returns whether anything a search or the
    // saved index holds has changed.
    fn apply(
        &mut self,
        path: Arc<Path>,
        had: bool,
        watch: Option<bool>,
        loaded: Loaded,
        pending: &mut Queue,
        settings: &Settings,
    ) -> bool {
        let old = self.dirs.get(&path).cloned();
        // Removed with the folder that held it while this one was being read.
        let orphan = had && old.is_none();
        let (read, skipped) = match loaded {
            Loaded::Read(read, skipped) if !orphan => (read, skipped),
            Loaded::Kept if !orphan => {
                self.watch_failed |= watch == Some(false);
                return false;
            }
            _ => {
                // On Linux, removing the folder lets its watch go.
                #[cfg(not(target_os = "linux"))]
                if watch.is_some()
                    && let Some(w) = &self.watcher
                {
                    w.unwatch(&path);
                }
                if !orphan && settings.roots.iter().any(|p| p == path.as_ref()) {
                    self.skipped += 1;
                }
                return self.remove(&path);
            }
        };
        self.skipped += skipped;
        match read {
            Ok((dir, ids)) => {
                // A folder that cannot be listed cannot be watched either,
                // and says nothing about watching the rest.
                self.watch_failed |= watch == Some(false);
                if !self.closed.is_empty() {
                    self.closed.remove(&path);
                }
                // Preserve native enumeration order and avoid building a hash
                // table of paths on the initial walk. Only a rescan needs a diff.
                let same = old.as_ref().filter(|previous| previous.same(&dir));
                let mut gone: HashSet<_> = match &old {
                    Some(previous) if same.is_none() => previous.folders().collect(),
                    _ => HashSet::new(),
                };
                // Where folders are known by reference, a different one under
                // the same name is another folder. A journal says nothing of
                // what lay beneath the old one, so none of it carries over.
                if self.ids.is_some() && old.as_ref().is_some_and(|previous| previous.id != dir.id)
                {
                    for child in gone.drain() {
                        self.remove(&child);
                    }
                }
                for (child, id) in dir.folders().zip(ids) {
                    // A folder carries over where it was listed before and
                    // is still held. Anything else is read.
                    let listed = same.is_some() || gone.remove(&child);
                    if !listed || !self.dirs.contains_key(child.as_path()) {
                        pending.push(id, child);
                    }
                }
                for child in gone {
                    self.remove(&child);
                }
                if let Some(previous) = same {
                    previous.fresh.store(true, Ordering::Relaxed);
                    return false;
                }
                if let Some(left) = self.insert(Arc::new(dir)) {
                    pending.push(0, left.to_path_buf());
                }
                true
            }
            Err(e) => {
                self.skipped += usize::from(self.closed.insert(path.clone()));
                // On Windows a folder that is there but may not be listed
                // keeps what was known of it. The file table can know more
                // than a listing is allowed to.
                if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied && old.is_some() {
                    return false;
                }
                self.remove(&path)
            }
        }
    }
}

// What reading one folder came to, before the index takes it in.
enum Loaded {
    // No longer a folder that may be indexed.
    Gone,
    // The saved listing still stands.
    Kept,
    // A new listing, or why there is none, and the names passed over.
    Read(io::Result<(Directory, Vec<u64>)>, usize),
}

// Read one folder. Nothing here changes the index, so many can run at once.
// Returns with the outcome whether a watch was asked for and, if so, granted.
// A sweep keeps a restored listing whose folder still carries the time it
// was saved with. That costs one lookup where a read costs one per file.
fn load(
    path: &Arc<Path>,
    old: Option<&Directory>,
    sweep: bool,
    tree: &Tree,
    settings: &Settings,
    stop: &AtomicBool,
) -> (Option<bool>, Loaded) {
    // Linux needs one watch per folder. Ask just before reading each one,
    // which avoids a second walk and watches on exclusions. Watching comes
    // first so that no change can fall between the two.
    let wanted = if cfg!(target_os = "linux") {
        old.is_none() || sweep
    } else {
        // Elsewhere one watch covers a location. A saved one is watched
        // before any of its folders is compared.
        old.is_none() && settings.roots.iter().any(|p| p == path.as_ref())
    };
    let wanted = wanted && settings.allows(path);
    let watch = wanted.then(|| tree.watcher.as_ref().is_none_or(|w| w.watch(path)));
    // A queued folder can disappear or become a link during a rename.
    // Never follow its replacement outside the selected tree.
    let Some(stamp) = system::stamp(path).filter(|_| settings.allows(path)) else {
        return (watch, Loaded::Gone);
    };
    // A folder put in place of a watched one, at a path no watched parent
    // reports on (a root), is another folder that needs its own watch.
    let watch =
        if cfg!(target_os = "linux") && watch.is_none() && old.is_some_and(|o| o.id != stamp.id) {
            Some(tree.watcher.as_ref().is_none_or(|w| w.watch(path)))
        } else {
            watch
        };
    let dated = {
        let mut known = tree.dated.lock().unwrap();
        *known
            .entry(stamp.volume)
            .or_insert_with(|| system::dated(path))
    };
    // What a kernel makes up as it is asked is not for indexing.
    let Some(dated) = dated else {
        return (watch, Loaded::Gone);
    };
    if sweep
        && let Some(old) = old
        && old.stamp != 0
        && old.stamp == stamp.time
        && old.id == stamp.id
        && dated
    {
        return (watch, Loaded::Kept);
    }
    let mut skipped = 0;
    let read = read(path.clone(), &stamp, settings, &mut skipped, stop);
    (watch, Loaded::Read(read, skipped))
}

#[derive(Default)]
struct Batch {
    names: HashMap<PathBuf, HashSet<String>>,
    rebuild: bool,
    changed: bool,
}

struct Part {
    // Something the saved index holds has changed since the last update.
    touched: bool,
    dirs: Vec<Arc<Directory>>,
    count: usize,
    scanning: bool,
    skipped: usize,
    watch_failed: bool,
    restored: bool,
    cursors: Vec<Cursor>,
    dormant: Vec<Arc<Directory>>,
}

struct Hub<F> {
    publish: F,
    // Each volume's latest state, the merged view and its revision.
    state: Mutex<(Vec<Part>, Arc<Snapshot>, u64)>,
}

impl<F: Fn(Arc<Snapshot>)> Hub<F> {
    fn update(&self, index: usize, part: Part) {
        let mut state = self.state.lock().unwrap();
        state.2 += u64::from(part.touched);
        state.0[index] = part;
        let mut all = Snapshot::default();
        let alone = state.0.len() == 1;
        for part in &mut state.0 {
            if alone {
                all.dirs = std::mem::take(&mut part.dirs);
            } else {
                all.dirs.extend(part.dirs.iter().cloned());
            }
            all.count += part.count;
            all.scanning |= part.scanning;
            all.skipped += part.skipped;
            all.watch_failed |= part.watch_failed;
            all.restored |= part.restored;
            all.cursors.extend(part.cursors.iter().cloned());
            all.dormant.extend(part.dormant.iter().cloned());
        }
        all.restored &= all.scanning;
        let all = Arc::new(all);
        state.1 = all.clone();
        (self.publish)(all);
    }
}

struct Shard<'a> {
    settings: &'a Settings,
    stop: &'a AtomicBool,
    roots: &'a [PathBuf],
    tree: Tree,
    pending: Queue,
    // Restored folders in disk order. The first `swept` have had their time
    // compared and the first `verified` have been read again.
    order: Vec<Arc<Path>>,
    swept: usize,
    verified: usize,
    // The journal and the position applied to the tree so far.
    journal: Option<(u64, i64)>,
    // Every listing is known to match the disk as of that position.
    proven: bool,
    // The newest position for which that held with nothing left to read.
    // Starting again from an older position than need be only repeats work.
    safe: Option<i64>,
    // The scan a launch or a loss of trust began has finished. Folders read
    // again as they change afterwards are not a scan.
    settled: bool,
    // The folders in `order` are being compared with the disk in the
    // background, behind a journal that has already been replayed.
    checking: bool,
    restored: bool,
    // How many folders to read side by side. One where a disk arm would
    // have to jump between them.
    threads: usize,
    // What was known of locations that have gone away, and the journal
    // positions it was exact for.
    dormant: Vec<Arc<Directory>>,
    kept: Vec<Cursor>,
}

impl Shard<'_> {
    fn part(&self, scanning: bool, touched: bool) -> Part {
        let mut cursors = self.kept.clone();
        if let (Some((journal, _)), Some(next)) = (self.journal, self.safe) {
            let held = |root: &&PathBuf| self.tree.dirs.contains_key(root.as_path());
            cursors.extend(self.roots.iter().filter(held).map(|root| Cursor {
                root: root.clone(),
                journal,
                next,
            }));
        }
        Part {
            touched,
            dirs: self.tree.dirs.values().cloned().collect(),
            count: self.tree.count,
            scanning,
            skipped: self.tree.skipped,
            watch_failed: self.tree.watch_failed,
            restored: self.restored,
            cursors,
            dormant: self.dormant.clone(),
        }
    }

    // A location has gone away, as a drive does when unplugged. Set what
    // was known of it aside, so that its return costs a check, not a scan.
    fn retire(&mut self, root: &Path) {
        let beneath = |d: &&Arc<Directory>| d.path.starts_with(root);
        self.dormant
            .extend(self.tree.dirs.values().filter(beneath).cloned());
        if let (Some((journal, _)), Some(next)) = (self.journal, self.safe) {
            self.kept.push(Cursor {
                root: root.to_owned(),
                journal,
                next,
            });
        }
    }

    // Stop trusting every listing: compare each folder with the disk in
    // disk order, then read again whatever that comparison could not prove.
    fn distrust(&mut self) {
        for dir in self.tree.dirs.values() {
            dir.fresh.store(false, Ordering::Relaxed);
        }
        let dirs = &self.tree.dirs;
        let mut order: Vec<_> = dirs.values().map(|d| (d.id & RECORD, &d.path)).collect();
        order.sort_unstable_by_key(|o| o.0);
        self.order = order.into_iter().map(|o| o.1.clone()).collect();
        self.swept = 0;
        self.verified = 0;
        (self.proven, self.safe, self.settled, self.checking) = (false, None, false, false);
        for root in self.roots {
            if !dirs.contains_key(root.as_path())
                && !self.pending.waiting.values().any(|p| p == root)
            {
                self.pending.push(0, root.clone());
            }
        }
    }

    // Read a batch of folders and take in what they hold now.
    fn read(&mut self, batch: Vec<Arc<Path>>, sweep: bool) -> bool {
        let (settings, stop) = (self.settings, self.stop);
        let jobs: Vec<_> = batch
            .into_iter()
            .map(|path| (self.tree.dirs.get(&path).cloned(), path))
            .collect();
        let tree = &self.tree;
        let loaded = spread(&jobs, self.threads, |(old, path)| {
            load(path, old.as_deref(), sweep, tree, settings, stop)
        });
        let mut changed = false;
        for ((old, path), (watch, loaded)) in jobs.into_iter().zip(loaded) {
            let had = old.is_some();
            if self.roots.iter().any(|root| **root == *path) {
                match &loaded {
                    // Gone, or an empty folder where another was, as a
                    // mount point is once its volume has been taken away.
                    Loaded::Gone if had => self.retire(&path),
                    Loaded::Read(Ok((dir, _)), _) if dir.entries.is_empty() => {
                        if old.as_ref().is_some_and(|old| old.id != dir.id) {
                            self.retire(&path);
                        }
                    }
                    Loaded::Read(Ok(_), _) => {
                        self.dormant.retain(|d| !d.path.starts_with(&path));
                        self.kept.retain(|c| *c.root != *path);
                    }
                    _ => {}
                }
            }
            changed |= self
                .tree
                .apply(path, had, watch, loaded, &mut self.pending, settings);
        }
        changed
    }

    // Outside Linux one watch covers a whole location. Set it on every
    // location already held before any folder is compared with the disk,
    // whichever of them comes first there.
    fn guard(&mut self) {
        let Some(watcher) = self
            .tree
            .watcher
            .as_ref()
            .filter(|_| !cfg!(target_os = "linux"))
        else {
            return;
        };
        for root in self.roots {
            // A location that has gone away is no failure to watch.
            if let Some((path, _)) = self.tree.dirs.get_key_value(root.as_path()) {
                self.tree.watch_failed |= !watcher.watch(path) && path.exists();
            }
        }
    }

    // Locations come and go without a word: a drive is unplugged or comes
    // back, a folder above one is renamed. Compare each with what is held.
    fn look(&mut self) {
        for root in self.roots {
            let now = system::stamp(root).map(|s| s.id);
            if now == self.tree.dirs.get(root.as_path()).map(|d| d.id) {
                continue;
            }
            let parked = self.dormant.iter().find(|d| *d.path == **root);
            if now.is_some() && now == parked.map(|d| d.id) {
                // Back as it was known. Take up what was set aside for it,
                // and check that against the disk.
                self.tree.remove(root);
                let (back, rest) = std::mem::take(&mut self.dormant)
                    .into_iter()
                    .partition(|d| d.path.starts_with(root));
                self.dormant = rest;
                for dir in back {
                    self.tree.insert(dir);
                }
                self.kept.retain(|c| c.root != *root);
                self.restored = true;
                self.distrust();
                self.guard();
            } else if !self.pending.waiting.values().any(|p| p == root) {
                self.pending.push(0, root.clone());
            }
        }
    }

    // Queue a folder to be read again.
    fn list(&mut self, path: PathBuf) {
        let id = self.tree.dirs.get(path.as_path()).map_or(0, |d| d.id);
        self.pending.push(id, path);
    }

    fn note(&mut self, path: PathBuf, structural: bool, batch: &mut Batch) {
        let settings = self.settings;
        if let Some(p) = path.parent()
            && self.tree.dirs.contains_key(p)
            && settings.allows(&path)
        {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if settings.hidden || !name.starts_with('.') {
                    batch
                        .names
                        .entry(p.to_owned())
                        .or_default()
                        .insert(name.to_owned());
                }
            } else {
                self.list(p.to_owned());
            }
        }
        if self.tree.dirs.contains_key(path.as_path()) && (structural || !path.exists()) {
            if self.roots.contains(&path) && !path.exists() {
                self.retire(&path);
            }
            self.tree.remove(&path);
            batch.changed = true;
            if path.is_dir() && settings.allows(&path) {
                self.pending.push(0, path);
            }
        }
    }

    fn apply(&mut self, batch: Batch) -> bool {
        let mut changed = batch.changed;
        if batch.rebuild {
            self.distrust();
            return changed;
        }
        for (path, names) in batch.names {
            let Some(block) = self.tree.dirs.get(path.as_path()) else {
                continue;
            };
            if let Some(next) = block.patch_files(&names, self.settings) {
                self.tree.insert(Arc::new(next));
                changed = true;
            } else {
                self.list(path);
            }
        }
        changed
    }

    // Lay out roots from the NTFS file table: one sequential read in place
    // of a visit to every folder. `whole` picks the roots that are entire
    // volumes, and otherwise the rest. Returns whether anything was read.
    fn survey(&mut self, volume: &mut Volume, whole: bool) -> bool {
        // The table on disk lags what the system still holds in memory. The
        // journal has those changes, so it is replayed from before they
        // could have been written out, as measured before the read begins.
        let lag = self
            .journal
            .and_then(|(id, next)| Some((id, volume.since(id, LAG).ok()?.min(next))));
        let mut read = false;
        for root in self.roots {
            let wanted = whole == root.parent().is_none() && self.settings.allows(root);
            let Some((dirs, skipped)) = wanted
                .then(|| volume.survey(root, self.settings, self.stop, self.threads))
                .flatten()
            else {
                continue;
            };
            self.tree.remove(root);
            self.tree.skipped += skipped;
            for dir in dirs {
                self.tree.insert(Arc::new(dir));
            }
            self.pending.waiting.retain(|_, p| !p.starts_with(root));
            self.order.retain(|p| !p.starts_with(root));
            (self.swept, self.verified, self.safe) = (0, 0, None);
            read = true;
        }
        if !read {
            return false;
        }
        // Without a journal, every folder's time is compared instead.
        match lag {
            Some(journal) => self.journal = Some(journal),
            None => self.distrust(),
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn shard<F: Fn(Arc<Snapshot>)>(
    index: usize,
    roots: &[PathBuf],
    saved: Vec<Directory>,
    cursors: &[Cursor],
    unread: &[PathBuf],
    forced: &[PathBuf],
    settings: &Settings,
    stop: &AtomicBool,
    hub: &Hub<F>,
    before: Option<&AtomicBool>,
    done: &AtomicBool,
    threads: usize,
) {
    let mut volume = Volume::open(&roots[0]);
    let journal = volume.as_ref().and_then(Volume::journal);
    // A change journal reports every change on its volume in order and
    // cannot overflow, so it replaces the watcher wherever one can be read.
    let watcher = if journal.is_none() {
        Watcher::new()
    } else {
        None
    };
    let mut s = Shard {
        settings,
        stop,
        roots,
        tree: Tree {
            dirs: HashMap::default(),
            watch_failed: journal.is_none() && watcher.is_none(),
            watcher,
            skipped: 0,
            ids: journal.map(|_| HashMap::default()),
            dated: Mutex::default(),
            closed: HashSet::new(),
            count: 0,
        },
        pending: Queue::default(),
        order: vec![],
        swept: 0,
        verified: 0,
        journal,
        proven: false,
        safe: None,
        settled: false,
        checking: false,
        restored: false,
        threads,
        dormant: vec![],
        kept: vec![],
    };

    // A location set aside while an empty folder stood in its place was
    // saved beside that folder, so two listings share its path. Keep the
    // one the disk has now. Only one of them can hold anything, and what
    // lies beneath belongs to that one.
    let mut saved = saved;
    let mut aside: Vec<&PathBuf> = vec![];
    for root in roots {
        let copies: Vec<_> = (0..saved.len())
            .filter(|&i| saved[i].path.as_os_str() == root.as_os_str())
            .collect();
        if copies.len() < 2 {
            continue;
        }
        let now = system::stamp(root).map(|s| s.id);
        let keep = copies
            .iter()
            .copied()
            .find(|&i| Some(saved[i].id) == now)
            .unwrap_or(copies[0]);
        if saved[keep].entries.is_empty() {
            aside.push(root);
        }
        for &i in copies.iter().rev().filter(|&&i| i != keep) {
            let other = saved.remove(i);
            if !other.entries.is_empty() {
                s.dormant.push(Arc::new(other));
            }
        }
    }

    // The file lists each folder after the one that holds it. A folder
    // whose parent is missing has nothing leading to it and is dropped.
    // A location is absent when it is not there, or when an empty folder
    // sits where another was saved, as a mount point does once its volume
    // has been taken away. What was saved is then kept for its return.
    let absent: Vec<_> = roots
        .iter()
        .filter(|root| {
            let was = saved
                .iter()
                .find(|d| d.path.as_os_str() == root.as_os_str());
            let empty = || fs::read_dir(root).is_ok_and(|mut list| list.next().is_none());
            match (system::stamp(root), was) {
                (None, _) => true,
                (Some(now), Some(was)) => now.id != was.id && empty(),
                _ => false,
            }
        })
        .collect();
    s.kept = cursors
        .iter()
        .filter(|c| absent.contains(&&c.root))
        .cloned()
        .collect();
    s.tree.dirs.reserve(saved.len());
    if let Some(ids) = &mut s.tree.ids {
        ids.reserve(saved.len());
    }
    for dir in saved {
        let away =
            |root: &&PathBuf| beneath(&dir.path, root) && dir.path.as_os_str() != root.as_os_str();
        if absent.iter().any(|root| beneath(&dir.path, root)) || aside.iter().any(away) {
            s.dormant.push(Arc::new(dir));
            continue;
        }
        let held = roots
            .iter()
            .any(|root| root.as_os_str() == dir.path.as_os_str())
            || dir
                .path
                .parent()
                .is_some_and(|p| s.tree.dirs.contains_key(p));
        if held && let Some(left) = s.tree.insert(Arc::new(dir)) {
            s.pending.push(0, left.to_path_buf());
        }
    }
    let unread = unread
        .iter()
        .filter(|p| roots.iter().any(|root| p.starts_with(root)));
    for path in roots.iter().chain(unread.filter(|p| settings.allows(p))) {
        if !s.tree.dirs.contains_key(path.as_path()) {
            s.pending.push(0, path.clone());
        }
    }
    s.restored = !s.tree.dirs.is_empty();
    // A listing saved under other exclusions is read under the current ones.
    for parent in forced {
        if s.tree.dirs.contains_key(parent.as_path()) {
            s.list(parent.clone());
        }
    }
    // A saved position continues exactly where the last run stopped when
    // the same journal still holds every record since. Then nothing on the
    // volume needs to be visited beyond the changes themselves.
    let resume = s.journal.and_then(|(id, _)| {
        let held: Vec<_> = roots
            .iter()
            .filter(|r| s.tree.dirs.contains_key(r.as_path()))
            .map(|r| cursors.iter().find(|c| c.root == *r && c.journal == id))
            .collect::<Option<_>>()?;
        let from = held.iter().map(|c| c.next).min()?;
        volume.as_ref()?.holds(id, from).then_some(from)
    });
    let mut catching = false;
    s.guard();
    if let (Some(from), Some((id, _))) = (resume, s.journal) {
        s.journal = Some((id, from));
        (s.proven, s.safe) = (true, Some(from));
        catching = true;
        // A journal knows only what Windows wrote. Another system that
        // mounts the volume keeps none. Where looking costs no seek, each
        // folder's time is still compared in the background, so that such
        // changes surface as well.
        if threads > 1 {
            let mut order: Vec<_> = s
                .tree
                .dirs
                .values()
                .map(|d| (d.id & RECORD, &d.path))
                .collect();
            order.sort_unstable_by_key(|o| o.0);
            s.order = order.into_iter().map(|o| o.1.clone()).collect();
            (s.verified, s.checking) = (s.order.len(), true);
        }
    } else if s
        .tree
        .dirs
        .values()
        .any(|d| !d.fresh.load(Ordering::Relaxed))
    {
        s.distrust();
    }
    // Reading the file table costs the same however little of it is wanted.
    // A whole volume is read that way at once, and anything else only when
    // a scan has not finished by itself within a few seconds. Counts the
    // two readings. Neither follows a resumed journal, nor helps a saved
    // index without one, whose folders are compared with the disk regardless.
    let mut tabled = if catching || (s.restored && s.journal.is_none()) {
        2
    } else {
        0
    };
    let mut started = None;

    // Start the background pass somewhere new each launch, so short
    // sessions still cover every folder between them.
    let offset = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs() as usize / 60);
    // `show` asks for the results to be published and `changed` also for the
    // saved index to be written. Restored results are shown without either.
    let mut show = s.restored;
    let mut changed = false;
    let mut reported = true;
    let mut last = Instant::now()
        .checked_sub(PROGRESS)
        .unwrap_or_else(Instant::now);
    let mut polled = Instant::now();
    let mut debt = Duration::ZERO;
    let mut told = s.journal.map_or(0, |j| j.1);
    // Folders the journal reports a change in, by file reference.
    let mut dirty = HashSet::new();
    let mut looked = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let waiting = before.is_some_and(|b| !b.load(Ordering::Relaxed));
        let sweeping = s.swept < s.order.len();
        let working = catching || !s.pending.waiting.is_empty() || (sweeping && !s.checking);
        let scanning = working && !s.settled;
        let busy = working || sweeping || s.verified < s.order.len();
        if !working {
            s.settled = true;
            tabled = 2;
            // Names are right from here. Whoever shares this disk need not
            // wait for the background pass as well.
            done.store(true, Ordering::Relaxed);
        }
        if !busy && !s.proven {
            // Nothing is left unchecked. From here a journal position is
            // enough to resume.
            s.proven = true;
            changed |= s.journal.is_some();
        }
        if s.proven && !working {
            s.safe = s.journal.map(|j| j.1);
        }
        // Publish before waiting, so restored results show at once and a
        // finished scan is never held back behind a quiet filesystem.
        if ((show || changed) && (!busy || last.elapsed() >= PROGRESS)) || scanning != reported {
            hub.update(index, s.part(scanning, changed));
            if changed {
                told = s.journal.map_or(0, |j| j.1);
            }
            (show, changed) = (false, false);
            reported = scanning;
            last = Instant::now();
        }

        if !waiting {
            started.get_or_insert_with(Instant::now);
        }
        if tabled < 2
            && (tabled == 0 || started.is_some_and(|at| at.elapsed() >= PATIENCE))
            && let Some(v) = volume.as_mut().filter(|_| !waiting)
        {
            // What the journal holds from before the table was read has
            // still to be taken in.
            if s.survey(v, tabled == 0) {
                (changed, catching) = (true, s.journal.is_some());
            }
            tabled += 1;
        }

        let mut batch = Batch::default();
        let idle = !busy || waiting;
        let pause = match (idle, waiting) {
            (false, _) => Duration::ZERO,
            (true, false) => TICK,
            (true, true) => TICK / 10,
        };
        let mut heard = watch::heard(&mut s.tree.watcher, pause);
        if idle && !heard.is_empty() {
            // Let a burst of changes finish, then take it in as one. Keep
            // reading meanwhile so the kernel's queue cannot overflow.
            let until = Instant::now() + Duration::from_millis(125);
            while let Some(left) = until.checked_duration_since(Instant::now())
                && !left.is_zero()
            {
                heard.extend(watch::heard(
                    &mut s.tree.watcher,
                    left.min(Duration::from_millis(10)),
                ));
            }
        }
        for change in heard {
            match change {
                watch::Change::At(path, named) => s.note(path, named, &mut batch),
                watch::Change::Lost => batch.rebuild = true,
            }
        }
        if let (Some(v), Some((id, mut from))) = (&mut volume, s.journal)
            && (catching || !busy || polled.elapsed() >= TICK)
        {
            polled = Instant::now();
            let ids = s.tree.ids.as_ref();
            // A record names the folder a name changed in, and what changed.
            // The latter matters when it is itself a folder, such as a root
            // that was renamed away.
            let mut known = |c: ntfs::Change| {
                let known = |id: &u64| ids.is_some_and(|ids| ids.contains_key(id));
                dirty.extend([c.parent, c.id].into_iter().filter(known));
            };
            // Take every record that is waiting: days of them on a launch
            // that resumes, a handful after that.
            let read = loop {
                let more = match v.changes(id, from, &mut known) {
                    Ok((next, more)) => {
                        from = next;
                        more
                    }
                    Err(_) => break false,
                };
                if !more || stop.load(Ordering::Relaxed) {
                    break true;
                }
            };
            catching = false;
            if read {
                s.journal = Some((id, from));
                // Keep the saved position within reach of the journal even
                // when nothing in the index itself has changed.
                changed |= !busy && from - told > 8 << 20;
            } else {
                // The journal was deleted or outran us. Fall back to
                // watching, and check every folder against the disk.
                s.journal = None;
                s.tree.ids = None;
                volume = None;
                dirty.clear();
                s.tree.watcher = Watcher::new();
                s.tree.watch_failed = s.tree.watcher.is_none();
                s.guard();
                batch.rebuild = true;
            }
        }
        if let Some(ids) = &s.tree.ids {
            // List each changed folder once, however many records named it.
            for id in dirty.drain() {
                if let Some(path) = ids.get(&id) {
                    s.pending.push(id, path.to_path_buf());
                }
            }
        }
        changed |= s.apply(batch);
        if waiting {
            continue;
        }
        if !busy && looked.elapsed() >= LOOK {
            looked = Instant::now();
            s.look();
        }

        // Enough folders to keep every thread busy between two looks at
        // what else has happened.
        let width = if threads > 1 { threads * 128 } else { 1 };
        if sweeping && !(s.checking && !s.pending.waiting.is_empty()) {
            let began = Instant::now();
            let end = s.order.len().min(s.swept + width);
            let known = |p: &&Arc<Path>| s.tree.dirs.contains_key(*p);
            let batch = s.order[s.swept..end]
                .iter()
                .filter(known)
                .cloned()
                .collect();
            s.swept = end;
            changed |= s.read(batch, true);
            if s.checking {
                // In the background, at half speed.
                std::thread::sleep(began.elapsed());
                if end == s.order.len() {
                    s.order = vec![];
                    (s.swept, s.verified, s.checking) = (0, 0, false);
                }
            }
        } else if !s.pending.waiting.is_empty() {
            let batch = std::iter::from_fn(|| s.pending.pop()).take(width);
            let batch = batch.map(Arc::from).collect();
            changed |= s.read(batch, false);
        } else if s.verified < s.order.len() {
            let path = s.order[(s.verified + offset) % s.order.len()].clone();
            s.verified += 1;
            if s.tree
                .dirs
                .get(&path)
                .is_some_and(|d| !d.fresh.load(Ordering::Relaxed))
            {
                // Sizes and dates of files edited in place while the app was
                // closed are the one thing a folder's time cannot reveal.
                // Read them back at half speed so the disk stays responsive.
                let started = Instant::now();
                changed |= s.read(vec![path], false);
                debt += started.elapsed();
                if debt >= Duration::from_millis(4) {
                    std::thread::sleep(debt);
                    debt = Duration::ZERO;
                }
            }
            if s.verified == s.order.len() {
                s.order = vec![];
                s.swept = 0;
                s.verified = 0;
            }
        }
    }
}

// Whether `path` lies in `root`, judged by their bytes alone. A saved path
// was built from its root, so this is nearly always enough. The slower
// comparison of their parts settles the rest.
fn beneath(path: &Path, root: &Path) -> bool {
    let root = root.as_os_str().as_encoded_bytes();
    let rest = path.as_os_str().as_encoded_bytes().strip_prefix(root);
    let ends = |bytes: &[u8], last: bool| {
        let at = if last { bytes.last() } else { bytes.first() };
        at.is_some_and(|&b| std::path::is_separator(b.into()))
    };
    rest.is_some_and(|rest| rest.is_empty() || ends(rest, false) || ends(root, true))
}

// The locations on one filesystem, which one worker looks after.
struct Group {
    device: Option<u64>,
    // The mechanical disk beneath, if it is one.
    spindle: Option<u64>,
    roots: Vec<PathBuf>,
    saved: Vec<Directory>,
}

const SAVE_SCANNING: Duration = Duration::from_secs(5 * 60);
const SAVE_SETTLED: Duration = Duration::from_secs(30 * 60);

/// The spelling a folder is known by: links resolved and, on Windows, the
/// letter case and long names the disk holds. A folder that cannot be
/// resolved, or that would turn into a path on another drive, keeps the
/// spelling it was given.
pub fn real(path: &Path) -> PathBuf {
    let Ok(found) = fs::canonicalize(path) else {
        return path.to_owned();
    };
    if cfg!(windows) {
        let text = found.to_string_lossy();
        let Some(plain) = text.strip_prefix(r"\\?\") else {
            return found;
        };
        let drive = |p: &str| p.get(..2).map(str::to_ascii_lowercase);
        let given = path.to_string_lossy();
        if plain.as_bytes().get(1) == Some(&b':') && drive(plain) == drive(&given) {
            return PathBuf::from(plain);
        }
        return path.to_owned();
    }
    found
}

/// Index `settings.roots` and keep the index current until `stop` is set.
/// With a `cache` file the previous index is searchable immediately and only
/// what changed since is read from disk.
pub fn run(
    mut settings: Settings,
    cache: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    publish: impl Fn(Arc<Snapshot>) + Sync,
) {
    // A location inside another is already covered by it. Listed twice, its
    // folders would be read twice and found twice.
    // A folder is known by one spelling, so it cannot be held twice.
    settings = settings.spelled();
    let mut roots = std::mem::take(&mut settings.roots);
    roots.sort();
    roots.dedup();
    let outermost = |root: &&PathBuf| !roots.iter().any(|r| r != *root && root.starts_with(r));
    settings.roots = roots.iter().filter(outermost).cloned().collect();
    // Only the program holding the index file writes it. Others start from
    // it and keep their changes to themselves. The claim comes first, so
    // nobody else can write between reading the file and adding to it.
    let _lock = cache.as_deref().and_then(store::claim);
    let mut saved = cache
        .as_deref()
        .and_then(|path| store::load(path, settings.hidden))
        .unwrap_or_default();
    let mut ledger = std::mem::take(&mut saved.ledger);
    let cache = cache.filter(|_| _lock.is_some());
    // A file read under other locations or exclusions names folders these
    // settings do not cover, until it is written again.
    let mut owed = saved.roots != settings.roots || saved.excluded != settings.excluded;
    // Every saved folder was allowed when it was read. Only a location taken
    // away or an exclusion added since can have changed that.
    if !saved.roots.iter().all(|r| settings.roots.contains(r))
        || !settings.excluded.iter().all(|e| saved.excluded.contains(e))
    {
        saved.dirs.retain(|d| settings.allows(&d.path));
    }
    // Which filesystem and disk a location is on can take long to learn
    // from a sleeping drive or a server that has gone. Each is asked on a
    // thread of its own and given only so long to answer.
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, root) in settings.roots.iter().cloned().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || tx.send((i, system::device(&root), system::spindle(&root))));
    }
    drop(tx);
    let mut places = vec![(None, None); settings.roots.len()];
    let until = Instant::now() + PATIENCE;
    while let Ok((i, device, spindle)) = rx.recv_timeout(until - Instant::now()) {
        places[i] = (device, spindle);
    }
    // One worker per filesystem: separate disks are read side by side and a
    // slow or sleeping drive never holds up another.
    let mut groups: Vec<Group> = vec![];
    for (root, (device, spindle)) in settings.roots.iter().zip(places) {
        match groups
            .iter_mut()
            .find(|g| device.is_some() && g.device == device)
        {
            Some(group) => group.roots.push(root.clone()),
            None => groups.push(Group {
                device,
                spindle,
                roots: vec![root.clone()],
                saved: vec![],
            }),
        }
    }
    // Saved folders come sorted, so one mostly belongs where the last did.
    let mut last = 0;
    for dir in saved.dirs {
        let holds = |g: &Group| g.roots.iter().any(|root| dir.path.starts_with(root));
        let here = |g: &Group| g.roots.iter().any(|root| beneath(&dir.path, root));
        if !groups.get(last).is_some_and(here) {
            match groups.iter().position(holds) {
                Some(group) => last = group,
                None => continue,
            }
        }
        groups[last].saved.push(dir);
    }
    // A folder listed under different exclusions has to be listed again.
    let forced: Vec<PathBuf> = saved
        .excluded
        .iter()
        .filter(|p| !settings.excluded.contains(p))
        .chain(
            settings
                .excluded
                .iter()
                .filter(|p| !saved.excluded.contains(p)),
        )
        .filter_map(|p| p.parent().map(Path::to_owned))
        .collect();
    let hub = Hub {
        publish,
        state: Mutex::new((
            groups
                .iter()
                .map(|_| Part {
                    touched: false,
                    dirs: vec![],
                    count: 0,
                    scanning: true,
                    skipped: 0,
                    watch_failed: false,
                    restored: false,
                    cursors: vec![],
                    dormant: vec![],
                })
                .collect(),
            // Nothing is settled before the first worker says so.
            Arc::new(Snapshot {
                scanning: !groups.is_empty(),
                ..Snapshot::default()
            }),
            0,
        )),
    };
    if groups.is_empty() {
        (hub.publish)(Arc::default());
    }
    // Volumes that share a mechanical disk take turns instead of dragging
    // its heads back and forth between them.
    let spindles: Vec<_> = groups.iter().map(|g| g.spindle).collect();
    let cores = system::cores();
    let done: Vec<_> = groups.iter().map(|_| AtomicBool::new(false)).collect();
    std::thread::scope(|scope| {
        for (i, group) in groups.iter_mut().enumerate() {
            let before = (0..i)
                .rev()
                .find(|&j| spindles[i].is_some() && spindles[j] == spindles[i])
                .map(|j| &done[j]);
            let (dirs, roots) = (std::mem::take(&mut group.saved), &*group.roots);
            let (hub, done, settings, stop) = (&hub, &done[i], &settings, &*stop);
            let (cursors, unread, forced) = (&saved.cursors, &saved.unread, &forced);
            let threads = if spindles[i].is_some() { 1 } else { cores };
            scope.spawn(move || {
                shard(
                    i, roots, dirs, cursors, unread, forced, settings, stop, hub, before, done,
                    threads,
                )
            });
        }
        // Write the index when the first scan settles and now and then after,
        // so that a crash or a long scan costs minutes of work, not all of it.
        // A scan under way is written only once it has run that long: a
        // moment's work on one changed folder is not a scan. `owed` is set
        // while the file still holds what the settings no longer cover.
        let (mut written, mut since, mut first, mut failed) = (0, Instant::now(), true, false);
        let (mut began, mut positions) = (Some(Instant::now()), 0);
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(TICK / 2);
            let Some(path) = &cache else {
                continue;
            };
            let (snapshot, revision) = {
                let state = hub.state.lock().unwrap();
                (state.1.clone(), state.2)
            };
            began = began.filter(|_| snapshot.scanning);
            if snapshot.scanning && began.is_none() {
                began = Some(Instant::now());
            }
            let due = match began {
                Some(at) => at.elapsed().min(since.elapsed()) >= SAVE_SCANNING,
                // A write that failed is tried again later, not at once.
                None if failed => since.elapsed() >= SAVE_SCANNING,
                // A journal position that was not in the file before spares
                // the next launch a look at every folder.
                None => {
                    first || snapshot.cursors.len() > positions || since.elapsed() >= SAVE_SETTLED
                }
            };
            if !due || (revision == written && !owed) {
                continue;
            }
            let dirs = snapshot.dirs.iter().chain(&snapshot.dormant).map(|d| &**d);
            failed = ledger
                .save(path, &settings, dirs, &snapshot.cursors, &stop)
                .is_err();
            since = Instant::now();
            if !failed {
                (written, positions) = (revision, snapshot.cursors.len());
                first &= snapshot.scanning;
                owed &= snapshot.scanning;
            }
        }
        // One last write on the way out, so that the next launch starts
        // from where this one stopped, even part of the way through a scan.
        let state = hub.state.lock().unwrap();
        if let Some(path) = cache.as_ref().filter(|_| state.2 != written || owed) {
            let dirs = state.1.dirs.iter().chain(&state.1.dormant).map(|d| &**d);
            let _ = ledger.save(
                path,
                &settings,
                dirs,
                &state.1.cursors,
                &AtomicBool::new(false),
            );
        }
    });
}
