//! Line-oriented benchmark adapter, never linked into the desktop app.
//!
//!   probe <index file or -> <folder>...
//!
//! Prints the number of entries once the index has settled, then answers
//! `<limit> <text>` lines with a count and that many paths. Timings of the
//! launch go to standard error, every update of the index with them when
//! `BIT_TRACE` is set.
use biteverything::{
    index::{self, Settings},
    search::Query,
};
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::channel,
    },
    thread,
    time::Instant,
};

fn main() {
    let started = Instant::now();
    let mut args = std::env::args_os().skip(1);
    let cache = args.next().filter(|a| a != "-").map(PathBuf::from);
    let roots: Vec<PathBuf> = args.map(PathBuf::from).collect();
    assert!(
        !roots.is_empty(),
        "expected an index file or - and a folder"
    );
    let hidden = std::env::var_os("BIT_HIDDEN").is_some();
    let trace = std::env::var_os("BIT_TRACE").is_some();
    let (tx, rx) = channel();
    let shown = AtomicBool::new(false);
    let saved = cache.is_some();
    let file = cache.clone();
    thread::spawn(move || {
        index::run(
            Settings {
                roots,
                hidden,
                excluded: vec![],
                persist: saved,
            },
            cache,
            Arc::new(AtomicBool::new(false)),
            |s| {
                let after = started.elapsed().as_secs_f64() * 1000.;
                if trace {
                    let state = (s.scanning, s.restored, s.count, s.dirs.len());
                    eprintln!("{after:.1} ms: scanning, restored, entries, folders {state:?}");
                }
                if s.restored && !shown.swap(true, Ordering::Relaxed) {
                    eprintln!("saved index shown after {after:.1} ms, {} entries", s.count);
                }
                if !s.scanning {
                    let _ = tx.send(s);
                }
            },
        )
    });
    let mut data = rx.recv().unwrap();
    let settled = std::time::SystemTime::now();
    let after = started.elapsed().as_secs_f64() * 1000.;
    eprintln!(
        "settled after {after:.1} ms, {} entries in {} folders, {} skipped",
        data.count,
        data.dirs.len(),
        data.skipped
    );
    // A fixture is read in full. A real volume always holds something private.
    assert!(saved || (!data.watch_failed && data.skipped == 0));
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(out, "{}", data.count).unwrap();
    out.flush().unwrap();
    for line in io::stdin().lines().map_while(Result::ok) {
        if let Some(last) = rx.try_iter().last() {
            data = last;
        }
        let (mode, text) = line.split_once(' ').unwrap();
        let results = Query {
            text: text.into(),
            limit: mode.parse().unwrap(),
            ..Default::default()
        }
        .search(data.clone(), || false)
        .unwrap();
        writeln!(out, "{}", results.total).unwrap();
        for i in 0..results.hits.len() {
            writeln!(out, "{}", results.path(i).display()).unwrap();
        }
        out.flush().unwrap();
    }
    // The index is written a moment after it settles. With `BIT_SAVE` set,
    // give that a chance when the questions end early, so that the next
    // launch can start from it.
    let written = |file: &PathBuf| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    if let Some(file) = file.filter(|_| std::env::var_os("BIT_SAVE").is_some()) {
        let until = Instant::now() + std::time::Duration::from_secs(20);
        while written(&file).is_none_or(|at| at < settled) && Instant::now() < until {
            thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
