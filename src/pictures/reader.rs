//! The thread that has pictures read one after another, out of everyone's way.
use super::{
    Engine,
    machine::{Pause, Pauses},
};
use crate::{
    eject,
    ocr::{self, Refused},
};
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
    /// It failed five times in a row, and then at a picture known to be good.
    /// So none of those five is kept as unreadable.
    Failing,
    /// The computer has no language to read pictures in.
    NoLanguage,
    /// The saved words are as large as they may get.
    Full,
    /// The words could not be saved.
    Unsaved,
    /// Another copy of the app has the saved words.
    Taken,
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
    /// Passed over for now: changed, locked, only online, or never gotten to.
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

    /// Takes what was found, or says why reading cannot go on. One picture is
    /// always under way, so tell `Background::changed` of a folder that is no
    /// longer wanted, or its words come in here after all.
    fn keep(&mut self, picture: &Picture, found: Found) -> Result<(), Stop>;
}

/// Pictures not to be tried again in this run, as they were at that time.
#[derive(Default)]
pub struct Passed(HashSet<u64>);

impl Passed {
    pub fn has(&self, path: &Path, size: u64, modified: i64) -> bool {
        self.0.contains(&Self::key(path, size, modified))
    }

    /// True where it was not there yet.
    fn add(&mut self, p: &Picture) -> bool {
        self.0.insert(Self::key(&p.path, p.size, p.modified))
    }

    fn remove(&mut self, p: &Picture) {
        self.0.remove(&Self::key(&p.path, p.size, p.modified));
    }

    fn key(path: &Path, size: u64, modified: i64) -> u64 {
        let mut hasher = DefaultHasher::new();
        (path, size, modified).hash(&mut hasher);
        hasher.finish()
    }
}

/// Asks whether to wait, given the processor time reading took so far.
type Ask = Box<dyn FnMut(Duration) -> Option<Pause> + Send>;

// Failures in a row after which it tries `GOOD`.
const FAILURES: u32 = 5;
// Small, and with plain words in it. If this can be read, the pictures it
// failed at are at fault, and not what reads them.
const GOOD: &[u8] = include_bytes!("../../assets/words.png");
// How often it looks whether a pause is over. What could not be started is
// tried again after this long too, then twice as long, and so on.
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
    // Whether to give up the picture under way, for what cannot wait for a
    // lock.
    halt: AtomicBool,
}

impl Shared {
    fn tell(&self, change: impl FnOnce(&mut Control)) {
        let mut control = lock(&self.control);
        change(&mut control);
        let halt = control.held || control.stopped || control.changed;
        self.halt.store(halt, SeqCst);
        self.bell.notify_all();
    }
}

#[derive(Default)]
struct Control {
    held: bool,
    stopped: bool,
    // What the shelf gave out before is not wanted any more.
    changed: bool,
    woken: bool,
    progress: Progress,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Background {
    pub fn start(engine: Box<dyn Engine>, shelf: impl Shelf + 'static) -> io::Result<Self> {
        let mut pauses = Pauses::default();
        Self::start_with(engine, shelf, move |own| pauses.ask(own), AGAIN)
    }

    /// The same with another way to tell when to wait, and how long before
    /// that is asked again or another start is tried.
    pub fn start_with(
        engine: Box<dyn Engine>,
        shelf: impl Shelf + 'static,
        ask: impl FnMut(Duration) -> Option<Pause> + Send + 'static,
        again: Duration,
    ) -> io::Result<Self> {
        let shared = Arc::<Shared>::default();
        let mut work = Work {
            shared: shared.clone(),
            engine,
            shelf: Box::new(shelf),
            ask: Box::new(ask),
            again,
            passed: Passed::default(),
            late: Passed::default(),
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
        self.0.tell(|control| control.held = true);
    }

    pub fn resume(&self) {
        self.0.tell(|control| control.held = false);
    }

    /// There may be something new to read.
    pub fn wake(&self) {
        self.0.tell(|control| control.woken = true);
    }

    /// The folders to read are others now, which the shelf has to know before
    /// this is called. Gives up the picture under way and forgets those that
    /// were to come. Once this returns, the shelf is only given anything for
    /// pictures it is asked for from then on. Waits for a call to the shelf,
    /// so hold nothing the shelf needs.
    pub fn changed(&self) {
        self.0.tell(|control| control.changed = true);
        drop(lock(&self.0.shelf));
    }

    pub fn progress(&self) -> Progress {
        lock(&self.0.control).progress
    }
}

impl Drop for Background {
    /// Once this returns the shelf is not called any more. The helper ends
    /// within about 100 ms, or with the app.
    fn drop(&mut self) {
        self.0.tell(|control| control.stopped = true);
        drop(lock(&self.0.shelf));
    }
}

struct Work {
    shared: Arc<Shared>,
    engine: Box<dyn Engine>,
    shelf: Box<dyn Shelf>,
    ask: Ask,
    again: Duration,
    passed: Passed,
    // Took too long once. The computer may have been busy, so each gets one
    // more try.
    late: Passed,
    queue: VecDeque<Picture>,
    // What it failed at since it last read one. Kept as unreadable once
    // another one, or `GOOD`, shows that reading works.
    doubtful: Vec<Picture>,
    failures: u32,
}

/// The thread is to end, by itself for a reason, or as it was told to.
type Go<T = ()> = Result<T, Option<Stop>>;

impl Work {
    fn run(&mut self) -> Go {
        loop {
            self.held()?;
            self.forget();
            if self.queue.is_empty() {
                lock(&self.shared.control).woken = false;
                let Some(next) = self.with_shelf(|shelf, passed| shelf.next(passed))? else {
                    continue;
                };
                let new = |p: &Picture| !self.passed.has(&p.path, p.size, p.modified);
                self.queue = next.into_iter().filter(new).collect();
            }
            // Also before it sleeps, or what it failed at last would be tried
            // again at every start.
            let check =
                self.failures >= FAILURES || self.queue.is_empty() && !self.doubtful.is_empty();
            if self.queue.is_empty() && !check {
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
                self.wait(Some(self.again), false)?;
                continue;
            }
            self.say(State::Reading);
            let begun = Instant::now();
            let worked = if check {
                self.check()?
            } else if let Some(picture) = self.queue.pop_front() {
                self.one(picture)?
            } else {
                false
            };
            if worked {
                // As long as it took, so half of one processor at most.
                self.wait(Some(begun.elapsed()), false)?;
            }
        }
    }

    /// Lets go of what the shelf gave out, if that is not wanted any more.
    fn forget(&mut self) {
        if !lock(&self.shared.control).changed {
            return;
        }
        self.shared.tell(|control| control.changed = false);
        self.queue.clear();
        // Not known to be unreadable, so the shelf may offer them again.
        for picture in self.doubtful.drain(..) {
            self.passed.remove(&picture);
        }
    }

    /// Reads a picture known to be good, to tell whose fault the failures are.
    /// False where there was nothing to do, or it waited already.
    fn check(&mut self) -> Go<bool> {
        let shared = self.shared.clone();
        match self
            .engine
            .read(GOOD.to_vec(), &move || shared.halt.load(SeqCst))
        {
            Ok(text) if !text.is_empty() => self.works().map(|()| true),
            Err(Refused::Stopped) => Ok(false),
            Err(Refused::NoLanguage) => Err(Some(Stop::NoLanguage)),
            _ if self.failures >= FAILURES => Err(Some(Stop::Failing)),
            _ => self.later(),
        }
    }

    /// Reading works, so what it failed at before is unreadable.
    fn works(&mut self) -> Go {
        self.failures = 0;
        while let Some(picture) = self.doubtful.pop() {
            if !self.keep(&picture, Found::Unreadable)? {
                // `forget` is about to see to it.
                self.doubtful.push(picture);
                break;
            }
        }
        Ok(())
    }

    /// Waits longer after each failure, as for a program that is just being
    /// replaced by a newer one.
    fn later(&mut self) -> Go<bool> {
        self.failures += 1;
        self.wait(Some(self.again * self.failures), false)?;
        Ok(false)
    }

    /// Reads one picture. False where there was nothing to do, or it waited
    /// already.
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
            Loaded::Away => {
                // The shelf offers it again should the drive stay after all.
                self.wait(Some(Duration::from_secs(1)), false)?;
                return Ok(false);
            }
            Loaded::Halted => {
                self.queue.push_front(picture);
                return Ok(false);
            }
            Loaded::Passed => {
                self.pass(&picture);
                return Ok(false);
            }
        };
        // Told from its first bytes, before anything is started for it.
        match ocr::worth_reading(&bytes) {
            Ok(true) => {}
            Ok(false) => return self.keep(&picture, Found::Nothing).map(|_| false),
            Err(_) => return self.keep(&picture, Found::Unreadable).map(|_| false),
        }
        match self.engine.read(bytes, &halt) {
            Ok(text) => {
                self.works()?;
                let found = if text.is_empty() {
                    Found::Nothing
                } else {
                    Found::Words(text)
                };
                self.keep(&picture, found)?;
            }
            Err(Refused::Picture(_)) => {
                self.keep(&picture, Found::Unreadable)?;
            }
            Err(Refused::Stopped) => {
                self.queue.push_front(picture);
                return Ok(false);
            }
            Err(Refused::NoLanguage) => return Err(Some(Stop::NoLanguage)),
            Err(Refused::Engine(_)) => {
                // It did not get to the picture. If it never does, though the
                // good one can be read, the others are not to wait for it.
                if self.failures + 1 < FAILURES {
                    self.queue.push_front(picture);
                } else {
                    self.pass(&picture);
                }
                return self.later();
            }
            Err(Refused::Late) if self.late.add(&picture) => {
                self.failures += 1;
                self.queue.push_back(picture);
            }
            Err(Refused::Late | Refused::Crashed) => {
                self.failures += 1;
                self.passed.add(&picture);
                self.doubtful.push(picture);
            }
        }
        Ok(true)
    }

    fn pass(&mut self, picture: &Picture) {
        self.passed.add(picture);
        lock(&self.shared.control).progress.passed += 1;
    }

    /// False where the picture may not be wanted any more.
    fn keep(&mut self, picture: &Picture, found: Found) -> Go<bool> {
        let unreadable = found == Found::Unreadable;
        let Some(kept) = self.with_shelf(|shelf, _| shelf.keep(picture, found))? else {
            return Ok(false);
        };
        kept.map_err(Some)?;
        let progress = &mut lock(&self.shared.control).progress;
        progress.read += 1;
        progress.unreadable += u64::from(unreadable);
        Ok(true)
    }

    /// Calls the shelf, unless it was let go of, or wants other pictures than
    /// those it gave out.
    fn with_shelf<T>(&mut self, call: impl FnOnce(&mut dyn Shelf, &Passed) -> T) -> Go<Option<T>> {
        let _held = lock(&self.shared.shelf);
        let (stopped, changed) = {
            let control = lock(&self.shared.control);
            (control.stopped, control.changed)
        };
        if stopped {
            return Err(None);
        }
        Ok((!changed).then(|| call(&mut *self.shelf, &self.passed)))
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
    /// by other folders, or by `wake` if that is waited for.
    fn wait(&self, long: Option<Duration>, wake: bool) -> Go<bool> {
        let begun = Instant::now();
        let mut control = lock(&self.shared.control);
        loop {
            if control.stopped {
                return Err(None);
            }
            if control.held || control.changed || wake && control.woken {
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
    /// Its drive is being ejected.
    Away,
    Halted,
}

/// Reads the file, if it is and stays the one the index tells of. A copy that
/// is still being written would otherwise be kept as damaged.
fn load(
    picture: &mut Picture,
    halt: &dyn Fn() -> bool,
    known: impl FnOnce(&mut Picture, &File) -> Go<Option<bool>>,
) -> Go<Loaded> {
    const PIECE: u64 = 1 << 20;
    // A drive being ejected waits for this to end.
    let Some(pass) = eject::pass(&picture.path) else {
        return Ok(Loaded::Away);
    };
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
    match known(picture, &file)? {
        Some(true) => return Ok(Loaded::Known),
        Some(false) => {}
        None => return Ok(Loaded::Halted),
    }
    let mut bytes = Vec::with_capacity(size as usize);
    loop {
        if halt() {
            return Ok(Loaded::Halted);
        }
        if pass.leaving() {
            return Ok(Loaded::Away);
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
