//! The text inside PDF, Word, Excel, PowerPoint, OpenDocument, EPUB and RTF
//! files. Files come from anywhere, so nothing in them is trusted: what is
//! read and what is made of it both have limits, and a page that cannot be
//! read costs that page alone.
use std::{
    fs::File,
    io::{Read, Seek},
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
    let mut file = File::open(path).ok()?;
    let mut start = [0; 4];
    file.read_exact(&mut start).ok()?;
    file.rewind().ok()?;
    // By what it is, whatever its name says: many a .doc is RTF or HTML.
    if start == *b"PK\x03\x04" {
        return zipped(file, out, stop);
    }
    let mut data = vec![];
    file.take(LARGEST).read_to_end(&mut data).ok()?;
    match &start {
        b"{\\rt" => rtf(&data, out),
        b"\xd0\xcf\x11\xe0" => old(&data, out),
        _ if memchr::memmem::find(&data[..data.len().min(1024)], b"%PDF-").is_some() => {
            pdf(&data, all, stop);
        }
        _ => {
            let text = decoded(&data);
            if text.trim_start().starts_with('<') {
                marked(&text, None, out);
            } else {
                push(out, &text);
            }
        }
    }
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

fn zipped(file: File, out: &mut String, stop: &dyn Fn() -> bool) -> Option<()> {
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut names: Vec<String> = zip
        .file_names()
        .filter_map(|n| Some(n.ok()?.into_owned()))
        .collect();
    // Slide 10 comes after slide 9.
    names.sort_by_key(|n| (n.len(), n.clone()));
    let has = |name: &str| names.iter().any(|n| n == name);
    let (word, slides, sheets) = (
        has("word/document.xml"),
        has("ppt/presentation.xml"),
        has("xl/workbook.xml"),
    );
    let (open, book) = (has("content.xml"), has("META-INF/container.xml"));
    let wanted = |n: &str| {
        let part = |folder: &str, starts: &[&str]| {
            n.strip_prefix(folder).is_some_and(|rest| {
                rest.ends_with(".xml") && starts.iter().any(|s| rest.starts_with(s))
            })
        };
        if word {
            part(
                "word/",
                &["document", "header", "foot", "endnotes", "comments."],
            )
        } else if slides {
            part("ppt/", &["slides/slide", "notesSlides/notes"])
        } else if sheets {
            part("xl/", &["sharedStrings", "worksheets/sheet"])
        } else if open {
            n == "content.xml"
        } else {
            book && [".xhtml", ".html", ".htm"].iter().any(|e| n.ends_with(e))
        }
    };
    let only: Option<&[&str]> = (word || slides || sheets).then_some(&["t", "v"]);
    for name in names.iter().filter(|n| wanted(n)) {
        if stop() || out.len() >= MOST {
            break;
        }
        let Ok(part) = zip.by_name(name) else {
            continue;
        };
        let mut data = vec![];
        // A damaged part is read as far as it goes.
        let _ = part.take(LARGEST).read_to_end(&mut data);
        marked(&decoded(&data), only, out);
        push(out, "\n");
    }
    Some(())
}

// Within a word these change how it looks, and do not part it.
const INLINE: &[&str] = &[
    "a",
    "abbr",
    "b",
    "bookmark",
    "bookmark-end",
    "bookmark-start",
    "em",
    "font",
    "i",
    "r",
    "rPr",
    "small",
    "soft-page-break",
    "span",
    "strong",
    "sub",
    "sup",
    "t",
    "u",
];
// Text in these is not for reading: scripts, and how Japanese is spoken.
const UNREAD: &[&str] = &["script", "style", "rPh", "annotation", "tracked-changes"];

// The text between the marks of XML or HTML, or that directly inside marks
// named in `only`.
fn marked(text: &str, only: Option<&[&str]>, out: &mut String) {
    let mut rest = text;
    let mut inside = false;
    // In a spreadsheet, whether the cell holds the number of a text that is
    // kept elsewhere, and not a value.
    let mut number = false;
    while !rest.is_empty() && out.len() < MOST {
        let at = memchr::memchr(b'<', rest.as_bytes()).unwrap_or(rest.len());
        if at > 0 && (only.is_none() || inside) {
            unescape(&rest[..at], out);
        }
        rest = &rest[at..];
        if let Some(raw) = rest.strip_prefix("<![CDATA[") {
            let end = raw.find("]]>").unwrap_or(raw.len());
            push(out, &raw[..end]);
            rest = raw.get(end + 3..).unwrap_or_default();
            continue;
        }
        let end = if rest.starts_with("<!--") { "-->" } else { ">" };
        let Some(close) = rest.find(end) else {
            return;
        };
        let mark = rest[1..close].trim_end_matches('/');
        let empty = rest[..close].ends_with('/');
        rest = &rest[close + end.len()..];
        let (closing, mark) = match mark.strip_prefix('/') {
            Some(mark) => (true, mark),
            None => (false, mark),
        };
        let name = mark.split(char::is_whitespace).next().unwrap_or_default();
        let name = name.rsplit(':').next().unwrap_or_default();
        if !closing && !empty && UNREAD.contains(&name) {
            // To its end, which has the same prefix.
            let whole = mark.split(char::is_whitespace).next().unwrap_or_default();
            let end = format!("</{whole}");
            rest = rest.find(&end).map_or("", |at| &rest[at..]);
            continue;
        }
        if only.is_some() {
            if name == "c" && !closing {
                number = mark.contains(" t=\"s\"");
            }
            let wanted = only.is_some_and(|o| o.contains(&name)) && !(name == "v" && number);
            inside = wanted && !closing && !empty;
        }
        if !INLINE.contains(&name) && !out.ends_with(char::is_whitespace) {
            push(out, " ");
        }
    }
}

fn unescape(text: &str, out: &mut String) {
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        push(out, &rest[..at]);
        rest = &rest[at + 1..];
        let Some(end) = rest.bytes().take(10).position(|b| b == b';') else {
            push(out, "&");
            continue;
        };
        let code = |s: &str, radix| u32::from_str_radix(s, radix).ok().and_then(char::from_u32);
        let one = match &rest[..end] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            name => match name.strip_prefix('#') {
                Some(n) => match n.strip_prefix(['x', 'X']) {
                    Some(hex) => code(hex, 16),
                    None => code(n, 10),
                },
                None => None,
            },
        };
        push(out, one.unwrap_or(' ').encode_utf8(&mut [0; 4]));
        rest = &rest[end + 1..];
    }
    push(out, rest);
}

// A byte as Windows' Western code page has it.
fn western(b: u8) -> char {
    const ODD: &str = "€ ‚ƒ„…†‡ˆ‰Š‹Œ Ž  ‘’“”•–—˜™š›œ žŸ";
    match b {
        0x80..=0x9f => ODD.chars().nth(usize::from(b - 0x80)).unwrap_or(' '),
        _ => char::from(b),
    }
}

fn rtf(data: &[u8], out: &mut String) {
    // How deep the groups go, from where one is left out, and how many
    // characters stand in for one given by number.
    let (mut depth, mut skip, mut stand) = (0_usize, None::<usize>, 1_usize);
    let mut left = 0;
    let mut at = 0;
    let mut half = None::<u16>;
    while at < data.len() && out.len() < MOST {
        let b = data[at];
        at += 1;
        let mut one = None;
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if skip.is_some_and(|s| depth < s) {
                    skip = None;
                }
            }
            b'\\' => {
                let Some(&next) = data.get(at) else { return };
                if !next.is_ascii_alphabetic() {
                    at += 1;
                    match next {
                        b'\'' => {
                            let hex = data.get(at..at + 2).unwrap_or_default();
                            at += hex.len();
                            let hex = std::str::from_utf8(hex).unwrap_or_default();
                            one = u8::from_str_radix(hex, 16).ok().map(western);
                        }
                        b'*' => skip = skip.or(Some(depth)),
                        b'~' => one = Some(' '),
                        b'\\' | b'{' | b'}' => one = Some(char::from(next)),
                        _ => {}
                    }
                } else {
                    let len = |from: usize, f: fn(&u8) -> bool| {
                        data[from..].iter().take_while(|b| f(b)).count()
                    };
                    let end = at + len(at, u8::is_ascii_alphabetic);
                    let word = &data[at..end];
                    let minus = usize::from(data.get(end) == Some(&b'-'));
                    let stop = end + minus + len(end + minus, u8::is_ascii_digit);
                    let value = std::str::from_utf8(&data[end..stop]).unwrap_or_default();
                    let value: Option<i64> = value.parse().ok();
                    at = stop + usize::from(data.get(stop) == Some(&b' '));
                    match word {
                        b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict"
                        | b"object" => skip = skip.or(Some(depth)),
                        b"bin" => at += value.unwrap_or(0).clamp(0, 1 << 30) as usize,
                        b"uc" => stand = value.unwrap_or(1).clamp(0, 9) as usize,
                        b"par" | b"line" | b"tab" | b"cell" | b"row" | b"page" | b"sect" => {
                            one = Some(' ');
                        }
                        b"u" => {
                            // Signed, and in halves beyond 16 bits.
                            let unit = value.unwrap_or(32) as u16;
                            let units = [half.take().unwrap_or(unit), unit];
                            let of = if units[0] == unit {
                                &units[1..]
                            } else {
                                &units
                            };
                            match char::decode_utf16(of.iter().copied()).next() {
                                Some(Ok(c)) => one = Some(c),
                                _ => half = Some(unit),
                            }
                            if skip.is_none()
                                && let Some(c) = one.take()
                            {
                                push(out, c.encode_utf8(&mut [0; 4]));
                            }
                            left = stand;
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            b'\r' | b'\n' => {}
            _ => one = Some(western(b)),
        }
        if let Some(c) = one {
            if left > 0 {
                left -= 1;
            } else if skip.is_none() {
                push(out, c.encode_utf8(&mut [0; 4]));
            }
        } else {
            left = 0;
        }
    }
}

// The older Word, Excel and PowerPoint files keep most text as it is, in one
// byte a letter or two, among much else. Every run of either is taken, so
// some that nobody wrote comes along.
fn old(data: &[u8], out: &mut String) {
    let wide = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    // Behind a password there is only noise.
    if memchr::memmem::find(data, &wide("EncryptedPackage")).is_some() {
        return;
    }
    const RUN: usize = 4;
    let narrow =
        |b: u8| matches!(b, 0x20..=0x7e | 0x91..=0x97 | 0xc0..=0xff | b'\t' | b'\r' | 0xa0);
    let letter = |b: &[u8]| {
        let c = char::from_u32(u32::from(u16::from_le_bytes([b[0], b[1]])))?;
        let fits = match b[1] {
            0 => narrow(b[0]) && !(0x80..0xa0).contains(&b[0]),
            // Letters up to Greek and Cyrillic, and typographic quotes.
            1..=5 => c.is_alphabetic(),
            0x20 => matches!(b[0], 0x10..=0x26),
            _ => false,
        };
        fits.then_some(c)
    };
    let mut at = 0;
    while at < data.len() && out.len() < MOST {
        let run: String = data[at..].chunks_exact(2).map_while(letter).collect();
        let long = run.chars().count();
        if long >= RUN {
            push(out, &run);
            push(out, " ");
            at += long * 2;
            continue;
        }
        let run = data[at..].iter().take_while(|&&b| narrow(b)).count();
        let bytes = &data[at..at + run];
        let plain = bytes
            .iter()
            .filter(|b| b.is_ascii_alphanumeric() || **b == b' ')
            .count();
        if run >= RUN && plain * 4 >= run * 3 {
            let text: String = bytes.iter().map(|&b| western(b)).collect();
            push(out, &text);
            push(out, " ");
        }
        at += run.max(1);
    }
}
