//! One letter, saved by LibreOffice, Python's office libraries and
//! ReportLab in every format there is a reader for.
use bite::{
    documents,
    texts::{Next, Of, Texts},
};
use std::{fs, io::Read, path::PathBuf};

fn file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/documents")
        .join(name)
}

fn text(path: &std::path::Path) -> String {
    let text = documents::text(path, &|| false).unwrap().text;
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").replace('\u{2019}', "'")
}

fn has(name: &str, wanted: &[&str]) {
    let text = text(&file(name));
    for w in wanted {
        assert!(text.contains(w), "{name} lacks {w:?}: {text:?}");
    }
}

const LETTER: [&str; 3] = [
    "Lease agreement",
    "The tenant's deposit is 25,000 pesos & due on 1 March.",
    "Peña Residences, café on the ground floor.",
];

#[test]
fn every_format_gives_its_text() {
    let mut poor = vec![];
    for end in documents::KINDS {
        let name = format!("letter.{end}");
        if *end == "ppt" || !file(&name).exists() {
            poor.push(*end);
            continue;
        }
        has(&name, &LETTER);
    }
    // The same as others here, but for .ppt, tried below.
    assert_eq!(poor, ["docm", "dotx", "xlsm", "pptm", "ppsx", "ppt"]);
}

#[test]
fn more_than_the_body_is_read() {
    has("letter.docx", &["Unit Fourteen", "Footer mark sampaguita"]);
    has("letter.odt", &["Unit Fourteen"]);
    has("letter.doc", &["Footer mark sampaguita"]);
    has("letter.pptx", &["Spoken sampaguita"]);
    for name in ["letter.xlsx", "letter.xls", "letter.ods"] {
        has(name, &["Unit", "Fourteen"]);
    }
    // Numbers of a sheet are in the file as numbers.
    for name in ["letter.xlsx", "letter.xls", "letter.ods"] {
        has(name, &["184.5"]);
    }
}

// The older files name their typefaces and styles in the same bytes as text.
#[test]
fn what_nobody_wrote_is_left_out() {
    for name in ["letter.doc", "letter.xls", "letter.docx", "letter.rtf"] {
        let text = text(&file(name));
        for w in ["Calibri", "Times New Roman", "Normal", "Microsoft"] {
            assert!(!text.contains(w), "{name} has {w:?}: {text:?}");
        }
    }
}

#[test]
fn an_old_presentation_gives_its_text() {
    let path = std::env::temp_dir().join(format!("bite-{}.ppt", std::process::id()));
    let mut data = vec![];
    let packed = fs::File::open(file("letter.ppt.gz")).unwrap();
    flate2::read::GzDecoder::new(packed)
        .read_to_end(&mut data)
        .unwrap();
    fs::write(&path, data).unwrap();
    let text = text(&path);
    fs::remove_file(path).unwrap();
    for w in LETTER {
        assert!(
            text.contains(w),
            "{w:?} is not in {:?}",
            &text[..2000.min(text.len())]
        );
    }
}

#[test]
fn pdfs_of_all_sorts() {
    let all = [
        LETTER[0],
        LETTER[1],
        "long agreement between",
        "Second page sampaguita",
    ];
    has("plain.pdf", &all);
    // Only printing is locked.
    has("locked.pdf", &all);
    assert_eq!(text(&file("secret.pdf")), "");
    // Cut off: whatever comes of it, it comes back.
    text(&file("damaged.pdf"));
}

#[test]
fn nonsense_does_no_harm() {
    let folder = std::env::temp_dir().join(format!("bite-nonsense-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let mut seed = 7_u32;
    let mut any = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed >> 16
    };
    for of in fs::read_dir(file("")).unwrap() {
        let of = of.unwrap().path();
        let whole = fs::read(&of).unwrap();
        for round in 0..12 {
            let mut data = whole.clone();
            for _ in 0..=round * 4 {
                let at = any() as usize * 7 % data.len();
                data[at] = any() as u8;
            }
            if round % 3 == 0 {
                data.truncate(any() as usize % whole.len());
            }
            let path = folder.join(of.file_name().unwrap());
            fs::write(&path, data).unwrap();
            assert!(documents::text(&path, &|| false).unwrap().text.len() <= documents::MOST);
        }
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn pages_that_are_scans_are_told() {
    let pages = |name: &str| documents::text(&file(name), &|| false).unwrap().scanned;
    // A typed page, a scan, one with a stamp on it, typed, and one sideways.
    assert_eq!(pages("scan.pdf"), [(2, 3), (5, 5)]);
    assert!(text(&file("scan.pdf")).contains("Typed cover page."));
    for typed in ["letter.pdf", "plain.pdf", "locked.pdf", "letter.docx"] {
        assert_eq!(pages(typed), [], "{typed}");
    }
    // Nobody gets behind a password.
    assert_eq!(pages("secret.pdf"), []);
}

#[test]
fn stopped_when_told() {
    assert_eq!(documents::text(&file("plain.pdf"), &|| true), None);
}

#[test]
fn a_store_from_an_earlier_version_starts_afresh() {
    let folder = std::env::temp_dir().join(format!("bite-store-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("pictures.jsonl"),
        "[\"/a.png\",1,2,\"old words\"]\n",
    )
    .unwrap();
    let mut texts = Texts::load(&folder, Of::Pictures);
    assert_eq!(texts.progress(None, None), (0, 0));
    assert_eq!(texts.next(None, None), Next::Wait);
    let list = fs::read_to_string(folder.join("pictures.jsonl")).unwrap();
    assert_eq!(list, "1\n");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn documents_read_the_old_way_are_read_again() {
    let folder = std::env::temp_dir().join(format!("bite-papers-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    for name in ["documents.jsonl", "documents.3.txt", "pictures.jsonl"] {
        fs::write(folder.join(name), "3\n").unwrap();
    }
    Texts::load(&folder, Of::Documents);
    let left = |name: &str| folder.join(name).exists();
    assert!(!left("documents.jsonl") && !left("documents.3.txt") && left("pictures.jsonl"));
    fs::remove_dir_all(folder).unwrap();
}

// As when an update of the app has search take ł for l.
#[test]
fn texts_are_folded_again_when_search_folds_another_way() {
    let folder = std::env::temp_dir().join(format!("bite-letters-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let old = "RESUME\u{301} at noon";
    fs::write(folder.join("pictures.4.txt"), old).unwrap();
    let list = format!("4\n[\"/a.png\",1,2,0,{},[]]\n", old.len());
    fs::write(folder.join("pictures.jsonl"), list).unwrap();
    let kept = |n: u64| fs::read_to_string(folder.join(format!("pictures.{n}.txt")));
    Texts::load(&folder, Of::Pictures);
    assert_eq!(kept(5).unwrap(), "resume at noon");
    // Only once.
    let mut texts = Texts::load(&folder, Of::Pictures);
    assert_eq!(texts.progress(None, None), (0, 0));
    assert!(kept(5).is_ok() && kept(6).is_err());
    let list = fs::read_to_string(folder.join("pictures.jsonl")).unwrap();
    assert_eq!(list, "5\n[\"/a.png\",1,2,0,14,[]]\n");
    fs::remove_dir_all(folder).unwrap();
}
