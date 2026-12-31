//! Plain words looked for inside files and in the words read in pictures.
use biteverything::{
    folders::Folders,
    index::{Directory, Kind, Snapshot},
    pictures::words::{Found, Words},
    search::{Query, Results, Sort},
    share,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

// A folder of its own, gone with the test. Windows and macOS keep their
// temporary one where programs keep files, and there no file is looked into.
struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let place = match cfg!(any(windows, target_os = "macos")) {
            true => PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
            false => std::env::temp_dir(),
        };
        let folder = place.join(format!("bit-inside-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self(biteverything::index::real(&folder))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Files with what is in each and its time, written and indexed.
struct Files {
    root: PathBuf,
    all: Vec<(PathBuf, Vec<u8>, i64)>,
}

impl Files {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            all: vec![],
        }
    }

    fn put(&mut self, path: &str, data: impl AsRef<[u8]>) -> &mut Self {
        let time = self.all.len() as i64 + 1;
        // Joined part by part, so that it is written as the index has it on
        // Windows too.
        let (path, data) = (
            path.split('/')
                .fold(self.root.clone(), |p, part| p.join(part)),
            data.as_ref().to_vec(),
        );
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &data).unwrap();
        self.all.push((path, data, time));
        self
    }

    fn index(&self) -> Arc<Snapshot> {
        let folders: BTreeSet<&Path> = self.all.iter().map(|f| f.0.parent().unwrap()).collect();
        let mut dirs = vec![];
        for folder in folders {
            let mut dir = Directory::new(Arc::from(folder));
            for (path, data, time) in &self.all {
                if path.parent() == Some(folder) {
                    let name = path.file_name().unwrap().to_str().unwrap();
                    dir.push(name, false, data.len() as u64, *time);
                }
            }
            dirs.push(dir);
        }
        Arc::new(Snapshot::from_dirs(dirs))
    }
}

fn inside(text: &str) -> Query {
    Query {
        text: text.into(),
        inside: true,
        ..Query::default()
    }
}

fn run(q: &Query, data: &Arc<Snapshot>) -> Results {
    q.search(data.clone(), || false).unwrap()
}

// Names of the rows, those found inside with a star.
fn rows(r: &Results) -> Vec<String> {
    let name = |i: usize| {
        let path = r.path(i);
        let star = if r.is_inside(i) { "*" } else { "" };
        format!("{}{star}", path.file_name().unwrap().to_string_lossy())
    };
    (0..r.hits.len()).map(name).collect()
}

// Rows by their paths, and whether each was found inside.
type Rows = Vec<(PathBuf, bool)>;

fn paths(r: &Results) -> Rows {
    let row = |i| (r.path(i), r.is_inside(i));
    (0..r.hits.len()).map(row).collect()
}

fn words(folder: &Path, pictures: &[(&Path, u64, i64, Found)]) -> Arc<Words> {
    let words = Words::open(&folder.join("pictures.bin")).unwrap();
    for (path, size, time, found) in pictures {
        assert!(words.add(path, *size, *time, None, *found).unwrap());
    }
    Arc::new(words)
}

#[test]
fn what_is_only_inside_comes_after_the_names() {
    let t = Temp::new("after");
    let mut files = Files::new(&t.0);
    files
        .put("budget.txt", "nothing")
        .put("old notes.txt", "the Budget of 2025")
        .put("budget plan.txt", "budget")
        .put("new notes.md", "a budget")
        .put("draft notes.md", "a budget")
        .put("film.mp4", "budget")
        .put("photo.jpg", "budget")
        .put("data.bin", "budget")
        .put("main.rs", "let budget = 1;")
        .put("readme", "budget")
        .put("empty.txt", "");
    let data = files.index();
    let names = run(
        &Query {
            inside: false,
            ..inside("budget")
        },
        &data,
    );
    assert_eq!(rows(&names), ["budget.txt", "budget plan.txt"]);
    assert_eq!((names.found_inside(), names.cut_short()), (0, false));
    let all = run(&inside("budget"), &data);
    let late = ["readme*", "main.rs*", "draft notes.md*", "new notes.md*"];
    let want = [
        &["budget.txt", "budget plan.txt"],
        &late[..],
        &["old notes.txt*"],
    ]
    .concat();
    assert_eq!(rows(&all), want);
    assert_eq!((all.total, all.found_inside()), (7, 5));
    assert!(!all.partial && !all.cut_short());
    // Words left out are of names alone, and every other filter holds.
    let found = |text: &str| rows(&run(&inside(text), &data)).join(" ");
    assert_eq!(
        found("budget -draft -the"),
        "budget.txt budget plan.txt readme* main.rs* new notes.md* old notes.txt*"
    );
    assert_eq!(found("budget ext:md"), "draft notes.md* new notes.md*");
    assert_eq!(found("budget -ext:md,txt"), "readme* main.rs*");
    assert_eq!(found("budget size:>9b"), "main.rs* old notes.txt*");
    assert_eq!(found("folder:budget"), "");
    // Each word by the name or inside, at least one of them inside.
    assert_eq!(
        found("budget notes"),
        "draft notes.md* new notes.md* old notes.txt*"
    );
    assert_eq!(found("budget notes 25"), "old notes.txt*");
    assert_eq!(found("\"budget of\""), "old notes.txt*");
    assert_eq!(found("2025|main"), "main.rs old notes.txt*");
    // Not for a letter or two, a pattern, or beside `content:`.
    assert_eq!(found("25"), "");
    assert_eq!(found("2025*"), "");
    assert_eq!(found("*2025*"), "");
    assert_eq!(found("regex:2025"), "");
    assert_eq!(found("draft content:budget"), "draft notes.md");
    assert_eq!(found("notes ext:txt,"), "old notes.txt");
    // Only text there is no name for is as long as it has to be.
    let kind = |kind| Query {
        kind: Some(kind),
        ..inside("budget")
    };
    assert_eq!(rows(&run(&kind(Kind::Code), &data)), ["main.rs*"]);
    assert!(rows(&run(&kind(Kind::Image), &data)).is_empty());
    // In every order the names stay before.
    for (sort, descending, want) in [
        (Sort::Name, false, "draft main new old readme"),
        (Sort::Name, true, "readme old new main draft"),
        (Sort::Modified, false, "old new draft main readme"),
        (Sort::Size, true, "old main draft new readme"),
        (Sort::Location, false, "draft main new old readme"),
    ] {
        let q = Query {
            sort,
            descending,
            ..inside("budget")
        };
        let (with, without) = (run(&q, &data), Query { inside: false, ..q });
        let without = run(&without, &data);
        assert_eq!(rows(&with)[..2], rows(&without));
        let late: Vec<_> = rows(&with)[2..]
            .iter()
            .map(|n| n.split([' ', '.', '*']).next().unwrap().to_owned())
            .collect();
        assert_eq!(late.join(" "), want, "{sort:?} {descending}");
    }
}

#[test]
fn files_of_programs_are_not_looked_into() {
    let t = Temp::new("noisy");
    let mut files = Files::new(&t.0);
    for path in [
        "a/x1.txt",
        "a/.git/x2.txt",
        "a/node_modules/b/x3.js",
        "a/Cache/x4.txt",
        "go/vendor/lib/x5.go",
        "sales/vendor/x6.txt",
        "a/target/debug/x7.txt",
        "a/target/doc/x8.txt",
    ] {
        files.put(path, "the budget");
    }
    files.put("go/go.mod", "module");
    let data = files.index();
    let mut found = rows(&run(&inside("budget"), &data));
    found.sort();
    assert_eq!(found, ["x1.txt*", "x6.txt*", "x8.txt*"]);
    // Asked for by `content:`, all of them are.
    assert_eq!(run(&inside("content:budget"), &data).total, 8);
    // Nor where a caller may not look.
    let q = Query {
        within: vec![t.0.join("sales")],
        ..inside("budget")
    };
    assert_eq!(rows(&run(&q, &data)), ["x6.txt*"]);
    let q = Query {
        scope: Some(t.0.join("a/target")),
        ..inside("budget")
    };
    assert_eq!(rows(&run(&q, &data)), ["x8.txt*"]);
}

#[test]
fn a_picture_that_was_read_is_judged_by_its_words() {
    let t = Temp::new("pictures");
    let mut files = Files::new(&t.0);
    files
        .put("a.png", "raw bytes harbour")
        .put("b.png", "raw bytes harbour")
        .put("c.png", "raw bytes harbour")
        .put("d.png", "raw bytes harbour")
        .put("notes.txt", "the invoice")
        .put("e invoice.png", "");
    let data = files.index();
    let size = files.all[0].1.len() as u64;
    let path = |i: usize| &*files.all[i].0;
    let long = "x ".repeat(8000) + "far end";
    let kept = words(
        &t.0,
        &[
            (
                path(0),
                size,
                1,
                Found::Words("Your INVOICE\nR\u{e9}sum\u{e9} don\u{2019}t"),
            ),
            (path(1), size, 2, Found::Nothing),
            // As it was before it changed.
            (path(2), size, 9, Found::Words("an invoice")),
            (path(5), 0, 6, Found::Words(&long)),
        ],
    );
    let with = |text: &str, pictures, inside| Query {
        text: text.into(),
        words: Some(kept.clone()),
        pictures,
        inside,
        ..Query::default()
    };
    let content = |text: &str| {
        let mut all = rows(&run(&with(text, false, false), &data));
        all.sort();
        all.join(" ")
    };
    assert_eq!(content("content:invoice"), "a.png notes.txt");
    assert_eq!(content("content:\"r\u{c9}SUM\u{c9} don't\""), "a.png");
    assert_eq!(content("content:resume"), "");
    assert_eq!(content("content:\"x far\""), "e invoice.png");
    // The bytes of a picture that was read no longer count.
    assert_eq!(content("content:harbour"), "c.png d.png");
    assert_eq!(
        content("-content:harbour ext:png"),
        "a.png b.png e invoice.png"
    );
    assert_eq!(
        content("content:harbour|content:invoice"),
        "a.png c.png d.png notes.txt"
    );
    // Without the words it is as it was.
    let bare = |text: &str| {
        run(
            &Query {
                words: None,
                ..with(text, true, false)
            },
            &data,
        )
    };
    assert_eq!(bare("content:harbour").total, 4);
    assert_eq!(bare("invoice").total, 1);
    // Plain words, by what is switched on.
    let plain = |text: &str, p, i| rows(&run(&with(text, p, i), &data)).join(" ");
    assert_eq!(plain("invoice", false, false), "e invoice.png");
    assert_eq!(plain("invoice", true, false), "e invoice.png a.png*");
    assert_eq!(plain("invoice", false, true), "e invoice.png notes.txt*");
    assert_eq!(
        plain("invoice", true, true),
        "e invoice.png notes.txt* a.png*"
    );
    assert_eq!(plain("harbour", true, true), "");
    assert_eq!(plain("invoice far", true, true), "e invoice.png*");
    assert_eq!(plain("sum\u{e9}", true, false), "a.png*");
    // The pictures need not be there for that.
    fs::remove_file(path(0)).unwrap();
    assert_eq!(plain("invoice", true, false), "e invoice.png a.png*");
    // Words that came or went since are not taken for what they were.
    let q = with("content:invoice", false, false);
    let p = with("invoice", true, false);
    let (first, late) = (run(&q, &data), run(&p, &data));
    std::thread::sleep(Duration::from_millis(4100));
    kept.add(path(3), size, 4, None, Found::Words("invoice"))
        .unwrap();
    let after = q.follow(&q, &first, data.clone(), || false).unwrap();
    assert_eq!(after.total, first.total + 1);
    let next = Arc::new(Snapshot::from_dirs(data.listings()));
    let after = p.follow(&p, &late, next, || false).unwrap();
    assert_eq!(rows(&after), ["e invoice.png", "d.png*", "a.png*"]);
    kept.forget().unwrap();
    assert_eq!(content("content:invoice"), "notes.txt");
}

#[test]
fn another_program_never_gets_what_was_not_asked_for() {
    let t = Temp::new("share");
    let mut files = Files::new(&t.0);
    files.put("a.png", "raw").put("b.txt", "the invoice");
    let data = files.index();
    let request = share::Request {
        text: "invoice".into(),
        limit: 10,
        contents: true,
        ..Default::default()
    };
    assert_eq!(share::answer(&data, &[], &request).total, 0);
    let q = Query::default();
    assert!(q.words.is_none() && !q.inside && !q.pictures);
}

#[test]
fn the_apps_own_files_hold_nothing() {
    let t = Temp::new("own");
    let mut files = Files::new(&t.0);
    let own = b"BitEvWrd\0 the invoice caf\xc3\xa9 %PDF- <b>in</b>voices";
    for name in [
        "pictures.bin",
        "copy.txt",
        "copy.html",
        "copy.eml",
        "copy.pdf",
    ] {
        files.put(name, own);
    }
    files.put("index.bin", b"BitEvIdx the invoice caf\xc3\xa9");
    files.put("other.bin", b"BitEv the invoice caf\xc3\xa9");
    let data = files.index();
    for text in [
        "content:invoice",
        "content:caf\u{e9}",
        "content:\"the invoice\"",
    ] {
        assert_eq!(rows(&run(&inside(text), &data)), ["other.bin"], "{text}");
    }
    assert_eq!(run(&inside("invoice"), &data).total, 0);
}

#[test]
fn names_come_at_once_and_what_is_found_later_moves_none() {
    let t = Temp::new("live");
    let mut files = Files::new(&t.0);
    for i in 0..300 {
        files.put(&format!("budget {i}.txt"), "nothing");
        files.put(
            &format!("notes {i}.txt"),
            format!("{} budget", "x".repeat(300_000 / (1 + i))),
        );
    }
    let data = files.index();
    for limit in [100, 2000] {
        let q = Query {
            limit,
            ..inside("budget")
        };
        let names = run(
            &Query {
                inside: false,
                ..q.clone()
            },
            &data,
        );
        let mut pages: Vec<(bool, usize, Rows)> = vec![];
        let end = q
            .search_live(None, data.clone(), || false, &mut |r| {
                pages.push((r.partial, r.total, paths(&r)));
            })
            .unwrap();
        // The names by themselves, before any file was looked into.
        assert_eq!(pages[0], (true, 300, paths(&names)));
        let mut before = vec![];
        for (partial, total, page) in &pages {
            assert!(partial);
            assert_eq!(page[..names.hits.len()], paths(&names));
            let late = page.len() - names.hits.len();
            assert_eq!(late, if limit == 100 { 0 } else { total - 300 });
            // Nothing that was shown goes, so nothing chosen is lost.
            assert!(before.iter().all(|row| page.contains(row)));
            before = page.clone();
        }
        assert_eq!(
            (end.total, end.found_inside(), end.partial),
            (600, 300, false)
        );
        assert_eq!(paths(&end)[..names.hits.len()], paths(&names));
        // The page filled on, and turned around: the same files each time,
        // though by now there is nothing in them.
        if limit == 100 {
            let wipe = files.all.iter().step_by(2).skip(200);
            wipe.for_each(|f| fs::write(&f.0, "").unwrap());
            for (limit, sort) in [(200, Sort::Best), (400, Sort::Best), (400, Sort::Name)] {
                let more = Query {
                    limit,
                    sort,
                    ..q.clone()
                };
                let mut shown = 0;
                let r = more
                    .search_live(
                        Some((&q, &end.basis())),
                        data.clone(),
                        || false,
                        &mut |_| shown += 1,
                    )
                    .unwrap();
                assert_eq!((r.total, shown), (600, 0));
                assert_eq!(r.hits.len(), if limit == 200 { 200 } else { 600 });
                let late: Vec<_> = rows(&r).split_off(300.min(r.hits.len()));
                assert!(late.iter().all(|n| n.ends_with('*')));
                assert!(sort != Sort::Name || late.is_sorted());
            }
            // The switch turned off again: names alone.
            let off = Query {
                inside: false,
                ..q.clone()
            };
            let r = off.follow(&q, &end, data.clone(), || false).unwrap();
            assert_eq!((r.total, paths(&r)), (300, paths(&names)));
        }
    }
    // Only the count asked for.
    let none = run(
        &Query {
            limit: 0,
            ..inside("budget")
        },
        &data,
    );
    assert!(none.hits.is_empty() && none.total >= 300);
}

#[test]
fn the_next_letter_ends_it_before_a_file_is_opened() {
    let t = Temp::new("cancel");
    let mut files = Files::new(&t.0);
    for i in 0..40 {
        files.put(&format!("f{i}.txt"), vec![b'x'; 8 << 20]);
    }
    let data = files.index();
    // In the pause, and while files are read.
    for (wait, live) in [
        (20, true),
        (100, true),
        (170, true),
        (5, false),
        (20, false),
    ] {
        let stop = AtomicBool::new(false);
        let took = std::thread::scope(|s| {
            let search = s.spawn(|| {
                let q = inside("absent word");
                let stop = || stop.load(SeqCst);
                let r = match live {
                    true => q.search_live(None, data.clone(), stop, &mut |_| {}),
                    false => q.search(data.clone(), stop),
                };
                (r.is_none(), Instant::now())
            });
            std::thread::sleep(Duration::from_millis(wait));
            let began = Instant::now();
            stop.store(true, SeqCst);
            let (ended, at) = search.join().unwrap();
            assert!(ended, "it was done within {wait} ms");
            at.saturating_duration_since(began)
        });
        assert!(took < Duration::from_millis(500), "{took:?}");
    }
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

// Every query the slow way: each file by itself, by what the rules say.
#[test]
fn it_finds_what_looking_at_each_file_in_turn_does() {
    const WORDS: &[&str] = &[
        "tax",
        "taxes",
        "ta",
        "budget",
        "budgets",
        "bud",
        "20",
        "2026",
        "\u{e9}t\u{e9}",
        "\u{9810}\u{7b97}",
        "a",
        "note",
    ];
    let t = Temp::new("random");
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut files = Files::new(&t.0);
    for i in 0..400 {
        let folder = rng.one(&["one", "one/tax", "two", "two/.hid", "two/node_modules/p"]);
        let name = format!("{} {i} {}", rng.one(WORDS), rng.one(&["x", "tax", "note"]));
        let ending = rng.one(&["txt", "md", "rs", "log", "bin", "png", "png"]);
        let text: Vec<_> = (0..rng.below(5)).map(|_| rng.one(WORDS)).collect();
        files.put(
            &format!("{folder}/{name}.{ending}"),
            text.join("  ").to_uppercase(),
        );
    }
    let data = files.index();
    // Half of the pictures were read.
    let shown: Vec<Option<String>> = files
        .all
        .iter()
        .map(|f| f.0.extension().is_some_and(|e| e == "png"))
        .map(|p| (p && rng.below(2) == 0).then(|| format!("{} {}", rng.one(WORDS), rng.one(WORDS))))
        .collect();
    let kept: Vec<_> = files.all.iter().zip(&shown).collect();
    let kept: Vec<_> = kept
        .into_iter()
        .filter_map(|((path, data, time), w)| {
            Some((
                &**path,
                data.len() as u64,
                *time,
                Found::Words(w.as_deref()?),
            ))
        })
        .collect();
    let kept = words(&t.0, &kept);
    // A file as new as the search would be read each time.
    std::thread::sleep(Duration::from_millis(4100));
    // A group is one word or some of which one is enough.
    type Group = Vec<&'static str>;
    let long = |w: &str| w.chars().count() > 2 || !w.is_ascii();
    let looked = Cell::new(0);
    let slow = |q: &Query, groups: &[Group], not: &Option<&str>, ending: &Option<&str>| {
        let any_long = groups.iter().any(|g| g.len() == 1 && long(g[0]));
        let mut found = vec![];
        for ((path, data, _), words) in files.all.iter().zip(&shown) {
            let name = path.file_name().unwrap().to_str().unwrap();
            let above = path.parent().unwrap().to_str().unwrap();
            let kind = Kind::of(name);
            if not.is_some_and(|n| name.contains(n))
                || ending.is_some_and(|e| !name.ends_with(&format!(".{e}")))
                || q.scope.as_ref().is_some_and(|s| !path.starts_with(s))
                || q.kind.is_some_and(|k| k != kind)
            {
                continue;
            }
            let programs = above.contains(".hid") || above.contains("node_modules");
            let text = match kind {
                Kind::Image => words.clone().filter(|_| q.pictures),
                _ if name.ends_with(".bin") || programs || !q.inside => None,
                _ => Some(String::from_utf8(data.clone()).unwrap().to_lowercase()),
            };
            let named = |w: &&str| name.contains(*w);
            let held =
                |w: &&str| (any_long || long(w)) && text.as_ref().is_some_and(|t| t.contains(*w));
            if groups.iter().all(|g| g.iter().any(named)) {
                found.push((path.clone(), false));
            } else if groups.iter().all(|g| g.iter().any(|w| named(w) || held(w))) {
                looked.set(looked.get() + 1);
                found.push((path.clone(), true));
            }
        }
        found.sort();
        found
    };
    let mut last: Option<(Query, Results)> = None;
    for round in 0..1500 {
        let groups: Vec<Group> = (0..1 + rng.below(3))
            .map(|_| (0..1 + rng.below(4) / 3).map(|_| rng.one(WORDS)).collect())
            .collect();
        let not = (rng.below(4) == 0).then(|| rng.one(WORDS));
        let ending = (rng.below(4) == 0).then(|| rng.one(&["txt", "png", "rs"]));
        let mut text: Vec<String> = groups.iter().map(|g| g.join("|")).collect();
        text.extend(not.map(|n| format!("-{n}")));
        text.extend(ending.map(|e| format!("ext:{e}")));
        let mut q = Query {
            text: text.join(" "),
            words: Some(kept.clone()),
            inside: rng.below(4) > 0,
            pictures: rng.below(2) == 0,
            scope: (rng.below(5) == 0).then(|| t.0.join("one")),
            kind: (rng.below(6) == 0).then_some(Kind::Image),
            ..Query::default()
        };
        // As typed: often what the last one said, and more.
        let (mut groups, mut not, mut ending) = (groups, not, ending);
        if round % 2 == 1
            && let Some((was, _)) = &last
            && !was.text.contains(['-', ':'])
        {
            let more = rng.one(&["", "es", "s", " tax", " note", "6"]);
            q = Query {
                text: format!("{}{more}", was.text),
                ..was.clone()
            };
            // Only words the slow way knows.
            groups = q
                .text
                .split(' ')
                .map(|g| g.split('|').map(|w| &*w.to_owned().leak()).collect())
                .collect();
            (not, ending) = (None, None);
        }
        let want = slow(&q, &groups, &not, &ending);
        let fresh = run(&q, &data);
        let mut got = paths(&fresh);
        assert!(got.is_sorted_by_key(|r| r.1), "{}", q.text);
        got.sort();
        assert_eq!(got, want, "{} {} {}", q.text, q.inside, q.pictures);
        assert_eq!(fresh.total, want.len());
        // After another search it is the same rows in the same order, over
        // the same index and one that was made anew in part.
        if let Some((was, earlier)) = &last {
            let after = q.follow(was, earlier, data.clone(), || false).unwrap();
            assert_eq!(
                paths(&after),
                paths(&fresh),
                "{} after {}",
                q.text,
                was.text
            );
        }
        last = Some((q, fresh.basis()));
    }
    assert!(looked.get() > 5000, "{}", looked.get());
}

// Files are not read again for the next letter, unless they may tell more.
#[test]
fn a_longer_word_is_looked_for_where_the_shorter_one_was() {
    let t = Temp::new("longer");
    let mut files = Files::new(&t.0);
    for i in 0..60 {
        let text = ["a budget", "budgets", "nothing"][i % 3];
        files.put(&format!("f{i}.txt"), text);
    }
    // Found by its name at first, so never looked into, and not by the next.
    files.put("budg.txt", "budgets");
    let data = files.index();
    std::thread::sleep(Duration::from_millis(4100));
    let first = run(&inside("budg"), &data);
    assert_eq!((first.total, first.found_inside()), (41, 40));
    // One with nothing in it changes behind the back of the index, and its
    // time is put back. It is looked into again all the same.
    let path = &files.all[2].0;
    let time = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, "budgets").unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
    let next = inside("budgets").follow(&inside("budg"), &first, data.clone(), || false);
    let alone = run(&inside("budgets"), &data);
    assert_eq!(paths(&next.unwrap()), paths(&alone));
    let changed = if cfg!(unix) { 22 } else { alone.total };
    assert_eq!(alone.total, changed);
}

// A search that stands while the disk changes opens what changed and nothing
// else, and the names wait for none of it.
#[test]
fn a_standing_search_looks_again_only_at_what_changed() {
    let t = Temp::new("standing");
    let mut files = Files::new(&t.0);
    for i in 0..40 {
        let text = if i % 2 == 0 { "a budget" } else { "nothing" };
        files.put(&format!("a/f{i}.txt"), text);
        files.put(&format!("b/g{i}.txt"), text);
    }
    let q = inside("budget");
    let first = run(&q, &files.index());
    assert_eq!((first.total, first.owes(&q)), (40, false));
    // Behind the back of the index, which shows whether a file is opened.
    for (path, ..) in &files.all {
        fs::write(path, "changed").unwrap();
    }
    files.put("a/budget new.txt", "x");
    files.put("a/new.txt", "the budget");
    files.put("a/f1.txt", "now a budget");
    files.put("a/f2.txt", "no more");
    let last = |path: &str| files.all.iter().rposition(|f| f.0.ends_with(path));
    let all = files.all.iter().enumerate();
    let all = all.filter(|(i, f)| last(f.0.to_str().unwrap()) == Some(*i));
    let files = Files {
        root: t.0.clone(),
        all: all.map(|(_, f)| f.clone()).collect(),
    };
    let data = files.index();
    // The names, and what was found before, are there at once.
    let held = q.keep_up(&q, &first.basis(), data.clone(), false, || false);
    let held = held.unwrap();
    assert_eq!(rows(&held)[0], "budget new.txt");
    assert_eq!((held.total, held.found_inside()), (41, 40));
    assert!(held.owes(&q));
    // Then what is in the files that changed.
    let next = q.keep_up(&q, &held.basis(), data.clone(), true, || false);
    let next = next.unwrap();
    let mut late = rows(&next).split_off(1);
    late.sort();
    let mut want: Vec<_> = (0..40)
        .filter(|i| i % 2 == 0)
        .flat_map(|i| [format!("f{i}.txt*"), format!("g{i}.txt*")])
        .filter(|n| n != "f2.txt*")
        .chain(["f1.txt*".into(), "new.txt*".into()])
        .collect();
    want.sort();
    assert_eq!(late, want);
    assert!(!next.owes(&q) && !next.partial);
    // A file that is gone, with the search kept as it was.
    let fewer = Files {
        root: t.0.clone(),
        all: files.all[4..].to_vec(),
    };
    let r = q.keep_up(&q, &next.basis(), fewer.index(), false, || false);
    let r = r.unwrap();
    assert_eq!((r.total, r.owes(&q)), (next.total - 3, false));
    // Given up at once.
    let none = q.keep_up(&q, &held.basis(), data, true, || true);
    assert!(none.is_none());
}

#[test]
fn a_search_kept_up_finds_what_a_new_one_does() {
    const TEXTS: &[&str] = &["a budget", "nothing", "budgets of tax", "tax", ""];
    let t = Temp::new("kept");
    let mut r = Rng(0x1234_5678_9abc_def1);
    let (mut folders, mut held) = (Folders::default(), BTreeMap::<PathBuf, (u64, i64)>::new());
    let kept = words(&t.0, &[]);
    let places = ["", "one", "one/two", "three", "node_modules", "four"].map(|p| t.0.join(p));
    let list = |held: &BTreeMap<PathBuf, (u64, i64)>, folder: &Path| {
        let mut dir = Directory::new(Arc::from(folder));
        for (path, (size, time)) in held.range(folder.to_owned()..) {
            if path.parent() == Some(folder) {
                let name = path.file_name().unwrap().to_str().unwrap();
                dir.push(name, false, *size, *time);
            }
        }
        Arc::new(dir)
    };
    for p in &places {
        fs::create_dir_all(p).unwrap();
        folders.insert(list(&held, p));
    }
    let ask = |i: usize| Query {
        words: Some(kept.clone()),
        inside: i != 1,
        pictures: i > 0,
        limit: if i == 3 { 5 } else { 2000 },
        sort: if i == 2 { Sort::Name } else { Sort::Best },
        ..inside(if i == 4 { "budget -note" } else { "budget" })
    };
    let mut last: Vec<Option<Results>> = (0..5).map(|_| None).collect();
    let mut found = 0;
    for step in 0..400 {
        for _ in 0..1 + r.below(4) {
            let place = &places[r.below(places.len())];
            let ending = r.one(&["txt", "md", "bin", "png"]);
            let name = format!("{} {}.{ending}", r.one(&["note", "budget"]), r.below(12));
            let path = place.join(name);
            // Later than any before it.
            let time = step as i64 * 10 + 1;
            if r.below(4) == 0 {
                let _ = fs::remove_file(&path);
                held.remove(&path);
            } else {
                let text = r.one(TEXTS);
                fs::write(&path, text).unwrap();
                let entry = (text.len() as u64, time);
                held.insert(path.clone(), entry);
                if ending == "png" && r.below(3) > 0 {
                    let shown = Found::Words(r.one(TEXTS));
                    kept.add(&path, entry.0, entry.1, None, shown).unwrap();
                }
            }
            folders.insert(list(&held, place));
        }
        match r.below(12) {
            0..4 => folders.flush(),
            4 => folders.compact(),
            _ => {}
        }
        let data = Arc::new(Snapshot::of_view(folders.view()));
        for (i, last) in last.iter_mut().enumerate() {
            if r.below(3) == 0 {
                continue;
            }
            let q = ask(i);
            let fresh = run(&q, &data);
            let Some(before) = last.take() else {
                *last = Some(fresh.basis());
                continue;
            };
            assert!(q.keeps_up(&q, &before));
            let names = Query {
                inside: false,
                pictures: false,
                ..q.clone()
            };
            let names = run(&names, &data);
            let keep = |before: &Results, read| {
                q.keep_up(&q, before, data.clone(), read, || false).unwrap()
            };
            let mut now = keep(&before, r.below(2) == 0);
            for _ in 0..3 {
                let n = names.hits.len();
                assert_eq!(paths(&now)[..n], paths(&names)[..n], "{step} {i}");
                if !now.owes(&q) {
                    break;
                }
                now = keep(&now.basis(), true);
            }
            assert!(!now.owes(&q), "{step} {i}");
            assert_eq!(paths(&now), paths(&fresh), "{step} {i}");
            assert_eq!((now.total, now.partial), (fresh.total, false));
            assert_eq!(now.found_inside(), fresh.found_inside());
            found += now.found_inside();
            *last = Some(now.basis());
        }
    }
    assert!(found > 5000, "{found}");
}

#[test]
fn a_file_saved_twice_in_one_second_is_read_twice() {
    let t = Temp::new("twice");
    fs::create_dir_all(&t.0).unwrap();
    let file = t.0.join("note.txt");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    // As the index has it after either save: of one size and one second.
    let index = |text: &str| {
        fs::write(&file, text).unwrap();
        let mut dir = Directory::new(Arc::from(&*t.0));
        dir.push("note.txt", false, text.len() as u64, now);
        Arc::new(Snapshot::from_dirs(vec![dir]))
    };
    let q = inside("budget");
    let first = run(&q, &index("nothin"));
    assert_eq!(first.total, 0);
    let data = index("budget");
    let next = q.keep_up(&q, &first.basis(), data, true, || false).unwrap();
    assert_eq!((next.total, next.owes(&q)), (1, false));
}

#[test]
fn a_word_with_a_slash_is_a_path_or_text_in_a_file() {
    let t = Temp::new("slash");
    let mut files = Files::new(&t.0);
    files
        .put("notes/speed.txt", "it does 90 km/h")
        .put("notes/km/hour.txt", "nothing")
        .put("notes/other.txt", "km and h");
    let data = files.index();
    assert_eq!(
        rows(&run(&inside("km/h"), &data)),
        ["hour.txt", "speed.txt*"]
    );
    let plain = Query {
        inside: false,
        ..inside("km/h")
    };
    assert_eq!(rows(&run(&plain, &data)), ["hour.txt"]);
}
