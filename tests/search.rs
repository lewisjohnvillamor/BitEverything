use biteverything::{
    index::{self, Directory, Kind, Settings, Snapshot},
    search::{Query, Sort},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

fn sample() -> Arc<Snapshot> {
    let mut dir = Directory::new(Arc::from(Path::new("Studio/Design")));
    for (i, name) in [
        "Atlas.pdf",
        "Atlas report.PDF",
        "atlas report draft.txt",
        "annual report.pdf",
        "Café.JPG",
        "Atlas",
        "report",
        "Report final",
        "report archive",
        "report old",
        "travel",
        "budget.csv",
    ]
    .iter()
    .enumerate()
    {
        dir.push(name, i == 5, i as u64, 100 + i as i64);
    }
    Arc::new(Snapshot::from_dirs(vec![dir]))
}

fn names(query: Query) -> Vec<String> {
    let result = query.search(sample(), || false).unwrap();
    (0..result.hits.len())
        .map(|i| {
            result
                .path(i)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}
fn find(term: &str) -> Vec<String> {
    names(Query {
        text: term.to_owned(),
        ..Default::default()
    })
}

#[test]
fn matching() {
    assert_eq!(find("ATLAS report -draft"), ["Atlas report.PDF"]);
    assert_eq!(
        find("\"Annual report\" path:DESIGN ext:docx,pdf"),
        ["annual report.pdf"]
    );
    assert_eq!(find("cAfÉ"), ["Café.JPG"]);
    assert_eq!(find("path:missing").len(), 0);
    assert!(find("pdfatlas").is_empty());
    assert!(find("-report").contains(&"Atlas".to_string()));
    assert_eq!(find("atlas")[0], "Atlas");
    assert_eq!(find("report")[0], "report");
    assert_eq!(find("ext:.JPG"), ["Café.JPG"]);
}

#[test]
fn narrow_and_sort() {
    let mut q = Query {
        kind: Some(Kind::Document),
        sort: Sort::Size,
        scope: Some("Studio".into()),
        ..Default::default()
    };
    assert_eq!(names(q.clone())[0], "Atlas.pdf");
    q.descending = true;
    assert_eq!(names(q.clone())[0], "budget.csv");
    q.scope = Some("Stu".into());
    assert!(names(q).is_empty());
    assert!(Query::default().search(sample(), || true).is_none());
}

#[test]
fn every_page_has_the_same_order_as_full_sort() {
    for sort in [
        Sort::Name,
        Sort::Location,
        Sort::Size,
        Sort::Best,
        Sort::Modified,
    ] {
        let mut query = Query {
            sort,
            ..Default::default()
        };
        let all = names(query.clone());
        for n in 0..all.len() {
            query.limit = n;
            let results = query.search(sample(), || false).unwrap();
            assert_eq!(results.total, all.len());
            assert_eq!(names(query.clone()), all[..n]);
        }
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn real_files_are_updated_without_explicit_reindex() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("bit-test-{}-{stamp}", std::process::id());
    let tmp = Temp(std::env::temp_dir().join(name));
    fs::create_dir(&tmp.0).unwrap();
    let root = biteverything::index::real(&tmp.0);
    let excluded = root.join("excluded");
    fs::create_dir(&excluded).unwrap();
    fs::write(excluded.join("private.txt"), b"").unwrap();
    fs::write(root.join(".hidden"), b"").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
    let settings = Settings {
        roots: vec![root.clone()],
        hidden: false,
        excluded: vec![excluded],
    };
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        index::run(settings, None, quit, |s| {
            let _ = tx.send(s);
        })
    });
    let expect = |wanted: &[&str]| {
        // The link to the root is listed as itself and never followed.
        let mut wanted = wanted.to_vec();
        if cfg!(unix) {
            wanted.push("loop");
        }
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let s = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("missing filesystem update");
            assert!(!s.watch_failed);
            let results = Query::default().search(s, || false).unwrap();
            if results.total == wanted.len()
                && wanted
                    .iter()
                    .all(|p| results.position(&root.join(p)).is_some())
            {
                break results;
            }
        }
    };
    expect(&[]);
    fs::create_dir(root.join("new")).unwrap();
    fs::write(root.join("new/first.txt"), b"hello").unwrap();
    expect(&["new", "new/first.txt"]);
    fs::rename(root.join("new"), root.join("renamed")).unwrap();
    expect(&["renamed", "renamed/first.txt"]);
    fs::remove_file(root.join("renamed/first.txt")).unwrap();
    expect(&["renamed"]);
    fs::write(root.join("Keep.PDF"), b"original").unwrap();
    let before = expect(&["renamed", "Keep.PDF"]);
    fs::write(root.join("Keep.PDF"), b"resized file").unwrap();
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        let updated = rx
            .recv_timeout(until.saturating_duration_since(Instant::now()))
            .unwrap();
        let r = Query::default().search(updated, || false).unwrap();
        if let Some(i) = r.position(&root.join("Keep.PDF"))
            && r.row(i).1.size() == 12
        {
            break;
        }
    }
    assert_eq!(
        before
            .row(before.position(&root.join("Keep.PDF")).unwrap())
            .1
            .size(),
        8
    );
    fs::write(root.join("B.txt"), b"second").unwrap();
    fs::write(root.join("A.txt"), b"first").unwrap();
    expect(&["renamed", "Keep.PDF", "B.txt", "A.txt"]);
    fs::rename(root.join("A.txt"), root.join("C.txt")).unwrap();
    fs::remove_file(root.join("B.txt")).unwrap();
    expect(&["renamed", "Keep.PDF", "C.txt"]);
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
}

#[test]
fn block_matches_obey_boundaries_case_and_filters() {
    let mut dir = Directory::new(Arc::from(Path::new("example")));
    let mut names = vec![
        "xxa".to_string(),
        "aaa".to_string(),
        "bbb".to_string(),
        "bb".to_string(),
        "İSTANBUL.JPG".to_string(),
        "Ångström".to_string(),
        "ẞdata".to_string(),
    ];
    for i in 0..800 {
        names.push(format!(
            "Report-{i:04}.{}",
            if i % 3 == 0 { "PDF" } else { "txt" }
        ));
    }
    for name in &names {
        dir.push(name, false, 0, 0);
    }
    let snapshot = Arc::new(Snapshot::from_dirs(vec![dir]));
    for pattern in [
        "a",
        "aa",
        "aaa",
        "aaaB",
        "ab",
        "bb",
        "i\u{307}st",
        "ång",
        "ß",
        "Report",
        "p",
        "PDF",
        "TXT",
        "00",
    ] {
        let q = Query {
            text: pattern.into(),
            limit: usize::MAX,
            ..Default::default()
        };
        let r = q.search(snapshot.clone(), || false).unwrap();
        let mut expected: Vec<_> = names
            .iter()
            .filter(|s| index::fold(s).contains(&index::fold(pattern)))
            .cloned()
            .collect();
        let mut actual: Vec<_> = (0..r.total)
            .map(|i| {
                let (dir, e) = r.row(i);
                dir.name(e).into_owned()
            })
            .collect();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected, "{pattern}");
    }
    let q = Query {
        text: "report 00 -009 ext:pdf".into(),
        kind: Some(Kind::Document),
        ..Default::default()
    };
    assert_eq!(
        q.search(snapshot.clone(), || false).unwrap().total,
        names
            .iter()
            .filter(|s| s.starts_with("Report")
                && s.contains("00")
                && !s.contains("009")
                && s.ends_with(".PDF"))
            .count()
    );
}

#[test]
fn bounded_selection_agrees_with_full_sort_across_batches() {
    let mut dirs = vec![];
    for d in 0..7 {
        let mut block = Directory::new(Arc::from(PathBuf::from(format!("dir{d}"))));
        for i in 0..1500 {
            let suffix = if i % 3 == 0 { "jpg" } else { "pdf" };
            block.push(
                &format!(
                    "{}-{i:04}.{suffix}",
                    if i % 4 == 0 { "Item" } else { "my-item" }
                ),
                false,
                (i * 71) as u64 % 239,
                (i * 23) % 41,
            );
        }
        dirs.push(block);
    }
    let data = Arc::new(Snapshot::from_dirs(dirs));
    for sort in [
        Sort::Best,
        Sort::Location,
        Sort::Name,
        Sort::Modified,
        Sort::Size,
    ] {
        for descending in [false, true] {
            let mut q = Query {
                sort,
                descending,
                limit: usize::MAX,
                text: "item".into(),
                ..Default::default()
            };
            let all = q.search(data.clone(), || false).unwrap();
            for limit in [0, 1, 87, 2000] {
                q.limit = limit;
                let page = q.search(data.clone(), || false).unwrap();
                assert_eq!(page.total, 10500);
                assert_eq!(page.hits.len(), limit);
                assert!(
                    page.hits.capacity() <= limit.saturating_mul(4).max(256).next_power_of_two()
                );
                for i in 0..limit {
                    assert_eq!(page.path(i), all.path(i));
                }
            }
        }
    }
}

#[test]
fn compact_entries() {
    assert!(std::mem::size_of::<biteverything::index::Entry>() <= 24);
}

#[test]
fn metadata_and_typo() {
    let mut dir = Directory::new(Arc::from(Path::new("Inbox")));
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    dir.push("Invoice-123.PDF", false, 2 << 20, now);
    dir.push("old.pdf", false, 15, now - 9 * 86400);
    dir.push("folder.pdf", true, 0, now);
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    for (text, expected) in [
        ("*.pdf", 2),
        ("size:>1mb date:7d", 1),
        ("size:<100kb", 1),
        ("size:2mb", 1),
        ("date:today *.pdf", 1),
        ("*.pdf -date:7d", 1),
        ("invioce", 0),
        ("size:>999999999999999999999gb", 0),
    ] {
        let q = Query {
            text: text.into(),
            ..Query::default()
        };
        assert_eq!(
            q.search(data.clone(), || false).unwrap().total,
            expected,
            "{text}"
        );
    }
    for typo in ["invioce", "invce", "invoce", "invoicee", "invoixe"] {
        let q = Query {
            text: typo.into(),
            ..Query::default()
        };
        let want = if typo == "invce" {
            None
        } else {
            Some("invoice")
        };
        assert_eq!(
            biteverything::filters::suggest(&data, &q, || false).as_deref(),
            want
        );
        assert_eq!(biteverything::filters::suggest(&data, &q, || true), None);
    }
}

// Names over many folders: more than one search thread takes a share, and
// most folders lack most letter pairs.
fn wide() -> Arc<Snapshot> {
    let words = ["invoice", "Report", "atlas", "café", "budget", "x", "notes"];
    let mut dirs = vec![];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for folder in 0..2000 {
        let mut dir = Directory::new(Arc::from(PathBuf::from(format!("/data/f{folder}"))));
        for i in 0..(next() % 80) {
            let r = next();
            let a = words[(r % 7) as usize];
            let b = words[(r >> 8) as usize % 7];
            let name = format!(
                "{a}-{}{b}.{}",
                r >> 20 & 0xfff,
                ["pdf", "txt"][i as usize % 2]
            );
            dir.push(
                &name,
                r & 1 << 40 != 0,
                r >> 44 & 0xffff,
                (r >> 30 & 0xffff) as i64,
            );
        }
        dirs.push(dir);
    }
    Arc::new(Snapshot::from_dirs(dirs))
}

fn page(r: &biteverything::search::Results) -> (usize, Vec<PathBuf>) {
    (r.total, (0..r.hits.len()).map(|i| r.path(i)).collect())
}

#[test]
fn shares_fingerprints_and_narrowing_find_exactly_what_a_plain_scan_does() {
    let data = wide();
    assert!(data.count > 1 << 16);
    let all: Vec<String> = data
        .listings()
        .iter()
        .flat_map(|d| d.entries.iter().map(|e| d.folded(e).to_owned()))
        .collect();
    let mut earlier: Option<(Query, biteverything::search::Results)> = None;
    for text in [
        "i",
        "in",
        "inv",
        "invo",
        "invoice",
        "invoice re",
        "invoice rep",
        "invoice report",
        "invoice report -txt",
        "zz",
        "café",
        "caf",
        "é",
        "x",
        "x-1",
        "x-12",
    ] {
        for sort in [Sort::Best, Sort::Name, Sort::Size] {
            let q = Query {
                text: text.into(),
                sort,
                limit: 300,
                ..Query::default()
            };
            let full = q.search(data.clone(), || false).unwrap();
            // Every name holding each positive term, and none of the negative.
            let expected = all
                .iter()
                .filter(|n| {
                    text.split(' ').all(|w| match w.strip_prefix('-') {
                        Some(w) => !n.contains(&index::fold(w)),
                        None => n.contains(&index::fold(w)),
                    })
                })
                .count();
            assert_eq!(full.total, expected, "{text}");
            if let Some((was, basis)) = &earlier
                && q.narrows(was)
            {
                let narrowed = q.refine(basis, || false).unwrap();
                assert_eq!(page(&narrowed), page(&full), "{text} after {}", was.text);
            }
        }
        let q = Query {
            text: text.into(),
            ..Query::default()
        };
        let r = q.search(data.clone(), || false).unwrap();
        earlier = Some((q, r.basis()));
    }
    // Only a query whose every term contains an earlier one narrows it.
    let q = |t: &str| Query {
        text: t.into(),
        ..Query::default()
    };
    assert!(q("invoice").narrows(&q("voic")));
    assert!(q("atlas invoice").narrows(&q("invoice")));
    assert!(!q("invoice").narrows(&q("invoice atlas")));
    assert!(!q("inv").narrows(&q("invoice")));
    assert!(!q("invoice").narrows(&q("-txt")));
    assert!(!q("invoice").narrows(&q("")));
    assert!(q("invoice ext:pdf").narrows(&q("inv ext:txt,pdf")));
    assert!(!q("invoice ext:pdf,txt").narrows(&q("inv ext:pdf")));
    assert!(q("path:data -x").narrows(&q("path:dat -x1")));
    assert!(!q("path:data -x1").narrows(&q("path:dat -x")));
    assert!(!q("date:3d a").narrows(&q("date:3d")));
}

fn q_all(text: &str) -> Query {
    Query {
        text: text.into(),
        ..Query::default()
    }
}

// One query after another over folders that keep changing: each answer taken
// from the one before is the answer a search of everything gives.
#[test]
fn following_changes_finds_exactly_what_searching_afresh_does() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let words = ["invoice", "Report", "atlas", "café", "budget", "x", "notes"];
    // Some where programs keep files, whose matches go last.
    let place = |folder: u64| {
        let noisy = if folder % 3 == 1 { ".cache/" } else { "" };
        PathBuf::from(format!("/data/{noisy}f{folder:05}"))
    };
    let mut listing = |folder: u64| {
        let mut dir = Directory::new(Arc::from(place(folder)));
        for _ in 0..next(40) {
            let word = |r: u64| words[r as usize];
            let name = format!("{}-{}{}.pdf", word(next(7)), next(4096), word(next(7)));
            dir.push(&name, next(9) == 0, next(500), next(500) as i64);
        }
        Arc::new(dir)
    };
    let mut folders = biteverything::folders::Folders::with_ids(false);
    for folder in 0..20_000 {
        folders.insert(listing(folder));
    }
    folders.compact();
    let texts = [
        "",
        "inv",
        "invoice",
        "invoice-123",
        "invoice-1234x",
        "1234x",
        "x",
        "-atlas",
        "ext:pdf",
        "path:f0",
        "path:f0 rep",
        "path:f0 report-77",
        "zzz",
        "size:>498 rep",
        "é",
        "size:..",
        "atlas|inv",
        "atlas|invoice-1",
        "x*",
        "x*7*",
        "report*|path:f0 budget-?.pdf|x-1",
        "<rep|atlas> !notes !*4*.pdf",
        "folder:",
        "file:atlas|size:>490",
    ];
    // Things opened before, some of which go while the searches stand.
    let mut opened = biteverything::opened::Opened::default();
    let data = Arc::new(Snapshot::of_view(folders.view()));
    for (i, text) in ["inv", "rep", "x", "invoice-1"].iter().enumerate() {
        let found = q_all(text).search(data.clone(), || false).unwrap();
        for k in 0..6 {
            opened.add(&found.path(k * 7), 1_000_000 + (i * k) as i64 * 9_000_000);
        }
    }
    let opened = Some(Arc::new(opened));
    let mut earlier: Vec<Option<(Query, biteverything::search::Results)>> = vec![];
    for step in 0..60_u64 {
        for _ in 0..step % 4 * step % 90 {
            // Now and then a folder goes, comes, or changes within its page.
            let folder = step * 7919 % 21_000 + step % 5;
            if step % 3 == 0 {
                folders.remove(&place(folder), |_, _| {});
            }
            folders.insert(listing(folder));
        }
        if step % 5 == 4 {
            // Whole stretches of names at the top of many pages.
            for folder in 0..step * 4 {
                folders.remove(&place(folder), |_, _| {});
            }
        }
        if step == 30 {
            folders.flush();
        }
        let data = Arc::new(Snapshot::of_view(folders.view()));
        let sorts = [
            Sort::Best,
            Sort::Name,
            Sort::Location,
            Sort::Modified,
            Sort::Size,
        ];
        for (chain, sort) in sorts.into_iter().enumerate() {
            for (scope, stays) in [(None, false), (Some("/data/f00077"), true), (None, true)] {
                let at = chain * 3 + usize::from(stays) + usize::from(scope.is_some());
                let text = texts[if stays {
                    chain
                } else {
                    (step as usize + chain) % texts.len()
                }];
                let q = Query {
                    text: text.into(),
                    sort,
                    descending: chain % 2 == 1,
                    scope: scope.map(PathBuf::from),
                    limit: [1, 50, 2000][step as usize / 25],
                    opened: opened.clone(),
                    ..Query::default()
                };
                let full = q.search(data.clone(), || false).unwrap();
                earlier.resize_with(15, || None);
                let found = match &earlier[at] {
                    Some((was, r)) => q.follow(was, r, data.clone(), || false).unwrap(),
                    None => q.search(data.clone(), || false).unwrap(),
                };
                assert_eq!(page(&found), page(&full), "{text:?} {sort:?} step {step}");
                earlier[at] = Some((q, found.basis()));
            }
        }
    }
}

#[test]
fn greek_names_match_however_their_sigma_is_typed() {
    let mut dir = Directory::new(Arc::from(Path::new("/greek")));
    for name in ["ΟΔΥΣΣΕΥΣ.txt", "λογος.pdf", "Σοφία"] {
        dir.push(name, false, 1, 1);
    }
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    let found = |text: &str| {
        let r = Query {
            text: text.into(),
            ..Query::default()
        }
        .search(data.clone(), || false)
        .unwrap();
        (0..r.hits.len())
            .map(|i| r.row(i).0.name(r.row(i).1).into_owned())
            .collect::<Vec<_>>()
    };
    for text in ["ΟΔΥΣΣΕΥΣ", "οδυσσευς", "οδυσσευσ", "ΟΔΥΣΣΕΥΣ.TXT"]
    {
        assert_eq!(found(text), ["ΟΔΥΣΣΕΥΣ.txt"], "{text}");
    }
    for text in ["λογος", "ΛΟΓΟΣ", "λογοσ"] {
        assert_eq!(found(text), ["λογος.pdf"], "{text}");
    }
    // Names keep the spelling they have on disk.
    assert_eq!(found("σοφ"), ["Σοφία"]);
}

// Folders are passed over by the pairs a wanted extension needs. That must
// never drop a match, with one extension, several or a negated one.
#[test]
fn extension_terms_skip_folders_without_losing_matches() {
    let exts = ["png", "svg", "jpg", "JPEG", "tar.gz", "p", "pn"];
    let mut dirs = vec![];
    let mut names = vec![];
    for d in 0..40 {
        let mut dir = Directory::new(Arc::from(PathBuf::from(format!("dir{d}"))));
        for i in 0..20 {
            let ext = exts[(d * 7 + i * 3) % exts.len()];
            let name = if d % 5 == 0 {
                format!("x{i}{ext}")
            } else {
                format!("f{d}-{i}.{ext}")
            };
            dir.push(&name, false, i as u64, 0);
            names.push(name);
        }
        dirs.push(dir);
    }
    let snapshot = Arc::new(Snapshot::from_dirs(dirs));
    let suffix = |n: &str| n.to_lowercase().rsplit_once('.').map(|(_, s)| s.to_owned());
    for (text, wanted, negate) in [
        ("ext:png", vec!["png"], false),
        ("*.jpg", vec!["jpg"], false),
        ("ext:png,svg", vec!["png", "svg"], false),
        ("ext:jpeg;p", vec!["jpeg", "p"], false),
        ("ext:gz", vec!["gz"], false),
        ("-ext:png", vec!["png"], true),
    ] {
        let q = Query {
            text: text.into(),
            limit: usize::MAX,
            ..Default::default()
        };
        let r = q.search(snapshot.clone(), || false).unwrap();
        let expected = names
            .iter()
            .filter(|n| suffix(n).is_some_and(|s| wanted.contains(&s.as_str())) != negate)
            .count();
        assert_eq!(r.total, expected, "{text}");
    }
}

// A pattern finds exactly the names a check of every name finds, alone,
// negated, or beside other terms; one that does not compile finds nothing.
#[test]
fn patterns_find_exactly_what_checking_every_name_finds() {
    let data = wide();
    let all: Vec<String> = data
        .listings()
        .iter()
        .flat_map(|d| {
            d.entries
                .iter()
                .map(|e| d.folded(e).to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    for (text, pattern, negate, also) in [
        (r"regex:^inv.*\d$", r"^inv.*\d$", false, None),
        (r"regex:o[a-c]", "o[a-c]", false, None),
        (r"regex:(re|in)v", "(re|in)v", false, None),
        (r"-regex:[aeiou]{2}", "[aeiou]{2}", true, None),
        (r"in regex:\d{2,}", r"\d{2,}", false, Some("in")),
        (r"REGEX:^[A-Z]", "^[a-z]", false, None),
    ] {
        let r = biteverything::regex::Regex::new(pattern).unwrap();
        let expected = all
            .iter()
            .filter(|n| r.is_match(n) != negate && also.is_none_or(|a| n.contains(a)))
            .count();
        let q = Query {
            text: text.into(),
            limit: 10,
            ..Default::default()
        };
        assert_eq!(
            q.search(data.clone(), || false).unwrap().total,
            expected,
            "{text}"
        );
    }
    let broken = Query {
        text: "regex:(unclosed".into(),
        ..Default::default()
    };
    assert_eq!(broken.search(data.clone(), || false).unwrap().total, 0);
}

// A symbolic link is an entry of its own, sized as the link and never read
// through, and links made or removed later are seen as they happen.
#[cfg(unix)]
#[test]
fn links_are_listed_but_never_followed() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("bit-links-{}-{stamp}", std::process::id());
    let tmp = Temp(std::env::temp_dir().join(name));
    fs::create_dir(&tmp.0).unwrap();
    let root = biteverything::index::real(&tmp.0);
    let target = root.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("inside.txt"), b"hello").unwrap();
    std::os::unix::fs::symlink(&target, root.join("to-folder")).unwrap();
    std::os::unix::fs::symlink(target.join("inside.txt"), root.join("to-file.txt")).unwrap();
    std::os::unix::fs::symlink(root.join("nowhere"), root.join("broken")).unwrap();
    let settings = Settings {
        roots: vec![root.clone()],
        hidden: false,
        excluded: vec![],
    };
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        index::run(settings, None, quit, |s| {
            let _ = tx.send(s);
        })
    });
    let expect = |wanted: &[&str]| {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let s = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("missing filesystem update");
            if s.scanning {
                continue;
            }
            let r = Query {
                limit: usize::MAX,
                ..Query::default()
            }
            .search(s, || false)
            .unwrap();
            let mut found: Vec<_> = (0..r.total)
                .map(|i| {
                    let path = r.path(i);
                    path.strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .to_owned()
                })
                .collect();
            found.sort();
            let mut wanted: Vec<_> = wanted.iter().map(|s| s.to_string()).collect();
            wanted.sort();
            if found == wanted {
                break r;
            }
        }
    };
    let r = expect(&[
        "broken",
        "target",
        "target/inside.txt",
        "to-file.txt",
        "to-folder",
    ]);
    for link in ["to-folder", "to-file.txt", "broken"] {
        let path = root.join(link);
        let (_, e) = r.row(r.position(&path).unwrap());
        assert_ne!(e.kind(), Kind::Folder, "{link} was taken for a folder");
        let own = fs::symlink_metadata(&path).unwrap().len();
        assert_eq!(e.size(), own, "{link} is not sized as the link itself");
    }
    std::os::unix::fs::symlink(&target, root.join("later")).unwrap();
    expect(&[
        "broken",
        "later",
        "target",
        "target/inside.txt",
        "to-file.txt",
        "to-folder",
    ]);
    fs::remove_file(root.join("to-folder")).unwrap();
    fs::remove_file(root.join("broken")).unwrap();
    expect(&["later", "target", "target/inside.txt", "to-file.txt"]);
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
}
