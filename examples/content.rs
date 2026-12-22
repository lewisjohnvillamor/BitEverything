//! Index real folders, then time searches inside their files.
//! `cargo run --release --no-default-features --example content -- FOLDER -- 'content:word' ...`
//! `COLD=1` empties the system's file caches before each search (Linux, as
//! root). `RUNS=n` repeats each. `BLANK=n` adds that many made-up names, so
//! the folder is a small part of a large index. `STOP=ms` gives each search up
//! after that long and prints how long it took to end. `INSIDE=1` looks for
//! plain words inside files as well, and `PICTURES=file` in the words saved
//! there: after the whole time comes the time to the first row found inside,
//! which counts the pause for a person who types on, and to the names.
use biteverything::{
    index::{self, Directory, Settings, Snapshot},
    search::Query,
};
use std::sync::{Arc, atomic::AtomicBool, mpsc::channel};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let split = args
        .iter()
        .position(|a| a == "--")
        .expect("folders -- searches");
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
    };
    let (tx, rx) = channel();
    let quit = Arc::new(AtomicBool::new(false));
    let settings = Settings {
        roots: args[..split].iter().map(Into::into).collect(),
        hidden: true,
        excluded: vec![],
    };
    std::thread::spawn(move || index::run(settings, None, quit, move |s| drop(tx.send(s))));
    let mut data: Arc<Snapshot> = loop {
        let s = rx.recv().unwrap();
        if !s.scanning {
            break s;
        }
    };
    if let Some(blank) = number("BLANK") {
        let mut dirs = vec![];
        let query = Query {
            limit: usize::MAX >> 8,
            ..Query::default()
        };
        let all = query.search(data.clone(), || false).unwrap();
        let mut held = std::collections::BTreeMap::<_, Vec<_>>::new();
        for i in 0..all.hits.len() {
            let path = all.path(i);
            let (_, e) = all.row(i);
            held.entry(path.parent().unwrap().to_owned())
                .or_default()
                .push((
                    path.file_name().unwrap().to_owned(),
                    e.kind() == index::Kind::Folder,
                    e.size(),
                    e.modified(),
                ));
        }
        for (path, items) in held {
            let mut dir = Directory::new(Arc::from(path.as_path()));
            for (name, folder, size, time) in items {
                dir.push(&name.to_string_lossy(), folder, size, time);
            }
            dirs.push(dir);
        }
        for d in 0..blank / 100 {
            let path = std::path::PathBuf::from(format!("/none/{d:06}"));
            let mut dir = Directory::new(Arc::from(path.as_path()));
            for n in 0..100 {
                dir.push(&format!("blank-{n:03}.none"), false, 1, 1);
            }
            dirs.push(dir);
        }
        data = Arc::new(Snapshot::from_dirs(dirs));
    }
    let words = std::env::var_os("PICTURES").map(|file| {
        let words = biteverything::pictures::words::Words::open(file.as_ref());
        Arc::new(words.unwrap())
    });
    eprintln!("{} entries in {} folders", data.count, data.folders());
    for text in &args[split + 1..] {
        for _ in 0..number("RUNS").unwrap_or(1) {
            if number("COLD").is_some() {
                let _ = std::process::Command::new("sync").status();
                std::fs::write("/proc/sys/vm/drop_caches", "3").unwrap();
            }
            let query = Query {
                text: text.clone(),
                inside: number("INSIDE").is_some(),
                pictures: words.is_some(),
                words: words.clone(),
                ..Query::default()
            };
            if let Some(ms) = number("STOP") {
                let wait = std::time::Duration::from_millis(ms as u64);
                let begun = std::time::Instant::now();
                let stop = || begun.elapsed() > wait;
                let end = query.search_live(None, data.clone(), stop, &mut |_| {});
                let took = begun.elapsed().saturating_sub(wait);
                println!(
                    "{text}\t{}\t{:.3}",
                    end.is_none(),
                    took.as_secs_f64() * 1000.
                );
                continue;
            }
            // When the first match was there to show.
            let (mut first, mut names) = (None, None);
            let begun = std::time::Instant::now();
            let page = query
                .search_live(None, data.clone(), || false, &mut |r| {
                    names.get_or_insert(begun.elapsed());
                    if !query.inside && !query.pictures || r.found_inside() > 0 {
                        first.get_or_insert(begun.elapsed());
                    }
                })
                .unwrap();
            let took = begun.elapsed();
            let ms = |t: std::time::Duration| t.as_secs_f64() * 1000.;
            println!(
                "{text}\t{}\t{:.3}\t{:.3}\t{:.3}\t{}",
                page.total,
                ms(took),
                ms(first.unwrap_or(took)),
                ms(names.unwrap_or(took)),
                if page.cut_short() { "cut short" } else { "" }
            );
        }
    }
}
