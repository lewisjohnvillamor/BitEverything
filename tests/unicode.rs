use biteverything::{
    index::{self, Directory, Snapshot},
    search::Query,
};
use std::{fs, path::Path, sync::Arc, time::Instant};

// NFC is a letter with its accent as one character, as people type it.
// NFD is the letter and a combining accent after it, as macOS often keeps
// names on disk.
const NAMES: [&str; 14] = [
    "Résumé.pdf",
    "Re\u{301}sume\u{301} old.pdf",
    "resume plain.txt",
    "CAFÉ.jpg",
    "Ελληνικά.txt",
    "Ελληνικα\u{301} NFD.doc",
    "ΟΔΥΣΣΕΥΣ.txt",
    "Йогурт.txt",
    "И\u{306}огурт NFD.txt",
    "Иогурт.txt",
    "Ёлка.png",
    "Елка.jpg",
    "Ångström.csv",
    "Straße.txt",
];

fn snapshot(root: &Path, names: &[&str]) -> Arc<Snapshot> {
    let mut dir = Directory::new(Arc::from(root));
    for (i, name) in names.iter().enumerate() {
        dir.push(name, false, 10, 100 + i as i64);
    }
    Arc::new(Snapshot::from_dirs(vec![dir]))
}

fn found(data: &Arc<Snapshot>, text: &str) -> Vec<String> {
    let r = Query {
        text: text.into(),
        ..Query::default()
    }
    .search(data.clone(), || false)
    .unwrap();
    let mut names: Vec<String> = (0..r.hits.len())
        .map(|i| r.path(i).file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    names.sort();
    names
}

#[test]
fn folding_composes_and_drops_accents() {
    assert_eq!(index::fold("Résumé"), "resume");
    assert_eq!(index::fold("Re\u{301}sume\u{301}"), "resume");
    assert_eq!(index::fold("RE\u{301}SUME\u{301}"), "resume");
    assert_eq!(index::fold("Ångström"), "angstrom");
    // Several accents on one letter, in NFD.
    assert_eq!(index::fold("Vie\u{302}\u{301}t"), "viet");
    assert_eq!(index::fold("Ελληνικά"), "ελληνικα");
    assert_eq!(index::fold("ΟΔΥΣΣΕΥΣ"), "οδυσσευσ");
    assert_eq!(index::fold("Ὀδυσσεύς"), "οδυσσευσ");
    // Cyrillic keeps й apart from и, and writes ё as е.
    assert_eq!(index::fold("Йогурт"), "йогурт");
    assert_eq!(index::fold("И\u{306}огурт"), "йогурт");
    assert_eq!(index::fold("Ёлка"), "елка");
    assert_eq!(index::fold("Е\u{308}лка"), "елка");
    // Letters with nothing to compose or drop are only lowered.
    assert_eq!(index::fold("Straße 日本語"), "straße 日本語");
    assert_eq!(index::fold("Report.PDF"), "report.pdf");

    // The canonical form keeps accents but composes them.
    assert_eq!(index::canonical("Re\u{301}sume\u{301}"), "résumé");
    assert_eq!(index::canonical("RÉSUMÉ"), "résumé");
    assert_eq!(index::canonical("И\u{306}огурт"), "йогурт");
    assert_eq!(index::canonical("Ἄ"), "ἄ");
    assert_eq!(index::canonical("Α\u{313}\u{301}"), "ἄ");
    assert_eq!(index::canonical("ΟΔΥΣΣΕΥΣ"), "οδυσσευσ");
}

#[test]
fn a_name_is_found_however_its_accents_are_written() {
    let data = snapshot(Path::new("/data"), &NAMES);
    let resumes = sorted(&[
        "Résumé.pdf",
        "Re\u{301}sume\u{301} old.pdf",
        "resume plain.txt",
    ]);
    for typed in [
        "résumé",
        "resume",
        "RÉSUMÉ",
        "re\u{301}sume\u{301}",
        "Resume",
    ] {
        assert_eq!(found(&data, typed), resumes, "{typed}");
    }
    assert_eq!(found(&data, "café"), ["CAFÉ.jpg"]);
    assert_eq!(found(&data, "cafe\u{301}"), ["CAFÉ.jpg"]);
    assert_eq!(found(&data, "angstrom"), ["Ångström.csv"]);
    let greek = sorted(&["Ελληνικά.txt", "Ελληνικα\u{301} NFD.doc"]);
    assert_eq!(found(&data, "ελληνικά"), greek);
    assert_eq!(found(&data, "ΕΛΛΗΝΙΚΑ"), greek);
    // A final sigma finds a capital one, and the other way about.
    assert_eq!(found(&data, "οδυσσευς"), ["ΟΔΥΣΣΕΥΣ.txt"]);
    assert_eq!(
        found(&data, "йогурт"),
        sorted(&["Йогурт.txt", "И\u{306}огурт NFD.txt"])
    );
    assert_eq!(found(&data, "иогурт"), ["Иогурт.txt"]);
    let trees = sorted(&["Ёлка.png", "Елка.jpg"]);
    assert_eq!(found(&data, "ёлка"), trees);
    assert_eq!(found(&data, "елка"), trees);
    assert_eq!(found(&data, "straße"), ["Straße.txt"]);
    // Other kinds of term fold the same way.
    assert_eq!(found(&data, "path:/data résumé ext:pdf").len(), 2);
    assert_eq!(
        found(&data, "résumé -old"),
        sorted(&["Résumé.pdf", "resume plain.txt"])
    );
    // Each name keeps its own spelling for display.
    let r = Query {
        text: "old".into(),
        ..Query::default()
    }
    .search(data.clone(), || false)
    .unwrap();
    assert_eq!(r.row(0).0.name(r.row(0).1), "Re\u{301}sume\u{301} old.pdf");
}

#[test]
fn a_pattern_keeps_accents_but_not_their_form() {
    let data = snapshot(Path::new("/data"), &NAMES);
    let accented = sorted(&["Résumé.pdf", "Re\u{301}sume\u{301} old.pdf"]);
    assert_eq!(found(&data, "regex:résumé"), accented);
    assert_eq!(found(&data, "regex:^re\u{301}sum"), accented);
    assert_eq!(found(&data, "regex:RÉSUMÉ"), accented);
    assert_eq!(found(&data, "regex:r[éè]sum"), accented);
    assert_eq!(found(&data, "regex:^resume"), ["resume plain.txt"]);
    assert_eq!(found(&data, "regex:^r.sum.\\."), ["Résumé.pdf"]);
    assert_eq!(
        found(&data, "regex:^ελληνικά"),
        sorted(&["Ελληνικά.txt", "Ελληνικα\u{301} NFD.doc"])
    );
    assert_eq!(found(&data, "regex:^ελληνικα\\."), Vec::<String>::new());
    assert_eq!(
        found(&data, "regex:^й"),
        sorted(&["Йогурт.txt", "И\u{306}огурт NFD.txt"])
    );
    assert_eq!(found(&data, "regex:^ё"), ["Ёлка.png"]);
    assert_eq!(found(&data, "regex:^е"), ["Елка.jpg"]);
}

#[test]
fn content_is_found_however_its_accents_are_written() {
    let root = std::env::temp_dir().join(format!("bit-unicode-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = index::real(&root);
    let wide = |text: &str| -> Vec<u8> {
        [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    };
    let files: [(&str, Vec<u8>); 9] = [
        ("nfc.txt", "Mon Résumé, café".into()),
        ("nfd.txt", "Mon Re\u{301}sume\u{301}, cafe\u{301}".into()),
        ("plain.txt", "Mon resume, cafe".into()),
        (
            "wide nfd.txt",
            wide("Mon Re\u{301}sume\u{301}, cafe\u{301}"),
        ),
        ("wide plain.txt", wide("Mon resume, cafe")),
        // The accent comes in the next piece of the file.
        ("edge.txt", {
            let mut text = vec![b'x'; (1 << 16) - 4];
            text.extend_from_slice("cafe\u{301} au lait".as_bytes());
            text
        }),
        // And a word that ends the file is found.
        ("end.txt", {
            let mut text = vec![b'x'; (1 << 16) - 4];
            text.extend_from_slice(b"cafe");
            text
        }),
        // A needle with letters beyond ASCII ends the first piece, and the
        // accent that joins its last letter starts the next.
        ("naive edge.txt", {
            let words = " naïve cafe".as_bytes();
            let mut text = vec![b'x'; (1 << 16) - words.len()];
            text.extend_from_slice(words);
            text.extend_from_slice("\u{301} au lait".as_bytes());
            text
        }),
        // And such a needle that ends the file is found.
        ("naive end.txt", {
            let words = " naïve cafe".as_bytes();
            let mut text = vec![b'x'; (1 << 16) - words.len()];
            text.extend_from_slice(words);
            text
        }),
    ];
    for (name, bytes) in &files {
        fs::write(root.join(name), bytes).unwrap();
    }
    let names: Vec<&str> = files.iter().map(|f| f.0).collect();
    let data = snapshot(&root, &names);
    let accented = sorted(&["nfc.txt", "nfd.txt", "wide nfd.txt"]);
    assert_eq!(found(&data, "content:résumé"), accented);
    assert_eq!(found(&data, "content:RE\u{301}SUME\u{301}"), accented);
    assert_eq!(
        found(&data, "content:café"),
        sorted(&[
            "nfc.txt",
            "nfd.txt",
            "wide nfd.txt",
            "edge.txt",
            "naive edge.txt"
        ])
    );
    // Content keeps accents: cafe is not café, in either form.
    assert_eq!(
        found(&data, "content:resume"),
        sorted(&["plain.txt", "wide plain.txt"])
    );
    assert_eq!(
        found(&data, "content:cafe"),
        sorted(&["plain.txt", "wide plain.txt", "end.txt", "naive end.txt"])
    );
    // The accent in the next piece still counts.
    assert_eq!(
        found(&data, "content:\"naïve cafe\""),
        sorted(&["naive end.txt"])
    );
    assert_eq!(
        found(&data, "content:\"naïve café\""),
        sorted(&["naive edge.txt"])
    );
    fs::remove_dir_all(&root).unwrap();
}

// A million names, one in ten with letters beyond ASCII, as a large index
// in several languages might hold. Run with:
// cargo test --release --test unicode -- --ignored --nocapture
#[test]
#[ignore]
fn folding_cost() {
    let words = [
        "Résumé",
        "Re\u{301}sume\u{301}",
        "Ελληνικά",
        "Документ",
        "Ёлка",
        "日本語",
        "Straße",
        "Crème brûlée",
        "naïve",
        "Ångström",
    ];
    let names: Vec<String> = (0..1_000_000)
        .map(|n| {
            if n % 10 == 0 {
                format!("{} {n:07}.pdf", words[n / 10 % words.len()])
            } else {
                format!("record-{n:07}.pdf")
            }
        })
        .collect();
    let wide: Vec<&String> = names.iter().filter(|n| !n.is_ascii()).collect();
    let mut best = f64::MAX;
    for _ in 0..5 {
        let start = Instant::now();
        let mut total = 0;
        for name in &wide {
            total += index::fold(name).len();
        }
        assert!(total > 0);
        best = best.min(start.elapsed().as_secs_f64() * 1e9 / wide.len() as f64);
    }
    println!("fold: {best:.1} ns per name beyond ASCII");

    let mut best = f64::MAX;
    let mut dirs = vec![];
    for _ in 0..5 {
        let start = Instant::now();
        dirs = names
            .chunks(1000)
            .enumerate()
            .map(|(i, chunk)| {
                let mut dir = Directory::new(Arc::from(Path::new(&format!("folder-{i}"))));
                for name in chunk {
                    dir.push(name, false, 1, 1);
                }
                dir
            })
            .collect();
        best = best.min(start.elapsed().as_secs_f64() * 1e9 / names.len() as f64);
    }
    println!("push: {best:.1} ns per name, one in ten beyond ASCII");

    let data = Arc::new(Snapshot::from_dirs(dirs));
    for text in ["resume", "0999999", ".pdf", "missing", "regex:r.c.rd-09"] {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        let mut timings = vec![];
        for _ in 0..11 {
            let page = query.search(data.clone(), || false).unwrap();
            timings.push(page.elapsed.as_secs_f64() * 1000.);
        }
        timings.sort_by(f64::total_cmp);
        println!("{text}: median {:.3} ms", timings[5]);
    }
}
