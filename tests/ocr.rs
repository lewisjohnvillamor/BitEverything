//! Reading the words in pictures with what this computer has for it. Without
//! any, only what is refused beforehand is checked, unless `BIT_EXPECT_OCR` is
//! set.
use biteverything::ocr::{Reader, Refused};
use std::path::{Path, PathBuf};

const GO_ON: &(dyn Fn() -> bool + Sync) = &|| false;
const WORDS: &[u8] = include_bytes!("../assets/words.png");

fn reader() -> Option<Reader> {
    match Reader::new() {
        Ok(reader) => Some(reader),
        Err(why) => {
            assert!(std::env::var_os("BIT_EXPECT_OCR").is_none(), "{why}");
            eprintln!("skipped: {why}");
            None
        }
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bit-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn expect_words(reader: &mut Reader, path: &Path) {
    let text = reader.read(path, GO_ON).unwrap().to_lowercase();
    for word in ["harbour", "invoice", "4821", "payment", "due", "thursday"] {
        assert!(text.contains(word), "no {word} in {text:?}");
    }
}

#[test]
fn words_in_a_picture_are_read() {
    let Some(mut reader) = reader() else { return };
    assert!(!reader.languages().is_empty());
    let folder = Folder::new("ocr-words");
    let picture = folder.file("-l words.png", WORDS);
    // More than once, as one reader does for a whole folder.
    for _ in 0..3 {
        expect_words(&mut reader, &picture);
    }
    // And again on another thread, once the first has let go.
    drop(reader);
    std::thread::spawn(move || expect_words(&mut Reader::new().unwrap(), &picture))
        .join()
        .unwrap();
}

#[test]
fn a_picture_with_no_words_has_no_text() {
    let Some(mut reader) = reader() else { return };
    let folder = Folder::new("ocr-blank");
    // A white BMP of 200 by 100, and one too small to look at.
    for (w, h) in [(200_u32, 100_u32), (16, 8)] {
        let size = w * 3 * h;
        let mut bytes = b"BM".to_vec();
        for n in [
            54 + size,
            0,
            54,
            40,
            w,
            h,
            1 | 24 << 16,
            0,
            size,
            0,
            0,
            0,
            0,
        ] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.resize((54 + size) as usize, 255);
        let picture = folder.file("blank.bmp", &bytes);
        assert_eq!(reader.read(&picture, GO_ON), Ok(String::new()));
    }
}

#[test]
fn damaged_pictures_are_refused() {
    let Some(mut reader) = reader() else { return };
    let folder = Folder::new("ocr-damaged");
    let refused = |r| matches!(r, Err(Refused::Picture(_)));
    let mut bomb = WORDS.to_vec();
    bomb[16..24].fill(0x7f);
    for bytes in [
        b"" as &[u8],
        b"words.png",
        &WORDS[..20],
        &[0xff; 4096],
        &bomb,
    ] {
        let picture = folder.file("wrong.png", bytes);
        assert!(refused(reader.read(&picture, GO_ON)));
    }
    // A good header with nothing good after it. An engine may take what there
    // is for a blank picture, but finds no words in it.
    let mut torn = WORDS.to_vec();
    torn[33..].fill(0x55);
    for bytes in [&WORDS[..33], &torn] {
        let picture = folder.file("torn.png", bytes);
        let read = reader.read(&picture, GO_ON);
        assert!(
            refused(read.clone()) || read == Ok(String::new()),
            "{read:?}"
        );
    }
    assert!(refused(reader.read(&folder.0, GO_ON)));
    assert!(refused(reader.read(&folder.0.join("none.png"), GO_ON)));
    let picture = folder.file("words.png", WORDS);
    #[cfg(unix)]
    {
        let link = folder.0.join("link.png");
        std::os::unix::fs::symlink(&picture, &link).unwrap();
        assert!(refused(reader.read(&link, GO_ON)));
    }
    assert_eq!(reader.read(&picture, &|| true), Err(Refused::Stopped));
    // None of it keeps the reader from the next good one.
    expect_words(&mut reader, &picture);
}
