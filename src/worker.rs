use biteverything::{
    index::{self, Settings, Snapshot},
    pictures::Pictures,
    search::{Query, Results},
};
use eframe::egui::Context;
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

enum Request {
    Search(u64, Query),
    Index(Arc<Snapshot>),
    // The window is on screen again.
    Look,
}

/// How often changes to the index are searched and painted while they keep
/// coming, as from a build that writes thousands of files. The first after a
/// pause shows at once. What a person types never waits for this.
const PACE: Duration = Duration::from_millis(500);
/// The same while nobody can see the window. Often enough that it does not
/// hold on to much of the index that has since been replaced.
const UNSEEN: Duration = Duration::from_secs(30);

/// When to search again. This alone decides it.
#[derive(Default)]
struct Pace {
    // A person asked for something new, which waits for nothing.
    asked: bool,
    // The index has changed since it was last searched.
    changed: bool,
    // When the last search began, and how long it took.
    last: Option<(Instant, Duration)>,
}

impl Pace {
    /// How long until the next search, or None while there is no need of one.
    fn due(&self, seen: bool) -> Option<Duration> {
        match self.last {
            _ if self.asked => Some(Duration::ZERO),
            _ if !self.changed => None,
            None => Some(Duration::ZERO),
            Some((began, took)) => {
                // What takes long is not done more than a tenth of the time:
                // a large index, or files read for what is inside them, which
                // would keep the disk busy for as long as the query stands.
                let pace = (took * 10).min(REST).max(if seen { PACE } else { UNSEEN });
                Some(pace.saturating_sub(began.elapsed()))
            }
        }
    }

    /// A search that began then is done.
    fn done(&mut self, began: Instant) {
        *self = Self {
            last: Some((began, began.elapsed())),
            ..Self::default()
        };
    }
}

/// The longest a search inside files rests before a change to the index has
/// them read again.
const REST: Duration = Duration::from_secs(60);
/// How many matches inside files are kept for scrolling. A longer page would
/// mean reading every file again.
const KEPT: usize = 100_000;

/// What a query that finds nothing may have meant.
enum Near {
    // Close matches, looked for again when the index changes.
    Loose,
    // A spelling to try, or none. Looking for one takes longest of all, so
    // it is kept while the query stands, however the disk changes. Close
    // matches are looked for again all the same.
    Hint(Option<String>),
}

/// Paint the window once for something that came between frames. A plain
/// request paints twice, the second time only to settle animations, which
/// new results do not start.
fn repaint(window: &OnceLock<Context>) {
    // Before there is a window there is nothing to paint. Its first frame
    // takes up whatever has been found by then.
    if let Some(ctx) = window.get() {
        ctx.request_repaint_after(Duration::from_nanos(1));
    }
}

/// Where a finished search waits for the window. Only the latest is kept,
/// since a hidden window may not paint for hours.
#[derive(Default)]
struct Tray {
    page: Mutex<Page>,
    ready: Condvar,
}

#[derive(Default)]
struct Page {
    found: Option<(u64, Results)>,
    // The window stands in the middle of a frame for the results of this
    // search, so putting them here is enough to have them painted.
    awaited: Option<u64>,
}

impl Tray {
    /// Hand over the results of search `id`, unless `stale` says that they
    /// are not wanted any more. Returns whether the window has to be asked
    /// for a new frame to show them.
    fn put(&self, id: u64, results: Results, stale: impl Fn() -> bool) -> bool {
        let mut page = self.page.lock().unwrap();
        if stale() {
            return false;
        }
        page.found = Some((id, results));
        if page.awaited == Some(id) {
            page.awaited = None;
            self.ready.notify_all();
            return false;
        }
        true
    }

    /// Wait up to `most` for the results of search `id`.
    fn wait(&self, id: u64, most: Duration) {
        let mut page = self.page.lock().unwrap();
        if page.found.as_ref().is_some_and(|f| f.0 == id) {
            return;
        }
        page.awaited = Some(id);
        let (mut page, _) = self
            .ready
            .wait_timeout_while(page, most, |p| p.awaited.is_some())
            .unwrap();
        page.awaited = None;
    }
}

/// Keeps what folders take in all right as the index changes, on a thread
/// of its own, so that neither a search nor the window waits for it.
#[derive(Default)]
struct Sums {
    // The newest snapshot not looked at yet.
    next: Mutex<Option<Arc<Snapshot>>>,
    ready: Condvar,
}

impl Sums {
    fn put(&self, snapshot: Arc<Snapshot>) {
        *self.next.lock().unwrap() = Some(snapshot);
        self.ready.notify_all();
    }

    /// Wake whoever waits, to see that `stop` was set.
    fn stop(&self) {
        *self.next.lock().unwrap() = None;
        self.ready.notify_all();
    }

    /// Until `stop` is set. With `asked_only` nothing is added up before
    /// something has asked for it: all of a mapped index would be read.
    fn keep(&self, asked_only: bool, stop: &AtomicBool, changed: impl Fn()) {
        let stopped = || stop.load(Ordering::Acquire);
        loop {
            let next = self.next.lock().unwrap();
            let mut next = self
                .ready
                .wait_while(next, |n| n.is_none() && !stopped())
                .unwrap();
            if stopped() {
                return;
            }
            let Some(snapshot) = next.take() else {
                continue;
            };
            drop(next);
            let before = snapshot.sizes.latest();
            if asked_only && before.is_none() {
                continue;
            }
            let began = Instant::now();
            let now = snapshot.sizes.at(&snapshot);
            let took = began.elapsed();
            drop(snapshot);
            if now.as_ref().map(Arc::as_ptr) != before.as_ref().map(Arc::as_ptr) {
                index::trace(|| {
                    let folders = now.as_ref().map_or(0, |n| n.len());
                    format!("sizes: {folders} folders brought up to date in {took:.1?}")
                });
                changed();
            }
            // As with searches, not more than a tenth of the time.
            let rest = (took * 10).clamp(PACE, REST);
            let next = self.next.lock().unwrap();
            drop(self.ready.wait_timeout_while(next, rest, |_| !stopped()));
        }
    }
}

/// What reads the words in pictures, where that is turned on, and the newest
/// index for it to find them in. It outlives the indexers that fill it. While
/// it is off all it does is to note where the index is.
#[derive(Default)]
pub struct Album(Mutex<(Option<Pictures>, Weak<Snapshot>)>);

impl Album {
    fn give(&self, snapshot: &Arc<Snapshot>) {
        let mut held = self.0.lock().unwrap();
        held.1 = Arc::downgrade(snapshot);
        if let Some(pictures) = &held.0 {
            pictures.give(snapshot);
        }
    }

    /// Reads with this from now on, or no more. Returns what it was before.
    pub fn set(&self, pictures: Option<Pictures>) -> Option<Pictures> {
        let mut held = self.0.lock().unwrap();
        if let (Some(pictures), Some(snapshot)) = (&pictures, held.1.upgrade()) {
            pictures.give(&snapshot);
        }
        std::mem::replace(&mut held.0, pictures)
    }

    /// Asks what reads them, or None while that is off.
    pub fn ask<R>(&self, what: impl FnOnce(&Pictures) -> R) -> Option<R> {
        self.0.lock().unwrap().0.as_ref().map(what)
    }
}

/// Answers what is asked of the index, on a thread of its own.
struct Searches {
    requests: Receiver<Request>,
    window: Arc<OnceLock<Context>>,
    output: Arc<Tray>,
    // The number of the search wanted now.
    current: Arc<AtomicU64>,
    quit: Arc<AtomicBool>,
    seen: Arc<AtomicBool>,
}

impl Searches {
    /// Until `quit` is set or nobody can ask any more.
    fn keep(self, mut query: Query) {
        let Self {
            requests,
            window,
            output,
            current,
            quit,
            seen,
        } = self;
        let mut data: Option<Arc<Snapshot>> = None;
        let mut id = 0;
        // The last finished search, for the next keystroke to narrow and
        // for a change on disk to be taken in without searching afresh.
        let mut last: Option<(Query, Results)> = None;
        // What came of looking for what was meant when it found nothing.
        let mut tried: Option<Near> = None;
        // Whether close matches were the last thing handed over.
        let mut loose = false;
        // The query given at the start is as good as typed.
        let mut pace = Pace {
            asked: true,
            ..Pace::default()
        };
        loop {
            let due = |pace: &Pace| pace.due(seen.load(Ordering::Relaxed));
            // Before there is an index there is nothing to search.
            let first = match due(&pace).filter(|_| data.is_some()) {
                Some(wait) => requests.recv_timeout(wait),
                None => requests.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let first = match first {
                Ok(req) => Some(req),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            for req in first.into_iter().chain(requests.try_iter()) {
                match req {
                    Request::Index(s) => {
                        data = Some(s);
                        pace.changed = true;
                    }
                    Request::Search(n, q) => {
                        id = n;
                        query = q;
                        pace.asked = true;
                    }
                    Request::Look => pace.last = None,
                }
            }
            if quit.load(Ordering::Acquire) {
                break;
            }
            let Some(snapshot) = data.clone() else {
                continue;
            };
            if due(&pace) != Some(Duration::ZERO) {
                continue;
            }
            let began = Instant::now();
            index::trace(|| format!("search: begins for {:?}", query.text));
            let cancel = || current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed);
            let mut query = query.clone();
            if query.reads_contents() {
                query.limit = query.limit.max(KEPT);
            }
            // Made again for a change, it leaves the whole page there
            // until it is done.
            // Nor do close matches make room for nothing found yet.
            let mut show = |page: Results| {
                if pace.asked && !(loose && page.total == 0) && output.put(id, page, cancel) {
                    repaint(&window);
                }
            };
            let before = last.as_ref().map(|(q, r)| (q, r));
            let found = query.search_live(before, snapshot, cancel, &mut show);
            // Given up for a newer one, which is on its way here.
            let Some(mut results) = found else {
                continue;
            };
            pace.done(began);
            index::trace(|| format!("search: {:?}, {} found", query.text, results.total));
            let nothing =
                results.total == 0 && results.problem.is_none() && !results.snapshot.scanning;
            if !nothing
                || matches!(tried, Some(Near::Loose))
                || last.as_ref().is_none_or(|(q, _)| *q != query)
            {
                tried = None;
            }
            if let Some(Near::Hint(hint)) = &tried {
                results.suggestion = hint.clone();
            }
            last = Some((query.clone(), results.basis()));
            let page = nothing.then(|| {
                let mut page = results.basis();
                page.elapsed = results.elapsed;
                page
            });
            // Nothing found shows at once, and what may have been meant
            // follows. Close matches on screen stay until then, rather
            // than blink with every letter.
            if !(nothing && loose) {
                loose = false;
                if output.put(id, results, || false) {
                    repaint(&window);
                }
            }
            let Some(mut page) = page else {
                continue;
            };
            let found = query.loosely(page.snapshot.clone(), cancel);
            // Shown above already, if there was one.
            let known = matches!(tried, Some(Near::Hint(_)));
            let hint = match (&found, &tried) {
                (Some(_), _) => None,
                (None, Some(Near::Hint(hint))) => hint.clone(),
                _ => biteverything::filters::suggest(&page.snapshot, &query, cancel),
            };
            // Unless a newer search has begun meanwhile.
            if cancel() {
                continue;
            }
            pace.done(began);
            tried = Some(match &found {
                Some(_) => Near::Loose,
                None => Near::Hint(hint.clone()),
            });
            if loose || found.is_some() || (hint.is_some() && !known) {
                loose = found.is_some();
                page.suggestion = hint;
                if output.put(id, found.unwrap_or(page), cancel) {
                    repaint(&window);
                }
            }
        }
    }
}

pub struct Worker {
    tx: Sender<Request>,
    latest: Arc<Tray>,
    revision: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    seen: Arc<AtomicBool>,
    sums: Arc<Sums>,
    indexer: Option<thread::JoinHandle<()>>,
}

impl Worker {
    /// `keep` saves the index between launches. `fresh` discards the saved
    /// copy first. `before` is the indexer this one takes over from.
    /// `window` is filled in once there is one: the index is read while the
    /// system is still opening it. `album` is given each index there is.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        window: Arc<OnceLock<Context>>,
        album: Arc<Album>,
        mut settings: Settings,
        query: Query,
        keep: bool,
        low_memory: bool,
        fresh: bool,
        before: Option<thread::JoinHandle<()>>,
    ) -> Self {
        let (tx, requests) = channel();
        let latest = Arc::new(Tray::default());
        let output = latest.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let revision = Arc::new(AtomicU64::new(0));
        let updates = tx.clone();
        let done = stop.clone();
        let sums = Arc::new(Sums::default());
        let added = sums.clone();
        let indexer = thread::spawn(move || {
            // One indexer at a time. The one before has to be gone, with its
            // watches and its last write, before the file is touched.
            if let Some(before) = before {
                let _ = before.join();
            }
            let cache = crate::platform::cache();
            // In the low-memory mode, large runs of the index go to mapped
            // files beside it, or in the temporary folder without one.
            // Files an earlier build left beside the index, before they
            // were made nameless from the start.
            if let Some(folder) = cache.as_ref().and_then(|p| p.parent()) {
                for item in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    let name = item.file_name();
                    let name = name.to_string_lossy();
                    if name.starts_with("blocks-") && name.ends_with(".map") {
                        let _ = std::fs::remove_file(item.path());
                    }
                }
            }
            // Without the low-memory mode, a map file kept for it is not used.
            if !low_memory && let Some(path) = &cache {
                let _ = std::fs::remove_file(path.with_extension("map"));
            }
            biteverything::folders::spill_to(low_memory.then(|| {
                cache
                    .as_ref()
                    .and_then(|p| p.parent())
                    .map_or_else(std::env::temp_dir, |p| p.to_path_buf())
            }));
            if let Some(folder) = cache.as_ref().and_then(|p| p.parent()) {
                // The index does not list the folder it is written to, and
                // the cache of 1.0 is replaced by it.
                settings.excluded.push(folder.to_owned());
                let _ = std::fs::remove_file(folder.join("names.idx"));
            }
            // Settings that could not be read leave no locations. That is
            // no reason to rewrite or clear the saved index.
            let cache = cache.filter(|_| !settings.roots.is_empty());
            let cache = cache.filter(|path| {
                if !keep || fresh {
                    biteverything::store::clear(path, true);
                }
                keep
            });
            // The command line and Pro search this index instead of their own.
            let live = Arc::new(Mutex::new(None));
            let shared = live.clone();
            let serving = biteverything::share::places("share.json", false)
                .into_iter()
                .next()
                .and_then(|file| {
                    biteverything::share::serve(file, settings.roots.clone(), live, done.clone())
                        .ok()
                });
            index::run(settings, cache, done, move |s| {
                *shared.lock().unwrap() = Some(s.clone());
                added.put(s.clone());
                album.give(&s);
                let _ = updates.send(Request::Index(s));
            });
            if let Some(serving) = serving {
                serving.end();
            }
        });
        let seen = Arc::new(AtomicBool::new(true));
        {
            let (sums, quit, seen) = (sums.clone(), stop.clone(), seen.clone());
            let window = window.clone();
            thread::spawn(move || {
                sums.keep(low_memory, &quit, || {
                    if seen.load(Ordering::Relaxed) {
                        repaint(&window);
                    }
                });
            });
        }
        let searches = Searches {
            requests,
            window,
            output,
            current: revision.clone(),
            quit: stop.clone(),
            seen: seen.clone(),
        };
        thread::spawn(move || searches.keep(query));
        Self {
            tx,
            latest,
            revision,
            stop,
            seen,
            sums,
            indexer: Some(indexer),
        }
    }

    /// Ask the indexer to stop. Returns it for whoever has to wait for that.
    pub fn stop(&mut self) -> Option<thread::JoinHandle<()>> {
        self.stop.store(true, Ordering::Release);
        self.sums.stop();
        self.indexer.take()
    }
    /// Stop, and wait for the index to be written a last time.
    pub fn finish(&mut self) {
        if let Some(indexer) = self.stop() {
            let _ = indexer.join();
        }
    }

    /// Say whether anyone can see the window. While nobody can, changes to
    /// the index are searched only now and then.
    pub fn show(&self, seen: bool) {
        if self.seen.swap(seen, Ordering::AcqRel) != seen && seen {
            let _ = self.tx.send(Request::Look);
        }
    }

    pub fn submit(&self, query: Query) {
        let id = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Request::Search(id, query));
    }
    /// Wait up to `most` for the results of the last search submitted, for
    /// `poll` to take.
    pub fn wait(&self, most: Duration) {
        self.latest
            .wait(self.revision.load(Ordering::Acquire), most);
    }
    pub fn poll(&self) -> Option<Results> {
        let id = self.revision.load(Ordering::Acquire);
        self.latest
            .page
            .lock()
            .unwrap()
            .found
            .take()
            .and_then(|(n, r)| (n == id).then_some(r))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.sums.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_searched_calmly_and_what_is_typed_at_once() {
        let soon = |d: Option<Duration>, most: Duration| {
            d.is_some_and(|d| d <= most && d + Duration::from_millis(400) > most)
        };
        let now = Some(Duration::ZERO);
        let mut pace = Pace::default();
        assert_eq!(pace.due(true), None);
        pace.changed = true;
        assert_eq!((pace.due(true), pace.due(false)), (now, now));
        pace.done(Instant::now());
        assert_eq!((pace.due(true), pace.due(false)), (None, None));
        pace.changed = true;
        assert!(soon(pace.due(true), PACE));
        assert!(soon(pace.due(false), UNSEEN));
        // A slow search rests longer before a change brings the next.
        pace.last = Some((Instant::now(), Duration::from_secs(1)));
        assert!(soon(pace.due(true), Duration::from_secs(10)));
        pace.asked = true;
        assert_eq!((pace.due(true), pace.due(false)), (now, now));
    }

    #[test]
    fn a_file_saved_later_is_found_as_a_close_match() {
        use biteverything::index::Directory;
        let (tx, requests) = channel();
        let output = Arc::new(Tray::default());
        let searches = Searches {
            requests,
            window: Arc::default(),
            output: output.clone(),
            current: Arc::default(),
            quit: Arc::default(),
            seen: Arc::new(AtomicBool::new(true)),
        };
        let query = Query {
            text: "qr26".into(),
            ..Query::default()
        };
        let thread = thread::spawn(move || searches.keep(query));
        let index = |names: &[&str]| {
            let mut dir = Directory::new(Arc::from(std::path::Path::new("/a")));
            for name in names {
                dir.push(name, false, 1, 1);
            }
            tx.send(Request::Index(Arc::new(Snapshot::from_dirs(vec![dir]))))
                .unwrap();
        };
        let until = |test: &dyn Fn(&Results) -> bool| {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                let found = output.page.lock().unwrap().found.take();
                if found.is_some_and(|f| test(&f.1)) {
                    return;
                }
                assert!(Instant::now() < end, "it never came");
                thread::sleep(Duration::from_millis(2));
            }
        };
        index(&["notes.txt"]);
        until(&|r| r.total == 0 && !r.loose);
        // Time for the look at close matches and spellings that follows.
        thread::sleep(Duration::from_millis(200));
        index(&["notes.txt", "Quarterly Report 2026.pdf"]);
        until(&|r| r.total == 1 && r.loose);
        // And gone again with the file.
        index(&["notes.txt"]);
        until(&|r| r.total == 0 && !r.loose);
        drop(tx);
        thread.join().unwrap();
    }

    #[test]
    fn names_are_shown_while_files_are_looked_into() {
        use biteverything::index::Directory;
        let place = match cfg!(windows) {
            true => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
            false => std::env::temp_dir(),
        };
        let folder = place.join(format!("bit-worker-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "the budget").unwrap();
        let mut dir = Directory::new(Arc::from(&*folder));
        dir.push("a.txt", false, 10, 1);
        dir.push("budget.txt", false, 10, 1);
        let (tx, requests) = channel();
        let output = Arc::new(Tray::default());
        let searches = Searches {
            requests,
            window: Arc::default(),
            output: output.clone(),
            current: Arc::default(),
            quit: Arc::default(),
            seen: Arc::new(AtomicBool::new(true)),
        };
        let query = Query {
            text: "budget".into(),
            inside: true,
            ..Query::default()
        };
        let thread = thread::spawn(move || searches.keep(query));
        tx.send(Request::Index(Arc::new(Snapshot::from_dirs(vec![dir]))))
            .unwrap();
        let mut pages = vec![];
        let end = Instant::now() + Duration::from_secs(20);
        while pages.last().is_none_or(|p: &(bool, usize)| p.0) {
            assert!(Instant::now() < end, "it never came: {pages:?}");
            let found = output.page.lock().unwrap().found.take();
            pages.extend(found.map(|(_, r)| (r.partial, r.total)));
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!((pages[0], *pages.last().unwrap()), ((true, 1), (false, 2)));
        drop(tx);
        thread.join().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn pictures_get_the_index_that_is_there_already() {
        use biteverything::index::Directory;
        let folder = std::env::temp_dir().join(format!("bit-album-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut dir = Directory::new(Arc::from(&*folder));
        dir.push("a.png", false, 10_000, 1);
        let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
        let album = Album::default();
        album.give(&snapshot);
        assert!(album.ask(|_| ()).is_none());
        let every = Duration::from_millis(50);
        let begin = |_| Err(std::io::ErrorKind::Unsupported.into());
        let file = folder.join("pictures.bin");
        let pictures = Pictures::start_with(&file, vec![folder.clone()], every, begin).unwrap();
        // Turned on later, with no change to the index to follow.
        assert!(album.set(Some(pictures)).is_none());
        let end = Instant::now() + Duration::from_secs(20);
        while album.ask(|p| p.progress().all) != Some(1) {
            assert!(Instant::now() < end, "it never got the index");
            thread::sleep(Duration::from_millis(2));
        }
        album.set(None).unwrap().forget().unwrap();
        assert!(!file.exists() && album.ask(|_| ()).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn results_in_time_for_the_frame_ask_for_no_other() {
        let tray = Arc::new(Tray::default());
        let other = tray.clone();
        let search = thread::spawn(move || {
            // Until the window waits for them.
            while other.page.lock().unwrap().awaited.is_none() {
                thread::yield_now();
            }
            // Results of an earlier search neither end the wait nor paint
            // by themselves.
            let earlier = other.put(1, Results::default(), || false);
            (earlier, other.put(2, Results::default(), || false))
        });
        tray.wait(2, Duration::from_secs(60));
        assert_eq!(tray.page.lock().unwrap().found.as_ref().unwrap().0, 2);
        assert_eq!(search.join().unwrap(), (true, false));
        // Results that come between frames ask for one.
        assert!(tray.put(3, Results::default(), || false));
        // Results already there are not waited for.
        tray.wait(3, Duration::from_secs(60));
        assert!(!tray.put(4, Results::default(), || true));
        let began = Instant::now();
        tray.wait(5, Duration::from_millis(5));
        assert!(began.elapsed() >= Duration::from_millis(5));
        assert!(tray.put(5, Results::default(), || false));
    }
}
