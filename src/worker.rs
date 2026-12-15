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
}

impl Worker {
    pub fn new(ctx: Context, settings: Settings, cache: Option<PathBuf>, mut query: Query) -> Self {
        let (tx, requests) = channel();
        // A hidden tray window may not paint for hours. Keep only its latest page.
        let latest = Arc::new(Mutex::new(None));
        let output = latest.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let revision = Arc::new(AtomicU64::new(0));
        let updates = tx.clone();
        let done = stop.clone();
        thread::spawn(move || {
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
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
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
