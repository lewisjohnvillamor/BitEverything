//! Every kind of search over a saved index `large` made, one line each, for
//! comparing two builds by turns. Linux only for the disk figures.
//!
//! `tune <folder> [--low-memory] [--cold] [--runs N] [--only text]`
//!
//! `--cold` drops the mapped index from the system's cache before each run
//! and reports what was read from disk as well.
use biteverything::{
    index::Snapshot,
    search::{Query, Sort},
    store,
};
use std::{path::PathBuf, sync::Arc};

// Forget the pages of every mapped index file, here and in the cache.
#[cfg(target_os = "linux")]
fn forget() {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn madvise(at: *mut u8, len: usize, advice: i32) -> i32;
        fn posix_fadvise(fd: i32, from: i64, len: i64, advice: i32) -> i32;
    }
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    for line in maps.lines().filter(|l| l.contains(".map")) {
        let range = line.split(' ').next().unwrap();
        let (a, b) = range.split_once('-').unwrap();
        let (a, b) = (
            usize::from_str_radix(a, 16).unwrap(),
            usize::from_str_radix(b, 16).unwrap(),
        );
        // Clean pages of a read-only shared mapping: read again when wanted.
        unsafe { madvise(a as *mut u8, b - a, 4) };
        let link = format!("/proc/self/map_files/{range}");
        if let Ok(f) = std::fs::File::open(link) {
            unsafe { posix_fadvise(f.as_raw_fd(), 0, 0, 4) };
        }
    }
}
#[cfg(not(target_os = "linux"))]
fn forget() {}

fn read_bytes() -> f64 {
    std::fs::read_to_string("/proc/self/io")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("read_bytes: ")?.parse::<f64>().ok())
        })
        .unwrap_or(0.0)
        / 1048576.0
}

// A query left standing while one folder at a time changes on disk: what each
// change costs when everything is searched again, and when only what changed
// is, with the time all threads took as well.
fn changes(runs: Vec<biteverything::folders::Run>, times: usize) {
    let mut folders = biteverything::folders::Folders::from_runs(runs, false);
    let first = Snapshot::of_view(folders.view());
    let mut paths = vec![];
    let mut n = 0;
    first.each(|f| {
        if n % 1001 == 0 {
            paths.push(f.path());
        }
        n += 1;
    });
    drop(first);
    let cpu = || -> f64 {
        let text = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
        let after = text.rsplit_once(')').map_or("", |t| t.1);
        let f: Vec<f64> = after
            .split_whitespace()
            .map(|w| w.parse().unwrap_or(0.0))
            .collect();
        f.get(11).unwrap_or(&0.0) * 10.0 + f.get(12).unwrap_or(&0.0) * 10.0
    };
    for (label, text, sort, descending) in [
        ("empty best", "", Sort::Best, false),
        ("empty date", "", Sort::Modified, true),
        ("letter e name", "e", Sort::Name, false),
        ("word lib", "lib", Sort::Best, false),
        ("ext:png", "ext:png", Sort::Best, false),
        ("miss", "zzqx", Sort::Best, false),
    ] {
        let q = Query {
            text: text.into(),
            sort,
            descending,
            ..Default::default()
        };
        for follow in [false, true] {
            let data = Arc::new(Snapshot::of_view(folders.view()));
            let mut last = q.search(data, || false).unwrap();
            let mut took = vec![];
            let mut used = 0.0;
            for i in 0..times {
                let mut dir = folders.get(&paths[i % paths.len()]).unwrap().copy();
                dir.push(
                    &format!("fresh-{i}.tmp"),
                    false,
                    1,
                    1_900_000_000 + i as i64,
                );
                folders.insert(Arc::new(dir));
                let data = Arc::new(Snapshot::of_view(folders.view()));
                let from = cpu();
                let r = if follow {
                    q.follow(&q, &last, data, || false).unwrap()
                } else {
                    q.search(data, || false).unwrap()
                };
                used += cpu() - from;
                took.push(r.elapsed.as_secs_f64() * 1000.0);
                last = r;
            }
            took.sort_by(f64::total_cmp);
            println!(
                "{label} {}\t{:.3}\t{}\t{:.2}",
                if follow { "follow" } else { "afresh" },
                took[took.len() / 2],
                last.total,
                used / times as f64
            );
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let work = PathBuf::from(&args[1]);
    let has = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| {
        args.iter()
            .position(|a| a == f)
            .and_then(|i| args.get(i + 1))
    };
    let runs: usize = value("--runs").map_or(5, |v| v.parse().unwrap());
    if has("--low-memory") {
        biteverything::folders::spill_to(Some(work.clone()));
    }
    let began = std::time::Instant::now();
    let loaded = store::load(&work.join("index.bin"), true).expect("an index");
    if has("--changes") {
        return changes(loaded.runs(), runs);
    }
    let data = Arc::new(Snapshot::of_runs(loaded.runs()));
    println!("load\t{:.1}\t0", began.elapsed().as_secs_f64() * 1000.0);
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for key in ["RssAnon:", "RssFile:"] {
        if let Some(l) = status.lines().find(|l| l.starts_with(key)) {
            let kb: f64 = l.split_whitespace().nth(1).unwrap().parse().unwrap();
            println!("{key}\t{:.1}\t0", kb / 1024.0);
        }
    }
    // What follows a search that found nothing.
    for (label, text) in [
        ("typing mistake none", "qqjjzzxx"),
        ("typing mistake one", "confgi"),
        ("typing mistake two", "mircosfot"),
        ("typing mistake three words", "mircosoft confgi reprot"),
        ("typing mistake far", "réprot ext:zzz"),
        (
            "typing mistake twelve words",
            "mircosoft confgi reprot system windows module assets update \
             resources program cache index",
        ),
        ("typing mistake folder none", "qqjjzzxx lib vvkkwwqq"),
        ("typing mistake folder", "porgram confgi"),
        ("typing mistake path", "path:porgram config"),
        ("typing mistake slash", "porgram files/confgi"),
    ] {
        if value("--only").is_some_and(|o| !label.contains(o.as_str())) {
            continue;
        }
        let q = Query {
            text: text.into(),
            ..Default::default()
        };
        let took = |look: &dyn Fn() -> usize| {
            let mut found = 0;
            let mut times: Vec<f64> = (0..runs)
                .map(|_| {
                    let t = std::time::Instant::now();
                    found = look();
                    t.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            (times[times.len() / 2], found)
        };
        let total = |r: Option<biteverything::search::Results>| r.map_or(0, |r| r.total);
        let (ms, found) = took(&|| total(q.meant(data.clone(), || false)));
        let (word, _) = took(&|| total(q.corrected(data.clone(), || false)));
        println!("{label}\t{ms:.3}\t{found}\t0\t(without close matches {word:.3})");
    }
    for (label, text, sort, descending) in [
        ("miss", "zzqx", Sort::Best, false),
        ("near miss", "invoicx", Sort::Best, false),
        ("rare", "quokka", Sort::Best, false),
        ("two words", "invoice readme", Sort::Best, false),
        ("word lib", "lib", Sort::Best, false),
        ("word config", "config", Sort::Best, false),
        ("letter e", "e", Sort::Best, false),
        ("letter e name", "e", Sort::Name, false),
        ("empty name", "", Sort::Name, false),
        ("empty best", "", Sort::Best, false),
        ("empty date", "", Sort::Modified, true),
        ("empty size", "", Sort::Size, true),
        ("ext:png", "ext:png", Sort::Best, false),
        ("ext:ttf size", "ext:ttf", Sort::Size, true),
        ("path:config", "path:config", Sort::Best, false),
        ("path+name", "path:config readme", Sort::Best, false),
        ("date:today", "date:today", Sort::Best, false),
        ("size:>1gb", "size:>1gb", Sort::Size, true),
        ("either", "invoice|quokka", Sort::Best, false),
        ("either type", "ext:ttf|ext:mkv", Sort::Best, false),
        ("group", "<invoice 7>|<lib config>", Sort::Best, false),
        ("wildcard", "inv*7*.pdf", Sort::Best, false),
        ("folder:", "folder:lib", Sort::Best, false),
        ("size range", "size:1mb..5mb", Sort::Size, true),
        ("regex", "regex:^scan-\\d+1\\.png$", Sort::Best, false),
    ] {
        if value("--only").is_some_and(|o| !label.contains(o.as_str())) {
            continue;
        }
        let q = Query {
            text: text.into(),
            sort,
            descending,
            ..Default::default()
        };
        let mut times = vec![];
        let mut read = vec![];
        let mut hits = 0;
        for run in 0..runs + 1 {
            if has("--cold") {
                forget();
            }
            let from = read_bytes();
            let r = q.search(data.clone(), || false).unwrap();
            hits = r.total;
            // The first run warms the caches, where they are kept.
            if run > 0 {
                times.push(r.elapsed.as_secs_f64() * 1000.0);
                read.push(read_bytes() - from);
            }
        }
        times.sort_by(f64::total_cmp);
        read.sort_by(f64::total_cmp);
        println!(
            "{label}\t{:.3}\t{hits}\t{:.1}",
            times[times.len() / 2],
            read[read.len() / 2]
        );
    }
}
