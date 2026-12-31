//! Locations that come and go, and many that change at once. Reads are
//! counted here, so that how much work was done does not depend on how fast
//! the machine is.
use super::*;

// Folders beneath a name like this keep times nobody can rely on, as on exFAT.
const UNDATED: &str = "bit-undated-";
pub fn undated(path: &Path) -> bool {
    path.to_string_lossy().contains(UNDATED)
}

// Those beneath a name like this have no change journal, as on exFAT or a share.
pub fn bare(path: &Path) -> bool {
    path.to_string_lossy().contains("bit-bare-")
}

// How often each folder was looked at and listed, in the tests that ask.
type Counts = BTreeMap<PathBuf, (usize, usize)>;
static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);

fn count(path: &Path, add: impl Fn(&mut (usize, usize))) {
    if let Some(all) = COUNTS.lock().unwrap().as_mut() {
        add(all.entry(path.to_owned()).or_default());
    }
}
pub fn looked(path: &Path) {
    count(path, |c| c.0 += 1);
}
pub fn listed(path: &Path) {
    count(path, |c| c.1 += 1);
}

// A location reported to have moved while this file stands beside it, once.
pub fn late(roots: &[PathBuf]) -> Option<PathBuf> {
    let told = |root: &&PathBuf| fs::remove_file(root.with_file_name("late")).is_ok();
    roots.iter().find(told).cloned()
}

// Folders looked at and listed beneath `at` since this was last asked.
fn counted(at: &Path) -> (usize, usize) {
    let mut all = COUNTS.lock().unwrap();
    let mut sum = (0, 0);
    all.get_or_insert_default().retain(|path, c| {
        let here = path.starts_with(at);
        if here {
            sum = (sum.0 + c.0, sum.1 + c.1);
        }
        !here
    });
    sum
}

// While this is held, no folder beneath the path answers, and how many did not.
static MISSED: Mutex<Option<(PathBuf, usize)>> = Mutex::new(None);
pub fn missed(path: &Path) -> bool {
    let mut missed = MISSED.lock().unwrap_or_else(|e| e.into_inner());
    let here = (missed.as_mut()).filter(|(top, _)| path != top && path.starts_with(top));
    here.map(|(_, count)| *count += 1).is_some()
}
struct Missed;
impl Missed {
    fn new(top: &Path) -> Self {
        *MISSED.lock().unwrap() = Some((top.to_owned(), 0));
        Self
    }
    fn count(&self) -> usize {
        MISSED.lock().unwrap().as_ref().map_or(0, |m| m.1)
    }
}
impl Drop for Missed {
    fn drop(&mut self) {
        *MISSED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

// Reading a folder of this name on a drive that is ejected takes for as long
// as this file stands beside the drive.
pub fn stuck(path: &Path) {
    if path.ends_with("drive/stuck") && path.to_string_lossy().contains(eject::MADE) {
        let until = path.parent().unwrap().with_file_name("wait");
        while until.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Temp(PathBuf);
impl Temp {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{tag}{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(real(&path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// A location of `folders` folders with a file in each, and one on top.
fn grow(at: &Path, folders: usize) {
    for i in 0..folders {
        let folder = at.join(format!("{}/{i}", i / 50));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("file.txt"), "1").unwrap();
    }
}

// Index `roots` while `scene` runs, which can look at the latest state.
fn indexed(roots: &[PathBuf], scene: impl FnOnce(&dyn Fn() -> Arc<Snapshot>)) {
    launched(roots, None, scene);
}

// The same with a saved index.
fn launched(
    roots: &[PathBuf],
    cache: Option<PathBuf>,
    scene: impl FnOnce(&dyn Fn() -> Arc<Snapshot>),
) {
    // The share of watches is one for the whole program, and so are the counts.
    #[cfg(unix)]
    let _alone = watch::ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let last = Mutex::new(Arc::new(Snapshot {
        scanning: true,
        ..Snapshot::default()
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let settings = Settings {
        roots: roots.to_vec(),
        hidden: true,
        excluded: vec![],
    };
    struct End(Arc<AtomicBool>);
    impl Drop for End {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    std::thread::scope(|threads| {
        let _end = End(stop.clone());
        threads.spawn(|| run(settings, cache, stop.clone(), |s| *last.lock().unwrap() = s));
        scene(&|| last.lock().unwrap().clone());
    });
}

fn until(what: &str, done: impl Fn() -> bool) -> Duration {
    within(90, what, done)
}

fn within(most: u64, what: &str, done: impl Fn() -> bool) -> Duration {
    let began = Instant::now();
    while !done() {
        assert!(
            began.elapsed().as_secs() < most,
            "{what} took over {most} s"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    began.elapsed()
}

// Windows moves no folder while something in it is open.
fn shift(from: &Path, to: &Path) {
    let began = Instant::now();
    while let Err(e) = fs::rename(from, to) {
        assert!(began.elapsed().as_secs() < 90, "{e}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

// Wait for the last news of what was made before the scan.
fn quiet(at: &Path) {
    counted(at);
    until("the news", || {
        std::thread::sleep(Duration::from_secs(1));
        counted(at) == (0, 0)
    });
}

type Listing = BTreeMap<PathBuf, Option<u64>>;

fn held(s: &Snapshot, at: &Path) -> Listing {
    let mut all = Listing::new();
    for dir in s.listings().iter().filter(|d| d.path.starts_with(at)) {
        for e in &dir.entries {
            let size = (e.kind() != Kind::Folder).then_some(e.size());
            all.insert(dir.path.join(&*dir.name(e)), size);
        }
    }
    all
}

fn disk(at: &Path) -> Listing {
    let mut all = Listing::new();
    for item in fs::read_dir(at).unwrap().flatten() {
        let meta = item.metadata().unwrap();
        all.insert(item.path(), (!meta.is_dir()).then_some(meta.len()));
        if meta.is_dir() {
            all.extend(disk(&item.path()));
        }
    }
    all
}

// How many folders there are at and beneath `at`.
fn folders(at: &Path) -> usize {
    disk(at).values().filter(|size| size.is_none()).count() + 1
}

// A drive that comes back again and again, changed each time while it was
// away, beside a location that stays.
fn comes_and_goes(tag: &str) {
    const TURNS: usize = 12;
    let tmp = Temp::new(tag);
    let [drive, away, still] = ["drive", "away", "still"].map(|name| tmp.0.join(name));
    grow(&drive, 1500);
    grow(&still, 200);
    let folders = folders(&drive);
    indexed(&[drive.clone(), still.clone()], |now| {
        until("the scan", || !now().scanning);
        quiet(&tmp.0);
        let began = Instant::now();
        for turn in 0..TURNS {
            shift(&drive, &away);
            until("its going", || now().find(&drive).is_none());
            // Every kind of change, each time in other folders.
            let folder = |i: usize| away.join(format!("{}/{i}", i / 50));
            fs::write(folder(turn).join("made.txt"), "12").unwrap();
            fs::remove_dir_all(folder(100 + turn)).unwrap();
            fs::write(folder(200 + turn).join("file.txt"), "now longer").unwrap();
            fs::create_dir_all(folder(300 + turn).join("new/deep")).unwrap();
            fs::write(folder(300 + turn).join("new/deep/a.txt"), "123").unwrap();
            shift(&away, &drive);
            until("its return", || {
                now().find(&drive).is_some() && !now().scanning
            });
        }
        let flapped = began.elapsed();
        until("the last comparison", || {
            held(&now(), &drive) == disk(&drive)
        });
        let settled = began.elapsed() - flapped;
        let ((looks, lists), (others, _)) = (counted(&drive), counted(&still));
        eprintln!(
            "{tag}: {TURNS} returns of {folders} folders in {flapped:.1?}, {looks} looks and {lists} \
             listings, right {settled:.1?} after the last"
        );
        // One comparison at the first return, one when it stays, and in
        // between no more than the least rest allows. Each looks at every
        // folder and may read every one again after.
        let most = 2. + began.elapsed().as_secs_f64() / RECHECK.as_secs_f64();
        let took = looks as f64 / (2 * folders) as f64;
        assert!(took <= most, "{took:.1} comparisons, {most:.1} at most");
        assert_eq!(others, 0, "a location that stayed was compared as well");
        assert_eq!(held(&now(), &still), disk(&still));
        assert!(!now().scanning);
    });
}

#[test]
fn a_drive_that_comes_and_goes_is_not_compared_each_time() {
    comes_and_goes("bit-back-");
}

#[test]
fn nor_is_one_that_does_not_date_its_folders() {
    comes_and_goes("bit-undated-back-");
}

// A drive that is slow and never stays for all of it to be compared.
#[test]
fn a_drive_that_never_stays_long_is_compared_in_the_end() {
    const FOLDERS: usize = 200;
    let tmp = Temp::new("bit-slow-bit-bare-bit-undated-short-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    grow(&drive, FOLDERS);
    let right = |now: &dyn Fn() -> Arc<Snapshot>| held(&now(), &drive) == disk(&drive);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        let leave = || {
            shift(&drive, &away);
            until("its going", || now().find(&drive).is_none());
        };
        // Comparing it rests from the first return on.
        leave();
        fs::write(away.join("0/0/first.txt"), "1").unwrap();
        shift(&away, &drive);
        until("the first return", || !now().scanning && right(now));
        leave();
        for i in 0..FOLDERS {
            fs::write(away.join(format!("{}/{i}/made.txt", i / 50)), "1").unwrap();
        }
        // Each time it is gone after about a third of its folders.
        let mut stays = 0;
        loop {
            stays += 1;
            // Were it to start over each time, it would never end.
            assert!(stays <= 10, "not compared in {stays} stays");
            counted(&drive);
            shift(&away, &drive);
            let looks = std::cell::Cell::new(0);
            until("some of the comparison", || {
                looks.set(looks.get() + counted(&drive).0);
                looks.get() >= FOLDERS / 3
            });
            if right(now) {
                break;
            }
            leave();
        }
        eprintln!("compared in {stays} stays");
    });
}

// Two folders of such a drive, each a location, take turns.
#[test]
fn every_location_on_a_drive_that_never_stays_long_has_its_turn() {
    const FOLDERS: usize = 100;
    let tmp = Temp::new("bit-slow-bit-undated-turns-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    let roots = ["a", "b"].map(|name| drive.join(name));
    roots.iter().for_each(|root| grow(root, FOLDERS));
    indexed(&roots, |now| {
        let right = || (roots.iter()).all(|root| held(&now(), root) == disk(root));
        until("the scan", || !now().scanning);
        let leave = || {
            shift(&drive, &away);
            until("its going", || {
                roots.iter().all(|root| now().find(root).is_none())
            });
        };
        leave();
        shift(&away, &drive);
        until("the first return", || !now().scanning && right());
        leave();
        for i in 0..FOLDERS * 2 {
            let root = away.join(["a", "b"][i % 2]);
            fs::write(root.join(format!("{}/{}/made.txt", i / 100, i / 2)), "1").unwrap();
        }
        // Each time it is gone after about half of one location. With a journal
        // the stays before the next comparison is due go to what that names.
        let (began, mut stays) = (Instant::now(), 0);
        loop {
            stays += 1;
            let took = began.elapsed();
            assert!(
                stays <= 10 || took < RECHECK * 6,
                "not compared in {stays} stays, {took:.1?}"
            );
            counted(&drive);
            shift(&away, &drive);
            let looks = std::cell::Cell::new(0);
            until("some of the comparison", || {
                looks.set(looks.get() + counted(&drive).0);
                looks.get() >= FOLDERS / 2
            });
            if right() {
                break;
            }
            leave();
        }
        eprintln!("compared in {stays} stays, {:.1?}", began.elapsed());
    });
}

// Folders that do not answer when they change, nor when they are tried again.
#[test]
fn a_folder_that_answers_late_is_right_in_the_end() {
    let tmp = Temp::new("bit-silent-");
    let drive = tmp.0.join("drive");
    grow(&drive, 60);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        quiet(&tmp.0);
        // Listed so soon after a change that no time vouches for them.
        let folders = ["0/7", "0/9"].map(|name| drive.join(name));
        for folder in &folders {
            fs::write(folder.join("before.txt"), "1").unwrap();
        }
        until("a change", || held(&now(), &drive) == disk(&drive));
        let missed = Missed::new(&drive.join("0"));
        for folder in &folders {
            fs::create_dir(folder.join("new")).unwrap();
        }
        // Two looks at each folder each time.
        until("the second try", || missed.count() >= 8);
        std::thread::sleep(Duration::from_millis(200));
        drop(missed);
        // The next change there finds what came before it as well.
        fs::write(folders[1].join("after.txt"), "1").unwrap();
        let took = until("the next change", || {
            held(&now(), &folders[1]) == disk(&folders[1])
        });
        assert!(took < Duration::from_secs(7), "only after {took:.1?}");
        // And without one it is found when it is tried once more.
        until("the third try", || held(&now(), &drive) == disk(&drive));
        until("the count", || now().skipped == 0);
    });
}

// A location moved and put back at once has lost its watches, also for the
// folder a change waits in.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_that_changes_as_its_location_is_back_at_once_is_followed() {
    let tmp = Temp::new("bit-followed-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    grow(&drive, 200);
    let file = drive.join("1/60/file.txt");
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        quiet(&tmp.0);
        for text in ["longer", "longer still"] {
            fs::write(&file, text).unwrap();
            shift(&drive, &away);
            shift(&away, &drive);
            quiet(&tmp.0);
            fs::write(&file, text.repeat(2)).unwrap();
            until("the second change", || held(&now(), &drive) == disk(&drive));
        }
    });
}

// Looks at the folders of a drive fail for a moment while it is compared, and
// it is there again before anybody asks.
fn drops_out(tag: &str) {
    let tmp = Temp::new(tag);
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    grow(&drive, 1000);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        shift(&drive, &away);
        until("its going", || now().find(&drive).is_none());
        // What was really deleted is not kept for that.
        fs::remove_dir_all(away.join("19")).unwrap();
        let before = held(&now(), &drive).len();
        assert_eq!(before, 0);
        let missed = Missed::new(&drive);
        counted(&drive);
        shift(&away, &drive);
        until("the failures", || {
            missed.count() >= 100 || counted(&drive).0 >= 1000
        });
        let failed = missed.count();
        drop(missed);
        assert!(failed >= 100, "only {failed} looks failed");
        until("the last comparison", || {
            now().find(&drive).is_some() && !now().scanning
        });
        let named = |all: Listing| all.into_keys().collect::<std::collections::BTreeSet<_>>();
        let (then, there) = (now(), named(disk(&drive)));
        let all = named(held(&then, &drive));
        assert!(all.is_superset(&there), "lost {:?}", &there - &all);
        // Windows may tell late that the drive moved. It is then compared once
        // more in the background, and only till then is what was deleted held.
        if then.checking.is_empty() {
            assert_eq!(all, there);
        }
        let same = || named(held(&now(), &drive)) == there;
        within(300, "what was deleted", same);
        until("the second look", || now().skipped == 0);
        assert_eq!(held(&now(), &drive), disk(&drive));
    });
}

#[test]
fn a_drive_that_drops_out_for_a_moment_loses_no_folder() {
    drops_out("bit-slow-blip-");
}

#[test]
fn nor_does_one_that_does_not_date_its_folders() {
    drops_out("bit-slow-bit-undated-blip-");
}

// A drive that goes in the middle of being compared takes folders with it
// that are not deleted.
#[test]
fn a_drive_that_goes_while_it_is_read_is_kept_whole() {
    let tmp = Temp::new("bit-slow-bit-undated-cut-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    // Read in several goes.
    let all = system::cores() * 128 * 3;
    grow(&drive, all);
    let wanted = folders(&drive);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        shift(&drive, &away);
        until("its going", || now().find(&drive).is_none());
        let before = now().scanning;
        counted(&drive);
        shift(&away, &drive);
        let mut looks = 0;
        while looks < all / 2 {
            std::thread::sleep(Duration::from_millis(1));
            looks += counted(&drive).0;
        }
        shift(&drive, &away);
        until("its going again", || now().find(&drive).is_none());
        let mut aside = 0;
        now().each_dormant(|_| aside += 1);
        assert!(!before && looks < wanted, "gone too late, after {looks}");
        assert_eq!(aside, wanted, "folders were lost with the drive");
        shift(&away, &drive);
        until("the last comparison", || {
            !now().scanning && held(&now(), &drive) == disk(&drive)
        });
    });
}

// Programs change files on each of several drives all the time, and one
// location stays as it is.
#[test]
fn a_location_that_does_not_change_is_not_read_beside_busy_ones() {
    let tmp = Temp::new("bit-many-");
    let roots: Vec<_> = (0..6).map(|i| tmp.0.join(i.to_string())).collect();
    roots.iter().for_each(|root| grow(root, 200));
    indexed(&roots, |now| {
        until("the scan", || !now().scanning);
        quiet(&tmp.0);
        let mut written = 0;
        for turn in 0..60 {
            for root in &roots[1..] {
                // A few folders each, as programs do.
                let folder = root.join(format!("0/{}", turn % 3));
                fs::write(folder.join(format!("{}.txt", turn % 10)), "1".repeat(turn)).unwrap();
                written += 1;
            }
            assert!(!now().scanning, "scanning again");
            std::thread::sleep(Duration::from_millis(30));
        }
        until("the last change", || {
            roots.iter().all(|root| held(&now(), root) == disk(root))
        });
        let still = counted(&roots[0]);
        let (_, lists) = counted(&tmp.0);
        eprintln!("{written} files written, {lists} listings, {still:?} of the quiet location");
        assert_eq!(still, (0, 0));
        assert!(
            lists <= written * 2,
            "{lists} listings for {written} changes"
        );
    });
}

// With a journal, which these tests write themselves.
#[cfg(unix)]
mod journal {
    use super::*;
    use crate::ntfs::made::{JOURNAL, Journal, record};

    // There is one journal for the whole program, so these tests take turns.
    static TURN: Mutex<()> = Mutex::new(());

    // The journal of `drive` until this is dropped.
    struct Kept(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl Kept {
        fn new(drive: &Path) -> Self {
            let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
            *JOURNAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Journal {
                root: drive.to_owned(),
                id: 7,
                first: 0,
                records: vec![],
            });
            Self(turn)
        }
    }
    impl Drop for Kept {
        fn drop(&mut self) {
            *JOURNAL.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    fn proven(s: &Snapshot) -> bool {
        !s.scanning && !s.cursors.is_empty()
    }

    // Changes on the drive while it is away, each in the journal.
    fn change(away: &Path, turn: usize) {
        let folder = |i: usize| away.join(format!("{}/{i}", i / 50));
        fs::write(folder(turn).join("made.txt"), "12").unwrap();
        fs::remove_file(folder(100 + turn).join("file.txt")).unwrap();
        fs::create_dir_all(folder(200 + turn).join("new/deep")).unwrap();
        fs::write(folder(200 + turn).join("new/deep/a.txt"), "123").unwrap();
        for i in [turn, 100 + turn, 200 + turn] {
            record(&folder(i));
        }
    }

    #[test]
    fn a_drive_that_is_back_goes_on_in_its_journal() {
        const TURNS: usize = 12;
        let tmp = Temp::new("bit-undated-journal-");
        let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
        grow(&drive, 1000);
        let _kept = Kept::new(&drive);
        let folders = folders(&drive);
        // What was just made has no time to go by yet, and is read again.
        std::thread::sleep(Duration::from_secs(3));
        indexed(std::slice::from_ref(&drive), |now| {
            until("the scan", || proven(&now()));
            counted(&drive);
            let (began, mut most) = (Instant::now(), Duration::ZERO);
            for turn in 0..TURNS {
                shift(&drive, &away);
                until("its going", || now().find(&drive).is_none());
                change(&away, turn);
                shift(&away, &drive);
                let wanted = disk(&drive);
                let took = until("its changes", || {
                    assert!(!now().scanning, "every folder is compared as in a scan");
                    held(&now(), &drive) == wanted
                });
                most = most.max(took);
            }
            // The comparison that follows the first return, and what the least
            // rest allows after it, beside the folders that changed.
            let (_, lists) = counted(&drive);
            let allowed = 2. + began.elapsed().as_secs_f64() / RECHECK.as_secs_f64();
            let took = lists as f64 / folders as f64;
            assert!(
                took <= allowed,
                "{took:.1} comparisons, {allowed:.1} at most"
            );
            // Another system writes no journal. Its changes are found as well.
            shift(&drive, &away);
            until("its going", || now().find(&drive).is_none());
            fs::write(away.join("3/160/other.txt"), "1").unwrap();
            shift(&away, &drive);
            let found = until("a change no journal has", || {
                held(&now(), &drive) == disk(&drive)
            });
            eprintln!(
                "{TURNS} returns, {took:.1} times all folders listed, right after {most:.1?} at most, unheard of after {found:.1?}"
            );
        });
    }

    // Two locations on one volume, as two folders of a drive are.
    #[test]
    fn what_stayed_is_not_read_again_for_what_is_back() {
        let tmp = Temp::new("bit-beside-");
        let [drive, away, still] = ["drive", "away", "still"].map(|name| tmp.0.join(name));
        // Made just before the scan, so no time vouches for them yet.
        grow(&drive, 300);
        grow(&still, 200);
        let _kept = Kept::new(&tmp.0);
        indexed(&[drive.clone(), still.clone()], |now| {
            until("the scan", || proven(&now()));
            quiet(&tmp.0);
            for turn in 0..3 {
                shift(&drive, &away);
                until("its going", || now().find(&drive).is_none());
                change(&away, turn);
                shift(&away, &drive);
                until("its changes", || held(&now(), &drive) == disk(&drive));
                until("its end", || proven(&now()));
            }
            assert_eq!(counted(&still), (0, 0), "a location that stayed was read");
        });
    }

    // Which moves no folder's time either.
    #[test]
    fn a_file_another_system_rewrote_in_place_is_read_again() {
        let tmp = Temp::new("bit-rewritten-");
        let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
        grow(&drive, 200);
        let _kept = Kept::new(&drive);
        std::thread::sleep(Duration::from_secs(3));
        indexed(std::slice::from_ref(&drive), |now| {
            until("the scan", || proven(&now()));
            // Also when it has just been compared, and so rests.
            for text in ["now longer", "and once more longer"] {
                shift(&drive, &away);
                until("its going", || now().find(&drive).is_none());
                fs::write(away.join("1/60/file.txt"), text).unwrap();
                shift(&away, &drive);
                until("the rewritten file", || {
                    assert!(!now().scanning, "every folder is compared as in a scan");
                    held(&now(), &drive) == disk(&drive)
                });
                // The position in the journal stood all the while.
                assert!(proven(&now()));
            }
        });
    }

    // The app can be closed at any moment, and the next launch goes on from
    // the position that was saved.
    #[test]
    fn no_position_is_given_out_before_the_drive_was_compared() {
        let tmp = Temp::new("bit-slow-position-");
        let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
        grow(&drive, 100);
        let _kept = Kept::new(&drive);
        std::thread::sleep(Duration::from_secs(3));
        indexed(std::slice::from_ref(&drive), |now| {
            until("the scan", || proven(&now()));
            for turn in 0..2 {
                shift(&drive, &away);
                until("its going", || now().find(&drive).is_none());
                // By another system, which writes no journal.
                for i in 0..100 {
                    let made = format!("{}/{i}/made{turn}.txt", i / 50);
                    fs::write(away.join(made), "1").unwrap();
                }
                shift(&away, &drive);
                let wanted = disk(&drive);
                until("its position", || {
                    let now = now();
                    let given = now.find(&drive).is_some() && proven(&now);
                    assert!(!given || held(&now, &drive) == wanted, "given too soon");
                    given
                });
            }
        });
    }

    #[test]
    fn a_journal_in_doubt_is_not_gone_on_in() {
        let tmp = Temp::new("bit-doubt-");
        let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
        grow(&drive, 200);
        let wanted = folders(&drive);
        let _kept = Kept::new(&drive);
        let doubts: [fn(&mut Journal); 3] = [
            // Made anew.
            |j| (j.id, j.records) = (8, vec![0; 90]),
            // Set back to an earlier state.
            |j| j.records.clear(),
            // What came next is no longer held.
            |j| {
                j.records.resize(j.records.len() + 9, 0);
                j.first = j.records.len() as i64;
            },
        ];
        for doubt in doubts {
            indexed(std::slice::from_ref(&drive), |now| {
                for i in 0..5 {
                    record(&drive.join(format!("0/{i}")));
                }
                until("the scan", || proven(&now()));
                shift(&drive, &away);
                until("its going", || now().find(&drive).is_none());
                fs::write(away.join("1/60/file.txt"), "changed and longer").unwrap();
                fs::write(away.join("1/60").join("made.txt"), "1").unwrap();
                counted(&drive);
                doubt(JOURNAL.lock().unwrap().as_mut().unwrap());
                shift(&away, &drive);
                until("its changes", || held(&now(), &drive) == disk(&drive));
                // The change can show before the last folder has its turn.
                let looks = std::cell::Cell::new(0);
                until("a look at every folder", || {
                    looks.set(looks.get() + counted(&drive).0);
                    looks.get() >= wanted
                });
                // And from there on by the journal there is now.
                until("its end", || proven(&now()));
                fs::write(drive.join("1/61/made.txt"), "1").unwrap();
                record(&drive.join("1/61"));
                until("a change", || held(&now(), &drive) == disk(&drive));
                fs::remove_file(drive.join("1/61/made.txt")).unwrap();
                record(&drive.join("1/61"));
            });
        }
    }

    // The journal is left alone while someone ejects the drive, and taken up
    // where it was if that comes to nothing.
    #[test]
    fn an_eject_that_is_refused_goes_on_in_the_journal() {
        use eject::{News, tell};
        let tmp = Temp::new("bit-undated-bit-eject-journal-");
        let drive = tmp.0.join("drive");
        grow(&drive, 1000);
        let _kept = Kept::new(&drive);
        std::thread::sleep(Duration::from_secs(3));
        indexed(std::slice::from_ref(&drive), |now| {
            until("the scan", || proven(&now()));
            let took = tell(&drive, News::Removal);
            assert!(
                took < Duration::from_secs(2),
                "it was let go after {took:?}"
            );
            until("its going", || now().find(&drive).is_none());
            assert!(
                !now().cursors.is_empty(),
                "the place in the journal is lost"
            );
            change(&drive, 0);
            tell(&drive, News::Refused);
            until("what it missed", || {
                assert!(!now().scanning, "every folder is compared as in a scan");
                held(&now(), &drive) == disk(&drive)
            });
            fs::write(drive.join("1/61/made.txt"), "1").unwrap();
            record(&drive.join("1/61"));
            until("a change", || held(&now(), &drive) == disk(&drive));
        });
    }

    // Plugged in some time after the launch.
    #[test]
    fn a_drive_away_at_the_launch_goes_on_as_well() {
        let tmp = Temp::new("bit-later-");
        let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
        let cache = tmp.0.join("index.bin");
        grow(&drive, 1000);
        let _kept = Kept::new(&drive);
        let roots = std::slice::from_ref(&drive);
        launched(roots, Some(cache.clone()), |now| {
            until("the scan", || proven(&now()));
        });
        shift(&drive, &away);
        change(&away, 0);
        launched(roots, Some(cache), |now| {
            until("the launch", || !now().scanning);
            assert!(now().find(&drive).is_none());
            shift(&away, &drive);
            until("its changes", || {
                assert!(!now().scanning, "every folder is compared as in a scan");
                held(&now(), &drive) == disk(&drive)
            });
            until("its journal", || proven(&now()));
            // What comes next is told by the journal.
            fs::write(drive.join("1/61/made.txt"), "1").unwrap();
            record(&drive.join("1/61"));
            until("a change", || held(&now(), &drive) == disk(&drive));
        });
    }
}

// A Mac can report that a location moved after it is back, and after the app
// was started.
#[test]
fn a_late_word_of_a_move_hides_nothing() {
    let tmp = Temp::new("bit-late-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    grow(&drive, 300);
    let cache = tmp.0.join("cache").join("index.bin");
    let all = disk(&drive).len();
    launched(std::slice::from_ref(&drive), Some(cache.clone()), |now| {
        until("the scan", || !now().scanning);
        until("the save", || cache.exists());
    });
    for running in [false, true] {
        let tell = || {
            shift(&drive, &away);
            fs::write(away.join(format!("0/7/while {running}.txt")), "1").unwrap();
            shift(&away, &drive);
            fs::write(tmp.0.join("late"), "").unwrap();
        };
        if !running {
            tell();
        }
        launched(std::slice::from_ref(&drive), Some(cache.clone()), |now| {
            if running {
                until("the launch", || !now().scanning);
                quiet(&tmp.0);
                tell();
            }
            until("what came", || {
                let shown = held(&now(), &drive);
                assert!(shown.is_empty() || shown.len() >= all);
                assert!(!shown.is_empty() || now().scanning);
                shown == disk(&drive)
            });
            assert!(!tmp.0.join("late").exists());
        });
    }
}

// What this process has open at or beneath `at`.
#[cfg(target_os = "linux")]
fn open(at: &Path) -> Vec<PathBuf> {
    let all = fs::read_dir("/proc/self/fd").unwrap().flatten();
    let all = all.filter_map(|fd| fs::read_link(fd.path()).ok());
    all.filter(|path| path.starts_with(at)).collect()
}

// Move a folder that nothing here has open. A virus scanner may, for a moment.
fn moved(from: &Path, to: &Path) {
    let began = Instant::now();
    while let Err(e) = fs::rename(from, to) {
        assert!(
            began.elapsed().as_secs() < 5,
            "something is open there: {e}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

// A drive someone ejects while it is followed: by its journal, where the
// system has one, or else by watching it.
fn ejected(tag: &str) {
    use eject::{News, tell};
    let tmp = Temp::new(tag);
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    // The drive a test tells about is the location itself.
    grow(&drive, 300);
    indexed(std::slice::from_ref(&drive), |now| {
        let exact = || !now().scanning && held(&now(), &drive) == disk(&drive);
        until("the scan", exact);
        // Another program has something open there, so it stays.
        for turn in 0..2 {
            let took = tell(&drive, News::Removal);
            assert!(
                took < Duration::from_secs(2),
                "it was let go after {took:?}"
            );
            #[cfg(target_os = "linux")]
            assert_eq!(open(&drive), [] as [PathBuf; 0], "still open");
            until("its going", || now().find(&drive).is_none());
            assert!(
                now().parked.iter().any(|v| !v.is_empty()),
                "it is forgotten"
            );
            // Windows moves no folder while anything in it is open, a watch
            // among them. Nor is it opened while it is not known how it went.
            moved(&drive, &away);
            fs::write(away.join(format!("0/{turn}/meanwhile.txt")), "12").unwrap();
            fs::remove_dir_all(away.join(format!("1/{}", 60 + turn))).unwrap();
            std::thread::sleep(LOOK * 2);
            moved(&away, &drive);
            std::thread::sleep(LOOK * 2);
            assert!(now().find(&drive).is_none(), "it was opened too early");
            tell(&drive, News::Refused);
            until("its return", || now().find(&drive).is_some());
            until("what it missed", exact);
            // It is followed again.
            fs::write(drive.join(format!("2/{}/after.txt", 100 + turn)), "1").unwrap();
            until("a later change", exact);
        }
        // Nothing is open any more, and it goes.
        tell(&drive, News::Removal);
        shift(&drive, &away);
        tell(&drive, News::Gone);
        until("its going", || now().find(&drive).is_none());
        fs::write(away.join("0/5/elsewhere.txt"), "123").unwrap();
        shift(&away, &drive);
        until("its return", || now().find(&drive).is_some());
        until("what was changed elsewhere", exact);
    });
}

#[test]
fn an_ejected_drive_is_let_go_of_and_kept_as_one_unplugged() {
    ejected("bit-bare-bit-eject-");
}

#[test]
fn so_is_one_that_does_not_date_its_folders() {
    ejected("bit-bare-bit-undated-bit-eject-");
}

// Ejected in the middle of its first scan, on a disk that is slow.
#[test]
fn an_eject_does_not_wait_for_a_scan_to_end() {
    use eject::{News, tell};
    let tmp = Temp::new("bit-slow-bit-bare-bit-eject-scan-");
    let drive = tmp.0.join("drive");
    grow(&drive, 3000);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan to begin", || now().folders() > 100);
        let took = tell(&drive, News::Removal);
        let known = now().folders();
        eprintln!("let go of after {took:.1?}");
        assert!(
            took < Duration::from_secs(2),
            "it was let go after {took:?}"
        );
        assert!(known < 3000, "the scan was over already");
        until("its going", || now().find(&drive).is_none());
        tell(&drive, News::Refused);
        until("the rest of it", || {
            !now().scanning && held(&now(), &drive) == disk(&drive)
        });
    });
}

// One folder takes longer to read than an eject waits, so it is refused before
// the index gets to look. The folders passed over meanwhile are not deleted.
#[test]
fn an_eject_refused_during_a_long_read_loses_no_folder() {
    use eject::{News, tell};
    let tmp = Temp::new("bit-slow-bit-bare-bit-eject-stuck-");
    let drive = tmp.0.join("drive");
    // Made first, as folders are mostly read in that order.
    fs::create_dir_all(drive.join("stuck")).unwrap();
    for i in 0..400 {
        fs::create_dir_all(drive.join(format!("{i}/sub"))).unwrap();
    }
    let wait = tmp.0.join("wait");
    fs::write(&wait, "").unwrap();
    counted(&drive);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the long read", || counted(&drive.join("stuck")).0 > 0);
        let took = tell(&drive, News::Removal);
        assert!(took >= Duration::from_secs(2), "nothing was read: {took:?}");
        tell(&drive, News::Refused);
        fs::remove_file(&wait).unwrap();
        until("every folder", || {
            !now().scanning && held(&now(), &drive) == disk(&drive)
        });
        fs::write(drive.join("399/sub/after.txt"), "1").unwrap();
        until("a later change", || held(&now(), &drive) == disk(&drive));
    });
}

// A large slow drive is back for the second time, so comparing all of it rests.
// What changed where files were changing lately, right at the top, or in the
// results on screen shows before that comparison has even begun.
#[test]
fn what_changed_last_is_looked_at_first_on_a_drive_that_is_back() {
    const FOLDERS: usize = 500;
    let tmp = Temp::new("bit-slow-bit-bare-bit-undated-first-");
    let [drive, away] = ["drive", "away"].map(|name| tmp.0.join(name));
    grow(&drive, FOLDERS);
    // All of it is old but for one folder deep down.
    let old = std::time::SystemTime::now() - Duration::from_secs(90 * 86_400);
    for (path, size) in disk(&drive) {
        if size.is_some() && !path.ends_with("8/420/file.txt") {
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(old).unwrap();
        }
    }
    std::thread::sleep(Duration::from_secs(3));
    let all = folders(&drive);
    indexed(std::slice::from_ref(&drive), |now| {
        until("the scan", || !now().scanning);
        let leave = || {
            shift(&drive, &away);
            until("its going", || now().find(&drive).is_none());
        };
        leave();
        shift(&away, &drive);
        until("the first return", || {
            now().find(&drive).is_some() && !now().scanning
        });
        leave();
        let made = ["8/420/made.txt", "new/deep/a.txt"];
        fs::create_dir_all(away.join("new/deep")).unwrap();
        for name in made {
            fs::write(away.join(name), "12").unwrap();
        }
        for name in ["5/260/shown.txt", "9/470/hidden.txt"] {
            fs::write(away.join(name), "12").unwrap();
        }
        counted(&drive);
        shift(&away, &drive);
        let took = until("what was made", || {
            let shown = held(&now(), &drive);
            made.iter()
                .all(|name| shown.contains_key(&drive.join(name)))
        });
        let (looks, _) = counted(&drive);
        eprintln!("right after {took:.1?} and {looks} looks of {all}");
        assert!(looks < all / 4, "{looks} looks of {all}");
        // An old folder in the middle, which nothing tells of but the results.
        assert_eq!(now().checking, [drive.as_path()]);
        now().look_first([drive.join("5/260/file.txt")].into_iter());
        until("the folder on screen", || {
            let row = drive.join("5/260/shown.txt");
            held(&now(), &drive).contains_key(&row)
        });
        let looks = looks + counted(&drive).0;
        assert!(looks < all / 4, "{looks} looks of {all} for the results");
        // It rests ten times what the last one took, which alone can be 90 s
        // where a machine is slow.
        within(300, "the rest of it", || {
            held(&now(), &drive) == disk(&drive)
        });
        until("its end", || now().checking.is_empty());
    });
}
