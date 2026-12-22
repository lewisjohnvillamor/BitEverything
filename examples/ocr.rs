//! Reads the words in pictures and prints a line of JSON for each: the file,
//! the milliseconds it took, and its text or why there is none.
//! `cargo run --release --no-default-features --example ocr -- PICTURE...`
use biteverything::ocr::Reader;
use std::time::Instant;

fn main() {
    let begun = Instant::now();
    let mut reader = Reader::new().unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2);
    });
    eprintln!(
        "ready in {:.0} ms, languages: {}",
        begun.elapsed().as_secs_f64() * 1000.,
        reader.languages().join(" ")
    );
    for file in std::env::args_os().skip(1) {
        let begun = Instant::now();
        let read = reader.read(file.as_ref(), &|| false);
        let ms = (begun.elapsed().as_secs_f64() * 10_000.).round() / 10.;
        let (what, text) = match read {
            Ok(text) => ("text", text),
            Err(why) => ("refused", why.to_string()),
        };
        println!(
            "{}",
            serde_json::json!({ "file": file.to_string_lossy(), "ms": ms, what: text })
        );
    }
    if let Some((memory, _)) = biteverything::usage() {
        eprintln!("memory held at the end: {} MB", memory >> 20);
    }
}
