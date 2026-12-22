//! The helper that reads pictures and the thread that feeds it. This program
//! is its own stand-in helper, so it has no harness: started with `ASK` and
//! `stand-in` it does what each picture tells it to, a crash included, and
//! with `ASK` alone it is the real one.
//!
//! `BIT_HELPER` names the app, to run the same against its helper as people
//! have it. Without text recognition those tests are skipped, unless
//! `BIT_EXPECT_OCR` is set.
use biteverything::{
    ocr::Refused,
    pictures::{
        ASK, Background, Engine, Found, Helper, Passed, Pause, Picture, Progress, Shelf, State,
        Stop, serve,
    },
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

const WORDS: &[u8] = include_bytes!("../assets/words.png");
// In place of 15 seconds, before it looks or starts something again.
const SOON: Duration = Duration::from_millis(200);
const NEVER: &(dyn Fn() -> bool + Sync) = &|| false;

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|a| a == ASK) {
        match arguments.get(1) {
            Some(mode) => stand_in(mode),
            None => serve(),
        }
    }
    let tests: &[(&str, fn())] = &[
        ("pictures_answer_in_turn", pictures_answer_in_turn),
        (
            "a_bad_helper_costs_one_picture",
            a_bad_helper_costs_one_picture,
        ),
        ("a_helper_that_cannot_begin", a_helper_that_cannot_begin),
        ("a_helper_stops_at_once", a_helper_stops_at_once),
        ("a_helper_ends_with_the_app", a_helper_ends_with_the_app),
        ("each_picture_is_read_once", each_picture_is_read_once),
        (
            "five_failures_are_looked_into",
            five_failures_are_looked_into,
        ),
        (
            "a_heavy_picture_is_tried_twice",
            a_heavy_picture_is_tried_twice,
        ),
        ("what_cannot_start_has_time", what_cannot_start_has_time),
        ("other_folders_count_at_once", other_folders_count_at_once),
        ("what_is_not_as_indexed_waits", what_is_not_as_indexed_waits),
        ("it_pauses_and_goes_on", it_pauses_and_goes_on),
        ("a_shelf_can_end_it", a_shelf_can_end_it),
        ("the_real_helper_reads_words", the_real_helper_reads_words),
        (
            "the_real_thread_from_start_to_end",
            the_real_thread_from_start_to_end,
        ),
    ];
    // As the usual harness does: any of the words given is to be in the name.
    let wanted: Vec<_> = arguments.iter().filter(|a| !a.starts_with('-')).collect();
    for (name, test) in tests {
        if wanted.is_empty() || wanted.iter().any(|w| name.contains(w.as_str())) {
            let begun = Instant::now();
            test();
            println!("test {name} ... ok, {} ms", begun.elapsed().as_millis());
        }
    }
}

// What the app expects to hear, written out here once more so that a change
// of it does not go by unseen.
fn stand_in(mode: &str) -> ! {
    // The app, about to be killed.
    if mode == "app" {
        let mut helper = helper("stand-in");
        helper.ready().unwrap();
        println!("{}", helper.process().unwrap());
        std::thread::sleep(Duration::from_secs(60));
    }
    let (mut input, mut out) = (std::io::stdin().lock(), std::io::stdout().lock());
    let mut put = |bytes: &[u8]| {
        if out.write_all(bytes).and_then(|()| out.flush()).is_err() {
            std::process::exit(0);
        }
    };
    let answer = |n: u32, what: u8, text: &[u8]| {
        let length = (text.len() as u32).to_le_bytes();
        [&n.to_le_bytes()[..], &[what], &length, text].concat()
    };
    match mode {
        "mute" => std::thread::sleep(Duration::from_secs(60)),
        "older" => put(b"BitRead0"),
        _ => put(b"BitRead1"),
    }
    let status = if mode == "no language" { 4 } else { 0 };
    put(&answer(0, status, b""));
    let mut left = vec![];
    loop {
        let mut head = [0; 8];
        if input.read_exact(&mut head).is_err() {
            std::process::exit(0);
        }
        let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
        let n = word(0);
        let mut picture = vec![0; word(4) as usize];
        input.read_exact(&mut picture).unwrap();
        // The good picture, which a helper that is broken fails at too.
        if picture == WORDS {
            if mode == "broken" {
                std::process::abort();
            }
            put(&answer(n, 0, b"plain words"));
            continue;
        }
        let what = String::from_utf8_lossy(&picture[HEAD..]).into_owned();
        match what.trim_end_matches('.') {
            "crash" => std::process::abort(),
            "leave" => std::process::exit(0),
            "hang" => std::thread::sleep(Duration::from_secs(60)),
            "garbage" => put(&[0xff; 100]),
            "not text" => put(&answer(n, 0, &[0xff, 0xfe])),
            "wrong number" => put(&answer(n + 1, 0, b"of another picture")),
            "flood" => loop {
                put(&answer(n, 0, b"again"));
            },
            "endless" => {
                put(&[&n.to_le_bytes()[..], &[0], &[0xff; 4]].concat());
                loop {
                    put(&[b'x'; 4096]);
                }
            }
            "leak" => {
                let mut held = vec![];
                loop {
                    held.push(vec![1_u8; 8 << 20]);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            // Fits once, and what it leaves behind keeps it from fitting again.
            "large" => {
                left.push(vec![1_u8; 120 << 20]);
                put(&answer(n, 0, b"large"));
            }
            // As when the system has no memory to give, but in a new process.
            "short" if n > 1 => put(&answer(n, 5, b"")),
            "late" => put(&answer(n, 2, b"")),
            "damaged" => put(&answer(n, 1, b"")),
            text => put(&answer(n, 0, text.as_bytes())),
        }
    }
}

// Enough of a PNG for its header to be believed: 200 by 100.
const HEAD: usize = 24;

fn told(what: &str) -> Vec<u8> {
    let head = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\xc8\0\0\0\x64";
    // As long as a picture is, so that it takes more than one write.
    let mut bytes = head.to_vec();
    bytes.extend(what.as_bytes());
    bytes.resize(200_000, b'.');
    bytes
}

fn helper(mode: &str) -> Helper {
    let mut helper = Helper::new(std::env::current_exe().unwrap());
    helper.arguments.push(mode.into());
    helper.longest = Duration::from_secs(2);
    helper.memory = 200 << 20;
    helper
}

fn end(process: u32) {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(process: i32, signal: i32) -> i32;
        }
        assert_eq!(unsafe { kill(process as i32, 9) }, 0);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
        let handle = OpenProcess(PROCESS_TERMINATE, 0, process);
        assert!(!handle.is_null() && TerminateProcess(handle, 9) != 0);
        CloseHandle(handle);
    }
}

fn pictures_answer_in_turn() {
    let mut helper = helper("stand-in");
    helper.ready().unwrap();
    let first = helper.process();
    for i in 0..20 {
        let text = format!("picture {i}");
        assert_eq!(helper.read(told(&text), NEVER), Ok(text));
    }
    assert!(helper.read(told("damaged"), NEVER).is_err());
    assert_eq!(helper.read(told("on"), NEVER), Ok("on".into()));
    // All of it by the one process.
    assert!(first.is_some() && helper.process() == first);
    helper.rest();
    assert_eq!(helper.process(), None);
    assert_eq!(helper.read(told("up again"), NEVER), Ok("up again".into()));
    // Ended by someone else while it had nothing to do, which costs nothing.
    end(helper.process().unwrap());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        helper.read(told("and again"), NEVER),
        Ok("and again".into())
    );
}

fn a_bad_helper_costs_one_picture() {
    let mut helper = helper("stand-in");
    for (what, why) in [
        ("crash", Refused::Crashed),
        ("hang", Refused::Late),
        ("garbage", Refused::Crashed),
        ("not text", Refused::Crashed),
        ("wrong number", Refused::Crashed),
        ("endless", Refused::Crashed),
        ("leak", Refused::Crashed),
        ("late", Refused::Late),
        // Once is excused, as it ends in order when it has had no work.
        ("leave", Refused::Crashed),
    ] {
        let begun = Instant::now();
        assert_eq!(helper.read(told(what), NEVER), Err(why), "{what}");
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        assert_eq!(helper.process(), None, "{what}");
        assert_eq!(
            helper.read(told("fine"), NEVER),
            Ok("fine".into()),
            "{what}"
        );
    }
    // Too little memory left by those before is not this one's fault. Windows
    // keeps the limit itself, and says so to the helper.
    assert_eq!(helper.read(told("fine"), NEVER), Ok("fine".into()));
    assert_eq!(helper.read(told("short"), NEVER), Ok("short".into()));
    if cfg!(not(windows)) {
        for _ in 0..3 {
            assert_eq!(helper.read(told("large"), NEVER), Ok("large".into()));
        }
    }
    helper.rest();
    // The first answer is good. What follows is never taken for the next.
    assert_eq!(helper.read(told("flood"), NEVER), Ok("again".into()));
    assert_eq!(helper.read(told("fine"), NEVER), Err(Refused::Crashed));
    assert_eq!(helper.read(told("fine"), NEVER), Ok("fine".into()));
}

fn a_helper_that_cannot_begin() {
    assert_eq!(helper("no language").ready(), Err(Refused::NoLanguage));
    for mode in ["older", "mute"] {
        let mut helper = helper(mode);
        helper.beginning = Duration::from_secs(2);
        assert!(matches!(helper.ready(), Err(Refused::Engine(_))));
    }
    let mut none = Helper::new("/no/such/program".into());
    assert!(matches!(none.ready(), Err(Refused::Engine(_))));
}

fn a_helper_stops_at_once() {
    let mut helper = helper("stand-in");
    helper.longest = Duration::from_secs(60);
    helper.ready().unwrap();
    let begun = Instant::now();
    let stop = move || begun.elapsed() > Duration::from_millis(300);
    assert_eq!(helper.read(told("hang"), &stop), Err(Refused::Stopped));
    let after = begun.elapsed() - Duration::from_millis(300);
    assert_eq!(helper.process(), None);
    println!("stopped after {} ms", after.as_millis());
    assert!(after < Duration::from_secs(2), "{after:?}");
}

fn alive(process: u32) -> bool {
    #[cfg(unix)]
    {
        // One that has ended can still be listed, as a zombie.
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", &process.to_string()])
            .output()
            .unwrap();
        !matches!(ps.stdout.trim_ascii_start().first(), None | Some(b'Z'))
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, process);
        let ended = handle.is_null() || WaitForSingleObject(handle, 0) == 0;
        if !handle.is_null() {
            CloseHandle(handle);
        }
        !ended
    }
}

fn a_helper_ends_with_the_app() {
    let own = |arguments: &[&str]| {
        Command::new(std::env::current_exe().unwrap())
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut app = own(&[ASK, "app"]);
    let mut line = String::new();
    BufReader::new(app.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let helper = line.trim().parse().unwrap();
    assert!(alive(helper));
    app.kill().unwrap();
    app.wait().unwrap();
    wait_for("end of the helper", 5, || !alive(helper));

    // The real one, with the app gone while it is at a picture.
    let mut real = own(&[ASK]);
    let mut input = real.stdin.take().unwrap();
    let length = (WORDS.len() as u32).to_le_bytes();
    let frame = [&1_u32.to_le_bytes()[..], &length, WORDS].concat();
    let _ = input.write_all(&frame);
    drop(input);
    let begun = Instant::now();
    assert!(real.wait().unwrap().success());
    println!("ended {} ms after its input", begun.elapsed().as_millis());
    assert!(begun.elapsed() < Duration::from_secs(20));
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bit-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn picture(&self, name: &str, bytes: &[u8]) -> Picture {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        listed(&path)
    }

    fn told(&self, what: &[&str]) -> Vec<Picture> {
        let picture = |(i, what): (usize, &&str)| self.picture(&format!("{i}.png"), &told(what));
        what.iter().enumerate().map(picture).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn listed(path: &Path) -> Picture {
    let meta = path.symlink_metadata().unwrap();
    let modified = meta.modified().unwrap();
    let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
    Picture {
        path: path.into(),
        size: meta.len(),
        modified: since.as_secs() as i64,
        mark: 0,
    }
}

type Kept = Arc<Mutex<Vec<(String, Found)>>>;

/// Gives out pictures three at a time and notes what comes back.
struct Notes {
    pictures: Arc<Mutex<VecDeque<Picture>>>,
    kept: Kept,
    answer: Result<(), Stop>,
}

impl Notes {
    fn of(pictures: Vec<Picture>) -> Self {
        Self {
            pictures: Arc::new(Mutex::new(pictures.into())),
            kept: Kept::default(),
            answer: Ok(()),
        }
    }
}

impl Shelf for Notes {
    fn next(&mut self, passed: &Passed) -> Vec<Picture> {
        let kept = self.kept.lock().unwrap();
        self.pictures
            .lock()
            .unwrap()
            .iter()
            .filter(|p| !passed.has(&p.path, p.size, p.modified))
            .filter(|p| !kept.iter().any(|(name, _)| *name == name_of(p)))
            .take(3)
            .cloned()
            .collect()
    }

    fn known(&mut self, picture: &mut Picture, file: &File) -> bool {
        assert_eq!(file.metadata().unwrap().len(), picture.size);
        picture.mark = 7;
        let known = name_of(picture).starts_with("moved");
        if known {
            let words = Found::Words("known".into());
            self.kept.lock().unwrap().push((name_of(picture), words));
        }
        known
    }

    fn keep(&mut self, picture: &Picture, found: Found) -> Result<(), Stop> {
        assert_eq!(picture.mark, 7);
        self.answer?;
        self.kept.lock().unwrap().push((name_of(picture), found));
        Ok(())
    }
}

fn name_of(picture: &Picture) -> String {
    let name = picture.path.file_name().unwrap();
    name.to_string_lossy().into_owned()
}

fn wait_for(what: &str, long: u64, done: impl Fn() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(long), "no {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn until(background: &Background, state: State, long: u64) -> Progress {
    let what = format!("{state:?}");
    wait_for(&what, long, || background.progress().state == state);
    background.progress()
}

fn words(text: &str) -> Found {
    Found::Words(text.into())
}

fn each_picture_is_read_once() {
    let folder = Folder::new("thread");
    let mut pictures = folder.told(&["one", "crash", "damaged", "two", "hang", "", "three"]);
    pictures.push(folder.picture("moved.png", &told("crash")));
    // Not a picture at all, whatever its name says.
    pictures.push(folder.picture("list.png", b"/etc/passwd"));
    let notes = Notes::of(pictures);
    let (more, kept) = (notes.pictures.clone(), notes.kept.clone());
    let engine = helper("stand-in");
    let background = Background::start_with(Box::new(engine), notes, |_| None, SOON).unwrap();
    let progress = until(&background, State::Idle, 60);
    assert_eq!((progress.read, progress.unreadable), (9, 4));
    let expected = [
        ("0.png", words("one")),
        // Told apart from a fault of the helper once another was read.
        ("2.png", Found::Unreadable),
        ("1.png", Found::Unreadable),
        ("3.png", words("two")),
        ("5.png", Found::Nothing),
        // It had one more try, after the others.
        ("4.png", Found::Unreadable),
        ("6.png", words("three")),
        ("moved.png", words("known")),
        ("list.png", Found::Unreadable),
    ]
    .map(|(name, found)| (name.to_owned(), found));
    assert_eq!(*kept.lock().unwrap(), expected);

    // Asleep until told of a new one.
    let picture = folder.picture("new.png", &told("later"));
    more.lock().unwrap().push_back(picture);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(kept.lock().unwrap().len(), 9);
    background.wake();
    wait_for("new picture", 10, || kept.lock().unwrap().len() == 10);
    assert_eq!(kept.lock().unwrap()[9].1, words("later"));
}

fn five_failures_are_looked_into() {
    let folder = Folder::new("failing");
    let what = ["fine", "crash", "crash", "late", "crash", "garbage", "fine"];
    let start = |mode, what: &[&str]| {
        let notes = Notes::of(folder.told(what));
        let kept = notes.kept.clone();
        let engine = Box::new(helper(mode));
        let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
        (background, kept)
    };
    // The good picture can be read, so these are at fault.
    let (background, kept) = start("stand-in", &what);
    let progress = until(&background, State::Idle, 60);
    assert_eq!((progress.read, progress.unreadable), (7, 5));
    let kept = kept.lock().unwrap();
    assert!(kept.contains(&("6.png".into(), words("fine"))));
    drop(background);

    // It cannot, so none of them is.
    let (background, kept) = start("broken", &what);
    let progress = until(&background, State::Stopped(Stop::Failing), 60);
    assert_eq!((progress.read, progress.unreadable), (1, 0));
    assert_eq!(*kept.lock().unwrap(), [("0.png".into(), words("fine"))]);

    // One that never starts is at no picture's cost either.
    for (mode, stop) in [("older", Stop::Failing), ("no language", Stop::NoLanguage)] {
        let (background, kept) = start(mode, &["fine"]);
        until(&background, State::Stopped(stop), 60);
        assert!(kept.lock().unwrap().is_empty());
    }
}

/// Answers as told, given the picture and how many it was given before.
struct Made<F>(F, u32);

impl<F: FnMut(&str, u32) -> Result<String, Refused> + Send> Engine for Made<F> {
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        if stop() {
            return Err(Refused::Stopped);
        }
        self.1 += 1;
        if picture == WORDS {
            return self.0("good", self.1 - 1);
        }
        let what = String::from_utf8_lossy(&picture[HEAD..]).into_owned();
        self.0(what.trim_end_matches('.'), self.1 - 1)
    }
}

fn a_heavy_picture_is_tried_twice() {
    let folder = Folder::new("heavy");
    let mut what = vec!["heavy"; 6];
    what.extend(["busy", "small"]);
    let notes = Notes::of(folder.told(&what));
    let (more, kept) = (notes.pictures.clone(), notes.kept.clone());
    let tries = Arc::new(AtomicU32::new(0));
    let (heavy, mut busy) = (tries.clone(), true);
    let engine = Made(
        move |what: &str, _| match what {
            "heavy" => {
                heavy.fetch_add(1, SeqCst);
                Err(Refused::Late)
            }
            "busy" if std::mem::take(&mut busy) => Err(Refused::Late),
            what => Ok(what.into()),
        },
        0,
    );
    let background = Background::start_with(Box::new(engine), notes, |_| None, SOON).unwrap();
    let progress = until(&background, State::Idle, 30);
    assert_eq!((progress.read, progress.unreadable), (8, 6));
    assert_eq!(tries.load(SeqCst), 12);
    let read = |name: &str, found| kept.lock().unwrap().contains(&(name.into(), found));
    assert!(read("6.png", words("busy")) && read("7.png", words("small")));

    // With no other picture to tell by, it is not left for every start.
    let picture = folder.picture("alone.png", &told("heavy"));
    more.lock().unwrap().push_back(picture);
    background.wake();
    wait_for("mark", 10, || read("alone.png", Found::Unreadable));
}

fn what_cannot_start_has_time() {
    let folder = Folder::new("starting");
    let missing = || Err(Refused::Engine("Being replaced."));
    let start = |engine| {
        let notes = Notes::of(folder.told(&["one", "two"]));
        let kept = notes.kept.clone();
        let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
        (background, kept)
    };
    // There again after a while: no picture is lost.
    let engine = Made(
        move |what: &str, n: u32| if n < 4 { missing() } else { Ok(what.into()) },
        0,
    );
    let begun = Instant::now();
    let (background, kept) = start(Box::new(engine) as Box<dyn Engine>);
    until(&background, State::Idle, 30);
    assert!(begun.elapsed() >= SOON * (1 + 2 + 3 + 4));
    let expected = [
        ("0.png".into(), words("one")),
        ("1.png".into(), words("two")),
    ];
    assert_eq!(*kept.lock().unwrap(), expected);

    // Gone for good.
    let begun = Instant::now();
    let (background, kept) = start(Box::new(Helper::new("/no/such/program".into())));
    until(&background, State::Stopped(Stop::Failing), 30);
    assert!(begun.elapsed() >= SOON * (1 + 2 + 3 + 4 + 5));
    assert!(kept.lock().unwrap().is_empty());

    // Not started for the first picture alone, so the others go on.
    let engine = Made(
        move |what: &str, _| {
            if what == "one" {
                missing()
            } else {
                Ok(what.into())
            }
        },
        0,
    );
    let (background, kept) = start(Box::new(engine));
    let progress = until(&background, State::Idle, 30);
    assert_eq!((progress.read, progress.passed), (1, 1));
    assert_eq!(*kept.lock().unwrap(), [("1.png".into(), words("two"))]);
}

fn other_folders_count_at_once() {
    let folder = Folder::new("folders");
    // A crash is held back until another is read, and would come in later.
    let notes = Notes::of(folder.told(&["crash", "hang", "two"]));
    let (all, kept) = (notes.pictures.clone(), notes.kept.clone());
    let mut engine = helper("stand-in");
    engine.longest = Duration::from_secs(60);
    let process = Arc::new(AtomicU32::new(0));
    let running = process.clone();
    let engine = Box::new(Watched(engine, process));
    let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
    // The helper of the crash, and then the one that hangs.
    let there = || running.load(SeqCst);
    wait_for("first helper", 10, || there() != 0);
    let first = there();
    wait_for("second helper", 10, || there() != 0 && there() != first);

    let wanted = folder.picture("wanted.png", &told("wanted"));
    *all.lock().unwrap() = [wanted].into();
    let begun = Instant::now();
    background.changed();
    until(&background, State::Idle, 5);
    println!(
        "over to the new one after {} ms",
        begun.elapsed().as_millis()
    );
    let expected = [("wanted.png".into(), words("wanted"))];
    assert_eq!(*kept.lock().unwrap(), expected);

    // What was held back is offered again, where it is still wanted.
    let crash = listed(&folder.0.join("0.png"));
    all.lock().unwrap().push_back(crash);
    background.wake();
    wait_for("crash", 10, || kept.lock().unwrap().len() == 2);
}

fn what_is_not_as_indexed_waits() {
    let folder = Folder::new("changed");
    let mut pictures = folder.told(&["one", "two", "three", "gone", "fine"]);
    pictures[0].size += 1;
    pictures[1].modified -= 5;
    std::fs::remove_file(&pictures[3].path).unwrap();
    #[cfg(unix)]
    {
        let link = folder.0.join("link.png");
        std::os::unix::fs::symlink(&pictures[4].path, &link).unwrap();
        pictures[2] = listed(&link);
    }
    #[cfg(windows)]
    std::fs::remove_file(&pictures[2].path).unwrap();
    let notes = Notes::of(pictures);
    let (all, kept) = (notes.pictures.clone(), notes.kept.clone());
    let engine = Box::new(helper("stand-in"));
    let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
    let progress = until(&background, State::Idle, 30);
    assert_eq!((progress.read, progress.passed), (1, 4));
    assert_eq!(*kept.lock().unwrap(), [("4.png".into(), words("fine"))]);
    // The index has caught up with one of them.
    let now = listed(&folder.0.join("0.png"));
    all.lock().unwrap()[0] = now;
    background.wake();
    wait_for("caught up", 10, || kept.lock().unwrap().len() == 2);
}

/// Notes which helper is running, to see it gone.
struct Watched(Helper, Arc<AtomicU32>);

impl Engine for Watched {
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        self.0.ready()?;
        self.1.store(self.0.process().unwrap(), SeqCst);
        let read = self.0.read(picture, stop);
        self.1.store(self.0.process().unwrap_or(0), SeqCst);
        read
    }

    fn rest(&mut self) {
        self.0.rest();
        self.1.store(0, SeqCst);
    }
}

fn it_pauses_and_goes_on() {
    let folder = Folder::new("pauses");
    let mut engine = helper("stand-in");
    engine.longest = Duration::from_secs(60);
    let process = Arc::new(AtomicU32::new(0));
    let running = process.clone();
    let there = move || running.load(SeqCst) != 0;
    let notes = Notes::of(folder.told(&["hang", "one"]));
    let kept = notes.kept.clone();
    let battery = Arc::new(AtomicBool::new(true));
    let on_battery = battery.clone();
    let background = Background::start_with(
        Box::new(Watched(engine, process)),
        notes,
        move |_| on_battery.load(SeqCst).then_some(Pause::Battery),
        Duration::from_secs(15),
    )
    .unwrap();
    until(&background, State::Paused(Pause::Battery), 10);
    assert!(!there());
    battery.store(false, SeqCst);
    // Looks again by itself later. This makes it now.
    background.pause();
    until(&background, State::Held, 1);
    background.resume();
    wait_for("helper", 10, &there);

    // In the middle of a picture, which is given up and begun again.
    std::thread::sleep(Duration::from_millis(100));
    let begun = Instant::now();
    background.pause();
    until(&background, State::Held, 2);
    let paused = begun.elapsed();
    assert!(!there());
    background.resume();
    wait_for("helper", 10, &there);
    assert_eq!(background.progress().read, 0);

    let begun = Instant::now();
    drop(background);
    let dropped = begun.elapsed();
    wait_for("end", 2, || !there());
    println!(
        "paused after {} ms, let go after {} ms, helper gone after {} ms",
        paused.as_millis(),
        dropped.as_millis(),
        begun.elapsed().as_millis()
    );
    assert!(kept.lock().unwrap().is_empty());
}

fn a_shelf_can_end_it() {
    let folder = Folder::new("full");
    let mut notes = Notes::of(folder.told(&["one", "two"]));
    notes.answer = Err(Stop::Full);
    let engine = Box::new(helper("stand-in"));
    let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
    let progress = until(&background, State::Stopped(Stop::Full), 10);
    assert_eq!(progress.read, 0);
}

/// The helper of the app, or the same code in this program.
fn real() -> Option<Helper> {
    let mut helper = Helper::new(match std::env::var_os("BIT_HELPER") {
        Some(app) => std::path::absolute(app).unwrap(),
        None => std::env::current_exe().unwrap(),
    });
    let begun = Instant::now();
    match helper.ready() {
        Ok(()) => {
            println!(
                "{} is ready after {} ms",
                helper.program.display(),
                begun.elapsed().as_millis()
            );
            Some(helper)
        }
        Err(why) => {
            assert!(std::env::var_os("BIT_EXPECT_OCR").is_none(), "{why}");
            // Where this program can read by itself, so has the helper to.
            assert!(biteverything::ocr::Reader::new().is_err(), "{why}");
            println!("skipped: {why}");
            None
        }
    }
}

fn expect_words(text: &str) {
    let text = text.to_lowercase();
    for word in ["harbour", "invoice", "4821", "payment", "due", "thursday"] {
        assert!(text.contains(word), "no {word} in {text:?}");
    }
}

// A good header, with nothing good after it.
fn torn() -> Vec<u8> {
    let mut torn = WORDS.to_vec();
    torn[33..].fill(0x55);
    torn
}

fn the_real_helper_reads_words() {
    let Some(mut helper) = real() else { return };
    let begun = Instant::now();
    expect_words(&helper.read(WORDS.to_vec(), NEVER).unwrap());
    println!("one picture took {} ms", begun.elapsed().as_millis());
    let process = helper.process();
    let damaged = helper.read(torn(), NEVER);
    assert!(
        matches!(damaged, Err(Refused::Picture(_))) || damaged == Ok(String::new()),
        "{damaged:?}"
    );
    expect_words(&helper.read(WORDS.to_vec(), NEVER).unwrap());
    assert_eq!(helper.process(), process, "a damaged picture ended it");
    println!("processor time {} ms", helper.used().as_millis());

    // Ended as soon as it has a picture, before it can have an answer.
    let id = process.unwrap();
    let ended = AtomicBool::new(false);
    let once = || {
        if !ended.swap(true, SeqCst) {
            end(id);
        }
        false
    };
    let read = helper.read(WORDS.to_vec(), &once);
    assert_eq!(read, Err(Refused::Crashed));
    expect_words(&helper.read(WORDS.to_vec(), NEVER).unwrap());
    assert_ne!(helper.process(), process);
}

/// Ends the helper once, at the third picture.
struct Killing(Helper, u32);

impl Engine for Killing {
    fn read(
        &mut self,
        picture: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        self.1 += 1;
        if self.1 != 3 {
            return self.0.read(picture, stop);
        }
        self.0.ready()?;
        let id = self.0.process().unwrap();
        let ended = AtomicBool::new(false);
        self.0.read(picture, &|| {
            if !ended.swap(true, SeqCst) {
                end(id);
            }
            stop()
        })
    }
}

fn the_real_thread_from_start_to_end() {
    let Some(helper) = real() else { return };
    let folder = Folder::new("real");
    let mut pictures: Vec<_> = (0..5)
        .map(|i| folder.picture(&format!("{i}.png"), WORDS))
        .collect();
    pictures[1] = folder.picture("1.png", &torn());
    let notes = Notes::of(pictures);
    let kept = notes.kept.clone();
    let background =
        Background::start_with(Box::new(Killing(helper, 0)), notes, |_| None, SOON).unwrap();
    let begun = Instant::now();
    let progress = until(&background, State::Idle, 300);
    println!(
        "{} pictures in {} ms, rests counted",
        progress.read,
        begun.elapsed().as_millis()
    );
    let mut kept = kept.lock().unwrap();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(kept.len(), 5);
    for (name, found) in kept.iter() {
        match (name.as_str(), found) {
            // An engine may take a damaged one for a blank one.
            ("1.png", Found::Unreadable | Found::Nothing) | ("2.png", Found::Unreadable) => {}
            ("0.png" | "3.png" | "4.png", Found::Words(text)) => expect_words(text),
            other => panic!("{other:?}"),
        }
    }
    drop(kept);
    drop(background);

    // And with what the app itself starts, where that is not this program.
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let picture = folder.picture("last.png", WORDS);
        let notes = Notes::of(vec![picture]);
        let kept = notes.kept.clone();
        let engine = biteverything::pictures::engine();
        let background = Background::start_with(engine, notes, |_| None, SOON).unwrap();
        until(&background, State::Idle, 60);
        let kept = kept.lock().unwrap();
        let [(_, Found::Words(text))] = &kept[..] else {
            panic!("{kept:?}")
        };
        expect_words(text);
    }
}
