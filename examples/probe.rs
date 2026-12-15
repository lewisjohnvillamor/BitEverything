//! Line-oriented benchmark adapter, never linked into the desktop app.
use biteverything::{
    index::{self, Settings},
    search::Query,
};
use std::{
    io::{self, Write},
    sync::{Arc, atomic::AtomicBool, mpsc::channel},
    thread,
};

fn main() {
    let root = std::env::args_os()
        .nth(1)
        .expect("expected fixture directory")
        .into();
    let (tx, rx) = channel();
    thread::spawn(move || {
        index::run(
            Settings {
                roots: vec![root],
                hidden: false,
                excluded: vec![],
                persist: false,
            },
            None,
            Arc::new(AtomicBool::new(false)),
            |s| {
                if !s.scanning {
                    let _ = tx.send(s);
                }
            },
        )
    });
    let mut data = rx.recv().unwrap();
    assert!(!data.watch_failed && data.skipped == 0);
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
}
