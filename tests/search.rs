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
    Arc::new(Snapshot {
        count: dir.entries.len(),
        dirs: vec![Arc::new(dir)],
        ..Default::default()
    })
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
    #[cfg(not(windows))]
    let root = fs::canonicalize(&tmp.0).unwrap();
    #[cfg(windows)]
    let root = tmp.0.clone();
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
        index::run(settings, quit, |s| {
            let _ = tx.send(s);
        })
    });
    let expect = |wanted: &[&str]| {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let s = rx
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .expect("missing filesystem update");
            assert!(!s.watch_failed);
            let results = Query::default().search(Arc::new(s), || false).unwrap();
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
        let r = Query::default()
            .search(Arc::new(updated), || false)
            .unwrap();
        if let Some(i) = r.position(&root.join("Keep.PDF"))
            && r.row(i).1.size == 12
        {
            break;
        }
    }
    assert_eq!(
        before
            .row(before.position(&root.join("Keep.PDF")).unwrap())
            .1
            .size,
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
    let snapshot = Arc::new(Snapshot {
        count: names.len(),
        dirs: vec![Arc::new(dir)],
        ..Default::default()
    });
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
            .filter(|s| s.to_lowercase().contains(&pattern.to_lowercase()))
            .cloned()
            .collect();
        let mut actual: Vec<_> = (0..r.total)
            .map(|i| {
                let (dir, e) = r.row(i);
                dir.name(e).to_owned()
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
    let mut data = Snapshot::default();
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
        data.count += block.entries.len();
        data.dirs.push(Arc::new(block));
    }
    let data = Arc::new(data);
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
    let data = Arc::new(Snapshot {
        dirs: vec![Arc::new(dir)],
        count: 3,
        ..Default::default()
    });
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
