//! One index and the searches over it, on threads of their own.
//!
//! The phone decides how long the app may work. `pause` ends every thread
//! that wakes up by itself and writes the index, so an app in the background
//! takes no power. What was indexed stays searchable, and `start` checks it
//! against the disk again.
use crate::{
    documents, export,
    texts::{Found, Next, Of, Texts, arrange},
};
use biteverything::{
    filters,
    index::{self, Kind, Settings, Snapshot},
    opened::{self, Keeper, Opened},
    report::{self, Usage},
    search::{Query, Results},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// What a search found: pictures and documents by the text in them, then
/// files.
#[derive(Default)]
pub struct Page {
    pub texts: Vec<Found>,
    pub files: Results,
}

/// What inside a file is never plain text. Without this, looking inside
/// files would read every photo and video on the phone. Documents are here
/// too, as they are searched by the text read from them before.
const SEALED: &str = "!ext:jpg,jpeg,png,gif,webp,heic,heif,avif,bmp,tif,tiff,psd,raw,dng,ico,\
mp4,mov,mkv,webm,avi,wmv,m4v,mpeg,3gp,ts,mp3,wav,flac,aac,m4a,ogg,opus,amr,aiff,wma,\
zip,tar,gz,xz,bz2,7z,rar,zst,tgz,apk,apks,xapk,aab,jar,obb,iso,bin,so,dex,\
pdf,doc,docx,docm,dotx,xls,xlsx,xlsm,ppt,pptx,pptm,ppsx,odt,ods,odp,epub,rtf,mobi,db,sqlite,crypt14,crypt15,ttf,otf";

/// Who is told what was found. Called from the session's threads.
pub trait Sink: Send + Sync + 'static {
    /// The results of search `id`, the latest one asked for.
    fn found(&self, id: u64, page: Page);
    /// How many files and folders are indexed, and whether that still grows.
    fn indexed(&self, count: usize, scanning: bool);
}

enum Request {
    Search(u64, Ask),
    // The text of one more picture or document is known.
    Known,
    // The number of the indexer it comes from, and what that one has.
    Index(u64, Arc<Snapshot>),
}

#[derive(Clone)]
struct Ask {
    query: Query,
    // What to look for inside, when not only in names.
    inside: Option<String>,
    // The filters typed beside that, for what is found by its text.
    filters: String,
}

type Held = Arc<Mutex<Option<(u64, Arc<Snapshot>)>>>;

/// How often a changing index is searched again while it keeps changing.
/// What a person types never waits for this.
const PACE: Duration = Duration::from_millis(500);
/// The longest such a pause gets, for searches that read files.
const REST: Duration = Duration::from_secs(60);
/// How many of the largest files `usage` names.
const LARGEST: usize = 100;
/// How often to look whether there is a document to read.
const WAIT: Duration = Duration::from_millis(250);

// What is typed on the screen comes before this thread.
fn yield_to_others() {
    unsafe extern "C" {
        fn setpriority(which: i32, who: u32, priority: i32) -> i32;
    }
    // SAFETY: a system call that takes three numbers. 0 is the thread itself.
    unsafe { setpriority(0, 0, 10) };
}

/// The text to look for, and the filters typed beside it.
fn part(typed: &str) -> (String, String) {
    const FILTERS: &[&str] = &[
        "ext",
        "size",
        "date",
        "dm",
        "datemodified",
        "path",
        "regex",
        "file",
        "files",
    ];
    let (mut text, mut filters) = (vec![], vec![]);
    let mut quoted = false;
    // White space in quotes parts nothing.
    let words = typed.split(|c: char| {
        quoted ^= c == '"';
        c.is_whitespace() && !quoted
    });
    for word in words.filter(|w| !w.is_empty()) {
        let bare = word.trim_start_matches(['!', '-']);
        match bare.split_once(':') {
            Some((name, rest)) if !rest.is_empty() => {
                let name = name.to_ascii_lowercase();
                if FILTERS.contains(&&*name) {
                    filters.push(word);
                    continue;
                }
                // As on the desktop, where it says what is meant here anyway.
                text.push(if name == "content" { rest } else { word });
            }
            _ if bare.starts_with("*.") && bare.len() > 2 => filters.push(word),
            _ => text.push(word),
        }
    }
    let text = text.join(" ").replace('"', " ");
    (text.trim().to_owned(), filters.join(" "))
}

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
    pictures: Arc<Mutex<Texts>>,
    scans: Arc<Mutex<Texts>>,
    documents: Arc<Mutex<Texts>>,
    reading: Mutex<Reading>,
    // What was asked for last, for `export`.
    asked: Mutex<Option<Ask>>,
}

#[derive(Default)]
struct Reading {
    // Asked for by the first search inside files.
    wanted: bool,
    active: bool,
    stop: Option<Arc<AtomicBool>>,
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
        let _ = std::fs::create_dir_all(folder);
        let pictures = Arc::new(Mutex::new(Texts::load(folder, Of::Pictures)));
        let scans = Arc::new(Mutex::new(Texts::load(folder, Of::Scans)));
        let documents = Arc::new(Mutex::new(Texts::load(folder, Of::Documents)));
        let texts = [pictures.clone(), scans.clone(), documents.clone()];
        let index = held.clone();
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
            scans,
            documents,
            reading: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    /// Bring the index up to date and keep it so, until `pause`.
    pub fn start(&self) {
        {
            let mut reading = lock(&self.reading);
            reading.active = true;
            self.read_documents(&mut reading);
        }
        self.run();
    }

    // Start the index alone.
    fn run(&self) {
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
        self.halt();
        {
            let mut reading = lock(&self.reading);
            reading.active = false;
            if let Some(stop) = reading.stop.take() {
                stop.store(true, Ordering::Release);
                // Should the app end before that one does, it is no fault of
                // the document.
                lock(&self.documents).leave();
            }
        }
    }

    // Stop the index alone.
    fn halt(&self) {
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
            self.halt();
            self.run();
        }
    }

    /// Search for something else. The answer comes through the sink, with
    /// the number returned here, and again whenever the index changes.
    pub fn search(&self, mut query: Query) -> u64 {
        query.opened = Some(lock(&self.opened).clone());
        self.ask(Ask {
            query,
            inside: None,
            filters: String::new(),
        })
    }

    /// The same for what is inside files: plain ones, documents and pictures.
    /// The query's kind may say which. Filters among the words, such as
    /// `ext:pdf` or `date:thisyear`, hold for the files themselves.
    pub fn search_inside(&self, mut query: Query) -> u64 {
        let (text, filters) = part(&query.text);
        query.text = format!("content:\"{text}\" {SEALED} {filters}");
        {
            let mut reading = lock(&self.reading);
            reading.wanted = true;
            self.read_documents(&mut reading);
        }
        self.ask(Ask {
            query,
            inside: Some(text),
            filters,
        })
    }

    // Read documents one after another, until `pause`.
    fn read_documents(&self, reading: &mut Reading) {
        if !reading.wanted || !reading.active || reading.stop.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        reading.stop = Some(stop.clone());
        let (texts, held, tx) = (self.documents.clone(), self.held.clone(), self.tx.clone());
        // Documents can be nested deeply, which takes room.
        let thread = thread::Builder::new()
            .name("documents".into())
            .stack_size(16 << 20);
        let _ = thread.spawn(move || {
            yield_to_others();
            let ended = || stop.load(Ordering::Acquire);
            while !ended() {
                let snapshot = lock(&held).as_ref().map(|h| h.1.clone());
                let next = lock(&texts).next(snapshot.as_ref(), None);
                match next {
                    Next::Read(file) => {
                        if let Some(text) = documents::text(&file.path, &ended) {
                            lock(&texts).put(&file, &text.text, text.scanned);
                            let _ = tx.send(Request::Known);
                        }
                    }
                    Next::Wait => thread::sleep(WAIT),
                    // New ones are read as they come.
                    Next::Done => thread::sleep(WAIT * 4),
                }
            }
        });
    }

    /// How many documents are read, of how many.
    pub fn documents(&self) -> (usize, usize) {
        let snapshot = self.snapshot();
        lock(&self.documents).progress(snapshot.as_ref(), None)
    }

    fn ask(&self, query: Ask) -> u64 {
        *lock(&self.asked) = Some(query.clone());
        let id = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Request::Search(id, query));
        id
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        lock(&self.held).as_ref().map(|h| h.1.clone())
    }

    /// The folders indexed.
    pub fn roots(&self) -> Vec<PathBuf> {
        lock(&self.state).settings.roots.clone()
    }

    /// Write everything the latest search finds to `file`, as a table, and
    /// return how many that are. `loose` when the page shown is of close
    /// matches.
    pub fn export(&self, file: &Path, loose: bool) -> Result<usize, String> {
        let ask = lock(&self.asked).clone();
        let (Some(mut ask), Some(snapshot)) = (ask, self.snapshot()) else {
            return Err("The index is not ready yet.".into());
        };
        ask.query.limit = usize::MAX;
        let texts = seen(
            &ask,
            &snapshot,
            [&self.pictures, &self.scans, &self.documents],
            || false,
        );
        let files = match &ask.inside {
            Some(text) if !readable(&ask.query, text) => no_files(&snapshot, Duration::ZERO, false),
            _ if loose => ask.query.loosely(snapshot, || false).unwrap_or_default(),
            _ => ask.query.search(snapshot, || false).unwrap_or_default(),
        };
        if let Some(problem) = files.problem {
            return Err(problem);
        }
        let mut out = std::fs::File::create(file).map(std::io::BufWriter::new);
        let done = out
            .as_mut()
            .map_err(|e| export::reason(e, file))
            .and_then(|out| {
                export::table(&files, out)
                    .and_then(|()| export::more(&texts, out))
                    .and_then(|()| std::io::Write::flush(out))
                    .map_err(|e| export::reason(&e, file))
            });
        done.map(|()| texts.len() + files.hits.len())
    }

    /// What takes the space in `folder`, or in every folder indexed. None
    /// while the first index is still being made.
    pub fn usage(&self, folder: Option<&Path>) -> Option<Usage> {
        let snapshot = self.snapshot()?;
        let totals = snapshot.sizes.at(&snapshot)?;
        let all = report::locations(&snapshot);
        // The one storage of most phones is no choice to give.
        let only = all.first().filter(|_| all.len() == 1);
        let folder = folder.or(only.map(|p| &**p));
        report::usage(&snapshot, &totals, folder, &all, LARGEST)
    }

    /// The next picture whose text is to be recognised, or the next page of
    /// a scanned PDF. Those come first, being the fewer.
    pub fn next_picture(&self) -> Next {
        let snapshot = self.snapshot();
        {
            // Which PDFs are scans shows once they are read.
            let mut reading = lock(&self.reading);
            reading.wanted = true;
            self.read_documents(&mut reading);
        }
        let mut documents = lock(&self.documents);
        let (read, all) = documents.progress(snapshot.as_ref(), None);
        let scan = lock(&self.scans).next(snapshot.as_ref(), Some(&documents));
        drop(documents);
        let next = match scan {
            Next::Read(_) => return scan,
            _ => lock(&self.pictures).next(snapshot.as_ref(), None),
        };
        match next {
            Next::Done if read < all || scan == Next::Wait => Next::Wait,
            next => next,
        }
    }

    /// The text in what `next_picture` gave. Of a page, also how many pages
    /// the PDF has, or 0 if it does not open.
    pub fn pictured(&self, file: &Found, text: &str, pages: u32) {
        match file.page {
            0 => lock(&self.pictures).put(file, text, vec![]),
            n => lock(&self.scans).put(file, text, vec![(n, pages)]),
        }
        let _ = self.tx.send(Request::Known);
    }

    /// The picture `next_picture` gave is left for another time.
    pub fn leave_picture(&self) {
        lock(&self.pictures).leave();
        lock(&self.scans).leave();
    }

    /// How many pictures and scanned pages are read, of how many.
    pub fn progress(&self) -> (usize, usize) {
        let snapshot = self.snapshot();
        let documents = lock(&self.documents);
        let scans = lock(&self.scans).progress(snapshot.as_ref(), Some(&documents));
        drop(documents);
        let pictures = lock(&self.pictures).progress(snapshot.as_ref(), None);
        (scans.0 + pictures.0, scans.1 + pictures.1)
    }

    /// Forget the text of every picture and scan.
    pub fn forget_pictures(&self) {
        lock(&self.pictures).clear();
        lock(&self.scans).clear();
        let _ = self.tx.send(Request::Known);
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

// Whether files are read for `text`: not for a letter or none, nor among
// kinds with no plain text in them.
fn readable(query: &Query, text: &str) -> bool {
    let reads = matches!(query.kind, None | Some(Kind::Document | Kind::Code));
    reads && text.chars().count() >= 2
}

// The pictures and documents with the text asked for in them.
fn seen(
    ask: &Ask,
    snapshot: &Arc<Snapshot>,
    texts: [&Mutex<Texts>; 3],
    stale: impl Fn() -> bool + Sync,
) -> Vec<Found> {
    let mut found = vec![];
    let Some(text) = &ask.inside else {
        return found;
    };
    if text.chars().count() < 2 {
        return found;
    }
    let query = &ask.query;
    let kinds = [Kind::Image, Kind::Document, Kind::Document];
    for (texts, of) in texts.iter().zip(kinds) {
        if query.kind.is_none_or(|k| k == of) {
            found.extend(lock(texts).search(text, snapshot));
        }
    }
    // A PDF can have both, text and scans.
    let mut twice = HashSet::new();
    found.retain(|f: &Found| twice.insert(f.path.clone()));
    let among = (!ask.filters.is_empty() && !found.is_empty()).then(|| {
        // The filters alone, over files that can be among these.
        let kinds = documents::KINDS.join(",");
        let filters = &ask.filters;
        let all = Query {
            text: format!("{filters} ext:{kinds},jpg,jpeg,png,webp,heic,bmp,avif,gif"),
            limit: usize::MAX,
            ..query.clone()
        };
        let files = all.search(snapshot.clone(), stale).unwrap_or_default();
        (0..files.hits.len()).map(|i| files.path(i)).collect()
    });
    arrange(&mut found, query.sort, among.as_ref());
    found
}

// Answers what is asked until nobody can ask any more.
fn answer(
    requests: Receiver<Request>,
    latest: Arc<AtomicU64>,
    sink: Arc<dyn Sink>,
    index: Held,
    texts: [Arc<Mutex<Texts>>; 3],
) {
    let mut held: Option<(u64, Arc<Snapshot>)> = None;
    let mut wanted: Option<(u64, Ask)> = None;
    // The last finished search, for the next letter to narrow and for a
    // change on disk to be taken in without searching afresh.
    let mut last: Option<(Query, Results)> = None;
    // Asked by a person, or for a change of the index or of the texts kept at these times or later.
    let (mut asked, mut changed, mut known) = (false, false, false);
    let mut next = Instant::now();
    let mut look = Instant::now();
    loop {
        let ready = held.is_some() && wanted.is_some();
        let until = |at: Instant| at.saturating_duration_since(Instant::now());
        let wait = [
            asked.then_some(Duration::ZERO),
            changed.then(|| until(next)),
            known.then(|| until(look)),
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
                Request::Known => known = true,
            }
        }
        let (Some((_, snapshot)), Some((id, ask))) = (&held, &wanted) else {
            continue;
        };
        let stale = || latest.load(Ordering::Relaxed) != *id;
        let seen = || seen(ask, snapshot, [&texts[0], &texts[1], &texts[2]], stale);
        let Ask { query, inside, .. } = ask;
        if !asked && !(changed && Instant::now() >= next) {
            // One more text is no reason to read every file again.
            if known && Instant::now() >= look {
                known = false;
                let began = Instant::now();
                if inside.is_some()
                    && let Some((_, files)) = &last
                {
                    let elapsed = files.elapsed;
                    let mut files = files.basis();
                    files.elapsed = elapsed;
                    sink.found(
                        *id,
                        Page {
                            texts: seen(),
                            files,
                        },
                    );
                    look = Instant::now() + (began.elapsed() * 10).clamp(PACE, REST);
                }
            }
            continue;
        }
        let began = Instant::now();
        let done = |from: Instant| Instant::now() + (from.elapsed() * 10).clamp(PACE, REST);
        // These show at once, before any file is read. Of a letter or
        // none, and of kinds with no text in them, nothing is read.
        if let Some(text) = inside {
            let texts = seen();
            if !readable(query, text) {
                let files = no_files(snapshot, began.elapsed(), false);
                last = Some((query.clone(), files.basis()));
                sink.found(*id, Page { texts, files });
                next = done(began);
                (asked, changed, known) = (false, false, false);
                continue;
            }
            if asked && !stale() {
                let files = no_files(snapshot, began.elapsed(), true);
                sink.found(*id, Page { texts, files });
            }
        }
        let before = last.as_ref().map(|(q, r)| (q, r));
        // Only what a person has just asked for is shown while it is being
        // found. Searched again for a change, the whole page stays instead.
        let mut show = |files: Results| {
            if asked && !stale() {
                let texts = seen();
                sink.found(*id, Page { texts, files });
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
        let texts = seen();
        sink.found(
            *id,
            Page {
                texts,
                files: results,
            },
        );
        // What takes long is not done more than a tenth of the time.
        next = done(began);
        (asked, changed, known) = (false, false, false);
    }
}
