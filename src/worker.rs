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
        low_memory: bool,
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
            // The last finished search, for the next keystroke to narrow and
            // for a change on disk to be taken in without searching afresh.
            let mut last: Option<(Query, Results)> = None;
            // The spelling looked for when it found nothing, and what came
            // of it: kept while the query stands, however the disk changes.
            let mut tried: Option<Option<String>> = None;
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
                index::trace(|| format!("search: begins for {:?}", query.text));
                let cancel =
                    || current.load(Ordering::Relaxed) != id || quit.load(Ordering::Relaxed);
                let found = data.clone().and_then(|snapshot| match &last {
                    Some((q, r)) => query.follow(q, r, snapshot, cancel),
                    None => query.search(snapshot, cancel),
                });
                if let Some(mut results) = found {
                    if results.total > 0 || last.as_ref().is_none_or(|(q, _)| *q != query) {
                        tried = None;
                    }
                    results.suggestion = tried.clone().flatten();
                    index::trace(|| format!("search: {:?}, {} found", query.text, results.total));
                    last = Some((query.clone(), results.basis()));
                    // Nothing found shows at once. A spelling to try
                    // follows when one turns up.
                    let empty = results.total == 0 && !results.snapshot.scanning && tried.is_none();
                    let page = empty.then(|| {
                        let mut page = results.basis();
                        page.elapsed = results.elapsed;
                        page
                    });
                    *output.lock().unwrap() = Some((id, results));
                    ctx.request_repaint();
                    if let Some(mut page) = page {
                        let hint = biteverything::filters::suggest(&page.snapshot, &query, cancel);
                        // Unless a newer search has begun meanwhile.
                        if cancel() {
                            continue;
                        }
                        tried = Some(hint.clone());
                        if hint.is_some() {
                            page.suggestion = hint;
                            let mut out = output.lock().unwrap();
                            if !cancel() {
                                *out = Some((id, page));
                                ctx.request_repaint();
                            }
                        }
                    }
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
