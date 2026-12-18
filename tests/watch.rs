//! Linux lets each user hold only so many folder watches. The app keeps to
//! its share, watches the shallow folders, and checks the rest on a timer.
#![cfg(target_os = "linux")]

use biteverything::{
    index::{self, Settings, Snapshot},
    search::Query,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// The share of watches the test allows, and the folders it makes: the
// location, 30 below it, 3 below each of those, and two deeper still.
const SHARE: usize = 40;
const FOLDERS: usize = 1 + 30 + 90 + 2;

struct Running {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Arc<Snapshot>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    fn start(root: &Path) -> Self {
        let settings = Settings {
            roots: vec![root.to_owned()],
            hidden: false,
            excluded: vec![],
        };
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            index::run(settings, None, quit, |s| {
                let _ = tx.send(s);
            })
        });
        Self {
            stop,
            rx,
            handle: Some(handle),
        }
    }

    // The first snapshot within `within` that `test` accepts.
    fn wait(
        &self,
        within: Duration,
        test: impl Fn(&Arc<Snapshot>) -> bool,
    ) -> Option<Arc<Snapshot>> {
        let until = Instant::now() + within;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let s = self.rx.recv_timeout(left).ok()?;
            if test(&s) {
                return Some(s);
            }
        }
    }

    // Whether `path` is found by name within `within`.
    fn finds(&self, path: &Path, within: Duration) -> bool {
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        self.wait(within, |s| {
            let query = Query {
                text: name.clone(),
                ..Query::default()
            };
            let results = query.search(s.clone(), || false).unwrap();
            results.position(path).is_some()
        })
        .is_some()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn folders_past_the_share_are_checked_on_a_timer() {
    // Set before any index starts, while this is the only thread.
    unsafe {
        std::env::set_var("BIT_WATCHES", SHARE.to_string());
        std::env::set_var("BIT_SWEEP", "3600");
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let tmp = Temp(std::env::temp_dir().join(format!("bit-watch-{}-{stamp}", std::process::id())));
    fs::create_dir(&tmp.0).unwrap();
    let root = index::real(&tmp.0);
    for d in 0..30 {
        for s in 0..3 {
            fs::create_dir_all(root.join(format!("d{d:02}/s{s}"))).unwrap();
        }
    }
    let deep = root.join("d00/s0/deep/deeper");
    fs::create_dir_all(&deep).unwrap();

    // With a timer too slow to matter, only watched folders update.
    let running = Running::start(&root);
    let settled = running
        .wait(Duration::from_secs(15), |s| {
            !s.scanning && s.folders() == FOLDERS
        })
        .expect("the index did not settle");
    assert!(!settled.watch_failed);
    let s = running
        .wait(Duration::from_secs(5), |s| s.unwatched == FOLDERS - SHARE)
        .or_else(|| (settled.unwatched == FOLDERS - SHARE).then_some(settled.clone()));
    assert!(
        s.is_some(),
        "expected {} folders without a watch",
        FOLDERS - SHARE
    );
    // Every folder one level down outranks the deepest ones.
    let shallow = root.join("d29/shallow.txt");
    fs::write(&shallow, b"").unwrap();
    assert!(running.finds(&shallow, Duration::from_secs(5)));
    let unseen = deep.join("unseen.txt");
    fs::write(&unseen, b"").unwrap();
    assert!(!running.finds(&unseen, Duration::from_secs(3)));
    drop(running);

    // A short timer finds a new file in a folder without a watch.
    unsafe { std::env::set_var("BIT_SWEEP", "2") };
    let running = Running::start(&root);
    running
        .wait(Duration::from_secs(15), |s| !s.scanning)
        .expect("the index did not settle");
    let later = deep.join("later.txt");
    fs::write(&later, b"").unwrap();
    assert!(running.finds(&later, Duration::from_secs(15)));
}
