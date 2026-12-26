//! The session without Java: search, follow the disk, pause and start again.
use bite::{
    session::{Page, Session, Sink},
    texts::{Found, Next},
};
use biteverything::{index::Settings, search::Query};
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
    fn found(&self, id: u64, page: Page) {
        // Only what is final counts.
        if page.files.partial {
            return;
        }
        let seen = page.texts.first().map(|p| p.path.clone());
        let file = (!page.files.hits.is_empty()).then(|| page.files.path(0));
        let total = page.texts.len() + page.files.total;
        *self.page.lock().unwrap() = Some((id, total, seen.or(file)));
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

#[test]
fn inside_reads_text_and_leaves_photos_alone() {
    let place = Place::new("inside");
    fs::write(place.files().join("notes.txt"), "The Quarterly budget").unwrap();
    // The same words in a file that only looks at them as pixels.
    fs::write(place.files().join("Pictures/a.jpg"), "quarterly budget").unwrap();
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(54);
    let id = session.search_inside(query("quarterly BUDGET"));
    seen.total(id, 1);
    let id = session.search_inside(query("say \"budget"));
    seen.total(id, 0);
    let id = session.search_inside(query(""));
    seen.total(id, 0);
}

fn picture(place: &Place, name: &str) -> PathBuf {
    let path = place.files().join(name);
    fs::write(&path, vec![1; 5000]).unwrap();
    path
}

fn read_all(session: &Session, text: impl Fn(&Path) -> String) -> usize {
    let end = Instant::now() + Duration::from_secs(10);
    let mut count = 0;
    loop {
        assert!(Instant::now() < end);
        match session.next_picture() {
            Next::Read(p) => {
                session.pictured(&p, &text(&p.path), 0);
                count += 1;
            }
            Next::Wait => sleep(Duration::from_millis(5)),
            Next::Done => return count,
        }
    }
}

#[test]
fn text_in_pictures_is_found_kept_and_dropped_with_them() {
    let place = Place::new("pictures");
    let one = picture(&place, "receipt.png");
    picture(&place, "cat.webp");
    let seen = Arc::new(Seen::default());
    let words = |p: &Path| match p.ends_with("receipt.png") {
        true => "Caf\u{e9} Luna\n  TOTAL 12.5O ".into(),
        false => String::new(),
    };
    {
        let session = place.session(&seen);
        session.start();
        seen.settled(54);
        // An answer is on screen while the pictures are read.
        let id = session.search_inside(query("total cafe"));
        seen.total(id, 0);
        assert_eq!(session.progress(), (0, 2));
        assert_eq!(read_all(&session, words), 2);
        assert_eq!(session.progress(), (2, 2));
        seen.total(id, 1);
        assert_eq!(
            seen.page.lock().unwrap().as_ref().unwrap().2,
            Some(one.clone())
        );
    }
    // The last line cut short, as when the phone runs out of power.
    let file = place.0.join("own/pictures.jsonl");
    let mut text = fs::read(&file).unwrap();
    text.extend_from_slice(b"[\"/half");
    fs::write(&file, text).unwrap();
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(54);
    assert_eq!(read_all(&session, words), 0);
    let id = session.search_inside(query("luna 12.50"));
    seen.total(id, 1);
    fs::remove_file(&one).unwrap();
    seen.total(id, 0);
    picture(&place, "new.jpg");
    seen.settled(54);
    assert_eq!(read_all(&session, |_| "luna 12.50".into()), 1);
    seen.total(id, 1);
    session.forget_pictures();
    seen.total(id, 0);
    assert_eq!(session.progress(), (0, 2));
}

#[test]
fn a_picture_that_ends_the_app_is_given_up() {
    let place = Place::new("strikes");
    let one = picture(&place, "bad.png");
    {
        let seen = Arc::new(Seen::default());
        let session = place.session(&seen);
        session.start();
        seen.settled(53);
        // Paused by choice, however often, it is no fault of the picture.
        for _ in 0..5 {
            assert!(matches!(session.next_picture(), Next::Read(_)));
            session.leave_picture();
        }
    }
    for launch in 0..4 {
        let seen = Arc::new(Seen::default());
        let session = place.session(&seen);
        session.start();
        seen.settled(53);
        // Taken, and never given back. A second look at the disk may still
        // be on its way.
        let end = Instant::now() + Duration::from_secs(20);
        let mut next = session.next_picture();
        while matches!(next, Next::Wait) && Instant::now() < end {
            sleep(Duration::from_millis(5));
            next = session.next_picture();
        }
        match next {
            Next::Read(p) if launch < 3 => assert_eq!(p.path, one),
            Next::Done if launch == 3 => {}
            other => panic!("launch {launch}: {other:?}"),
        }
    }
}

#[test]
fn documents_are_read_and_found_with_filters() {
    let place = Place::new("documents");
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/documents");
    let names = ["letter.docx", "letter.pdf", "letter.xlsx", "secret.pdf"];
    for name in names {
        fs::copy(from.join(name), place.files().join(name)).unwrap();
    }
    fs::write(
        place.files().join("notes.txt"),
        "Lease agreement, due on 1 March",
    )
    .unwrap();
    let all = |session: &Session| {
        let end = Instant::now() + Duration::from_secs(20);
        while session.documents() != (5, 5) {
            assert!(Instant::now() < end, "{:?}", session.documents());
            sleep(Duration::from_millis(20));
        }
    };
    let seen = Arc::new(Seen::default());
    {
        let session = place.session(&seen);
        session.start();
        seen.settled(57);
        // Not before somebody looks inside files.
        sleep(Duration::from_millis(400));
        assert_eq!(session.documents(), (0, 5));
        let id = session.search_inside(query("lease agreement"));
        all(&session);
        // On screen already, and grown as they were read.
        seen.total(id, 4);
        for (typed, count) in [
            ("LEASE ext:pdf", 1),
            ("ext:pdf,docx lease agreement", 2),
            ("lease !ext:pdf", 3),
            ("*.docx lease", 1),
            ("lease size:>1gb", 0),
            ("lease path:nowhere", 0),
            ("content:\"lease agreement\" ext:txt", 1),
            // One after the other, as in any file.
            ("agreement lease", 0),
            ("25,000 pesos", 3),
            ("cafe on the ground", 3),
        ] {
            let id = session.search_inside(query(typed));
            seen.total(id, count);
        }
        let mut images = query("lease");
        images.kind = Some(biteverything::index::Kind::Image);
        let id = session.search_inside(images);
        seen.total(id, 0);
        session.pause();
    }
    // Kept over a launch, and gone with the file.
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(57);
    assert_eq!(session.documents(), (5, 5));
    let id = session.search_inside(query("lease ext:pdf,docx"));
    seen.total(id, 2);
    fs::remove_file(place.files().join("letter.pdf")).unwrap();
    seen.total(id, 1);
}

#[test]
fn exports_everything_and_says_what_takes_room() {
    let p = Place::new("export");
    for i in 0..30 {
        fs::write(p.0.join(format!("files/list {i}.txt")), "x".repeat(i)).unwrap();
    }
    fs::create_dir(p.0.join("files/big")).unwrap();
    fs::write(p.0.join("files/big/film.mp4"), vec![0; 5000]).unwrap();
    let seen = Arc::new(Seen::default());
    let session = p.session(&seen);
    session.start();
    seen.settled(84);
    let id = session.search(Query {
        text: "list".into(),
        limit: 5,
        ..Query::default()
    });
    seen.total(id, 30);
    let file = p.0.join("out.csv");
    assert_eq!(session.export(&file, false), Ok(30));
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), 31);
    assert!(text.contains("\"list 7.txt\""));
    // With a typing mistake, what is shown instead.
    let id = session.search(query("lsit"));
    seen.total(id, 30);
    assert_eq!(session.export(&file, true), Ok(30));
    // And with one in the name of the folder.
    let id = session.search(query("flies list"));
    seen.total(id, 30);
    assert_eq!(session.export(&file, true), Ok(30));
    let usage = session.usage(None).unwrap();
    assert_eq!((usage.files, usage.bytes), (82, 5000 + 435 + 51));
    assert_eq!((&*usage.items[0].name, usage.items[0].bytes), ("big", 5000));
    assert_eq!(usage.largest[0].name, "film.mp4");
    let big = session.usage(Some(&p.0.join("files/big"))).unwrap();
    assert_eq!(big.items.len(), 1);
    assert!(session.usage(Some(&p.0.join("files/no"))).is_none());
}

fn scanned(place: &Place, name: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/documents/scan.pdf");
    let path = place.files().join(name);
    fs::copy(from, &path).unwrap();
    path
}

// The next page to read, once documents are.
fn page(session: &Session) -> Option<Found> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < end);
        match session.next_picture() {
            Next::Read(p) => return Some(p),
            Next::Wait => sleep(Duration::from_millis(5)),
            Next::Done => return None,
        }
    }
}

#[test]
fn scanned_pages_are_read_one_by_one_and_go_on_where_they_stopped() {
    let place = Place::new("scans");
    let deed = scanned(&place, "deed.pdf");
    {
        let seen = Arc::new(Seen::default());
        let session = place.session(&seen);
        session.start();
        seen.settled(53);
        let first = page(&session).unwrap();
        assert_eq!((&first.path, first.page), (&deed, 2));
        assert_eq!(session.progress(), (0, 3));
        session.pictured(&first, "Marisol  Quizon\n480,O00 pesos", 5);
        // Under way when the app is closed.
        assert_eq!(page(&session).unwrap().page, 3);
        session.leave_picture();
    }
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(53);
    let id = session.search_inside(query("480,000 quizon"));
    seen.total(id, 1);
    let next = page(&session).unwrap();
    assert_eq!(next.page, 3);
    session.pictured(&next, "mango orchard", 5);
    let next = page(&session).unwrap();
    assert_eq!(next.page, 5);
    session.pictured(&next, "taxes, typed on a", 5);
    assert_eq!(page(&session), None);
    assert_eq!(session.progress(), (3, 3));
    // Words of two pages are not found as if on one.
    let id = session.search_inside(query("quizon mango"));
    seen.total(id, 0);
    // Found by its text and by a scan in it, it is there once.
    let id = session.search_inside(query("typed on a"));
    seen.total(id, 1);
    let id = session.search_inside(query("orchard ext:docx"));
    seen.total(id, 0);
    let id = session.search_inside(query("orchard ext:pdf"));
    seen.total(id, 1);
    // Another file of that name is read afresh, and what is left of the one
    // before does not get in its way.
    let mut data = fs::read(&deed).unwrap();
    data.extend(b"\n");
    fs::write(&deed, data).unwrap();
    seen.total(id, 0);
    let next = page(&session).unwrap();
    assert_eq!(next.page, 2);
    session.pictured(&next, "an orchard", 5);
    seen.total(id, 1);
    session.forget_pictures();
    seen.total(id, 0);
}

#[test]
fn a_pdf_this_cannot_open_is_counted_first() {
    let place = Place::new("counted");
    let book = place.files().join("book.pdf");
    fs::write(&book, "%PDF-1.7 with nothing this library reads").unwrap();
    let seen = Arc::new(Seen::default());
    let session = place.session(&seen);
    session.start();
    seen.settled(53);
    for n in 1..=30 {
        let next = page(&session).unwrap();
        assert_eq!((&next.path, next.page), (&book, n));
        session.pictured(&next, "words", 30);
    }
    assert_eq!(page(&session), None);
}

#[test]
fn a_scan_that_ends_the_app_is_given_up_whole() {
    let place = Place::new("scan-strikes");
    scanned(&place, "bad.pdf");
    for launch in 0..4 {
        let seen = Arc::new(Seen::default());
        let session = place.session(&seen);
        session.start();
        seen.settled(53);
        match page(&session) {
            Some(p) => assert!(launch < 3 && p.page == 2),
            None => assert_eq!(launch, 3),
        }
        // As if the app had ended there and then.
        let tried = fs::read(place.0.join("own/scans.trying"));
        drop(session);
        sleep(Duration::from_millis(50));
        if let Ok(tried) = tried {
            fs::write(place.0.join("own/scans.trying"), tried).unwrap();
        }
    }
}
