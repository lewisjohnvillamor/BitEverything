//! Files with the same contents. The index tells which have the same size, and
//! only those are read: a small part of each first, then the whole of those
//! still alike, side by side. Files count as the same once every byte was
//! compared. Nothing here writes to the disk.
//!
//! `spare` is asked right before a file goes to the trash, whether another
//! really stays. One file can be reached by several paths, and then there is
//! no other: wherever that cannot be ruled out, the answer is no.
use crate::{
    content::online_only,
    documents::read_at,
    folders::{Folder, Vendors},
    index::{Kind, Snapshot},
    system::{self, Ids, Mark},
};
use std::{
    collections::{HashMap, HashSet, hash_map::RandomState},
    fs::{File, Metadata},
    hash::{BuildHasher, Hasher},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};

/// What of a file is read first, and once more in its middle and at its end.
const PART: usize = 4 << 10;
/// Files are compared a piece at a time. The pieces grow, so that files that
/// differ early cost little and a hard disk seldom moves between long ones.
const FIRST: usize = 64 << 10;
const MOST: usize = 4 << 20;
/// Files open at once beside the one they are compared with.
const BESIDE: usize = 7;

/// Which files to compare.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// Those in this folder, or everywhere.
    pub scope: Option<PathBuf>,
    /// Those of so many bytes or more. Empty ones never count.
    pub least: u64,
    /// Also where the system and programs keep theirs.
    pub programs: bool,
}

/// One of several files with the same contents, as it was when compared.
#[derive(Clone, Debug, PartialEq)]
pub struct Twin {
    pub path: PathBuf,
    mark: Mark,
    ids: Ids,
    // Whether a later change is sure to show in its times.
    settled: bool,
}

impl Twin {
    fn new(path: PathBuf, mark: Mark, ids: Ids) -> Self {
        let last = mark.modified.max(mark.changed);
        // FAT keeps no time that programs cannot set, and what a program
        // shows as a disk may make its own up.
        let told = mark.changed > 0 && ids != Ids::Unsure;
        Self {
            path,
            mark,
            ids,
            settled: told && system::settled(last) != 0,
        }
    }

    /// When it was last written, in seconds since 1970.
    pub fn modified(&self) -> i64 {
        self.mark.modified.div_euclid(1_000_000_000)
    }

    /// Whether it has another name elsewhere, so that no space comes free
    /// when this one goes.
    pub fn linked(&self) -> bool {
        self.mark.links > 1
    }

    // Whether the file with this mark is this one, and as it was.
    fn is_still(&self, now: &Mark) -> bool {
        let Mark { volume, id, .. } = self.mark;
        self.settled && (volume, id) == (now.volume, now.id) && untouched(&self.mark, now)
    }
}

// FAT gives a file another id from time to time, so that does not count.
fn untouched(was: &Mark, now: &Mark) -> bool {
    (was.size, was.modified, was.changed) == (now.size, now.modified, now.changed)
}

/// Files that hold the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub size: u64,
    /// The oldest first, and by path where two are as old.
    pub files: Vec<Twin>,
}

impl Group {
    /// The bytes that come free when one file stays.
    pub fn regain(&self) -> u64 {
        let free = self.files.iter().filter(|f| !f.linked()).count();
        self.size * free.min(self.files.len().saturating_sub(1)) as u64
    }
}

/// Files of a size others have that are in no group, and why.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Left {
    pub unreadable: usize,
    /// Changed or gone since they were indexed, or while they were read.
    pub changed: usize,
    pub online: usize,
    /// Other paths to a file that was compared, or paths that may be.
    pub paths: usize,
}

/// How far the work is, for whoever watches it.
#[derive(Default)]
pub struct Progress {
    /// Files looked at, of how many.
    pub files: AtomicUsize,
    pub of: AtomicUsize,
    /// Bytes done with, of how many at most.
    pub bytes: AtomicU64,
    pub all: AtomicU64,
}

/// Whether two paths lead to one file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum One {
    Yes,
    Maybe,
    No,
}

// Told from what both were just now. Ids are only asked where they can be
// trusted. Elsewhere two files are two if they were written at other times.
fn one(a: (&Mark, Ids), b: (&Mark, Ids), now: i64) -> One {
    let ((a, of_a), (b, of_b)) = (a, b);
    let here = a.volume == b.volume;
    if here && a.id == b.id {
        return One::Yes;
    }
    let sure = match (of_a, of_b) {
        (Ids::Disk, Ids::Disk) => true,
        (Ids::Unsure, _) | (_, Ids::Unsure) => false,
        _ => here,
    };
    if sure || apart(a.modified, b.modified, now) {
        One::No
    } else {
        One::Maybe
    }
}

// Whether one file cannot show both these times. Some systems round to two
// seconds or are off by a time zone, and some tell of a change a little later.
fn apart(a: i64, b: i64, now: i64) -> bool {
    const SECOND: i64 = 1_000_000_000;
    const QUARTER: i64 = 900;
    let off = (a / SECOND).abs_diff(b / SECOND) as i64 % QUARTER;
    a.max(b) < now - 120 * SECOND && (3..=QUARTER - 3).contains(&off)
}

fn now() -> i64 {
    let past = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    past.map_or(0, |t| t.as_nanos() as i64)
}

// Why a file is not read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lost {
    Unreadable,
    Changed,
    Online,
    // A link, pipe or the like.
    Special,
}

impl From<std::io::Error> for Lost {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            ErrorKind::NotFound | ErrorKind::UnexpectedEof => Self::Changed,
            _ => Self::Unreadable,
        }
    }
}

type Online<'a> = &'a dyn Fn(&Metadata) -> bool;

fn open(
    path: &Path,
    online: Online<'_>,
    how: fn(&Path) -> std::io::Result<File>,
) -> Result<(File, Mark), Lost> {
    let before = std::fs::symlink_metadata(path)?;
    if !before.is_file() {
        return Err(Lost::Special);
    }
    if online(&before) {
        return Err(Lost::Online);
    }
    let file = how(path)?;
    let now = file.metadata()?;
    if !now.is_file() {
        return Err(Lost::Changed);
    }
    if online(&now) {
        return Err(Lost::Online);
    }
    let mark = system::mark(&file).ok_or(Lost::Unreadable)?;
    Ok((file, mark))
}

fn fill(file: &File, at: u64, into: &mut [u8]) -> Result<(), Lost> {
    match read_at(file, at, into)? == into.len() {
        true => Ok(()),
        // It is shorter than it was.
        false => Err(Lost::Changed),
    }
}

/// The work was called off.
#[derive(Debug, PartialEq)]
struct Stopped;

// How much of a file goes into telling it from others.
#[derive(Clone, Copy)]
enum Look {
    MiddleAndEnd,
    Whole,
}

struct Work<'a> {
    stop: &'a dyn Fn() -> bool,
    online: Online<'a>,
    progress: &'a Progress,
    left: Left,
    // Made anew each time, so that nobody can make files that look alike.
    seed: RandomState,
    ids: HashMap<u64, Ids>,
    // A piece of the file compared with, and of another.
    pieces: [Vec<u8>; 2],
}

impl Work<'_> {
    fn go_on(&self) -> Result<(), Stopped> {
        if (self.stop)() { Err(Stopped) } else { Ok(()) }
    }

    fn lose(&mut self, why: Lost) {
        match why {
            Lost::Unreadable => self.left.unreadable += 1,
            Lost::Changed => self.left.changed += 1,
            Lost::Online => self.left.online += 1,
            Lost::Special => {}
        }
    }

    // A file seen for the first time, and what its start comes to.
    fn meet(&mut self, path: PathBuf, size: u64) -> Result<(u64, Twin), Lost> {
        let (file, mark) = open(&path, self.online, system::open_plain)?;
        if mark.size != size {
            return Err(Lost::Changed);
        }
        let mut hash = self.seed.build_hasher();
        self.take(&file, 0, size.min(PART as u64), &mut hash)?;
        let ids = *(self.ids.entry(mark.volume)).or_insert_with(|| system::ids(&path));
        Ok((hash.finish(), Twin::new(path, mark, ids)))
    }

    fn take(&mut self, file: &File, at: u64, len: u64, into: &mut impl Hasher) -> Result<(), Lost> {
        let piece = &mut self.pieces[0];
        piece.resize(len as usize, 0);
        fill(file, at, piece)?;
        into.write(piece);
        Ok(())
    }

    // The same file once more, if nobody touched it since.
    fn again(&mut self, twin: &Twin) -> Option<File> {
        match open(&twin.path, self.online, system::open_plain) {
            Ok((file, mark)) if untouched(&twin.mark, &mark) => Some(file),
            Ok(_) => {
                self.lose(Lost::Changed);
                None
            }
            Err(why) => {
                self.lose(why);
                None
            }
        }
    }

    // What more of a file comes to, or None once it is out.
    fn hash(&mut self, twin: &Twin, look: Look) -> Result<Option<u64>, Stopped> {
        let Some(file) = self.again(twin) else {
            return Ok(None);
        };
        let (size, part) = (twin.mark.size, PART as u64);
        let mut hash = self.seed.build_hasher();
        let mut read = Ok(());
        match look {
            Look::MiddleAndEnd => {
                for at in [size / 2, size.saturating_sub(part)] {
                    let len = part.min(size - at);
                    read = read.and_then(|()| self.take(&file, at, len, &mut hash));
                }
            }
            Look::Whole => {
                let mut at = 0;
                while at < size && read.is_ok() {
                    self.go_on()?;
                    let len = (MOST as u64).min(size - at);
                    read = self.take(&file, at, len, &mut hash);
                    at += len;
                }
            }
        }
        if let Err(why) = read {
            self.lose(why);
            return Ok(None);
        }
        Ok(Some(hash.finish()))
    }

    // Those of `all` that look like another one, by what they come to.
    fn split(&mut self, all: Vec<Twin>, look: Look) -> Result<Vec<Vec<Twin>>, Stopped> {
        let mut alike = Alike::default();
        for twin in all {
            self.go_on()?;
            if let Some(hash) = self.hash(&twin, look)? {
                alike.add(hash, twin);
            }
        }
        Ok(alike.several())
    }

    // The files that hold the same as the first of `all`, with it, and the
    // others, byte for byte.
    fn compare(&mut self, all: Vec<Twin>) -> Result<(Vec<Twin>, Vec<Twin>), Stopped> {
        let mut rest = all.into_iter();
        let Some(first) = rest.next() else {
            return Ok((vec![], vec![]));
        };
        let Some(file) = self.again(&first) else {
            return Ok((vec![], rest.collect()));
        };
        let (size, mut same, mut others) = (first.mark.size, vec![], vec![]);
        while rest.len() > 0 {
            self.go_on()?;
            let mut beside = vec![];
            for twin in rest.by_ref().take(BESIDE) {
                let Some(open) = self.again(&twin) else {
                    continue;
                };
                // Both are open, so these are what one file would show now.
                let marks = system::mark(&file).zip(system::mark(&open));
                let one = marks.map(|(a, b)| one((&a, first.ids), (&b, twin.ids), now()));
                match one {
                    Some(One::No) => beside.push((twin, open)),
                    Some(_) => self.left.paths += 1,
                    None => self.left.unreadable += 1,
                }
            }
            let (mut at, mut piece) = (0, FIRST);
            let mut lost = None;
            while at < size && !beside.is_empty() && lost.is_none() {
                self.go_on()?;
                let len = (piece as u64).min(size - at) as usize;
                let [ours, theirs] = &mut self.pieces;
                ours.resize(len, 0);
                theirs.resize(len, 0);
                lost = fill(&file, at, ours).err();
                let mut missing = vec![];
                for (twin, open) in std::mem::take(&mut beside) {
                    match fill(&open, at, theirs) {
                        _ if lost.is_some() => beside.push((twin, open)),
                        Err(why) => missing.push(why),
                        Ok(()) if ours == theirs => beside.push((twin, open)),
                        Ok(()) => others.push(twin),
                    }
                }
                missing.into_iter().for_each(|why| self.lose(why));
                self.progress
                    .bytes
                    .fetch_add(len as u64 * (beside.len() as u64 + 1), Relaxed);
                (at, piece) = (at + len as u64, (piece * 2).min(MOST));
            }
            let kept = system::mark(&file).is_some_and(|m| untouched(&first.mark, &m));
            if lost.is_some() || !kept {
                // What was compared with it says nothing any more.
                self.lose(lost.unwrap_or(Lost::Changed));
                others.extend(same);
                others.extend(beside.into_iter().map(|b| b.0));
                others.extend(rest);
                return Ok((vec![], others));
            }
            for (twin, open) in beside {
                match system::mark(&open).is_some_and(|m| untouched(&twin.mark, &m)) {
                    true => same.push(twin),
                    false => self.lose(Lost::Changed),
                }
            }
        }
        same.insert(0, first);
        Ok((same, others))
    }

    // Of files that hold the same, those that are sure to be files apart.
    fn apart(&mut self, all: Vec<Twin>) -> Vec<Twin> {
        if all.iter().all(|t| t.ids == Ids::Disk) {
            return all;
        }
        let (count, now) = (all.len(), now());
        let mut kept: Vec<Twin> = vec![];
        for twin in all {
            let no = |k: &Twin| one((&k.mark, k.ids), (&twin.mark, twin.ids), now) == One::No;
            if kept.iter().all(no) {
                kept.push(twin);
            }
        }
        self.left.paths += count - kept.len();
        kept
    }

    // Every group among files of one size.
    fn groups(
        &mut self,
        size: u64,
        paths: impl Iterator<Item = PathBuf>,
        each: &mut dyn FnMut(Group),
    ) -> Result<(), Stopped> {
        let (mut seen, mut alike) = (HashSet::new(), Alike::default());
        for path in paths {
            self.go_on()?;
            match self.meet(path, size) {
                Ok((_, twin)) if !seen.insert((twin.mark.volume, twin.mark.id)) => {
                    self.left.paths += 1;
                }
                Ok((hash, twin)) => alike.add(hash, twin),
                Err(why) => self.lose(why),
            }
            self.progress.files.fetch_add(1, Relaxed);
        }
        let mut todo = vec![];
        for all in alike.several() {
            if size <= PART as u64 {
                todo.push((all, false));
            } else {
                let parts = self.split(all, Look::MiddleAndEnd)?;
                todo.extend(parts.into_iter().map(|p| (p, false)));
            }
        }
        while let Some((all, whole)) = todo.pop() {
            let (same, others) = self.compare(all)?;
            let mut files = self.apart(same);
            if files.len() > 1 {
                files.sort_by(|a, b| {
                    let time = a.mark.modified.cmp(&b.mark.modified);
                    time.then_with(|| a.path.cmp(&b.path))
                });
                each(Group { size, files });
            }
            // Many that differ would each be read against all others. A look
            // at the whole of each once tells which are worth it.
            if others.len() > BESIDE && !whole {
                let parts = self.split(others, Look::Whole)?;
                todo.extend(parts.into_iter().map(|p| (p, true)));
            } else if others.len() > 1 {
                todo.push((others, whole));
            }
        }
        Ok(())
    }
}

// Files by what was read of them comes to, in the order they came.
#[derive(Default)]
struct Alike {
    at: HashMap<u64, usize>,
    all: Vec<Vec<Twin>>,
}

impl Alike {
    fn add(&mut self, hash: u64, twin: Twin) {
        let n = *self.at.entry(hash).or_insert(self.all.len());
        if n == self.all.len() {
            self.all.push(vec![]);
        }
        self.all[n].push(twin);
    }

    fn several(self) -> Vec<Vec<Twin>> {
        self.all.into_iter().filter(|a| a.len() > 1).collect()
    }
}

/// Where the system and programs keep files, beside what `Vendors` and the
/// blocks know of. A copy there is there for a reason.
fn of_programs(path: &Path) -> bool {
    const NAMES: [&str; 9] = [
        "$windows.~bt",
        "$windows.~ws",
        "windows.old",
        "system volume information",
        "msocache",
        "windowsapps",
        "steamapps",
        "miniconda3",
        "anaconda3",
    ];
    // What a Mac shows as one item, and is a folder of files.
    const WHOLE: [&str; 8] = [
        ".app",
        ".framework",
        ".bundle",
        ".plugin",
        ".kext",
        ".photoslibrary",
        ".musiclibrary",
        ".tvlibrary",
    ];
    let parts: Vec<String> = path
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let top = parts.first().map(String::as_str);
    let pair = |a: &str, b: &str| parts.windows(2).any(|p| p[0] == a && p[1] == b);
    parts.iter().any(|p| {
        let whole = WHOLE.iter().any(|w| p.ends_with(w));
        whole || NAMES.contains(&p.as_str())
    }) || matches!(top, Some("applications" | "libexec" | "libx32"))
        // Snaps keep a copy of what is theirs for each version.
        || top == Some("home") && parts.get(2).is_some_and(|p| p == "snap")
        || pair("pkg", "mod")
}

fn left_out(vendors: &mut Vendors, snapshot: &Snapshot, f: Folder<'_>) -> bool {
    f.block.noisy(f.index)
        || f.block.vendored(f.index) && vendors.hold(snapshot, f.block, f.index)
        || of_programs(&f.path())
}

/// Whether the folder at `path` belongs to the system or to a program, so that
/// `find` leaves out all it holds.
pub fn programs(snapshot: &Snapshot, path: &Path) -> bool {
    let known = snapshot.find(path);
    known.is_some_and(|f| left_out(&mut Vendors::default(), snapshot, f))
}

// Each file that has the size of another: size, shelf and entry. Those that
// could give back the most come first.
fn candidates(snapshot: &Snapshot, ask: &Ask) -> Vec<(u64, u32, u32)> {
    let mut vendors = Vendors::default();
    let mut all = vec![];
    for (n, shelf) in snapshot.shelves.iter().enumerate() {
        for i in snapshot.live(n, ask.scope.as_deref()) {
            let block = &*shelf.block;
            let from = all.len();
            all.extend(block.range(i).filter_map(|at| {
                let e = &block.entries[at];
                let counts = e.kind() != Kind::Folder && e.size() >= ask.least.max(1);
                counts.then_some((e.size(), n as u32, at as u32))
            }));
            let folder = Folder { block, index: i };
            if all.len() > from && !ask.programs && left_out(&mut vendors, snapshot, folder) {
                all.truncate(from);
            }
        }
    }
    all.sort_unstable_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut groups: Vec<_> = all.chunk_by(|a, b| a.0 == b.0).collect();
    groups.retain(|g| g.len() > 1);
    groups.sort_by_key(|g| std::cmp::Reverse(u128::from(g[0].0) * (g.len() as u128 - 1)));
    groups.concat()
}

/// Compare files, and hand out each group as it is found until `stop` says so.
/// Those that could give back the most space come first. The thread it runs on
/// gives way to others from then on.
pub fn find(
    snapshot: &Snapshot,
    ask: &Ask,
    progress: &Progress,
    stop: &dyn Fn() -> bool,
    each: &mut dyn FnMut(Group),
) -> Left {
    find_if(snapshot, ask, progress, stop, &online_only, each)
}

fn find_if(
    snapshot: &Snapshot,
    ask: &Ask,
    progress: &Progress,
    stop: &dyn Fn() -> bool,
    online: Online<'_>,
    each: &mut dyn FnMut(Group),
) -> Left {
    system::give_way();
    let all = candidates(snapshot, ask);
    progress.of.store(all.len(), Relaxed);
    let bytes = all.iter().fold(0_u64, |sum, c| sum.saturating_add(c.0));
    progress.all.store(bytes, Relaxed);
    let mut work = Work {
        stop,
        online,
        progress,
        left: Left::default(),
        seed: RandomState::new(),
        ids: HashMap::new(),
        pieces: [vec![], vec![]],
    };
    let mut done = 0;
    for group in all.chunk_by(|a, b| a.0 == b.0) {
        let paths = group.iter().map(|&(_, shelf, at)| {
            let (block, at) = (&snapshot.shelves[shelf as usize].block, at as usize);
            let name = crate::index::spelled(&block.names, &block.entries[at]);
            block.path(block.holder(at)).join(&*name)
        });
        if work.groups(group[0].0, paths, each).is_err() {
            break;
        }
        // Whatever of it had to be read.
        done += group[0].0 * group.len() as u64;
        progress.bytes.store(done, Relaxed);
    }
    let left = work.left;
    drop((work, all));
    system::hand_back();
    left
}

// One file at a time is spared, wherever that is asked: of two copies checked
// at once, each would be found to have the other.
static ALONE: Mutex<()> = Mutex::new(());

/// A copy that stays while another file goes. Hold it until that has gone. On
/// Windows it cannot be moved, changed or deleted meanwhile.
#[derive(Debug)]
pub struct Stays {
    pub path: PathBuf,
    mark: Mark,
    _held: File,
    _alone: MutexGuard<'static, ()>,
}

impl Stays {
    /// Whether it is still where it was.
    pub fn there(&self) -> bool {
        let now = system::open_plain(&self.path).ok();
        let now = now.and_then(|f| system::mark(&f));
        let which = |m: &Mark| (m.volume, m.id, m.size);
        now.is_some_and(|m| which(&m) == which(&self.mark))
    }
}

/// Whether `file` can go because one of `stays` holds the same. Both have to
/// be as they were when compared, or else are compared again, and have to be
/// two files, not one by two paths. Says why not in words for the person.
pub fn spare(file: &Twin, stays: &[Twin]) -> Result<Stays, String> {
    spare_if(file, stays, &online_only)
}

fn spare_if(file: &Twin, stays: &[Twin], online: Online<'_>) -> Result<Stays, String> {
    let alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let going = open(&file.path, online, system::open_plain);
    let (going, now_going) = going.map_err(|why| match why {
        Lost::Unreadable => "It could not be read again.",
        Lost::Online => "It is only online now.",
        Lost::Changed | Lost::Special => "It has moved or been deleted.",
    })?;
    let mut why = "No other copy would stay.";
    for kept in stays {
        let Ok((held, now_kept)) = open(&kept.path, online, system::hold) else {
            why = "The copy that was to stay is gone or cannot be read.";
            continue;
        };
        let ids = [&file.path, &kept.path].map(|p| system::ids(p));
        if one((&now_going, ids[0]), (&now_kept, ids[1]), now()) != One::No {
            why = "It may be the same file as the copy that was to stay, by another path.";
            continue;
        }
        let as_compared = file.is_still(&now_going) && kept.is_still(&now_kept);
        if !as_compared && !equal((&going, &now_going), (&held, &now_kept)) {
            why = "It is no longer the same as the copy that was to stay.";
            continue;
        }
        return Ok(Stays {
            path: kept.path.clone(),
            mark: now_kept,
            _held: held,
            _alone: alone,
        });
    }
    Err(why.into())
}

// Whether two open files hold the same, and did not change meanwhile.
fn equal(a: (&File, &Mark), b: (&File, &Mark)) -> bool {
    let size = a.1.size;
    let (mut ours, mut theirs) = (vec![], vec![]);
    let mut at = 0;
    while at < size && size == b.1.size {
        let len = (MOST as u64).min(size - at);
        ours.resize(len as usize, 0);
        theirs.resize(len as usize, 0);
        let read = fill(a.0, at, &mut ours).and_then(|()| fill(b.0, at, &mut theirs));
        if read.is_err() || ours != theirs {
            return false;
        }
        at += len;
    }
    let kept =
        |(file, mark): (&File, &Mark)| system::mark(file).is_some_and(|now| untouched(mark, &now));
    size == b.1.size && kept(a) && kept(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Directory;
    use std::{cell::Cell, fs, sync::Arc};

    struct Place(PathBuf);
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("bit-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn file(&self, name: &str, holds: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, holds).unwrap();
            path
        }

        fn find(&self, stop: &dyn Fn() -> bool, online: Online<'_>) -> (Vec<Group>, Left) {
            let mut dir = Directory::new(Arc::from(&*self.0));
            let mut all: Vec<_> = fs::read_dir(&self.0).unwrap().flatten().collect();
            all.sort_by_key(|e| e.file_name());
            for e in all {
                let name = e.file_name().into_string().unwrap();
                dir.push(&name, false, e.metadata().unwrap().len(), 1);
            }
            let index = Snapshot::from_dirs(vec![dir]);
            // The folder for such files is one of programs on some systems.
            let ask = Ask {
                programs: true,
                ..Ask::default()
            };
            let mut groups = vec![];
            let progress = Progress::default();
            let each = &mut |g| groups.push(g);
            let left = find_if(&index, &ask, &progress, stop, online, each);
            (groups, left)
        }
    }

    fn names<'a>(group: &'a Group) -> Vec<&'a str> {
        let name = |t: &'a Twin| t.path.file_name().unwrap().to_str().unwrap();
        let mut all: Vec<_> = group.files.iter().map(name).collect();
        all.sort_unstable();
        all
    }

    // Three contents that are alike at the start, in the middle and at the
    // end, over more files than are open at once.
    #[test]
    fn one_other_byte_anywhere_makes_another_file() {
        let place = Place::new("twins-byte");
        let mut holds = vec![7_u8; 300_000];
        for (kind, at) in [("a", 0), ("b", 100_000), ("c", 250_001)] {
            let was = std::mem::replace(&mut holds[at], 9 - u8::from(at == 0) * 2);
            for n in 0..10 {
                place.file(&format!("{kind}{n}"), &holds);
            }
            holds[at] = was;
        }
        let (groups, left) = place.find(&|| false, &|_| false);
        let mut found: Vec<_> = groups.iter().map(names).collect();
        found.sort();
        let want = ["a", "b", "c"].map(|k| (0..10).map(|n| format!("{k}{n}")).collect::<Vec<_>>());
        assert_eq!(found, want);
        assert_eq!(left, Left::default());
        assert_eq!(groups[0].regain(), 2_700_000);
    }

    #[test]
    fn a_file_that_is_only_online_is_not_opened() {
        let place = Place::new("twins-online");
        for name in ["a", "b"] {
            place.file(name, b"the same");
        }
        let (groups, left) = place.find(&|| false, &|_| true);
        assert!(groups.is_empty());
        assert_eq!((left.online, left.unreadable), (2, 0));
        // Sent there after it was compared.
        let (groups, _) = place.find(&|| false, &|_| false);
        let [a, b] = &groups[0].files[..] else {
            panic!("{groups:?}")
        };
        assert!(spare_if(a, std::slice::from_ref(b), &|_| true).is_err());
        assert!(spare_if(a, std::slice::from_ref(b), &|_| false).is_ok());
    }

    #[test]
    fn a_file_that_changes_while_it_is_read_is_left_out() {
        for name in ["a", "b"] {
            let place = Place::new(&format!("twins-changes-{name}"));
            let holds = vec![7_u8; 300_000];
            let paths = ["a", "b"].map(|n| place.file(n, &holds));
            // Put back at once, so that only its times tell.
            let (calls, path) = (Cell::new(0), &paths[usize::from(name == "b")]);
            let stop = || {
                calls.set(calls.get() + 1);
                // The clock files are dated by goes in steps.
                std::thread::sleep(std::time::Duration::from_millis(12));
                fs::write(path, &holds).unwrap();
                false
            };
            let (groups, left) = place.find(&stop, &|_| false);
            assert!(calls.get() > 3 && groups.is_empty(), "{groups:?}");
            assert_eq!(left.changed, 1, "{name}");
        }
    }

    #[test]
    fn the_work_ends_as_soon_as_it_is_called_off() {
        let place = Place::new("twins-stop");
        for n in 0..5 {
            place.file(&n.to_string(), &vec![1; 200_000]);
        }
        let calls = Cell::new(0);
        for most in [0, 3, 6, 9] {
            calls.set(0);
            let stop = || calls.replace(calls.get() + 1) >= most;
            let (groups, _) = place.find(&stop, &|_| false);
            assert!(groups.is_empty());
            // Not asked again once it has said so.
            assert_eq!(calls.get(), most + 1);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_cannot_be_read_is_counted() {
        use std::os::unix::fs::PermissionsExt;
        unsafe extern "C" {
            fn setfsuid(id: u32) -> i32;
        }
        let place = Place::new("twins-locked");
        let paths = ["a", "b", "c"].map(|n| place.file(n, b"the same"));
        fs::set_permissions(&paths[1], fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&place.0, fs::Permissions::from_mode(0o755)).unwrap();
        // An administrator may read all. This thread, and it alone, goes on
        // with the rights of nobody.
        unsafe { setfsuid(65534) };
        let (groups, left) = place.find(&|| false, &|_| false);
        unsafe { setfsuid(0) };
        assert_eq!(names(&groups[0]), ["a", "c"]);
        assert_eq!(left.unreadable, 1);
    }

    #[test]
    fn two_paths_are_two_files_only_where_that_is_sure() {
        const SECOND: i64 = 1_000_000_000;
        let now = 1_000_000 * SECOND;
        let mark = |volume, id, modified| Mark {
            volume,
            id,
            size: 1,
            modified: modified * SECOND,
            changed: 1,
            links: 1,
        };
        let ask = |a: (Mark, Ids), b: (Mark, Ids)| {
            let there = one((&a.0, a.1), (&b.0, b.1), now);
            assert_eq!(there, one((&b.0, b.1), (&a.0, a.1), now));
            there
        };
        use Ids::*;
        for ids in [Disk, Volume, Unsure] {
            // Hard links, and a folder mounted twice.
            assert_eq!(ask((mark(1, 5, 10), ids), (mark(1, 5, 10), ids)), One::Yes);
        }
        assert_eq!(ask((mark(1, 5, 10), Disk), (mark(1, 6, 10), Disk)), One::No);
        // A copy of a whole disk has the same ids.
        assert_eq!(ask((mark(1, 5, 10), Disk), (mark(2, 5, 10), Disk)), One::No);
        assert_eq!(
            ask((mark(1, 5, 10), Volume), (mark(1, 6, 10), Volume)),
            One::No
        );
        // A network drive may lead back here, whatever its ids are.
        for id in [5, 6] {
            for (a, b) in [(Disk, Volume), (Volume, Volume), (Disk, Unsure)] {
                assert_eq!(ask((mark(1, 5, 10), a), (mark(2, id, 10), b)), One::Maybe);
            }
        }
        assert_eq!(
            ask((mark(1, 5, 10), Unsure), (mark(1, 6, 10), Unsure)),
            One::Maybe
        );
        // Written at times that no rounding or time zone makes one.
        let times = |a, b| ask((mark(1, 5, a), Disk), (mark(2, 6, b), Unsure));
        assert_eq!(times(10, 500), One::No);
        for (a, b) in [(10, 12), (10, 3610), (10, 19_811), (999_990, 500)] {
            assert_eq!(times(a, b), One::Maybe, "{a} {b}");
        }
    }

    #[test]
    fn places_of_the_system_and_of_programs_are_left_out() {
        let dirs = [
            ("/usr/share/doc", true),
            ("/Applications/Maps.app/Contents", true),
            ("/Applications/Tool", true),
            ("/home/me/app/node_modules/tent", true),
            ("/home/me/go/pkg/mod/tent", true),
            ("/home/me/snap/firefox/4021", true),
            ("/home/me/Pictures/Photos.photoslibrary/originals", true),
            ("/srv/games/SteamLibrary/steamapps/common", true),
            ("/home/me/.config/tent", true),
            ("/home/me/Documents", false),
            ("/home/me/Pictures/mod", false),
            ("/home/me/Pictures/snap", false),
            ("/mnt/backup/Applications for jobs", false),
        ];
        let made = dirs.map(|(path, _)| {
            let mut dir = Directory::new(Arc::from(Path::new(path)));
            dir.push("a.bin", false, 5_000_000, 1);
            dir
        });
        let index = Snapshot::from_dirs(made.into());
        for (path, out) in dirs {
            assert_eq!(programs(&index, Path::new(path)), out, "{path}");
        }
        assert_eq!(candidates(&index, &Ask::default()).len(), 4);
        let all = Ask {
            programs: true,
            ..Ask::default()
        };
        assert_eq!(candidates(&index, &all).len(), dirs.len());
    }
}
