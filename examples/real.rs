//! Index real folders, then time typical searches over them.
//! `cargo run --release --no-default-features --example real -- /usr /opt`
use biteverything::{
    index::{self, Settings},
    search::Query,
};
use std::sync::{Arc, atomic::AtomicBool, mpsc::channel};

fn main() {
    let roots: Vec<_> = std::env::args_os().skip(1).map(Into::into).collect();
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    let settings = Settings {
        roots,
        hidden: true,
        excluded: vec![],
    };
    std::thread::spawn(move || index::run(settings, None, quit, move |s| drop(tx.send(s))));
    let data = loop {
        let s = rx.recv().unwrap();
        if !s.scanning {
            break s;
        }
    };
    println!("{} entries in {} folders", data.count, data.dirs.len());
    for text in [
        "lib",
        "config",
        "readme",
        "python3",
        "zzqx",
        "libssl.so",
        ".h ext:h",
    ] {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        let mut timings = vec![];
        let mut hits = 0;
        for _ in 0..21 {
            let page = query.search(data.clone(), || false).unwrap();
            hits = page.total;
            timings.push(page.elapsed.as_secs_f64() * 1000.);
        }
        timings.sort_by(f64::total_cmp);
        println!("{text:>12} {hits:>8} hits  median {:.3} ms", timings[10]);
    }
    // Typing a word letter by letter: each keystroke either searches
    // everything or narrows the previous keystroke's folders.
    for word in ["config", "readme", "libssl"] {
        let (mut full, mut narrow) = (0., 0.);
        let mut earlier: Option<(Query, biteverything::search::Results)> = None;
        for end in 1..=word.len() {
            let query = Query {
                text: word[..end].into(),
                ..Query::default()
            };
            let mut a = vec![];
            let mut b = vec![];
            for _ in 0..21 {
                a.push(
                    query
                        .search(data.clone(), || false)
                        .unwrap()
                        .elapsed
                        .as_secs_f64(),
                );
                if let Some((was, basis)) = &earlier
                    && query.narrows(was)
                {
                    b.push(query.refine(basis, || false).unwrap().elapsed.as_secs_f64());
                }
            }
            a.sort_by(f64::total_cmp);
            b.sort_by(f64::total_cmp);
            full += a[10] * 1000.;
            narrow += b.get(10).unwrap_or(&a[10]) * 1000.;
            let r = query.search(data.clone(), || false).unwrap();
            earlier = Some((query, r.basis()));
        }
        println!("typing {word:>8}: {full:.3} ms searching everything, {narrow:.3} ms narrowing");
    }
}
