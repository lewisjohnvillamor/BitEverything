//! What folder sizes cost over a saved index `large` made: adding them all
//! up, the memory they take, keeping them right as folders change one at a
//! time, and what the disk usage view asks for.
//!
//! `cargo run --release --no-default-features --example sizes -- <folder> [--low-memory]`
//!
//! Memory figures come from /proc and are Linux only.
use biteverything::{
    folders::Folders,
    index::Snapshot,
    report,
    search::{Query, Sort},
    sizes::Sizes,
    store,
};
use std::{path::PathBuf, sync::Arc, time::Instant};

fn memory() -> [f64; 2] {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    ["RssAnon:", "RssFile:"].map(|key| {
        let line = status.lines().find_map(|l| l.strip_prefix(key));
        line.and_then(|l| l.split_whitespace().next()?.parse::<f64>().ok())
            .unwrap_or(0.)
            / 1024.
    })
}

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let work = PathBuf::from(&args[1]);
    if args.iter().any(|a| a == "--low-memory") {
        biteverything::folders::spill_to(Some(work.clone()));
    }
    let ms = |from: Instant| from.elapsed().as_secs_f64() * 1000.;
    let loaded = store::load(&work.join("index.bin"), true).expect("an index");
    let mut folders = Folders::from_runs(loaded.runs(), false);
    drop(loaded);
    let first = Arc::new(Snapshot::of_view(folders.view()));
    println!("{} entries in {} folders", first.count, first.folders());
    let before = memory();
    let mut times = vec![];
    for _ in 0..7 {
        let fresh = Sizes::default();
        let began = Instant::now();
        fresh.at(&first);
        times.push(ms(began));
    }
    println!(
        "add up: first {:.1} ms, median {:.1} ms",
        times[0],
        median(times.clone())
    );
    let totals = first.sizes.at(&first).unwrap();
    let after = memory();
    println!(
        "table: {:.2} MiB, {:.1} bytes a folder; process own {:.1} to {:.1} MiB, mapped {:.1} to {:.1} MiB",
        totals.memory() as f64 / 1048576.,
        totals.memory() as f64 / totals.len() as f64,
        before[0],
        after[0],
        before[1],
        after[1],
    );
    let mut paths = vec![];
    let mut n = 0;
    first.each(|f| {
        if n % 1009 == 0 {
            paths.push(f.path());
        }
        n += 1;
    });
    // One file more in one folder at a time, as an index publishes it.
    let sizes = first.sizes.clone();
    let mut times = vec![];
    for i in 0..200 {
        let mut dir = folders.get(&paths[i % paths.len()]).unwrap().copy();
        dir.push(&format!("fresh-{i}.tmp"), false, 1 << 20, 1_900_000_000);
        folders.insert(Arc::new(dir));
        let mut next = Snapshot::of_view(folders.view());
        next.sizes = sizes.clone();
        let began = Instant::now();
        sizes.at(&next);
        times.push(ms(began));
    }
    let worst = times.iter().copied().fold(0., f64::max);
    println!(
        "a change: median {:.3} ms, worst {worst:.3} ms",
        median(times)
    );
    let mut last = Snapshot::of_view(folders.view());
    last.sizes = sizes.clone();
    let last = Arc::new(last);
    let totals = sizes.at(&last).unwrap();
    assert_eq!(totals.all(), Sizes::default().at(&last).unwrap().all());
    let top = &paths[0];
    for (name, root) in [("everything", top), ("one folder", &paths[paths.len() / 2])] {
        let times = (0..7).map(|_| {
            let began = Instant::now();
            report::usage(&last, &totals, Some(root), &[], 100);
            ms(began)
        });
        println!("usage of {name}: median {:.1} ms", median(times.collect()));
    }
    for (name, text, kind) in [
        ("all by size", "", None),
        (
            "folders by size",
            "",
            Some(biteverything::index::Kind::Folder),
        ),
        (
            "folders size:>1gb",
            "size:>1gb",
            Some(biteverything::index::Kind::Folder),
        ),
    ] {
        let q = Query {
            text: text.into(),
            kind,
            sort: Sort::Size,
            descending: true,
            ..Query::default()
        };
        let times = (0..7).map(|_| {
            let found = q.search(last.clone(), || false).unwrap();
            found.elapsed.as_secs_f64() * 1000.
        });
        println!("search {name}: median {:.1} ms", median(times.collect()));
    }
}
