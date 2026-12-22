//! Searching inside files.
use biteverything::share;
use biteverything::{
    index::{Directory, Snapshot},
    search::Query,
};
use std::{fs, path::PathBuf, sync::Arc};

fn found(data: &Arc<Snapshot>, text: &str) -> Vec<String> {
    let r = Query {
        text: text.into(),
        ..Default::default()
    }
    .search(data.clone(), || false)
    .unwrap();
    let mut names: Vec<String> = (0..r.hits.len())
        .map(|i| {
            r.path(i)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn text_inside_files_is_found_in_any_case_and_encoding() {
    let root = std::env::temp_dir().join(format!("bit-content-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Sub")).unwrap();
    let root = biteverything::index::real(&root);
    fs::write(
        root.join("Notes.txt"),
        b"Meeting about the Quarterly BUDGET\n",
    )
    .unwrap();
    fs::write(root.join("other.txt"), b"nothing to see here").unwrap();
    // UTF-16 with its mark, as Windows Notepad once saved by default.
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("Budget for 2027".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(root.join("wide.txt"), wide).unwrap();
    // The word straddles two of the pieces a file is read in.
    let mut long = vec![b'x'; (1 << 16) - 3];
    long.extend_from_slice(b"budget");
    fs::write(root.join("long.log"), long).unwrap();
    fs::write(
        root.join("bin.dat"),
        [0, 1, 2, b'b', b'u', b'd', b'g', b'e', b't', 0],
    )
    .unwrap();
    let mut dir = Directory::new(Arc::from(root.as_path()));
    for (name, folder) in [
        ("Notes.txt", false),
        ("other.txt", false),
        ("wide.txt", false),
        ("long.log", false),
        ("bin.dat", false),
        ("Sub", true),
        ("missing.txt", false),
    ] {
        dir.push(name, folder, 1, 1);
    }
    let data = Arc::new(Snapshot::from_dirs(vec![dir]));
    let mut want = vec!["Notes.txt", "bin.dat", "long.log", "wide.txt"];
    want.sort();
    assert_eq!(found(&data, "content:budget"), want);
    assert_eq!(
        found(&data, "content:BUDGET ext:txt"),
        ["Notes.txt", "wide.txt"]
    );
    assert_eq!(found(&data, r#"content:"quarterly budget""#), ["Notes.txt"]);
    assert_eq!(
        found(&data, "-content:budget"),
        ["Sub", "missing.txt", "other.txt"]
    );
    assert!(found(&data, "content:absent").is_empty());
    // As one of several alternatives, by itself and with more.
    assert_eq!(
        found(
            &data,
            "content:quarterly|other|<path:content wide content:2027>"
        ),
        ["Notes.txt", "other.txt", "wide.txt"]
    );
    assert_eq!(
        found(&data, "ext:txt !<content:budget|missing>"),
        ["other.txt"]
    );
    assert_eq!(found(&data, "<path:nowhere content:budget>|sub"), ["Sub"]);
    let _ = fs::remove_dir_all(PathBuf::from(&root));
}

fn root(tag: &str) -> std::path::PathBuf {
    let r = std::env::temp_dir().join(format!("rv2-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&r);
    fs::create_dir_all(&r).unwrap();
    biteverything::index::real(&r)
}
fn snap(root: &std::path::Path, names: &[&str]) -> Arc<Snapshot> {
    let mut dir = Directory::new(Arc::from(root));
    for n in names {
        dir.push(n, false, 1, 1);
    }
    Arc::new(Snapshot::from_dirs(vec![dir]))
}
fn total(data: &Arc<Snapshot>, text: &str, limit: usize) -> usize {
    Query {
        text: text.into(),
        limit,
        ..Default::default()
    }
    .search(data.clone(), || false)
    .unwrap()
    .total
}

#[test]
fn exact_greek_text_is_found() {
    let r = root("sigma");
    fs::write(r.join("g.txt"), "ο λόγος".as_bytes()).unwrap();
    let d = snap(&r, &["g.txt"]);
    assert_eq!(total(&d, "content:λόγος", 50), 1, "exact text not found");
}

#[test]
fn utf16_text_beyond_ascii_is_found() {
    let r = root("cjk");
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("中文".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(r.join("w.txt"), wide).unwrap();
    let d = snap(&r, &["w.txt"]);
    assert_eq!(total(&d, "content:中", 50), 1, "UTF-16 CJK not found");
}

#[test]
fn utf16_lowering_makes_no_false_match() {
    let r = root("cjkfp");
    // U+4E41 bytes 41 4E become 61 4E = U+4E61 after ascii lowercasing
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("\u{4E41}".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(r.join("w.txt"), wide).unwrap();
    let d = snap(&r, &["w.txt"]);
    assert_eq!(total(&d, "content:\u{4E61}", 50), 0, "false positive");
}

#[cfg(unix)]
#[test]
fn a_pipe_is_never_waited_on() {
    let r = root("fifo");
    fs::write(r.join("a.txt"), b"needle").unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(r.join("z.txt"))
            .status()
            .unwrap()
            .success()
    );
    let d = snap(&r, &["a.txt", "z.txt"]);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(total(&d, "content:needle", 1));
    });
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(),
        "search hung on FIFO"
    );
}

#[cfg(unix)]
#[test]
fn a_search_over_a_pipe_can_be_cancelled() {
    let r = root("fifocancel");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(r.join("z.txt"))
            .status()
            .unwrap()
            .success()
    );
    let d = snap(&r, &["z.txt"]);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let q = Query {
            text: "content:x".into(),
            ..Default::default()
        };
        let _ = tx.send(
            q.search(d, || s2.load(std::sync::atomic::Ordering::Relaxed))
                .is_none(),
        );
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(),
        "cancel did not stop it"
    );
}

#[cfg(unix)]
#[test]
fn a_link_is_never_followed_out() {
    let out = root("outside");
    fs::write(out.join("secret.txt"), b"TOPSECRET").unwrap();
    let r = root("inside");
    std::os::unix::fs::symlink(out.join("secret.txt"), r.join("notes.txt")).unwrap();
    let d = snap(&r, &["notes.txt"]);
    let reply = share::answer(
        &d,
        std::slice::from_ref(&r),
        &share::Request {
            text: "content:topsecret".into(),
            limit: 50,
            within: vec![r.clone()],
            contents: true,
            ..Default::default()
        },
    );
    assert_eq!(reply.total, 0, "read through symlink to {:?}", out);
}

#[test]
fn the_share_reads_inside_files_only_when_allowed() {
    let r = root("oracle");
    fs::write(r.join("key.txt"), b"password=hunter2").unwrap();
    let d = snap(&r, &["key.txt"]);
    let ask = |t: &str| {
        share::answer(
            &d,
            std::slice::from_ref(&r),
            &share::Request {
                text: t.into(),
                limit: 50,
                within: vec![r.clone()],
                ..Default::default()
            },
        )
        .total
    };
    // byte-by-byte oracle
    let mut known = String::from("password=");
    for _ in 0..7 {
        for c in "abcdefghijklmnopqrstuvwxyz0123456789".chars() {
            let t = format!("{known}{c}");
            if ask(&format!("content:{t}")) == 1 {
                known = t;
                break;
            }
        }
    }
    assert_eq!(
        known, "password=",
        "extracted {known} without leave to read files"
    );
    let allowed = share::answer(
        &d,
        std::slice::from_ref(&r),
        &share::Request {
            text: "content:hunter2".into(),
            limit: 50,
            within: vec![r.clone()],
            contents: true,
            ..Default::default()
        },
    );
    assert_eq!(allowed.total, 1);
}

#[test]
fn exact_capital_text_beyond_ascii_is_found() {
    let r = root("upper");
    fs::write(r.join("e.txt"), "ÉTÉ".as_bytes()).unwrap();
    let d = snap(&r, &["e.txt"]);
    assert_eq!(total(&d, "content:ÉTÉ", 50), 1, "exact text ÉTÉ not found");
}

// Letters beyond ASCII are found in any case and in any encoding the
// search reads, as names are.
#[test]
fn accented_and_other_letters_are_found_in_any_case() {
    let r = root("accents");
    fs::write(r.join("upper.txt"), "LE ÉTÉ EST CHAUD".as_bytes()).unwrap();
    fs::write(r.join("greek.txt"), "ΟΔΥΣΣΕΥΣ ΚΑΙ ΛΟΓΟΣ".as_bytes()).unwrap();
    let wide: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("Ünïcode Straße".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(r.join("wide.txt"), wide).unwrap();
    // Not UTF-8 before the word: still found after it.
    let mut binary = vec![0x00, 0x80, 0xc3, 0x28];
    binary.extend_from_slice("x Été".as_bytes());
    fs::write(r.join("binary.dat"), binary).unwrap();
    // The word straddles two of the pieces a file is read in, mid-character.
    let mut long = vec![b'x'; (1 << 16) - 3];
    long.extend_from_slice("ÉTÉ".as_bytes());
    fs::write(r.join("long.log"), long).unwrap();
    // The same, after a byte that is not UTF-8.
    let mut mixed = vec![b'x'; (1 << 16) - 1];
    mixed[10] = 0xff;
    mixed.extend_from_slice("éx".as_bytes());
    fs::write(r.join("mixed.log"), mixed).unwrap();
    // A pair of UTF-16 units cut in two by the end of a piece.
    let pair: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain("a".repeat(32766).encode_utf16().flat_map(u16::to_le_bytes))
        .chain("😀É".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    fs::write(r.join("pair.txt"), pair).unwrap();
    fs::write(r.join("other.txt"), "ete without accents".as_bytes()).unwrap();
    let d = snap(
        &r,
        &[
            "upper.txt",
            "greek.txt",
            "wide.txt",
            "binary.dat",
            "long.log",
            "mixed.log",
            "pair.txt",
            "other.txt",
        ],
    );
    let mut want = ["binary.dat", "long.log", "upper.txt"];
    want.sort();
    assert_eq!(found(&d, "content:été"), want);
    assert_eq!(found(&d, "content:ÉTÉ"), want);
    assert_eq!(found(&d, "content:λογος"), ["greek.txt"]);
    assert_eq!(found(&d, "content:λογοσ"), ["greek.txt"]);
    assert_eq!(found(&d, "content:straße"), ["wide.txt"]);
    assert_eq!(found(&d, "content:ÜNÏCODE"), ["wide.txt"]);
    assert!(found(&d, "content:élan").is_empty());
    assert_eq!(found(&d, "content:Éx"), ["mixed.log"]);
    assert_eq!(found(&d, "content:😀é"), ["pair.txt"]);
}

// Every page shown on the way holds only true matches, best first, and the
// last word is the same as a search that shows nothing until its end.
#[test]
fn matches_are_shown_while_files_are_still_read() {
    let r = root("live");
    let names: Vec<String> = (0..3000).map(|i| format!("f{i:04}.txt")).collect();
    let mut dir = Directory::new(Arc::from(r.as_path()));
    for (i, name) in names.iter().enumerate() {
        let text = if i % 3 == 0 {
            "a Needle here"
        } else {
            "nothing"
        };
        fs::write(r.join(name), text).unwrap();
        dir.push(name, false, 1, i as i64);
    }
    let d = Arc::new(Snapshot::from_dirs(vec![dir]));
    let query = Query {
        text: "content:needle".into(),
        limit: 700,
        ..Default::default()
    };
    let mut seen = 0;
    let live = query
        .search_live(None, d.clone(), || false, &mut |page| {
            assert!(page.partial && page.total > seen && page.hits.len() <= 700);
            seen = page.total;
            for i in 0..page.hits.len() {
                let name = page.path(i).file_stem().unwrap().to_str().unwrap()[1..].to_owned();
                assert_eq!(name.parse::<u32>().unwrap() % 3, 0);
            }
        })
        .unwrap();
    let plain = query.search(d.clone(), || false).unwrap();
    assert!(!live.partial && !plain.partial);
    assert_eq!((live.total, plain.total), (1000, 1000));
    assert_eq!(live.hits.len(), 700);
    for i in 0..700 {
        assert_eq!(live.path(i), plain.path(i));
        // Newest first.
        assert_eq!(live.path(i), r.join(format!("f{:04}.txt", 2997 - 3 * i)));
    }
    // Stopped, it gives nothing rather than less.
    let begun = std::time::Instant::now();
    let stop = || begun.elapsed() > std::time::Duration::from_millis(1);
    assert!(query.search(d, stop).is_none());
    let _ = fs::remove_dir_all(&r);
}

// Text with accents, wherever it lies in a file that is ASCII for the most
// part, as a plain search of the whole folded text would find it.
#[test]
fn accented_text_is_found_wherever_it_lies() {
    let r = root("sparse");
    let mut names = vec![];
    let mut want = vec![];
    for at in [
        0, 1, 5, 30, 65530, 65534, 65535, 65536, 65540, 131_071, 200_000,
    ] {
        for (k, word) in [
            "CAFÉ x",
            "Cafe\u{301}",
            "cafe \u{301}",
            "caf\u{e9}s",
            "é cafe",
        ]
        .iter()
        .enumerate()
        {
            for tail in [0, 3, 70_000] {
                let mut text = "cab ".repeat(at / 4 + 1);
                text.truncate(at);
                text.push_str(word);
                text.push_str(&"z e ".repeat(tail / 4));
                let name = format!("{at}-{k}-{tail}.txt");
                fs::write(r.join(&name), text).unwrap();
                if matches!(k, 0 | 1 | 3) {
                    want.push(name.clone());
                }
                names.push(name);
            }
        }
    }
    let d = snap(&r, &names.iter().map(String::as_str).collect::<Vec<_>>());
    want.sort();
    assert_eq!(found(&d, "content:café"), want);
    let _ = fs::remove_dir_all(&r);
}
