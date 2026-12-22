//! What folders take in all, against sums made afresh, and searches that go
//! by it.
use biteverything::{
    folders::Folders,
    index::{Directory, Kind, Snapshot},
    report,
    search::{Query, Sort},
    sizes::Sizes,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((self.0 >> 33) % n as u64) as usize
    }
}

// Files by path, and folders by path, as a disk would hold them.
#[derive(Default)]
struct Disk {
    files: BTreeMap<PathBuf, u64>,
    folders: BTreeSet<PathBuf>,
}

impl Disk {
    fn list(&self, folder: &Path) -> Arc<Directory> {
        let mut dir = Directory::new(Arc::from(folder));
        let inside = |p: &&PathBuf| p.parent() == Some(folder);
        let name = |p: &Path| p.file_name().unwrap().to_str().unwrap().to_owned();
        for f in self.folders.iter().filter(inside) {
            dir.push(&name(f), true, 4096, 1);
        }
        for (f, size) in self.files.iter().filter(|(p, _)| inside(p)) {
            dir.push(&name(f), false, *size, 1);
        }
        Arc::new(dir)
    }
    fn total(&self, folder: &Path) -> u64 {
        let within = self.files.iter().filter(|(p, _)| p.starts_with(folder));
        within.map(|(_, size)| size).sum()
    }
}

fn sorted(snapshot: &Arc<Snapshot>, query: &Query) -> Vec<PathBuf> {
    let found = query.search(snapshot.clone(), || false).unwrap();
    (0..found.hits.len()).map(|i| found.path(i)).collect()
}

#[test]
fn totals_stay_right_through_any_change() {
    let root = PathBuf::from("/r");
    let mut r = Random(7);
    for seed in 0..6 {
        r.0 ^= seed * 977;
        let mut disk = Disk::default();
        disk.folders.insert(root.clone());
        let mut folders = Folders::default();
        folders.insert(disk.list(&root));
        let sizes = Arc::new(Sizes::default());
        let mut last: Option<(Query, biteverything::search::Results)> = None;
        for step in 0..500 {
            let some = disk
                .folders
                .iter()
                .nth(r.below(disk.folders.len()))
                .unwrap()
                .clone();
            match r.below(9) {
                // A file comes, or one there changes its size.
                0..=3 => {
                    let size = (r.below(1 << 20) as u64) << r.below(20);
                    let name = format!("Fi\u{e9}le {}", r.below(12));
                    disk.files.insert(some.join(name), size);
                    folders.insert(disk.list(&some));
                }
                4 | 5 => {
                    let new = some.join(format!("Folder{}", r.below(5)));
                    if some.components().count() < 9 && disk.folders.insert(new.clone()) {
                        folders.insert(disk.list(&some));
                        folders.insert(disk.list(&new));
                    }
                }
                6 => {
                    if let Some(f) = disk.files.keys().find(|f| f.starts_with(&some)).cloned() {
                        disk.files.remove(&f);
                        folders.insert(disk.list(f.parent().unwrap()));
                    }
                }
                // A folder goes with all it holds, or moves elsewhere.
                n if some != root && r.below(3) == 0 => {
                    let to = disk
                        .folders
                        .iter()
                        .nth(r.below(disk.folders.len()))
                        .unwrap()
                        .join(format!("Moved {step}"));
                    let moves = n == 8 && !to.starts_with(&some);
                    let files: Vec<_> = disk
                        .files
                        .iter()
                        .filter(|(p, _)| p.starts_with(&some))
                        .map(|(p, s)| (p.clone(), *s))
                        .collect();
                    let dirs: Vec<_> = disk
                        .folders
                        .iter()
                        .filter(|p| p.starts_with(&some))
                        .cloned()
                        .collect();
                    folders.remove(&some, |_, _| {});
                    let place = |p: &Path| match p.strip_prefix(&some).unwrap() {
                        rest if rest.as_os_str().is_empty() => to.clone(),
                        rest => to.join(rest),
                    };
                    for (p, size) in files {
                        disk.files.remove(&p);
                        if moves {
                            disk.files.insert(place(&p), size);
                        }
                    }
                    for p in &dirs {
                        disk.folders.remove(p);
                        if moves {
                            disk.folders.insert(place(p));
                        }
                    }
                    folders.insert(disk.list(some.parent().unwrap()));
                    if moves {
                        folders.insert(disk.list(to.parent().unwrap()));
                        for p in &dirs {
                            folders.insert(disk.list(&place(p)));
                        }
                    }
                }
                _ => {}
            }
            match r.below(12) {
                0 | 1 => folders.flush(),
                2 => folders.compact(),
                _ => {}
            }
            // Several changes are often shown as one.
            if r.below(3) == 0 {
                continue;
            }
            let mut snapshot = Snapshot::of_view(folders.view());
            snapshot.sizes = sizes.clone();
            let snapshot = Arc::new(snapshot);
            let totals = sizes.at(&snapshot).unwrap();
            for f in &disk.folders {
                assert_eq!(totals.folder(f), Some(disk.total(f)), "{step} {f:?}");
            }
            assert_eq!(totals.all(), disk.total(&root));
            // Nothing is kept of folders that are gone. The one more is all
            // there is, above every location.
            assert_eq!(totals.len(), disk.folders.len() + 1, "{step}");
            assert_eq!(totals.folder(&root.join("none")), None);
            if step % 5 != 0 {
                continue;
            }
            // Searches that go by it, afresh and from the one before.
            let by_size = r.below(2) == 0;
            let query = Query {
                text: if by_size { "folder: size:>1mb" } else { "" }.into(),
                // Chosen at the side or typed.
                kind: (!by_size || r.below(2) == 0).then_some(Kind::Folder),
                sort: Sort::Size,
                descending: r.below(2) == 0,
                ..Query::default()
            };
            let mut want: Vec<_> = disk
                .folders
                .iter()
                .filter(|f| **f != root)
                .map(|f| (disk.total(f), f.clone()))
                .filter(|(bytes, _)| !by_size || *bytes > 1 << 20)
                .collect();
            want.sort_by_key(|w| w.0);
            if query.descending {
                want.reverse();
            }
            let want: Vec<u64> = want.into_iter().map(|w| w.0).collect();
            let got = sorted(&snapshot, &query);
            assert_eq!(got.iter().map(|p| disk.total(p)).collect::<Vec<_>>(), want);
            if let Some((was, earlier)) = &last {
                let again = was
                    .follow(was, earlier, snapshot.clone(), || false)
                    .unwrap();
                let paths: Vec<_> = (0..again.hits.len()).map(|i| again.path(i)).collect();
                assert_eq!(paths, sorted(&snapshot, was));
            }
            last = Some((
                query.clone(),
                query.search(snapshot.clone(), || false).unwrap(),
            ));
            // The view of what takes space adds up to the same.
            let usage = report::usage(&snapshot, &totals, Some(&root), &[], 5).unwrap();
            assert_eq!(usage.bytes, disk.total(&root));
            assert_eq!(usage.folders as usize, disk.folders.len() - 1);
            assert_eq!(usage.files as usize, disk.files.len());
            let listed: u64 = usage.items.iter().map(|i| i.bytes).sum();
            assert_eq!(listed + usage.smaller.1, usage.bytes);
            let mut biggest: Vec<u64> = disk.files.values().copied().collect();
            biggest.sort_unstable_by(|a, b| b.cmp(a));
            biggest.truncate(5);
            let named: Vec<u64> = usage.largest.iter().map(|f| f.bytes).collect();
            assert_eq!(named, biggest);
            assert!(usage.largest.iter().all(|f| disk.files[&f.path] == f.bytes));
        }
    }
}

fn dir(path: &str, entries: &[(&str, bool, u64)]) -> Directory {
    let mut d = Directory::new(Arc::from(Path::new(path)));
    for (name, folder, size) in entries {
        d.push(name, *folder, *size, 1);
    }
    d
}

fn sample() -> Arc<Snapshot> {
    Arc::new(Snapshot::from_dirs(vec![
        dir(
            "/",
            &[("home", true, 0), ("closed", true, 0), ("swap", false, 50)],
        ),
        dir(
            "/home",
            &[("Clips", true, 0), ("Notes", true, 0), ("a.txt", false, 9)],
        ),
        dir(
            "/home/Clips",
            &[("one.mp4", false, 900), ("cover.jpg", false, 30)],
        ),
        dir("/home/Notes", &[]),
    ]))
}

#[test]
fn a_size_is_a_folders_total_only_where_folders_are_asked_for() {
    let data = sample();
    let find = |text: &str, kind| {
        let query = Query {
            text: text.into(),
            kind,
            sort: Sort::Name,
            ..Query::default()
        };
        let names = sorted(&data, &query).into_iter();
        names
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(find("size:>100", Some(Kind::Folder)), ["Clips", "home"]);
    assert_eq!(find("size:930", Some(Kind::Folder)), ["Clips"]);
    assert_eq!(find("size:<100", Some(Kind::Folder)), ["Notes"]);
    assert_eq!(find("size:>100", None), ["one.mp4"]);
    // As good as choosing Folders is to type it, alone or in a group.
    assert_eq!(find("folder: size:>100", None), ["Clips", "home"]);
    assert_eq!(find("!file: size:930", None), ["Clips"]);
    assert_eq!(find("folder: size:<100|clips", None), ["Clips", "Notes"]);
    assert_eq!(find("<folder: size:930>|a.txt", None), ["a.txt", "Clips"]);
    assert_eq!(find("folder: !size:>100", None), ["closed", "Notes"]);
    assert_eq!(find("file: size:>40", None), ["one.mp4", "swap"]);
    assert_eq!(find("size:>100 folder:|mp4", None), ["one.mp4"]);
    // One that is not indexed has no size, not one of nothing.
    assert_eq!(
        data.sizes.latest().unwrap().folder(Path::new("/closed")),
        None
    );
    let all = Query {
        sort: Sort::Size,
        descending: true,
        ..Query::default()
    };
    let paths = sorted(&data, &all);
    let want = [
        "/home",
        "/home/Clips",
        "/home/Clips/one.mp4",
        "/swap",
        "/home/Clips/cover.jpg",
        "/home/a.txt",
        "/home/Notes",
        "/closed",
    ];
    assert_eq!(paths, want.map(PathBuf::from));
}

#[test]
fn a_first_scan_shows_no_half_sums() {
    let mut data = Arc::into_inner(sample()).unwrap();
    data.scanning = true;
    assert!(data.sizes.at(&data).is_none());
    // A saved index is whole, though it is still being checked.
    data.restored = true;
    assert_eq!(data.sizes.at(&data).unwrap().all(), 989);
}

#[test]
fn usage_tells_what_takes_the_space() {
    let data = sample();
    let totals = data.sizes.at(&data).unwrap();
    let usage = |root: Option<&str>| {
        let roots = [PathBuf::from("/")];
        report::usage(&data, &totals, root.map(Path::new), &roots, 2)
    };
    let home = usage(Some("/home")).unwrap();
    assert_eq!((home.bytes, home.files, home.folders), (939, 3, 2));
    let items: Vec<_> = home.items.iter().map(|i| (&*i.name, i.bytes)).collect();
    assert_eq!(items, [("Clips", 930), ("a.txt", 9), ("Notes", 0)]);
    assert_eq!(home.items[0].mostly, Some(Kind::Video));
    assert_eq!(home.items[0].inside[0].name, "one.mp4");
    assert_eq!(home.items[2].mostly, None);
    let kinds: Vec<_> = home.kinds.iter().map(|k| (k.0, k.2)).collect();
    assert_eq!(
        kinds,
        [(Kind::Video, 900), (Kind::Image, 30), (Kind::Document, 9)]
    );
    assert_eq!(home.largest[0].path, Path::new("/home/Clips/one.mp4"));
    assert_eq!(home.largest.len(), 2);
    let all = usage(None).unwrap();
    assert_eq!((all.items.len(), all.items[0].bytes), (1, 989));
    assert_eq!(all.items[0].inside[0].mostly, Some(Kind::Video));
    assert!(usage(Some("/closed")).is_none());
}
