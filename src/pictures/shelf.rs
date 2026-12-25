//! Which pictures to read, out of the index, and where their words go. What
//! the app holds to have the words in the pictures of some folders at hand.
use super::{
    Background, Found, Passed, Picture, Shelf, State, Stop, engine,
    words::{self, Key, Words, identity},
};
use crate::{
    eject,
    folders::Vendors,
    index::{Kind, Snapshot, trace},
    ocr::{self, ENDINGS, MOST_BYTES},
};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
    fmt,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    thread::JoinHandle,
    time::{Duration, Instant},
};

// How many pictures are given out at once.
const FEW: usize = 64;
// A picture with words takes more, in bytes. Smaller ones are icons.
const LEAST: u64 = 2 << 10;
// The index is looked over at most this often, and what is missing twice in a
// row is gone. A look comes a twelfth of it, 5 seconds, after a change.
const EVERY: Duration = Duration::from_secs(60);

/// The words in the pictures of some folders, read in the background and kept
/// up to date with the index. Dropping it stops that and closes the file.
pub struct Pictures {
    shared: Arc<Shared>,
    keeper: Mutex<Option<JoinHandle<()>>>,
}

/// What someone who watches is told of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The words are others now. Told by whoever changed them, who must not
    /// be kept waiting, nor may the words be asked anything meanwhile.
    Words,
    /// The words were opened, or the pictures counted anew.
    Progress,
}

type Watch = Arc<dyn Fn(News) + Send + Sync>;

/// How far reading has come. Written out as Settings says it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub state: State,
    /// The index has not been looked over yet, so the numbers mean nothing.
    pub waiting: bool,
    pub read: usize,
    /// All pictures in the folders, read or not.
    pub all: usize,
    /// Those of the ones read that could not be.
    pub unreadable: usize,
    /// How large the file of words is.
    pub bytes: u64,
}

struct Shared {
    path: PathBuf,
    every: Duration,
    desk: Mutex<Desk>,
    bell: Condvar,
    // Once they are open.
    words: OnceLock<Arc<Words>>,
    watch: Mutex<Option<Watch>>,
    // Taken out of the lock before it is called, as that can wait for a look.
    background: Mutex<Option<Arc<Background>>>,
}

#[derive(Default)]
struct Desk {
    folders: Vec<PathBuf>,
    changed: bool,
    held: bool,
    ended: bool,
    // The newest index, for as long as the app has it. Kept by itself it
    // would hold on to memory the app has let go of.
    snapshot: Weak<Snapshot>,
    // Since when there is something to look for, and to make sure of.
    given: Option<Instant>,
    unsaved: Option<Instant>,
    // How many were read since the start, to see that some were meanwhile.
    kept: u64,
    standing: Standing,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pictures {
    /// Begins with the words kept at `path` and the pictures in `folders`,
    /// each spelled as `index::real` does. Words of pictures elsewhere are
    /// deleted, so never call this with folders that could not be loaded.
    pub fn start(path: &Path, folders: Vec<PathBuf>) -> io::Result<Self> {
        Self::start_with(path, folders, EVERY, |shelf| {
            Background::start(engine(), shelf)
        })
    }

    /// The same with another time between looks and another reader.
    pub fn start_with(
        path: &Path,
        folders: Vec<PathBuf>,
        every: Duration,
        begin: impl Fn(IndexShelf) -> io::Result<Background> + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            path: path.to_owned(),
            every,
            desk: Mutex::new(Desk {
                folders,
                changed: true,
                standing: Standing {
                    waiting: true,
                    ..Standing::default()
                },
                ..Desk::default()
            }),
            bell: Condvar::new(),
            words: OnceLock::new(),
            watch: Mutex::new(None),
            background: Mutex::new(None),
        });
        let keeper = Keeper {
            shared: shared.clone(),
            begin: Box::new(begin),
            tidy: false,
            missed: HashMap::new(),
            looked: None,
        };
        let keeper = std::thread::Builder::new()
            .name("picture words".into())
            .spawn(move || keeper.run())?;
        Ok(Self {
            shared,
            keeper: Mutex::new(Some(keeper)),
        })
    }

    /// Tells of what is new from now on.
    pub fn watch(&self, tell: impl Fn(News) + Send + Sync + 'static) {
        *lock(&self.shared.watch) = Some(Arc::new(tell));
        // They may have been opened before that.
        if self.shared.words.get().is_some() {
            self.shared.tell(News::Progress);
        }
    }

    /// The index has changed. Keep the newest one until there is another: it
    /// is not kept here.
    pub fn give(&self, snapshot: &Arc<Snapshot>) {
        let mut desk = lock(&self.shared.desk);
        // Half an index would have half the pictures missing.
        if snapshot.scanning {
            desk.snapshot = Weak::new();
            return;
        }
        desk.snapshot = Arc::downgrade(snapshot);
        desk.given.get_or_insert_with(Instant::now);
        self.shared.bell.notify_all();
    }

    /// Reads the pictures in these folders from now on. The words of all
    /// others are deleted at once, by the thread that has the file.
    pub fn change(&self, folders: Vec<PathBuf>) {
        let mut desk = lock(&self.shared.desk);
        if desk.folders != folders {
            (desk.folders, desk.changed) = (folders, true);
            desk.standing.waiting = true;
            self.shared.bell.notify_all();
        }
    }

    /// Stops reading at once, or goes on. What is gone is still let go of.
    pub fn pause(&self, on: bool) {
        lock(&self.shared.desk).held = on;
        self.shared.hold();
    }

    pub fn progress(&self) -> Standing {
        let mut standing = lock(&self.shared.desk).standing;
        if let Some(background) = self.shared.background() {
            standing.state = background.progress().state;
        }
        standing.bytes = self.shared.words.get().map_or(0, |w| w.bytes());
        standing
    }

    /// The words, for searches to ask. None in the first moment, or while
    /// another copy of the app has them.
    pub fn words(&self) -> Option<Arc<Words>> {
        self.shared.words.get().cloned()
    }

    /// Stops for good and deletes all words. On an error it may be called
    /// again. Waits for a look under way, a fraction of a second.
    pub fn forget(&self) -> io::Result<()> {
        self.end(Words::forget)
            .unwrap_or_else(|| words::forget(&self.shared.path))
    }

    // None where no words were open.
    fn end(&self, with: fn(&Words) -> io::Result<()>) -> Option<io::Result<()>> {
        let shared = &self.shared;
        lock(&shared.desk).ended = true;
        shared.bell.notify_all();
        // First, as it cuts short what the thread does with them. Nothing is
        // added after that.
        let done = shared.words.get().map(|words| with(words));
        if let Some(keeper) = lock(&self.keeper).take() {
            let _ = keeper.join();
        }
        drop(lock(&shared.background).take());
        // They may have been opened only just now.
        done.or_else(|| shared.words.get().map(|words| with(words)))
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let _ = self.end(Words::close);
    }
}

impl Shared {
    fn tell(&self, news: News) {
        let watch = lock(&self.watch).clone();
        if let Some(watch) = watch {
            watch(news);
        }
    }

    fn background(&self) -> Option<Arc<Background>> {
        lock(&self.background).clone()
    }

    fn hold(&self) {
        let held = lock(&self.desk).held;
        match self.background() {
            Some(background) if held => background.pause(),
            Some(background) => background.resume(),
            None => {}
        }
    }

    // The index, if there is a whole one, and the folders.
    fn now(&self) -> Option<(Arc<Snapshot>, Vec<PathBuf>)> {
        let desk = lock(&self.desk);
        Some((desk.snapshot.upgrade()?, desk.folders.clone()))
    }

    // Counts a picture that was just kept. Its folder may have been taken off
    // the list in that moment, after which nothing may be left of it.
    fn kept(&self, words: &Words, picture: &Picture, unreadable: bool) {
        let mut desk = lock(&self.desk);
        desk.unsaved.get_or_insert_with(Instant::now);
        if desk.folders.iter().any(|f| picture.path.starts_with(f)) {
            desk.kept += 1;
            desk.standing.read += 1;
            desk.standing.unreadable += usize::from(unreadable);
            // One may be new since they were counted.
            desk.standing.all = desk.standing.all.max(desk.standing.read);
        } else {
            drop(desk);
            let _ = words.remove(&[key(picture)]);
        }
        self.bell.notify_all();
    }
}

fn key(p: &Picture) -> Key {
    Key::new(&p.path, p.size, p.modified)
}

/// What the thread that reads pictures takes them from and gives words to.
pub struct IndexShelf {
    shared: Arc<Shared>,
    words: Arc<Words>,
}

impl Shelf for IndexShelf {
    fn next(&mut self, passed: &Passed) -> Vec<Picture> {
        let Some((snapshot, folders)) = self.shared.now() else {
            // Woken once there is one.
            return vec![];
        };
        // The newest, with the oldest of them on top.
        let mut best = BinaryHeap::with_capacity(FEW + 1);
        wanted(&snapshot, &folders, |path, size, modified| {
            let older = |Reverse((than, ..)): &Reverse<(i64, PathBuf, u64)>| {
                best.len() == FEW && modified <= *than
            };
            if best.peek().is_some_and(older)
                || self.words.known(Key::new(path, size, modified)).is_some()
                || passed.has(path, size, modified)
            {
                return;
            }
            best.push(Reverse((modified, path.to_owned(), size)));
            if best.len() > FEW {
                best.pop();
            }
        });
        // Words that were just closed know of no picture at all.
        if lock(&self.shared.desk).ended {
            return vec![];
        }
        let picture = |Reverse((modified, path, size))| Picture {
            path,
            size,
            modified,
            mark: 0,
        };
        best.into_sorted_vec().into_iter().map(picture).collect()
    }

    fn known(&mut self, picture: &mut Picture, file: &File) -> bool {
        picture.mark = identity(file).unwrap_or(0);
        let carried = carry(&self.shared, &self.words, picture);
        carried.unwrap_or(false)
    }

    fn keep(&mut self, picture: &Picture, found: Found) -> Result<(), Stop> {
        let unreadable = found == Found::Unreadable;
        let found = match &found {
            Found::Words(text) => words::Found::Words(text),
            Found::Nothing => words::Found::Nothing,
            Found::Unreadable => words::Found::Unreadable,
        };
        let add = || {
            let Picture {
                path,
                size,
                modified,
                mark,
            } = picture;
            let file = (*mark != 0).then_some(*mark);
            self.words.add(path, *size, *modified, file, found)
        };
        // Once more with the file begun anew, as after it was deleted.
        match add().or_else(|_| self.words.sync().and_then(|()| add())) {
            Ok(true) => {
                self.shared.kept(&self.words, picture, unreadable);
                Ok(())
            }
            Ok(false) => Err(Stop::Full),
            Err(_) => Err(Stop::Unsaved),
        }
    }
}

// Gives a picture that was moved the words it had where it was. True also
// where it has them by now.
fn carry(shared: &Shared, words: &Words, picture: &Picture) -> io::Result<bool> {
    let Picture {
        path,
        size,
        modified,
        mark,
    } = picture;
    if words.known(key(picture)).is_some() {
        return Ok(true);
    }
    let carried = words.carry(path, *size, *modified, *mark)?;
    if carried {
        let unreadable = words.known(key(picture)) == Some(false);
        shared.kept(words, picture, unreadable);
    }
    Ok(carried)
}

/// Calls `each` for every picture in `folders` worth reading, with its path,
/// size and time. Leaves out folders below them where programs keep files, and
/// Apple's photo libraries, which hold several copies of each picture.
fn wanted(snapshot: &Snapshot, folders: &[PathBuf], mut each: impl FnMut(&Path, u64, i64)) {
    let mut vendors = Vendors::default();
    let mut full = PathBuf::new();
    for (i, top) in folders.iter().enumerate() {
        if folders[..i].contains(top) {
            continue;
        }
        // One folder in another has its turn by itself.
        let inner: Vec<_> = folders
            .iter()
            .filter(|f| *f != top && f.starts_with(top))
            .collect();
        snapshot.each_within(top, |folder, path| {
            let mut skip = None;
            for e in folder.entries() {
                if e.kind() != Kind::Image || !(LEAST..=MOST_BYTES).contains(&e.size()) {
                    continue;
                }
                let ending = folder.folded(e).rsplit('.').next().unwrap_or("");
                if !ENDINGS.contains(&ending) {
                    continue;
                }
                if *skip.get_or_insert_with(|| {
                    let library = |p: &Path| p.extension().is_some_and(|e| e == "photoslibrary");
                    inner.iter().any(|f| path.starts_with(f))
                        || path.ancestors().take_while(|p| *p != top).any(library)
                        || vendors.noisy_below(snapshot, folder, path, top)
                }) {
                    break;
                }
                full.clear();
                full.push(path);
                full.push(&*folder.name(e));
                each(&full, e.size(), e.modified());
            }
        });
    }
}

/// Whether a picture the index does not list may still be there, on a drive
/// that is not. `parent` is the folder it was in.
fn away(snapshot: &Snapshot, parent: &Path) -> bool {
    // Where a drive that is plugged in shows up, and how many names below.
    const DRIVES: [(&str, usize); 4] = [
        ("/media", 2),
        ("/run/media", 2),
        ("/mnt", 1),
        ("/Volumes", 1),
    ];
    // An empty folder may stay in the drive's place.
    let empty = |drive: &Path| snapshot.find(drive).is_none_or(|f| f.entries().is_empty());
    let unplugged = |(place, below): &(&str, usize)| {
        let names = parent.strip_prefix(place).ok()?;
        let drive: PathBuf = names.components().take(*below).collect();
        let is_one = !drive.as_os_str().is_empty();
        is_one.then(|| empty(&Path::new(place).join(drive)))
    };
    // Set aside as far as it was read: a drive may go while it is still listed.
    let aside = |p: &Path| empty(p) && snapshot.parked.iter().any(|v| v.find(p).is_some());
    snapshot.parked.iter().any(|v| v.find(parent).is_some())
        || parent.ancestors().any(aside)
        || !parent.ancestors().any(|p| snapshot.find(p).is_some())
        || cfg!(unix) && DRIVES.iter().find_map(unplugged) == Some(true)
}

/// The thread that opens the words, looks for what is gone, and sees to it
/// that the file is safe. It also runs while reading is paused or has stopped.
struct Keeper {
    shared: Arc<Shared>,
    begin: Box<dyn Fn(IndexShelf) -> io::Result<Background> + Send>,
    // Whether the words of all other folders are gone.
    tidy: bool,
    // Pictures the index does not list any more, and since when.
    missed: HashMap<Key, Instant>,
    looked: Option<Instant>,
}

impl Keeper {
    fn run(mut self) {
        let Some(words) = self.open() else { return };
        loop {
            // In this order: words that are to go do so first.
            let Some((changed, look, save)) = self.wait() else {
                return;
            };
            if changed {
                self.change(&words);
            }
            if changed || look {
                self.look(&words);
            }
            if save {
                lock(&self.shared.desk).unsaved = None;
                let saved = words.sync().is_ok();
                self.tidy = self.tidy || self.outside(&words);
                if !(saved && self.tidy) {
                    lock(&self.shared.desk).unsaved = Some(Instant::now());
                }
            }
        }
    }

    // Tried until it works: another copy may have them only until it ends.
    fn open(&self) -> Option<Arc<Words>> {
        loop {
            let why = match Words::open(&self.shared.path) {
                Ok(words) => {
                    let words = Arc::new(words);
                    // Not held on to by the words, which it holds itself.
                    let shared = Arc::downgrade(&self.shared);
                    words.watch(move || {
                        if let Some(shared) = shared.upgrade() {
                            shared.tell(News::Words);
                        }
                    });
                    let _ = self.shared.words.set(words.clone());
                    lock(&self.shared.desk).standing.state = State::Reading;
                    self.shared.tell(News::Progress);
                    return Some(words);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Stop::Taken,
                Err(_) => Stop::Unsaved,
            };
            let mut desk = lock(&self.shared.desk);
            desk.standing.state = State::Stopped(why);
            let long = self.shared.every;
            let waited = self
                .shared
                .bell
                .wait_timeout_while(desk, long, |desk| !desk.ended);
            if waited.unwrap_or_else(PoisonError::into_inner).0.ended {
                return None;
            }
        }
    }

    // Until there is something to do: whether the folders are others, and
    // whether it is time to look and to save. None at the end.
    fn wait(&self) -> Option<(bool, bool, bool)> {
        let every = self.shared.every;
        let mut desk = lock(&self.shared.desk);
        loop {
            if desk.ended {
                return None;
            }
            // Without an index there will be another.
            let there = desk.snapshot.strong_count() > 0;
            let again = self.looked.map(|at| at + every);
            let look = match desk.given {
                _ if !there => None,
                Some(at) => Some(again.unwrap_or(at).max(at + every / 12)),
                None if self.missed.is_empty() => None,
                None => again,
            };
            let save = desk.unsaved.map(|at| at + every);
            let now = Instant::now();
            let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
            if desk.changed || due(look) || due(save) {
                let changed = std::mem::take(&mut desk.changed);
                return Some((changed, due(look), due(save)));
            }
            let bell = &self.shared.bell;
            desk = match look.into_iter().chain(save).min() {
                Some(at) => {
                    let waited = bell.wait_timeout(desk, at - now);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => bell.wait(desk).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    // Whether no words of other folders are left.
    fn outside(&self, words: &Words) -> bool {
        let folders = lock(&self.shared.desk).folders.clone();
        words.remove_outside(&folders).is_ok()
    }

    fn change(&mut self, words: &Arc<Words>) {
        let background = self.shared.background();
        let stopped = |b: &Arc<Background>| matches!(b.progress().state, State::Stopped(_));
        let running = background.filter(|b| !stopped(b));
        if let Some(background) = &running {
            background.changed();
        }
        self.tidy = self.outside(words);
        self.missed.clear();
        lock(&self.shared.desk).unsaved = Some(Instant::now());
        // Also after it ended by itself: with a folder less there may be room.
        if running.is_none() {
            let begun = (self.begin)(IndexShelf {
                shared: self.shared.clone(),
                words: words.clone(),
            });
            if begun.is_err() {
                lock(&self.shared.desk).standing.state = State::Stopped(Stop::Failing);
            }
            *lock(&self.shared.background) = begun.ok().map(Arc::new);
            self.shared.hold();
        }
    }

    fn look(&mut self, words: &Words) {
        let Some((snapshot, folders)) = self.shared.now() else {
            return;
        };
        let before = {
            let mut desk = lock(&self.shared.desk);
            desk.given = None;
            desk.kept
        };
        let begun = Instant::now();
        let (mut all, mut unreadable, mut met) = (0, 0, vec![]);
        wanted(&snapshot, &folders, |path, size, modified| {
            all += 1;
            let key = Key::new(path, size, modified);
            if let Some(read) = words.known(key) {
                unreadable += usize::from(!read);
                met.push(key);
            }
        });
        met.sort_unstable();
        let read = met.len();
        let news = {
            let mut desk = lock(&self.shared.desk);
            if desk.kept != before {
                // Read meanwhile, so not surely counted. Next time then.
                desk.given.get_or_insert(begun);
            }
            let was = desk.standing;
            if !desk.changed {
                desk.standing.waiting = false;
                (desk.standing.read, desk.standing.all) = (read, all);
                desk.standing.unreadable = unreadable;
            }
            desk.standing != was
        };
        if news {
            self.shared.tell(News::Progress);
        }
        let mut gone = HashMap::new();
        if words.len() > read {
            // Pictures of one folder mostly come one after another.
            let mut last = (PathBuf::new(), true);
            words.missing(
                |key| met.binary_search(&key).is_ok(),
                |key, path, as_it_was| {
                    let parent = path.parent().unwrap_or(path);
                    if last.0 != parent {
                        last = (parent.to_owned(), away(&snapshot, parent));
                    }
                    if !last.1 {
                        gone.insert(key, as_it_was);
                    }
                },
            );
        }
        let mut moved = vec![];
        if all > read && !gone.is_empty() {
            let like: HashSet<_> = gone.values().collect();
            wanted(&snapshot, &folders, |path, size, modified| {
                if like.contains(&(size, modified))
                    && words.known(Key::new(path, size, modified)).is_none()
                {
                    moved.push((path.to_owned(), size, modified));
                }
            });
        }
        drop(snapshot);
        let took = begun.elapsed();
        trace(|| format!("pictures: {read} of {all} read, looked for {took:?}"));
        self.carry(words, moved);
        // Missing in two looks far enough apart. One on its way to another
        // folder has been found there by now.
        self.missed.retain(|key, _| gone.contains_key(key));
        for key in gone.into_keys() {
            self.missed.entry(key).or_insert(begun);
        }
        let over =
            |(key, since): (&Key, &Instant)| (begun - *since >= self.shared.every).then_some(*key);
        let over: Vec<_> = self.missed.iter().filter_map(over).collect();
        if !over.is_empty() {
            for key in &over {
                self.missed.remove(key);
            }
            // What fails here is tried again when saving.
            let _ = words.remove(&over);
            lock(&self.shared.desk).unsaved.get_or_insert(begun);
        }
        self.looked = Some(begun);
        if all > read
            && let Some(background) = self.shared.background()
        {
            background.wake();
        }
    }

    // Pictures as large and as old as ones that are gone, so they may be the
    // same under another name. Not left to the reader, which may be paused or
    // have newer ones to read for hours, with the words long gone by then.
    fn carry(&self, words: &Words, moved: Vec<(PathBuf, u64, i64)>) {
        for (path, size, modified) in moved {
            let desk = lock(&self.shared.desk);
            if desk.ended || desk.changed {
                return;
            }
            drop(desk);
            let pass = eject::pass(&path);
            let mark = pass
                .as_ref()
                .and_then(|_| ocr::open(&path).ok())
                .and_then(|file| identity(&file));
            let picture = Picture {
                path,
                size,
                modified,
                mark: mark.unwrap_or(0),
            };
            let _ = carry(&self.shared, words, &picture);
        }
    }
}

impl Standing {
    /// Whether pictures are still to be read, or it is not known yet.
    pub fn unfinished(&self) -> bool {
        self.waiting || self.read < self.all
    }
}

impl fmt::Display for Standing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        use super::Pause::*;
        let why = match self.state {
            State::Stopped(Stop::Taken) => {
                return f.write_str("Another copy of the app has the saved words.");
            }
            _ if self.waiting => return f.write_str("Waiting for the index."),
            State::Reading | State::Idle => "",
            State::Paused(Battery) => " Paused on battery.",
            State::Paused(Busy) => " Paused while the computer is busy.",
            State::Paused(FullScreen) => " Paused while an app fills the screen.",
            State::Held => " Paused.",
            State::Stopped(Stop::Full) => {
                " Stopped: the saved words reached 256 MB. Remove a folder to go on."
            }
            State::Stopped(Stop::Failing) => {
                " Stopped: the text reader keeps failing. It is tried again at the next start."
            }
            State::Stopped(Stop::NoLanguage) => {
                " Stopped: the computer has no language to read pictures in."
            }
            State::Stopped(Stop::Unsaved) => " Stopped: the words could not be saved.",
        };
        let (read, all) = (number(self.read), number(self.all));
        let pictures = if self.all == 1 { "picture" } else { "pictures" };
        if self.read < self.all {
            return write!(f, "{read} of {all} {pictures} read.{why}");
        }
        match self.all {
            0 => return f.write_str("No pictures found."),
            1 => f.write_str("1 picture read.")?,
            _ => write!(f, "All {all} pictures read.")?,
        }
        if self.unreadable > 0 {
            write!(f, " {} could not be read.", number(self.unreadable))?;
        }
        Ok(())
    }
}

fn number(n: usize) -> String {
    let mut s = n.to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Directory;

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("bit-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir(&folder).unwrap();
            Self(folder)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(path: &str, names: &[&str]) -> Directory {
        let mut dir = Directory::new(Arc::from(Path::new(path)));
        for name in names {
            dir.push(name, false, 10_000, 20);
        }
        dir
    }
    fn index(dirs: &[(&str, &[&str])]) -> Snapshot {
        Snapshot::from_dirs(dirs.iter().map(|(path, names)| dir(path, names)).collect())
    }
    fn found(snapshot: &Snapshot, folders: &[&str]) -> Vec<String> {
        let folders: Vec<_> = folders.iter().map(PathBuf::from).collect();
        let mut all = vec![];
        wanted(snapshot, &folders, |path, _, _| {
            all.push(path.to_string_lossy().replace('\\', "/"));
        });
        all.sort_unstable();
        all
    }
    fn wait_for(what: &str, done: impl Fn() -> bool) {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed() < Duration::from_secs(20), "no {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn only_pictures_of_people_are_wanted() {
        let mut home = dir(
            "/home/me",
            &["Shot.PNG", "a.jpeg", "b.svg", "c.psd", "png", "d.txt"],
        );
        home.push("icon.png", false, LEAST - 1, 20);
        home.push("least.png", false, LEAST, 20);
        home.push("scan.tiff", false, MOST_BYTES + 1, 20);
        let one: &[&str] = &["x.png"];
        let others = [
            dir("/home/me/.cache/app", one),
            dir("/home/me/.shots", one),
            dir("/home/me/.shots/node_modules", one),
            dir("/home/me/.shots/today", one),
            dir("/home/me/My.photoslibrary/originals", one),
            dir("/home/me/code", &["go.mod"]),
            dir("/home/me/code/vendor/lib", one),
            dir("/home/me/shop/vendor/tent", one),
            dir("/usr/share/icons", one),
        ];
        let snapshot = Snapshot::from_dirs(std::iter::once(home).chain(others).collect());
        let mine = [
            "/home/me/Shot.PNG",
            "/home/me/a.jpeg",
            "/home/me/least.png",
            "/home/me/shop/vendor/tent/x.png",
        ];
        assert_eq!(found(&snapshot, &["/"]), mine);
        assert_eq!(found(&snapshot, &["/home/me"]), mine);
        // Each once, and a hidden folder too where it was chosen itself.
        let hidden = ["/home/me/.shots/today/x.png", "/home/me/.shots/x.png"];
        assert_eq!(found(&snapshot, &["/home/me/.shots"]), hidden);
        let both = found(&snapshot, &["/home/me", "/home/me/.shots", "/home/me"]);
        assert_eq!(both, [&hidden[..], &mine].concat());
        assert!(found(&snapshot, &[]).is_empty());
    }

    #[test]
    fn a_drive_that_is_not_there_is_no_deletion() {
        let mut snapshot = index(&[
            ("/home/me", &[]),
            ("/home/me/Pictures", &["a.png"]),
            ("/media/me", &[]),
            ("/mnt/nas", &[]),
            ("/mnt/disk", &["a.png"]),
        ]);
        let gone = index(&[("/data/trip", &["a.png"]), ("/home/me/old", &["a.png"])]);
        snapshot.parked = gone.views;
        // It went before all of it was listed, and an empty folder stays.
        let half = index(&[("/srv/disk", &[])]);
        snapshot.views.extend(half.views.iter().cloned());
        snapshot.parked.extend(half.views);
        let away = |parent: &str| away(&snapshot, parent.as_ref());
        assert!(!away("/home/me/Pictures"));
        assert!(!away("/home/me/Pictures/deleted/too"));
        assert!(away("/srv/disk/photos"));
        // Set aside by the index, or in no location it has now.
        assert!(away("/data/trip") && away("/home/me/old") && away("/elsewhere"));
        if cfg!(unix) {
            assert!(away("/media/me/stick/photos") && away("/mnt/nas/photos"));
            assert!(!away("/mnt/disk/photos"));
        }
    }

    // The shelf by itself, with nobody who reads.
    fn alone(path: &Path, folders: &[&str], every: Duration) -> (Pictures, IndexShelf) {
        let (tx, rx) = std::sync::mpsc::channel();
        let folders = folders.iter().map(PathBuf::from).collect();
        let pictures = Pictures::start_with(path, folders, every, move |shelf| {
            let _ = tx.send(shelf);
            Err(io::ErrorKind::Unsupported.into())
        });
        (pictures.unwrap(), rx.recv().unwrap())
    }

    #[test]
    fn the_newest_few_pictures_come_first() {
        let temp = Temp::new("shelf-few");
        let minute = Duration::from_secs(60);
        let (pictures, mut shelf) = alone(&temp.0.join("pictures.bin"), &["/p"], minute);
        let passed = Passed::default();
        assert!(shelf.next(&passed).is_empty());
        let mut dir = Directory::new(Arc::from(Path::new("/p")));
        for n in 0..500 {
            // In no order of time.
            dir.push(&format!("{n}.png"), false, 10_000, n * 7 % 500);
        }
        let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
        pictures.give(&snapshot);
        let mut last = 500;
        for _ in 0..3 {
            let next = shelf.next(&passed);
            assert_eq!(next.len(), FEW);
            for picture in &next {
                last -= 1;
                assert_eq!(picture.modified, last);
                shelf.keep(picture, Found::Words("some".into())).unwrap();
            }
        }
        // Not kept for a folder that was taken off the list just then.
        let late = shelf.next(&passed).remove(0);
        lock(&pictures.shared.desk).folders = vec!["/q".into()];
        shelf.keep(&late, Found::Words("some".into())).unwrap();
        assert_eq!(pictures.words().unwrap().known(key(&late)), None);
        // Closed words know of no picture, which is no reason to read them all.
        lock(&pictures.shared.desk).folders = vec!["/p".into()];
        assert_eq!(shelf.next(&passed).len(), FEW);
        pictures.forget().unwrap();
        assert!(shelf.next(&passed).is_empty());
        // The index is not held on to.
        drop(snapshot);
        assert!(pictures.shared.now().is_none());
    }

    #[test]
    fn words_go_after_two_looks() {
        let temp = Temp::new("shelf-gone");
        let every = Duration::from_millis(600);
        let path = temp.0.join("pictures.bin");
        {
            let words = Words::open(&path).unwrap();
            let all = [
                ("/p", "a.png"),
                ("/p", "b.png"),
                ("/p/sub", "c.png"),
                ("/q", "d.png"),
                ("/away", "e.png"),
            ];
            for (folder, name) in all {
                let (path, some) = (Path::new(folder).join(name), words::Found::Words("some"));
                words.add(&path, 10_000, 20, None, some).unwrap();
            }
            words.close().unwrap();
        }
        let (pictures, _shelf) = alone(&path, &["/p", "/away"], every);
        // What is in no folder on the list goes without a look.
        wait_for("words", || pictures.words().is_some_and(|w| w.len() == 4));
        let words = pictures.words().unwrap();
        let all = Arc::new(index(&[
            ("/p", &["a.png", "b.png"]),
            ("/p/sub", &["c.png"]),
        ]));
        pictures.give(&all);
        wait_for("look", || !pictures.progress().waiting);
        assert_eq!((pictures.progress().read, pictures.progress().all), (3, 3));
        // One is gone, one was gone for a moment only. Half an index shows
        // nothing.
        let half = Arc::new(Snapshot {
            scanning: true,
            ..index(&[("/p", &[])])
        });
        pictures.give(&half);
        std::thread::sleep(every * 2);
        assert_eq!(words.len(), 4);
        let less = Arc::new(index(&[("/p", &["a.png"])]));
        pictures.give(&less);
        wait_for("first look", || pictures.progress().all == 1);
        assert_eq!(words.len(), 4);
        let back = Arc::new(index(&[("/p", &["a.png", "b.png"])]));
        pictures.give(&back);
        wait_for("second look", || words.len() == 3);
        let left =
            |folder: &str, name| words.known(Key::new(&Path::new(folder).join(name), 10_000, 20));
        assert_eq!(left("/p", "b.png"), Some(true));
        assert_eq!(left("/p/sub", "c.png"), None);
        assert_eq!(left("/away", "e.png"), Some(true));
        // The other folder goes at once, wherever it is.
        pictures.change(vec!["/p".into()]);
        wait_for("change", || words.len() == 2);
        pictures.forget().unwrap();
        assert!(!path.exists() && words.is_empty());
        pictures.forget().unwrap();
    }

    #[test]
    fn another_copy_keeps_its_words() {
        let temp = Temp::new("shelf-two");
        let path = temp.0.join("pictures.bin");
        let other = Words::open(&path).unwrap();
        let every = Duration::from_millis(50);
        let begin = |_| Err(io::ErrorKind::Unsupported.into());
        let pictures = Pictures::start_with(&path, vec![], every, begin).unwrap();
        let taken = State::Stopped(Stop::Taken);
        wait_for("answer", || pictures.progress().state == taken);
        assert!(pictures.words().is_none());
        other.close().unwrap();
        wait_for("words", || pictures.words().is_some());
    }

    #[test]
    fn progress_is_told_in_words() {
        let mut standing = Standing {
            read: 1_240,
            all: 8_000,
            ..Standing::default()
        };
        assert_eq!(standing.to_string(), "1,240 of 8,000 pictures read.");
        standing.state = State::Paused(crate::pictures::Pause::Battery);
        let paused = "1,240 of 8,000 pictures read. Paused on battery.";
        assert_eq!(standing.to_string(), paused);
        (standing.read, standing.unreadable) = (8_000, 12);
        let all = "All 8,000 pictures read. 12 could not be read.";
        assert_eq!(standing.to_string(), all);
        standing.waiting = true;
        assert_eq!(standing.to_string(), "Waiting for the index.");
        let mut one = Standing {
            all: 1,
            ..Standing::default()
        };
        assert_eq!(one.to_string(), "0 of 1 picture read.");
        assert!(one.unfinished());
        one.read = 1;
        assert_eq!(one.to_string(), "1 picture read.");
        assert!(!one.unfinished());
        assert_eq!(number(1_234_567), "1,234,567");
    }
}
