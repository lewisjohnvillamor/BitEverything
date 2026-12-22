//! The session without Java: search, follow the disk, pause and start again.
use bite::session::{Session, Sink};
use biteverything::{
    index::Settings,
    search::{Query, Results},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Seen {
    // The search, its total and the first path.
    page: Mutex<Option<(u64, usize, Option<PathBuf>)>>,
    // Every count told, and whether that index was still growing.
    counts: Mutex<Vec<(usize, bool)>>,
}

impl Sink for Seen {
    fn found(&self, id: u64, r: Results) {
        let first = (!r.hits.is_empty()).then(|| r.path(0));
        *self.page.lock().unwrap() = Some((id, r.total, first));
    }
    fn indexed(&self, count: usize, scanning: bool) {
        self.counts.lock().unwrap().push((count, scanning));
    }
}

impl Seen {
    fn wait(&self, what: &str, until: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !until(self) {
            assert!(Instant::now() < end, "{what}: {:?}", self.page.lock());
            sleep(Duration::from_millis(5));
        }
    }
    fn settled(&self, count: usize) {
        self.wait("settle", |s| {
            s.counts.lock().unwrap().last() == Some(&(count, false))
        });
    }
    fn total(&self, id: u64, total: usize) {
        self.wait("results", |s| {
            let page = s.page.lock().unwrap();
            page.as_ref().is_some_and(|p| p.0 == id && p.1 == total)
        });
    }
}

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let at = std::env::temp_dir().join(format!("bite-android-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(at.join("files/Pictures")).unwrap();
        for i in 0..50 {
            fs::write(at.join(format!("files/Pictures/IMG_{i:04}.jpg")), "x").unwrap();
        }
        fs::write(at.join("files/invoice.pdf"), "x").unwrap();
        fs::write(at.join("files/.secret"), "x").unwrap();
        Self(at)
    }
    fn files(&self) -> PathBuf {
        self.0.join("files")
    }
    fn session(&self, seen: &Arc<Seen>) -> Session {
        Session::new(&self.0.join("own"), settings(&self.files()), seen.clone())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn settings(root: &Path) -> Settings {
    Settings {
        roots: vec![root.to_owned()],
        hidden: false,
        excluded: vec![],
    }
}

fn query(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

#[test]
fn results_follow_the_disk() {
    let place = Place::new("follow");
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    // Asked before there is an index, and answered once there is.
    let id = session.search(query("invoice"));
    session.start();
    seen.total(id, 1);
    seen.settled(52);
    fs::write(place.files().join("invoice 2.pdf"), "x").unwrap();
    seen.total(id, 2);
    let id = session.search(query("img_00"));
    seen.total(id, 50);
}

#[test]
fn a_pause_keeps_the_index_and_a_start_catches_up() {
    let place = Place::new("pause");
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(52);
    session.pause();
    // Still searchable while nothing runs.
    let id = session.search(query("invoice"));
    seen.total(id, 1);
    // Long enough for the indexer to have gone.
    sleep(Duration::from_millis(700));
    fs::write(place.files().join("invoice late.pdf"), "x").unwrap();
    fs::remove_dir_all(place.files().join("Pictures")).unwrap();
    sleep(Duration::from_millis(700));
    seen.total(id, 1);
    seen.counts.lock().unwrap().clear();
    session.start();
    seen.total(id, 2);
    seen.settled(2);
    // What is on screen never shrinks to a half-read index in between.
    let counts = seen.counts.lock().unwrap();
    assert!(
        counts.iter().all(|&(n, more)| !more || n >= 52),
        "{counts:?}"
    );
}

#[test]
fn pause_and_start_in_a_hurry_leave_it_running() {
    let place = Place::new("hurry");
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    for _ in 0..20 {
        session.start();
        session.pause();
    }
    session.start();
    seen.settled(52);
    fs::write(place.files().join("after.txt"), "x").unwrap();
    seen.settled(53);
}

#[test]
fn a_saved_index_is_there_at_the_next_launch() {
    let place = Place::new("launch");
    let seen = Arc::new(Seen::default());
    {
        let session = place.session(&seen);
        session.start();
        seen.settled(52);
    }
    let file = place.0.join("own/files.idx");
    seen.wait("save", |_| file.exists());
    sleep(Duration::from_millis(500));
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    let id = session.search(query("invoice"));
    session.start();
    seen.total(id, 1);
}

#[test]
fn hidden_files_come_and_go_with_the_setting() {
    let place = Place::new("hidden");
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(52);
    let id = session.search(query("secret"));
    seen.total(id, 0);
    session.configure(Settings {
        hidden: true,
        ..settings(&place.files())
    });
    seen.total(id, 1);
    session.configure(settings(&place.files()));
    seen.total(id, 0);
}

#[test]
fn what_was_opened_comes_first() {
    let place = Place::new("opened");
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(52);
    let one = place.files().join("Pictures/IMG_0037.jpg");
    session.opened(&one);
    let id = session.search(query("img"));
    seen.total(id, 50);
    let first = seen.page.lock().unwrap().as_ref().unwrap().2.clone();
    assert_eq!(first, Some(one));
}
