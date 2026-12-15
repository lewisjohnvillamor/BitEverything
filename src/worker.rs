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
}

impl Worker {
    pub fn new(
        ctx: Context,
        mut settings: Settings,
        mut query: Query,
        persist: bool,
        warm: bool,
    ) -> Self {
        let (tx, requests) = channel();
        // A hidden tray window may not paint for hours. Keep only its latest page.
        let latest = Arc::new(Mutex::new(None));
        let output = latest.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let revision = Arc::new(AtomicU64::new(0));
        let updates = tx.clone();
        let done = stop.clone();
        thread::spawn(move || {
            let path = crate::cache::location();
            if let Some(p) = &path {
                settings.excluded.push(p.parent().unwrap().to_owned());
            }
            let mut cached = false;
            let before = if persist {
                crate::journal::checkpoint(&settings)
            } else {
                None
            };
            let mut seed = None;
            if warm
                && persist
                && let Some(p) = &path
                && let Some((data, stamp)) = crate::cache::load(p, &settings)
            {
                cached = true;
                let data = Arc::new(data);
                if stamp[0] != 0 && before.is_some() {
                    seed = Some((data.clone(), stamp))
                }
                let _ = updates.send(Request::Index(data));
            }
            let mut saved = None;
            index::run_seeded(
                settings.clone(),
                done.clone(),
                || seed.and_then(|(data, stamp)| crate::journal::replay(&settings, stamp, data)),
                |s| {
                    if cached && s.scanning {
                        return;
                    }
                    cached = false;
                    let ready = !s.scanning;
                    let data = Arc::new(s);
                    let _ = updates.send(Request::Index(data.clone()));
                    if persist
                        && ready
                        && let Some(p) = &path
                        && saved.is_none_or(|t: std::time::Instant| t.elapsed().as_secs() >= 300)
                    {
                        saved = Some(std::time::Instant::now());
                        if let Err(e) = crate::cache::save(
                            p,
                            &settings,
                            &data,
                            if data.skipped == 0 && !data.watch_failed {
                                before.unwrap_or_default()
                            } else {
                                [0, 0]
                            },
                            &done,
                        ) {
                            eprintln!("Cache write failed {e}");
                        }
                    }
                },
            )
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
                    && let Some(mut results) = query.search(snapshot.clone(), || {
                        current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed)
                    })
                {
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
