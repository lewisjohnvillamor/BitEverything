//! Reads the words in a picture with what the system has built in: the text
//! recognition of Windows and macOS, and on Linux the `tesseract` command
//! where it is installed. Nothing leaves the computer and nothing is kept.
//!
//! A `Reader` takes one picture at a time. Pictures are not trusted: the
//! header is read here first, and one that is damaged, too big or of a kind
//! not known is never handed on.
mod header;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

#[cfg(all(windows, feature = "desktop"))]
pub(crate) use header::way;
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub(crate) use system::bounds;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use system::{Object, This, memory};

use std::{
    fs::File,
    io::Cursor,
    path::Path,
    time::{Duration, Instant},
};

/// Endings of names worth trying, in lower case. What a file is, its first
/// bytes tell.
pub const ENDINGS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "webp", "tif", "tiff", "heic", "heif",
    "avif",
];

// The largest file and picture read. A phone's 48 megapixels fit, and a
// picture unpacked in full takes four bytes a pixel.
pub const MOST_BYTES: u64 = 40 << 20;
const MOST_PIXELS: u64 = 50_000_000;
// Larger ones are made smaller for the engine, to about what a phone or a
// scan of a page at 300 dots an inch has.
#[cfg(any(windows, target_os = "macos", test))]
const ENGINE_PIXELS: u64 = 12_000_000;
// A side shorter than this holds no words, only an icon or a line.
const LEAST_SIDE: u32 = 16;
// The longest one picture may take.
pub(crate) const LONGEST: Duration = Duration::from_secs(30);
// The most text kept from one picture.
pub(crate) const MOST_TEXT: usize = 64 << 10;

/// Why a picture gave no text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// This picture cannot be read, now or later.
    Picture(&'static str),
    /// It took too long.
    Late,
    /// The caller asked to stop.
    Stopped,
    /// What was reading it ended all by itself, ran out of memory, or answered
    /// nonsense.
    Crashed,
    /// The computer has no language to read pictures in.
    NoLanguage,
    /// Text recognition is missing or not working on this computer, so no
    /// picture can be read for now.
    Engine(&'static str),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Picture(why) | Self::Engine(why) => why,
            Self::Late => "Reading the picture took too long.",
            Self::Stopped => "Stopped.",
            Self::Crashed => "The text recognition ended without an answer.",
            Self::NoLanguage => "No language is installed that pictures can be read in.",
        })
    }
}

/// The system's text recognition, made ready once for many pictures. Stays
/// on the thread that made it, which it may keep waiting for seconds.
pub struct Reader(system::Reader);

impl Reader {
    /// Finds the system's text recognition, or says why there is none.
    pub fn new() -> Result<Self, Refused> {
        system::Reader::new().map(Self)
    }

    /// The languages the system can read.
    pub fn languages(&self) -> Vec<String> {
        self.0.languages()
    }

    /// The text in the picture at `path`, a line at a time, empty when it has
    /// none. Only a regular file is read, never a link, and none that would
    /// first be downloaded. Given up soon after `stop` says.
    pub fn read(
        &mut self,
        path: &Path,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        self.read_bytes(bytes(open(path)?)?, stop)
    }

    /// The same for a picture already in memory.
    pub fn read_bytes(
        &mut self,
        bytes: Vec<u8>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<String, Refused> {
        let Some(picture) = look(&bytes)? else {
            return Ok(String::new());
        };
        let until = Until {
            end: Instant::now() + LONGEST,
            stop,
        };
        until.check()?;
        self.0.read(bytes, picture, &until).map(|text| tidy(&text))
    }
}

/// What the header says of a picture, or nothing where it is too small to hold
/// words. Refuses what no engine is to be given.
fn look(bytes: &[u8]) -> Result<Option<header::Picture>, Refused> {
    let picture = header::read(&mut Cursor::new(bytes))?;
    Ok((picture.width.min(picture.height) >= LEAST_SIDE).then_some(picture))
}

/// Whether the picture could hold words, from its header alone.
pub(crate) fn worth_reading(bytes: &[u8]) -> Result<bool, Refused> {
    look(bytes).map(|p| p.is_some())
}

/// When to give a picture up.
struct Until<'a> {
    end: Instant,
    stop: &'a (dyn Fn() -> bool + Sync),
}

impl Until<'_> {
    // How often a wait looks up to ask whether to go on.
    const STEP: Duration = Duration::from_millis(50);

    fn check(&self) -> Result<(), Refused> {
        if (self.stop)() {
            Err(Refused::Stopped)
        } else if Instant::now() >= self.end {
            Err(Refused::Late)
        } else {
            Ok(())
        }
    }
}

const UNREADABLE: Refused = Refused::Picture("The file could not be opened.");

/// Opens a regular file, never a link, and none that is only online.
pub(crate) fn open(path: &Path) -> Result<File, Refused> {
    let before = std::fs::symlink_metadata(path).map_err(|_| UNREADABLE)?;
    if !before.is_file() {
        return Err(Refused::Picture("Not a file."));
    }
    if crate::content::online_only(&before) {
        return Err(Refused::Picture("The file is not on this computer."));
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        // Not through a link swapped in since, and never waiting on a pipe.
        const NONBLOCK: i32 = if cfg!(target_os = "macos") {
            0x4
        } else {
            0o4000
        };
        let flags = crate::system::NO_FOLLOW | NONBLOCK;
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, flags);
    }
    let file = open.open(path).map_err(|_| UNREADABLE)?;
    let now = file.metadata().map_err(|_| UNREADABLE)?;
    if !now.is_file() {
        return Err(Refused::Picture("Not a file."));
    }
    if crate::content::online_only(&now) {
        return Err(Refused::Picture("The file is not on this computer."));
    }
    if now.len() > MOST_BYTES {
        return Err(Refused::Picture("The file is too large."));
    }
    Ok(file)
}

/// The whole file, which may have grown since it was measured.
fn bytes(file: File) -> Result<Vec<u8>, Refused> {
    use std::io::Read;
    let mut held = vec![];
    file.take(MOST_BYTES + 1)
        .read_to_end(&mut held)
        .map_err(|_| UNREADABLE)?;
    if held.len() as u64 > MOST_BYTES {
        return Err(Refused::Picture("The file is too large."));
    }
    Ok(held)
}

/// The size to give the engine: the same shape, with no side over `side` and
/// no more pixels than it needs.
#[cfg(any(windows, target_os = "macos", test))]
fn fit(width: u32, height: u32, side: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (f64::from(side) / w.max(h))
        .min((ENGINE_PIXELS as f64 / (w * h)).sqrt())
        .min(1.);
    let size = |of: f64| ((of * scale) as u32).max(1);
    (size(w), size(h))
}

/// Which of the languages `there` to look for, as places in that list: those
/// the person has `preferred`, in their order, and English after them. Theirs
/// name a country too, such as en-PH, that the list may only have another for.
#[cfg(any(target_os = "macos", test))]
fn choose(preferred: &[String], there: &[&str]) -> Vec<usize> {
    let mut chosen = vec![];
    for own in preferred.iter().map(String::as_str).chain(["en-US"]) {
        let first = |l: &str| l.split('-').next().map(str::to_owned);
        let found = there
            .iter()
            .position(|l| {
                own.strip_prefix(l)
                    .is_some_and(|r| r.is_empty() || r.starts_with('-'))
            })
            // The two ways to write Chinese are languages of their own.
            .or_else(|| {
                let same = |l: &&str| first(l) == first(own) && !own.starts_with("zh");
                there.iter().position(same)
            });
        if let Some(i) = found
            && !chosen.contains(&i)
        {
            chosen.push(i);
        }
    }
    chosen
}

/// Text as it is kept: no blank lines, runs of spaces or control characters.
/// The engines set Chinese and Japanese characters apart with spaces, which
/// nobody types in a search, so those go too.
pub(crate) fn tidy(text: &str) -> String {
    // Hangul is left out, as Korean has spaces of its own.
    fn joined(c: char) -> bool {
        matches!(c, '\u{3001}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
    }
    let mut out = String::new();
    for line in text.lines() {
        let start = out.len();
        let words = line.split(|c: char| c.is_whitespace() || c.is_control());
        for word in words.filter(|w| !w.is_empty()) {
            // Room for the word, a space and the end of the line.
            if out.len() + word.len() + 2 > MOST_TEXT {
                out.truncate(out.trim_end().len());
                return out;
            }
            if out.len() > start
                && !(out.chars().next_back().is_some_and(joined) && word.starts_with(joined))
            {
                out.push(' ');
            }
            out.push_str(word);
        }
        if out.len() > start {
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_fitted_to_the_engine() {
        assert_eq!(fit(800, 600, 2600), (800, 600));
        assert_eq!(fit(5200, 2600, 2600), (2600, 1300));
        let (w, h) = fit(8064, 6048, 10000);
        assert!(
            u64::from(w) * u64::from(h) <= ENGINE_PIXELS && w > 3990,
            "{w} {h}"
        );
        assert_eq!(fit(1, 50_000_000, 2600), (1, 2600));
    }

    #[test]
    fn languages_are_chosen_from_those_there() {
        let there = ["en-US", "fr-FR", "zh-Hans", "zh-Hant", "pt-BR"];
        let choose = |own: &[&str]| {
            let own: Vec<_> = own.iter().map(|&s| s.to_owned()).collect();
            super::choose(&own, &there)
        };
        assert_eq!(choose(&["en-PH", "fr-CA"]), [0, 1]);
        assert_eq!(choose(&["zh-Hant-TW", "tl", "pt-PT"]), [3, 4, 0]);
        assert_eq!(choose(&["zh", "fr"]), [1, 0]);
        assert_eq!(choose(&[]), [0]);
    }

    #[test]
    fn text_is_tidied() {
        assert_eq!(tidy("  a \t b\r\n\n \u{c}c\n"), "a b\nc");
        assert_eq!(
            tidy("東 京 都 Tokyo 2 時\n한국 어"),
            "東京都 Tokyo 2 時\n한국 어"
        );
        let long = tidy(&"word ".repeat(40_000));
        assert!(long.len() <= MOST_TEXT && long.ends_with("word"));
        assert!(tidy(&"x".repeat(MOST_TEXT)).is_empty());
    }
}
