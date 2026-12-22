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
    if std::env::var_os("BIT_MOUNTS").is_some() {
        return unmounted();
    }
    let able = Command::new("unshare").args(APART).arg("true").output();
    if !able.is_ok_and(|o| o.status.success()) {
        println!("skipped: nothing can be mounted here");
        return;
    }
    let again = Command::new("unshare")
        .args(APART)
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "an_unmounted_location_is_kept_for_its_return"])
        .arg("--nocapture")
        .env("BIT_MOUNTS", "1")
        .status();
    assert!(again.unwrap().success());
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
