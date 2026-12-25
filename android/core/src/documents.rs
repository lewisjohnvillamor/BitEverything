//! The text inside PDF, Word, Excel, PowerPoint, OpenDocument, EPUB and RTF
//! files. All but PDF is read as on the desktop, by the same code. PDFs are
//! read a page at a time here, to tell which pages are scans. Files come from
//! anywhere, so nothing in them is trusted: what is read and what is made of
//! it both have limits, and a page that cannot be read costs that page alone.
use biteverything::documents::{self as shared, Format};
use std::{
    fs::File,
    io::Read,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

/// The names of files read here end in one of these.
pub const KINDS: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "doc", "xlsx", "xlsm", "xls", "pptx", "pptm", "ppsx", "ppt",
    "odt", "ods", "odp", "epub", "rtf",
];
/// Larger files are left alone, as when looking inside plain ones.
pub const LARGEST: u64 = 64 << 20;
/// As much text is kept of one file: some two thousand pages.
pub const MOST: usize = 4 << 20;

/// Fewer letters than this on a page with a picture are a stamp or a page
/// number on a scan, not its text.
const FEW: usize = 50;

/// Pages from and to, both in, counted from 1.
pub type Pages = (u32, u32);
/// Every page of a PDF, however many those are.
pub const ALL: Pages = (1, u32::MAX);

/// What was read of a file.
#[derive(Debug, Default, PartialEq)]
pub struct Text {
    /// Words parted by white space.
    pub text: String,
    /// Pages of a PDF that seem to be pictures of text.
    pub scanned: Vec<Pages>,
}

/// The text in the file at `path`. Empty where there is none, as in a
/// scanned PDF, or none to be had, as behind a password. Nothing when `stop`
/// said to stop.
pub fn text(path: &Path, stop: &dyn Fn() -> bool) -> Option<Text> {
    let mut out = Text::default();
    // What the libraries make of a damaged file can be a panic.
    let _ = catch_unwind(AssertUnwindSafe(|| read(path, &mut out, stop)));
    (!stop()).then_some(out)
}

fn read(path: &Path, all: &mut Text, stop: &dyn Fn() -> bool) -> Option<()> {
    let out = &mut all.text;
    let about = std::fs::symlink_metadata(path).ok()?;
    if !about.is_file() || about.len() > LARGEST {
        return None;
    }
    let file = File::open(path).ok()?;
    let whole = |file: File| {
        let mut data = vec![];
        file.take(LARGEST).read_to_end(&mut data).ok()?;
        Some(data)
    };
    let name = path.extension().and_then(|e| e.to_str());
    let name = name.unwrap_or_default().to_ascii_lowercase();
    // By what it is, whatever its name says: many a .doc is RTF or HTML.
    let format = match shared::format(&name, &file) {
        Some(Format::Pdf) => {
            pdf(&whole(file)?, all, stop);
            return Some(());
        }
        Some(format) => format,
        None => {
            push(out, &decoded(&whole(file)?));
            return Some(());
        }
    };
    // The desktop's reader gives UTF-8 cut anywhere. What came before some
    // damage counts too, so how it ends does not matter.
    let mut data = vec![];
    let read = || {
        let scratch = &mut shared::Scratch::default();
        shared::text(format, &file, about.len(), scratch, stop, &mut |piece| {
            data.extend_from_slice(piece);
            match data.len() < MOST {
                true => Ok(()),
                false => Err(shared::Stop::Enough),
            }
        })
    };
    let _ = catch_unwind(AssertUnwindSafe(read));
    push(out, &String::from_utf8_lossy(&data));
    Some(())
}

fn push(out: &mut String, text: &str) {
    let room = MOST.saturating_sub(out.len());
    let end = (0..=room.min(text.len()))
        .rev()
        .find(|&i| text.is_char_boundary(i));
    out.push_str(&text[..end.unwrap_or(0)]);
}

// UTF-16 where it starts with that mark, and UTF-8 otherwise.
fn decoded(data: &[u8]) -> String {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = data[2..]
            .chunks_exact(2)
            .map(|b| of([b[0], b[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match data {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(data).into_owned(),
    }
}

fn pdf(data: &[u8], all: &mut Text, stop: &dyn Fn() -> bool) {
    // Until it is known better: what this library cannot open, Android may.
    all.scanned = vec![ALL];
    let Ok(mut doc) = pdf_extract::Document::load_mem(data) else {
        return;
    };
    // Many can be opened by anyone and are only kept from being changed.
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        all.scanned.clear();
        return;
    }
    let pages = doc.get_pages();
    if pages.is_empty() {
        return;
    }
    all.scanned.clear();
    let out = &mut all.text;
    for (page, id) in pages {
        if stop() || out.len() >= MOST {
            return;
        }
        let mut text = String::new();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let mut plain = pdf_extract::PlainTextOutput::new(&mut text);
            let _ = pdf_extract::output_doc_page(&doc, &mut plain, page);
        }));
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        let letters = letters.take(FEW).count();
        // With no letter at all, they may also be drawn as lines.
        if letters == 0 || letters < FEW && pictured(&doc, id) {
            match all.scanned.last_mut() {
                Some(last) if last.1 + 1 == page => last.1 = page,
                _ => all.scanned.push((page, page)),
            }
        }
        push(out, &joined(&text));
        push(out, "\n");
    }
}

// Whether a page has a picture, or something else that is drawn as one.
fn pictured(doc: &pdf_extract::Document, page: pdf_extract::ObjectId) -> bool {
    let Ok((own, others)) = doc.get_page_resources(page) else {
        return true;
    };
    let others = others.iter().filter_map(|&id| doc.get_dictionary(id).ok());
    own.into_iter().chain(others).any(|r| {
        let drawn = r.get(b"XObject").and_then(|x| doc.dereference(x));
        let drawn = drawn.as_ref().map(|(_, x)| x.as_dict());
        drawn.is_ok_and(|x| x.is_ok_and(|x| !x.is_empty()))
    })
}

// Words cut in two at the end of a line, put together again.
fn joined(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let line = line.trim_end();
        let cut = line.strip_suffix(['-', '\u{ad}', '\u{2010}']);
        let on = |l: &&str| l.trim_start().starts_with(char::is_lowercase);
        match cut {
            Some(cut) if cut.ends_with(char::is_alphabetic) && lines.peek().is_some_and(on) => {
                out.push_str(cut);
                // The next line's own indent would part the word again.
                if let Some(next) = lines.peek_mut() {
                    *next = next.trim_start();
                }
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}
