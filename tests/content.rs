//! Searching inside files.
use biteverything::share;
use biteverything::{
    index::{Directory, Kind, Snapshot},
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

// A zip archive of `parts`, none of them compressed.
fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
    let (mut all, mut list) = (vec![], vec![]);
    for (name, text) in parts {
        let mut head = vec![20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        head.extend_from_slice(&(text.len() as u32).to_le_bytes());
        head.extend_from_slice(&(text.len() as u32).to_le_bytes());
        head.extend_from_slice(&(name.len() as u16).to_le_bytes());
        head.extend_from_slice(&[0, 0]);
        list.extend_from_slice(b"PK\x01\x02\x14\0");
        list.extend_from_slice(&head);
        list.extend_from_slice(&[0; 10]);
        list.extend_from_slice(&(all.len() as u32).to_le_bytes());
        list.extend_from_slice(name.as_bytes());
        all.extend_from_slice(b"PK\x03\x04");
        all.extend_from_slice(&head);
        all.extend_from_slice(name.as_bytes());
        all.extend_from_slice(text.as_bytes());
    }
    let start = all.len() as u32;
    all.extend_from_slice(&list);
    all.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    all.extend_from_slice(&(parts.len() as u16).to_le_bytes().repeat(2));
    all.extend_from_slice(&(list.len() as u32).to_le_bytes());
    all.extend_from_slice(&start.to_le_bytes());
    all.extend_from_slice(&[0, 0]);
    all
}

fn runs(text: &str) -> String {
    let runs = text
        .split('|')
        .map(|t| format!("<w:r><w:t>{t}</w:t></w:r>"));
    format!("<w:p>{}</w:p>", runs.collect::<String>())
}

#[test]
fn text_inside_documents_is_found_as_a_reader_sees_it() {
    let r = root("documents");
    let note = runs("Under the line");
    let word = archive(&[
        ("[Content_Types].xml", "<t>hidden</t>"),
        ("word/styles.xml", "<w:t>hidden</w:t>"),
        (
            "word/document.xml",
            &[
                runs("Quar|terly bud|get"),
                runs("last"),
                runs("first don\u{2019}t"),
            ]
            .concat(),
        ),
        ("word/header1.xml", &runs("Page top")),
        ("word/footnotes.xml", &note),
        ("word/comments.xml", &runs("A re|mark")),
    ]);
    fs::write(r.join("report.docx"), &word).unwrap();
    // Something put before the archive, a comment after it, and its end
    // missing.
    let mut odd = [&b"PK\x03\x04 not a member"[..], &word].concat();
    let end = odd.len();
    odd[end - 2..].copy_from_slice(&9000_u16.to_le_bytes());
    odd.extend_from_slice(&[b' '; 9000]);
    fs::write(r.join("odd.DOCM"), odd).unwrap();
    fs::write(r.join("cut.docx"), &word[..word.len() - 30]).unwrap();
    let sheet = "<c t=\"s\"><v>0</v></c><c><v>7340912</v></c><c t=\"s\"><v>1</v></c>";
    let book = archive(&[
        ("xl/worksheets/sheet1.xml", sheet),
        (
            "xl/sharedStrings.xml",
            "<si><t>north</t></si><si><t>south</t></si>",
        ),
    ]);
    fs::write(r.join("book.xlsx"), book).unwrap();
    let slides = archive(&[
        (
            "ppt/slides/slide1.xml",
            "<a:p><a:r><a:t>Road</a:t></a:r><a:r><a:t>map</a:t></a:r></a:p>",
        ),
        (
            "ppt/notesSlides/notesSlide1.xml",
            "<a:p><a:t>say it slowly</a:t></a:p>",
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            "<a:p><a:t>hidden</a:t></a:p>",
        ),
    ]);
    fs::write(r.join("talk.pptx"), slides).unwrap();
    let open = archive(&[
        (
            "content.xml",
            "<text:p>an <text:span>op</text:span>en\n  letter</text:p>",
        ),
        ("styles.xml", "<text:p>Page foot</text:p>"),
    ]);
    fs::write(r.join("letter.odt"), open).unwrap();
    let ebook = archive(&[(
        "OEBPS/one.xhtml",
        "<p>Chapter <i>one</i></p><p>\u{e9}t\u{e9}</p>",
    )]);
    fs::write(r.join("novel.epub"), ebook).unwrap();
    // Not what its name says, so read as any other file.
    fs::write(r.join("plain.docx"), "a quarterly budget <w:t>").unwrap();
    // A match across two of the pieces text is looked at in, one of them cut
    // inside a character.
    let mut long = String::new();
    for i in 0..3 {
        long.push_str(&runs(&"x".repeat(65_000 + i * 535)));
        long.push_str(&runs("stra|ddle \u{201c}\u{c9}t\u{e9}\u{201d}|\u{a0}!"));
    }
    fs::write(
        r.join("long.docx"),
        archive(&[("word/document.xml", &long)]),
    )
    .unwrap();
    let d = snap(
        &r,
        &[
            "report.docx",
            "odd.DOCM",
            "cut.docx",
            "book.xlsx",
            "talk.pptx",
            "letter.odt",
            "novel.epub",
            "plain.docx",
            "long.docx",
        ],
    );
    let words = ["odd.DOCM", "report.docx"];
    let budget = found(&d, "content:\"QUARTERLY budget\"");
    assert_eq!(budget, ["odd.DOCM", "plain.docx", "report.docx"]);
    for text in [
        "page top",
        "under the line",
        "remark",
        "first don't",
        "don\u{2019}t",
    ] {
        assert_eq!(found(&d, &format!("content:\"{text}\"")), words, "{text}");
    }
    assert!(found(&d, "content:lastfirst").is_empty());
    assert!(found(&d, "content:\"last first\"").is_empty());
    assert!(found(&d, "content:hidden").is_empty());
    assert_eq!(found(&d, "content:w:t"), ["plain.docx"]);
    assert_eq!(found(&d, "content:7340912"), ["book.xlsx"]);
    assert_eq!(found(&d, "content:south"), ["book.xlsx"]);
    assert!(found(&d, "content:northsouth").is_empty());
    assert_eq!(found(&d, "content:roadmap"), ["talk.pptx"]);
    assert_eq!(found(&d, "content:slowly"), ["talk.pptx"]);
    assert_eq!(found(&d, "content:\"an open letter\""), ["letter.odt"]);
    assert_eq!(found(&d, "content:\"page foot\""), ["letter.odt"]);
    assert_eq!(found(&d, "content:\"chapter one\""), ["novel.epub"]);
    assert_eq!(
        found(&d, "content:\u{c9}T\u{c9}"),
        ["long.docx", "novel.epub"]
    );
    assert_eq!(found(&d, "content:straddle"), ["long.docx"]);
    let _ = fs::remove_dir_all(&r);
}

// The same text is found in a document wherever it lies in it.
#[test]
fn text_is_found_across_the_pieces_of_a_document() {
    let r = root("pieces");
    let mut names = vec![];
    for at in (65_500..65_550).chain([0, 1, 70_000, 131_000, 131_060, 131_071]) {
        let name = format!("{at}.docx");
        let text = "z".repeat(at) + "co|ba|lt \u{2018}\u{e9}t|\u{e9}\u{2019}";
        fs::write(
            r.join(&name),
            archive(&[("word/document.xml", &runs(&text))]),
        )
        .unwrap();
        names.push(name);
    }
    let d = snap(&r, &names.iter().map(String::as_str).collect::<Vec<_>>());
    for text in [
        "COBALT",
        "\"cobalt '\u{c9}t\u{e9}'\"",
        "\u{2018}\u{e9}t\u{e9}",
    ] {
        assert_eq!(
            total(&d, &format!("content:{text}"), 500),
            names.len(),
            "{text}"
        );
    }
    let _ = fs::remove_dir_all(&r);
}

// What a file is, its first bytes say, whatever it is called.
#[test]
fn old_documents_mail_and_web_pages_are_searched() {
    let r = root("older");
    let rtf = "{\\rtf1\\ansi{\\fonttbl{\\f0 Hidden;}}quar{\\b terly} bud\\'67et caf\\'e9\\par}";
    let page = "<html><head><style>p {}</style></head>\n<p class=big>quarterly\n   budget of \
        R&amp;D</p> caf&eacute;</html>";
    let mail = format!(
        "Subject: =?utf-8?Q?quarterly_budget?=\r\nMIME-Version: 1.0\r\nContent-Type: \
         text/html\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        page.replace('=', "=3D").replace("bud", "bu=\r\nd")
    );
    let latin = b"<meta charset=\"iso-8859-1\">caf\xe9 quarterly<br>budget";
    let files: [(&str, &[u8]); 7] = [
        ("a.rtf", rtf.as_bytes()),
        ("b.doc", rtf.as_bytes()),
        ("c.html", page.as_bytes()),
        ("d.xls", page.as_bytes()),
        ("e.eml", mail.as_bytes()),
        ("f.doc", mail.as_bytes()),
        ("g.HTM", latin),
    ];
    for (name, data) in files {
        fs::write(r.join(name), data).unwrap();
    }
    let d = snap(&r, &files.map(|f| f.0));
    let all = files.map(|f| f.0);
    assert_eq!(found(&d, "content:\"Quarterly budget\""), all[..6]);
    assert_eq!(found(&d, "content:CAF\u{c9}"), all);
    assert_eq!(found(&d, "content:r&d"), all[2..6]);
    assert!(found(&d, "content:hidden").is_empty());
    // A web page is searched as it is written too.
    assert_eq!(found(&d, "content:class=big"), ["c.html", "d.xls"]);
    assert_eq!(found(&d, "content:style"), ["c.html", "d.xls"]);
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn text_inside_a_pdf_is_found_as_it_reads() {
    let r = root("pdf");
    let content = "BT /F 10 Tf (The quar) Tj [(terly) -300 (\\256nal)] TJ 0 -12 Td (budget is \
        exam-) Tj 0 -12 Td (ined) Tj 0 -40 Td (left) Tj 200 0 Td (right) Tj ET";
    let file = format!(
        "%PDF-1.4\n1 0 obj<</Pages 2 0 R>>endobj\n2 0 obj<</Kids[3 0 R]>>endobj\n3 0 obj<</Contents \
         4 0 R/Resources<</Font<</F<</Subtype/Type1/Encoding/StandardEncoding>>>>>>>>endobj\n\
         4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\ntrailer<</Root 1 0 R>>",
        content.len()
    );
    fs::write(r.join("paper.PDF"), &file).unwrap();
    // Locked with a password nobody gave.
    let locked = "<</Root 1 0 R/Encrypt<</Filter/Standard/V 1/R 2/P 0/O<00>/U<00>>>>>";
    fs::write(
        r.join("locked.pdf"),
        file.replace("<</Root 1 0 R>>", locked),
    )
    .unwrap();
    let d = snap(&r, &["paper.PDF", "locked.pdf"]);
    for text in ["quarterly FINAL budget is examined", "left", "right"] {
        assert_eq!(
            found(&d, &format!("content:\"{text}\"")),
            ["paper.PDF"],
            "{text}"
        );
    }
    for text in ["\"left right\"", "leftright", "endobj", "\"examined left\""] {
        assert!(found(&d, &format!("content:{text}")).is_empty(), "{text}");
    }
    let _ = fs::remove_dir_all(&r);
}

// The start of a picture has its caption. The rest of it is read only when
// the search names such files, however it does.
#[test]
fn of_pictures_and_sound_only_the_start_is_read_unless_named() {
    let r = root("media");
    let mut data = b"\xff\xd8 Caption: harbour caf\xc3\xa9 ".to_vec();
    data.resize(300 << 10, 0x9d);
    data.extend(b"deep words \xc3\xa9t\xc3\xa9");
    let names = ["a.JPG", "b.mp3", "c.dat"];
    for name in names {
        fs::write(r.join(name), &data).unwrap();
    }
    let d = snap(&r, &names);
    assert_eq!(found(&d, "content:harbour"), names);
    assert_eq!(found(&d, "content:\"harbour CAF\u{c9}\""), names);
    for text in ["content:\"deep words\"", "content:\"words \u{e9}t\u{e9}\""] {
        assert_eq!(found(&d, text), ["c.dat"]);
        assert_eq!(
            found(&d, &format!("{text} ext:jpg,dat")),
            ["a.JPG", "c.dat"]
        );
        assert_eq!(found(&d, &format!("*.jpg {text}")), ["a.JPG"]);
        let sound = Query {
            text: text.into(),
            kind: Some(Kind::Audio),
            ..Default::default()
        };
        assert_eq!(sound.search(d.clone(), || false).unwrap().total, 1);
    }
    let _ = fs::remove_dir_all(&r);
}

// A search after another reads only files that may tell something new, and
// says just what it would say on its own, whatever became of the files.
#[test]
fn files_that_did_not_change_are_not_read_again() {
    let r = root("again");
    let mut dir = Directory::new(Arc::from(r.as_path()));
    let text = |i: usize| match i % 7 {
        0 => "budget",
        1 => "budgets of <b>2027</b>",
        2 => "a bud<b>get</b> of\n2027",
        3 => "caf\u{e9} budget 2027",
        4 => "{\\rtf1 budgets\\par}",
        _ => "nothing",
    };
    for i in 0..210 {
        let ending = ["txt", "html", "rtf", "jpg"][i % 4];
        let name = format!("f{i:03}.{ending}");
        fs::write(r.join(&name), text(i)).unwrap();
        dir.push(&name, false, 1, i as i64);
    }
    // Read whole by a search that names its kind, and only then found.
    let deep = [vec![0x9d; 300 << 10], b"budget".to_vec()].concat();
    fs::write(r.join("deep.jpg"), deep).unwrap();
    dir.push("deep.jpg", false, 1, 1);
    let d = Arc::new(Snapshot::from_dirs(vec![dir]));
    // A time this close to the search would have them all read again.
    std::thread::sleep(std::time::Duration::from_millis(4100));
    let texts = [
        "content:bud",
        "content:budget",
        "content:budgets",
        "content:budget f0",
        "content:budget jpg",
        "content:\"budget of\"",
        "content:\"budget of 2027\"",
        "content:caf\u{e9}",
        "-content:budgets",
        "-content:budget",
        "content:2027|f10",
    ];
    let q = |text: &str| Query {
        text: text.into(),
        limit: 1000,
        ..Default::default()
    };
    let paths = |r: &biteverything::search::Results| -> Vec<PathBuf> {
        (0..r.hits.len()).map(|i| r.path(i)).collect()
    };
    let first: Vec<_> = texts
        .iter()
        .map(|t| q(t).search(d.clone(), || false).unwrap())
        .collect();
    let same = || {
        for (now, alone) in texts.iter().map(|t| (t, q(t).search(d.clone(), || false))) {
            for (was, before) in texts.iter().zip(&first) {
                let after = q(now).follow(&q(was), before, d.clone(), || false);
                let (after, alone) = (after.unwrap(), alone.as_ref().unwrap());
                assert_eq!(paths(&after), paths(alone), "{now} after {was}");
                assert_eq!(after.total, alone.total);
            }
        }
    };
    same();
    // Files written anew, one with its old time given back, and one gone.
    let old = fs::metadata(r.join("f005.html"))
        .unwrap()
        .modified()
        .unwrap();
    fs::write(r.join("f005.html"), "budgets of 2027").unwrap();
    fs::File::options()
        .write(true)
        .open(r.join("f005.html"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    fs::write(r.join("f000.txt"), "nothing").unwrap();
    fs::remove_file(r.join("f007.jpg")).unwrap();
    same();
    let _ = fs::remove_dir_all(&r);
}

// A word in a web page is what it looks like, whatever is written inside it.
#[test]
fn words_cut_by_tags_are_found_in_web_pages() {
    let r = root("cutword");
    let far = "<p>filler text</p>\n".repeat(20_000);
    let pages = [
        ("tag.html", "<p><B>IM</B>portant budget".to_owned()),
        ("shy.html", "an im&shy;port&shy;ant thing".into()),
        ("wbr.html", "impor<wbr>tant".into()),
        ("deep.html", "imp<b><i></i></b><!-- > -->ortant".into()),
        ("far.html", format!("{far}<i>impor</i>tant{far}")),
        ("apart.html", "<td>im</td><td>portant</td>".into()),
        ("space.html", "im</b> portant".into()),
        ("other.html", format!("{far}<b>im</b>port budget")),
        ("plain.txt", "<b>im</b>portant".into()),
    ];
    let names: Vec<_> = pages.iter().map(|p| p.0).collect();
    for (name, text) in &pages {
        fs::write(r.join(name), text).unwrap();
    }
    let d = snap(&r, &names);
    let want = ["deep.html", "far.html", "shy.html", "tag.html", "wbr.html"];
    assert_eq!(found(&d, "content:important"), want);
    assert_eq!(found(&d, "content:\"important budget\""), ["tag.html"]);
    assert_eq!(
        found(&d, "content:\"<B>IM\""),
        ["other.html", "plain.txt", "tag.html"]
    );
    // Wherever the ends of what is read at once fall.
    for at in 65_520..65_540 {
        fs::write(
            r.join("far.html"),
            format!("{}im<b>portant", " ".repeat(at)),
        )
        .unwrap();
        assert_eq!(found(&d, "content:important"), want, "{at}");
    }
    let _ = fs::remove_dir_all(&r);
}
