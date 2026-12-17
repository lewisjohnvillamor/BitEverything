//! Generate a million entries in RAM. No files are indexed or written.
use biteverything::{
    index::{Directory, Entry, Snapshot},
    search::Query,
};
use std::{mem::size_of, path::PathBuf, sync::Arc};

fn main() {
    let mut data = Snapshot::default();
    for folder in 0..1000 {
        let mut block = Directory::new(Arc::from(PathBuf::from(format!("project-{folder}"))));
        for i in 0..1000 {
            let n = folder * 1000 + i;
            let prefix = if n % 8 == 0 { "Invoice" } else { "record" };
            block.push(
                &format!("{prefix}-{n:07}.pdf"),
                false,
                4096,
                1_700_000_000 + n,
            );
        }
        data.count += block.entries.len();
        data.dirs.push(Arc::new(block));
    }
    let data = Arc::new(data);
    println!(
        "{} entries, {} bytes per fixed record",
        data.count,
        size_of::<Entry>()
    );
    for (text, count) in [
        (".pdf", 1_000_000),
        ("invoice", 125_000),
        ("0999999", 1),
        ("missing", 0),
    ] {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        let mut timings = Vec::new();
        for pass in 0..11 {
            let page = query.search(data.clone(), || false).unwrap();
            assert_eq!(page.total, count);
            assert_eq!(page.hits.len(), count.min(query.limit));
            for i in 0..page.hits.len() {
                let step = if text == "invoice" { 8 } else { 1 };
                assert_eq!(
                    page.row(i).1.modified(),
                    1_701_000_000 - step * (i as i64 + 1)
                );
            }
            if pass > 0 {
                timings.push(page.elapsed.as_secs_f64() * 1000.);
            }
        }
        timings.sort_by(f64::total_cmp);
        println!("{text} median {:.3} ms", (timings[4] + timings[5]) / 2.);
    }
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|s| s.starts_with("VmHWM:") || s.starts_with("VmRSS:"))
        {
            println!("{line}");
        }
    }
}
