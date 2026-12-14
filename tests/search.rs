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
    let tmp = Temp(
        std::env::temp_dir().join(format!(
            "bit-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )),
    );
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
                break;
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
    stop.store(true, Ordering::Release);
    handle.join().unwrap();
}
