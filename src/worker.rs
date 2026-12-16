use biteverything::{
    index::{self, Settings, Snapshot},
    search::{Query, Results},
};
use eframe::egui::Context;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
};

enum Request {
    Search(u64, Query),
    Index(Arc<Snapshot>),
}

pub struct Worker {
    tx: Sender<Request>,
    latest: Arc<Mutex<Option<(u64, Results)>>>,
    revision: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    indexer: Option<thread::JoinHandle<()>>,
}

impl Worker {
    /// `keep` saves the index between launches. `fresh` discards the saved
    /// copy first. `before` is the indexer this one takes over from.
    pub fn new(
        ctx: Context,
        mut settings: Settings,
        mut query: Query,
        keep: bool,
        fresh: bool,
        before: Option<thread::JoinHandle<()>>,
    ) -> Self {
        let (tx, requests) = channel();
        // A hidden tray window may not paint for hours. Keep only its latest page.
        let latest = Arc::new(Mutex::new(None));
        let output = latest.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let revision = Arc::new(AtomicU64::new(0));
        let updates = tx.clone();
        let done = stop.clone();
        let indexer = thread::spawn(move || {
            // One indexer at a time. The one before has to be gone, with its
            // watches and its last write, before the file is touched.
            if let Some(before) = before {
                let _ = before.join();
            }
            let cache = crate::platform::cache();
            if let Some(folder) = cache.as_ref().and_then(|p| p.parent()) {
                // The index does not list the folder it is written to, and
                // the cache of 1.0 is replaced by it.
                settings.excluded.push(folder.to_owned());
                let _ = std::fs::remove_file(folder.join("names.idx"));
            }
            let cache = cache.filter(|path| {
                if !keep || fresh {
                    biteverything::store::clear(path, true);
                }
                keep
            });
            // The command line and Pro search this index instead of their own.
            let live = Arc::new(Mutex::new(None));
            let shared = live.clone();
            if let Some(file) = biteverything::share::places("share.json", false)
                .into_iter()
                .next()
            {
                let _ =
                    biteverything::share::serve(file, settings.roots.clone(), live, done.clone());
            }
            index::run(settings, cache, done, move |s| {
                *shared.lock().unwrap() = Some(s.clone());
                let _ = updates.send(Request::Index(s));
            })
        });
        let current = revision.clone();
        let quit = stop.clone();
        thread::spawn(move || {
            let mut data: Option<Arc<Snapshot>> = None;
            let mut id = 0;
            // The last finished search, for the next keystroke to narrow.
            let mut last: Option<(Query, Results)> = None;
            while let Ok(first) = requests.recv() {
                for req in std::iter::once(first).chain(requests.try_iter()) {
                    match req {
                        Request::Index(s) => data = Some(s),
                        Request::Search(n, q) => {
                            id = n;
                            query = q;
                        }
                    }
                }
                if quit.load(Ordering::Acquire) {
                    break;
                }
                let cancel =
                    || current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed);
                let earlier = last.as_ref().filter(|(q, r)| {
                    data.as_ref().is_some_and(|s| Arc::ptr_eq(s, &r.snapshot)) && query.narrows(q)
                });
                let found = match (earlier, &data) {
                    (Some((_, r)), _) => query.refine(r, cancel),
                    (None, Some(snapshot)) => query.search(snapshot.clone(), cancel),
                    (None, None) => None,
                };
                if let Some(mut results) = found {
                    last = Some((query.clone(), results.basis()));
                    if results.total == 0 && !results.snapshot.scanning {
                        results.suggestion =
                            biteverything::filters::suggest(&results.snapshot, &query, || {
                                current.load(Ordering::Relaxed) != id
                                    || quit.load(Ordering::Relaxed)
                            });
                    }
                    *output.lock().unwrap() = Some((id, results));
                    ctx.request_repaint();
                }
            }
        });
        Self {
            tx,
            latest,
            revision,
            stop,
            indexer: Some(indexer),
        }
    }

    /// Ask the indexer to stop. Returns it for whoever has to wait for that.
    pub fn stop(&mut self) -> Option<thread::JoinHandle<()>> {
        self.stop.store(true, Ordering::Release);
        self.indexer.take()
    }
    /// Stop, and wait for the index to be written a last time.
    pub fn finish(&mut self) {
        if let Some(indexer) = self.stop() {
            let _ = indexer.join();
        }
    }

    pub fn submit(&self, query: Query) {
        let id = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(Request::Search(id, query));
    }
    pub fn poll(&self) -> Option<Results> {
        let id = self.revision.load(Ordering::Acquire);
        self.latest
            .lock()
            .unwrap()
            .take()
            .and_then(|(n, r)| (n == id).then_some(r))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
