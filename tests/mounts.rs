//! Drives that are unmounted and mounted again while the app runs. It mounts
//! them where only this test sees it, so where the system does not let a
//! person do that it is skipped.
#![cfg(target_os = "linux")]

use biteverything::{
    index::{self, Settings, Snapshot},
    pictures::{
        Pictures,
        words::{Found, Key, Words},
    },
};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const APART: &[&str] = &["--mount", "--map-root-user"];

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(program: &str, arguments: &[&str]) {
    let done = Command::new(program).args(arguments).status().unwrap();
    assert!(done.success(), "{program} {arguments:?}");
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(30), "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn picture(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, [0; 10_000]).unwrap();
    path
}

fn key(path: &Path) -> Key {
    let modified = fs::metadata(path).unwrap().mtime();
    Key::new(path, 10_000, modified)
}

#[test]
fn an_unmounted_location_is_kept_for_its_return() {
    apart("an_unmounted_location_is_kept_for_its_return", unmounted);
}

#[test]
fn a_drive_is_known_from_another_in_its_place() {
    apart("a_drive_is_known_from_another_in_its_place", swapped);
}

#[test]
fn a_drive_back_at_once_is_not_read_as_a_new_one() {
    apart("a_drive_back_at_once_is_not_read_as_a_new_one", at_once);
}

#[test]
fn a_folder_on_another_drive_is_not_taken_for_the_one_before() {
    apart(
        "a_folder_on_another_drive_is_not_taken_for_the_one_before",
        above,
    );
}

#[test]
fn a_blank_drive_mounted_again_at_once_is_followed() {
    apart("a_blank_drive_mounted_again_at_once_is_followed", blank);
}

// Run `scene`, which is what the test of this name does, where only it sees
// what it mounts.
fn apart(test: &str, scene: fn()) {
    if std::env::var_os("BIT_MOUNTS").is_some() {
        return scene();
    }
    let able = Command::new("unshare").args(APART).arg("true").output();
    if !able.is_ok_and(|o| o.status.success()) {
        println!("skipped: nothing can be mounted here");
        return;
    }
    let again = Command::new("unshare")
        .args(APART)
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .arg("--nocapture")
        .env("BIT_MOUNTS", "1")
        .status();
    assert!(again.unwrap().success());
}

fn swapped() {
    const FOLDERS: usize = 400;
    let tmp = std::env::temp_dir().join(format!("bit-swapped-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let tmp = Temp(index::real(&tmp));
    let [one, other, drive] = ["one", "other", "drive"].map(|name| tmp.0.join(name));
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    fs::create_dir(&drive).unwrap();
    for store in [&one, &other] {
        fs::create_dir(store).unwrap();
        run("mount", &["-t", "tmpfs", "none", &text(store)]);
        for n in 0..FOLDERS {
            let folder = store.join(format!("{n}/deeper"));
            fs::create_dir_all(&folder).unwrap();
            let name = store.file_name().unwrap().to_str().unwrap();
            fs::write(folder.join(name), "1").unwrap();
        }
    }
    let bind = |store: &Path| run("mount", &["--bind", &text(store), &text(&drive)]);
    // Both are drives of their own with the same number for their top folder.
    let number = |path: &Path| fs::metadata(path).unwrap().ino();
    assert_eq!(number(&one), number(&other));
    bind(&one);

    let settings = Settings {
        roots: vec![drive.clone()],
        hidden: false,
        excluded: vec![],
    };
    let stop = Arc::new(AtomicBool::new(false));
    // The latest state, and how often a scan began.
    let newest = Mutex::new((Arc::<Snapshot>::default(), 0));
    std::thread::scope(|scope| {
        let quit = stop.clone();
        let newest = &newest;
        scope.spawn(move || {
            index::run(settings, None, quit, |snapshot| {
                let mut last = newest.lock().unwrap();
                last.1 += usize::from(snapshot.scanning && !last.0.scanning);
                last.0 = snapshot;
            })
        });
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _end = End(stop);
        let now = || newest.lock().unwrap().0.clone();
        let scans = || newest.lock().unwrap().1;
        let exact = |store: &Path| {
            let (s, mut files) = (now(), vec![]);
            s.each(|f| {
                let names = f.entries().iter().map(|e| f.name(e).into_owned());
                files.extend(names.map(|name| f.path().join(name)));
            });
            let mut wanted = vec![];
            walk(store, &mut wanted);
            let mut wanted: Vec<_> = (wanted.iter())
                .map(|p| drive.join(p.strip_prefix(store).unwrap()))
                .collect();
            files.sort();
            wanted.sort();
            !s.scanning && files == wanted
        };
        let gone = || {
            run("umount", &[&text(&drive)]);
            wait_for("news of it", || now().find(&drive.join("5")).is_none());
        };
        wait_for("index", || exact(&one));
        // The first return is a scan. After that the same drive rests for five
        // seconds or more, where the system says when it was made.
        let begun = Instant::now();
        for turn in 0..6 {
            gone();
            fs::write(one.join(format!("{turn}/deeper/new")), "1").unwrap();
            fs::remove_dir_all(one.join(format!("{}", 100 + turn))).unwrap();
            bind(&one);
            wait_for("return", || {
                now().find(&drive.join("5")).is_some() && !now().scanning
            });
        }
        let most = 2 + begun.elapsed().as_secs() as usize / 5;
        let told = fs::metadata(&one).unwrap().created().is_ok();
        assert!(!told || scans() <= most, "{} scans of {most}", scans());
        wait_for("change", || exact(&one));
        // Another one is, however soon it comes, and so is the first again.
        for store in [&other, &one] {
            gone();
            let before = scans();
            bind(store);
            wait_for("return", || now().find(&drive.join("5")).is_some());
            wait_for("other drive", || exact(store));
            assert!(scans() > before, "taken for the drive there before");
        }
    });
    run("umount", &["--lazy", &text(&drive)]);
    run("umount", &["--lazy", &text(&one)]);
    run("umount", &["--lazy", &text(&other)]);
}

// Unmounted and mounted again before anybody has looked.
fn at_once() {
    const FOLDERS: usize = 300;
    let tmp = std::env::temp_dir().join(format!("bit-at-once-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let tmp = Temp(index::real(&tmp));
    let [store, drive] = ["store", "drive"].map(|name| tmp.0.join(name));
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let fill = |at: &Path| {
        run("mount", &["-t", "tmpfs", "none", &text(at)]);
        for n in 0..FOLDERS {
            let folder = at.join(format!("{n}/deeper"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("file"), "1").unwrap();
        }
        fs::create_dir(at.join("docs")).unwrap();
    };
    for at in [&store, &drive] {
        fs::create_dir(at).unwrap();
        fill(at);
    }
    let number = |path: &Path| fs::metadata(path).unwrap().ino();
    assert_eq!(number(&store), number(&drive));

    let settings = Settings {
        roots: vec![drive.clone()],
        hidden: false,
        excluded: vec![],
    };
    let stop = Arc::new(AtomicBool::new(false));
    // The latest state, and the fewest folders shown since this was last set.
    let newest = Mutex::new((Arc::<Snapshot>::default(), 0));
    std::thread::scope(|scope| {
        let quit = stop.clone();
        let newest = &newest;
        scope.spawn(move || {
            index::run(settings, None, quit, |snapshot| {
                let mut last = newest.lock().unwrap();
                last.1 = last.1.min(snapshot.folders());
                last.0 = snapshot;
            })
        });
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _end = End(stop);
        let now = || newest.lock().unwrap().0.clone();
        let all = FOLDERS * 2 + 2;
        wait_for("index", || !now().scanning && now().folders() == all);
        for turn in 0..5 {
            // The first of these filesystems ends there, which ends every
            // watch on it. The other goes on beside.
            newest.lock().unwrap().1 = usize::MAX;
            let name = format!("new{turn}");
            fs::write(store.join("docs").join(&name), "1").unwrap();
            let (from, to) = (text(&store), text(&drive));
            let both = format!("umount '{to}' && mount --bind '{from}' '{to}'");
            run("sh", &["-c", &both]);
            // Two seconds hold the scan it takes, if any.
            std::thread::sleep(Duration::from_secs(2));
            let least = newest.lock().unwrap().1;
            assert!(least >= all, "down to {least} of {all} folders");
        }
        // And what changed is found, also once no more is mounted.
        let has = |name: &str| {
            let docs = now().find(&drive.join("docs")).map(|f| {
                let names = f.entries().iter().map(|e| f.name(e).into_owned());
                names.collect::<Vec<_>>()
            });
            docs.is_some_and(|names| names.iter().any(|n| n == name))
        };
        wait_for("change", || has("new4"));
        wait_for("quiet", || !now().scanning);
        fs::write(store.join("docs/later"), "1").unwrap();
        wait_for("later change", || has("later"));
        // Gone for good is gone.
        run("umount", &[&text(&drive)]);
        wait_for("its going", || now().folders() <= 1);
    });
    run("umount", &["--lazy", &text(&store)]);
}

// Index `root` while `scene` runs, which can ask whether all is as on disk.
fn followed(root: &Path, scene: impl FnOnce(&dyn Fn() -> bool)) {
    let settings = Settings {
        roots: vec![root.to_owned()],
        hidden: false,
        excluded: vec![],
    };
    let stop = Arc::new(AtomicBool::new(false));
    let newest = Mutex::new(Arc::<Snapshot>::default());
    std::thread::scope(|scope| {
        let quit = stop.clone();
        let newest = &newest;
        scope.spawn(move || {
            index::run(settings, None, quit, |s| *newest.lock().unwrap() = s);
        });
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _end = End(stop);
        scene(&|| {
            let s = newest.lock().unwrap().clone();
            let (mut held, mut wanted) = (vec![], vec![]);
            s.each(|f| {
                let names = f.entries().iter().map(|e| f.name(e).into_owned());
                held.extend(names.map(|name| f.path().join(name)));
            });
            if root.exists() {
                walk(root, &mut wanted);
            }
            held.sort();
            wanted.sort();
            !s.scanning && s.find(root).is_some() && held == wanted
        });
    });
}

// The location is a folder on the drive that is swapped for another, with
// folders of the same names.
fn above() {
    let tmp = std::env::temp_dir().join(format!("bit-above-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let tmp = Temp(index::real(&tmp));
    let [drive, other] = ["drive", "other"].map(|name| tmp.0.join(name));
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    for at in [&drive, &other] {
        fs::create_dir(at).unwrap();
        run("mount", &["-t", "tmpfs", "none", &text(at)]);
        if at == &other {
            // So that the location has another number there.
            fs::create_dir(at.join("first")).unwrap();
        }
        let name = at.file_name().unwrap();
        for n in 0..50 {
            let folder = at.join(format!("photos/{n}/deeper"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(name), "1").unwrap();
        }
    }
    let photos = drive.join("photos");
    followed(&photos, |right| {
        wait_for("index", right);
        let (from, to) = (text(&other), text(&drive));
        let both = format!("umount '{to}' && mount --bind '{from}' '{to}'");
        run("sh", &["-c", &both]);
        wait_for("other drive", right);
        fs::write(photos.join("7/deeper/later"), "1").unwrap();
        wait_for("later change", right);
    });
    run("umount", &["--lazy", &text(&drive)]);
    run("umount", &["--lazy", &text(&other)]);
}

// An empty drive in the place of one that is kept for its return.
fn blank() {
    let tmp = std::env::temp_dir().join(format!("bit-blank-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let tmp = Temp(index::real(&tmp));
    let drive = tmp.0.join("drive");
    let at = drive.to_str().unwrap();
    fs::create_dir(&drive).unwrap();
    // The folder beneath is another one than the top of a drive.
    let mount = || run("mount", &["-t", "tmpfs", "none", at]);
    mount();
    fs::create_dir_all(drive.join("some/deeper")).unwrap();
    followed(&drive, |right| {
        wait_for("index", right);
        run("umount", &[at]);
        wait_for("its going", right);
        mount();
        // The app looks at it every five seconds.
        std::thread::sleep(Duration::from_secs(7));
        let both = format!("umount '{at}' && mount -t tmpfs none '{at}'");
        run("sh", &["-c", &both]);
        std::thread::sleep(Duration::from_secs(1));
        fs::write(drive.join("photo"), "1").unwrap();
        wait_for("a file on the blank drive", right);
    });
    run("umount", &["--lazy", at]);
}

fn walk(at: &Path, all: &mut Vec<PathBuf>) {
    for item in fs::read_dir(at).unwrap().flatten() {
        if item.path().is_dir() {
            walk(&item.path(), all);
        }
        all.push(item.path());
    }
}

fn unmounted() {
    let tmp = std::env::temp_dir().join(format!("bit-mounts-{}", std::process::id()));
    fs::create_dir(&tmp).unwrap();
    let tmp = Temp(index::real(&tmp));
    let at = |name: &str| tmp.0.join(name);
    let (drive, bound, home) = (at("drive"), at("bound"), at("home"));
    for folder in [&drive, &bound, &at("store")] {
        fs::create_dir(folder).unwrap();
    }
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let bind = || run("mount", &["--bind", &text(&at("store")), &text(&bound)]);
    run("mount", &["-t", "tmpfs", "none", &text(&drive)]);
    bind();
    // Enough folders for the news of them to come in many pieces.
    for n in 0..200 {
        fs::create_dir_all(drive.join(format!("more/{n}/deeper"))).unwrap();
    }
    let on_drive = picture(drive.join("photos/trip/a.png"));
    let on_bound = picture(bound.join("photos/b.png"));
    let deleted = picture(home.join("photos/c.png"));
    let (a, b, c) = (key(&on_drive), key(&on_bound), key(&deleted));

    let saved = at("pictures.bin");
    let words = Words::open(&saved).unwrap();
    for path in [&on_drive, &on_bound, &deleted] {
        let modified = fs::metadata(path).unwrap().mtime();
        let added = words.add(path, 10_000, modified, None, Found::Words("some"));
        assert!(added.unwrap());
    }
    words.close().unwrap();

    let roots = vec![drive.clone(), bound.clone(), home.clone()];
    let every = Duration::from_millis(300);
    // Nobody who reads: only what is kept matters here.
    let none = |_| Err(std::io::ErrorKind::Unsupported.into());
    let pictures = Pictures::start_with(&saved, roots.clone(), every, none).unwrap();
    let settings = Settings {
        roots,
        hidden: false,
        excluded: vec![],
    };
    let stop = Arc::new(AtomicBool::new(false));
    let newest = Mutex::new(Arc::<Snapshot>::default());
    std::thread::scope(|scope| {
        let quit = stop.clone();
        let (pictures, newest) = (&pictures, &newest);
        scope.spawn(move || {
            index::run(settings, None, quit, |snapshot| {
                pictures.give(&snapshot);
                *newest.lock().unwrap() = snapshot;
            })
        });
        // Also ends the index where something below fails.
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _end = End(stop);
        let now = || newest.lock().unwrap().clone();
        let has = |path: &Path| now().find(path.parent().unwrap()).is_some();
        let aside = |path: &Path| {
            let mut found = false;
            now().each_dormant(|f| found |= f.path() == path.parent().unwrap());
            found
        };
        wait_for("index", || !now().scanning && has(&on_drive));
        wait_for("look", || pictures.progress().read == 3);
        let words = pictures.words().unwrap();

        run("umount", &[&text(&drive)]);
        run("umount", &[&text(&bound)]);
        // A location its person empties is no drive that went away.
        fs::remove_dir_all(home.join("photos")).unwrap();
        wait_for("change", || {
            !has(&on_drive) && !has(&on_bound) && !has(&deleted)
        });
        assert!(aside(&on_drive) && aside(&on_bound) && !aside(&deleted));
        wait_for("second look", || words.known(c).is_none());
        std::thread::sleep(every * 4);
        assert_eq!((words.known(a), words.known(b)), (Some(true), Some(true)));

        // The folder it was mounted on goes too, as below /media.
        fs::remove_dir(&drive).unwrap();
        wait_for("removal", || now().find(&drive).is_none());
        assert!(aside(&on_drive));
        // The other is back, and is as it was from the first moment.
        bind();
        wait_for("return", || has(&on_bound));
        assert!(!aside(&on_bound));
        std::thread::sleep(every * 4);
        assert_eq!((words.known(a), words.known(b)), (Some(true), Some(true)));
    });
    run("umount", &["--lazy", &text(&bound)]);
}
