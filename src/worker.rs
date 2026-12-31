use biteverything::{
    index::{self, Settings, Snapshot},
    pictures::{News, Pictures},
    search::{Query, Results},
    sizes::Totals,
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
    // More words were read in pictures, or some are gone.
    Words,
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
    // Files or pictures are still to be looked into for the changes so far.
    owed: bool,
    // As `last`, of the last time any were, in the time the processor took.
    read: Option<(Instant, Duration)>,
    // They are being looked into now, away from the names.
    reading: bool,
    // How many files are owed, and while many more come each time, when that
    // began and when they last did.
    files: usize,
    coming: Option<(Instant, Instant)>,
    // When to look once more for what was meant, as the index has changed
    // since that gave nothing.
    again: Option<Instant>,
}

impl Pace {
    /// How long until the next search, or None while there is no need of one.
    fn due(&self, seen: bool) -> Option<Duration> {
        // What takes long is not done more than a tenth of the time: a large
        // index, or files read for what is inside them, which would keep the
        // disk busy for as long as the query stands.
        let after = |last: Option<(Instant, Duration)>, least: Duration| match last {
            None => Duration::ZERO,
            Some((began, took)) => {
                let pace = (took * 10).min(REST).max(if seen { least } else { UNSEEN });
                pace.saturating_sub(began.elapsed())
            }
        };
        if self.asked {
            return Some(Duration::ZERO);
        }
        let names = self.changed.then(|| after(self.last, PACE));
        let owed = self.owed && !self.reading;
        let files = owed.then(|| {
            // Those of one copy or build are read together, not a first few
            // of them and the others only after a long rest.
            let all = self.coming.map_or(Duration::ZERO, |(first, last)| {
                let quiet = PACE.saturating_sub(last.elapsed());
                quiet.min(LONGEST.saturating_sub(first.elapsed()))
            });
            after(self.read, READING).max(all)
        });
        // Due then as a change is, which waits its turn.
        let again = self.again.filter(|_| !self.changed);
        let again = again.map(|at| at.saturating_duration_since(Instant::now()));
        names.into_iter().chain(files).chain(again).min()
    }

    /// So many files are owed after a search that began then.
    fn owes(&mut self, began: Instant, files: usize) {
        if files > self.files + MANY {
            let first = self.coming.map_or(began, |c| c.0);
            self.coming = Some((first, Instant::now()));
        }
        self.files = files;
    }

    /// What is owed is being looked into from now on.
    fn reads(&mut self) {
        (self.owed, self.reading) = (false, true);
        (self.files, self.coming) = (0, None);
    }

    /// That is over. It began then and took the processor so long.
    fn has_read(&mut self, began: Instant, cost: Duration) {
        (self.reading, self.read) = (false, Some((began, cost)));
    }

    /// A search that began then is done, and `owes` says whether files are
    /// left to look into. `read` is the time the processor took where it
    /// looked into some, and `names` how long the names alone take, where
    /// the next change can be searched without that.
    fn done(
        &mut self,
        began: Instant,
        names: Option<Duration>,
        read: Option<Duration>,
        owes: bool,
    ) {
        let took = names.unwrap_or_else(|| began.elapsed().max(read.unwrap_or_default()));
        *self = Self {
            last: Some((began, took)),
            owed: owes,
            read: read.map(|cost| (began, cost)).or(self.read),
            reading: self.reading,
            files: self.files,
            coming: self.coming,
            ..Self::default()
        };
    }
}

/// How often files that came or changed are looked into at most, and pictures
/// for the words read in them since.
const READING: Duration = Duration::from_secs(2);
/// So many more files at once are not all of them yet: the others are waited
/// for, though not longer than this.
const MANY: usize = 20;
const LONGEST: Duration = Duration::from_secs(10);
/// Words that the query may have meant are looked for once more at the soonest
/// so long after that gave nothing, and not more than a twentieth of the time.
const AGAIN: Duration = Duration::from_secs(5);
/// How often it is seen whether files are read by now.
const TICK: Duration = Duration::from_millis(20);
/// The longest a search inside files rests before a change to the index has
/// them read again.
const REST: Duration = Duration::from_secs(60);
/// How many matches inside files are kept for scrolling. A longer page would
/// mean reading every file again.
const KEPT: usize = 100_000;
/// How many names are there to scroll while files are still being read, when
/// a longer page cannot be asked for.
const NAMES: usize = 10_000;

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
        // Before anyone waits for this page.
        let rows = (0..results.hits.len()).map(|i| results.path(i));
        results.snapshot.look_first(rows);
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

    /// Hand over results that look just like the last ones, for whenever the
    /// window paints next. Until then it holds the index of its last paint, so
    /// `Still::paint` sees to that.
    fn swap(&self, id: u64, results: Results) {
        self.page.lock().unwrap().found = Some((id, results));
    }

    /// Whether there are results the window has not taken yet.
    fn waits(&self) -> bool {
        self.page.lock().unwrap().found.is_some()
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

/// The list there is before anything is typed, as it was last handed over,
/// while files of programs are left out of it. None for any other results.
/// What only those files change is not painted for.
#[derive(Default)]
struct Still {
    list: Mutex<Option<Results>>,
    // The window shows more of the index than its results.
    whole: AtomicBool,
    // When the window is to paint for results that look the same, unless it
    // has by then. It lets go of the index before them only when it paints.
    paint: Mutex<Option<Instant>>,
}

impl Still {
    fn set(&self, results: &Results) {
        *self.list.lock().unwrap() = results.left_out.then(|| results.basis());
    }

    /// Whether these would show nothing new.
    fn holds(&self, results: &Results) -> bool {
        let list = self.list.lock().unwrap();
        !self.whole.load(Ordering::Acquire) && list.as_ref().is_some_and(|l| results.looks_like(l))
    }

    /// Whether other totals of folders would.
    fn weighs(&self, before: Option<&Totals>, now: Option<&Totals>) -> bool {
        let list = self.list.lock().unwrap();
        !self.whole.load(Ordering::Acquire)
            && list.as_ref().is_some_and(|l| l.weighs_alike(before, now))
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
    fn keep(
        &self,
        asked_only: bool,
        stop: &AtomicBool,
        changed: impl Fn(Option<&Totals>, Option<&Totals>),
    ) {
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
                changed(before.as_deref(), now.as_deref());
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
pub struct Album(Mutex<(Option<Pictures>, Weak<Snapshot>)>, Arc<Mutex<Told>>);

/// Who hears of words read in pictures.
type Told = Option<(Sender<Request>, Arc<OnceLock<Context>>)>;

impl Album {
    fn tell(&self, requests: Sender<Request>, window: Arc<OnceLock<Context>>) {
        *self.1.lock().unwrap() = Some((requests, window));
    }

    fn give(&self, snapshot: &Arc<Snapshot>) {
        let mut held = self.0.lock().unwrap();
        held.1 = Arc::downgrade(snapshot);
        if let Some(pictures) = &held.0 {
            pictures.give(snapshot);
        }
    }

    /// Reads with this from now on, or no more. Returns what it was before.
    pub fn set(&self, pictures: Option<Pictures>) -> Option<Pictures> {
        if let Some(pictures) = &pictures {
            let told = self.1.clone();
            pictures.watch(move |news| {
                let Some((requests, window)) = &*told.lock().unwrap() else {
                    return;
                };
                match news {
                    News::Words => {
                        let _ = requests.send(Request::Words);
                    }
                    News::Progress => repaint(window),
                }
            });
        }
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
    still: Arc<Still>,
    #[cfg(test)]
    slow: Arc<Slow>,
}

/// The last look for what was meant by words that nothing has, which takes
/// longest of all.
struct Look {
    // When it may be done once more.
    rested: Instant,
    // The index has changed since, and what is known by now finds nothing.
    behind: bool,
}

impl Look {
    fn new(began: Instant, took: Duration) -> Self {
        Self {
            rested: began + (took * 20).max(AGAIN),
            behind: false,
        }
    }

    /// When it is to be done once more, if it is.
    fn again(&self) -> Option<Instant> {
        self.behind.then_some(self.rested)
    }
}

/// Files as slow to read as a test needs them, however fast the machine is.
#[cfg(test)]
#[derive(Default)]
struct Slow {
    // While set, reading the files that changed does not come to its end.
    on: AtomicBool,
    // Such a reading has begun.
    begun: AtomicBool,
}

#[cfg(test)]
impl Slow {
    fn end(&self, quit: &AtomicBool) {
        while self.on.load(Ordering::Acquire) && !quit.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Searches {
    /// Until `quit` is set or nobody can ask any more.
    fn keep(self, query: Query) {
        thread::scope(|scope| self.keep_in(scope, query));
    }

    fn keep_in<'s>(&'s self, scope: &'s thread::Scope<'s, '_>, mut query: Query) {
        let Self {
            requests,
            window,
            output,
            current,
            quit,
            seen,
            still,
            #[cfg(test)]
            slow,
        } = self;
        let mut data: Option<Arc<Snapshot>> = None;
        let mut id = 0;
        // The last finished search, for the next keystroke to narrow and
        // for a change on disk to be taken in without searching afresh.
        let mut last: Option<(Query, Results)> = None;
        // What came of looking for what was meant when it found nothing.
        // The last query without its typing mistakes, or none. Looking for one
        // takes longest of all, so it is kept while the query stands, however
        // the disk changes. What it finds is looked for again all the same.
        // Where that is nothing, `look` says when it is not kept any longer.
        let mut right: Option<Option<String>> = None;
        let mut look: Option<Look> = None;
        // Whether close matches were the last thing handed over.
        let mut loose = false;
        // Files that came or changed are looked into on a thread of its own,
        // so that the names go on following the index, however slow a file is.
        let mut reader: Option<thread::ScopedJoinHandle<'s, Read>> = None;
        // The query given at the start is as good as typed.
        let mut pace = Pace {
            asked: true,
            ..Pace::default()
        };
        loop {
            let due = |pace: &Pace| pace.due(seen.load(Ordering::Relaxed));
            // Before there is an index there is nothing to search.
            let wait = due(&pace).filter(|_| data.is_some());
            let wait = match reader {
                Some(_) => Some(wait.map_or(TICK, |w| w.min(TICK))),
                None => wait,
            };
            let mut paint = still.paint.lock().unwrap();
            if paint.take_if(|at| *at <= Instant::now()).is_some() && output.waits() {
                repaint(window);
            }
            let wait = match *paint {
                Some(at) => {
                    let left = at.saturating_duration_since(Instant::now());
                    Some(wait.map_or(left, |w| w.min(left)))
                }
                None => wait,
            };
            drop(paint);
            let first = match wait {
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
                        // It ends by itself, as another search is wanted.
                        (reader, pace.reading) = (None, false);
                    }
                    Request::Look => (pace.last, pace.read) = (None, None),
                    // Nothing is due for them while no search asks for them.
                    Request::Words => {
                        pace.owed |= last.as_ref().is_some_and(|(q, r)| r.owes(q));
                    }
                }
            }
            if quit.load(Ordering::Acquire) {
                break;
            }
            let Some(snapshot) = data.clone() else {
                continue;
            };
            pace.changed |= pace.again.is_some_and(|at| at <= Instant::now());
            // With what was read, brought up to the index of now.
            let mut read = None;
            if let Some(done) = reader.take_if(|r| r.is_finished()) {
                let (results, began, cost) = done.join().unwrap();
                pace.has_read(began, cost);
                read = results;
            }
            if read.is_none() && due(&pace) != Some(Duration::ZERO) {
                continue;
            }
            let began = Instant::now();
            index::trace(|| format!("search: begins for {:?}", query.text));
            let cancel = || current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed);
            let mut query = query.clone();
            if query.reads_contents() {
                query.limit = query.limit.max(KEPT);
            } else if query.inside || query.pictures {
                query.limit = query.limit.max(NAMES);
            }
            // Made again for a change, it leaves the whole page there
            // until it is done.
            // Nor do close matches make room for nothing found yet.
            let mut show = |page: Results| {
                if pace.asked && !(loose && page.total == 0) && output.put(id, page, cancel) {
                    repaint(window);
                }
            };
            let before = last.as_ref().map(|(q, r)| (q, r));
            // For a change the names come first, and files only once those
            // are shown and it is their turn.
            let standing = before.filter(|(q, r)| !pace.asked && query.keeps_up(q, r));
            if let Some((_, r)) = standing.filter(|_| read.is_none() && !pace.changed) {
                pace.reads();
                let (query, r) = (query.clone(), r.basis());
                let cancel =
                    move || current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed);
                reader = Some(scope.spawn(move || {
                    #[cfg(test)]
                    slow.begun.store(true, Ordering::Release);
                    let read = look_into(&query, &r, snapshot, cancel);
                    #[cfg(test)]
                    slow.end(quit);
                    read
                }));
                continue;
            }
            let busy = biteverything::usage();
            let busy = busy.filter(|_| standing.is_none() && query.looks_inside());
            // The names took no time where nothing else changed meanwhile.
            let same = |r: &Results| Arc::ptr_eq(&r.snapshot, &snapshot);
            let ready = read.as_ref().is_some_and(same);
            let found = match (read, standing) {
                (Some(r), _) if ready => Some(r),
                (Some(r), _) => query.keep_up(&query, &r.basis(), snapshot, false, cancel),
                (None, Some((q, r))) => query.keep_up(q, r, snapshot, false, cancel),
                (None, None) => query.search_live(before, snapshot, cancel, &mut show),
            };
            // Given up for a newer one, which is on its way here.
            let Some(results) = found else {
                continue;
            };
            let cost = || {
                let now = biteverything::usage()?;
                Some(began.elapsed().max(now.1.saturating_sub(busy?.1)))
            };
            let names = match standing {
                // Of the search before this one, whose names took as long.
                Some(_) if ready => pace.last.map(|l| l.1),
                Some(_) => Some(began.elapsed()),
                None => query.keeps_up(&query, &results).then_some(results.elapsed),
            };
            let owes = results.owes(&query);
            let changed = pace.changed;
            // All of them are read once for what is typed, and from then on
            // only those that change, so the first of these need not wait.
            let first = standing.is_none() && names.is_some();
            let typed = pace.asked;
            pace.done(began, names, cost().filter(|_| !first), owes);
            // Only files left out of the list have changed.
            let calm = !typed && still.holds(&results);
            let unread = results.unread;
            pace.owes(began, unread);
            index::trace(|| format!("search: {:?}, {} found", query.text, results.total));
            let nothing =
                results.total == 0 && results.problem.is_none() && !results.snapshot.scanning;
            if !nothing || last.as_ref().is_none_or(|(q, _)| *q != query) {
                right = None;
            }
            last = Some((query.clone(), results.basis()));
            still.set(&results);
            if calm {
                output.swap(id, results);
                let mut paint = still.paint.lock().unwrap();
                paint.get_or_insert_with(|| Instant::now() + UNSEEN);
                continue;
            }
            let page = nothing.then(|| {
                let mut page = results.basis();
                page.elapsed = results.elapsed;
                page.unread = unread;
                page
            });
            // Nothing found shows at once, and what may have been meant
            // follows. Close matches on screen stay until then, rather
            // than blink with every letter.
            if !(nothing && loose) {
                loose = false;
                if output.put(id, results, || false) {
                    repaint(window);
                }
            }
            let Some(page) = page else {
                continue;
            };
            let looks = Instant::now();
            let again = look.as_ref().and_then(Look::again);
            if again.is_some_and(|at| at <= looks) {
                right = None;
            }
            let afresh = right.is_none();
            let mut found = query.meant_again(&mut right, page.snapshot.clone(), cancel);
            if let Some(found) = &mut found {
                found.unread = unread;
            }
            // Unless a newer search has begun meanwhile.
            if cancel() {
                continue;
            }
            pace.last = Some((began, began.elapsed()));
            if afresh {
                look = Some(Look::new(looks, looks.elapsed()));
            } else if let Some(look) = &mut look {
                let put_right = found.as_ref().is_some_and(|f| f.corrected.is_some());
                look.behind = !put_right && (look.behind || changed);
                pace.again = look.again();
            }
            if loose || found.is_some() {
                loose = found.is_some();
                if output.put(id, found.unwrap_or(page), cancel) {
                    repaint(window);
                }
            }
        }
    }
}

/// What looking into files gave, unless it was given up, when it began and
/// the time the processor took.
type Read = (Option<Results>, Instant, Duration);

fn look_into(
    query: &Query,
    before: &Results,
    snapshot: Arc<Snapshot>,
    cancel: impl Fn() -> bool + Sync,
) -> Read {
    let (began, busy) = (Instant::now(), biteverything::usage());
    index::trace(|| format!("search: reads for {:?}", query.text));
    let found = query.keep_up(query, before, snapshot, true, cancel);
    let spent = || Some(biteverything::usage()?.1.saturating_sub(busy?.1));
    let cost = began.elapsed().max(spent().unwrap_or_default());
    (found, began, cost)
}

pub struct Worker {
    tx: Sender<Request>,
    latest: Arc<Tray>,
    revision: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    seen: Arc<AtomicBool>,
    still: Arc<Still>,
    sums: Arc<Sums>,
    indexer: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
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
        album.tell(tx.clone(), window.clone());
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
        let still = Arc::<Still>::default();
        {
            let (sums, quit, seen) = (sums.clone(), stop.clone(), seen.clone());
            let (window, still) = (window.clone(), still.clone());
            thread::spawn(move || {
                sums.keep(low_memory, &quit, |before, now| {
                    if seen.load(Ordering::Relaxed) && !still.weighs(before, now) {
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
            still: still.clone(),
            #[cfg(test)]
            slow: Arc::default(),
        };
        thread::spawn(move || searches.keep(query));
        Self {
            tx,
            latest,
            revision,
            stop,
            seen,
            still,
            sums,
            indexer: Arc::new(Mutex::new(Some(indexer))),
        }
    }

    /// Ask the indexer to stop. Returns it for whoever has to wait for that.
    pub fn stop(&self) -> Option<thread::JoinHandle<()>> {
        self.stop.store(true, Ordering::Release);
        self.sums.stop();
        self.indexer.lock().unwrap().take()
    }
    /// Stop, and wait for the index to be written a last time.
    pub fn finish(&self) {
        self.finisher()();
    }
    /// What `finish` does, for where the worker itself is out of reach.
    pub fn finisher(&self) -> impl FnOnce() + Send + use<> {
        let (stop, sums, indexer) = (self.stop.clone(), self.sums.clone(), self.indexer.clone());
        move || {
            stop.store(true, Ordering::Release);
            sums.stop();
            let indexer = indexer.lock().unwrap().take();
            if let Some(indexer) = indexer {
                let _ = indexer.join();
            }
        }
    }

    /// Say whether anyone can see the window. While nobody can, changes to
    /// the index are searched only now and then.
    pub fn show(&self, seen: bool) {
        if self.seen.swap(seen, Ordering::AcqRel) != seen && seen {
            let _ = self.tx.send(Request::Look);
        }
    }

    /// Say whether the window shows more of the index than its results, as Disk
    /// usage does. Then it is told of every change.
    pub fn show_whole(&self, whole: bool) {
        self.still.whole.store(whole, Ordering::Release);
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

#[cfg(test)]
impl Worker {
    /// One without an indexer, over what the test hands it with `index`.
    pub fn bare(window: Arc<OnceLock<Context>>) -> Self {
        let (tx, requests) = channel();
        let (latest, stop) = (Arc::<Tray>::default(), Arc::<AtomicBool>::default());
        let (revision, seen) = (Arc::<AtomicU64>::default(), Arc::new(AtomicBool::new(true)));
        let still = Arc::<Still>::default();
        let searches = Searches {
            requests,
            window,
            output: latest.clone(),
            current: revision.clone(),
            quit: stop.clone(),
            seen: seen.clone(),
            still: still.clone(),
            #[cfg(test)]
            slow: Arc::default(),
        };
        thread::spawn(move || searches.keep(Query::default()));
        Self {
            tx,
            latest,
            revision,
            stop,
            seen,
            still,
            sums: Arc::default(),
            indexer: Arc::default(),
        }
    }

    pub fn index(&self, snapshot: Arc<Snapshot>) {
        let _ = self.tx.send(Request::Index(snapshot));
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
        pace.done(Instant::now(), None, None, false);
        assert_eq!((pace.due(true), pace.due(false)), (None, None));
        pace.changed = true;
        assert!(soon(pace.due(true), PACE));
        assert!(soon(pace.due(false), UNSEEN));
        // A slow search rests longer before a change brings the next.
        pace.last = Some((Instant::now(), Duration::from_secs(1)));
        assert!(soon(pace.due(true), Duration::from_secs(10)));
        pace.asked = true;
        assert_eq!((pace.due(true), pace.due(false)), (now, now));
        // Files that took long to read rest, and hold back no names.
        let (some, long) = (Duration::from_millis(5), Duration::from_secs(4));
        pace.done(Instant::now(), Some(some), Some(long), true);
        assert!(soon(pace.due(true), Duration::from_secs(40)));
        pace.changed = true;
        assert!(soon(pace.due(true), PACE));
        pace.done(Instant::now(), Some(some), None, true);
        assert!(soon(pace.due(true), Duration::from_secs(40)));
        // Nothing left to read, nothing to wake up for.
        pace.done(Instant::now(), Some(some), Some(some), false);
        assert_eq!(pace.due(true), None);
        // While files are read the names go on, and no others are begun with.
        let mut pace = Pace::default();
        pace.reads();
        pace.done(Instant::now(), Some(some), None, true);
        assert_eq!(pace.due(true), None);
        pace.changed = true;
        assert!(soon(pace.due(true), PACE));
        pace.changed = false;
        pace.has_read(Instant::now(), long);
        assert!(soon(pace.due(true), Duration::from_secs(40)));
    }

    #[test]
    fn many_files_that_come_together_are_read_together() {
        let ago = |ms| Instant::now().checked_sub(Duration::from_millis(ms));
        let mut pace = Pace {
            owed: true,
            ..Pace::default()
        };
        // A few are read at once.
        pace.owes(Instant::now(), MANY);
        assert_eq!(pace.due(true), Some(Duration::ZERO));
        pace.owes(Instant::now(), MANY * 3);
        assert!(pace.due(true) > Some(Duration::ZERO));
        // No more came for a while, or they never end.
        let now = Instant::now();
        for (first, last) in [(ago(600), ago(500)), (ago(10_000), Some(now))] {
            let Some(coming) = first.zip(last) else {
                continue;
            };
            pace.coming = Some(coming);
            assert_eq!(pace.due(true), Some(Duration::ZERO));
        }
    }

    // A search in the window, with an index and pictures of its own.
    struct Desk {
        folder: std::path::PathBuf,
        tx: Sender<Request>,
        output: Arc<Tray>,
        quit: Arc<AtomicBool>,
        slow: Arc<Slow>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Desk {
        fn new(tag: &str, query: impl FnOnce(&std::path::Path) -> Query) -> Self {
            let place = match cfg!(any(windows, target_os = "macos")) {
                true => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
                false => std::env::temp_dir(),
            };
            let folder = place.join(format!("bit-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let (tx, requests) = channel();
            let output = Arc::new(Tray::default());
            let quit = Arc::new(AtomicBool::new(false));
            let slow = Arc::new(Slow::default());
            let searches = Searches {
                requests,
                window: Arc::default(),
                output: output.clone(),
                current: Arc::default(),
                quit: quit.clone(),
                seen: Arc::new(AtomicBool::new(true)),
                still: Arc::default(),
                slow: slow.clone(),
            };
            let query = query(&folder);
            Self {
                folder,
                tx,
                output,
                quit,
                slow,
                thread: Some(thread::spawn(move || searches.keep(query))),
            }
        }
        fn index(&self, names: &[&str]) {
            let mut dir = biteverything::index::Directory::new(Arc::from(&*self.folder));
            for name in names {
                dir.push(name, false, 10, 1);
            }
            let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
            self.tx.send(Request::Index(snapshot)).unwrap();
        }
        // How long it is until the results are such.
        fn until(&self, test: impl Fn(&Results) -> bool) -> Duration {
            let begun = Instant::now();
            loop {
                let found = self.output.page.lock().unwrap().found.take();
                if found.is_some_and(|f| test(&f.1)) {
                    return begun.elapsed();
                }
                assert!(begun.elapsed() < Duration::from_secs(20), "it never came");
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    impl Drop for Desk {
        fn drop(&mut self) {
            self.quit.store(true, Ordering::Release);
            let _ = self.tx.send(Request::Look);
            let ended = self.thread.take().map(|t| t.join());
            let _ = std::fs::remove_dir_all(&self.folder);
            assert!(thread::panicking() || matches!(ended, Some(Ok(()))));
        }
    }

    #[test]
    fn a_change_waits_for_none_of_the_files_that_stayed() {
        let desk = Desk::new("calm", |folder| {
            // So much to read that it rests for long after that.
            let line = "déjà vu, naïveté\n".repeat(1 << 18);
            for i in 0..24 {
                std::fs::write(folder.join(format!("{i}.txt")), &line).unwrap();
            }
            std::fs::write(folder.join("a.txt"), "the budgét").unwrap();
            Query {
                text: "budgét".into(),
                inside: true,
                ..Query::default()
            }
        });
        let mut names: Vec<_> = (0..24).map(|i| format!("{i}.txt")).collect();
        names.push("a.txt".into());
        let index = |more: &[&str]| {
            let names = names.iter().map(String::as_str);
            desk.index(&names.chain(more.iter().copied()).collect::<Vec<_>>());
        };
        index(&[]);
        let read = desk.until(|r| !r.partial && r.total == 1);
        thread::sleep(PACE);
        std::fs::write(desk.folder.join("b.txt"), "a budgét").unwrap();
        index(&["b.txt", "budgét.txt"]);
        let took = desk.until(|r| !r.partial && r.total == 3 && r.found_inside() == 2);
        assert!(took < read * 4, "{took:?}, and {read:?} to read");
    }

    fn long_text(repeat: usize) -> String {
        "déjà vu, naïveté\n".repeat(repeat)
    }

    #[test]
    fn many_files_that_come_at_once_are_read_in_one_go() {
        const FILES: usize = 24;
        let name = |i: usize| format!("{i}.txt");
        let desk = Desk::new("burst", |folder| {
            // More than is read in a second.
            let text = long_text(1 << 17) + "budgét";
            for i in 0..FILES {
                std::fs::write(folder.join(name(i)), &text).unwrap();
            }
            Query {
                text: "budgét".into(),
                inside: true,
                ..Query::default()
            }
        });
        let names: Vec<_> = (0..FILES).map(name).collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        desk.index(&names[..1]);
        desk.until(|r| !r.partial && r.total == 1);
        desk.index(&names);
        desk.until(|r| r.unread == FILES - 1);
        // All together, or a rest of ten times the work would come between.
        desk.until(|r| {
            r.unread < FILES - 1 && {
                assert_eq!((r.unread, r.total), (0, FILES));
                true
            }
        });
    }

    #[test]
    fn names_are_followed_while_a_slow_file_is_read() {
        let desk = Desk::new("slow", |folder| {
            std::fs::write(folder.join("a.txt"), "the budgét").unwrap();
            // Little, as reading gives way to all else on a busy machine. What
            // is slow about it is said below.
            let text = long_text(20_000) + "budgét";
            for i in 0..4 {
                std::fs::write(folder.join(format!("slow {i}.txt")), &text).unwrap();
            }
            Query {
                text: "budgét".into(),
                inside: true,
                ..Query::default()
            }
        });
        let mut names = vec!["a.txt"];
        desk.index(&names);
        desk.until(|r| !r.partial && r.total == 1);
        names.extend(["slow 0.txt", "slow 1.txt", "slow 2.txt", "slow 3.txt"]);
        // A fast machine would be done with them before the name comes.
        desk.slow.on.store(true, Ordering::Release);
        desk.index(&names);
        desk.until(|r| r.unread == 4);
        let end = Instant::now() + Duration::from_secs(20);
        while !desk.slow.begun.load(Ordering::Acquire) {
            assert!(Instant::now() < end, "the files are never read");
            thread::sleep(Duration::from_millis(1));
        }
        names.push("budgét.txt");
        desk.index(&names);
        desk.until(|r| {
            r.total - r.found_inside() == 1 && {
                assert_eq!((r.unread, r.found_inside()), (4, 1));
                true
            }
        });
        desk.slow.on.store(false, Ordering::Release);
        // What was read of the index before is there with what came since.
        desk.until(|r| r.unread == 0 && r.total == 6 && r.found_inside() == 5);
    }

    #[test]
    fn a_search_follows_the_words_read_in_pictures() {
        use biteverything::pictures::words::{Found, Words};
        let mut words = None;
        let desk = Desk::new("follow", |folder| {
            let open = Words::open(&folder.join("words.bin")).unwrap();
            words = Some(Arc::new(open));
            Query {
                text: "budget".into(),
                pictures: true,
                words: words.clone(),
                ..Query::default()
            }
        });
        let words = words.unwrap();
        let tx = desk.tx.clone();
        words.watch(move || {
            let _ = tx.send(Request::Words);
        });
        desk.index(&["a.png", "b.png"]);
        desk.until(|r| !r.partial && r.total == 0);
        let path = desk.folder.join("a.png");
        let shown = Found::Words("the budget");
        words.add(&path, 10, 1, None, shown).unwrap();
        desk.until(|r| !r.partial && r.total == 1);
        words.remove_outside(&[]).unwrap();
        desk.until(|r| !r.partial && r.total == 0);
    }

    #[test]
    fn a_query_put_right_follows_the_disk() {
        let desk = Desk::new("typo", |_| Query {
            text: "invocie".into(),
            ..Query::default()
        });
        desk.index(&["invoice.txt", "notes.txt"]);
        desk.until(|r| r.total == 1 && r.corrected.is_some());
        // The rows stay until the new ones are there.
        desk.index(&["invoice.txt", "invoice 2.txt"]);
        desk.until(|r| {
            assert!(r.total > 0, "it went for a moment");
            r.total == 2 && r.corrected.as_ref().is_some_and(|c| c.shown == "invoice")
        });
        desk.index(&["notes.txt"]);
        desk.until(|r| r.total == 0 && !r.loose && r.corrected.is_none());
        // It may only have been away for a moment.
        desk.index(&["invoice.txt"]);
        desk.until(|r| r.total == 1 && r.corrected.is_some());
        // A file that has it as typed.
        desk.index(&["invocie.txt", "invoice.txt"]);
        desk.until(|r| r.total == 1 && !r.loose && r.corrected.is_none());
    }

    #[test]
    fn a_word_nothing_was_like_is_looked_for_again() {
        let desk = Desk::new("later", |_| Query {
            text: "invocie".into(),
            ..Query::default()
        });
        desk.index(&["notes.txt"]);
        desk.until(|r| r.total == 0);
        // Time for the look at spellings that follows.
        thread::sleep(Duration::from_millis(200));
        // One change, and none after it to look again for.
        desk.index(&["notes.txt", "invoice.txt"]);
        desk.until(|r| r.total == 1 && r.corrected.is_some());
        // Another word, once the file with that one is gone.
        desk.index(&["notes.txt"]);
        desk.until(|r| r.total == 0);
        thread::sleep(Duration::from_millis(200));
        desk.index(&["notes.txt", "invocle.txt"]);
        let shown = |r: &Results| r.corrected.as_ref().map(|c| c.shown.clone());
        desk.until(|r| shown(r).as_deref() == Some("invocle"));
    }

    #[test]
    fn a_look_that_gave_nothing_is_not_done_again_at_once() {
        let now = Instant::now();
        let mut look = Look::new(now, Duration::from_millis(10));
        // Not at all while the index stays as it is.
        assert_eq!(look.again(), None);
        look.behind = true;
        assert_eq!(look.again(), Some(now + AGAIN));
        let mut slow = Look::new(now, Duration::from_secs(1));
        slow.behind = true;
        assert_eq!(slow.again(), Some(now + Duration::from_secs(20)));
        // It waits its turn as every change does.
        let mut pace = Pace {
            last: Some((now, Duration::ZERO)),
            again: Some(now),
            ..Pace::default()
        };
        assert_eq!(pace.due(true), Some(Duration::ZERO));
        pace.changed = true;
        assert!(pace.due(true).unwrap() > PACE / 2);
        assert!(pace.due(false).unwrap() > UNSEEN / 2);
    }

    #[test]
    fn a_word_put_right_stays_when_it_begins_words_by_chance() {
        let desk = Desk::new("chance", |_| Query {
            text: "strign".into(),
            ..Query::default()
        });
        let chance = "stripIgnoredCharacters.js";
        desk.index(&[chance, "string.h"]);
        desk.until(|r| r.total == 1 && r.corrected.is_some());
        desk.index(&[chance, "string.h", "strings.h"]);
        desk.until(|r| r.total == 2 && r.corrected.is_some());
        // Then only the close match is left, and it comes back after that.
        desk.index(&[chance]);
        desk.until(|r| r.total == 1 && r.loose && r.corrected.is_none());
        desk.index(&[chance, "string.h", "strings.h"]);
        desk.until(|r| r.total == 2 && r.corrected.is_some());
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
            still: Arc::default(),
            slow: Arc::default(),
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
        let place = match cfg!(any(windows, target_os = "macos")) {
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
            still: Arc::default(),
            slow: Arc::default(),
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

    // Browsers write all day, and none of that is to move or paint the list.
    #[test]
    fn what_programs_write_does_not_paint_the_window() {
        let folder = std::path::PathBuf::from("/home/me");
        let (painted, window) = (Arc::new(AtomicU64::new(0)), Context::default());
        let count = painted.clone();
        window.set_request_repaint_callback(move |_| {
            count.fetch_add(1, Ordering::AcqRel);
        });
        let worker = Worker::bare(Arc::new(OnceLock::from(window.clone())));
        let index = |own: &[&str], theirs: &[&str], skipped| {
            let mut home = biteverything::index::Directory::new(Arc::from(&*folder));
            home.push(".cache", true, 0, 1);
            own.iter().for_each(|n| home.push(n, false, 10, 1));
            let mut cache =
                biteverything::index::Directory::new(Arc::from(&*folder.join(".cache")));
            theirs.iter().for_each(|n| cache.push(n, false, 10, 9));
            let mut snapshot = Snapshot::from_dirs(vec![home, cache]);
            snapshot.skipped = skipped;
            worker.index(Arc::new(snapshot));
        };
        // The next results, and how often the window was to paint for them.
        let next = || {
            let begun = Instant::now();
            loop {
                if let Some(found) = worker.poll() {
                    // It is asked to only after they are there.
                    thread::sleep(Duration::from_millis(50));
                    let asked = painted.load(Ordering::Acquire) > 0;
                    // A window is asked once for each frame. This one is it.
                    let _ = window.run(Default::default(), |_| {});
                    painted.store(0, Ordering::Release);
                    return (found, asked);
                }
                assert!(begun.elapsed() < Duration::from_secs(20), "it never came");
                thread::sleep(Duration::from_millis(2));
            }
        };
        let own = Some(Arc::new(vec![folder.clone()]));
        let list = Query {
            own,
            ..Query::default()
        };
        worker.submit(list.clone());
        index(&["a.txt"], &["1"], 0);
        let (first, paints) = next();
        assert!(paints && first.left_out && first.total == 1);
        for theirs in [&["1", "2"][..], &["3"], &["1", "2", "3"]] {
            index(&["a.txt"], theirs, 0);
            let (now, paints) = next();
            assert!(!paints && now.total == 1);
            // The window has the index of now all the same.
            assert_eq!(now.snapshot.count, 2 + theirs.len());
        }
        // The window lets go of the index before that in the end, though it
        // looks the same, unless it has already.
        let due = || {
            *worker.still.paint.lock().unwrap() = Some(Instant::now());
            // Has the thread look at the time.
            worker.tx.send(Request::Words).unwrap();
        };
        index(&["a.txt"], &["4"], 0);
        let begun = Instant::now();
        while !worker.latest.waits() {
            assert!(begun.elapsed() < Duration::from_secs(20), "it never came");
            thread::sleep(Duration::from_millis(2));
        }
        thread::sleep(Duration::from_millis(50));
        assert_eq!(painted.load(Ordering::Acquire), 0);
        due();
        while painted.load(Ordering::Acquire) == 0 {
            assert!(begun.elapsed() < Duration::from_secs(20), "it never paints");
            thread::sleep(Duration::from_millis(2));
        }
        assert!(next().1);
        due();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(painted.load(Ordering::Acquire), 0);
        // One of the person's own is shown, and so is what is said beside it.
        index(&["a.txt", "b.txt"], &["3"], 0);
        assert!(next().1);
        index(&["a.txt", "b.txt"], &["3"], 4);
        assert!(next().1);
        // Disk usage shows those files too.
        worker.show_whole(true);
        index(&["a.txt", "b.txt"], &["4"], 4);
        assert!(next().1);
        worker.show_whole(false);
        // Nothing is held back of what is typed, nor of the whole list.
        for (text, own) in [("3", list.own.clone()), ("", None)] {
            worker.submit(Query {
                text: text.into(),
                own,
                ..Query::default()
            });
            index(&["a.txt", "b.txt"], &["3"], 4);
            while next().0.snapshot.count != 4 {}
            index(&["a.txt", "b.txt"], &["3", "33"], 4);
            assert!(next().1, "{text}");
        }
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
