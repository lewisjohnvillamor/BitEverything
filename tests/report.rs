//! Folder outlines and surveys come from the index alone, and a scoped walk
//! visits exactly the folders beneath its root.
use biteverything::{
    folders,
    index::{Directory, Snapshot},
    report::{self, Node},
    share::{self, Report, Request},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const T: i64 = 1_790_000_000;

fn dir(path: &str, entries: &[(&str, bool, u64, i64)]) -> Directory {
    let mut d = Directory::new(Arc::from(Path::new(path)));
    for (name, folder, size, modified) in entries {
        d.push(name, *folder, *size, *modified);
    }
    d
}

fn sample() -> Snapshot {
    Snapshot::from_dirs(vec![
        dir(
            "/r",
            &[
                ("Invoices", true, 0, T),
                ("Photos", true, 0, T),
                ("Empty", true, 0, T),
                ("notes.txt", false, 10, T),
            ],
        ),
        dir(
            "/r/Invoices",
            &[
                ("2025", true, 0, T),
                ("a.pdf", false, 100, T + 5),
                ("b.pdf", false, 200, T + 1),
                ("c.PDF", false, 300, T + 2),
                ("d.xlsx", false, 400, T + 3),
                ("e.pdf", false, 500, T),
                ("f.pdf", false, 600, T),
            ],
        ),
        dir(
            "/r/Invoices/2025",
            &[("a.pdf", false, 100, T + 9), ("deep", true, 0, T)],
        ),
        dir("/r/Invoices/2025/deep", &[("z.zip", false, 7000, T)]),
        dir(
            "/r/Photos",
            &[("a.pdf", false, 100, T), ("trail. ", false, 1, T)],
        ),
        dir("/r/Empty", &[]),
        dir("/rx", &[("outside.pdf", false, 1, T)]),
    ])
}

fn child<'a>(n: &'a Node, name: &str) -> &'a Node {
    n.children.iter().find(|c| c.name == name).unwrap()
}

#[test]
fn an_outline_sums_every_subtree_to_its_depth() {
    let s = sample();
    let o = report::outline(&s, Path::new("/r"), 1).unwrap();
    // Compared as paths: Windows spells the root with a backslash.
    assert_eq!(Path::new(&o.name), Path::new("/r"));
    assert_eq!(o.files, 1 + 6 + 1 + 1 + 2);
    assert_eq!(o.folders, 5);
    assert_eq!(o.own, 1);
    assert_eq!(o.names, ["notes.txt"]);
    // Only one level, in path order.
    let names: Vec<_> = o.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Empty", "Invoices", "Photos"]);
    let inv = child(&o, "Invoices");
    assert_eq!(inv.files, 8);
    assert_eq!(inv.folders, 2);
    assert_eq!(inv.bytes, 2100 + 100 + 7000);
    assert_eq!(inv.newest, T + 9);
    assert_eq!(inv.extensions[0], ("pdf".to_string(), 6));
    assert!(inv.children.is_empty());
    assert_eq!(inv.more, 1);
    // Six files of its own: too many to name.
    assert_eq!(inv.own, 6);
    assert!(inv.names.is_empty());
    assert_eq!(child(&o, "Empty").files, 0);
    // Deeper, the levels appear.
    let o = report::outline(&s, Path::new("/r/"), 8).unwrap();
    assert_eq!(o.levels(), 3);
    let y = child(child(&o, "Invoices"), "2025");
    assert_eq!((y.files, y.folders, y.more), (2, 1, 0));
    assert_eq!(child(y, "deep").names, ["z.zip"]);
    // A sibling whose name only starts the same is not beneath.
    assert!(report::outline(&s, Path::new("/nothing"), 3).is_none());
}

#[test]
fn an_outline_drops_its_deepest_level_first() {
    let s = sample();
    let mut o = report::outline(&s, Path::new("/r"), 8).unwrap();
    assert_eq!(o.shown(), 6);
    o.limit(4);
    assert_eq!(o.levels(), 2);
    assert_eq!(child(child(&o, "Invoices"), "2025").more, 1);
    o.limit(2);
    assert_eq!(o.levels(), 1);
    assert_eq!(o.children.len(), 2);
    assert_eq!(o.more, 1);
    // The fullest stay.
    assert!(o.children.iter().any(|c| c.name == "Invoices"));
}

#[test]
fn a_survey_finds_what_a_tidy_up_needs() {
    let s = sample();
    let v = report::survey(&s, Path::new("/r"), 10).unwrap();
    assert_eq!((v.files, v.folders), (11, 5));
    assert_eq!(v.largest[0].size, 7000);
    assert_eq!(
        Path::new(&v.largest[0].path),
        Path::new("Invoices/2025/deep/z.zip")
    );
    assert_eq!(v.recent[0].modified, T + 9);
    assert_eq!(v.kinds[0].kind, "archive");
    let doc = v.kinds.iter().find(|k| k.kind == "document").unwrap();
    assert_eq!(doc.files, 9);
    // a.pdf of 100 bytes is in three places.
    assert_eq!(v.duplicates.len(), 1);
    assert_eq!(v.duplicates[0].name, "a.pdf");
    assert_eq!(v.duplicates[0].count, 3);
    assert_eq!(v.empty.paths, ["Empty"]);
    assert_eq!(v.unportable.total, 1);
    assert!(v.unportable.paths[0].ends_with("trail. "));
    assert_eq!(v.long.total, 0);
    let small = report::survey(&s, Path::new("/r"), 1).unwrap();
    assert_eq!(small.largest.len(), 1);
    assert_eq!(small.recent.len(), 1);
}

#[test]
fn copies_that_differ_only_in_case_are_one_group() {
    let s = Snapshot::from_dirs(vec![
        dir("/r", &[("a", true, 0, T), ("b", true, 0, T)]),
        dir(
            "/r/a",
            &[("Report.PDF", false, 50, T), ("aux.txt", false, 1, T)],
        ),
        dir(
            "/r/b",
            &[("report.pdf", false, 50, T), ("Console.txt", false, 1, T)],
        ),
    ]);
    let v = report::survey(&s, Path::new("/r"), 10).unwrap();
    assert_eq!(v.duplicates.len(), 1, "{:?}", v.duplicates);
    assert_eq!(v.duplicates[0].count, 2);
    assert_eq!(v.duplicates[0].paths.len(), 2);
    // A Windows device name is flagged with its real spelling; a longer
    // name that starts the same is not.
    assert_eq!(v.unportable.total, 1);
    assert_eq!(Path::new(&v.unportable.paths[0]), Path::new("a/aux.txt"));
}

#[test]
fn long_paths_are_counted_in_characters() {
    let deep = format!("/r/{}", "é".repeat(200));
    let s = Snapshot::from_dirs(vec![
        dir("/r", &[]),
        dir(&deep, &[(&"x".repeat(30), false, 1, T)]),
    ]);
    let v = report::survey(&s, Path::new("/r"), 10).unwrap();
    // 203 + 1 + 30 characters: under the limit although over it in bytes.
    assert_eq!(v.long.total, 0);
    let s = Snapshot::from_dirs(vec![
        dir("/r", &[]),
        dir(&deep, &[(&"x".repeat(40), false, 1, T)]),
    ]);
    assert_eq!(
        report::survey(&s, Path::new("/r"), 10).unwrap().long.total,
        1
    );
}

#[test]
fn a_scoped_walk_matches_a_full_walk_across_runs_and_removals() {
    // Enough folders for many blocks and restarts.
    let mut dirs = vec![];
    for a in 0..80 {
        for b in 0..70 {
            dirs.push(dir(
                &format!("/w/{a:02}/{b:02}"),
                &[("f", false, 1, T), ("g", false, 1, T), ("h", false, 1, T)],
            ));
        }
        dirs.push(dir(&format!("/w/{a:02}"), &[]));
    }
    let mut old = folders::build(dirs);
    // Removed in the old run, and replaced by a newer run.
    for path in ["/w/07/13", "/w/07/14", "/w/30/00"] {
        let at = old.find_path(Path::new(path)).unwrap();
        old.remove_at(at);
    }
    let newer = folders::build(vec![
        dir("/w/07/14", &[("g", false, 2, T)]),
        dir("/w/07/99", &[]),
        dir("/w/12", &[("h", false, 1, T)]),
    ]);
    let s = Snapshot::of_runs(vec![old, newer]);
    let mut all: Vec<(PathBuf, usize)> = vec![];
    s.each(|f| all.push((f.path(), f.entries().len())));
    for root in [
        "/w", "/w/07", "/w/12", "/w/30", "/w/39/59", "/w/79", "/w/0", "/x", "/",
    ] {
        let mut scoped = vec![];
        s.each_within(Path::new(root), |f, p| {
            assert_eq!(f.path(), p);
            scoped.push((p.to_owned(), f.entries().len()));
        });
        let expected: Vec<_> = all
            .iter()
            .filter(|(p, _)| p.starts_with(root))
            .cloned()
            .collect();
        assert_eq!(scoped, expected, "{root}");
    }
    let mut seven = vec![];
    s.each_within(Path::new("/w/07"), |_, p| seven.push(p.to_owned()));
    assert!(!seven.contains(&PathBuf::from("/w/07/13")));
    assert!(seven.contains(&PathBuf::from("/w/07/99")));
    assert_eq!(
        seven
            .iter()
            .filter(|p| **p == Path::new("/w/07/14"))
            .count(),
        1
    );
}

#[test]
fn reports_answer_only_inside_the_allowed_folders() {
    let s = Arc::new(sample());
    let roots = [PathBuf::from("/r")];
    let ask = |report: Report, within: Vec<PathBuf>| {
        share::answer(
            &s,
            &roots,
            &Request {
                report: Some(report),
                within,
                ..Request::default()
            },
        )
    };
    let outline = |folder: &str| Report::Outline {
        folder: folder.into(),
        depth: 2,
        most: 100,
    };
    let r = ask(outline("/r/Invoices"), vec!["/r/Invoices".into()]);
    assert_eq!(r.outline.unwrap().files, 8);
    for folder in ["/r", "/rx", "/r/Invoices/../../rx"] {
        let r = ask(outline(folder), vec!["/r/Invoices".into()]);
        assert!(r.outline.is_none() && r.error.is_some(), "{folder}");
    }
    let r = ask(
        Report::Survey {
            folder: "/r/Photos".into(),
            limit: 5,
        },
        vec![],
    );
    assert_eq!(r.survey.unwrap().files, 2);
    // A request from a program that knows no reports still parses, and a
    // reply without one too.
    let old: Request = serde_json::from_str(r#"{"text":"a"}"#).unwrap();
    assert!(old.report.is_none());
    let reply: share::Reply =
        serde_json::from_str(r#"{"total":0,"hits":[],"count":0,"scanning":false,"roots":[]}"#)
            .unwrap();
    assert!(reply.outline.is_none() && reply.survey.is_none() && !reply.reports);
    assert!(r.reports);
}
