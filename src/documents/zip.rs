//! Office, OpenDocument and EPUB files: zip archives of XML. Members are
//! found from the list at the end of the archive, and only those that hold
//! text are read, one after another, never the pictures beside them.
use super::{
    Out, Scratch, Source, Stop, iwork,
    xml::{Kind, Xml},
};

// How much of the list of members is read at once, and how much of a name:
// those that hold text are short.
const LIST: usize = 1 << 13;
const NAME: usize = 128;

pub fn text(source: &Source, scratch: &mut Scratch, out: Out) -> Result<(), Stop> {
    let Scratch { inflate, piece } = scratch;
    let (mut at, end, shift) = members(source, piece)?;
    // What is in `piece`: the bytes of the file from `from` on.
    let (mut from, mut held) = (0, 0);
    while at < end {
        if held == 0 || at + (46 + NAME) as u64 > from + held as u64 {
            from = at;
            held = source.read(at, piece)?;
        }
        let entry = &piece[(at - from) as usize..held];
        if entry.len() < 46 || !entry.starts_with(b"PK\x01\x02") {
            return Err(Stop::Unreadable);
        }
        let name = usize::from(short(entry, 28));
        let kind = entry.get(46..46 + name).and_then(part);
        let header = u64::from(long(entry, 42)) + shift;
        let packed = long(entry, 20).into();
        // Locked with a password, or packed in a way no document uses.
        let method = short(entry, 10);
        let readable = short(entry, 8) & 1 == 0 && (method == 0 || method == 8);
        at += 46 + (name + usize::from(short(entry, 30)) + usize::from(short(entry, 32))) as u64;
        let Some(kind) = kind.filter(|_| readable) else {
            continue;
        };
        // Not one more after too much of them.
        source.spend(1 << 10)?;
        let mut own = [0; 30];
        source.read(header, &mut own)?;
        if !own.starts_with(b"PK\x03\x04") {
            continue;
        }
        let mut next = header + 30 + u64::from(short(&own, 26)) + u64::from(short(&own, 28));
        let Part::Xml(kind) = kind else {
            // Never packed twice, and a damaged one hides no other.
            if method == 0
                && let Err(stop) = iwork::text(source, next, next + packed, out)
                && stop != Stop::Unreadable
            {
                return Err(stop);
            }
            continue;
        };
        let mut left: u64 = packed;
        let mut fill = |into: &mut [u8]| {
            let most = into.len().min(left.try_into().unwrap_or(usize::MAX));
            let n = source.read_packed(next, &mut into[..most])?;
            next += n as u64;
            left -= n as u64;
            Ok(n)
        };
        let mut xml = Xml::new(kind);
        let mut read = |bytes: &[u8]| {
            source.spend(bytes.len())?;
            xml.push(bytes, out)
        };
        let result = if method == 0 {
            inflate.copy(&mut fill, &mut read)
        } else {
            inflate.run(&mut fill, &mut read)
        };
        // One damaged member does not hide what the others say.
        if !matches!(result, Ok(()) | Err(Stop::Unreadable)) {
            return result;
        }
        xml.end(out)?;
    }
    Ok(())
}

// Where the list of members starts and ends, and how far every place it
// names is off, as it is where something was put before the archive.
fn members(source: &Source, piece: &mut Vec<u8>) -> Result<(u64, u64, u64), Stop> {
    const LAST: &[u8] = b"PK\x05\x06";
    // The archive may end with a comment, which is nearly always none.
    for size in [LIST, 22 + 0xffff] {
        piece.resize(size, 0);
        let from = source.len.saturating_sub(size as u64);
        let n = source.read(from, piece)?;
        if let Some(at) = memchr::memmem::rfind(&piece[..n], LAST)
            && let Some(record) = piece[at..n].first_chunk::<22>()
        {
            let end = from + at as u64;
            let start = end.checked_sub(long(record, 12).into());
            let shift = start.and_then(|s| s.checked_sub(long(record, 16).into()));
            let found = start.zip(shift).map(|(start, shift)| (start, end, shift));
            piece.truncate(LIST);
            return found.ok_or(Stop::Unreadable);
        }
    }
    Err(Stop::Unreadable)
}

fn short(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn long(bytes: &[u8], at: usize) -> u32 {
    u32::from(short(bytes, at)) | u32::from(short(bytes, at + 2)) << 16
}

enum Part {
    Xml(Kind),
    Iwork,
}

// Whether the member named `name` holds text a reader sees, and how it is
// written. Styles, themes, layouts and settings do not.
fn part(name: &[u8]) -> Option<Part> {
    let name = std::str::from_utf8(name).ok()?.to_ascii_lowercase();
    let (folder, file) = name.rsplit_once('/').unwrap_or(("", &name));
    let (stem, extension) = file.rsplit_once('.')?;
    let starts = |with: &[&str]| with.iter().any(|w| stem.starts_with(w));
    let kind = match (extension, folder) {
        ("iwa", "index") if stem == "document" || starts(&["slide"]) => return Some(Part::Iwork),
        ("iwa", "index/tables") if stem.contains("datalist") => return Some(Part::Iwork),
        ("xhtml" | "html" | "htm", _) => Some(Kind::Html),
        ("xml", "word") => starts(&[
            "document",
            "header",
            "footer",
            "footnotes",
            "endnotes",
            "comments",
        ])
        .then_some(Kind::Office),
        ("xml", "xl") => starts(&["workbook", "sharedstrings", "comments"]).then_some(Kind::Office),
        ("xml", "word/diagrams" | "xl/diagrams" | "ppt/diagrams") => {
            starts(&["data"]).then_some(Kind::Office)
        }
        (
            "xml",
            "word/charts"
            | "xl/charts"
            | "ppt/charts"
            | "xl/worksheets"
            | "xl/comments"
            | "xl/threadedcomments"
            | "xl/drawings"
            | "ppt/slides"
            | "ppt/notesslides"
            | "ppt/comments",
        ) => Some(Kind::Office),
        // The second has the headers and footers.
        ("xml", _) if matches!(stem, "content" | "styles") => Some(Kind::Open),
        _ => None,
    };
    kind.map(Part::Xml)
}

#[cfg(test)]
mod tests {
    use crate::documents::{Format, Scratch, Stop, text};
    use std::io::Write;

    // A small file whose list names the same large member again and again.
    #[test]
    fn a_file_that_unfolds_without_end_is_given_up() {
        endless(0, &[&b"<w:t>"[..], &b"x".repeat(1_200_000)].concat());
        // Blocks with nothing in them take work too.
        endless(8, &b"\0\0\0\xff\xff".repeat(200_000));
    }

    fn endless(method: u8, body: &[u8]) {
        let len = (body.len() as u32).to_le_bytes();
        let own = [
            b"PK\x03\x04",
            &[0; 22][..],
            &[17, 0, 0, 0],
            b"word/document.xml",
        ]
        .concat();
        let entry = [
            &b"PK\x01\x02"[..],
            &[0; 6],
            &[method, 0],
            &[0; 8],
            &len,
            &len,
            &[17, 0],
            &[0; 16],
            b"word/document.xml",
        ]
        .concat();
        let list = entry.repeat(1000);
        let mut all = [&own[..], body, &list, b"PK\x05\x06", &[0; 8]].concat();
        all.extend_from_slice(&(list.len() as u32).to_le_bytes());
        all.extend_from_slice(&((own.len() + body.len()) as u32).to_le_bytes());
        all.extend_from_slice(&[0; 2]);
        let path =
            std::env::temp_dir().join(format!("bit-endless-{method}-{}", std::process::id()));
        std::fs::File::create(&path)
            .unwrap()
            .write_all(&all)
            .unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let read = |cancel: &dyn Fn() -> bool| {
            let mut n = 0;
            let mut count = |piece: &[u8]| {
                n += piece.len();
                Ok(())
            };
            let end = text(
                Format::Zip,
                &file,
                all.len() as u64,
                &mut Scratch::default(),
                cancel,
                &mut count,
            );
            (end, n)
        };
        let (end, n) = read(&|| false);
        // 64 MiB and 64 times its own size, both read and given out, of the
        // 1.2 GB it would come to.
        assert_eq!(end, Err(Stop::Unreadable));
        let whole = method == 0;
        assert!(!whole || (60_000_000..75_000_000).contains(&n), "{n}");
        // Given up at once when the search is.
        let asked = std::cell::Cell::new(0);
        let (end, n) = read(&|| {
            asked.set(asked.get() + 1);
            asked.get() > 20
        });
        assert_eq!(end, Err(Stop::Enough));
        assert!(n < 1_000_000);
        let _ = std::fs::remove_file(&path);
    }
}
