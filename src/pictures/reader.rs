//! The thread that has pictures read one after another, out of everyone's way.
use super::{
    Engine,
    machine::{Pause, Pauses},
};
use crate::ocr::{self, Refused};
use std::{
    collections::{HashSet, VecDeque},
    fs::File,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

/// A picture as the index tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub path: PathBuf,
    pub size: u64,
    /// In seconds, as `Entry::modified` gives it.
    pub modified: i64,
    /// Left to the shelf, such as for which file it is on its drive.
    pub mark: u64,
}

/// What reading a picture came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Words(String),
    Nothing,
    /// It cannot be read, now or later.
    Unreadable,
}

/// Why reading ended by itself. It begins again with a new `Background`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It failed five times in a row, which is not the fault of the pictures.
    /// None of those five is kept as unreadable.
    Failing,
    /// The computer has no language to read pictures in.
    NoLanguage,
    /// The saved words are as large as they may get.
    Full,
    /// The words could not be saved.
    Unsaved,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Or looking for what to read, as at first.
    #[default]
    Reading,
    /// Nothing is left to read, until `wake`.
    Idle,
    Paused(Pause),
    /// By `Background::pause`.
    Held,
    Stopped(Stop),
}

/// How far this run has come. The shelf knows of those before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub state: State,
    /// Kept, whatever was found in them.
    pub read: u64,
    /// Those of them that could not be read.
    pub unreadable: u64,
    /// Passed over for now: changed, locked, or only online.
    pub passed: u64,
}

/// Where pictures come from and their words go. Called by the thread of
/// `Background` alone.
pub trait Shelf: Send {
    /// The next few pictures to read, best first. Leaves out those it was
    /// given anything for with `keep`, those in `passed`, and those over
    /// `ocr::MOST_BYTES`. None leaves the thread asleep until `wake`.
    fn next(&mut self, passed: &Passed) -> Vec<Picture>;

    /// The picture, just opened and as it should be. True where its words are
    /// known already, as for one that was moved, which leaves it at that.
    fn known(&mut self, _picture: &mut Picture, _file: &File) -> bool {
        false
    }

    /// Takes what was found, or says why reading cannot go on.
    fn keep(&mut self, picture: &Picture, found: Found) -> Result<(), Stop>;
}

/// Pictures not to be tried again in this run, as they were at that time.
#[derive(Default)]
pub struct Passed(HashSet<u64>);

impl Passed {
    pub fn has(&self, path: &Path, size: u64, modified: i64) -> bool {
        self.0.contains(&Self::key(path, size, modified))
    }

    fn add(&mut self, p: &Picture) {
        self.0.insert(Self::key(&p.path, p.size, p.modified));
    }

    fn key(path: &Path, size: u64, modified: i64) -> u64 {
        let mut hasher = DefaultHasher::new();
        (path, size, modified).hash(&mut hasher);
        hasher.finish()
    }
}

/// Asks whether to wait, given the processor time reading took so far.
type Ask = Box<dyn FnMut(Duration) -> Option<Pause> + Send>;

// Failures in a row that end it.
const FAILURES: u32 = 5;
// How often it looks whether a pause is over.
const AGAIN: Duration = Duration::from_secs(15);
// How long the helper is kept when there is nothing to read.
const LINGER: Duration = Duration::from_secs(30);

/// Reads pictures on a thread of its own until dropped.
pub struct Background(Arc<Shared>);

#[derive(Default)]
struct Shared {
    control: Mutex<Control>,
    bell: Condvar,
    // Held while the shelf is called.
    shelf: Mutex<()>,
    // Paused or stopped, for what cannot wait for a lock.
    halt: AtomicBool,
}

#[derive(Default)]
struct Control {
    held: bool,
    stopped: bool,
    woken: bool,
    progress: Progress,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Background {
    pub fn start(engine: Box<dyn Engine>, shelf: impl Shelf + 'static) -> io::Result<Self> {
        let mut pauses = Pauses::default();
        Self::start_with(engine, shelf, move |own| pauses.ask(own))
    }

    /// The same with another way to tell when to wait.
    pub fn start_with(
        engine: Box<dyn Engine>,
        shelf: impl Shelf + 'static,
        ask: impl FnMut(Duration) -> Option<Pause> + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::<Shared>::default();
        let mut work = Work {
            shared: shared.clone(),
            engine,
            shelf: Box::new(shelf),
            ask: Box::new(ask),
            passed: Passed::default(),
            queue: VecDeque::new(),
            doubtful: vec![],
            failures: 0,
        };
        std::thread::Builder::new()
            .name("pictures".into())
            .spawn(move || {
                if let Err(Some(why)) = work.run() {
                    work.say(State::Stopped(why));
                }
            })?;
        Ok(Self(shared))
    }

    /// Stops at once, giving up the picture under way, until `resume`.
    pub fn pause(&self) {
        self.set(true);
    }

    pub fn resume(&self) {
        self.set(false);
    }

    fn set(&self, held: bool) {
        let mut control = lock(&self.0.control);
        control.held = held;
        self.0.halt.store(held || control.stopped, SeqCst);
        self.0.bell.notify_all();
    }

    /// There may be something new to read.
    pub fn wake(&self) {
        lock(&self.0.control).woken = true;
        self.0.bell.notify_all();
    }

    pub fn progress(&self) -> Progress {
        lock(&self.0.control).progress
    }
}

impl Drop for Background {
    /// Once this returns the shelf is not called any more. The helper ends
    /// within about 100 ms, or with the app.
    fn drop(&mut self) {
        lock(&self.0.control).stopped = true;
        self.0.halt.store(true, SeqCst);
        self.0.bell.notify_all();
        drop(lock(&self.0.shelf));
    }
}

struct Work {
    shared: Arc<Shared>,
    engine: Box<dyn Engine>,
    shelf: Box<dyn Shelf>,
    ask: Ask,
    passed: Passed,
    queue: VecDeque<Picture>,
    // What it failed at since it last read one. Kept as unreadable once
    // another one shows that reading works.
    doubtful: Vec<Picture>,
    failures: u32,
}

/// The thread is to end, by itself for a reason, or as it was told to.
type Go<T = ()> = Result<T, Option<Stop>>;

impl Work {
    fn run(&mut self) -> Go {
        loop {
            self.held()?;
            if self.queue.is_empty() {
                lock(&self.shared.control).woken = false;
                let next = self.with_shelf(|shelf, passed| shelf.next(passed))?;
                let new = |p: &Picture| !self.passed.has(&p.path, p.size, p.modified);
                self.queue = next.into_iter().filter(new).collect();
            }
            if self.queue.is_empty() {
                self.say(State::Idle);
                if !self.wait(Some(LINGER), true)? {
                    self.engine.rest();
                    self.wait(None, true)?;
                }
                continue;
            }
            if let Some(why) = (self.ask)(self.engine.used()) {
                self.say(State::Paused(why));
                self.engine.rest();
                self.wait(Some(AGAIN), false)?;
                continue;
            }
            self.say(State::Reading);
            if let Some(picture) = self.queue.pop_front() {
                let begun = Instant::now();
                if self.one(picture)? {
                    // As long as it took, so half of one processor at most.
                    self.wait(Some(begun.elapsed()), false)?;
                }
            }
        }
    }

    /// Reads one picture. False where there was nothing to do.
    fn one(&mut self, mut picture: Picture) -> Go<bool> {
        let shared = self.shared.clone();
        let halt = move || shared.halt.load(SeqCst);
        let loaded = load(&mut picture, &halt, |picture, file| {
            self.with_shelf(|shelf, _| shelf.known(picture, file))
        })?;
        let bytes = match loaded {
            Loaded::Bytes(bytes) => bytes,
            Loaded::Known => {
                lock(&self.shared.control).progress.read += 1;
                return Ok(false);
            }
            Loaded::Halted => {
                self.queue.push_front(picture);
                return Ok(false);
            }
            Loaded::Passed => {
                self.passed.add(&picture);
                lock(&self.shared.control).progress.passed += 1;
                return Ok(false);
            }
        };
        // Told from its first bytes, before anything is started for it.
        match ocr::worth_reading(&bytes) {
            Ok(true) => {}
            Ok(false) => return self.keep(&picture, Found::Nothing).map(|()| false),
            Err(_) => return self.keep(&picture, Found::Unreadable).map(|()| false),
        }
        match self.engine.read(bytes, &halt) {
            Ok(text) => {
                self.failures = 0;
                for picture in std::mem::take(&mut self.doubtful) {
                    self.keep(&picture, Found::Unreadable)?;
                }
                let found = if text.is_empty() {
                    Found::Nothing
                } else {
                    Found::Words(text)
                };
                self.keep(&picture, found)?;
            }
            Err(Refused::Picture(_)) => self.keep(&picture, Found::Unreadable)?,
            Err(Refused::Stopped) => {
                self.queue.push_front(picture);
                return Ok(false);
            }
            Err(Refused::NoLanguage) => return Err(Some(Stop::NoLanguage)),
            Err(why) => {
                self.failures += 1;
                if matches!(why, Refused::Engine(_)) {
                    // It did not get to the picture.
                    self.queue.push_front(picture);
                } else {
                    self.passed.add(&picture);
                    self.doubtful.push(picture);
                }
                if self.failures == FAILURES {
                    return Err(Some(Stop::Failing));
                }
            }
        }
        Ok(true)
    }

    fn keep(&mut self, picture: &Picture, found: Found) -> Go {
        let unreadable = found == Found::Unreadable;
        self.with_shelf(|shelf, _| shelf.keep(picture, found))?
            .map_err(Some)?;
        let progress = &mut lock(&self.shared.control).progress;
        progress.read += 1;
        progress.unreadable += u64::from(unreadable);
        Ok(())
    }

    /// Calls the shelf, unless it was let go of.
    fn with_shelf<T>(&mut self, call: impl FnOnce(&mut dyn Shelf, &Passed) -> T) -> Go<T> {
        let _held = lock(&self.shared.shelf);
        if lock(&self.shared.control).stopped {
            return Err(None);
        }
        Ok(call(&mut *self.shelf, &self.passed))
    }

    fn say(&self, state: State) {
        lock(&self.shared.control).progress.state = state;
    }

    /// Waits while paused by the person.
    fn held(&mut self) -> Go {
        if lock(&self.shared.control).held {
            self.engine.rest();
        }
        let mut control = lock(&self.shared.control);
        while control.held && !control.stopped {
            control.progress.state = State::Held;
            control = self
                .shared
                .bell
                .wait(control)
                .unwrap_or_else(|e| e.into_inner());
        }
        if control.stopped { Err(None) } else { Ok(()) }
    }

    /// Waits so long, or for ever. True where it was cut short: by a pause,
    /// or by `wake` if that is waited for.
    fn wait(&self, long: Option<Duration>, wake: bool) -> Go<bool> {
        let begun = Instant::now();
        let mut control = lock(&self.shared.control);
        loop {
            if control.stopped {
                return Err(None);
            }
            if control.held || wake && control.woken {
                return Ok(true);
            }
            // With no end, an hour at a time.
            let left = long.map_or(Duration::from_secs(3600), |l| {
                l.saturating_sub(begun.elapsed())
            });
            if left.is_zero() {
                return Ok(false);
            }
            control = self
                .shared
                .bell
                .wait_timeout(control, left)
                .map_or_else(|e| e.into_inner().0, |(control, _)| control);
        }
    }
}

enum Loaded {
    Bytes(Vec<u8>),
    /// Its words are there already.
    Known,
    /// Not as the index says, or not to be had now.
    Passed,
    Halted,
}

/// Reads the file, if it is and stays the one the index tells of. A copy that
/// is still being written would otherwise be kept as damaged.
fn load(
    picture: &mut Picture,
    halt: &dyn Fn() -> bool,
    known: impl FnOnce(&mut Picture, &File) -> Go<bool>,
) -> Go<Loaded> {
    const PIECE: u64 = 1 << 20;
    let Ok(mut file) = ocr::open(&picture.path) else {
        return Ok(Loaded::Passed);
    };
    let (size, modified) = (picture.size, picture.modified);
    // The index keeps whole seconds, the file knows better.
    let stamp = |file: &File| {
        let now = file.metadata().ok()?;
        let seconds = crate::index::modified(&now).clamp(0, i64::from(u32::MAX));
        (now.len() == size && seconds == modified).then(|| now.modified().ok())
    };
    let Some(before) = stamp(&file) else {
        return Ok(Loaded::Passed);
    };
    if known(picture, &file)? {
        return Ok(Loaded::Known);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    loop {
        if halt() {
            return Ok(Loaded::Halted);
        }
        match (&mut file).take(PIECE).read_to_end(&mut bytes) {
            Ok(0) => break,
            Ok(_) if bytes.len() as u64 <= size => {}
            _ => return Ok(Loaded::Passed),
        }
    }
    if bytes.len() as u64 != size || stamp(&file) != Some(before) {
        return Ok(Loaded::Passed);
    }
    Ok(Loaded::Bytes(bytes))
}
