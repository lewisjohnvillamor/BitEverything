//! Whatever is typed, however little of it is there yet, is answered. Words,
//! words left out and paths find what they say, as told by the text of each
//! path alone. BIT_ROUNDS sets how many times over it all is tried.
use biteverything::{
    index::{Directory, Snapshot, canonical, fold},
    search::{Query, Results},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{MAIN_SEPARATOR_STR, Path, PathBuf},
    sync::Arc,
};

struct Dice(u64);

impl Dice {
    fn new() -> Self {
        let seed = std::env::var("BIT_SEED").ok().and_then(|s| s.parse().ok());
        Self(seed.unwrap_or(0x9e37_79b9_7f4a_7c15))
    }
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.roll(of.len())]
    }
}

fn rounds() -> usize {
    let rounds = std::env::var("BIT_ROUNDS").ok();
    rounds.and_then(|r| r.parse().ok()).unwrap_or(1)
}

const FILES: &[&str] = &[
    "docs/",
    "docs/report -old.txt",
    "docs/report new.txt",
    "docs/report old.txt",
    "docs/report - old.txt",
    "docs/my report/",
    "docs/my report/old -new.txt",
    "docs/my report/Straße 12.txt",
    "docs/my report/docs/",
    "docs -old/",
    "docs -old/report.txt",
    "docs -old/new/",
    "docs -old/new/report (1).txt",
    "Maß/",
    "Maß/encyclopædia.txt",
    "Maß/mass.txt",
    "Maß/ß.txt",
    "Maß/æß/",
    "Maß/æß/old report.txt",
    "Maß/æß/caf\u{e9} İ.txt",
    "Maß/æß/cafe\u{301} new.txt",
    "report/",
    "report/a.txt",
    "report/!new.txt",
    "report/-old.txt",
    "report/\u{ac00}\u{b098}.txt",
];

struct Item {
    path: PathBuf,
    // The folder it is in, folded and with its slash, and its name.
    above: String,
    name: String,
    folder: bool,
    text: String,
}

fn home() -> PathBuf {
    PathBuf::from(if cfg!(windows) { r"C:\me" } else { "/me" })
}

// What is at these paths in `home`, and the same indexed.
fn indexed(home: &Path, text: impl Fn(&str) -> String) -> (Vec<Item>, Arc<Snapshot>) {
    let (mut items, mut dirs) = (vec![], BTreeMap::new());
    for typed in FILES {
        let path = typed.trim_end_matches('/');
        let path = path
            .split('/')
            .fold(home.to_owned(), |p, part| p.join(part));
        let (above, name) = (path.parent().unwrap(), path.file_name().unwrap());
        let (name, folder) = (name.to_str().unwrap(), typed.ends_with('/'));
        let text = if folder { String::new() } else { text(name) };
        dirs.entry(above.to_owned())
            .or_insert_with(|| Directory::new(Arc::from(above)))
            .push(name, folder, text.len() as u64, 1);
        items.push(Item {
            above: fold(&format!("{}{MAIN_SEPARATOR_STR}", above.display())),
            name: fold(name),
            folder,
            text: canonical(&text),
            path,
        });
    }
    let dirs = dirs.into_values().collect();
    (items, Arc::new(Snapshot::from_dirs(dirs)))
}

fn q(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

type Found = BTreeSet<PathBuf>;

fn paths(r: &Results) -> Found {
    assert_eq!(r.total, r.hits.len());
    (0..r.hits.len()).map(|i| r.path(i)).collect()
}

fn find(q: &Query, data: &Arc<Snapshot>) -> (Results, Found) {
    let r = q.search(data.clone(), || false).unwrap();
    let found = paths(&r);
    (r, found)
}

const SIGNS: &[&str] = &[
    "-", "!", "<", ">", "(", ")", "|", "\"", "/", "\\", " ", " ", "*", "?", ":", ".", ",", "a",
    "b", "old", "docs", "report", "\u{df}", "\u{e6}", "\u{130}", "\u{301}", "\u{ac00}", "\u{a0}",
    "file:", "folder:", "path:", "ext:txt", "size:", "1", "..", "regex:", "content:", "date:", "=",
    "C:\\", "[", "^",
];

#[test]
fn nothing_that_is_typed_breaks_a_search() {
    let (_, data) = indexed(&home(), |_| String::new());
    let mut dice = Dice::new();
    let made = |dice: &mut Dice| (0..3 + dice.roll(7)).map(|_| dice.pick(SIGNS)).collect();
    let mut all: Vec<Vec<&str>> = [
        "-<b",
        "-<a|b",
        "!<b",
        "a -<b",
        "a/b -<c",
        "a/b !(c|d",
        "docs -<old",
        "a/b -",
        "a/b <",
    ]
    .iter()
    .map(|text| text.split_inclusive(|_| true).collect())
    .collect();
    all.extend((0..300 * rounds()).map(|_| made(&mut dice)));
    for pieces in all {
        let mut text = String::new();
        let mut before: Option<(Query, Results, Found)> = None;
        for piece in pieces {
            text.push_str(piece);
            let now = q(&text);
            // Seen when a search breaks.
            print!("{text:?} ");
            now.loosely(data.clone(), || false);
            let inside = Query {
                inside: true,
                ..now.clone()
            };
            let (r, found) = find(&now, &data);
            if !now.reads_contents() {
                let (_, more) = find(&inside, &data);
                assert!(more.is_superset(&found), "{text:?}");
            }
            if let Some((was, earlier, had)) = &before {
                if now.narrows(was) {
                    assert!(found.is_subset(had), "{text:?} after {:?}", was.text);
                }
                let follows = now.follow(was, earlier, data.clone(), || false);
                assert_eq!(paths(&follows.unwrap()), found, "{text:?}");
                // As when a letter is taken away again.
                let back = was.follow(&now, &r, data.clone(), || false);
                assert_eq!(paths(&back.unwrap()), *had, "{:?}", was.text);
            }
            before = Some((now, r, found));
        }
        println!();
    }
}

type In = (bool, bool);
const NAMES: In = (false, false);

// A query as it is meant.
enum Meant {
    Word(String),
    Quoted(String),
    Out(Box<Meant>),
    Folder(String),
    // `<` and `>` around these.
    Group(Vec<Meant>),
    Either(Vec<Meant>),
}

const WORDS: &[&str] = &[
    "report",
    "rep",
    "old",
    "new",
    "docs",
    "my",
    "-",
    "(1)",
    "ma\u{df}",
    "mass",
    "\u{e6}",
    "\u{df}",
    "aedia",
    "s",
    "12",
    "caf\u{e9}",
    "old.txt",
    "txt",
    "i",
];
const PLACES: &[&str] = &[
    "docs/report",
    "docs/",
    "report/",
    "docs/my",
    "report/old",
    "/",
    "old/new",
    "-old/report",
    "\u{df}/\u{e6}",
    "mass/ae",
    "ma\u{df}/\u{e6}\u{df}/",
    "s/a",
    "report/-old",
    "report/!new",
];
const LONG: &[&str] = &[
    "docs/report -old.txt",
    "docs/report - old.txt",
    "docs/my report",
    "report -old",
    "docs -old/",
];

fn word(dice: &mut Dice) -> String {
    let word = match dice.roll(3) {
        0 => dice.pick(PLACES),
        _ => dice.pick(WORDS),
    };
    // On Windows one slash is as good as the other.
    match cfg!(windows) && dice.roll(2) == 0 {
        true => word.replace('/', "\\"),
        false => word.into(),
    }
}

fn meant(dice: &mut Dice, depth: usize) -> Meant {
    match dice.roll(if depth == 0 { 10 } else { 13 }) {
        0..6 => Meant::Word(match word(dice) {
            // A sign before a word leaves it out.
            w if w.len() > 1 && w.starts_with('-') => format!("x{w}"),
            w => w,
        }),
        6 => Meant::Quoted(dice.pick(LONG).into()),
        7 | 8 => Meant::Out(Box::new(match dice.roll(4) {
            0 => Meant::Quoted(dice.pick(LONG).into()),
            1 if depth > 0 => Meant::Group(several(dice, depth - 1)),
            _ => Meant::Word(word(dice)),
        })),
        9 => Meant::Folder(word(dice)),
        10 | 11 => Meant::Group(several(dice, depth - 1)),
        _ => Meant::Either((0..2).map(|_| meant(dice, 0)).collect()),
    }
}

fn several(dice: &mut Dice, depth: usize) -> Vec<Meant> {
    let mut all: Vec<_> = (0..1 + dice.roll(3)).map(|_| meant(dice, depth)).collect();
    if dice.roll(4) == 0 {
        // A path as it is pasted.
        let path = dice.pick(LONG).split(' ');
        all.extend(path.map(|w| match w.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => Meant::Out(Box::new(Meant::Word(rest.into()))),
            _ => Meant::Word(w.into()),
        }));
    }
    all
}

fn typed(all: &[Meant]) -> String {
    all.iter().map(Meant::typed).collect::<Vec<_>>().join(" ")
}

fn is_path(text: &str) -> bool {
    text.contains(std::path::is_separator)
}

// Whether it has the text in its name, or with a slash in its whole path.
fn has(i: &Item, text: &str, inside: bool) -> bool {
    let at = fold(&text.replace('/', MAIN_SEPARATOR_STR));
    let end = if i.folder { MAIN_SEPARATOR_STR } else { "" };
    match is_path(text) {
        true => format!("{}{}{end}", i.above, i.name).contains(&at),
        false => i.name.contains(&at),
    }
    .max(inside && i.text.contains(&canonical(text)))
}

impl Meant {
    fn typed(&self) -> String {
        match self {
            Meant::Word(w) => w.clone(),
            Meant::Quoted(w) => format!("\"{w}\""),
            Meant::Out(m) => format!("-{}", m.typed()),
            Meant::Folder(w) => format!("folder:{w}"),
            Meant::Group(all) => format!("<{}>", typed(all)),
            Meant::Either(all) => all.iter().map(Meant::typed).collect::<Vec<_>>().join("|"),
        }
    }

    // `inside` is where a word may be in the file too, and what it is once it
    // is turned around: what is left out is so by its name or path alone.
    fn finds(&self, i: &Item, inside: In) -> bool {
        match self {
            Meant::Word(w) | Meant::Quoted(w) => has(i, w, inside.0),
            Meant::Out(m) => !m.finds(i, (inside.1, inside.0)),
            Meant::Folder(w) => i.folder && has(i, w, inside.0),
            Meant::Group(all) => all_find(all, i, inside),
            Meant::Either(all) => all.iter().any(|m| m.finds(i, inside)),
        }
    }

    fn any(&self, is: &dyn Fn(&Meant) -> bool) -> bool {
        is(self)
            || match self {
                Meant::Out(m) => m.any(is),
                Meant::Group(all) | Meant::Either(all) => all.iter().any(|m| m.any(is)),
                _ => false,
            }
    }
}

// Words in a row are each there, or are one path with spaces in it.
fn all_find(all: &[Meant], i: &Item, inside: In) -> bool {
    let plain = |m: &Meant| matches!(m, Meant::Word(_));
    all.chunk_by(|a, b| plain(a) && plain(b)).all(|run| {
        let text = typed(run);
        run.iter().all(|m| m.finds(i, inside))
            || run.len() > 1 && is_path(&text) && has(i, &text, false)
    })
}

#[test]
fn words_left_out_and_paths_find_what_they_say() {
    let (items, data) = indexed(&home(), |_| String::new());
    let mut dice = Dice::new();
    let mut close = 0;
    for _ in 0..2000 * rounds() {
        let all = several(&mut dice, 2);
        let text = typed(&all);
        let want = |is: &dyn Fn(&Item) -> bool| -> Found {
            let found = items.iter().filter(|i| is(i));
            found.map(|i| i.path.clone()).collect()
        };
        let (_, found) = find(&q(&text), &data);
        assert_eq!(found, want(&|i| all_find(&all, i, NAMES)), "{text}");
        // Close matches, where each word may be in the folder's path.
        let grouped =
            |m: &Meant| matches!(m, Meant::Group(_) | Meant::Either(_) | Meant::Folder(_));
        let words = |m: &&Meant| matches!(m, Meant::Word(_) | Meant::Quoted(_));
        if found.is_empty()
            && !all.iter().any(|m| m.any(&grouped))
            && all.iter().filter(words).count() > 1
        {
            let r = q(&text).loosely(data.clone(), || false);
            let found = r.map(|r| paths(&r)).unwrap_or_default();
            let near = |i: &Item, m: &Meant| match m {
                Meant::Word(w) | Meant::Quoted(w) => {
                    let w = fold(&w.replace('/', MAIN_SEPARATOR_STR));
                    let head = w.rfind(MAIN_SEPARATOR_STR).map(|at| w.split_at(at + 1));
                    let own = match head {
                        Some((_, "")) => false,
                        Some((head, tail)) => i.above.ends_with(head) && i.name.starts_with(tail),
                        None => i.name.contains(&w),
                    };
                    (own, own || i.above.contains(&w))
                }
                m => (false, m.finds(i, NAMES)),
            };
            let want = want(&|i| {
                let near = |m| near(i, m);
                all.iter().any(|m| near(m).0) && all.iter().all(|m| near(m).1)
            });
            assert_eq!(found, want, "close to {text}");
            close += usize::from(!found.is_empty());
        }
    }
    assert!(close > 5, "{close}");
}

#[test]
fn words_left_out_and_paths_do_so_inside_files_too() {
    // Windows and macOS keep their temporary folder where programs keep files,
    // and there no file is looked into.
    let place = match cfg!(any(windows, target_os = "macos")) {
        true => PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
        false => std::env::temp_dir(),
    };
    let place = place.join(format!("bit-typed-{}", std::process::id()));
    fs::create_dir_all(&place).unwrap();
    let home = biteverything::index::real(&place);
    let texts = [
        "report of the old docs/report",
        "new report",
        "ma\u{df} old",
        "nothing",
    ];
    let (items, data) = indexed(&home, |name| texts[name.len() % texts.len()].into());
    for (i, typed) in items.iter().zip(FILES) {
        fs::create_dir_all(i.path.parent().unwrap()).unwrap();
        match typed.ends_with('/') {
            true => fs::create_dir_all(&i.path).unwrap(),
            false => {
                let name = i.path.file_name().unwrap().to_str().unwrap();
                fs::write(&i.path, texts[name.len() % texts.len()]).unwrap()
            }
        }
    }
    let mut dice = Dice::new();
    for _ in 0..200 * rounds() {
        let mut all = several(&mut dice, 2);
        // Long enough to tell a file by, so that all are looked for in it.
        all.push(Meant::Quoted(dice.pick(&["report", "old", "docs"]).into()));
        let text = typed(&all);
        let query = Query {
            inside: true,
            ..q(&text)
        };
        let want: Found = items
            .iter()
            .filter(|i| all_find(&all, i, (true, false)))
            .map(|i| i.path.clone())
            .collect();
        assert_eq!(find(&query, &data).1, want, "{text}");
    }
    fs::remove_dir_all(&place).unwrap();
}
