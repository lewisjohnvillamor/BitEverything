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
    assert_eq!(index::fold("Привет 日本語"), "привет 日本語");
    assert_eq!(index::fold("Report.PDF"), "report.pdf");

    // Letters that Unicode does not take apart, by what is typed for them.
    assert_eq!(
        index::fold("Łódź SMØRREBRØD Đorđe"),
        "lodz smorrebrod dorde"
    );
    assert_eq!(
        index::fold("Straße STRAẞE Ísafjörður"),
        "strasse strasse isafjordur"
    );
    assert_eq!(
        index::fold("Isparta ısı İzmir Ħal"),
        "isparta isi izmir hal"
    );
    assert_eq!(index::fold("Ærø Œuvre Þór"), "aero oeuvre thor");
    // With an accent too, in both forms.
    assert_eq!(
        index::fold("Ǿ ǽ ø\u{301} æ\u{301} æ\u{304}x"),
        "o ae o ae aex"
    );
    // Signs keyboards lack.
    assert_eq!(
        index::fold("‘a’ “b” c–d—e‑f\u{a0}g\u{202f}h"),
        "'a' \"b\" c-d-e-f g h"
    );

    // The canonical form keeps accents but composes them.
    assert_eq!(index::canonical("Re\u{301}sume\u{301}"), "résumé");
    assert_eq!(index::canonical("RÉSUMÉ"), "résumé");
    assert_eq!(index::canonical("И\u{306}огурт"), "йогурт");
    assert_eq!(index::canonical("Ἄ"), "ἄ");
    assert_eq!(index::canonical("Α\u{313}\u{301}"), "ἄ");
    assert_eq!(index::canonical("ΟΔΥΣΣΕΥΣ"), "οδυσσευσ");
}

// Korean and Japanese, as typed and as macOS often keeps names.
const KANA: [&str; 2] = [
    "がぎぐげござじずぜぞだぢづでどばびぶべぼぱぴぷぺぽゔゞガギグゲゴザジズゼゾダヂヅデドバビブベボパピプペポヴヷヸヹヺヾ",
    "か\u{3099}き\u{3099}く\u{3099}け\u{3099}こ\u{3099}さ\u{3099}し\u{3099}す\u{3099}せ\u{3099}そ\u{3099}\
     た\u{3099}ち\u{3099}つ\u{3099}て\u{3099}と\u{3099}は\u{3099}ひ\u{3099}ふ\u{3099}へ\u{3099}ほ\u{3099}\
     は\u{309a}ひ\u{309a}ふ\u{309a}へ\u{309a}ほ\u{309a}う\u{3099}ゝ\u{3099}\
     カ\u{3099}キ\u{3099}ク\u{3099}ケ\u{3099}コ\u{3099}サ\u{3099}シ\u{3099}ス\u{3099}セ\u{3099}ソ\u{3099}\
     タ\u{3099}チ\u{3099}ツ\u{3099}テ\u{3099}ト\u{3099}ハ\u{3099}ヒ\u{3099}フ\u{3099}ヘ\u{3099}ホ\u{3099}\
     ハ\u{309a}ヒ\u{309a}フ\u{309a}ヘ\u{309a}ホ\u{309a}ウ\u{3099}ワ\u{3099}ヰ\u{3099}ヱ\u{3099}ヲ\u{3099}ヽ\u{3099}",
];
const HANGUL: [&str; 2] = [
    "한국어 보고서",
    "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}\u{110b}\u{1165} \
     \u{1107}\u{1169}\u{1100}\u{1169}\u{1109}\u{1165}",
];

#[test]
fn korean_and_japanese_letters_in_parts_are_joined() {
    for [whole, parts] in [KANA, HANGUL] {
        assert_ne!(whole, parts);
        for text in [whole, parts] {
            assert_eq!(index::fold(text), whole);
            assert_eq!(index::canonical(text), whole);
        }
    }
    // What makes no letter stays as it is.
    for odd in [
        "あ\u{3099}",
        "か\u{309a}",
        "한\u{11ab}",
        "a\u{1161}",
        "ァ\u{3099}",
        "ゐ\u{3099}",
    ] {
        assert_eq!(index::fold(odd), odd);
    }
}

#[test]
fn a_letter_no_keyboard_has_is_found_by_what_is_typed_for_it() {
    let names = [
        "Łódź plan.txt",
        "Straße.jpg",
        "strasse.txt",
        "Die Straßen.txt",
        "encyclopædia.txt",
        "don’t panic.txt",
        "a–b report.txt",
        "non\u{a0}breaking.txt",
        "한국어.txt",
        "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}\u{110b}\u{1165}.pdf",
        "カ\u{3099}イト\u{3099}.txt",
    ];
    let data = snapshot(Path::new("/data"), &names);
    for typed in ["lodz", "łódź", "LODZ", "Łodz"] {
        assert_eq!(found(&data, typed), ["Łódź plan.txt"], "{typed}");
    }
    let streets = sorted(&["Straße.jpg", "strasse.txt", "Die Straßen.txt"]);
    for typed in ["strasse", "straße", "STRASSE", "stras"] {
        assert_eq!(found(&data, typed), streets, "{typed}");
    }
    assert_eq!(found(&data, "encyclopaedia"), ["encyclopædia.txt"]);
    for typed in ["don't", "don’t", "\"don't panic\""] {
        assert_eq!(found(&data, typed), ["don’t panic.txt"], "{typed}");
    }
    for typed in ["a-b", "a–b", "a—b"] {
        assert_eq!(found(&data, typed), ["a–b report.txt"], "{typed}");
    }
    assert_eq!(found(&data, "\"non breaking\""), ["non\u{a0}breaking.txt"]);
    let korean = sorted(&[names[8], names[9]]);
    assert_eq!(found(&data, names[8].trim_end_matches(".txt")), korean);
    assert_eq!(found(&data, names[9].trim_end_matches(".pdf")), korean);
    assert_eq!(found(&data, "ガイド"), [names[10]]);
    assert_eq!(found(&data, "regex:^ガイド\\."), [names[10]]);
    assert_eq!(found(&data, "regex:^한국.\\."), korean);

    // A word of the name goes before a part of one, two letters or not.
    let first = |text: &str| {
        let query = Query {
            text: text.into(),
            ..Query::default()
        };
        let r = query.search(data.clone(), || false).unwrap();
        r.row(0).0.name(r.row(0).1).into_owned()
    };
    // The newest of those with nothing but an extension after it.
    assert_eq!(first("straße"), "strasse.txt");
    assert_eq!(first("strasse ext:jpg"), "Straße.jpg");
    assert_eq!(first("strassen"), "Die Straßen.txt");

    // To a pattern each letter is one, as it is spelled.
    assert_eq!(found(&data, "regex:^stra.e\\."), ["Straße.jpg"]);
    assert_eq!(found(&data, "regex:^straße"), ["Straße.jpg"]);
    assert_eq!(found(&data, "regex:^strasse"), ["strasse.txt"]);
    assert_eq!(found(&data, "stra?e.*"), ["Straße.jpg"]);
    assert_eq!(
        found(&data, "stra??e.*"),
        sorted(&["Straße.jpg", "strasse.txt"])
    );
    assert_eq!(
        found(&data, "strasse.*"),
        sorted(&["Straße.jpg", "strasse.txt"])
    );
    assert_eq!(found(&data, "encyclop?dia.txt"), ["encyclopædia.txt"]);
}

#[test]
fn a_name_is_found_however_its_accents_are_written() {
    // As the index holds a location: with the system's own slashes.
    let root = if cfg!(windows) { r"C:\data" } else { "/data" };
    let data = snapshot(Path::new(root), &NAMES);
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

#[test]
fn content_is_found_in_text_from_before_unicode() {
    let root = std::env::temp_dir().join(format!("bit-old-text-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = index::real(&root);
    // The word in Windows-1252 after so many letters.
    let after = |n: usize, word: &[u8]| {
        let mut text = vec![b'x'; n];
        text.extend_from_slice(word);
        text.extend_from_slice(b" end");
        text
    };
    let old: &[u8] = b"M\xfcller";
    let edge = 1 << 16;
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            "small.csv".into(),
            b"Jos\xe9 M\xfcller;K\xf6ln\r\n".to_vec(),
        ),
        (
            "large.csv".into(),
            b"JOS\xc9 M\xdcLLER;K\xd6LN\r\n".to_vec(),
        ),
        ("page.html".into(), b"<p>Herr M\xfcller</p>".to_vec()),
        ("late.txt".into(), {
            // Other such letters long before it.
            let mut text = vec![0xe4; 3 * edge];
            text.extend_from_slice(old);
            text
        }),
        // Not this name: other letters, and a program.
        ("muller.csv".into(), b"Muller M\xf6ller".to_vec()),
        ("tool.bin".into(), [b"\0\x01", old].concat()),
        ("utf.txt".into(), "Müller".into()),
    ];
    // Wherever two pieces of a file meet.
    files.extend((0..10).map(|i| (format!("edge{i}.txt"), after(edge - i, old))));
    for (name, bytes) in &files {
        fs::write(root.join(name), bytes).unwrap();
    }
    let names: Vec<&str> = files.iter().map(|f| &*f.0).collect();
    let data = snapshot(&root, &names);
    let mut want: Vec<&str> = names.clone();
    want.retain(|n| !matches!(*n, "muller.csv" | "tool.bin"));
    // On Windows the computer's own page may have no ü.
    if cfg!(not(windows)) {
        assert_eq!(found(&data, "content:müller"), sorted(&want));
        assert_eq!(found(&data, "content:MU\u{308}LLER"), sorted(&want));
        let both = ["large.csv", "small.csv"];
        assert_eq!(found(&data, "content:\"josé müller;köln\""), both);
        // The last letter of a file.
        fs::write(root.join("small.csv"), b"caf\xe9").unwrap();
        assert_eq!(found(&data, "content:café"), ["small.csv"]);
        // A part of a letter as UTF-8 writes it is not that letter.
        fs::write(root.join("small.csv"), "鿿 é").unwrap();
        fs::write(root.join("large.csv"), "鿿 x").unwrap();
        assert_eq!(found(&data, "content:é ext:csv"), ["small.csv"]);
    } else {
        found(&data, "content:müller");
    }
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
