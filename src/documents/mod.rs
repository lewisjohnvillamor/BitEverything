//! Text out of documents, a piece at a time, so a search inside files finds
//! words in them without holding a document in memory or writing anything.
pub(crate) mod charset;
mod flow;
mod inflate;
mod iwork;
mod mail;
mod ole;
mod pdf;
mod rtf;
mod window;
mod xml;
mod zip;

use std::{
    cell::Cell,
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    panic::{AssertUnwindSafe, catch_unwind},
    time::{Duration, Instant},
};

/// Why reading ends before the end of a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Nothing more is wanted: found, or the search was given up.
    Enough,
    /// Damaged, locked with a password, or too much to be a real document.
    Unreadable,
    /// More work than any real document takes. Unlike damage in one part,
    /// this ends all of it.
    Spent,
}

/// Takes the text of a document as it is read: UTF-8, cut anywhere, even
/// inside a character. A line break goes between paragraphs, cells, lines and
/// slides, so that nothing is found across them. What a reader sees as
/// running text has none.
pub type Out<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), Stop>;

pub enum Format {
    /// Word, Excel, PowerPoint, OpenDocument, EPUB and iWork: a zip.
    Zip,
    Pdf,
    Rtf,
    /// Word, Excel and PowerPoint before 2007.
    Ole,
    Mail,
    /// Searched as the bytes it is, and then as what it shows.
    Html,
}

/// Whether files with this extension, in lower case, are looked at as
/// documents, which takes work and not only reading.
#[rustfmt::skip]
pub fn known(extension: &str) -> bool {
    // Asked of every file, so not a list to go through.
    matches!(
        extension,
        "docx" | "docm" | "dotx" | "dotm" | "xlsx" | "xlsm" | "xltx" | "xltm" | "pptx" | "pptm"
            | "potx" | "potm" | "ppsx" | "ppsm" | "odt" | "ott" | "ods" | "ots" | "odp" | "otp"
            | "odg" | "epub" | "pdf" | "rtf" | "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps"
            | "pot" | "msg" | "eml" | "emlx" | "mht" | "mhtml" | "pages" | "numbers" | "key"
    )
}

/// The format of `file`. Its extension, in lower case, says
/// whether to look, and its first bytes which it is: a .doc is often RTF.
/// Anything else is read as plain bytes.
pub fn format(extension: &str, mut file: &File) -> Option<Format> {
    if matches!(extension, "html" | "htm" | "xhtml") {
        return Some(Format::Html);
    }
    if !known(extension) {
        return None;
    }
    let mut start = [0; 1024];
    let n = read_at(file, 0, &mut start).ok()?;
    file.rewind().ok()?;
    let start = &start[..n];
    if start.starts_with(b"PK\x03\x04") {
        Some(Format::Zip)
    } else if start.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        Some(Format::Ole)
    } else if start.starts_with(b"{\\rtf") {
        Some(Format::Rtf)
    } else if memchr::memmem::find(start, b"%PDF-").is_some() {
        Some(Format::Pdf)
    } else if matches!(extension, "eml" | "emlx" | "mht" | "mhtml")
        || memchr::memmem::find(start, b"\nMIME-Version: 1").is_some()
    {
        // What some programs save as .doc is a web page packed as mail, or
        // as it is.
        Some(Format::Mail)
    } else if start.trim_ascii_start().starts_with(b"<") {
        Some(Format::Html)
    } else {
        None
    }
}

/// Give the text of `file`, `len` bytes long, to `out`, until it has enough
/// or `cancel` says to stop.
pub fn text(
    format: Format,
    file: &File,
    len: u64,
    scratch: &mut Scratch,
    cancel: &dyn Fn() -> bool,
    out: Out,
) -> Result<(), Stop> {
    let source = Source::new(file, len, cancel);
    match format {
        Format::Zip => zip::text(&source, scratch, out),
        Format::Pdf => pdf::text(&source, scratch, out),
        Format::Rtf => rtf::text(&source, out),
        Format::Ole => ole::text(&source, scratch, out),
        Format::Mail => mail::text(&source, false, out),
        Format::Html => xml::html(&source, out),
    }
}

/// How a document begins.
#[derive(Debug, PartialEq, Eq)]
pub enum Beginning {
    /// Up to so many bytes of its text, and whether that is not all of it.
    Text(String, bool),
    /// It was read and there is none, as in one that was scanned.
    Empty,
    /// Damaged, locked with a password, too much work, or given up.
    Unreadable,
}

/// Opens a regular file to look at it, never a link, pipe or device, and tells
/// what it is now.
pub fn open(path: &std::path::Path) -> Option<(File, std::fs::Metadata)> {
    let file = crate::system::open_plain(path).ok()?;
    let now = file.metadata().ok().filter(|m| m.is_file())?;
    Some((file, now))
}

/// The first `most` bytes of the text in `file`, if it is a document, to be
/// looked at. Blank lines and spaces are kept to one. Given up when `cancel`
/// says.
pub fn beginning(
    extension: &str,
    file: &File,
    most: usize,
    cancel: &dyn Fn() -> bool,
) -> Option<Beginning> {
    // A web page is as readable as the text it is.
    if !known(extension) {
        return None;
    }
    // What is read of these has more in it than text. A search does not mind,
    // but nobody could read it.
    if matches!(extension, "pages" | "numbers" | "key") {
        return None;
    }
    let format = format(extension, file)?;
    let len = file.metadata().map_or(0, |m| m.len());
    let mut held = Tidy::default();
    let read = || {
        let out: Out = &mut |piece| {
            held.push(piece);
            // One more tells that there is more.
            if held.out.len() > most + 4 {
                Err(Stop::Enough)
            } else {
                Ok(())
            }
        };
        match format {
            Format::Mail => mail::text(&Source::new(file, len, cancel), true, out),
            _ => text(format, file, len, &mut Scratch::default(), cancel, out),
        }
    };
    // A document can be anything. Should one ever trip up the reader, it is a
    // file that could not be read.
    let end = catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(Stop::Unreadable));
    let more = held.out.len() > most || end.is_err();
    held.out.truncate(most);
    let text = String::from_utf8_lossy(whole(&held.out));
    let text = text.trim_end();
    Some(match end {
        _ if !text.is_empty() => Beginning::Text(text.to_owned(), more),
        Ok(()) => Beginning::Empty,
        Err(_) => Beginning::Unreadable,
    })
}

/// Text without a letter cut off at its end.
pub fn whole(text: &[u8]) -> &[u8] {
    match std::str::from_utf8(text) {
        Err(e) if e.error_len().is_none() => &text[..e.valid_up_to()],
        _ => text,
    }
}

/// Text with at most one blank line and one space in a row.
#[derive(Default)]
struct Tidy {
    out: Vec<u8>,
}

impl Tidy {
    fn push(&mut self, piece: &[u8]) {
        for &byte in piece {
            let kept = match byte {
                b'\n' => {
                    while self.out.last() == Some(&b' ') {
                        self.out.pop();
                    }
                    !self.out.is_empty() && !self.out.ends_with(b"\n\n")
                }
                b' ' | b'\t' => {
                    if !matches!(self.out.last(), None | Some(b' ' | b'\n')) {
                        self.out.push(b' ');
                    }
                    false
                }
                0..0x20 | 0x7f => false,
                _ => true,
            };
            if kept {
                self.out.push(byte);
            }
        }
    }
}

/// Memory a thread keeps from one document to the next. Nothing is taken
/// until the first document that needs it.
#[derive(Default)]
pub struct Scratch {
    inflate: inflate::Inflate,
    // A part of the file, for finding the way in it.
    piece: Vec<u8>,
}

/// The document being read.
pub struct Source<'a> {
    file: &'a File,
    len: u64,
    cancel: &'a dyn Fn() -> bool,
    spent: Cell<u64>,
    begun: Instant,
    // How long the disk took of that.
    waited: Cell<Duration>,
}

// Longest work on one document, for one made to be slow in a way that
// `spend` does not see, and how much longer for each MiB of it. The largest
// real ones take a few seconds, and many times that on a slow computer or
// beside other work.
const LONGEST: Duration = Duration::from_secs(10);
const LONGER: Duration = Duration::from_secs(1);

impl<'a> Source<'a> {
    fn new(file: &'a File, len: u64, cancel: &'a dyn Fn() -> bool) -> Self {
        Self {
            file,
            len,
            cancel,
            spent: Cell::new(0),
            begun: Instant::now(),
            waited: Cell::default(),
        }
    }

    /// Read at `at` until `into` is full or the file ends.
    fn read(&self, at: u64, into: &mut [u8]) -> Result<usize, Stop> {
        // What is read is work too, even where nothing comes of it.
        self.spend(256 + into.len() / 16)?;
        let begun = Instant::now();
        let n = read_at(self.file, at, into).map_err(|_| Stop::Unreadable);
        self.waited.set(self.waited.get() + begun.elapsed());
        n
    }

    /// The same for compressed data, which counts in full: it may unfold to
    /// nothing.
    fn read_packed(&self, at: u64, into: &mut [u8]) -> Result<usize, Stop> {
        let n = self.read(at, into)?;
        self.spend(n)?;
        Ok(n)
    }

    /// Count `n` bytes taken out of compressed data, or as much other work. A
    /// small file made to unfold into a huge one is given up long before its
    /// end: real documents rarely grow twentyfold, and one of 64 MiB is still
    /// done in seconds.
    fn spend(&self, n: usize) -> Result<(), Stop> {
        if (self.cancel)() {
            return Err(Stop::Enough);
        }
        self.spent.set(self.spent.get() + n as u64);
        let longest = LONGEST + LONGER * (self.len >> 20) as u32;
        if self.spent.get() > ((64 << 20) + self.len * 64).min(1 << 30)
            || self.begun.elapsed().saturating_sub(self.waited.get()) > longest
        {
            return Err(Stop::Spent);
        }
        Ok(())
    }

    /// The bytes as they are.
    fn plain(&self, piece: &mut Vec<u8>, out: Out) -> Result<(), Stop> {
        piece.resize(1 << 14, 0);
        let mut at = 0;
        loop {
            match self.read(at, piece)? {
                0 => return Ok(()),
                n => {
                    out(&piece[..n])?;
                    at += n as u64;
                }
            }
        }
    }
}

/// Read at `at` until `into` is full or the file ends.
pub fn read_at(mut file: &File, at: u64, into: &mut [u8]) -> std::io::Result<usize> {
    file.seek(SeekFrom::Start(at))?;
    let mut n = 0;
    while n < into.len() {
        match file.read(&mut into[n..]) {
            Ok(0) => break,
            Ok(more) => n += more,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_without_end_is_given_up() {
        let path = std::env::temp_dir().join(format!("bit-work-{}", std::process::id()));
        std::fs::write(&path, [0; 100]).unwrap();
        let file = File::open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // Reading counts, whatever comes of it.
        let mut source = Source::new(&file, 100, &|| false);
        let read = |source: &Source| source.read_packed(0, &mut [0; 100]);
        let times = (0..1 << 20).take_while(|_| read(&source).is_ok()).count();
        assert!((180_000..190_000).contains(&times), "{times}");
        assert_eq!(read(&source), Err(Stop::Spent));
        // And so does time, but not that spent waiting for the disk.
        source.spent.set(0);
        source.waited.set(Duration::ZERO);
        source.begun = Instant::now().checked_sub(LONGEST).unwrap();
        assert_eq!(source.spend(0), Err(Stop::Spent));
        source.waited.set(LONGEST);
        assert_eq!(source.spend(0), Ok(()));
        // A large one may take longer.
        source.waited.set(Duration::ZERO);
        source.len = 50 << 20;
        assert_eq!(source.spend(0), Ok(()));
        source.begun -= LONGER * 50;
        assert_eq!(source.spend(0), Err(Stop::Spent));
    }

    #[test]
    fn a_document_begins_with_its_text() {
        let path = std::env::temp_dir().join(format!("bit-begins-{}", std::process::id()));
        let begins = |extension: &str, data: &str, most| {
            std::fs::write(&path, data).unwrap();
            let file = File::open(&path).unwrap();
            beginning(extension, &file, most, &|| false)
        };
        let text = |text: &str, more| Some(Beginning::Text(text.into(), more));
        let rtf =
            "{\\rtf1 Dear   Ana,\\par\\par\\par\\par your \\u233?t\\u233? is \\tab here\\par}";
        let whole = "Dear Ana,\nyour été is\nhere";
        assert_eq!(begins("rtf", rtf, 1000), text(whole, false));
        // Cut inside a letter.
        assert_eq!(begins("doc", rtf, 16), text("Dear Ana,\nyour", true));
        assert_eq!(begins("rtf", "{\\rtf1 }", 9), Some(Beginning::Empty));
        let broken = begins("docx", "PK\u{3}\u{4} and nothing else", 9);
        assert_eq!(broken, Some(Beginning::Unreadable));
        // Given up, as when its drive is ejected, which says nothing of the
        // text in it.
        std::fs::write(&path, rtf).unwrap();
        let given_up = beginning("rtf", &File::open(&path).unwrap(), 9, &|| true);
        assert_eq!(given_up, Some(Beginning::Unreadable));
        // What is no document is shown as the text it is.
        assert_eq!(begins("html", "<p>a", 9), None);
        assert_eq!(begins("key", "-----BEGIN", 9), None);
        // Nor what would be signs between the words.
        assert_eq!(begins("pages", "PK\u{3}\u{4} and more", 9), None);
        // Of a mail what matters, by name, and not how it came here.
        let mail = "Received: by 2002:a05 with SMTP\nDKIM-Signature: v=1;\n b=Ab9\n\
            from: =?utf-8?Q?J=C3=BCrgen?= <j@x.org>\nTo: ana@x.org\nSubject: Tax\n\
            MIME-Version: 1.0\nContent-Type: text/plain\n\nHello";
        let shown = "From: J\u{fc}rgen <j@x.org>\nTo: ana@x.org\nSubject: Tax\nHello";
        assert_eq!(begins("eml", mail, 1000), text(shown, false));
        std::fs::remove_file(&path).unwrap();
    }

    /// How reading `data` ends, and the text in it.
    pub fn read(format: Format, data: &[u8]) -> (Result<(), Stop>, String) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("bit-read-{}-{id}", std::process::id()));
        std::fs::write(&path, data).unwrap();
        let file = File::open(&path).unwrap();
        let mut all = vec![];
        let end = text(
            format,
            &file,
            data.len() as u64,
            &mut Scratch::default(),
            &|| false,
            &mut |piece| {
                all.extend_from_slice(piece);
                Ok(())
            },
        );
        let _ = std::fs::remove_file(&path);
        (end, String::from_utf8_lossy(&all).into_owned())
    }
}
