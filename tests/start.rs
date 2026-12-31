//! The list there is before anything is typed, without the files that programs
//! keep for themselves. `Query::own` asks for it.
use biteverything::{
    folders::Folders,
    index::{Directory, Kind, Snapshot},
    search::{Query, Results, Sort},
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

const ME: &str = "C:/Users/me";

// Files by their whole path, each with its time. The folders above them are
// listed too, from the drive on.
fn listed(files: &[(&str, i64)]) -> Vec<Directory> {
    let mut all: BTreeMap<PathBuf, BTreeMap<String, (bool, i64)>> = BTreeMap::new();
    for (path, time) in files {
        let path = Path::new(path);
        let mut above = path.ancestors();
        let mut below = above.next().unwrap();
        for folder in above {
            // What a drive's own folder lies in here, but not on Windows.
            if folder.as_os_str().is_empty() {
                break;
            }
            let name = below.file_name().unwrap().to_str().unwrap().to_owned();
            let entry = (below != path, if below == path { *time } else { 1 });
            all.entry(folder.to_owned())
                .or_default()
                .entry(name)
                .or_insert(entry);
            below = folder;
        }
    }
    let dirs = all.into_iter().map(|(path, names)| {
        let mut dir = Directory::new(Arc::from(&*path));
        for (name, (folder, time)) in names {
            dir.push(&name, folder, 10, time);
        }
        dir
    });
    dirs.collect()
}

fn index(files: &[(&str, i64)]) -> Arc<Snapshot> {
    Arc::new(Snapshot::from_dirs(listed(files)))
}

fn start(locations: &[&str]) -> Query {
    Query {
        own: Some(Arc::new(locations.iter().map(PathBuf::from).collect())),
        ..Query::default()
    }
}

fn paths(r: &Results) -> Vec<String> {
    let path = |i| r.path(i).to_str().unwrap().replace('\\', "/");
    (0..r.hits.len()).map(path).collect()
}

fn files(r: &Results) -> Vec<String> {
    let rows = paths(r).into_iter().enumerate();
    let file = |(i, _): &(usize, String)| r.row(*i).1.kind() != Kind::Folder;
    rows.filter(file).map(|(_, path)| path).collect()
}

fn find(q: &Query, data: &Arc<Snapshot>) -> Results {
    let r = q.search(data.clone(), || false).unwrap();
    assert_eq!(r.total, r.hits.len());
    r
}

const DISK: [(&str, i64); 9] = [
    ("C:/Users/me/AppData/Local/Browser/Cache/data_1", 900),
    ("C:/Users/me/AppData/Roaming/Mail/inbox.db", 800),
    ("C:/Windows/System32/config.log", 700),
    ("C:/ProgramData/Updater/state.json", 650),
    ("C:/Users/me/code/shop/node_modules/a/index.js", 600),
    ("C:/Users/me/code/shop/.git/HEAD", 550),
    ("C:/Users/me/Documents/taxes.xlsx", 500),
    ("C:/Users/me/code/shop/main.js", 400),
    ("C:/Users/me/Pictures/beach.jpg", 300),
];

#[test]
fn the_start_list_is_the_persons_own() {
    let data = index(&DISK);
    let q = start(&["C:/"]);
    let r = find(&q, &data);
    let own = [
        "C:/Users/me/Documents/taxes.xlsx",
        "C:/Users/me/code/shop/main.js",
        "C:/Users/me/Pictures/beach.jpg",
    ];
    assert_eq!(files(&r), own);
    assert!(r.left_out);
    // Nor are the folders themselves there, whose times change as well.
    for gone in ["Windows", "ProgramData", "node_modules", ".git", "Roaming"] {
        assert!(!paths(&r).iter().any(|p| p.ends_with(gone)), "{gone}");
    }
    assert!(paths(&r).contains(&"C:/Users/me/code/shop".to_owned()));
    // The other way to ask for the newest first, and a page of one.
    let by_time = Query {
        sort: Sort::Modified,
        descending: true,
        ..q.clone()
    };
    assert_eq!(files(&find(&by_time, &data)), own);
    let short = Query {
        limit: 1,
        ..q.clone()
    };
    let short = short.search(data.clone(), || false).unwrap();
    assert_eq!((short.total, paths(&short)), (r.total, vec![own[0].into()]));
    // A kind keeps it so.
    let code = Query {
        kind: Some(Kind::Code),
        ..q
    };
    assert_eq!(files(&find(&code, &data)), [own[1]]);
}

#[test]
fn nothing_else_leaves_anything_out() {
    let data = index(&DISK);
    let own = start(&["C:/"]);
    // Who does not ask for it, as `bite` and assistants do not.
    let plain = Query::default();
    assert!(plain.own.is_none());
    let all = find(&plain, &data);
    assert!(all.total == data.count && !all.left_out);
    assert_eq!(files(&all), DISK.map(|f| f.0));
    let alike = |q: Query| {
        let asked = find(&q, &data);
        let plain = Query { own: None, ..q };
        assert_eq!(paths(&asked), paths(&find(&plain, &data)));
        assert!(!asked.left_out);
        asked.total
    };
    for (sort, descending) in [
        (Sort::Best, true),
        (Sort::Modified, false),
        (Sort::Size, true),
        (Sort::Size, false),
        (Sort::Name, false),
        (Sort::Location, false),
    ] {
        let q = own.clone();
        let q = Query {
            sort,
            descending,
            ..q
        };
        assert_eq!(alike(q), data.count);
    }
    for text in ["d", "data_1", "ext:db", "!taxes", "size:>1", "path:AppData"] {
        let q = own.clone();
        assert!(
            alike(Query {
                text: text.into(),
                ..q
            }) > 0,
            "{text}"
        );
    }
    for scope in ["C:/Users/me/AppData", "C:/Users"] {
        let q = own.clone();
        let scope = Some(scope.into());
        assert!(alike(Query { scope, ..q }) > 0);
    }
    let q = own.clone();
    let within = vec!["C:/Users/me/AppData".into()];
    assert!(alike(Query { within, ..q }) > 0);
    // Blanks are nothing typed.
    let blank = Query {
        text: "  ".into(),
        ..own.clone()
    };
    assert_eq!(paths(&find(&blank, &data)), paths(&find(&own, &data)));
}

#[test]
fn a_location_chosen_in_such_a_place_is_listed() {
    let app = "C:/Users/me/AppData/Roaming/Notes";
    let mut disk = vec![
        ("C:/Users/me/AppData/Roaming/Notes/today.txt", 900),
        ("C:/Users/me/AppData/Roaming/Notes/old/may.txt", 800),
        ("C:/Users/me/AppData/Roaming/Notes/Cache/x", 950),
    ];
    let own = [disk[0].0, disk[1].0];
    let r = find(&start(&[app]), &index(&disk));
    assert_eq!(files(&r), own);
    assert!(r.left_out);
    // Beside a location like any other.
    let documents = "C:/Users/me/Documents";
    disk.push(("C:/Users/me/Documents/taxes.xlsx", 850));
    let r = find(&start(&[documents, app]), &index(&disk));
    assert_eq!(files(&r), [own[0], disk[3].0, own[1]]);
    // AppData itself, of which only the three folders in it are judged so.
    let data = "C:/Users/me/AppData";
    let r = find(&start(&[documents, data]), &index(&disk));
    assert_eq!(files(&r), [own[0], disk[3].0, own[1]]);
    assert!(r.left_out);
    // On Unix a folder hidden by its name.
    let dots = index(&[("/home/me/.config/app/rc", 5), ("/home/me/.local/x", 6)]);
    let r = find(&start(&["/home/me/.config"]), &dots);
    assert_eq!(files(&r), ["/home/me/.config/app/rc"]);
    // The copy of another's code, chosen itself.
    let code = [("/me/app/go.mod", 9), ("/me/app/vendor/lib/a.go", 8)];
    let r = find(&start(&["/me/app"]), &index(&code));
    assert_eq!(files(&r), ["/me/app/go.mod"]);
    assert!(!paths(&r).contains(&"/me/app/vendor".to_owned()));
    let r = find(&start(&["/me/app/vendor"]), &index(&code[1..]));
    assert_eq!(files(&r), [code[1].0]);
}

// An empty page would say that nothing is there.
#[test]
fn where_all_are_of_programs_all_are_listed() {
    let q = start(&["C:/"]);
    let only = index(&[("C:/Windows/a.log", 5), ("C:/Windows/b.log", 6)]);
    let first = find(&q, &only);
    assert_eq!(first.total, only.count);
    assert!(!first.left_out);
    // Also for a kind, and as they change.
    let images = Query {
        kind: Some(Kind::Image),
        ..q.clone()
    };
    let mut disk = DISK.to_vec();
    disk[8].0 = "C:/Windows/wall.jpg";
    assert_eq!(
        files(&find(&images, &index(&disk))),
        ["C:/Windows/wall.jpg"]
    );
    let more = index(&[("C:/Windows/a.log", 5), ("C:/Windows/c.log", 7)]);
    let next = q.follow(&q, &first, more.clone(), || false).unwrap();
    assert_eq!(files(&next), ["C:/Windows/c.log", "C:/Windows/a.log"]);
    // One of the person's own comes, and goes again.
    let own = index(&[("C:/Windows/a.log", 5), ("C:/letter.txt", 1)]);
    let next = q.follow(&q, &next, own, || false).unwrap();
    assert_eq!(files(&next), ["C:/letter.txt"]);
    assert!(next.left_out);
    let next = q.follow(&q, &next, more, || false).unwrap();
    assert_eq!(next.total, next.snapshot.count);
    assert!(!next.left_out);
}

#[test]
fn the_first_letter_is_looked_for_everywhere() {
    let data = index(&DISK);
    let q = start(&["C:/"]);
    let before = find(&q, &data);
    let mut later = DISK.to_vec();
    later.push(("C:/Users/me/AppData/Local/Browser/data_2", 950));
    for now in [data.clone(), index(&later)] {
        for text in ["d", "data", "inbox", "wind", "roaming"] {
            let typed = Query {
                text: text.into(),
                ..q.clone()
            };
            assert!(!typed.narrows(&q));
            let after = typed.follow(&q, &before.basis(), now.clone(), || false);
            let after = after.unwrap();
            let plain = Query {
                own: None,
                ..typed.clone()
            };
            assert_eq!(paths(&after), paths(&find(&plain, &now)), "{text}");
            assert!(paths(&after).iter().any(|p| {
                p.contains("AppData/") || p.contains("Windows") || p.contains("Roaming")
            }));
            // And taken off again.
            let back = q.follow(&typed, &after.basis(), now.clone(), || false);
            assert_eq!(paths(&back.unwrap()), paths(&find(&q, &now)));
        }
    }
    // Close matches too, and what a wrong letter meant.
    let close = |text: &str| Query {
        text: text.into(),
        ..q.clone()
    };
    let loose = close("mail inbox").loosely(data.clone(), || false).unwrap();
    assert_eq!(files(&loose), [DISK[1].0]);
    let meant = close("inbxo").meant(data, || false).unwrap();
    assert_eq!(files(&meant), [DISK[1].0]);
}

#[test]
fn what_programs_write_leaves_the_list_as_it_is() {
    let q = start(&["C:/"]);
    let mut folders = Folders::with_ids(false);
    for dir in listed(&DISK) {
        folders.insert(Arc::new(dir));
    }
    folders.flush();
    let first = find(&q, &Arc::new(Snapshot::of_view(folders.view())));
    let cache = format!("{ME}/AppData/Local/Browser/Cache");
    let put = |folders: &mut Folders, path: &str, names: &[(&str, i64)]| {
        let mut dir = Directory::new(Arc::from(Path::new(path)));
        for (name, time) in names {
            dir.push(name, false, 10, *time);
        }
        folders.insert(Arc::new(dir));
        Arc::new(Snapshot::of_view(folders.view()))
    };
    let mut last = first.basis();
    for n in 0..5 {
        let now = put(&mut folders, &cache, &[("data_1", 1000 + n), ("data_9", n)]);
        let next = q.follow(&q, &last, now, || false).unwrap();
        assert!(next.looks_like(&last) && next.looks_like(&first));
        assert_eq!(paths(&next), paths(&first));
        assert!(next.left_out && next.snapshot.count > first.snapshot.count);
        last = next.basis();
    }
    // One of the person's own does change it, by its time alone.
    let documents = format!("{ME}/Documents");
    let now = put(&mut folders, &documents, &[("taxes.xlsx", 501)]);
    let next = q.follow(&q, &last, now, || false).unwrap();
    assert_eq!(paths(&next), paths(&first));
    assert!(!next.looks_like(&last));
    let now = put(&mut folders, &documents, &[("rent.xlsx", 501)]);
    let after = q.follow(&q, &next, now, || false).unwrap();
    assert_eq!(files(&after)[0], format!("{documents}/rent.xlsx"));
    assert!(!after.looks_like(&next));
    // Without any switch the first of them is on top.
    let plain = Query::default();
    assert!(files(&find(&plain, &after.snapshot))[0].starts_with(&cache));
}

// What decides that lies elsewhere: the sign of a project beside `vendor`, and
// the last folder of programs that goes.
#[test]
fn a_change_far_from_what_is_left_out_is_taken_in() {
    let mut folders = Folders::with_ids(false);
    let put = |folders: &mut Folders, path: &str, names: &[&str]| {
        let mut dir = Directory::new(Arc::from(Path::new(path)));
        names.iter().for_each(|n| dir.push(n, false, 10, 5));
        folders.insert(Arc::new(dir));
    };
    // So many that they lie in blocks of their own.
    for n in 0..30_000 {
        put(&mut folders, &format!("/me/app/{n:05}"), &["b.txt"]);
    }
    put(&mut folders, "/me/app", &["main.go"]);
    put(&mut folders, "/me/app/vendor/lib", &["a.go"]);
    put(&mut folders, "/zoe/.cache", &["x"]);
    folders.flush();
    let q = start(&["/me", "/zoe"]);
    let first = Arc::new(Snapshot::of_view(folders.view()));
    let mut last = q.search(first, || false).unwrap();
    assert!(last.left_out && last.total == 30_002);
    let mut step = |folders: &mut Folders, total, left_out| {
        let now = Arc::new(Snapshot::of_view(folders.view()));
        let afresh = q.search(now.clone(), || false).unwrap();
        let r = q.follow(&q, &last.basis(), now, || false).unwrap();
        assert_eq!((r.total, r.left_out), (total, left_out));
        assert_eq!(paths(&r), paths(&afresh));
        assert!(r.looks_like(&afresh));
        last = r;
    };
    put(&mut folders, "/me/app", &["main.go", "go.mod"]);
    step(&mut folders, 30_002, true);
    put(&mut folders, "/me/app", &["main.go"]);
    step(&mut folders, 30_002, true);
    folders.remove(Path::new("/zoe/.cache"), |_, _| {});
    step(&mut folders, 30_002, false);
}

// Followed through many changes it is what a search afresh gives, and that is
// all but what lies in or is such a folder.
#[test]
fn a_list_that_follows_changes_is_the_one_made_afresh() {
    const PLACES: [(&str, bool); 9] = [
        ("C:/Users/me/AppData/Local/Browser", true),
        ("C:/Users/me/AppData/Roaming/Notes", false),
        ("C:/Users/me/AppData/Roaming/Notes/Cache", true),
        ("C:/Users/me/AppData/Roaming/Mail", true),
        ("C:/Users/me/Documents", false),
        ("C:/Users/me/Documents/2026", false),
        ("C:/Users/me/code/app/.git", true),
        ("C:/Users/me/code/app", false),
        ("C:/Windows/Logs", true),
    ];
    let mut seed = 7_u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    for limit in [3, 40, 2000] {
        let q = Query {
            limit,
            ..start(&["C:/", "C:/Users/me/AppData/Roaming/Notes"])
        };
        let mut folders = Folders::with_ids(false);
        let mut disk: BTreeMap<&str, Vec<(String, i64)>> = BTreeMap::new();
        let mut last: Option<Results> = None;
        for step in 0..300 {
            for _ in 0..=next(3) {
                let place = PLACES[next(PLACES.len())].0;
                let names: Vec<_> = (0..next(30))
                    .map(|i| (format!("{i}.txt"), next(5_000) as i64))
                    .collect();
                let mut dir = Directory::new(Arc::from(Path::new(place)));
                for (name, time) in &names {
                    dir.push(name, false, 10, *time);
                }
                folders.insert(Arc::new(dir));
                disk.insert(place, names);
            }
            if step % 40 == 0 {
                folders.flush();
            }
            let now = Arc::new(Snapshot::of_view(folders.view()));
            let own = |p: &&str| {
                PLACES
                    .iter()
                    .any(|(place, programs)| place == p && !programs)
            };
            let total: usize = disk.iter().filter(|(p, _)| own(p)).map(|d| d.1.len()).sum();
            let afresh = q.search(now.clone(), || false).unwrap();
            let r = match &last {
                Some(was) => q.follow(&q, was, now, || false).unwrap(),
                None => q.search(now, || false).unwrap(),
            };
            assert_eq!(paths(&r), paths(&afresh), "{limit}, {step}");
            assert_eq!(r.total, afresh.total);
            assert!(r.looks_like(&afresh), "{limit}, {step}");
            if total > 0 {
                assert_eq!(r.total, total);
            }
            last = Some(r.basis());
        }
    }
}
