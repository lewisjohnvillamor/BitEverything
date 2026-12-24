//! A saved index must come back searchable at once, then converge on the
//! disk exactly, whatever happened while nothing was watching.
use biteverything::{
    folders::Folders,
    index::{self, Directory, Settings, Snapshot},
    search::Query,
    store,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};

struct Temp(PathBuf);
impl Temp {
    fn new(tag: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("bit-{tag}-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        // As the engine spells it: links resolved, and on Windows the long
        // names a temporary folder's short ones stand for.
        let path = biteverything::index::real(&path);
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Folders written moments ago are deliberately read again on the next
// launch. Wait until their times can be trusted, as on a disk at rest.
fn settle() {
    std::thread::sleep(Duration::from_millis(2200));
}

// Delete a location and, a while later, put an empty folder in its place. The
// new one is made while the old one is still there, as a disk may give the
// number of a deleted folder to the next one made, which is then taken for it.
fn replace(root: &Path) {
    let new = root.with_extension("new");
    fs::create_dir(&new).unwrap();
    fs::remove_dir_all(root).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    fs::rename(&new, root).unwrap();
}

struct Engine {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Arc<Snapshot>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    fn start(settings: &Settings, cache: &Path) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (settings, cache, quit) = (settings.clone(), cache.to_owned(), stop.clone());
        let thread = std::thread::spawn(move || {
            index::run(settings, Some(cache), quit, move |s| {
                let _ = tx.send(s);
            })
        });
        Self {
            stop,
            rx,
            thread: Some(thread),
        }
    }
    fn next(&self) -> Arc<Snapshot> {
        self.rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the index stopped publishing")
    }
    fn until(&self, wanted: impl Fn(&Snapshot) -> bool) -> Arc<Snapshot> {
        loop {
            let s = self.next();
            if wanted(&s) {
                return s;
            }
        }
    }
    fn finish(mut self) {
        self.stop.store(true, Ordering::Release);
        self.thread.take().unwrap().join().unwrap();
    }
}

// Every indexed path beneath `root` with whether it is a folder and its size.
fn listing(s: &Snapshot, root: &Path) -> BTreeMap<String, (bool, u64)> {
    let mut all = BTreeMap::new();
    for dir in &s.listings() {
        for e in &dir.entries {
            let path = dir.path.join(&*dir.name(e));
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
            let folder = e.kind() == index::Kind::Folder;
            let size = if folder { 0 } else { e.size() };
            assert!(
                all.insert(relative.replace('\\', "/"), (folder, size))
                    .is_none()
            );
        }
    }
    all
}

fn disk(root: &Path, at: &Path, all: &mut BTreeMap<String, (bool, u64)>) {
    for item in fs::read_dir(at).unwrap() {
        let item = item.unwrap();
        let meta = item.metadata().unwrap();
        let path = item.path();
        let relative = path.strip_prefix(root).unwrap().to_str().unwrap();
        if meta.is_dir() {
            all.insert(relative.replace('\\', "/"), (true, 0));
            disk(root, &path, all);
        } else if meta.is_file() {
            all.insert(relative.replace('\\', "/"), (false, meta.len()));
        }
    }
}

// When the index file or its log of changes was last written.
fn written(cache: &Path) -> Option<SystemTime> {
    let time = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    time(cache).max(time(&store::log_path(cache)))
}

fn saved(cache: &Path, older: Option<SystemTime>) {
    let until = Instant::now() + Duration::from_secs(20);
    while !written(cache).is_some_and(|t| older.is_none_or(|o| t > o)) {
        assert!(Instant::now() < until, "the index was never written");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn settings(root: &Path) -> Settings {
    Settings {
        roots: vec![root.to_owned()],
        hidden: false,
        excluded: vec![],
    }
}

#[test]
fn a_restart_shows_saved_results_then_matches_the_disk() {
    let tmp = Temp::new("restart");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("cache/index.bin");
    for folder in [
        "a/deep/deeper",
        "b",
        "edited",
        "empty",
        "moved-from",
        "gone/inner",
        "swap/inner/deep",
        "swap-next/inner/deep",
        "left/in/low",
        "right/in/low",
    ] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for file in [
        "top.txt",
        "a/One.PDF",
        "a/deep/two.txt",
        "a/deep/deeper/three.txt",
        "b/four.txt",
        "edited/grows.log",
        "moved-from/travels.txt",
        "gone/inner/lost.txt",
        "swap/inner/old.txt",
        "swap/inner/deep/older.txt",
        "swap-next/inner/new.txt",
        "swap-next/inner/deep/newer.txt",
        "left/in/l.txt",
        "left/in/low/ll.txt",
        "right/in/r.txt",
        "right/in/low/rr.txt",
    ] {
        fs::write(root.join(file), b"12345").unwrap();
    }
    settle();
    let config = settings(&root);

    let first = Engine::start(&config, &cache);
    let full = first.until(|s| !s.scanning);
    assert!(!full.restored);
    let mut before = BTreeMap::new();
    disk(&root, &root, &mut before);
    assert_eq!(listing(&full, &root), before);
    saved(&cache, None);
    first.finish();

    // Everything a closed app can miss: new, deleted and renamed names, a
    // whole new subtree, a removed subtree, one folder taking the name and
    // place of another, two folders trading places, and a file rewritten
    // in place, which leaves its folder's time untouched.
    let exchange = || {
        fs::rename(root.join("left"), root.join("between")).unwrap();
        fs::rename(root.join("right"), root.join("left")).unwrap();
        fs::rename(root.join("between"), root.join("right")).unwrap();
    };
    exchange();
    fs::rename(root.join("swap"), root.join("swap-old")).unwrap();
    fs::rename(root.join("swap-next"), root.join("swap")).unwrap();
    fs::write(root.join("a/new.txt"), b"new").unwrap();
    fs::remove_file(root.join("b/four.txt")).unwrap();
    fs::rename(root.join("top.txt"), root.join("Top-Renamed.txt")).unwrap();
    fs::create_dir_all(root.join("fresh/sub")).unwrap();
    fs::write(root.join("fresh/sub/leaf.txt"), b"leaf").unwrap();
    fs::remove_dir_all(root.join("gone")).unwrap();
    fs::rename(
        root.join("moved-from/travels.txt"),
        root.join("empty/travels.txt"),
    )
    .unwrap();
    let edited = fs::metadata(root.join("edited"))
        .unwrap()
        .modified()
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(root.join("edited/grows.log"))
        .unwrap()
        .set_len(4096)
        .unwrap();
    assert_eq!(
        fs::metadata(root.join("edited"))
            .unwrap()
            .modified()
            .unwrap(),
        edited
    );
    let mut after = BTreeMap::new();
    disk(&root, &root, &mut after);
    assert_ne!(before, after);

    let second = Engine::start(&config, &cache);
    // The first thing published is the saved state, before any scanning.
    let shown = second.next();
    assert!(shown.restored && shown.scanning);
    assert_eq!(listing(&shown, &root), before);
    // Names are exact as soon as the scan settles.
    let settled = second.until(|s| !s.scanning);
    assert!(!settled.restored);
    let names = |all: &BTreeMap<String, (bool, u64)>| all.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&listing(&settled, &root)), names(&after));
    // Sizes follow once the background pass reaches the edited file, or at
    // once where a change journal reported the edit.
    if listing(&settled, &root) != after {
        second.until(|s| listing(s, &root) == after);
    }
    // Live updates keep working on restored folders, and a folder swapped
    // for another under the same name brings its own contents with it.
    fs::write(root.join("a/deep/deeper/live.txt"), b"live").unwrap();
    fs::rename(root.join("swap"), root.join("swap-next")).unwrap();
    fs::rename(root.join("swap-old"), root.join("swap")).unwrap();
    exchange();
    let mut live = BTreeMap::new();
    disk(&root, &root, &mut live);
    second.until(|s| listing(s, &root) == live);
    second.finish();
    // What changed since the last write is written as the engine stops.
    assert!(kept(&cache).contains(&"live.txt".to_owned()));
}

#[test]
fn changed_settings_and_damaged_files_never_show_stale_results() {
    let tmp = Temp::new("settings");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("index.bin");
    fs::create_dir_all(root.join("keep")).unwrap();
    fs::create_dir_all(root.join("private/inner")).unwrap();
    fs::write(root.join("keep/a.txt"), b"a").unwrap();
    fs::write(root.join("keep/.dot"), b"dot").unwrap();
    fs::write(root.join("private/inner/secret.txt"), b"s").unwrap();
    settle();
    let mut config = settings(&root);
    // `rewritten` waits for the index file to be replaced by this run.
    let expect = |config: &Settings, wanted: &[&str], restored: bool, rewritten: bool| {
        let written = written(&cache);
        let engine = Engine::start(config, &cache);
        let first = engine.next();
        assert_eq!(first.restored, restored, "{wanted:?}");
        let s = if first.scanning {
            engine.until(|s| !s.scanning)
        } else {
            first
        };
        let found: Vec<_> = listing(&s, &root).into_keys().collect();
        assert_eq!(found, wanted);
        if rewritten {
            saved(&cache, written);
        }
        engine.finish();
    };
    let all = [
        "keep",
        "keep/a.txt",
        "private",
        "private/inner",
        "private/inner/secret.txt",
    ];
    expect(&config, &all, false, true);
    // Nothing changed, so nothing is written either.
    let untouched = written(&cache);
    expect(&config, &all, true, false);
    assert_eq!(written(&cache), untouched);
    // An added exclusion hides its subtree even though no folder changed.
    config.excluded = vec![root.join("private")];
    expect(&config, &["keep", "keep/a.txt"], true, true);
    // Removing it brings the subtree back.
    config.excluded.clear();
    expect(&config, &all, true, true);
    // Hidden names were never saved, so that choice starts from the disk.
    config.hidden = true;
    let mut with_hidden = all.to_vec();
    with_hidden.insert(1, "keep/.dot");
    expect(&config, &with_hidden, false, true);
    config.hidden = false;
    expect(&config, &all, false, true);

    // Damage of any kind falls back to a scan and is replaced. The new file
    // holds the same folders, though a journal position in it may have moved.
    let good = fs::read(&cache).unwrap();
    let held = |cache: &Path| {
        let saved = store::load(cache, false).expect("a readable index");
        let names = |d: &Directory| d.entries.iter().map(|e| d.name(e).into_owned()).collect();
        let all: Vec<(PathBuf, Vec<String>)> = saved
            .listings()
            .iter()
            .map(|d| (d.path.to_path_buf(), names(d)))
            .collect();
        all
    };
    let before = held(&cache);
    for damage in 0..4 {
        let mut bytes = good.clone();
        match damage {
            0 => bytes.truncate(bytes.len() / 2),
            1 => bytes[good.len() - 3] ^= 0x10,
            2 => bytes[9] ^= 1,
            _ => bytes.clear(),
        }
        fs::write(&cache, &bytes).unwrap();
        expect(&config, &all, false, true);
        assert_eq!(held(&cache), before);
    }
}

// The names the saved file holds, wherever in it they are.
fn kept(cache: &Path) -> Vec<String> {
    let saved = store::load(cache, false).expect("a readable index");
    let names = |d: &Directory| {
        d.entries
            .iter()
            .map(|e| d.name(e).into_owned())
            .collect::<Vec<_>>()
    };
    saved.listings().iter().flat_map(names).collect()
}

#[test]
fn the_file_follows_the_locations_and_outlasts_an_unplugged_one() {
    let tmp = Temp::new("locations");
    let (here, away) = (tmp.0.join("here"), tmp.0.join("away"));
    let cache = tmp.0.join("cache").join("index.bin");
    for root in [&here, &away] {
        fs::create_dir_all(root.join("inner")).unwrap();
    }
    fs::write(here.join("inner/stays.txt"), b"1").unwrap();
    fs::write(away.join("inner/travels.txt"), b"2").unwrap();
    settle();
    let mut config = settings(&here);
    config.roots.push(away.clone());
    let launch = |config: &Settings, rewritten: bool| {
        let written = written(&cache);
        let engine = Engine::start(config, &cache);
        let first = engine.next();
        let s = engine.until(|s| !s.scanning);
        if rewritten {
            saved(&cache, written);
        }
        engine.finish();
        (first, s)
    };
    let has = |s: &Snapshot, name: &str| {
        s.listings()
            .iter()
            .any(|d| d.entries.iter().any(|e| d.name(e) == name))
    };
    let (_, full) = launch(&config, true);
    assert!(has(&full, "stays.txt") && has(&full, "travels.txt"));
    // What a stopped save leaves behind is cleared away by the next launch.
    let litter = cache.with_extension("4242-7.tmp");
    fs::write(&litter, b"half a file").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // A drive unplugged: its files are no longer found, but what was known
    // of them is kept for its return.
    let parked = tmp.0.join("parked");
    fs::rename(&away, &parked).unwrap();
    let (_, without) = launch(&config, false);
    assert!(has(&without, "stays.txt") && !has(&without, "travels.txt"));
    assert!(without.missing && !full.missing);
    assert!(!litter.exists());
    assert!(kept(&cache).contains(&"travels.txt".to_owned()));
    let (_, still) = launch(&config, false);
    assert!(!has(&still, "travels.txt") && kept(&cache).contains(&"travels.txt".to_owned()));
    // Plugged back in, it is searchable from the first moment.
    fs::rename(&parked, &away).unwrap();
    let (first, back) = launch(&config, false);
    assert!(first.restored && has(&first, "travels.txt") && has(&back, "travels.txt"));
    assert!(!back.missing);

    // The same while the app runs: gone within moments of being unplugged,
    // and back, with what changed meanwhile, without a restart.
    let engine = Engine::start(&config, &cache);
    engine.until(|s| !s.scanning && has(s, "travels.txt"));
    fs::rename(&away, &parked).unwrap();
    engine.until(|s| has(s, "stays.txt") && !has(s, "travels.txt") && s.missing);
    fs::write(parked.join("inner/arrived.txt"), b"3").unwrap();
    fs::rename(&parked, &away).unwrap();
    engine.until(|s| has(s, "travels.txt") && has(s, "arrived.txt") && !s.missing);
    engine.finish();
    fs::remove_file(away.join("inner/arrived.txt")).unwrap();

    // A location taken out of the settings leaves the file as well.
    config.roots.pop();
    let (_, narrowed) = launch(&config, true);
    assert!(has(&narrowed, "stays.txt") && !has(&narrowed, "travels.txt"));
    assert_eq!(kept(&cache), ["inner", "stays.txt"]);
}

#[test]
fn every_saved_field_survives_and_no_input_can_panic() {
    let mut dirs = vec![];
    for (d, path) in ["/data", "/data/Ünïcode", "/data/Ünïcode/deep", "/other"]
        .iter()
        .enumerate()
    {
        let mut dir = Directory::new(Arc::from(Path::new(path)));
        for i in 0..(d * 37) as i64 {
            let name = match i % 4 {
                0 => format!("Report-{i:04}.PDF"),
                1 => format!("notes {i}.txt"),
                2 => format!("Ångström-{i}.JPG"),
                _ => format!("folder{i}"),
            };
            dir.push(
                &name,
                i % 4 == 3,
                (i as u64) << (i % 40),
                1_700_000_000 - i * i * 977,
            );
        }
        dir.push("epoch", false, u64::MAX, i64::MIN);
        dir.push("future", false, 0, i64::MAX);
        dirs.push(dir);
    }
    dirs.push(Directory::new(Arc::from(Path::new("/data/empty"))));
    let tmp = Temp::new("codec");
    let file = tmp.0.join("index.bin");
    let config = Settings {
        roots: vec!["/data".into(), "/other".into()],
        hidden: true,
        excluded: vec!["/data/skip me".into()],
    };
    let cursors = vec![store::Cursor {
        root: "/data".into(),
        journal: u64::MAX - 5,
        next: 1 << 40,
    }];
    let stop = AtomicBool::new(false);
    store::save(&file, &config, dirs.iter().rev(), &cursors, &stop).unwrap();
    let bytes = fs::read(&file).unwrap();
    assert!(store::parse(&bytes, false).is_none());
    let back = store::parse(&bytes, true).unwrap();
    assert_eq!(back.cursors, cursors);
    assert_eq!(back.excluded, config.excluded);
    // Folders that are listed but were never read are named, to be read next time.
    assert_eq!(back.unread.len(), 9 + 18 + 27);
    assert!(back.unread.contains(&"/data/Ünïcode/folder3".into()));
    assert!(!back.unread.contains(&"/data/empty".into()));
    let view = |dirs: &[Directory]| {
        let mut all: Vec<_> = dirs
            .iter()
            .map(|d| {
                let entries: Vec<_> = d
                    .entries
                    .iter()
                    .map(|e| {
                        (
                            d.name(e).into_owned(),
                            d.folded(e).to_owned(),
                            e.size(),
                            e.modified(),
                            e.kind(),
                        )
                    })
                    .collect::<Vec<_>>();
                // A folder's entries are kept in name order.
                let mut entries = entries;
                entries.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                (d.path.clone(), entries)
            })
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    assert_eq!(view(&back.listings()), view(&dirs));
    // The same state always produces the same bytes, after the header and
    // the generation that ties a log of changes to this copy.
    store::save(&file, &config, back.listings().iter(), &cursors, &stop).unwrap();
    assert_eq!(fs::read(&file).unwrap()[40..], bytes[40..]);
    let bytes = fs::read(&file).unwrap();
    // A stopped indexer leaves the file alone.
    stop.store(true, Ordering::Relaxed);
    assert!(store::save(&file, &config, [].iter(), &[], &stop).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);

    // Flip, cut and splice the file thousands of ways. A wrong byte must be
    // rejected by the checksum, and with the checksum repaired the decoder
    // must still refuse or return something every search can read.
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..6000 {
        let mut bad = bytes.clone();
        for _ in 0..1 + random() % 3 {
            let at = 32 + random() as usize % (bad.len() - 32);
            match random() % 4 {
                0 => bad[at] ^= 1 << (random() % 8),
                1 => bad[at] = random() as u8,
                2 => bad.truncate(at.max(33)),
                _ => bad.insert(at, random() as u8),
            }
        }
        if bad == bytes {
            continue;
        }
        assert!(store::parse(&bad, true).is_none(), "round {round}");
        let (head, body) = bad.split_at_mut(32);
        head[16..24].copy_from_slice(&(body.len() as u64).to_le_bytes());
        head[24..32].copy_from_slice(&store::checksum(body).to_le_bytes());
        if let Some(parsed) = store::parse(&bad, true) {
            let snapshot = Arc::new(Snapshot::of_run(parsed.run));
            for text in ["", "report", "ång", "ext:pdf", "path:data"] {
                let query = Query {
                    text: text.into(),
                    limit: usize::MAX,
                    ..Default::default()
                };
                let results = query.search(snapshot.clone(), || false).unwrap();
                for i in 0..results.hits.len() {
                    let _ = results.path(i);
                }
            }
        }
    }
}

#[test]
fn a_save_writes_only_what_changed_and_a_damaged_log_loses_only_its_tail() {
    let tmp = Temp::new("ledger");
    let file = tmp.0.join("index.bin");
    let log = store::log_path(&file);
    let config = Settings {
        roots: vec!["/data".into()],
        hidden: false,
        excluded: vec![],
    };
    let folder = |name: String, extra: usize| {
        let mut dir = Directory::new(Arc::from(PathBuf::from(format!("/data/{name}")).as_path()));
        for i in 0..50 + extra {
            dir.push(&format!("file-{i}.txt"), false, i as u64, 1_700_000_000);
        }
        dir
    };
    let name = |n: usize| format!("f{n:04}");
    // The folders as the app holds them, and what they should be.
    let mut folders = Folders::with_ids(false);
    let mut want = BTreeMap::new();
    let put = |folders: &mut Folders, want: &mut BTreeMap<PathBuf, usize>, dir: Directory| {
        want.insert(dir.path.to_path_buf(), dir.entries.len());
        folders.insert(Arc::new(dir));
    };
    for n in 0..400 {
        put(&mut folders, &mut want, folder(name(n), 0));
    }
    let stop = AtomicBool::new(false);
    let mut ledger = store::Ledger::default();
    // A save, as the app makes one: of a snapshot, after which what was
    // written need not be logged.
    let save = |ledger: &mut store::Ledger, folders: &mut Folders| {
        let snapshot = Snapshot::of_view(folders.view());
        ledger.save(&file, &config, &snapshot, &stop).unwrap();
        folders.saved(snapshot.seqs()[0]);
    };
    save(&mut ledger, &mut folders);
    let base = fs::read(&file).unwrap();
    assert!(!log.exists());
    // Nothing changed: nothing written.
    save(&mut ledger, &mut folders);
    assert!(!log.exists());
    let names = |saved: &store::Saved| {
        let mut all: Vec<_> = saved
            .listings()
            .iter()
            .map(|d| (d.path.to_path_buf(), d.entries.len()))
            .collect();
        all.sort();
        all
    };
    // Three rounds of a few changed, added and removed folders.
    let mut sizes = vec![];
    for round in 1..=3 {
        put(&mut folders, &mut want, folder(name(round * 10), round));
        put(&mut folders, &mut want, folder(name(1000 + round), 0));
        // One that sorts between folders the copy holds.
        put(
            &mut folders,
            &mut want,
            folder(format!("{}-new", name(round * 7)), round),
        );
        let gone = PathBuf::from(format!("/data/{}", name(round * 50)));
        folders.remove(&gone, |_, _| {});
        want.remove(&gone);
        save(&mut ledger, &mut folders);
        assert_eq!(
            fs::read(&file).unwrap(),
            base,
            "the whole copy is left alone"
        );
        sizes.push(fs::metadata(&log).unwrap().len());
        let expected: Vec<_> = want.iter().map(|(p, n)| (p.clone(), *n)).collect();
        assert_eq!(names(&store::load(&file, false).unwrap()), expected);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Each record is a small fraction of the copy.
    assert!(
        sizes[2] * 10 < base.len() as u64,
        "{sizes:?} against {}",
        base.len()
    );
    // A torn last record is dropped, and the rounds before it survive.
    let whole = fs::read(&log).unwrap();
    fs::write(&log, &whole[..whole.len() - 7]).unwrap();
    let back = store::load(&file, false).unwrap();
    assert!(back.listings().iter().any(|d| d.path.ends_with("f1002")));
    assert!(!back.listings().iter().any(|d| d.path.ends_with("f1003")));
    // The next save writes the whole file again rather than add to a log
    // that is not as it was left.
    let mut folders = Folders::from_runs(back.runs(), false);
    let mut ledger = back.ledger;
    put(&mut folders, &mut want, folder(name(1), 3));
    save(&mut ledger, &mut folders);
    assert!(!log.exists());
    assert_eq!(
        names(&store::load(&file, false).unwrap()).len(),
        folders.len()
    );
    // Changing most folders writes the whole copy again and drops the log.
    for n in 0..400 {
        put(&mut folders, &mut want, folder(name(n), 9));
    }
    save(&mut ledger, &mut folders);
    assert!(!log.exists());
    assert_ne!(fs::read(&file).unwrap(), base);
    // One writer at a time: a second claim fails until the first is let go,
    // and only the writer clears what an interrupted save left.
    let litter = file.with_extension("777-0.tmp");
    fs::write(&litter, b"another program's save in progress").unwrap();
    store::load(&file, false).unwrap();
    assert!(
        litter.exists(),
        "a reader removed another's file in progress"
    );
    let first = store::claim(&file).expect("the first claim");
    assert!(!litter.exists());
    assert!(store::claim(&file).is_err());
    drop(first);
    assert!(store::claim(&file).is_ok());
    // A log left from an older copy is ignored.
    fs::write(&log, &whole).unwrap();
    let back = store::load(&file, false).unwrap();
    assert!(
        back.listings()
            .iter()
            .filter(|d| {
                let name = d.path.file_name().unwrap().to_str().unwrap();
                name.len() == 5 && name[1..].parse::<usize>().unwrap() < 400
            })
            .all(|d| d.entries.len() == 59)
    );
}

fn has(s: &Snapshot, name: &str) -> bool {
    s.listings()
        .iter()
        .any(|d| d.entries.iter().any(|e| d.name(e) == name))
}

fn within(e: &Engine, secs: u64, wanted: impl Fn(&Snapshot) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    let mut last = None;
    while Instant::now() < until {
        if let Ok(s) = e.rx.recv_timeout(Duration::from_millis(200)) {
            last = Some(s);
        }
        if last.as_ref().is_some_and(|s| wanted(s)) {
            return true;
        }
    }
    false
}

// A location deleted and made again at the same path is another folder.
// What is written into it later must still be heard.
#[test]
fn a_location_made_again_is_still_watched() {
    let tmp = Temp::new("remade");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/ghost.txt"), b"1").unwrap();
    let e = Engine::start(&settings(&root), &cache);
    e.until(|s| !s.scanning);
    std::thread::sleep(Duration::from_millis(700));
    fs::remove_dir_all(&root).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("first.txt"), b"1").unwrap();
    assert!(within(&e, 10, |s| has(s, "first.txt") && !has(s, "ghost.txt")));
    std::thread::sleep(Duration::from_millis(700));
    fs::write(root.join("second.txt"), b"1").unwrap();
    assert!(
        within(&e, 12, |s| has(s, "second.txt")),
        "a file written into the new folder was never seen"
    );
    e.finish();
}

// A location replaced by an empty folder is set aside for its return. On
// the next launch what was set aside must not show as if it were there.
#[test]
fn a_location_set_aside_stays_aside_after_a_restart() {
    let tmp = Temp::new("aside");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/ghost.txt"), b"1").unwrap();
    settle();
    let config = settings(&root);
    let e = Engine::start(&config, &cache);
    e.until(|s| !s.scanning);
    saved(&cache, None);
    replace(&root);
    e.until(|s| !s.scanning && !has(s, "old") && s.dormant() > 0);
    std::thread::sleep(Duration::from_secs(6));
    e.finish();
    for _ in 0..2 {
        let e = Engine::start(&config, &cache);
        let first = e.next();
        assert!(!has(&first, "old") && !has(&first, "ghost.txt"));
        assert!(first.dormant() > 0);
        let done = e.until(|s| !s.scanning);
        assert!(!has(&done, "old"));
        std::thread::sleep(Duration::from_millis(500));
        e.finish();
    }
}

// Linux keeps watching a folder moved out of the tree. Each such watch is
// let go, so moving folders in and out cannot use up the system's supply.
#[cfg(target_os = "linux")]
#[test]
fn folders_moved_out_are_no_longer_watched() {
    fn watches() -> usize {
        fs::read_dir("/proc/self/fdinfo")
            .unwrap()
            .flatten()
            .filter_map(|f| fs::read_to_string(f.path()).ok())
            .map(|t| t.lines().filter(|l| l.starts_with("inotify wd:")).count())
            .sum()
    }
    let tmp = Temp::new("moved");
    let root = tmp.0.join("root");
    let out = tmp.0.join("out");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(&out).unwrap();
    let make = || {
        for i in 0..300 {
            fs::create_dir_all(root.join(format!("big/{}/{i}", i / 30))).unwrap();
        }
    };
    make();
    let e = Engine::start(&settings(&root), &cache);
    let folders = e.until(|s| !s.scanning).folders();
    std::thread::sleep(Duration::from_millis(800));
    let first = watches();
    for round in 0..3 {
        fs::rename(root.join("big"), out.join(format!("big{round}"))).unwrap();
        assert!(within(&e, 10, |s| !has(s, "big")));
        make();
        assert!(within(&e, 10, |s| s.folders() == folders));
    }
    std::thread::sleep(Duration::from_millis(800));
    // Other tests watch folders of their own meanwhile. Three leaked
    // rounds would add 900.
    assert!(
        watches() < first + 150,
        "{} watches, from {first}",
        watches()
    );
    e.finish();
}

// A location set aside behind an empty folder is held twice under one
// path. A save that only logs changes must keep both.
#[test]
fn a_set_aside_location_survives_a_logged_save() {
    let tmp = Temp::new("aside-inc");
    let root = tmp.0.join("root");
    let big = tmp.0.join("big");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/ghost.txt"), b"1").unwrap();
    for i in 0..300 {
        let d = big.join(format!("folder-number-{i:04}"));
        fs::create_dir_all(&d).unwrap();
        for j in 0..5 {
            fs::write(d.join(format!("some-file-name-{j}.txt")), b"x").unwrap();
        }
    }
    settle();
    let mut config = settings(&root);
    config.roots.push(big.clone());
    let e = Engine::start(&config, &cache);
    e.until(|s| !s.scanning);
    saved(&cache, None);
    replace(&root);
    e.until(|s| !s.scanning && !has(s, "old") && s.dormant() > 0);
    std::thread::sleep(Duration::from_secs(6));
    e.finish();
    for _ in 0..2 {
        let e = Engine::start(&config, &cache);
        let first = e.next();
        assert!(!has(&first, "old") && !has(&first, "ghost.txt"));
        assert!(first.dormant() > 0);
        let done = e.until(|s| !s.scanning);
        assert!(!has(&done, "old"));
        std::thread::sleep(Duration::from_millis(500));
        e.finish();
    }
}

// A location moved away (as a drive unplugged from a mount point)
// with an empty folder left in its place, saved to the log.
#[test]
fn an_unplugged_mount_point_survives_a_logged_save() {
    let tmp = Temp::new("mount-inc");
    let root = tmp.0.join("root");
    let parked = tmp.0.join("parked");
    let big = tmp.0.join("big");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/ghost.txt"), b"1").unwrap();
    for i in 0..300 {
        let d = big.join(format!("folder-number-{i:04}"));
        fs::create_dir_all(&d).unwrap();
        for j in 0..5 {
            fs::write(d.join(format!("some-file-name-{j}.txt")), b"x").unwrap();
        }
    }
    settle();
    let mut config = settings(&root);
    config.roots.push(big.clone());
    let e = Engine::start(&config, &cache);
    e.until(|s| !s.scanning);
    saved(&cache, None);
    let before = written(&cache);
    fs::rename(&root, &parked).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    fs::create_dir(&root).unwrap();
    e.until(|s| !s.scanning && !has(s, "ghost.txt") && s.dormant() > 0 && s.folders() == 302);
    std::thread::sleep(Duration::from_secs(1));
    e.finish();
    saved(&cache, before);
    let e = Engine::start(&config, &cache);
    let first = e.next();
    let shown = has(&first, "ghost.txt");
    let dormant = first.dormant();
    e.until(|s| !s.scanning);
    e.finish();
    assert!(
        !shown,
        "a folder of the unplugged location is searchable after a restart"
    );
    assert!(dormant > 0, "what was set aside was lost");
}

// The same, with the location's own listing changed after the last whole
// copy, so that what was saved of it is in the log alone.
#[test]
fn a_location_logged_since_the_copy_is_kept_when_unplugged() {
    let tmp = Temp::new("mount-logged");
    let root = tmp.0.join("root");
    let parked = tmp.0.join("parked");
    let big = tmp.0.join("big");
    let cache = tmp.0.join("cache/index.bin");
    fs::create_dir_all(root.join("old")).unwrap();
    fs::write(root.join("old/ghost.txt"), b"1").unwrap();
    for i in 0..300 {
        let d = big.join(format!("folder-number-{i:04}"));
        fs::create_dir_all(&d).unwrap();
        for j in 0..5 {
            fs::write(d.join(format!("some-file-name-{j}.txt")), b"x").unwrap();
        }
    }
    settle();
    let mut config = settings(&root);
    config.roots.push(big.clone());
    let e = Engine::start(&config, &cache);
    e.until(|s| !s.scanning);
    saved(&cache, None);
    std::thread::sleep(Duration::from_millis(1500));
    fs::write(root.join("new.txt"), b"2").unwrap();
    e.until(|s| has(s, "new.txt"));
    std::thread::sleep(Duration::from_secs(1));
    e.finish();
    let log = biteverything::store::log_path(&cache);
    assert!(log.exists(), "the change went to the log");
    fs::rename(&root, &parked).unwrap();
    fs::create_dir(&root).unwrap();
    let e = Engine::start(&config, &cache);
    let first = e.next();
    let shown = has(&first, "ghost.txt");
    let dormant = first.dormant();
    e.until(|s| !s.scanning);
    e.finish();
    assert!(!shown, "a folder of the unplugged location is searchable");
    assert!(dormant > 0, "what was saved of the location was lost");
}

// Stopped before any location was looked at, as when the app is closed right
// after Settings was saved.
fn cut_short(config: &Settings, cache: &Path) {
    let stop = Arc::new(AtomicBool::new(true));
    index::run(config.clone(), Some(cache.to_owned()), stop, |_| {});
}

#[test]
fn an_early_stop_keeps_what_was_saved() {
    let tmp = Temp::new("early");
    let (here, away) = (tmp.0.join("here"), tmp.0.join("away"));
    let cache = tmp.0.join("cache").join("index.bin");
    for root in [&here, &away, &tmp.0.join("new")] {
        fs::create_dir_all(root.join("inner")).unwrap();
    }
    fs::write(here.join("inner/stays.txt"), b"1").unwrap();
    fs::write(away.join("inner/travels.txt"), b"2").unwrap();
    settle();
    let mut config = settings(&here);
    config.roots.push(away.clone());
    let engine = Engine::start(&config, &cache);
    engine.until(|s| !s.scanning);
    engine.finish();
    let before = kept(&cache);
    assert!(before.contains(&"stays.txt".to_owned()) && before.contains(&"travels.txt".into()));

    fs::rename(&away, tmp.0.join("unplugged")).unwrap();
    config.roots.push(tmp.0.join("new"));
    cut_short(&config, &cache);
    assert_eq!(kept(&cache), before);
    // It was written for the new settings, not left as it was.
    let saved = store::load(&cache, false).unwrap();
    assert_eq!(saved.roots.len(), 3);
}

#[test]
fn a_folder_let_in_again_is_found_after_an_early_stop() {
    let tmp = Temp::new("allowed");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("cache").join("index.bin");
    fs::create_dir_all(root.join("sub/work")).unwrap();
    fs::write(root.join("sub/work/plan.txt"), b"1").unwrap();
    settle();
    let mut config = settings(&root);
    config.excluded = vec![root.join("sub/work")];
    let engine = Engine::start(&config, &cache);
    let s = engine.until(|s| !s.scanning);
    assert!(!has(&s, "plan.txt"));
    engine.finish();
    config.excluded.clear();
    cut_short(&config, &cache);
    let engine = Engine::start(&config, &cache);
    // By the end of the scan, not some time after it.
    let s = engine.until(|s| !s.scanning);
    assert!(has(&s, "plan.txt"));
    engine.finish();
}

#[test]
fn names_an_older_version_only_wrote_down_are_left_out() {
    let tmp = Temp::new("patterns");
    let root = tmp.0.join("root");
    let cache = tmp.0.join("cache").join("index.bin");
    fs::create_dir_all(&root).unwrap();
    let mut dir = Directory::new(Arc::from(root.as_path()));
    for name in ["a.tmp", "b.txt"] {
        fs::write(root.join(name), b"1").unwrap();
        dir.push(name, false, 1, 1);
    }
    let mut config = settings(&root);
    config.excluded = vec!["*.tmp".into(), root.join("gone")];
    store::write_sorted(&cache, &config, |each| each(&dir)).unwrap();
    let mut bytes = fs::read(&cache).unwrap();
    bytes[8..12].copy_from_slice(&7_u32.to_le_bytes());
    fs::write(&cache, bytes).unwrap();
    let saved = store::load(&cache, false).unwrap();
    assert_eq!(saved.excluded, [root.join("gone")]);
    let engine = Engine::start(&config, &cache);
    let first = engine.next();
    assert!(first.restored && has(&first, "b.txt") && !has(&first, "a.tmp"));
    engine.finish();
}

// Names that are not Unicode cannot be shown. A Mac does not allow them.
#[cfg(target_os = "linux")]
#[test]
fn a_name_passed_over_is_counted_once_and_while_it_is_there() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = Temp::new("passed");
    let root = tmp.0.join("root");
    fs::create_dir_all(root.join("sub")).unwrap();
    let odd = root
        .join("sub")
        .join(std::ffi::OsStr::from_bytes(b"odd\xff.txt"));
    fs::write(&odd, b"1").unwrap();
    let engine = Engine::start(&settings(&root), &tmp.0.join("cache/index.bin"));
    assert_eq!(engine.until(|s| !s.scanning).skipped, 1);
    // Each new folder has its parent listed anew.
    for n in 0..3 {
        fs::create_dir(root.join(format!("sub/{n}"))).unwrap();
        let s = engine.until(|s| has(s, &n.to_string()));
        assert_eq!(s.skipped, 1);
    }
    fs::remove_file(&odd).unwrap();
    fs::create_dir(root.join("sub/last")).unwrap();
    assert!(within(&engine, 20, |s| s.skipped == 0));
    engine.finish();
}

// tests/data holds an index as 1.1.0 wrote it, with a change logged after it.
// Its names are folded again as this version folds them, without a look at
// the disk, and the next save writes all of it anew.
#[test]
fn an_index_of_1_1_0_is_read_and_its_names_folded_again() {
    let temp = Temp::new("from110");
    let file = temp.0.join("index.bin");
    let old = include_bytes!("data/index-1.1.0.bin");
    assert_eq!(old[8], 8, "the version of the layout");
    fs::write(&file, old).unwrap();
    let log = include_bytes!("data/index-1.1.0.log");
    fs::write(store::log_path(&file), log).unwrap();
    let mut saved = store::load(&file, false).unwrap();
    let listed = |all: &[Directory]| -> Vec<(PathBuf, String, String, u64)> {
        let mut all: Vec<_> = all
            .iter()
            .flat_map(|d| {
                d.entries.iter().map(|e| {
                    let name = d.name(e).into_owned();
                    (d.path.to_path_buf(), name, d.folded(e).to_owned(), e.size())
                })
            })
            .collect();
        all.sort();
        all
    };
    let before = listed(&saved.listings());
    assert_eq!(before.len(), 18 + 2 + 12 * 5);
    for (_, name, folded, _) in &before {
        assert_eq!(*folded, index::fold(name));
    }
    let found = |data: &Arc<Snapshot>, text: &str| -> Vec<String> {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        let r = query.search(data.clone(), || false).unwrap();
        let name = |i| r.path(i).file_name().unwrap().to_str().unwrap().to_owned();
        let mut names: Vec<String> = (0..r.hits.len()).map(name).collect();
        names.sort();
        names
    };
    let right = |data: &Arc<Snapshot>| {
        for (typed, names) in [
            ("lodz", &["Łódź plan.txt"][..]),
            ("smorrebrod", &["smørrebrød.txt"]),
            ("strasse", &["Straße foto.jpg", "strasse.txt"]),
            ("dorde", &["Đorđe.txt"]),
            ("isi", &["Isparta ısı.txt"]),
            ("encyclopaedia", &["encyclopædia.txt"]),
            ("thordur", &["Þórður.txt"]),
            ("a-b", &["a–b report.txt"]),
            ("don't", &["don’t panic.txt"]),
            (
                "한국",
                &["\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}.txt"],
            ),
            ("ガイド", &["カ\u{3099}イト\u{3099}.txt"]),
            ("resume", &["Résumé.pdf"]),
            ("plain", &["Plain Report.PDF"]),
            // From the log.
            ("ol", &["Øl.txt"]),
            ("faerge", &["Færge.txt"]),
        ] {
            assert_eq!(found(data, typed), names, "{typed}");
        }
    };
    let data = Arc::new(Snapshot::of_runs(saved.runs()));
    right(&data);
    let settings = Settings {
        roots: vec!["/data".into()],
        hidden: false,
        excluded: vec![],
    };
    let stop = AtomicBool::new(false);
    saved.ledger.save(&file, &settings, &data, &stop).unwrap();
    assert_eq!(fs::read(&file).unwrap()[8], 9);
    assert!(!store::log_path(&file).exists());
    let back = store::load(&file, false).unwrap();
    assert_eq!(listed(&back.listings()), before);
    right(&Arc::new(Snapshot::of_runs(back.runs())));
}
