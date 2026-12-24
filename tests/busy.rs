//! Programs that write all the time, as browsers and chat programs do, must
//! not keep the index scanning or at work without end, and once they stop it
//! must hold exactly what the disk does. Windows is tested both with the
//! change journal and without. Each scene runs in a process of its own, and
//! what writes in another, so that the time the index takes can be told.
use biteverything::index::{self, Kind, Settings, Snapshot};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

const MOMENT: Duration = Duration::from_millis(50);

// One scene at a time, as each measures the processor time it takes.
static ALONE: Mutex<()> = Mutex::new(());

struct Temp(PathBuf);
impl Temp {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bit-busy-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("tree")).unwrap();
        Self(index::real(&path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn again(test: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([test, "--exact", "--nocapture"]);
    command
}

// Run a scene on the tree in `tmp`, on Windows with the journal and without.
fn play(scene: &str, tmp: &Path) {
    for bare in ["", "1"] {
        if !cfg!(windows) && bare.is_empty() {
            continue;
        }
        let status = again("scene")
            .env("BIT_SCENE", scene)
            .env("BIT_PLACE", tmp)
            .env("BIT_NO_JOURNAL", bare)
            .status()
            .unwrap();
        assert!(status.success(), "{scene}, without a journal: {bare:?}");
    }
}

// Programs that write to `tree` until this is dropped.
struct Writer(Child, PathBuf);
impl Writer {
    fn start(tmp: &Path, how: &str) -> Self {
        let quiet = tmp.join("quiet");
        let _ = fs::remove_file(&quiet);
        let _ = fs::remove_file(tmp.join("begun"));
        let child = again("writer")
            .env("BIT_WRITER", how)
            .env("BIT_PLACE", tmp)
            .spawn()
            .unwrap();
        let writer = Self(child, quiet);
        until("writing to begin", 20, || tmp.join("begun").exists());
        writer
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        let _ = fs::write(&self.1, "");
        let _ = self.0.wait();
    }
}

#[test]
fn writer() {
    let Ok(how) = std::env::var("BIT_WRITER") else {
        return;
    };
    let tmp = PathBuf::from(std::env::var_os("BIT_PLACE").unwrap());
    let tree = tmp.join("tree");
    let began = Instant::now();
    let over = || tmp.join("quiet").exists() || began.elapsed() > Duration::from_secs(60);
    let write = |who: usize| {
        let (mut i, mut kept) = (who, Instant::now());
        while i % 64 != who || !over() {
            i += if how == "tree" { 2 } else { 1 };
            if how == "tree" {
                // Files that come and go everywhere, as fast as they can, and
                // now and then a file or a folder that stays.
                let folder = tree.join(place(i * 7919));
                let file = folder.join(format!("t{who}.tmp"));
                let _ = fs::write(&file, "1");
                let _ = fs::remove_file(&file);
                if kept.elapsed() > Duration::from_millis(5) {
                    kept = Instant::now();
                    let _ = fs::write(folder.join(format!("kept-{who}-{i}.txt")), "12");
                    let made = folder.join(format!("made-{who}-{i}"));
                    if i % 5 == 0 && fs::create_dir(&made).is_ok() {
                        let _ = fs::write(made.join("inside.txt"), "123");
                    }
                }
            } else {
                // Folders that come and go, which has the whole folder listed
                // again each time, as every change does on a journal that
                // gives no names.
                let made = |i: usize| tree.join(format!("large/made-{i}"));
                let _ = fs::create_dir(made(i));
                if i >= 40 && i % 100 != 0 {
                    let _ = fs::remove_dir(made(i - 40));
                }
                sleep(Duration::from_millis(10));
            }
            if i < 128 {
                fs::write(tmp.join("begun"), "").unwrap();
            }
        }
    };
    if how == "drives" {
        // Something changes at every location, over and over: files saved and
        // written to, some that come and go, and now and then a folder.
        let mut i = 0;
        while !over() {
            for drive in 0..DRIVES {
                let folder = tree.join(format!("{drive}/{}", place(i * 31 % (FOLDERS / 3))));
                let _ = fs::write(folder.join("0.txt"), "1".repeat(i % 90));
                let _ = fs::write(folder.join(format!("new-{i}.txt")), "12");
                let _ = fs::remove_file(folder.join(format!("new-{}.txt", i - i % 7)));
                if i % 10 == drive {
                    let _ = fs::create_dir(folder.join(format!("made-{i}")));
                }
            }
            i += 1;
            fs::write(tmp.join("begun"), "").unwrap();
            sleep(Duration::from_millis(200));
        }
    } else if how == "tree" {
        std::thread::scope(|s| {
            s.spawn(|| write(0));
            s.spawn(|| write(1));
        });
    } else {
        write(0);
    }
}

const FOLDERS: usize = 1500;
const DRIVES: usize = 6;

fn place(i: usize) -> String {
    let i = i % FOLDERS;
    format!("{}/{i}", i / 50)
}

fn until(what: &str, secs: u64, mut done: impl FnMut() -> bool) -> Duration {
    let began = Instant::now();
    while !done() {
        assert!(
            began.elapsed().as_secs() < secs,
            "{what} took over {secs} s"
        );
        sleep(MOMENT);
    }
    began.elapsed()
}

// An index at work, with its latest state and how often it began to scan.
struct Engine {
    stop: Arc<AtomicBool>,
    seen: Arc<(Mutex<Arc<Snapshot>>, AtomicUsize)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    fn start(roots: &[PathBuf], cache: Option<PathBuf>) -> Self {
        let settings = Settings {
            roots: roots.to_vec(),
            hidden: true,
            excluded: vec![],
        };
        let mut first = Snapshot::default();
        first.scanning = true;
        let seen = Arc::new((Mutex::new(Arc::new(first)), AtomicUsize::new(1)));
        let stop = Arc::new(AtomicBool::new(false));
        let (quit, tell) = (stop.clone(), seen.clone());
        let thread = std::thread::spawn(move || {
            index::run(settings, cache, quit, |s| {
                let mut last = tell.0.lock().unwrap();
                if s.scanning && !last.scanning {
                    tell.1.fetch_add(1, Ordering::Relaxed);
                }
                *last = s;
            })
        });
        Self {
            stop,
            seen,
            thread: Some(thread),
        }
    }
    fn now(&self) -> Arc<Snapshot> {
        self.seen.0.lock().unwrap().clone()
    }
    fn settle(&self) -> Duration {
        until("the scan", 25, || !self.now().scanning)
    }
    fn scans(&self) -> usize {
        self.seen.1.load(Ordering::Relaxed)
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Every path beneath the tree, with the size of each file.
type Listing = BTreeMap<PathBuf, Option<u64>>;

fn listing(s: &Snapshot) -> Listing {
    let mut all = Listing::new();
    for dir in &s.listings() {
        for e in &dir.entries {
            let size = (e.kind() != Kind::Folder).then_some(e.size());
            all.insert(dir.path.join(&*dir.name(e)), size);
        }
    }
    all
}

fn disk(at: &Path, all: &mut Listing) {
    for item in fs::read_dir(at).unwrap().flatten() {
        let meta = item.metadata().unwrap();
        all.insert(item.path(), (!meta.is_dir()).then_some(meta.len()));
        if meta.is_dir() {
            disk(&item.path(), all);
        }
    }
}

// How long after things went quiet the index holds what the disk does.
fn agrees(engine: &Engine, roots: &[PathBuf]) -> Duration {
    let mut wanted = Listing::new();
    roots.iter().for_each(|root| disk(root, &mut wanted));
    let began = Instant::now();
    loop {
        let held = listing(&engine.now());
        if held == wanted {
            return began.elapsed();
        }
        if began.elapsed().as_secs() >= 15 {
            let missing: Vec<_> = (wanted.iter())
                .filter(|(p, size)| held.get(*p) != Some(size))
                .map(|(p, size)| (p, size, held.get(p)))
                .collect();
            let extra = held.keys().filter(|p| !wanted.contains_key(*p)).count();
            panic!(
                "{} of {} are not right, as (path, on disk, held) {:?}, and {extra} are too many",
                missing.len(),
                wanted.len(),
                &missing[..missing.len().min(5)]
            );
        }
        sleep(MOMENT * 4);
    }
}

fn spent() -> f64 {
    biteverything::usage().unwrap().1.as_secs_f64()
}

// The share of one processor taken over the next `secs`, in which the index
// must stay settled.
fn share(engine: &Engine, secs: u64) -> f64 {
    let (scans, before) = (engine.scans(), spent());
    sleep(Duration::from_secs(secs));
    let share = (spent() - before) / secs as f64;
    assert!(!engine.now().scanning, "the index is scanning again");
    assert_eq!(engine.scans(), scans, "the index scanned again");
    share
}

#[test]
fn scene() {
    let Ok(scene) = std::env::var("BIT_SCENE") else {
        return;
    };
    let tmp = PathBuf::from(std::env::var_os("BIT_PLACE").unwrap());
    let tree = tmp.join("tree");
    match &*scene {
        "tree" => {
            let writer = Writer::start(&tmp, "tree");
            let engine = Engine::start(std::slice::from_ref(&tree), None);
            let settled = engine.settle();
            let share = share(&engine, 6);
            drop(writer);
            let agreed = agrees(&engine, std::slice::from_ref(&tree));
            assert_eq!(engine.scans(), 1);
            eprintln!(
                "settled after {settled:.1?}, {share:.2} of a processor, right {agreed:.1?} after it went quiet"
            );
            assert!(share < 1.5, "{share:.2} of a processor");
        }
        "stopped" => {
            // Stopped in the middle of all that, the next launch trusts
            // nothing that was not checked.
            let cache = tmp.join(format!("index-{}", std::process::id()));
            for _ in 0..2 {
                let writer = Writer::start(&tmp, "tree");
                let engine = Engine::start(std::slice::from_ref(&tree), Some(cache.clone()));
                engine.settle();
                sleep(Duration::from_millis(700));
                drop(engine);
                drop(writer);
            }
            let engine = Engine::start(std::slice::from_ref(&tree), Some(cache));
            engine.settle();
            let agreed = agrees(&engine, std::slice::from_ref(&tree));
            eprintln!("right {agreed:.1?} after the launch");
        }
        "drives" => {
            let roots: Vec<_> = (0..DRIVES).map(|i| tree.join(i.to_string())).collect();
            roots.iter().for_each(|root| grow(root, FOLDERS / 3));
            // What a scan of all of it takes here, to compare with.
            let before = spent();
            let engine = Engine::start(&roots, None);
            engine.settle();
            let scan = spent() - before;
            let writer = Writer::start(&tmp, "drives");
            let share = share(&engine, 8);
            drop(writer);
            let agreed = agrees(&engine, &roots);
            eprintln!(
                "a scan took {scan:.2} s of a processor, {DRIVES} locations that change {share:.3} of one, right {agreed:.1?} after they went quiet"
            );
            assert!(share < 0.4, "{share:.2} of a processor");
        }
        _ => {
            // Listing it again at every turn takes most of a processor.
            let engine = Engine::start(std::slice::from_ref(&tree), None);
            engine.settle();
            let writer = Writer::start(&tmp, "folder");
            let share = share(&engine, 6);
            // Meanwhile a change in a quiet folder shows at once.
            let quiet = tree
                .join("quiet")
                .join(format!("{}.txt", std::process::id()));
            fs::write(&quiet, "1").unwrap();
            let shown = until("a change in a quiet folder", 5, || {
                let dir = engine.now();
                let dir = dir.find(quiet.parent().unwrap());
                dir.is_some_and(|d| {
                    d.entries()
                        .iter()
                        .any(|e| d.name(e) == quiet.file_name().unwrap().to_str().unwrap())
                })
            });
            drop(writer);
            let agreed = agrees(&engine, std::slice::from_ref(&tree));
            eprintln!(
                "{share:.2} of a processor, a change elsewhere shown after {shown:.1?}, right {agreed:.1?} after it went quiet"
            );
            assert!(share < 0.4, "{share:.2} of a processor");
        }
    }
}

fn grow(tree: &Path, folders: usize) {
    for i in 0..folders {
        let folder = tree.join(place(i));
        fs::create_dir_all(&folder).unwrap();
        for file in 0..4 {
            fs::write(folder.join(format!("{file}.txt")), "1").unwrap();
        }
    }
}

#[test]
fn constant_writing_everywhere_does_not_keep_the_index_scanning() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = Temp::new("tree");
    grow(&tmp.0.join("tree"), FOLDERS);
    play("tree", &tmp.0);
}

#[test]
fn a_stop_while_changes_are_lost_leaves_nothing_wrong() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = Temp::new("stop");
    grow(&tmp.0.join("tree"), FOLDERS);
    play("stopped", &tmp.0);
}

#[test]
fn a_large_folder_that_always_changes_costs_little() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = Temp::new("folder");
    let tree = tmp.0.join("tree");
    fs::create_dir(tree.join("large")).unwrap();
    fs::create_dir(tree.join("quiet")).unwrap();
    for file in 0..12_000 {
        fs::write(tree.join(format!("large/{file}.txt")), "1").unwrap();
    }
    play("folder", &tmp.0);
}

#[test]
fn many_locations_that_always_change_cost_little() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = Temp::new("drives");
    play("drives", &tmp.0);
    // The same on a drive for each, where the system lets a person mount
    // some out of sight of everyone else.
    let apart = || {
        let mut command = Command::new("unshare");
        command.args(["--mount", "--map-root-user"]);
        command
    };
    let able = apart().arg("true").output();
    if !cfg!(target_os = "linux") || !able.is_ok_and(|o| o.status.success()) {
        return;
    }
    let tree = tmp.0.join("tree");
    let mount = "for i in \"$0\"/*; do mount -t tmpfs none \"$i\" || exit 1; done; exec \"$@\"";
    let status = apart()
        .args(["sh", "-c", mount])
        .arg(&tree)
        .arg(std::env::current_exe().unwrap())
        .args(["scene", "--exact", "--nocapture"])
        .env("BIT_SCENE", "drives")
        .env("BIT_PLACE", &tmp.0)
        .status();
    assert!(status.unwrap().success(), "on a drive for each");
}

// How often Windows logs a file as closed before its folder lists the size it
// was closed with, and for how long. Run by hand.
#[cfg(windows)]
#[test]
#[ignore = "a measurement"]
fn how_far_a_listing_lags_behind_the_journal() {
    use biteverything::ntfs::Volume;
    const WHOLE: u32 = 0x8000_0102; // Made, written to and closed.
    let tmp = Temp::new("lag");
    let tree = tmp.0.join("tree");
    grow(&tree, FOLDERS);
    let folder = tree.join("watched");
    fs::create_dir(&folder).unwrap();
    let mut volume = Volume::open(&tree).unwrap();
    let (id, mut from) = volume.journal().unwrap();
    // The number the folder is known by is the parent most records name.
    for i in 0..100 {
        fs::write(folder.join(format!("first-{i}")), "12").unwrap();
    }
    let mut parents = BTreeMap::new();
    while let Ok((next, true)) = volume.changes(id, from, |c| {
        *parents.entry(c.parent).or_insert(0) += 1;
    }) {
        from = next;
    }
    let parent = *parents.iter().max_by_key(|(_, n)| **n).unwrap().0;
    let writer = Writer::start(&tmp.0, "tree");
    let (began, mut tries) = (Instant::now(), 0);
    let mut late: Vec<(Duration, &str)> = vec![];
    while began.elapsed() < Duration::from_secs(40) {
        tries += 1;
        let file = folder.join(format!("{tries}.txt"));
        let made = file.clone();
        let write = std::thread::spawn(move || fs::write(made, "12").unwrap());
        let (asked, mut closed) = (Instant::now(), false);
        while !closed {
            assert!(asked.elapsed().as_secs() < 20, "no record of it");
            let (next, _) = volume
                .changes(id, from, |c| {
                    closed |= c.parent == parent && c.reason & WHOLE == WHOLE;
                })
                .unwrap();
            from = next;
        }
        let told = Instant::now();
        let mut wrong = "";
        loop {
            let listed = (fs::read_dir(&folder).unwrap().flatten())
                .find(|e| e.path() == file)
                .map(|e| e.metadata().unwrap().len());
            match listed {
                Some(2) => break,
                Some(_) if wrong.is_empty() => wrong = "size",
                None if wrong.is_empty() => wrong = "missing",
                _ => {}
            }
        }
        if !wrong.is_empty() {
            late.push((told.elapsed(), wrong));
        }
        write.join().unwrap();
        fs::remove_file(&file).unwrap();
        // Its own record is not the next one's.
        from = volume.journal().unwrap().1;
    }
    drop(writer);
    late.sort();
    eprintln!(
        "{tries} files, {} listed late, the longest {:?}",
        late.len(),
        &late[late.len().saturating_sub(5)..]
    );
}
