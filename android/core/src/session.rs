//! One index and the searches over it, on threads of their own.
//!
//! The phone decides how long the app may work. `pause` ends every thread
//! that wakes up by itself and writes the index, so an app in the background
//! takes no power. What was indexed stays searchable, and `start` checks it
//! against the disk again.
use biteverything::{
    filters,
    index::{self, Settings, Snapshot},
    opened::{self, Keeper, Opened},
    search::{Query, Results},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Who is told what was found. Called from the session's threads.
pub trait Sink: Send + Sync + 'static {
    /// The results of search `id`, the latest one asked for.
    fn found(&self, id: u64, results: Results);
    /// How many files and folders are indexed, and whether that still grows.
    fn indexed(&self, count: usize, scanning: bool);
}

enum Request {
    Search(u64, Query),
    // The number of the indexer it comes from, and what that one has.
    Index(u64, Arc<Snapshot>),
}

/// How often a changing index is searched again while it keeps changing.
/// What a person types never waits for this.
const PACE: Duration = Duration::from_millis(500);
/// The longest such a pause gets, for searches that read files.
const REST: Duration = Duration::from_secs(60);

struct Indexer {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

struct State {
    settings: Settings,
    running: Option<Indexer>,
    // The number of the latest indexer. It goes up with new settings only,
    // so an index of other locations is never mistaken for this one's.
    age: u64,
}

pub struct Session {
    tx: Sender<Request>,
    latest: Arc<AtomicU64>,
    cache: PathBuf,
    state: Mutex<State>,
    opened: Mutex<Arc<Opened>>,
    keeper: Keeper,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

impl Session {
    /// A session that keeps its files in `folder`. Nothing is read before
    /// `start`.
    pub fn new(folder: &Path, settings: Settings, sink: Arc<dyn Sink>) -> Self {
        let (tx, requests) = channel();
        let latest = Arc::new(AtomicU64::new(0));
        let current = latest.clone();
        thread::spawn(move || answer(requests, current, sink));
        let history = folder.join("opened.json");
        Self {
            tx,
            latest,
            cache: folder.join("files.idx"),
            state: Mutex::new(State {
                settings,
                running: None,
                age: 0,
            }),
            opened: Mutex::new(Arc::new(Opened::load(&history))),
            keeper: Keeper::new(history),
        }
    }

    /// Bring the index up to date and keep it so, until `pause`.
    pub fn start(&self) {
        let mut state = lock(&self.state);
        let running = state.running.as_ref();
        if running.is_some_and(|r| !r.stop.load(Ordering::Acquire)) {
            return;
        }
        let before = state.running.take();
        let stop = Arc::new(AtomicBool::new(false));
        let (settings, age) = (state.settings.clone(), state.age);
        let (cache, tx, done) = (self.cache.clone(), self.tx.clone(), stop.clone());
        let thread = thread::spawn(move || {
            // The one before has to be gone, with its last write, before the
            // file is read.
            if let Some(before) = before {
                let _ = before.thread.join();
            }
            if done.load(Ordering::Acquire) {
                return;
            }
            index::run(settings, Some(cache), done, move |s| {
                let _ = tx.send(Request::Index(age, s));
            });
        });
        state.running = Some(Indexer { stop, thread });
    }

    /// Write the index and stop. Returns at once.
    pub fn pause(&self) {
        if let Some(running) = &lock(&self.state).running {
            running.stop.store(true, Ordering::Release);
        }
    }

    /// Index something else from now on. Takes effect at once when running.
    pub fn configure(&self, settings: Settings) {
        let running = {
            let mut state = lock(&self.state);
            if state.settings == settings {
                return;
            }
            state.settings = settings;
            state.age += 1;
            let running = state.running.as_ref();
            running.is_some_and(|r| !r.stop.load(Ordering::Acquire))
        };
        if running {
            self.pause();
            self.start();
        }
    }

    /// Search for something else. The answer comes through the sink, with
    /// the number returned here, and again whenever the index changes.
    pub fn search(&self, mut query: Query) -> u64 {
        query.opened = Some(lock(&self.opened).clone());
        let id = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Request::Search(id, query));
        id
    }

    /// Remember that `path` was opened, so that it comes first next time.
    pub fn opened(&self, path: &Path) {
        let mut all = lock(&self.opened);
        Arc::make_mut(&mut all).add(path, opened::now());
        self.keeper.keep(all.clone());
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pause();
    }
}

/// Whether to show `new` in place of `held`. An indexer that starts again
/// first publishes part of what is known already. Until it has caught up,
/// what is held is the fuller answer.
fn fuller(held: Option<&(u64, Arc<Snapshot>)>, age: u64, new: &Snapshot) -> bool {
    match held {
        Some((of, _)) if age < *of => false,
        Some((of, held)) if age == *of => !new.scanning || new.count >= held.count,
        _ => true,
    }
}

// Answers what is asked until nobody can ask any more.
fn answer(requests: Receiver<Request>, latest: Arc<AtomicU64>, sink: Arc<dyn Sink>) {
    let mut held: Option<(u64, Arc<Snapshot>)> = None;
    let mut wanted: Option<(u64, Query)> = None;
    // The last finished search, for the next letter to narrow and for a
    // change on disk to be taken in without searching afresh.
    let mut last: Option<(Query, Results)> = None;
    // Asked by a person, or for a change of the index at this time or later.
    let (mut asked, mut changed) = (false, false);
    let mut next = Instant::now();
    loop {
        let ready = held.is_some() && wanted.is_some();
        let wait = match (asked, changed) {
            (true, _) if ready => Some(Duration::ZERO),
            (_, true) if ready => Some(next.saturating_duration_since(Instant::now())),
            _ => None,
        };
        let first = match wait {
            Some(wait) => match requests.recv_timeout(wait) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match requests.recv() {
                Ok(request) => Some(request),
                Err(_) => return,
            },
        };
        for request in first.into_iter().chain(requests.try_iter()) {
            match request {
                Request::Search(id, query) => {
                    wanted = Some((id, query));
                    asked = true;
                }
                Request::Index(age, snapshot) => {
                    if fuller(held.as_ref(), age, &snapshot) {
                        sink.indexed(snapshot.count, snapshot.scanning);
                        held = Some((age, snapshot));
                        changed = true;
                    }
                }
            }
        }
        let (Some((_, snapshot)), Some((id, query))) = (&held, &wanted) else {
            continue;
        };
        if !asked && !(changed && Instant::now() >= next) {
            continue;
        }
        let began = Instant::now();
        let stale = || latest.load(Ordering::Relaxed) != *id;
        let before = last.as_ref().map(|(q, r)| (q, r));
        // Only what a person has just asked for is shown while it is being
        // found. Searched again for a change, the whole page stays instead.
        let mut show = |page: Results| {
            if asked && !stale() {
                sink.found(*id, page);
            }
        };
        let found = query.search_live(before, snapshot.clone(), stale, &mut show);
        // Given up for a newer one, which is on its way here.
        let Some(mut results) = found else {
            continue;
        };
        last = Some((query.clone(), results.basis()));
        if results.total == 0 && results.problem.is_none() && !snapshot.scanning {
            if let Some(near) = query.loosely(snapshot.clone(), stale) {
                results = near;
            } else {
                results.suggestion = filters::suggest(snapshot, query, stale);
            }
            if stale() {
                continue;
            }
        }
        sink.found(*id, results);
        // What takes long is not done more than a tenth of the time.
        next = Instant::now() + (began.elapsed() * 10).clamp(PACE, REST);
        (asked, changed) = (false, false);
    }
}
