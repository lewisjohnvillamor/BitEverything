//! Queries with alternatives, groups, whole names and filters, made up at
//! random, find exactly what going through every entry finds. Each is also
//! answered from the one before it, over folders that keep changing.
use biteverything::{
    folders::Folders,
    index::{self, Directory, Kind, Snapshot},
    search::{Query, Results, Sort},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.roll(of.len() as u64) as usize]
    }
}

struct Item<'a> {
    name: &'a str,
    path: &'a str,
    folder: bool,
    size: u64,
    // What a folder takes in all, if it is indexed.
    total: Option<u64>,
    modified: i64,
}

// A query as it is meant, apart from how the app reads one.
#[derive(Clone)]
enum Meant {
    Name(String),
    Whole(String),
    Path(String),
    Ext(Vec<String>),
    // With the ends.
    Size(u64, u64, String),
    Folder,
    Pattern(&'static str, fn(&str) -> bool),
    Not(Box<Meant>),
    All(Vec<Meant>),
    Either(Vec<Meant>),
}

fn whole(pattern: &[char], name: &[char]) -> bool {
    match pattern {
        [] => name.is_empty(),
        ['*', rest @ ..] => (0..=name.len()).any(|n| whole(rest, &name[n..])),
        ['?', rest @ ..] => !name.is_empty() && whole(rest, &name[1..]),
        [c, rest @ ..] => name.first() == Some(c) && whole(rest, &name[1..]),
    }
}

impl Meant {
    // Whether only folders can be meant.
    fn folders(&self) -> bool {
        match self {
            Meant::Folder => true,
            Meant::Not(m) => m.files(),
            Meant::All(all) => all.iter().any(Meant::folders),
            Meant::Either(all) => all.iter().all(Meant::folders),
            _ => false,
        }
    }
    // Whether folders all are meant, so that turned around only files are.
    fn files(&self) -> bool {
        match self {
            Meant::Not(m) => m.folders(),
            Meant::All(all) => all.iter().all(Meant::files),
            Meant::Either(all) => all.iter().any(Meant::files),
            _ => false,
        }
    }

    // `total` says whether a size is that of all a folder holds, as it is
    // beside a term that leaves nothing but folders.
    fn finds(&self, i: &Item<'_>, total: bool) -> bool {
        match self {
            Meant::Name(text) => i.name.contains(&index::fold(text)),
            Meant::Whole(p) => {
                let chars = |s: &str| s.chars().collect::<Vec<_>>();
                whole(&chars(&index::fold(p)), &chars(i.name))
            }
            Meant::Path(text) => i.path.to_lowercase().contains(text),
            Meant::Ext(all) => !i.folder && all.iter().any(|x| i.name.ends_with(&format!(".{x}"))),
            Meant::Size(from, to, _) => {
                let size = match (i.folder, total) {
                    (false, _) => Some(i.size),
                    (true, true) => i.total,
                    (true, false) => None,
                };
                size.is_some_and(|size| *from <= size && size <= *to)
            }
            Meant::Folder => i.folder,
            Meant::Pattern(_, is) => is(i.name),
            Meant::Not(m) => !m.finds(i, total),
            Meant::All(all) => {
                let total = total || all.iter().any(Meant::folders);
                all.iter().all(|m| m.finds(i, total))
            }
            Meant::Either(all) => all.iter().any(|m| m.finds(i, total)),
        }
    }

    // As typed, where a term is expected.
    fn typed(&self, dice: &mut Dice) -> String {
        match self {
            Meant::Name(text) if text.contains(['!', '|', '*', ' ']) => format!("\"{text}\""),
            Meant::Name(text) | Meant::Whole(text) => text.clone(),
            Meant::Path(text) => format!("path:{text}"),
            Meant::Ext(all) => format!("ext:{}", all.join(",")),
            Meant::Size(_, _, spec) => format!("size:{spec}"),
            Meant::Folder => "folder:".into(),
            Meant::Pattern(text, _) => format!("regex:{text}"),
            Meant::Not(m) => {
                let sign = dice.pick(&["!", "-"]);
                match &**m {
                    // A second sign would be part of the name.
                    Meant::Not(_) => format!("{sign}<{}>", m.typed(dice)),
                    m => format!("{sign}{}", m.typed(dice)),
                }
            }
            Meant::All(all) => {
                let all: Vec<_> = all.iter().map(|m| m.typed(dice)).collect();
                format!("<{}>", all.join(" "))
            }
            Meant::Either(all) => {
                let all: Vec<_> = all.iter().map(|m| m.typed(dice)).collect();
                match dice.roll(3) {
                    0 => format!("<{}>", all.join(" | ")),
                    // What a pattern has after it would be part of it.
                    1 if !all.iter().any(|m| m.contains("regex:")) => {
                        format!("({})", all.join("|"))
                    }
                    _ => format!("({})", all.join(" | ")),
                }
            }
        }
    }
}

const WORDS: &[&str] = &[
    "inv", "invoice", "voi", "rep", "report", "Atlas", "atlas-1", "café", "cafe", "x", "x-1", "e",
    "12", "3", "budget", "notes.p", ".pdf", "(1)", "wow!", "!im", "zzz", "a|b",
];

fn leaf(dice: &mut Dice) -> Meant {
    match dice.roll(14) {
        0..6 => Meant::Name(dice.pick(WORDS).into()),
        6 | 7 => Meant::Whole(
            dice.pick(&[
                "inv*",
                "*.p*",
                "*1?.*",
                "x*",
                "?????-*",
                "*",
                "*é-*",
                "report*pdf",
                "*2*3*",
                "atlas-1*",
                "*o*e-*",
            ])
            .into(),
        ),
        8 => Meant::Path(
            dice.pick(&["f0", "data", "f00", "/f1", "cache", "7"])
                .into(),
        ),
        9 => Meant::Ext(match dice.roll(3) {
            0 => vec!["pdf".into()],
            1 => vec!["pdf".into(), "txt".into()],
            _ => vec!["tar.gz".into()],
        }),
        10 | 11 => {
            let (a, b) = (dice.roll(500), dice.roll(3) * 1024);
            let (a, b) = (a.min(b), a.max(b));
            match dice.roll(5) {
                0 => Meant::Size(a, b, format!("{a}..{b}b")),
                1 => Meant::Size(a, u64::MAX, format!(">={a}")),
                2 => Meant::Size(a + 1, u64::MAX, format!(">{a}")),
                3 => Meant::Size(0, b, format!("<={b}")),
                _ => Meant::Size(0, 1023, "<1kb".into()),
            }
        }
        12 => Meant::Folder,
        _ => match dice.roll(2) {
            0 => Meant::Pattern("^inv.*[0-3]|x-", |n| {
                n.contains("x-") || n.starts_with("inv") && n.contains(['0', '1', '2', '3'])
            }),
            _ => Meant::Pattern("(t|s)[.]p", |n| n.contains("t.p") || n.contains("s.p")),
        },
    }
}

fn meant(dice: &mut Dice, depth: u64) -> Meant {
    if depth == 0 || dice.roll(10) < 5 {
        let leaf = leaf(dice);
        return match dice.roll(5) {
            0 => Meant::Not(leaf.into()),
            _ => leaf,
        };
    }
    let all = (0..2 + dice.roll(2))
        .map(|_| meant(dice, depth - 1))
        .collect();
    let group = match dice.roll(3) {
        0 => Meant::All(all),
        _ => Meant::Either(all),
    };
    match dice.roll(5) {
        0 => Meant::Not(group.into()),
        _ => group,
    }
}

// What a person types next: a letter, another term, an alternative, or
// something else.
fn after(dice: &mut Dice, was: &[Meant]) -> Vec<Meant> {
    let mut now = was.to_vec();
    let at = dice.roll(now.len() as u64) as usize;
    match dice.roll(8) {
        0 | 1 => now.push(meant(dice, 1)),
        2 => now[at] = Meant::Either(vec![now[at].clone(), leaf(dice)]),
        3 => match &now[at] {
            Meant::Either(all) => now[at] = all[0].clone(),
            Meant::Name(n) if !n.contains(['*', ' ', '!', '|']) => {
                now[at] = Meant::Whole(format!("*{n}?*"))
            }
            _ => now[at] = leaf(dice),
        },
        4 => match &now[at] {
            Meant::Name(n) if n == "inv" => now[at] = Meant::Name("invoice".into()),
            Meant::Either(all) => {
                let mut all = all.clone();
                all.push(leaf(dice));
                now[at] = Meant::Either(all);
            }
            _ => now[at] = Meant::Not(now[at].clone().into()),
        },
        5 if now.len() > 1 => drop(now.remove(at)),
        // The same again, over folders that have changed since.
        6 => {}
        _ => now = (0..1 + dice.roll(3)).map(|_| meant(dice, 2)).collect(),
    }
    now
}

fn place(folder: u64) -> PathBuf {
    let noisy = if folder % 3 == 1 { ".cache/" } else { "" };
    PathBuf::from(format!("/data/{noisy}f{folder:05}"))
}

// A folder as it is now, and one listed in it, if any.
fn listing(dice: &mut Dice, folder: u64) -> Vec<Arc<Directory>> {
    let mut dir = listed(dice, &place(folder));
    let inside = place(folder).join("Report inside");
    dir.push("Report inside", true, 0, dice.roll(500) as i64);
    vec![Arc::new(dir), Arc::new(listed(dice, &inside))]
}

fn listed(dice: &mut Dice, place: &Path) -> Directory {
    let mut dir = Directory::new(Arc::from(place));
    let words = [
        "invoice", "Report", "atlas", "café", "budget", "x", "notes", "wow!", "!im",
    ];
    for _ in 0..dice.roll(12) {
        let end = dice.pick(&[".pdf", ".pdf", ".txt", ".tar.gz", " (1).PDF", ""]);
        let name = format!(
            "{}-{}{}{end}",
            dice.pick(&words),
            dice.roll(4096),
            dice.pick(&words)
        );
        let (size, time) = (dice.roll(1500), dice.roll(500) as i64);
        dir.push(&name, dice.roll(9) == 0, size, time);
    }
    dir
}

fn expected(meant: &[Meant], data: &Snapshot) -> Vec<PathBuf> {
    let mut found = vec![];
    let totals = data.sizes.at(data).unwrap();
    let total = meant.iter().any(Meant::folders);
    data.each(|f| {
        let folder = f.path();
        let path = folder.to_str().unwrap();
        for e in f.entries() {
            let item = Item {
                name: f.folded(e),
                path,
                folder: e.kind() == Kind::Folder,
                size: e.size(),
                total: totals.folder(&folder.join(&*f.name(e))),
                modified: e.modified(),
            };
            assert!(item.modified >= 0);
            if meant.iter().all(|m| m.finds(&item, total)) {
                found.push(Path::new(path).join(&*f.name(e)));
            }
        }
    });
    found.sort();
    found
}

fn page(r: &Results) -> (usize, Vec<PathBuf>) {
    (r.total, (0..r.hits.len()).map(|i| r.path(i)).collect())
}

#[test]
fn made_up_queries_find_exactly_what_checking_every_entry_finds() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut folders = Folders::with_ids(false);
    for folder in 0..500 {
        for dir in listing(&mut dice, folder) {
            folders.insert(dir);
        }
    }
    folders.compact();
    let sorts = [
        Sort::Best,
        Sort::Best,
        Sort::Name,
        Sort::Location,
        Sort::Modified,
        Sort::Size,
    ];
    let mut query = vec![Meant::Name("inv".into())];
    let mut earlier: Option<(Query, Results)> = None;
    let (mut narrowed, mut some, mut mixed) = (0, 0, 0);
    let steps = 500;
    for step in 0..steps {
        if step % 3 == 0 {
            for _ in 0..dice.roll(40) {
                let folder = dice.roll(525);
                for dir in listing(&mut dice, folder) {
                    folders.insert(dir);
                }
            }
            if step % 9 == 0 {
                folders.remove(&place(dice.roll(500)), |_, _| {});
            }
        }
        let data = Arc::new(Snapshot::of_view(folders.view()));
        query = after(&mut dice, &query);
        let typed: Vec<_> = query.iter().map(|m| m.typed(&mut dice)).collect();
        let q = Query {
            text: typed.join(" "),
            sort: sorts[step / 40 % sorts.len()],
            descending: step / 40 % 7 == 3,
            limit: usize::MAX,
            ..Query::default()
        };
        let text = q.text.clone();
        let full = q.search(data.clone(), || false).unwrap();
        assert_eq!(full.problem, None, "{text}");
        let want = expected(&query, &data);
        let (total, mut found) = page(&full);
        found.sort();
        assert_eq!((total, &found), (want.len(), &want), "{text}");
        some += usize::from(total > 0 && total < data.count);

        // Answered from the query before, whose page was short.
        let q = Query { limit: 60, ..q };
        let full = q.search(data.clone(), || false).unwrap();
        if let Some((was, r)) = &earlier {
            let follows = q.follow(was, r, data.clone(), || false).unwrap();
            assert_eq!(page(&follows), page(&full), "{text} after {}", was.text);
            if q.text != was.text && q.narrows(was) {
                narrowed += 1;
                mixed += usize::from(was.text.contains(['|', '*']) || text.contains(['|', '*']));
            }
        }
        earlier = Some((q, full.basis()));
    }
    // The dice did make up queries that tell something.
    assert!(some > steps / 3, "{some}");
    assert!(narrowed > 20 && mixed > 12, "{narrowed} {mixed}");
}

fn q(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

#[test]
fn only_queries_that_must_find_less_narrow() {
    for (now, was) in [
        ("inv*", "inv"),
        ("inv*ice", "voi ice|x"),
        ("a|b", "a|b|c"),
        ("abc|b", "ab|b"),
        ("a", "a|b"),
        ("<a c>|<b c>", "c"),
        ("<a c>|<b c>", "a|b c"),
        ("size:2mb..3mb", "size:1mb..5mb"),
        ("size:>2mb", "size:>=2mb"),
        ("folder: size:>2mb", "folder: size:>1mb"),
        ("inv* x", "inv*"),
        ("file:a", "file:"),
        ("!<a|b>", "!a"),
        ("!a", "!a*"),
    ] {
        // No text of inv*ice has voi in it.
        let sure = now != "inv*ice";
        assert_eq!(q(now).narrows(&q(was)), sure, "{now} after {was}");
    }
    for (now, was) in [
        ("inv", "inv*"),
        ("inv*", "inv?"),
        ("a|b", "a"),
        ("a|b|c", "a|b"),
        ("a|b", "a b"),
        ("!a*", "!a"),
        ("size:1mb..5mb", "size:2mb..3mb"),
        ("file:", "folder:"),
        ("!<a b>", "!a"),
        ("size:", ""),
        ("a", "size:"),
        ("size:x a", "a"),
        // From a file's own size to all a folder holds.
        ("size:>1kb folder:", "size:>1kb"),
        ("folder: size:>1kb", "folder: size:>2kb"),
        ("date:2026|a", "date:2026"),
    ] {
        assert!(!q(now).narrows(&q(was)), "{now} after {was}");
    }
}

fn sample() -> Arc<Snapshot> {
    let mut dir = Directory::new(Arc::from(Path::new("/home/me/Papers")));
    let at = |y, m: u8, d| {
        let day = time::Date::from_calendar_date(y, m.try_into().unwrap(), d).unwrap();
        day.with_hms(12, 0, 0)
            .unwrap()
            .assume_utc()
            .unix_timestamp()
    };
    for (name, size, time) in [
        ("Report (1).pdf", 10, at(2026, 1, 15)),
        ("Report (2).pdf", 3 << 20, at(2026, 2, 3)),
        ("!important.txt", 20, at(2025, 7, 1)),
        ("wow!.mp3", 9 << 20, at(2024, 12, 30)),
        ("a|b.txt", 1, at(2024, 6, 30)),
        ("what?.txt", 1, at(2023, 6, 30)),
        ("src.tar.gz", 5 << 20, at(2026, 1, 2)),
    ] {
        dir.push(name, false, size, time);
    }
    dir.push("Invoices", true, 0, at(2026, 1, 20));
    Arc::new(Snapshot::from_dirs(vec![dir]))
}

#[test]
fn what_people_type_finds_what_they_mean() {
    let data = sample();
    for (text, want) in [
        ("report (1)", "Report (1).pdf"),
        ("\"!important\"", "!important.txt"),
        ("important", "!important.txt"),
        ("wow!", "wow!.mp3"),
        ("\"a|b\"", "a|b.txt"),
        ("\"what?\"", "what?.txt"),
        ("report !(1)", "Report (2).pdf"),
        ("(wow|what) txt", "what?.txt"),
        ("wow|\"(2)\"", "Report (2).pdf, wow!.mp3"),
        ("size:1mb..5mb", "Report (2).pdf, src.tar.gz"),
        ("size:>5mb", "wow!.mp3"),
        ("size:>=5mb", "src.tar.gz, wow!.mp3"),
        ("date:2026-01", "Invoices, Report (1).pdf, src.tar.gz"),
        ("date:2026-01-15", "Report (1).pdf"),
        ("date:2025", "!important.txt"),
        ("date:2025-06..2026-01-10", "!important.txt, src.tar.gz"),
        ("date:<2024", "what?.txt"),
        ("folder:", "Invoices"),
        ("folder:rep", ""),
        ("file: date:>2026-01-15", "Report (2).pdf"),
        ("rep*", "Report (1).pdf, Report (2).pdf"),
        ("*.t*", "!important.txt, a|b.txt, src.tar.gz, what?.txt"),
        ("ext:tar.gz", "src.tar.gz"),
        ("?ow*", "wow!.mp3"),
    ] {
        let r = q(text).search(data.clone(), || false).unwrap();
        let mut found: Vec<_> = (0..r.hits.len())
            .map(|i| r.path(i).file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        found.sort();
        assert_eq!(found.join(", "), want, "{text}");
        assert_eq!(r.problem, None, "{text}");
    }
}

#[test]
fn a_filter_that_makes_no_sense_says_so_and_finds_nothing() {
    let data = sample();
    for text in [
        "size:big",
        "report date:soon",
        "wow|size:",
        "dupe:",
        "regex:(",
    ] {
        let q = q(text);
        let r = q.search(data.clone(), || false).unwrap();
        let problem = r.problem.clone().expect(text);
        assert_eq!((r.total, q.problem()), (0, Some(problem.clone())));
        assert!(problem.len() < 80 && problem.ends_with('.'), "{problem}");
        // It says so again after a change on disk, and lets go once mended.
        let again = q.follow(&q, &r.basis(), sample(), || false).unwrap();
        assert_eq!(again.problem, Some(problem));
        assert!(q.loosely(data.clone(), || false).is_none());
        let mended = self::q("wow");
        let r = mended.follow(&q, &r.basis(), data.clone(), || false);
        let r = r.unwrap();
        assert_eq!((r.total, r.problem), (1, None));
    }
}

#[test]
fn the_best_alternative_puts_a_name_in_its_place() {
    let mut dir = Directory::new(Arc::from(Path::new("/home/me")));
    for (i, name) in [
        "subreports.txt",
        "budget 2026.txt",
        "report.txt",
        "a budgeting.txt",
    ]
    .iter()
    .enumerate()
    {
        dir.push(name, false, 1, 100 - i as i64);
    }
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    for text in ["report|budget", "budget|report", "file:report|budget"] {
        let r = q(text).search(data.clone(), || false).unwrap();
        let first = r.path(0);
        assert_eq!(first, Path::new("/home/me/report.txt"), "{text}");
        assert_eq!(r.path(1), Path::new("/home/me/budget 2026.txt"));
        assert_eq!(r.path(3), Path::new("/home/me/subreports.txt"));
    }
}
