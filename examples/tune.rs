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
    let loaded = store::load(&work.join("index.bin"), true).expect("an index");
    let data = Arc::new(Snapshot::of_runs(loaded.runs()));
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    for key in ["RssAnon:", "RssFile:"] {
        if let Some(l) = status.lines().find(|l| l.starts_with(key)) {
            let kb: f64 = l.split_whitespace().nth(1).unwrap().parse().unwrap();
            println!("{key}\t{:.1}\t0", kb / 1024.0);
        }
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
