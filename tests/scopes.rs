//! Scopes and limits as callers spell them.
use biteverything::{
    index::{Directory, Snapshot},
    search::Query,
    share,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

fn snap() -> Arc<Snapshot> {
    let mut a = Directory::new(Arc::from(Path::new("/r/docs")));
    a.push("report.txt", false, 1, 1);
    let mut b = Directory::new(Arc::from(Path::new("/r/docs/sub")));
    b.push("report2.txt", false, 1, 1);
    Arc::new(Snapshot::from_dirs(vec![a, b]))
}

#[test]
fn a_scope_spelled_with_a_trailing_slash_holds_its_folder() {
    let s = snap();
    for (scope, within) in [
        (Some(PathBuf::from("/r/docs/")), vec![]),
        (None, vec![PathBuf::from("/r/docs/")]),
    ] {
        let q = Query {
            text: "report".into(),
            scope: scope.clone(),
            within: within.clone(),
            ..Query::default()
        };
        let r = q.search(s.clone(), || false).unwrap();
        let paths: Vec<_> = (0..r.hits.len()).map(|i| r.path(i)).collect();
        assert_eq!(r.total, 2, "{scope:?} {within:?}: {paths:?}");
    }
    let rep = share::answer(
        &s,
        &[PathBuf::from("/r")],
        &share::Request {
            text: "report".into(),
            limit: 50,
            within: vec![PathBuf::from("/r/docs/")],
            ..Default::default()
        },
    );
    assert_eq!(rep.count, 2);
}

#[test]
fn overlapping_limits_count_each_folder_once() {
    let s = snap();
    let rep = share::answer(
        &s,
        &[PathBuf::from("/r")],
        &share::Request {
            text: "report".into(),
            limit: 50,
            within: vec![PathBuf::from("/r/docs"), PathBuf::from("/r/docs/sub")],
            ..Default::default()
        },
    );
    assert_eq!(rep.count, 2);
}
