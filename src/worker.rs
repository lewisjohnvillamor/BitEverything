use biteverything::{
    index::{self, Settings, Snapshot},
    search::{Query, Results},
};
use eframe::egui::Context;
use std::{
    path::PathBuf,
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
    /// `before` is the indexer this one takes over from. `fresh` discards
    /// the saved index first, as does a setting not to keep one.
    pub fn new(
        ctx: Context,
        settings: Settings,
        cache: Option<PathBuf>,
        fresh: bool,
        mut query: Query,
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
            // One indexer at a time. The one before has to be gone, with
            // its watches and its last write, before the file is touched.
            if let Some(before) = before {
                let _ = before.join();
            }
            let keep = settings.persist && !fresh;
            let cache = cache.filter(|path| {
                if !keep {
                    biteverything::store::clear(path, true);
                }
                settings.persist
            });
            index::run(settings, cache, done, move |s| {
                let _ = updates.send(Request::Index(s));
            })
        });
        let current = revision.clone();
        let quit = stop.clone();
        thread::spawn(move || {
            let mut data = None;
            let mut id = 0;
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
                if let Some(snapshot) = &data
                    && let Some(results) = query.search(snapshot.clone(), || {
                        current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed)
                    })
                {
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
        self.stop();
    }
}
