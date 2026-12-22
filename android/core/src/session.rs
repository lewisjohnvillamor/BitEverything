//! One index and the searches over it, on threads of their own.
//!
//! The phone decides how long the app may work. `pause` ends every thread
//! that wakes up by itself and writes the index, so an app in the background
//! takes no power. What was indexed stays searchable, and `start` checks it
//! against the disk again.
use crate::pictures::{Next, Picture, Pictures};
use biteverything::{
    filters,
    index::{self, Kind, Settings, Snapshot},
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

/// What a search found: pictures by the text in them, then files.
#[derive(Default)]
pub struct Page {
    pub pictures: Vec<Picture>,
    pub files: Results,
}

/// What inside a file is never plain text. Without this, looking inside
/// files would read every photo and video on the phone.
const SEALED: &str = "!ext:jpg,jpeg,png,gif,webp,heic,heif,avif,bmp,tif,tiff,psd,raw,dng,ico,\
mp4,mov,mkv,webm,avi,wmv,m4v,mpeg,3gp,ts,mp3,wav,flac,aac,m4a,ogg,opus,amr,aiff,wma,\
zip,tar,gz,xz,bz2,7z,rar,zst,tgz,apk,apks,xapk,aab,jar,obb,iso,bin,so,dex,\
pdf,doc,docx,xls,xlsx,ppt,pptx,odt,ods,odp,epub,mobi,db,sqlite,crypt14,crypt15,ttf,otf";

/// Who is told what was found. Called from the session's threads.
pub trait Sink: Send + Sync + 'static {
    /// The results of search `id`, the latest one asked for.
    fn found(&self, id: u64, page: Page);
    /// How many files and folders are indexed, and whether that still grows.
    fn indexed(&self, count: usize, scanning: bool);
}

enum Request {
    Search(u64, Ask),
    // The text of one more picture is known.
    Pictured,
    // The number of the indexer it comes from, and what that one has.
    Index(u64, Arc<Snapshot>),
}

struct Ask {
    query: Query,
    // What to look for inside, when not only in names.
    inside: Option<String>,
}

type Held = Arc<Mutex<Option<(u64, Arc<Snapshot>)>>>;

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
    held: Held,
    pictures: Arc<Mutex<Pictures>>,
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
        let held = Held::default();
        let file = folder.join("pictures.jsonl");
        let _ = std::fs::create_dir_all(folder);
        let pictures = Arc::new(Mutex::new(Pictures::load(file)));
        let (index, texts) = (held.clone(), pictures.clone());
        thread::spawn(move || answer(requests, current, sink, index, texts));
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
            held,
            pictures,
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
        self.ask(Ask {
            query,
            inside: None,
        })
    }

    /// The same for what is inside files, and in the text of pictures. The
    /// query's kind says which of the two, or both.
    pub fn search_inside(&self, mut query: Query) -> u64 {
        let text = query.text.replace('"', " ").trim().to_owned();
        query.text = format!("content:\"{text}\" {SEALED}");
        self.ask(Ask {
            query,
            inside: Some(text),
        })
    }

    fn ask(&self, query: Ask) -> u64 {
        let id = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Request::Search(id, query));
        id
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        lock(&self.held).as_ref().map(|h| h.1.clone())
    }

    /// The next picture whose text is to be recognised.
    pub fn next_picture(&self) -> Next {
        lock(&self.pictures).next(self.snapshot().as_ref())
    }

    /// The text in the picture `next_picture` gave.
    pub fn pictured(&self, path: &Path, text: &str) {
        lock(&self.pictures).put(path, text);
        let _ = self.tx.send(Request::Pictured);
    }

    /// The picture `next_picture` gave is left for another time.
    pub fn leave_picture(&self) {
        lock(&self.pictures).leave();
    }

    /// How many pictures are read, of how many.
    pub fn progress(&self) -> (usize, usize) {
        lock(&self.pictures).progress(self.snapshot().as_ref())
    }

    /// Forget the text of every picture.
    pub fn forget_pictures(&self) {
        lock(&self.pictures).clear();
        let _ = self.tx.send(Request::Pictured);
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

fn no_files(snapshot: &Arc<Snapshot>, elapsed: Duration, partial: bool) -> Results {
    let mut none = Results::default();
    none.snapshot = snapshot.clone();
    none.elapsed = elapsed;
    none.partial = partial;
    none
}

// Answers what is asked until nobody can ask any more.
fn answer(
    requests: Receiver<Request>,
    latest: Arc<AtomicU64>,
    sink: Arc<dyn Sink>,
    index: Held,
    texts: Arc<Mutex<Pictures>>,
) {
    let mut held: Option<(u64, Arc<Snapshot>)> = None;
    let mut wanted: Option<(u64, Ask)> = None;
    // The last finished search, for the next letter to narrow and for a
    // change on disk to be taken in without searching afresh.
    let mut last: Option<(Query, Results)> = None;
    // Asked by a person, or for a change of the index or of the pictures'
    // text at these times or later.
    let (mut asked, mut changed, mut pictured) = (false, false, false);
    let mut next = Instant::now();
    let mut look = Instant::now();
    loop {
        let ready = held.is_some() && wanted.is_some();
        let until = |at: Instant| at.saturating_duration_since(Instant::now());
        let wait = [
            asked.then_some(Duration::ZERO),
            changed.then(|| until(next)),
            pictured.then(|| until(look)),
        ];
        let wait = wait.into_iter().flatten().min().filter(|_| ready);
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
                Request::Search(id, ask) => {
                    wanted = Some((id, ask));
                    asked = true;
                }
                Request::Index(age, snapshot) => {
                    if fuller(held.as_ref(), age, &snapshot) {
                        sink.indexed(snapshot.count, snapshot.scanning);
                        held = Some((age, snapshot));
                        lock(&index).clone_from(&held);
                        changed = true;
                    }
                }
                Request::Pictured => pictured = true,
            }
        }
        let (Some((_, snapshot)), Some((id, Ask { query, inside }))) = (&held, &wanted) else {
            continue;
        };
        let seen = || match inside {
            Some(text) if matches!(query.kind, None | Some(Kind::Image)) => {
                lock(&texts).search(text, query.sort, snapshot)
            }
            _ => vec![],
        };
        if !asked && !(changed && Instant::now() >= next) {
            // One more picture is no reason to read every file again.
            if pictured && Instant::now() >= look {
                pictured = false;
                look = Instant::now() + PACE;
                if inside.is_some()
                    && let Some((_, files)) = &last
                {
                    let elapsed = files.elapsed;
                    let mut files = files.basis();
                    files.elapsed = elapsed;
                    sink.found(
                        *id,
                        Page {
                            pictures: seen(),
                            files,
                        },
                    );
                }
            }
            continue;
        }
        let began = Instant::now();
        let stale = || latest.load(Ordering::Relaxed) != *id;
        let done = |from: Instant| Instant::now() + (from.elapsed() * 10).clamp(PACE, REST);
        // Pictures show at once, before any file is read. Of a letter or
        // none, and of kinds with no text in them, nothing is read.
        if let Some(text) = inside {
            let pictures = seen();
            let reads = matches!(query.kind, None | Some(Kind::Document | Kind::Code));
            if !reads || text.chars().count() < 2 {
                let files = no_files(snapshot, began.elapsed(), false);
                last = Some((query.clone(), files.basis()));
                sink.found(*id, Page { pictures, files });
                next = done(began);
                (asked, changed, pictured) = (false, false, false);
                continue;
            }
            if asked && !stale() {
                let files = no_files(snapshot, began.elapsed(), true);
                sink.found(*id, Page { pictures, files });
            }
        }
        let before = last.as_ref().map(|(q, r)| (q, r));
        // Only what a person has just asked for is shown while it is being
        // found. Searched again for a change, the whole page stays instead.
        let mut show = |files: Results| {
            if asked && !stale() {
                let pictures = seen();
                sink.found(*id, Page { pictures, files });
            }
        };
        let found = query.search_live(before, snapshot.clone(), stale, &mut show);
        // Given up for a newer one, which is on its way here.
        let Some(mut results) = found else {
            continue;
        };
        let mut basis = results.basis();
        basis.elapsed = results.elapsed;
        last = Some((query.clone(), basis));
        let nothing = results.total == 0 && results.problem.is_none() && inside.is_none();
        if nothing && !snapshot.scanning {
            if let Some(near) = query.loosely(snapshot.clone(), stale) {
                results = near;
            } else {
                results.suggestion = filters::suggest(snapshot, query, stale);
            }
            if stale() {
                continue;
            }
        }
        let pictures = seen();
        sink.found(
            *id,
            Page {
                pictures,
                files: results,
            },
        );
        // What takes long is not done more than a tenth of the time.
        next = done(began);
        (asked, changed, pictured) = (false, false, false);
    }
}
