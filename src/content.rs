//! Searching inside files.
use crate::{
    documents::{self, Format, Scratch, Stop, charset},
    eject,
    index::Entry,
    pictures::words::{self, Words},
    store,
};
use memchr::memmem::Finder;
use std::{
    fs::File,
    io::{Read, Seek},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    sync::OnceLock,
};

// Files larger than this are not read for their contents.
const CONTENT_LIMIT: u64 = 64 << 20;

// Pictures, video and sound are most of what fills a disk and hold no text
// but a title, a caption or where they were taken, all near the start. In
// order, to be looked up.
const MEDIA: &[&str] = &[
    "aac", "aiff", "arw", "avi", "avif", "bmp", "cr2", "cr3", "dng", "flac", "gif", "heic", "heif",
    "jpeg", "jpg", "m4a", "m4v", "mkv", "mov", "mp3", "mp4", "mpeg", "mpg", "nef", "ogg", "opus",
    "png", "raw", "tif", "tiff", "wav", "webm", "webp", "wma", "wmv",
];
const MEDIA_START: u64 = 256 << 10;

/// Whether a file with this extension, in lower case, is a picture, video or
/// sound.
pub fn media(extension: &str) -> bool {
    MEDIA.binary_search(&extension).is_ok()
}

// The app's own index and words of pictures, wherever a copy of them lies.
// Every name and every word would be found in them.
fn ours(start: &[u8]) -> bool {
    start.starts_with(words::MAGIC) || start.starts_with(store::MAGIC)
}

/// Text to find inside files.
pub struct Needle {
    // Its ASCII letters lowered, as the file's bytes are, so the exact text
    // typed is always found, and the same as UTF-16 spells it.
    plain: Finder<'static>,
    wide: Finder<'static>,
    // Where it has other letters, folded as names are.
    folded: Option<String>,
    // The same as text from before Unicode has it, if that has its letters.
    old: Option<Finder<'static>>,
    // The same as it is looked for in a document, if that is not the same.
    tidy: Option<Box<Needle>>,
    // Its longest word of plain letters and digits, if that is not all of
    // it. Few web pages have it.
    word: Option<Box<Needle>>,
    // Its longest run of plain text, where it has other letters too. A file
    // has that run as it is, which is much quicker to look for.
    run: Option<Box<Needle>>,
}

impl Needle {
    pub fn new(text: &str) -> Self {
        let mut tidied = text.as_bytes().to_vec();
        let left = tidy(&mut tidied);
        tidied.truncate(left);
        let tidied = String::from_utf8(tidied).unwrap_or_default();
        Self {
            tidy: (tidied != text && !tidied.is_empty()).then(|| Box::new(Self::exact(&tidied))),
            ..Self::exact(text)
        }
    }

    /// Whether every file that holds this one holds `other`, known for sure.
    /// Not for a phrase that grew: in a web page only its longest word says
    /// whether to look closer.
    pub fn narrows(&self, other: &Needle) -> bool {
        let (now, was) = (self.plain.needle(), other.plain.needle());
        now == was
            || now.iter().all(u8::is_ascii_alphanumeric)
                && !was.is_empty()
                && other.plain.find(now).is_some()
    }

    /// Whether it is long enough to tell a file by: three characters, or two
    /// where one is Chinese, Japanese or Korean, which have words that short.
    pub fn tells(&self) -> bool {
        let text = String::from_utf8_lossy(self.plain.needle());
        let text = self.folded.as_deref().unwrap_or(&text);
        let short = |c| {
            matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
                | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
        };
        let long = if text.contains(short) { 2 } else { 3 };
        text.chars()
            .filter(|c| !c.is_whitespace())
            .nth(long - 1)
            .is_some()
    }

    fn exact(text: &str) -> Self {
        let lower = text.to_ascii_lowercase();
        let wide: Vec<u8> = lower.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let folded = (!text.is_ascii()).then(|| crate::index::canonical(text));
        let text = folded.as_deref().unwrap_or(text);
        // The Kelvin sign is a k once folded, and a dotted capital I an i.
        let odd = |c| !text.is_ascii() && matches!(c, 'k' | 'i');
        let longest = |part: &dyn Fn(char) -> bool| {
            text.split(|c| odd(c) || !part(c))
                .max_by_key(|w| w.len())
                .filter(|w| *w != text)
                .map(|w| Box::new(Self::exact(w)))
        };
        let old = folded
            .as_deref()
            .filter(|f| !f.is_ascii())
            .and_then(|f| charset::encode(charset::usual(), f));
        let run = longest(&|c| c.is_ascii()).filter(|r| r.plain.needle().len() > 2);
        let word = longest(&|c| c.is_ascii_alphanumeric());
        Self {
            plain: Finder::new(&lower).into_owned(),
            wide: Finder::new(&wide).into_owned(),
            tidy: None,
            word,
            run,
            old: old.map(|o| Finder::new(&o).into_owned()),
            folded,
        }
    }
}

/// Whether a file is kept only in the cloud, as OneDrive, iCloud Drive and
/// Dropbox do to save room. Reading it would download it.
pub fn online_only(file: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        const SF_DATALESS: u32 = 0x4000_0000;
        std::os::macos::fs::MetadataExt::st_flags(file) & SF_DATALESS != 0
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::*;
        const AWAY: u32 = FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        std::os::windows::fs::MetadataExt::file_attributes(file) & AWAY != 0
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = file;
        false
    }
}

/// Reads files one after another, in memory it keeps between them.
pub struct Reader<'a> {
    buffer: Vec<u8>,
    scratch: Scratch,
    // The words of the last picture.
    picture: Vec<u8>,
    // The extensions named by the search, or none if it is about pictures,
    // video or sound of any.
    named: Option<&'a [String]>,
    /// Whether a file could not be read, or not to its end, so that nothing
    /// is known of it. Stays set until taken.
    pub unsure: bool,
    /// Whether a document was given up before its end for the work it takes.
    /// Stays set until taken.
    pub short: bool,
}

// How much of a file is read at once.
const PIECE: usize = 1 << 16;

impl<'a> Reader<'a> {
    /// Of a picture, video or sound only the start is read, unless `named`
    /// has its extension.
    pub fn new(named: Option<&'a [String]>) -> Self {
        Self {
            buffer: vec![0; PIECE],
            scratch: Scratch::default(),
            picture: vec![],
            named,
            unsure: false,
            short: false,
        }
    }

    /// Whether the words read in the picture at `path` hold `needle`, as a
    /// document's text would. None if it was not read as it is now.
    pub fn shows(
        &mut self,
        words: &Words,
        path: &Path,
        e: &Entry,
        needle: &Needle,
        cancel: &dyn Fn() -> bool,
    ) -> Option<bool> {
        let needle = needle.tidy.as_deref().unwrap_or(needle);
        let (buffer, picture) = (&mut self.buffer, &mut self.picture);
        words.holds(path, e.size(), e.modified(), picture, cancel, |text| {
            let mut search = Search::new(needle, buffer);
            // It ends early only once it is found.
            let _ = search.push(text.as_bytes());
            search.finish()
        })
    }

    /// Whether the file at `path` holds `needle`, with ASCII letters in any case.
    /// Only a regular file is read, never a link, pipe or device: a pipe or
    /// device can block a read for ever, and a link can lead out of the folders
    /// a search may see. In a document its text is looked at, in anything else
    /// the bytes as they are. Read a piece at a time, so a large file costs no
    /// more memory than a small one, and given up as soon as `cancel` says.
    pub fn holds(&mut self, path: &Path, needle: &Needle, cancel: &dyn Fn() -> bool) -> bool {
        // Not on a drive being ejected, which waits for this to end.
        let Some(pass) = eject::pass(path) else {
            self.unsure = true;
            return false;
        };
        let found = self.look(path, needle, &|| cancel() || pass.leaving());
        self.unsure |= !found && pass.leaving();
        found
    }

    fn look(&mut self, path: &Path, needle: &Needle, cancel: &dyn Fn() -> bool) -> bool {
        // Until it has been read.
        let unsure = std::mem::replace(&mut self.unsure, true);
        let Ok(before) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if !before.is_file() || before.len() > CONTENT_LIMIT {
            self.unsure = unsure;
            return false;
        }
        if online_only(&before) {
            return false;
        }
        let mut open = std::fs::OpenOptions::new();
        open.read(true);
        #[cfg(unix)]
        {
            // Not through a link swapped in since, and never waiting on a pipe.
            const NOFOLLOW: i32 = crate::system::NO_FOLLOW;
            const NONBLOCK: i32 = if cfg!(target_os = "macos") {
                0x4
            } else {
                0o4000
            };
            std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, NOFOLLOW | NONBLOCK);
        }
        let Ok(mut file) = open.open(path) else {
            return false;
        };
        // Still the regular file looked at, not something put in its place.
        let Ok(now) = file.metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if now.dev() != before.dev() || now.ino() != before.ino() {
                return false;
            }
        }
        if !now.is_file() || now.len() > CONTENT_LIMIT || online_only(&now) {
            return false;
        }
        self.unsure = unsure;
        let extension = path.extension().and_then(|x| x.to_str());
        let extension = extension.unwrap_or_default().to_ascii_lowercase();
        let format = documents::format(&extension, &file);
        let html = matches!(format, Some(Format::Html));
        if format.is_some() {
            let mut start = [0; 8];
            let n = documents::read_at(&file, 0, &mut start).unwrap_or(0);
            if ours(&start[..n]) || file.rewind().is_err() {
                return false;
            }
        }
        if !html && let Some(format) = format {
            return self.reads(format, &file, now.len(), needle, cancel);
        }
        let len = now.len();
        let most = match self.named {
            Some(all) if len > MEDIA_START && media(&extension) && !all.contains(&extension) => {
                MEDIA_START
            }
            _ => CONTENT_LIMIT,
        };
        if html {
            // In a web page a phrase may be spread over lines, a word be cut
            // by a tag, and é written as &eacute;. All that takes a longer
            // look, but only where the longest word is, or could be.
            let word = needle.word.as_deref().unwrap_or(needle);
            let there = self.has(&file, len, most, word, cancel);
            if there && needle.word.is_none() {
                return true;
            }
            if file.rewind().is_err() {
                return false;
            }
            return if there {
                self.has(&file, len, most, needle, cancel)
                    || self.reads(Format::Html, &file, len, needle, cancel)
            } else {
                self.cut(&file, word.plain.needle(), cancel)
                    && self.reads(Format::Html, &file, len, needle, cancel)
            };
        }
        // What has to be there first, as few files have it.
        if let Some(part) = &needle.run
            && !(self.has(&file, len, most, part, cancel) && file.rewind().is_ok())
        {
            return false;
        }
        self.has(&file, len, most, needle, cancel)
    }

    // Whether a web page may show `word`, in small letters, with tags or signs
    // such as &shy; inside it: the first part of it stands before one of them
    // and the next letter behind. Where many follow each other it may.
    fn cut(&mut self, file: &File, word: &[u8], cancel: &dyn Fn() -> bool) -> bool {
        const NEAR: usize = 512;
        let mut file = file.take(CONTENT_LIMIT);
        let goes_on = |rest: &[u8], next: u8| {
            let mut rest = &rest[..rest.len().min(NEAR)];
            loop {
                let end = match rest {
                    // Cut off here, a comment, or a letter by its number.
                    [] | [b'<', b'!', ..] | [b'&', b'#', ..] => return true,
                    [b'<', ..] => b'>',
                    [b'&', ..] => b';',
                    [letter, ..] => return letter.eq_ignore_ascii_case(&next),
                };
                rest = memchr::memchr(end, rest).map_or(&[], |at| &rest[at + 1..]);
            }
        };
        let mut held = 0;
        while !cancel() {
            let Ok(n) = file.read(&mut self.buffer[held..]) else {
                self.unsure = true;
                return false;
            };
            if n == 0 {
                return false;
            }
            let data = &self.buffer[..held + n];
            for (i, at) in memchr::memchr2_iter(b'<', b'&', data).enumerate() {
                if i % 1024 == 1023 && cancel() {
                    return false;
                }
                if (1..word.len().min(at + 1)).any(|n| {
                    data[at - n..at].eq_ignore_ascii_case(&word[..n])
                        && goes_on(&data[at..], word[n])
                }) {
                    return true;
                }
            }
            let from = data.len() - data.len().min(word.len()).min(PIECE / 2);
            held = data.len() - from;
            self.buffer.copy_within(from..from + held, 0);
        }
        false
    }

    // Whether the first `most` bytes of a file, `len` long, hold `needle`.
    fn has(
        &mut self,
        file: &File,
        len: u64,
        most: u64,
        needle: &Needle,
        cancel: &dyn Fn() -> bool,
    ) -> bool {
        let (mut file, mut at) = (file.take(most), 0);
        let mut search = Search::new(needle, &mut self.buffer);
        search.old = needle.old.is_some().then(Vec::new);
        loop {
            if cancel() {
                return false;
            }
            // At its end already, there is no need to ask the system again.
            // What the system makes up as it is read says it is empty.
            let n = if at == len && len > 0 {
                0
            } else if let Ok(n) = file.read(search.room()) {
                n
            } else {
                self.unsure = true;
                return false;
            };
            if at == 0 && ours(&search.room()[..n]) {
                return false;
            }
            at += n as u64;
            if let Some(found) = search.take(n) {
                return found;
            }
        }
    }

    // Whether the text of a document holds `needle`.
    fn reads(
        &mut self,
        format: Format,
        file: &File,
        len: u64,
        needle: &Needle,
        cancel: &dyn Fn() -> bool,
    ) -> bool {
        let needle = needle.tidy.as_deref().unwrap_or(needle);
        let mut search = Search::new(needle, &mut self.buffer);
        // Text before the damage in a damaged file counts too.
        let scratch = &mut self.scratch;
        let read = || {
            documents::text(format, file, len, scratch, cancel, &mut |text| {
                search.push(text)
            })
        };
        // A document can be anything. Should one ever trip up the reader, it
        // is a file that could not be read, and the search goes on.
        let end = catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(Stop::Unreadable));
        let found = search.finish();
        self.unsure |= !found && matches!(end, Err(Stop::Unreadable | Stop::Spent));
        self.short |= !found && end == Err(Stop::Spent);
        found
    }
}

// Looks for a needle in text that comes a piece at a time: read into `room`
// and taken, or pushed.
struct Search<'a> {
    needle: &'a Needle,
    buffer: &'a mut [u8],
    // How much of the last piece is still at the start of the buffer.
    kept: usize,
    // How far into the file the buffer starts, for UTF-16 alignment.
    offset: u64,
    // Text saved as UTF-16, as Windows often does, starts with its mark.
    wide: Option<bool>,
    // For letters beyond ASCII. See `take_folded`.
    pending: Vec<u8>,
    carry: String,
    // The end of what was read, as it is in the file, while it may be text
    // from before Unicode. See `take_old`.
    old: Option<Vec<u8>>,
    // What was pushed after `kept` and not looked at yet.
    pushed: usize,
    found: bool,
}

impl<'a> Search<'a> {
    fn new(needle: &'a Needle, buffer: &'a mut [u8]) -> Self {
        Self {
            needle,
            buffer,
            kept: 0,
            offset: 0,
            wide: None,
            pending: vec![],
            carry: String::new(),
            old: None,
            pushed: 0,
            found: false,
        }
    }

    // Where the next piece goes.
    fn room(&mut self) -> &mut [u8] {
        &mut self.buffer[self.kept..]
    }

    // A piece of a document's text, UTF-8 cut anywhere.
    fn push(&mut self, mut text: &[u8]) -> Result<(), Stop> {
        self.wide = Some(false);
        while !text.is_empty() {
            let from = self.pushed;
            let room = &mut self.room()[from..];
            let n = room.len().min(text.len());
            room[..n].copy_from_slice(&text[..n]);
            let full = n == room.len();
            self.pushed += n;
            text = &text[n..];
            if full {
                self.look(false)?;
            }
        }
        Ok(())
    }

    // Look at what was pushed.
    fn look(&mut self, last: bool) -> Result<(), Stop> {
        let pushed = std::mem::take(&mut self.pushed);
        let new = &mut self.room()[..pushed];
        // A character cut off at the end waits for the rest of it.
        let cut = (new.len().saturating_sub(2)..new.len())
            .find(|&i| matches!((new[i], new.len() - i), (0xc2, 1) | (0xe2 | 0xef, _)))
            .filter(|_| !last);
        let (new, rest) = new.split_at_mut(cut.unwrap_or(pushed));
        let mut waits = [0; 2];
        waits[..rest.len()].copy_from_slice(rest);
        let left = rest.len();
        let n = tidy(new);
        if n > 0
            && let Some(found) = self.take(n)
        {
            self.found = found;
            return Err(Stop::Enough);
        }
        self.room()[..left].copy_from_slice(&waits[..left]);
        self.pushed = left;
        Ok(())
    }

    // Whether the needle was in what was pushed.
    fn finish(mut self) -> bool {
        if !self.found && self.look(true).is_ok() {
            self.found = self.take(0) == Some(true);
        }
        self.found
    }

    // Look at the `n` bytes read into `room`, none at the end. The answer, if
    // there is one yet.
    fn take(&mut self, n: usize) -> Option<bool> {
        let needle = self.needle;
        if let Some(folded) = &needle.folded {
            return self.take_folded(n, folded);
        }
        let Self {
            buffer,
            kept,
            offset,
            wide,
            ..
        } = self;
        // At the end, the tail kept from the last piece is looked at once
        // more, for a match held back there.
        let last = n == 0;
        if last && *kept == 0 {
            return Some(false);
        }
        let end = *kept + n;
        let wide_text = *wide.get_or_insert_with(|| buffer[..end].starts_with(&[0xff, 0xfe]));
        let want = if wide_text {
            &needle.wide
        } else {
            &needle.plain
        };
        let len = want.needle().len();
        if wide_text {
            // Only code units whose high byte is nothing are ASCII: lower
            // those alone, so other characters are left as they are.
            let first = *kept + ((*offset + *kept as u64) % 2) as usize;
            for unit in buffer[first..end].chunks_exact_mut(2) {
                if unit[1] == 0 {
                    unit[0].make_ascii_lowercase();
                }
            }
        } else {
            buffer[*kept..end].make_ascii_lowercase();
        }
        let mut from = 0;
        while let Some(at) = want.find(&buffer[from..end]) {
            let at = from + at;
            from = at + 1;
            // In UTF-16, a match starts on a code unit.
            if wide_text && !(*offset + at as u64).is_multiple_of(2) {
                continue;
            }
            // A letter a combining accent follows is another letter: e and
            // U+0301 is é, which cafe does not find. Until the next two
            // bytes are read, the match waits in the tail kept below.
            let after = &buffer[at + len..end];
            if after.len() < 2 && !last {
                continue;
            }
            if !accented(needle.plain.needle(), after, wide_text) {
                return Some(true);
            }
        }
        if last {
            return Some(false);
        }
        // A match may straddle two pieces: keep the tail of this one, with
        // a byte or two more for an accent after it, an even number of
        // bytes for UTF-16, already lowered.
        let mut keep = (len + 1).min(end);
        if wide_text && keep % 2 == 1 && keep < end {
            keep += 1;
        }
        buffer.copy_within(end - keep..end, 0);
        *offset += (end - keep) as u64;
        *kept = keep;
        // Room for more than half a character has to be left.
        (keep + 2 >= buffer.len()).then_some(false)
    }

    // Whether the `n` bytes just read, none at the end, have the needle as
    // text from before Unicode writes it, one byte to a letter, as older
    // Windows programs and Excel's plain CSV do.
    fn take_old(&mut self, n: usize) -> bool {
        static SMALL: OnceLock<[u8; 256]> = OnceLock::new();
        let (Some(find), Some(mut text)) = (&self.needle.old, self.old.take()) else {
            return false;
        };
        let new = &self.buffer[..n];
        let first = self.wide.is_none();
        // Around a match, enough to tell a letter from a part of UTF-8.
        let near = find.needle().len() + 6;
        if !(new.is_ascii() && text.is_ascii()) {
            // Such text has no byte of nothing, as most other files do.
            if first && new.starts_with(&[0xff, 0xfe]) || memchr::memchr(0, new).is_some() {
                return false;
            }
            text.extend_from_slice(new);
            let small = SMALL.get_or_init(|| charset::small(charset::usual()));
            let low: Vec<u8> = text.iter().map(|&b| small[usize::from(b)]).collect();
            for at in find.find_iter(&low) {
                let end = at + find.needle().len();
                // It waits in the tail kept below for what comes after it.
                if n > 0 && end + 3 > text.len() {
                    break;
                }
                if (at..end).any(|i| !text[i].is_ascii() && !in_utf8(&text, i)) {
                    return true;
                }
            }
        } else {
            text.extend_from_slice(&new[n.saturating_sub(near)..]);
        }
        text.drain(..text.len().saturating_sub(near));
        self.old = Some(text);
        false
    }

    // The same for text with letters beyond ASCII: each piece of the file is
    // decoded, as UTF-16 where it starts with that mark and as UTF-8 otherwise,
    // and folded in case and composed, so é finds É, and finds é written as e
    // and a combining accent. Slower, so used only for such text.
    fn take_folded(&mut self, n: usize, folded: &str) -> Option<bool> {
        if self.take_old(n) {
            return Some(true);
        }
        let Self {
            buffer,
            wide,
            // Bytes of a character cut off at the end of the last piece.
            pending,
            // The last few characters of text already searched: a match may
            // straddle two pieces.
            carry,
            ..
        } = self;
        if n == 0 {
            // What was held back from the last piece is searched alone.
            return Some(crate::index::canonical(carry).contains(folded));
        }
        // A folded character comes from at most a letter and a few accents,
        // so a match spans no more than four times its own characters.
        let keep = folded.chars().count() * 4;
        // Letters beyond ASCII come from nothing but such letters, so where a
        // file has none, as most have, there is nothing to decode or fold.
        let rare = !folded.is_ascii();
        pending.extend_from_slice(&buffer[..n]);
        let wide_text = *wide.get_or_insert_with(|| pending.starts_with(&[0xff, 0xfe]));
        if rare && !wide_text && carry.is_ascii() && pending.is_ascii() {
            carry.push_str(std::str::from_utf8(pending).unwrap_or_default());
            carry.drain(..carry.len().saturating_sub(keep));
            pending.clear();
            return None;
        }
        let mut text = std::mem::take(carry);
        if wide_text {
            let mut whole = pending.len() / 2 * 2;
            // The first half of a pair waits for the second.
            if whole >= 2
                && (0xd800..0xdc00).contains(&u16::from_le_bytes([
                    pending[whole - 2],
                    pending[whole - 1],
                ]))
            {
                whole -= 2;
            }
            let units = pending[..whole]
                .chunks_exact(2)
                .map(|u| u16::from_le_bytes([u[0], u[1]]));
            text.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')));
            pending.drain(..whole);
        } else {
            // Up to the last whole character, which may be cut off however
            // the bytes before it read. What is not UTF-8 at all, as in a
            // binary file, is passed over.
            let len = pending.len();
            let lead = (len.saturating_sub(3)..len)
                .rev()
                .find(|&i| pending[i] & 0xc0 != 0x80);
            let whole = match lead.map(|i| (i, pending[i])) {
                Some((i, 0xc0..=0xdf)) if len - i < 2 => i,
                Some((i, 0xe0..=0xef)) if len - i < 3 => i,
                Some((i, 0xf0..=0xf7)) if len - i < 4 => i,
                _ => len,
            };
            text.push_str(&String::from_utf8_lossy(&pending[..whole]));
            pending.drain(..whole);
        }
        // The last letter and any combining accents after it wait for the
        // next piece: an accent there may join it, and e and U+0301 is é,
        // which cafe does not find. No real letter has so many accents that
        // more of them have to wait.
        const ACCENTS: usize = 64;
        let mut held = text.len();
        for (i, c) in text.char_indices().rev().take(ACCENTS) {
            held = i;
            if !crate::index::joins(c) {
                break;
            }
        }
        let found = if rare {
            beyond(&text[..held], keep).any(|t| crate::index::canonical(t).contains(folded))
        } else {
            crate::index::canonical(&text[..held]).contains(folded)
        };
        if found {
            return Some(true);
        }
        let tail = text[..held].char_indices().rev().take(keep).last();
        *carry = text.split_off(tail.map_or(held, |(i, _)| i));
        None
    }
}

// Whether the byte at `at` is part of a character as UTF-8 writes it.
fn in_utf8(text: &[u8], at: usize) -> bool {
    (at.saturating_sub(3)..=at).any(|from| {
        let len = match text[from] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return false,
        };
        let whole = text.get(from..from + len);
        from + len > at && whole.is_some_and(|c| std::str::from_utf8(c).is_ok())
    })
}

// Text as it is looked for in documents: spaces that do not break, curly
// quotes and joined letters, which programs put in for what was typed, are
// what was typed, and marks that show nothing are gone. Returns how much is
// left of it, at the start.
fn tidy(text: &mut [u8]) -> usize {
    const PLAIN: &[(&str, &str)] = &[
        ("\u{a0}", " "),
        ("\u{202f}", " "),
        ("\u{ad}", ""),
        ("\u{200b}", ""),
        ("\u{2011}", "-"),
        ("\u{2018}", "'"),
        ("\u{2019}", "'"),
        ("\u{201c}", "\""),
        ("\u{201d}", "\""),
        ("\u{fb00}", "ff"),
        ("\u{fb01}", "fi"),
        ("\u{fb02}", "fl"),
        ("\u{fb03}", "ffi"),
        ("\u{fb04}", "ffl"),
    ];
    let (mut from, mut to) = (0, 0);
    loop {
        let next = memchr::memchr3(0xc2, 0xe2, 0xef, &text[from..]);
        let n = next.unwrap_or(text.len() - from);
        if from != to {
            text.copy_within(from..from + n, to);
        }
        (from, to) = (from + n, to + n);
        if next.is_none() {
            return to;
        }
        // Never longer than what it stands for, so there is room.
        let found = PLAIN
            .iter()
            .find(|(odd, _)| text[from..].starts_with(odd.as_bytes()));
        if let Some((odd, plain)) = found {
            text[to..to + plain.len()].copy_from_slice(plain.as_bytes());
            from += odd.len();
            to += plain.len();
        } else {
            text[to] = text[from];
            from += 1;
            to += 1;
        }
    }
}

// Whether `after`, the bytes after a match of the ASCII `needle`, starts
// with a combining accent that makes one letter with the needle's last.
fn accented(needle: &[u8], after: &[u8], wide: bool) -> bool {
    let (Some(&letter), [a, b, ..]) = (needle.last(), after) else {
        return false;
    };
    let code = if wide {
        u32::from(u16::from_le_bytes([*a, *b]))
    } else if matches!(a, 0xcc | 0xcd) && b & 0xc0 == 0x80 {
        u32::from(a & 0x1f) << 6 | u32::from(b & 0x3f)
    } else {
        return false;
    };
    char::from_u32(code)
        .filter(|c| ('\u{300}'..='\u{36f}').contains(c))
        .is_some_and(|mark| crate::index::compose(char::from(letter), mark).is_some())
}

// The parts of `text` within `reach` bytes of a character beyond ASCII.
// Parts that would touch are one.
fn beyond(text: &str, reach: usize) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        let first = at + bytes[at..].iter().position(|b| !b.is_ascii())?;
        let from = first.saturating_sub(reach).max(at);
        let mut last = first;
        // Between two of them lies ASCII alone, so every cut is between
        // characters.
        while let Some(next) = bytes[last + 1..]
            .iter()
            .take(reach * 2)
            .position(|b| !b.is_ascii())
        {
            last += 1 + next;
        }
        at = (last + 1 + reach).min(bytes.len());
        Some(&text[from..at])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // A file is given up on where it lacks the plain letters of what is
    // looked for, so no other letter may stand for those.
    #[test]
    fn plain_letters_come_from_plain_letters_alone() {
        for c in ('\u{80}'..=char::MAX).filter(|c| !matches!(c, '\u{130}' | '\u{212a}')) {
            let folded = crate::index::canonical(&c.to_string());
            assert!(!folded.chars().any(|f| f.is_ascii()), "{c:?} {folded:?}");
        }
        let run = |text: &str| Needle::new(text).run.map(|r| r.plain.needle().to_vec());
        assert_eq!(run("Cafe\u{301} Kilo Ma\u{df}").unwrap(), b"lo ma");
        assert_eq!(run("\u{e9}t\u{e9}"), None);
        assert_eq!(run("budget"), None);
    }

    #[test]
    fn a_drive_being_ejected_is_not_read() {
        use eject::{Hold, MADE, News, tell};
        let drive = format!("{MADE}content-{}", std::process::id());
        let drive = std::env::temp_dir().join(drive);
        std::fs::create_dir_all(&drive).unwrap();
        let path = drive.join("a.txt");
        std::fs::write(&path, "a needle").unwrap();
        let mut hold = Hold::on(&drive).unwrap();
        let mut reader = Reader::new(None);
        let needle = Needle::new("needle");
        assert!(reader.holds(&path, &needle, &|| false) && !reader.unsure);
        // Whoever ejects it is not kept waiting, and it is not said that the
        // file lacks the text.
        hold.close();
        let took = tell(&drive, News::Removal);
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
        assert!(!reader.holds(&path, &needle, &|| false) && reader.unsure);
        tell(&drive, News::Refused);
        reader.unsure = false;
        assert!(reader.holds(&path, &needle, &|| false) && !reader.unsure);
        std::fs::remove_dir_all(&drive).unwrap();
    }

    // Written as the page this computer uses has it, whichever that is.
    #[test]
    fn text_in_the_usual_page_is_found() {
        let path = std::env::temp_dir().join(format!("bit-page-{}.txt", std::process::id()));
        for byte in [0xc4, 0xd6, 0xe4, 0xe9, 0xf6] {
            std::fs::write(&path, [b'q', byte, b'z']).unwrap();
            let letter = charset::letter(charset::usual(), byte);
            let mut reader = Reader::new(None);
            let mut has = |text: String| reader.holds(&path, &Needle::new(&text), &|| false);
            assert!(has(format!("q{letter}z")), "{letter}");
            assert!(has(format!("Q{}", letter.to_lowercase())), "{letter}");
            assert!(!has(format!("z{letter}")), "{letter}");
        }
        let _ = std::fs::remove_file(&path);
    }

    // The next file is read as if nothing had been.
    #[test]
    fn a_document_that_trips_the_reader_is_only_not_read() {
        let path = std::env::temp_dir().join(format!("bit-trip-{}.rtf", std::process::id()));
        std::fs::write(&path, "{\\rtf1 a needle}").unwrap();
        let needle = Needle::new("needle");
        let mut reader = Reader::new(None);
        assert!(!reader.holds(&path, &needle, &|| panic!("made to")));
        assert!(std::mem::take(&mut reader.unsure));
        assert!(reader.holds(&path, &needle, &|| false) && !reader.unsure);
        let _ = std::fs::remove_file(&path);
    }

    // Accents without end are no letter to wait for.
    #[test]
    fn little_is_carried_from_piece_to_piece() {
        let (needle, mut buffer) = (Needle::new("q\u{e9}"), vec![0; PIECE]);
        let mut search = Search::new(&needle, &mut buffer);
        for _ in 0..40 {
            search.push("\u{301}".repeat(PIECE / 2).as_bytes()).unwrap();
            assert!(search.carry.len() < 1024, "{}", search.carry.len());
        }
        // A word over the end of a piece, with a few accents too many there.
        let filled = "x".repeat(PIECE - search.kept - search.pushed - 24);
        let _ = search.push(filled.as_bytes());
        let _ = search.push("qe\u{301}".as_bytes());
        let _ = search.push("\u{302}".repeat(20).as_bytes());
        assert!(search.finish());
    }

    // However much markup is in the middle of it.
    #[test]
    fn a_word_cut_by_much_markup_is_found() {
        let path = std::env::temp_dir().join(format!("bit-cut-{}.html", std::process::id()));
        for inside in [
            "&shy;".repeat(300),
            format!("<b title='{}'>", "x".repeat(900)),
            "<i></i>".repeat(200),
        ] {
            std::fs::write(&path, format!("<p>nee{inside}dle")).unwrap();
            let mut reader = Reader::new(None);
            assert!(reader.holds(&path, &Needle::new("needle"), &|| false));
            assert!(!reader.holds(&path, &Needle::new("needles"), &|| false));
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn only_what_is_sure_to_be_in_fewer_files_narrows() {
        let narrows = |now: &str, was: &str| Needle::new(now).narrows(&Needle::new(was));
        assert!(narrows("Budget", "budget") && narrows("budgets", "BUDGET"));
        assert!(narrows("x \u{e9}", "x \u{e9}") && narrows("a b", "a b"));
        assert!(!narrows("budge", "budget") && !narrows("budget 20", "budget"));
        assert!(!narrows("caf\u{e9}", "caf"));
        assert!(MEDIA.is_sorted() && media("jpg") && !media("svg") && !media("ts"));
    }
}
