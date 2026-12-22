//! Names left out by a pattern stay out however they come: with the first
//! scan, as a change while the index is live, or from a saved index.
use biteverything::{
    index::{self, Settings, Snapshot},
    store,
};
use std::{
    collections::BTreeSet,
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

impl Temp {
    fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("bit-rules-{name}-{}-{stamp}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(index::real(&path))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Engine {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Arc<Snapshot>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    fn start(settings: &Settings, cache: Option<&Path>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (settings, cache, quit) = (settings.clone(), cache.map(Path::to_owned), stop.clone());
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            index::run(settings, cache, quit, move |s| {
                let _ = tx.send(s);
            })
        });
        Self {
            stop,
            rx,
            handle: Some(handle),
        }
    }

    fn until(&self, test: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let s = self.rx.recv_timeout(left).expect("it never came");
            if test(&s) {
                return s;
            }
        }
    }

    fn settled(&self) -> Arc<Snapshot> {
        self.until(|s| !s.scanning)
    }

    fn finish(mut self) {
        self.stop.store(true, Ordering::Release);
        self.handle.take().unwrap().join().unwrap();
    }
}

// Every path held, with those of the folders that are read, below `root`.
fn held(s: &Snapshot, root: &Path) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    s.each(|f| {
        let folder = f.path();
        let below = folder.strip_prefix(root).unwrap();
        all.insert(format!("{}/", below.display()));
        for e in f.entries() {
            all.insert(below.join(&*f.name(e)).display().to_string());
        }
    });
    all.remove("/");
    all.into_iter().map(|p| p.replace('\\', "/")).collect()
}

fn paths(all: &[&str]) -> BTreeSet<String> {
    all.iter().map(|p| p.to_string()).collect()
}

fn write(root: &Path, files: &[&str]) {
    for file in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }
}

fn settings(root: &Path, excluded: &[&str]) -> Settings {
    Settings {
        roots: vec![root.to_owned()],
        hidden: false,
        excluded: excluded.iter().map(PathBuf::from).collect(),
    }
}

#[test]
fn a_scan_and_later_changes_go_by_the_same_patterns() {
    let tmp = Temp::new("live");
    let root = &tmp.0;
    write(
        root,
        &[
            "app/main.js",
            "app/node_modules/dep/index.js",
            "app/old.tmp",
            "app/target/debug/app",
            "app/target/notes.txt",
            "build",
        ],
    );
    let patterns = ["Node_Modules", "*.tmp", "target/debug", "build/"];
    let engine = Engine::start(&settings(root, &patterns), None);
    let mut want = paths(&[
        "app",
        "app/",
        "app/main.js",
        "app/target",
        "app/target/",
        "app/target/notes.txt",
        "build",
    ]);
    assert_eq!(held(&engine.settled(), root), want);

    // New names, one of them a folder moved in with what it holds.
    write(
        root,
        &[
            "app/new.tmp",
            "lib/node_modules/a/b.js",
            "lib/build/out.txt",
            "app/node_modules/dep/more.js",
        ],
    );
    fs::rename(root.join("app/old.tmp"), root.join("app/old.txt")).unwrap();
    fs::rename(root.join("app/main.js"), root.join("app/main.tmp")).unwrap();
    write(root, &["lib/last.txt"]);
    want.remove("app/main.js");
    want.extend(paths(&["app/old.txt", "lib", "lib/", "lib/last.txt"]));
    let s = engine.until(|s| {
        let held = held(s, root);
        held.contains("lib/last.txt")
            && held.contains("app/old.txt")
            && !held.contains("app/main.js")
    });
    assert_eq!(held(&s, root), want);
    // Nor do they come a moment later.
    std::thread::sleep(Duration::from_millis(600));
    if let Some(s) = engine.rx.try_iter().last() {
        assert_eq!(held(&s, root), want);
    }
    engine.finish();
}

#[test]
fn a_saved_index_follows_patterns_that_come_and_go() {
    let tmp = Temp::new("saved");
    let root = tmp.0.join("data");
    let cache = tmp.0.join("index.bin");
    write(
        &root,
        &["a/keep.txt", "a/junk.tmp", "a/node_modules/x/y.js", "b.tmp"],
    );
    let all = paths(&[
        "a",
        "a/",
        "a/junk.tmp",
        "a/keep.txt",
        "a/node_modules",
        "a/node_modules/",
        "a/node_modules/x",
        "a/node_modules/x/",
        "a/node_modules/x/y.js",
        "b.tmp",
    ]);
    let less = paths(&["a", "a/", "a/keep.txt"]);
    let every = settings(&root, &[]);
    let some = settings(&root, &["node_modules", "*.tmp"]);

    let engine = Engine::start(&every, Some(&cache));
    assert_eq!(held(&engine.settled(), &root), all);
    engine.finish();

    // At once, from the first thing shown, though no folder has changed.
    let engine = Engine::start(&some, Some(&cache));
    let first = engine.until(|_| true);
    assert!(first.restored || !first.scanning);
    assert_eq!(held(&first, &root), less);
    if first.scanning {
        assert_eq!(held(&engine.settled(), &root), less);
    }
    engine.finish();
    let names = |cache: &Path| {
        let saved = store::load(cache, false).unwrap();
        held(&Snapshot::of_runs(saved.runs()), &root)
    };
    assert_eq!(names(&cache), less);

    // One of the two gone: what it left out is found again.
    let engine = Engine::start(&settings(&root, &["*.tmp"]), Some(&cache));
    let mut want = all.clone();
    want.retain(|p| !p.ends_with(".tmp"));
    assert_eq!(held(&engine.settled(), &root), want);
    engine.finish();
    assert_eq!(names(&cache), want);

    // The same when it is stopped before it has read anything again, and
    // only the launch after that gets to.
    for round in 0..5 {
        let engine = Engine::start(&some, Some(&cache));
        assert_eq!(held(&engine.settled(), &root), less);
        engine.finish();
        let engine = Engine::start(&every, Some(&cache));
        std::thread::sleep(Duration::from_millis(round * 3));
        engine.finish();
        let engine = Engine::start(&every, Some(&cache));
        assert_eq!(held(&engine.settled(), &root), all, "{round}");
        engine.finish();
    }
}

#[test]
fn settings_from_before_patterns_still_load() {
    let old = r#"{"roots":["/home/me"],"hidden":false,"excluded":["/home/me/Private"]}"#;
    let s: Settings = serde_json::from_str(old).unwrap();
    assert!(s.allows(Path::new("/home/me/x")) && !s.allows(Path::new("/home/me/Private/x")));
    let older: Settings = serde_json::from_str(r#"{"roots":[],"hidden":true}"#).unwrap();
    assert!(older.excluded.is_empty());
    // A pattern is kept as typed, not turned into a path.
    let mut s = s.spelled();
    s.excluded.push("node_modules".into());
    let text = serde_json::to_string(&s).unwrap();
    let back: Settings = serde_json::from_str(&text).unwrap();
    assert_eq!(
        back.spelled().patterns().collect::<Vec<_>>(),
        ["node_modules"]
    );
}

/// A location inside another is part of that one, so a name left out there is
/// left out in it as well. The index and what is said of a path agree.
#[test]
fn a_location_inside_another_goes_by_the_rules_of_that_one() {
    let temp = Temp::new("nested");
    write(
        &temp.0,
        &[
            "work/a.txt",
            "work/node_modules/kept/a.txt",
            "far/node_modules/kept/a.txt",
        ],
    );
    let mut settings = settings(&temp.0.join("work"), &["node_modules"]);
    for more in ["work/node_modules/kept", "far/node_modules/kept"] {
        settings.roots.push(temp.0.join(more));
    }
    let engine = Engine::start(&settings, None);
    let found = held(&engine.settled(), &temp.0);
    engine.finish();
    for (file, there) in [
        ("work/a.txt", true),
        ("work/node_modules/kept/a.txt", false),
        ("far/node_modules/kept/a.txt", true),
    ] {
        assert_eq!(settings.allows(&temp.0.join(file)), there, "{file}");
        assert_eq!(found.contains(file), there, "{file}");
    }
}
