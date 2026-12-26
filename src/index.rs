//! Immutable per-directory blocks let searches keep reading while a folder changes.
use crate::{
    eject::{self, Hold},
    folders::{Block, Folder, Folders, Place, Run, View},
    ntfs::{self, Mend, Volume},
    pace::{Allowance, Changes, MOST, rest},
    rules::{self, Leaves, is_pattern},
    sizes::Sizes,
    store::{self, Cursor},
    system::{self, Stamp, spread},
    watch::{self, Watcher},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub roots: Vec<PathBuf>,
    pub hidden: bool,
    /// Folders left out, and patterns for names left out wherever they are.
    /// See `crate::rules`.
    #[serde(default)]
    pub excluded: Vec<PathBuf>,
}

impl Settings {
    /// Take each saved value that fits on its own, and tell whether any was
    /// lost. Without locations to go by there are none.
    pub fn lenient(bytes: &[u8]) -> Option<(Self, bool)> {
        let serde_json::Value::Object(mut file) = serde_json::from_slice(bytes).ok()? else {
            return None;
        };
        let mut take = |key| file.remove(key).map(serde_json::from_value::<Vec<PathBuf>>);
        // Versions before exclusions wrote none.
        let (roots, excluded) = (take("roots"), take("excluded").unwrap_or(Ok(vec![])));
        let hidden = file.get("hidden").and_then(|v| v.as_bool());
        let lost = !matches!(roots, Some(Ok(_))) || excluded.is_err() || hidden.is_none();
        let settings = Self {
            roots: roots.and_then(Result::ok).unwrap_or_default(),
            hidden: hidden.unwrap_or(false),
            excluded: excluded.unwrap_or_default(),
        };
        Some((settings, lost))
    }

    /// The same settings with every folder under the spelling it is known by.
    pub fn spelled(mut self) -> Self {
        let folders = self.excluded.iter_mut().filter(|p| !is_pattern(p));
        for path in self.roots.iter_mut().chain(folders) {
            *path = real(path);
        }
        self
    }

    /// Whether the folder at `path` is to be indexed.
    pub fn allows(&self, path: &Path) -> bool {
        self.lets(path, true)
    }

    /// Whether the item at `path` may be listed. Whether it is a folder,
    /// for which there can be patterns of their own, is not known.
    pub(crate) fn allows_item(&self, path: &Path) -> bool {
        self.lets(path, false)
    }

    // Leave out `folder` under the name it was given and the one it is known
    // by. In the Store version Windows shows the app's own folder under both.
    // A location chosen to be the folder itself is respected, not emptied.
    fn leave_out(&mut self, folder: PathBuf) {
        let known = real(&folder);
        for path in [folder, known] {
            if self.allows(&path) && !self.roots.contains(&path) {
                self.excluded.push(path);
            }
        }
    }

    fn lets(&self, path: &Path, folder: bool) -> bool {
        self.roots.iter().any(|p| path.starts_with(p))
            && !self.excluded.iter().any(|p| path.starts_with(p))
            && !self.matched(path, folder)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Other,
    Folder,
    Document,
    Image,
    Video,
    Audio,
    Archive,
    Code,
}

impl Kind {
    pub(crate) const ALL: [Kind; 8] = [
        Kind::Other,
        Kind::Folder,
        Kind::Document,
        Kind::Image,
        Kind::Video,
        Kind::Audio,
        Kind::Archive,
        Kind::Code,
    ];

    // Searches for an extension trust the kind kept with an entry, also in a
    // map file from an earlier launch: a change here needs a new
    // `KEPT_VERSION` in folders.rs.
    pub fn of(name: &str) -> Self {
        match name.rsplit_once('.').map(|p| p.1).unwrap_or("") {
            "txt" | "pdf" | "md" | "rtf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx"
            | "csv" | "pages" | "numbers" | "key" | "odt" | "ods" | "epub" => Self::Document,
            "jpg" | "jpeg" | "png" | "gif" | "avif" | "webp" | "tif" | "tiff" | "heic" | "svg"
            | "bmp" | "ico" | "psd" | "raw" | "dng" => Self::Image,
            "mov" | "mp4" | "mkv" | "webm" | "wmv" | "avi" | "m4v" | "mpeg" => Self::Video,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "aiff" => Self::Audio,
            "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "tgz" => Self::Archive,
            "rs" | "py" | "js" | "ts" | "go" | "java" | "cpp" | "c" | "h" | "cs" | "rb"
            | "swift" | "kt" | "css" | "html" | "json" | "toml" | "yaml" | "sh" | "tsx" | "jsx"
            | "vue" => Self::Code,
            _ => Self::Other,
        }
    }
}

// 16 bytes. A name lives in the parent block, so the index never needs an
// allocation or a full path per result. Sizes up to 256 TiB and times in
// whole seconds from 1970 to 2106 are kept exactly; beyond, they saturate.
// Laid out as written, so a block can be read from a mapped file.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Entry {
    pub(crate) start: u32,
    time: u32,
    low: u32,
    high: u16,
    // The folded name's length, the kind, and how its own spelling is kept.
    bits: u16,
}

// How a name's spelling differs from its folded form, kept after it.
// Lower case as folded: nothing.
pub(crate) const PLAIN: u8 = 0;
// Plain letters in other cases: one bit per byte, seven to a byte.
pub(crate) const MASK: u8 = 1;
// Anything else: the name as given, then a NUL.
pub(crate) const ORIGINAL: u8 = 2;
// Plain letters with only the first one capital: nothing.
pub(crate) const TITLE: u8 = 3;

const LEN: u16 = 0x7ff;

impl Entry {
    pub(crate) fn new(
        start: usize,
        len: usize,
        kind: Kind,
        case: u8,
        size: u64,
        modified: i64,
    ) -> Self {
        let size = size.min((1 << 48) - 1);
        Self {
            start: u32::try_from(start).expect("directory name block exceeds 4 GiB"),
            time: modified.clamp(0, i64::from(u32::MAX)) as u32,
            low: size as u32,
            high: (size >> 32) as u16,
            bits: u16::try_from(len)
                .ok()
                .filter(|&l| l <= LEN)
                .expect("oversize filename")
                | (kind as u16) << 11
                | u16::from(case) << 14,
        }
    }
    pub fn size(&self) -> u64 {
        u64::from(self.low) | u64::from(self.high) << 32
    }
    /// Seconds since 1970.
    pub fn modified(&self) -> i64 {
        i64::from(self.time)
    }
    pub fn kind(&self) -> Kind {
        Kind::ALL[usize::from(self.bits >> 11 & 7)]
    }
    pub(crate) fn len(&self) -> usize {
        usize::from(self.bits & LEN)
    }
    pub(crate) fn case(&self) -> u8 {
        (self.bits >> 14) as u8
    }
}

// Bytes of case mask after a plain name of `len` bytes.
pub(crate) fn mask_len(len: usize) -> usize {
    len.div_ceil(7)
}

pub struct Directory {
    pub path: Arc<Path>,
    pub entries: Vec<Entry>,
    pub(crate) names: String,
    // Inode or NTFS file reference. Sorting by it revisits folders in
    // roughly the order they lie on a disk.
    pub(crate) id: u64,
    // When the listing last changed, or 0 if that cannot be relied on.
    pub(crate) stamp: i64,
    // Read from the filesystem by this process, not restored from a file.
    pub(crate) fresh: AtomicBool,
}

include!("marks.rs");

/// A name as search compares it: lower case, composed, and without accents
/// on Latin and Greek letters, so résumé, Résumé and resume all fold to
/// resume, whether a letter comes composed (NFC, as typed) or as a letter
/// and a combining mark (NFD, as macOS often stores names). Letters most
/// keyboards lack are what is typed for them: ł is l, ø is o, ß is ss, æ is
/// ae. So are curly quotes, long dashes and spaces that do not break.
/// Cyrillic keeps its letters, й apart from и, but ё folds to е as Russian
/// writes it. A change here needs a new `VERSION` in store.rs.
pub fn fold(text: &str) -> String {
    folding(text, Form::Name)
}

/// The same with every letter one letter still: ß stays ß, not ss.
pub(crate) fn fold_apart(text: &str) -> String {
    folding(text, Form::Apart)
}

/// Text as content and regular expressions compare it: lower case and
/// composed as `fold` does, but with every accent kept.
pub fn canonical(text: &str) -> String {
    folding(text, Form::Accents)
}

// What folding makes of text.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Name,
    Apart,
    Accents,
}

/// The one letter that `letter` and a combining `mark` after it make, both
/// lower case, if Latin, Greek or Cyrillic has it. In Korean and Japanese
/// also the syllable that a part of one and the part or voice mark after it
/// make.
pub(crate) fn compose(letter: char, mark: char) -> Option<char> {
    let key = [u32::from(letter), u32::from(mark)];
    match key {
        // The sums by which Unicode lays out all Korean syllables.
        [l @ 0x1100..=0x1112, v @ 0x1161..=0x1175] => {
            return char::from_u32(0xac00 + ((l - 0x1100) * 21 + v - 0x1161) * 28);
        }
        [s @ 0xac00..=0xd7a3, t @ 0x11a8..=0x11c2] if (s - 0xac00) % 28 == 0 => {
            return char::from_u32(s + t - 0x11a7);
        }
        [_, 0x3099 | 0x309a] => return voiced(letter, mark == '\u{309a}'),
        _ => {}
    }
    if key[0] > 0xffff {
        return None;
    }
    let (rows, _) = COMPOSE.as_chunks::<3>();
    let at = rows
        .binary_search_by(|r| [u32::from(r[0]), u32::from(r[1])].cmp(&key))
        .ok()?;
    char::from_u32(u32::from(rows[at][2]))
}

// Kana with a voice mark, or with the half-voiced one: か and U+3099 is が.
// Each comes right after the plain one, but for a few.
fn voiced(kana: char, half: bool) -> Option<char> {
    let c = u32::from(kana);
    // Katakana lie 0x60 after hiragana.
    let up = if c > 0x30a0 { 0x60 } else { 0 };
    let to = match c.checked_sub(up)? {
        0x306f | 0x3072 | 0x3075 | 0x3078 | 0x307b => c + 1 + u32::from(half),
        _ if half => return None,
        n @ 0x304b..=0x3061 if n % 2 == 1 => c + 1,
        0x3064 | 0x3066 | 0x3068 | 0x309d => c + 1,
        0x3046 => c + 0x4e,
        0x308f..=0x3092 if up > 0 => c + 8,
        _ => return None,
    };
    char::from_u32(to)
}

pub(crate) fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// Whether a character may join the one before it.
pub(crate) fn joins(c: char) -> bool {
    is_mark(c)
        || matches!(c, '\u{1161}'..='\u{1175}' | '\u{11a8}'..='\u{11c2}' | '\u{3099}' | '\u{309a}')
}

// STRIP and STROKE spread out over the letters they cover, U+00C0 to U+03FF
// and U+1E00 to U+1FFF, so a letter is looked up at once: 0 where it has no
// accent.
const UNACCENTED: [u16; 0x340 + 0x200] = {
    let mut table = [0; 0x340 + 0x200];
    let mut i = 0;
    while i < STRIP.len() {
        let c = STRIP[i] as usize;
        if c >= 0x1e00 {
            table[c - 0x1e00 + 0x340] = STRIP[i + 1];
        } else if c < 0x400 {
            table[c - 0xc0] = STRIP[i + 1];
        }
        i += 2;
    }
    let mut i = 0;
    while i < STROKE.len() {
        table[STROKE[i] as usize - 0xc0] = STROKE[i + 1];
        i += 2;
    }
    table
};

// The letter without its accents, or itself. A sign keyboards lack is the
// one typed for it.
fn plain(c: char) -> char {
    let at = match c as usize {
        n @ 0xc0..0x400 => n - 0xc0,
        n @ 0x1e00..0x2000 => n - 0x1e00 + 0x340,
        0x451 => return 'е',
        0xa0 | 0x2007 | 0x202f => return ' ',
        0x2010..=0x2015 | 0x2212 => return '-',
        0x2018..=0x201b => return '\'',
        0x201c..=0x201f => return '"',
        _ => return c,
    };
    match UNACCENTED[at] {
        0 => c,
        p => char::from_u32(u32::from(p)).unwrap_or(c),
    }
}

// A Latin or Greek letter, whose marks an accent-blind fold drops.
fn sheds(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(c, '\u{c0}'..='\u{24f}' | '\u{370}'..='\u{3ff}' | '\u{1e00}'..='\u{1fff}')
}

// Put a letter at the end of `out` in this form.
fn put(c: char, form: Form, out: &mut String) {
    match (form, if form == Form::Accents { c } else { plain(c) }) {
        (Form::Name, 'ß') => out.push_str("ss"),
        (Form::Name, 'æ') => out.push_str("ae"),
        (Form::Name, 'œ') => out.push_str("oe"),
        (Form::Name, 'þ') => out.push_str("th"),
        (_, c) => out.push(c),
    }
}

fn folding(text: &str, form: Form) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let lower = text.to_lowercase();
    // Only Latin letters from U+00C0, combining marks, Greek, ё, parts of
    // Korean syllables, the Latin and Greek letters from U+1E00, and quotes,
    // dashes and spaces can change: their UTF-8 starts with one of these
    // bytes. So can kana, where a voice mark follows. Most names have none
    // and are done.
    let bytes = lower.as_bytes();
    let Some(first) = bytes.iter().enumerate().position(|(i, b)| match b {
        0xc2..=0xcf | 0xd1 | 0xe1 | 0xe2 => true,
        0xe3 => matches!(bytes.get(i + 1..i + 3), Some([0x82, 0x99 | 0x9a])),
        _ => false,
    }) else {
        return lower;
    };
    // From the character before, which a combining mark may join.
    let from = lower[..first].char_indices().last().map_or(0, |(i, _)| i);
    let mut out = String::with_capacity(lower.len());
    out.push_str(&lower[..from]);
    // The last character as composed so far, before any accent is dropped,
    // and where it starts in `out`, so a combining accent can join it.
    let mut last = '\0';
    let mut at = 0;
    let rest = &lower[from..];
    let mut i = 0;
    while i < rest.len() {
        // A run of ASCII is copied as it is.
        let run = rest.as_bytes()[i..]
            .iter()
            .position(|b| !b.is_ascii())
            .unwrap_or(rest.len() - i);
        if run > 0 {
            out.push_str(&rest[i..i + run]);
            i += run;
            last = char::from(rest.as_bytes()[i - 1]);
            at = out.len() - 1;
            continue;
        }
        let c = rest[i..].chars().next().unwrap_or_default();
        i += c.len_utf8();
        if joins(c) {
            if let Some(joined) = compose(last, c) {
                out.truncate(at);
                put(joined, form, &mut out);
                last = joined;
                continue;
            }
            if form != Form::Accents && is_mark(c) && sheds(last) {
                continue;
            }
        }
        // Rust lowercases a capital sigma at the end of a word to ς but a
        // lone one, as typed into the search, to σ; folded alike, they meet.
        let c = if c == 'ς' { 'σ' } else { c };
        at = out.len();
        put(c, form, &mut out);
        last = c;
    }
    out
}

/// An entry's name as the filesystem spells it, from the block of names it
/// lives in.
pub(crate) fn spelled<'a>(names: &'a str, e: &Entry) -> std::borrow::Cow<'a, str> {
    let start = e.start as usize;
    let folded = &names[start..start + e.len()];
    let after = &names.as_bytes()[start + e.len()..];
    match e.case() {
        PLAIN => folded.into(),
        TITLE => {
            let mut name = folded.to_owned();
            name[..1].make_ascii_uppercase();
            name.into()
        }
        MASK => {
            let mut name = folded.as_bytes().to_vec();
            for (i, byte) in name.iter_mut().enumerate() {
                if after[i / 7] >> (i % 7) & 1 != 0 {
                    byte.make_ascii_uppercase();
                }
            }
            // Only ASCII letters changed case.
            String::from_utf8(name).unwrap().into()
        }
        _ => {
            // File names cannot contain NUL.
            let end = memchr::memchr(0, after).unwrap();
            std::str::from_utf8(&after[..end]).unwrap().into()
        }
    }
}

/// The same into `into`, for many names one after another.
pub(crate) fn spell(names: &str, e: &Entry, into: &mut Vec<u8>) {
    let start = e.start as usize;
    let (folded, after) = names.as_bytes()[start..].split_at(e.len());
    into.clear();
    match e.case() {
        PLAIN => into.extend_from_slice(folded),
        TITLE => {
            into.extend_from_slice(folded);
            into[..1].make_ascii_uppercase();
        }
        MASK => {
            into.extend_from_slice(folded);
            for (letters, bits) in into.chunks_mut(7).zip(after) {
                for (i, byte) in letters.iter_mut().enumerate() {
                    // Bit 5 is what sets a small letter apart. Only letters
                    // are marked.
                    *byte ^= (bits >> i & 1) << 5;
                }
            }
        }
        _ => into.extend_from_slice(spelled(names, e).as_bytes()),
    }
}

impl Directory {
    /// The same listing, held apart.
    pub fn copy(&self) -> Self {
        Self {
            path: self.path.clone(),
            entries: self.entries.clone(),
            names: self.names.clone(),
            id: self.id,
            stamp: self.stamp,
            fresh: AtomicBool::new(self.fresh.load(Ordering::Relaxed)),
        }
    }

    pub fn new(path: Arc<Path>) -> Self {
        Self {
            path,
            entries: vec![],
            names: String::new(),
            id: 0,
            stamp: 0,
            fresh: AtomicBool::new(true),
        }
    }

    // Whether two listings hold the same, whatever order they list it in.
    fn same(&self, other: &Self) -> bool {
        fn sorted(d: &Directory) -> Vec<(&str, u64, i64, Kind)> {
            let mut all: Vec<_> = (0..d.entries.len())
                .map(|i| {
                    let e = &d.entries[i];
                    let end = d
                        .entries
                        .get(i + 1)
                        .map_or(d.names.len(), |n| n.start as usize);
                    (
                        &d.names[e.start as usize..end],
                        e.size(),
                        e.modified(),
                        e.kind(),
                    )
                })
                .collect();
            all.sort_unstable_by(|a, b| a.0.cmp(b.0));
            all
        }
        self.id == other.id
            && self.stamp == other.stamp
            && self.entries.len() == other.entries.len()
            && self.names.len() == other.names.len()
            && sorted(self) == sorted(other)
    }

    pub fn folded(&self, e: &Entry) -> &str {
        let start = e.start as usize;
        &self.names[start..start + e.len()]
    }

    /// The name as the filesystem spells it.
    pub fn name(&self, e: &Entry) -> std::borrow::Cow<'_, str> {
        spelled(&self.names, e)
    }

    /// Add a name. Only its folded form is searched; its own spelling,
    /// where different, is kept after it as compactly as it allows.
    pub fn push(&mut self, name: &str, folder: bool, size: u64, modified: i64) {
        let start = self.names.len();
        let case = if name.is_ascii() {
            self.names.push_str(name);
            self.names[start..].make_ascii_lowercase();
            let bytes = name.as_bytes();
            let upper = bytes.iter().filter(|b| b.is_ascii_uppercase()).count();
            match upper {
                0 => PLAIN,
                1 if bytes[0].is_ascii_uppercase() => TITLE,
                _ => MASK,
            }
        } else {
            let folded = fold(name);
            self.names.push_str(&folded);
            if folded == name { PLAIN } else { ORIGINAL }
        };
        let len = self.names.len() - start;
        let folded = &self.names[start..];
        let kind = if folder {
            Kind::Folder
        } else {
            Kind::of(folded)
        };
        self.entries
            .push(Entry::new(start, len, kind, case, size, modified));
        match case {
            MASK => {
                for chunk in name.as_bytes().chunks(7) {
                    let bits = chunk
                        .iter()
                        .enumerate()
                        .fold(0_u8, |m, (i, b)| m | u8::from(b.is_ascii_uppercase()) << i);
                    self.names.push(char::from(bits));
                }
            }
            ORIGINAL => {
                self.names.push_str(name);
                self.names.push('\0');
            }
            _ => {}
        }
    }

    // Resolve a batch of file events from their final state. A rename can
    // generate create, write and delete notifications for the same name.
    // Return None to fall back to enumeration for a directory change, an
    // ambiguous event, or a large burst. Never read file contents.
    fn patch_files(&self, changes: &HashSet<String>, settings: &Settings) -> Option<Directory> {
        // A burst large next to the folder is cheaper to list again. One
        // that is small next to it is not, however many names it brings,
        // or a folder that keeps growing would be listed in full each time.
        if changes.is_empty() || (changes.len() > 128 && changes.len() * 2 > self.entries.len()) {
            return None;
        }
        let stamp = system::stamp(&self.path).filter(|s| s.id == self.id)?;
        // On case-insensitive volumes two paths from a case-only rename
        // can both resolve to the new file. Enumerate to get its actual name.
        if cfg!(any(windows, target_os = "macos")) && changes.len() > 1 {
            let mut folded = HashSet::new();
            if changes.iter().any(|n| !folded.insert(fold(n))) {
                return None;
            }
        }
        let mut updates = Vec::with_capacity(changes.len());
        for name in changes {
            let meta = match fs::symlink_metadata(self.path.join(name)) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if meta.is_dir() {
                return None;
            }
            if is_visible(&meta, settings.hidden) {
                updates.push((name, meta.len(), modified(&meta)));
            }
        }

        // Copy untouched spans verbatim, without looking up sibling metadata
        // or normalizing their names again. Old readers keep their snapshot.
        let mut next = Directory::new(self.path.clone());
        next.id = self.id;
        // Events account for the listing only while the folder's own time
        // stands still. Once it moves, the next launch reads the folder again.
        next.stamp = if stamp.time == self.stamp {
            self.stamp
        } else {
            0
        };
        next.fresh = AtomicBool::new(self.fresh.load(Ordering::Relaxed));
        next.entries
            .reserve_exact(self.entries.len() + updates.len());
        let extra: usize = updates.iter().map(|(name, _, _)| name.len() * 2 + 1).sum();
        next.names.reserve_exact(self.names.len() + extra);
        let single = if changes.len() == 1 {
            changes.iter().next()
        } else {
            None
        };
        for (i, e) in self.entries.iter().enumerate() {
            let name = self.name(e);
            if single.map_or_else(|| changes.contains(&*name), |s| *s == name) {
                if e.kind() == Kind::Folder {
                    return None;
                }
                continue;
            }
            let end = self
                .entries
                .get(i + 1)
                .map_or(self.names.len(), |n| n.start as usize);
            let mut kept = *e;
            kept.start = next.names.len() as u32;
            next.entries.push(kept);
            next.names.push_str(&self.names[e.start as usize..end]);
        }
        for (name, size, time) in updates {
            next.push(name, false, size, time);
        }
        next.entries.shrink_to_fit();
        next.names.shrink_to_fit();
        Some(next)
    }

    pub(crate) fn folders(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.entries
            .iter()
            .filter(|e| e.kind() == Kind::Folder)
            .map(|e| self.path.join(&*self.name(e)))
    }
}

fn is_visible(meta: &fs::Metadata, _hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if !_hidden && meta.file_attributes() & 2 != 0 {
            return false;
        }
    }
    // Finder hides a file or folder with this flag, such as ~/Library, as
    // it hides a name that starts with a dot.
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        if !_hidden && meta.st_flags() & UF_HIDDEN != 0 {
            return false;
        }
    }
    // A cloud or compressed system file, though it carries link data on
    // Windows, is the ordinary file it looks like. Elsewhere a symbolic
    // link is listed as itself and never followed, so a link to a folder
    // is not read as one. On Windows a link is left out as before.
    meta.is_file() || meta.is_dir() || (cfg!(unix) && meta.is_symlink())
}

// Whether a folder is at `path` to be read. Elsewhere than Windows a link
// put in a folder's place is an entry of its parent, not a folder to read.
fn is_folder(path: &Path) -> bool {
    if cfg!(unix) {
        fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
    } else {
        path.is_dir()
    }
}

fn is_empty(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|mut list| list.next().is_none())
}

// The folders the app keeps its own settings and index in. Their files
// change as the app runs, so indexing them would only feed it its own
// writes.
fn own_folders() -> Vec<PathBuf> {
    directories::ProjectDirs::from("com", "BitEverything", "BitEverything")
        .map(|p| {
            let cache = p.cache_dir();
            // On Windows what was opened is remembered beside it.
            let local = cache.parent().filter(|_| cfg!(windows)).unwrap_or(cache);
            let all = [p.config_dir().to_path_buf(), local.to_path_buf()].into_iter();
            // The Store version's writes land in its package folder instead.
            #[cfg(windows)]
            let all = all.chain(crate::share::package());
            all.collect()
        })
        .unwrap_or_default()
}

pub(crate) fn modified(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs() as i64)
}

// Returns whether the entry listed is a folder.
fn add(
    dir: &mut Directory,
    file: &fs::DirEntry,
    leaves: &Leaves<'_>,
    settings: &Settings,
    skipped: &mut usize,
) -> bool {
    let os_name = file.file_name();
    // Do not offer an action on a different path via lossy UTF-8 conversion.
    let Some(name) = os_name.to_str() else {
        *skipped += 1;
        return false;
    };
    if (!settings.hidden && name.starts_with('.')) || leaves.out(name, false) {
        return false;
    }
    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(e) => {
            // Deleted since it was listed is not passed over.
            *skipped += usize::from(e.kind() != io::ErrorKind::NotFound);
            return false;
        }
    };
    let listed = is_visible(&meta, settings.hidden) && !(meta.is_dir() && leaves.out(name, true));
    if listed {
        dir.push(name, meta.is_dir(), meta.len(), modified(&meta));
    }
    listed && meta.is_dir()
}

// Returns the listing and, for each folder in it, where that folder lies on
// the disk when the listing itself says so.
fn read(
    path: Arc<Path>,
    stamp: &Stamp,
    settings: &Settings,
    skipped: &mut usize,
    stop: &AtomicBool,
) -> io::Result<(Directory, Vec<u64>)> {
    let mut dir = Directory::new(path.clone());
    let mut folders = vec![];
    dir.id = stamp.id;
    dir.stamp = stamp.time;
    // Filter exclusions once per directory, avoiding full paths in the file loop.
    let leaves = settings.leaves(&path);
    #[cfg(unix)]
    let mut listed = Vec::new();
    for (i, item) in fs::read_dir(&path)?.enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // A drive being ejected waits for this. What was listed is not all.
        if i % 256 == 255 && eject::leaving(&path) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let Ok(file) = item else {
            *skipped += 1;
            continue;
        };
        #[cfg(unix)]
        listed.push((std::os::unix::fs::DirEntryExt::ino(&file), file));
        #[cfg(not(unix))]
        if add(&mut dir, &file, &leaves, settings, skipped) {
            folders.push(0);
        }
    }
    // Each name needs its inode for a size and date. Inode tables lie in
    // number order, so asking in that order sweeps a disk head one way
    // instead of seeking back and forth in the order names hash to.
    #[cfg(unix)]
    {
        listed.sort_unstable_by_key(|f| f.0);
        for (inode, file) in &listed {
            if add(&mut dir, file, &leaves, settings, skipped) {
                folders.push(*inode);
            }
        }
    }
    dir.entries.shrink_to_fit();
    dir.names.shrink_to_fit();
    Ok((dir, folders))
}

#[derive(Default)]
pub struct Snapshot {
    // Every block of every run, and the runs, whose marks say which of
    // their folders are no longer there.
    pub(crate) shelves: Vec<Shelf>,
    pub(crate) runs: Vec<Run>,
    // Each location's folders as published, and what was set aside.
    pub(crate) views: Vec<View>,
    pub(crate) parked: Vec<View>,
    pub count: usize,
    pub scanning: bool,
    // Folders are listed that have not been read yet, scan or not.
    pub(crate) unread: bool,
    pub skipped: usize,
    /// A whole location is not there or cannot be read.
    pub missing: bool,
    pub watch_failed: bool,
    /// Folders checked about once a minute instead of watched live, because
    /// the system allows too few watches. Only Linux counts them.
    pub unwatched: usize,
    /// Results came from the saved index and are being checked against the disk.
    pub restored: bool,
    /// Change journal positions this state is exact for.
    pub cursors: Vec<Cursor>,
    /// The locations that were away and are not compared with the disk since.
    /// What another computer changed there may not show yet.
    pub checking: Vec<PathBuf>,
    /// What each folder takes in all, once asked for.
    pub sizes: Arc<Sizes>,
    pub(crate) shown: Arc<Shown>,
}

/// The folders of the results someone looks at, and how often that was told.
/// Where a drive is back these are looked at before the rest of it.
#[derive(Default)]
pub(crate) struct Shown(Mutex<(u64, Vec<PathBuf>)>);

// The most folders of the results that are told.
const SHOWN: usize = 40;

pub(crate) struct Shelf {
    pub(crate) block: Arc<Block>,
    // Which of the snapshot's runs it is in, and the ordinal there of its
    // first folder.
    pub(crate) run: u32,
    pub(crate) start: usize,
}

impl Snapshot {
    fn assemble(&mut self) {
        self.shelves.clear();
        self.runs.clear();
        for view in &self.views {
            for run in &view.runs {
                let index = self.runs.len() as u32;
                for (b, block) in run.blocks().iter().enumerate() {
                    self.shelves.push(Shelf {
                        block: block.clone(),
                        run: index,
                        start: run.start(b),
                    });
                }
                self.runs.push(run.clone());
            }
        }
        self.count = self.views.iter().map(View::count).sum();
    }

    /// Have the folders of the rows on screen looked at first, where they are
    /// on a drive that is back and still to be compared. Costs nothing where
    /// there is none.
    pub fn look_first(&self, rows: impl Iterator<Item = PathBuf>) {
        if self.checking.is_empty() {
            return;
        }
        let mut folders: Vec<PathBuf> = (rows.take(SHOWN))
            .filter_map(|row| row.parent().map(Path::to_owned))
            .filter(|path| self.checking.iter().any(|root| path.starts_with(root)))
            .collect();
        folders.sort_unstable();
        folders.dedup();
        let mut shown = self.shown.0.lock().unwrap_or_else(|e| e.into_inner());
        if shown.1 != folders {
            *shown = (shown.0 + 1, folders);
        }
    }

    /// A snapshot of these listings alone.
    pub fn from_dirs(dirs: Vec<Directory>) -> Self {
        Self::of_run(crate::folders::build(dirs))
    }

    /// A snapshot of one location's folders.
    pub fn of_view(view: View) -> Self {
        let mut snapshot = Self {
            views: vec![view],
            parked: vec![View::default()],
            ..Self::default()
        };
        snapshot.assemble();
        snapshot
    }

    /// How far each location's changes go, as a save that wrote this
    /// snapshot tells them.
    pub fn seqs(&self) -> Vec<u64> {
        self.views.iter().map(|v| v.seq).collect()
    }

    /// A snapshot of runs oldest first, such as a saved copy and its changes.
    pub fn of_runs(runs: Vec<Run>) -> Self {
        let mut snapshot = Self {
            views: vec![View::of_runs(runs)],
            ..Self::default()
        };
        snapshot.assemble();
        snapshot
    }

    /// A snapshot of one run of folders, such as a saved index.
    pub fn of_run(run: Run) -> Self {
        let mut snapshot = Self {
            views: vec![View::of(run)],
            ..Self::default()
        };
        snapshot.assemble();
        snapshot
    }

    /// Every folder that can be searched, as a listing of its own.
    pub fn listings(&self) -> Vec<Directory> {
        let mut all = vec![];
        self.each(|f| all.push(f.block.directory(f.index)));
        all
    }

    /// Folders that can be searched.
    pub fn folders(&self) -> usize {
        self.views.iter().map(View::len).sum()
    }

    /// Every folder that can be searched, location by location in path order.
    pub fn each(&self, mut each: impl FnMut(Folder<'_>)) {
        for view in &self.views {
            view.each(|f, _| each(f));
        }
    }

    /// The folder at `root` and every folder beneath it that can be
    /// searched, location by location in path order, each with its path.
    /// Only that part of the index is read, so a small folder of a large
    /// index is quick. Nothing is visited when nothing at or beneath `root`
    /// is indexed.
    pub fn each_within(&self, root: &Path, mut each: impl FnMut(Folder<'_>, &Path)) {
        for view in &self.views {
            view.each_within(root, &mut each);
        }
    }

    /// The folder at `path`.
    pub fn find(&self, path: &Path) -> Option<Folder<'_>> {
        self.views.iter().find_map(|v| v.find(path))
    }

    /// Entries in folders at or beneath any of `roots`.
    pub fn count_within(&self, roots: &[PathBuf]) -> usize {
        let mut total = 0;
        for run in &self.runs {
            // Each folder once, however many of the roots hold it.
            let mut ranges: Vec<_> = roots.iter().map(|r| run.subtree_of(r)).collect();
            ranges.sort_by_key(|r| r.start);
            let mut end = 0;
            for range in ranges {
                for o in range.start.max(end)..range.end {
                    if !run.dead(o) {
                        total += run.folder(o).entries().len();
                    }
                }
                end = end.max(range.end);
            }
        }
        total
    }

    /// The live folders of block `shelf`, by index there, within `scope`.
    pub(crate) fn live(&self, shelf: usize, scope: Option<&Path>) -> Vec<usize> {
        let s = &self.shelves[shelf];
        let run = &self.runs[s.run as usize];
        let allowed = scope.map(|p| run.subtree_of(p));
        (0..s.block.len())
            .filter(|&i| {
                let o = s.start + i;
                !run.dead(o) && allowed.as_ref().is_none_or(|r| r.contains(&o))
            })
            .collect()
    }

    /// Saved folders of locations that are not there now, such as an
    /// unplugged drive. They are kept, unsearched, for when it returns.
    pub fn dormant(&self) -> usize {
        self.parked.iter().map(View::len).sum()
    }

    /// Whether the folder at `path` is among those.
    pub fn set_aside(&self, path: &Path) -> bool {
        self.parked.iter().any(|v| v.find(path).is_some())
    }

    /// Every folder set aside, in path order.
    pub fn each_dormant(&self, mut each: impl FnMut(Folder<'_>)) {
        for view in &self.parked {
            view.each(|f, _| each(f));
        }
    }
}

// Record numbers order an NTFS file table. The top 16 bits count reuse.
const RECORD: u64 = (1 << 48) - 1;
const TICK: Duration = Duration::from_millis(500);
const PROGRESS: Duration = Duration::from_millis(400);
// Longer than Windows keeps a changed file record in memory before writing it.
const LAG: Duration = Duration::from_secs(300);
/// With `BIT_TRACE` set, a line on standard error at each step of a scan,
/// timed from the first. For finding where a slow index spends its time.
pub fn trace(what: impl FnOnce() -> String) {
    static START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    if let Some(start) = START.get_or_init(|| {
        std::env::var_os("BIT_TRACE")
            .filter(|v| !v.is_empty())
            .map(|_| Instant::now())
    }) {
        eprintln!("[{:9.4} s] {}", start.elapsed().as_secs_f64(), what());
    }
}

// Between two passes over every folder for lost changes there is at least
// this much time, and ten times what the last one took. The reading that
// follows each, for sizes and dates, keeps to the same share of all time.
const RECHECK: Duration = Duration::from_secs(5);
const TIMES: u32 = 10;
// The most time taken for changes before looking at what else there is.
const TURN: Duration = Duration::from_millis(100);
// And about the most a pass in the background takes before that.
const SLICE: Duration = Duration::from_millis(20);
// Results are shown at once this many times, and then every PROGRESS while
// changes keep coming.
const QUICK: u32 = 4;

const PATIENCE: Duration = Duration::from_secs(3);
// How many folders of each kind are looked at first on a drive that is back.
const FOREMOST: usize = 24;
// How often an idle index looks whether its locations are where they were.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5000 });
// How often folders without a watch are compared with the disk.
#[cfg(any(target_os = "linux", target_os = "android"))]
const PATROL: Duration = Duration::from_secs(60);

// Folders waiting to be read. They are taken in the order they lie on the
// disk, turning back only at the end, as a lift serves floors. A mechanical
// disk then sweeps across once instead of seeking between folders in the
// order they happened to be found.
#[derive(Default)]
struct Queue {
    waiting: BTreeMap<(u64, u64), PathBuf>,
    at: u64,
    pushed: u64,
}

impl Queue {
    // Position 0 stands for unknown and is served in arrival order.
    fn push(&mut self, id: u64, path: PathBuf) {
        self.pushed += 1;
        self.waiting.insert((id & RECORD, self.pushed), path);
    }
    fn batch(&mut self, most: usize) -> Vec<Arc<Path>> {
        let all = std::iter::from_fn(|| self.pop());
        all.take(most).map(Arc::from).collect()
    }
    fn pop(&mut self) -> Option<PathBuf> {
        let ahead = self.waiting.range((self.at, 0)..).next();
        let key = *ahead.or_else(|| self.waiting.iter().next())?.0;
        self.at = key.0;
        self.waiting.remove(&key)
    }
}

// Folders found in the background. Each is read as soon as it is found, as
// what is new ends by itself, however much of it there is. What is found
// again and again, as below a folder that is always moved about, waits until
// there is time left for changes.
#[derive(Default)]
struct Found {
    new: Queue,
    again: Queue,
    // What was found lately, by a hash of its path, and since when.
    seen: HashSet<u64>,
    since: Option<Instant>,
}

impl Found {
    fn push(&mut self, id: u64, path: PathBuf) {
        if self.since.is_none_or(|at| at.elapsed() >= MOST) {
            self.seen = HashSet::new();
            self.since = Some(Instant::now());
        }
        let mut hash = std::hash::DefaultHasher::new();
        path.hash(&mut hash);
        match self.seen.insert(hash.finish()) {
            true => self.new.push(id, path),
            false => self.again.push(id, path),
        }
    }
    fn is_empty(&self) -> bool {
        self.new.waiting.is_empty() && self.again.waiting.is_empty()
    }
    fn holds(&self, path: &Path) -> bool {
        let mut all = (self.new.waiting.values()).chain(self.again.waiting.values());
        all.any(|p| p == path)
    }
}

struct Tree {
    // Folders by path, and by NTFS file reference while a change journal
    // reports changes that way.
    dirs: Folders,
    watcher: Option<Watcher>,
    // How many names each folder's latest listing passed over, and one for a
    // folder that could not be read, however often it is tried again.
    skipped: HashMap<Arc<Path>, usize>,
    // The same of each location read from the file table, in all.
    surveyed: HashMap<PathBuf, usize>,
    watch_failed: bool,
    // The home folder, whose watches come before those of deeper folders.
    home: Option<PathBuf>,
    // Whether a filesystem keeps folder times current, asked once each.
    // None for one that is not to be indexed at all.
    dated: Mutex<HashMap<u64, Option<bool>>>,
}

impl Tree {
    // How much a watch on this folder matters, from how deep it lies and
    // when it last changed. Locations and the home folder come first.
    fn rank(&self, path: &Path, time: i64, settings: &Settings) -> watch::Rank {
        let below = |top: &Path| path.strip_prefix(top).ok().map(|r| r.components().count());
        let tops = settings.roots.iter().map(PathBuf::as_path);
        let depth = tops.chain(self.home.as_deref()).filter_map(below).min();
        watch::rank(depth.unwrap_or(0), time)
    }

    // Whether the folder just listed is held at another path and still there
    // as well, as when Windows shows one folder in two places. Were it moved,
    // each of the two would take the place of the other without end, so the
    // one held first stays. Two spellings of one path are not two places.
    fn twin(&self, dir: &Directory) -> bool {
        let folded = |p: &Path| p.to_string_lossy().to_lowercase();
        self.dirs.ids()
            && (self.dirs.by_id(dir.id)).is_some_and(|was| {
                *was != *dir.path
                    && folded(&was) != folded(&dir.path)
                    && system::stamp(&was).is_some_and(|s| s.id == dir.id)
            })
    }

    // Returns the path a folder has left when it turns up at a new one.
    // What is held there describes nothing any more, and whatever sits
    // there now has yet to be read.
    fn insert(&mut self, dir: Arc<Directory>) -> Option<Arc<Path>> {
        let mut left = None;
        if self.dirs.ids()
            && let Some(was) = self.dirs.by_id(dir.id)
            && *was != *dir.path
        {
            self.remove(&was);
            left = Some(Arc::from(was.as_path()));
        }
        self.dirs.insert(dir);
        left
    }
    // How many names there are that the index leaves out against its will.
    fn skipped(&self) -> usize {
        self.skipped.values().chain(self.surveyed.values()).sum()
    }

    fn skip(&mut self, path: Arc<Path>, names: usize) {
        if names > 0 {
            self.skipped.insert(path, names);
        } else if !self.skipped.is_empty() {
            self.skipped.remove(&path);
        }
    }

    fn remove(&mut self, path: &Path) -> bool {
        self.skipped.retain(|p, _| !p.starts_with(path));
        self.surveyed.retain(|p, _| !p.starts_with(path));
        // Linux keeps watching a folder moved out of the tree under its old
        // name. Elsewhere a watch covers a location and is let go with it.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let watcher = self.watcher.as_ref();
        self.dirs.remove(path, |_gone, _| {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            if let Some(w) = watcher {
                w.unwatch(_gone);
            }
        })
    }
    // Take in what `load` found. Returns whether anything a search or the
    // saved index holds has changed.
    fn apply(
        &mut self,
        path: Arc<Path>,
        had: bool,
        watch: Option<bool>,
        loaded: Loaded,
        push: &mut dyn FnMut(u64, PathBuf),
        settings: &Settings,
    ) -> bool {
        let old = self.dirs.get(&path);
        // Removed with the folder that held it while this one was being read.
        let orphan = had && old.is_none();
        let (read, skipped) = match loaded {
            Loaded::Read(read, skipped) if !orphan => (read, skipped),
            Loaded::Unsure if !orphan => {
                // Without its time it is read again at the next occasion,
                // be that a later launch.
                self.skip(path, 1);
                // Until then no change is taken in by its name alone.
                let sure =
                    |old: &Arc<Directory>| old.stamp != 0 || old.fresh.load(Ordering::Relaxed);
                let Some(old) = old.filter(sure) else {
                    return false;
                };
                let mut dir = old.copy();
                (dir.stamp, dir.fresh) = (0, AtomicBool::new(false));
                self.insert(Arc::new(dir));
                return true;
            }
            Loaded::Kept if !orphan => {
                self.watch_failed |= missed(watch);
                return false;
            }
            _ => {
                // On Linux, removing the folder lets its watch go.
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                if watch.is_some()
                    && let Some(w) = &self.watcher
                {
                    w.unwatch(&path);
                }
                let gone = self.remove(&path);
                if !orphan && settings.roots.iter().any(|p| p == path.as_ref()) {
                    self.skip(path, 1);
                }
                return gone;
            }
        };
        match read {
            Ok((dir, ids)) => {
                if self.twin(&dir) {
                    return self.remove(&path);
                }
                // A folder that cannot be listed cannot be watched either,
                // and says nothing about watching the rest.
                self.watch_failed |= missed(watch);
                self.skip(path.clone(), skipped);
                // Preserve native enumeration order and avoid building a hash
                // table of paths on the initial walk. Only a rescan needs a diff.
                let same = old.as_ref().filter(|previous| previous.same(&dir));
                let mut gone: HashSet<_> = match &old {
                    Some(previous) if same.is_none() => previous.folders().collect(),
                    _ => HashSet::new(),
                };
                // Where folders are known by reference, a different one under
                // the same name is another folder. A journal says nothing of
                // what lay beneath the old one, so none of it carries over.
                if self.dirs.ids() && old.as_ref().is_some_and(|previous| previous.id != dir.id) {
                    for child in gone.drain() {
                        self.remove(&child);
                    }
                }
                for (child, id) in dir.folders().zip(ids) {
                    // A folder carries over where it was listed before and
                    // is still held. Anything else is read.
                    let listed = same.is_some() || gone.remove(&child);
                    if !listed || !self.dirs.contains(&child) {
                        push(id, child);
                    }
                }
                for child in gone {
                    self.remove(&child);
                }
                if same.is_some() {
                    self.dirs.set_fresh(&path);
                    return false;
                }
                if let Some(left) = self.insert(Arc::new(dir)) {
                    push(0, left.to_path_buf());
                }
                true
            }
            Err(e) => {
                // On Windows a folder that is there but may not be listed
                // keeps what was known of it. The file table can know more
                // than a listing is allowed to.
                let denied = e.kind() == io::ErrorKind::PermissionDenied;
                let kept = cfg!(windows) && denied && old.is_some();
                let gone = !kept && self.remove(&path);
                self.skip(path, usize::from(e.kind() != io::ErrorKind::NotFound));
                gone
            }
        }
    }
}

// Whether a watch was asked for and refused, so that changes there could
// go unseen. On Linux a folder without a watch is checked on a timer.
fn missed(watch: Option<bool>) -> bool {
    watch == Some(false) && !cfg!(any(target_os = "linux", target_os = "android"))
}

// What reading one folder came to, before the index takes it in.
enum Loaded {
    // It does not answer, though its location is there and it may be too.
    Unsure,
    // No longer a folder that may be indexed.
    Gone,
    // The saved listing still stands.
    Kept,
    // A new listing, or why there is none, and the names passed over.
    Read(io::Result<(Directory, Vec<u64>)>, usize),
}

// Read one folder. Nothing here changes the index, so many can run at once.
// Returns with the outcome whether a watch was asked for and, if so, granted.
// A sweep keeps a restored listing whose folder still carries the time it
// was saved with. That costs one lookup where a read costs one per file.
fn load(
    path: &Arc<Path>,
    old: Option<&Directory>,
    sweep: bool,
    tree: &Tree,
    settings: &Settings,
    stop: &AtomicBool,
) -> (Option<bool>, Loaded) {
    // What is not read takes no time.
    #[cfg(test)]
    if !eject::leaving(path) {
        tests::slow(path);
    }
    #[cfg(test)]
    drives::looked(path);
    #[cfg(test)]
    drives::stuck(path);
    #[cfg(test)]
    if drives::missed(path) {
        return (None, Loaded::Gone);
    }
    if eject::leaving(path) {
        return (None, Loaded::Gone);
    }
    // Linux needs one watch per folder. Ask just before reading each one,
    // which avoids a second walk and watches on exclusions. Watching comes
    // first so that no change can fall between the two.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let wanted = {
        // A location that was away and is back has lost its watches.
        let bare = |w: &Watcher| !w.watching(path);
        old.is_none() || sweep || tree.watcher.as_ref().is_some_and(bare)
    };
    // Elsewhere one watch covers a location. A saved one is watched before
    // any of its folders is compared.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let wanted = old.is_none() && settings.roots.iter().any(|p| p == path.as_ref());
    let wanted = wanted && settings.allows(path);
    // When the share of watches runs out, the folders that changed last
    // keep theirs. A folder not yet read ranks by depth alone, which saves
    // a second look at the disk on a first scan.
    let ask = |w: &Watcher| w.watch(path, tree.rank(path, old.map_or(1, |o| o.stamp), settings));
    let watch = wanted.then(|| tree.watcher.as_ref().is_none_or(ask));
    // A queued folder can disappear or become a link during a rename.
    // Never follow its replacement outside the selected tree.
    let Some(stamp) = system::stamp(path).filter(|_| settings.allows(path)) else {
        return (watch, Loaded::Gone);
    };
    // A folder put in place of a watched one, at a path no watched parent
    // reports on (a root), is another folder that needs its own watch.
    let watch = if cfg!(any(target_os = "linux", target_os = "android"))
        && watch.is_none()
        && old.is_some_and(|o| o.id != stamp.id)
    {
        Some(tree.watcher.as_ref().is_none_or(ask))
    } else {
        watch
    };
    let dated = {
        let mut known = tree.dated.lock().unwrap();
        *known
            .entry(stamp.volume)
            .or_insert_with(|| system::dated(path))
    };
    #[cfg(test)]
    let dated = dated.map(|d| d && !drives::undated(path));
    // What a kernel makes up as it is asked is not for indexing.
    let Some(dated) = dated else {
        return (watch, Loaded::Gone);
    };
    if sweep
        && let Some(old) = old
        && old.stamp != 0
        && old.stamp == stamp.time
        && old.id == stamp.id
        && dated
    {
        return (watch, Loaded::Kept);
    }
    let mut skipped = 0;
    #[cfg(test)]
    drives::listed(path);
    let read = read(path.clone(), &stamp, settings, &mut skipped, stop);
    (watch, Loaded::Read(read, skipped))
}

// Whether a folder that could not be read is no longer there for the index.
// Anything but a clear answer may be a drive that dropped out for a moment.
fn deleted(path: &Path, loaded: &Loaded, settings: &Settings) -> bool {
    let denied = io::ErrorKind::PermissionDenied;
    match (loaded, fs::symlink_metadata(path)) {
        (Loaded::Read(Err(e), _), _) if e.kind() == denied => true,
        _ if !settings.allows(path) => true,
        (_, Ok(meta)) => !meta.is_dir() || system::dated(path).is_none(),
        (_, Err(e)) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => true,
            kind => kind == denied && !cfg!(windows),
        },
    }
}

// Why folders are read, which decides how.
#[derive(Clone, Copy, PartialEq)]
enum Why {
    // A scan is under way and waits for them.
    Scan,
    // The same, for folders held already whose times may still stand.
    Sweep,
    // Compared in the background like that, with nothing waiting.
    Check,
    // Reported to have changed.
    Change,
    // Found by one of the last two, or read again to make sure.
    Look,
}

struct Part {
    // Something the saved index holds has changed since the last update.
    touched: bool,
    view: View,
    scanning: bool,
    unread: bool,
    skipped: usize,
    missing: bool,
    watch_failed: bool,
    unwatched: usize,
    restored: bool,
    cursors: Vec<Cursor>,
    checking: Vec<PathBuf>,
    parked: View,
}

struct Hub<F> {
    publish: F,
    // Each volume's latest state, the merged view and its revision.
    state: Mutex<(Vec<Part>, Arc<Snapshot>, u64)>,
    // How far each volume's changes, and what it set aside, are saved.
    saved: Vec<(AtomicU64, AtomicU64)>,
    // How many volumes have used up their time for changes.
    short: Arc<AtomicUsize>,
    // Folder totals, carried from one snapshot to the next.
    sizes: Arc<Sizes>,
    // The folders of the results on screen.
    shown: Arc<Shown>,
}

// What all volumes hold between them.
fn together(parts: &[Part], sizes: &Arc<Sizes>, shown: &Arc<Shown>) -> Arc<Snapshot> {
    let mut all = Snapshot {
        sizes: sizes.clone(),
        shown: shown.clone(),
        ..Snapshot::default()
    };
    for part in parts {
        all.views.push(part.view.clone());
        all.parked.push(part.parked.clone());
        all.scanning |= part.scanning;
        all.unread |= part.unread;
        all.skipped += part.skipped;
        all.missing |= part.missing;
        all.watch_failed |= part.watch_failed;
        all.unwatched += part.unwatched;
        all.restored |= part.restored;
        all.cursors.extend(part.cursors.iter().cloned());
        all.checking.extend(part.checking.iter().cloned());
    }
    all.assemble();
    all.restored &= all.scanning;
    Arc::new(all)
}

impl<F: Fn(Arc<Snapshot>)> Hub<F> {
    fn update(&self, index: usize, part: Part) {
        let mut state = self.state.lock().unwrap();
        state.2 += u64::from(part.touched);
        state.0[index] = part;
        let all = together(&state.0, &self.sizes, &self.shown);
        state.1 = all.clone();
        (self.publish)(all);
    }
}

struct Shard<'a> {
    settings: &'a Settings,
    stop: &'a AtomicBool,
    roots: &'a [PathBuf],
    tree: Tree,
    // Word of the drive being ejected, where the system gives any, and whether
    // it was asked to since a location there was last found.
    hold: Option<Hold>,
    asked: bool,
    // Folders a scan has still to read.
    pending: Queue,
    // Folders found since by other means. They are read in the background,
    // and no scan waits for them.
    found: Found,
    // Folders reported to have changed.
    changes: Changes,
    // The locations one more pass is owed over, as changes there were lost
    // or they were away. It begins once the scan or pass under way is done,
    // and not before the time given.
    owed: Vec<PathBuf>,
    resting: Instant,
    // Whether that is because their listings may be wrong. A journal that
    // was resumed vouches for them, but for what other systems wrote. The
    // same of the pass under way.
    lost: bool,
    vouched: bool,
    // The locations that were unmounted and are there again already.
    again: Vec<PathBuf>,
    // Folders that did not answer twice, when each is tried again, and how
    // long that was put off.
    silent: HashMap<Arc<Path>, (Instant, Duration)>,
    // The locations that are back and were not compared since. A launch is not
    // to go on from a position in the journal for these.
    unsure: HashSet<PathBuf>,
    // How often the folders on screen were told when these last took them up.
    shown: u64,
    // The locations that have been away, until when comparing each again
    // rests, and which volume was there when that was last begun.
    rests: HashMap<PathBuf, (Instant, Option<u64>)>,
    // Neither the journal nor the file table is to be read.
    bare: bool,
    // The pass over `order` makes up for lost changes, and how long
    // comparing its folders has taken so far.
    recheck: bool,
    took: Duration,
    // Where in `order` the reading after a pass starts.
    offset: usize,
    // Restored folders in disk order. The first `swept` have had their time
    // compared and the first `verified` have been read again. Their runs
    // are held as they are meanwhile.
    order: Vec<Place>,
    swept: usize,
    // The folder to go on from in each location that went away before all of
    // its folders were compared. `order` is by path if it began at these, as
    // some systems number the folders anew each time a drive is back. With
    // each goes how far ahead it was, as several locations take turns.
    cut: HashMap<PathBuf, (usize, PathBuf)>,
    onward: bool,
    verified: usize,
    // The locations `order` is about.
    about: Vec<PathBuf>,
    // The journal and the position applied to the tree so far.
    journal: Option<(u64, i64)>,
    // Every listing is known to match the disk as of that position.
    proven: bool,
    // The newest position for which that held with nothing left to read.
    // Starting again from an older position than need be only repeats work.
    safe: Option<i64>,
    // The scan a launch or a loss of trust began has finished. Folders read
    // again as they change afterwards are not a scan.
    settled: bool,
    // The folders in `order` are being compared with the disk in the
    // background, behind a journal that has already been replayed.
    checking: bool,
    restored: bool,
    // How many folders to read side by side. One where a disk arm would
    // have to jump between them.
    threads: usize,
    // What was known of locations that have gone away, and the journal
    // positions it was exact for.
    dormant: Folders,
    kept: Vec<Cursor>,
    // Folders without a watch as the latest timed pass found them, each
    // with the time and id held for it, how far the pass has come, and
    // when it began.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    patrol: Vec<(PathBuf, i64, u64)>,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    patrolled: usize,
    #[cfg(any(target_os = "linux", target_os = "android"))]
    patrol_began: Instant,
    // The count of folders without a watch, and of names passed over, as
    // last published.
    unwatched: usize,
    skipped: usize,
    // And of locations still to be compared.
    checked: usize,
}

impl Shard<'_> {
    fn part(&mut self, scanning: bool, touched: bool) -> Part {
        let mut cursors = self.kept.clone();
        if let (Some((journal, _)), Some(next)) = (self.journal, self.safe) {
            let held = |root: &&PathBuf| self.tree.dirs.contains(root);
            cursors.extend(self.roots.iter().filter(held).map(|root| Cursor {
                root: root.clone(),
                journal,
                next,
            }));
        }
        cursors.retain(|c| !self.unsure.contains(&c.root));
        Part {
            touched,
            view: self.tree.dirs.view(),
            scanning,
            unread: !self.pending.waiting.is_empty() || !self.found.is_empty(),
            skipped: self.skipped,
            missing: self.roots.iter().any(|r| !self.tree.dirs.contains(r)),
            watch_failed: self.tree.watch_failed,
            unwatched: self.unwatched,
            restored: self.restored,
            cursors,
            checking: self.checking().cloned().collect(),
            parked: self.dormant.view(),
        }
    }

    // The locations that are back and still to be compared.
    fn checking(&self) -> impl Iterator<Item = &PathBuf> {
        (self.roots.iter()).filter(|r| self.unsure.contains(*r) && self.tree.dirs.contains(r))
    }

    // These folders count as changed, though only a drive that was away says
    // so. They are listed at once and in the time changes have, which all
    // drives share, however often one comes and goes.
    fn look_first(&mut self, folders: impl IntoIterator<Item = PathBuf>) {
        let from = self.journal.map_or(0, |j| j.1);
        for path in folders {
            if self.tree.dirs.fresh(&path) == Some(false) {
                self.changes.whole(&path, from);
            }
        }
    }

    // The same for the folders on screen, each time others are.
    fn look_at_shown(&mut self, shown: &Shown) {
        if self.unsure.is_empty() {
            return;
        }
        let (told, folders) = {
            let shown = shown.0.lock().unwrap_or_else(|e| e.into_inner());
            if shown.0 == self.shown {
                return;
            }
            shown.clone()
        };
        self.shown = told;
        let here = |path: &PathBuf| self.checking().any(|root| path.starts_with(root));
        let folders: Vec<_> = folders.into_iter().filter(here).collect();
        self.look_first(folders);
    }

    // A location has gone away, as a drive does when unplugged. Set what
    // was known of it aside, so that its return costs a check, not a scan.
    fn retire(&mut self, root: &Path) {
        self.cut_short(root);
        // The empty folder a drive leaves behind can go too. What was on the
        // drive is still what to keep.
        let empty = |d: Arc<Directory>| d.entries.is_empty();
        if self.dormant.contains(root) && self.tree.dirs.get(root).is_some_and(empty) {
            return;
        }
        let copy = self.tree.dirs.copy_off(root);
        self.dormant.remove(root, |_, _| {});
        self.dormant.join(copy);
        self.kept.retain(|c| c.root != *root);
        if let (Some((journal, _)), Some(next)) = (self.journal, self.safe) {
            self.kept.push(Cursor {
                root: root.to_owned(),
                journal,
                next,
            });
        }
    }

    // The drive is being ejected, or is gone. Close all there is open on it, and
    // set what was known of its locations aside as for one that was unplugged.
    fn let_go(&mut self, volume: &mut Option<Volume>) {
        *volume = None;
        self.tree.watcher = None;
        // Whoever ejects it need not wait for the rest.
        if let Some(hold) = &mut self.hold {
            hold.close();
        }
        self.tree.watcher = Watcher::new();
        self.tree.watch_failed =
            self.tree.watcher.is_none() && !cfg!(any(target_os = "linux", target_os = "android"));
        for root in self.roots {
            if self.tree.dirs.contains(root) {
                self.retire(root);
                self.tree.remove(root);
            }
        }
        self.unline();
        // What was still to be read is found again once the drive is back.
        (self.pending, self.found) = (Queue::default(), Found::default());
        self.journal = None;
        self.tree.dirs.drop_ids();
        trace(|| format!("{:?}: let go of", self.roots));
    }

    // Keep the place in `order` where comparing or reading this location ends
    // for now, so that a drive that never stays for all of it still gets there.
    fn cut_short(&mut self, root: &Path) {
        if !self.about.iter().any(|r| r == root) || !self.tree.dirs.contains(root) {
            return;
        }
        let left = &self.order[self.swept.min(self.order.len())..];
        if !left.is_empty() {
            let path = |(i, &p): (usize, &Place)| Some((i, self.tree.dirs.path_at(p)?));
            let mut ahead = left.iter().enumerate().filter_map(path);
            let next = match self.onward {
                true => ahead.find(|(_, path)| path.starts_with(root)),
                false => Some((0, root.to_owned())),
            };
            match next {
                Some(next) => self.cut.insert(root.to_owned(), next),
                None => self.cut.remove(root),
            };
        } else if self.verified < self.order.len()
            && !(self.about.iter()).any(|r| r != root && self.tree.dirs.contains(r))
        {
            // Nothing else is lined up.
            self.offset = (self.offset + self.verified) % self.order.len();
            self.verified = self.order.len();
        }
    }

    // Every folder lined up has been compared. They are read again by place on
    // the disk, which `offset` is about. Returns whether that is worth saving.
    fn compared(&mut self) -> bool {
        let mut sure = false;
        for root in &self.about {
            if self.tree.dirs.contains(root) {
                self.cut.remove(root);
                sure |= self.unsure.remove(root);
            }
        }
        if std::mem::take(&mut self.onward) {
            self.order = self.tree.dirs.disk_order(RECORD, &self.about);
            self.swept = self.order.len();
            if self.order.is_empty() {
                self.tree.dirs.unpin();
            }
        }
        sure && self.journal.is_some()
    }

    // Whether the location that holds `path` has gone away, which it is then
    // set aside for. What was just seen there may be the drive going, not
    // files being deleted, and is to be forgotten.
    fn left(&mut self, path: &Path) -> bool {
        let Some(root) = self.roots.iter().find(|root| path.starts_with(root)) else {
            return false;
        };
        let held = self.tree.dirs.id(root);
        if held.is_none() || held == system::stamp(root).map(|s| s.id) {
            return false;
        }
        self.retire(root);
        self.tree.remove(root)
    }

    // Stop trusting every listing.
    fn distrust(&mut self) {
        self.owed = self.roots.to_vec();
        self.compare();
    }

    // As part of a scan, compare each folder a pass is owed over with the disk
    // in disk order, then read again whatever that could not prove.
    fn compare(&mut self) {
        self.unline();
        self.begin();
        (self.proven, self.safe, self.settled) = (false, None, false);
        (self.checking, self.recheck) = (false, false);
        for root in self.roots {
            if !self.tree.dirs.contains(root) && !self.pending.waiting.values().any(|p| p == root) {
                self.pending.push(0, root.clone());
            }
        }
    }

    // Line up every folder a pass is owed over. What was lost up to now is
    // made up for by that.
    fn begin(&mut self) {
        self.tree.dirs.unpin();
        self.about = std::mem::take(&mut self.owed);
        self.tree.dirs.stale(&self.about);
        self.onward = self.about.iter().any(|root| self.cut.contains_key(root));
        if self.onward {
            // What comes before the place to go on from waits until every
            // other location had its turn, or a drive that never stays long
            // would go round and round the first of them.
            let turn = |root: &PathBuf| self.cut.get(root).map_or(usize::MAX, |cut| cut.0);
            self.about.sort_by_key(turn);
            self.order.clear();
            let mut rest = vec![];
            for root in &self.about {
                let from = self.cut.get(root).map_or(root, |cut| &cut.1);
                let (ahead, before) = self.tree.dirs.path_order(root, from);
                self.order.extend(ahead);
                rest.extend(before);
            }
            self.order.extend(rest);
        } else {
            self.order = self.tree.dirs.disk_order(RECORD, &self.about);
        }
        (self.swept, self.verified, self.lost) = (0, 0, false);
        self.vouched = false;
        self.took = Duration::ZERO;
    }

    // Give up what is lined up and owe it instead. The reading after the next
    // pass goes on where this one ends it, so that it gets round to every
    // folder however often that happens.
    fn unline(&mut self) {
        if self.order.is_empty() {
            return;
        }
        if self.swept < self.order.len() {
            for root in self.about.clone() {
                self.cut_short(&root);
            }
        }
        if self.verified < self.order.len() {
            self.offset = (self.offset + self.verified) % self.order.len();
            if !self.vouched {
                (self.lost, self.proven, self.safe) = (true, false, None);
            }
        }
        for root in std::mem::take(&mut self.about) {
            self.owe(&root);
        }
        self.order = vec![];
        (self.swept, self.verified, self.checking) = (0, 0, false);
    }

    fn owe(&mut self, root: &Path) {
        if !self.owed.iter().any(|r| r == root) {
            self.owed.push(root.to_owned());
        }
    }

    // Comparing the locations lined up took this much more. Those that come
    // and go rest for a multiple of all of it.
    fn spent(&mut self, took: Duration) {
        self.took += took;
        let until = Instant::now() + rest(self.took, TIMES, RECHECK);
        for root in &self.about {
            if let Some(rests) = self.rests.get_mut(root) {
                rests.0 = until;
            }
        }
    }

    // Reports of changes were dropped, so any folder may have changed. A scan
    // or pass under way is not begun again for that, or it would never end
    // where changes are lost all the time. Another pass follows it.
    fn lose(&mut self) {
        self.owed = self.roots.to_vec();
        (self.lost, self.proven, self.safe) = (true, false, None);
    }

    // Begin the pass that is owed: compare folders with the disk in the
    // background, while the results stay as settled as they were.
    fn recheck(&mut self) {
        let began = Instant::now();
        self.unline();
        let vouched = !self.lost;
        self.begin();
        // Files another system rewrote in place show in no journal and by no
        // folder's time, so folders are read again even then. The position in
        // the journal stands meanwhile.
        self.vouched = vouched;
        (self.checking, self.recheck) = (!self.order.is_empty(), true);
        self.took = began.elapsed();
        self.resting = Instant::now() + RECHECK;
        trace(|| format!("{:?}: checking for lost changes", self.about));
    }

    // Take in what waits in `changes` for as long as a turn may take.
    fn take_changes(&mut self, width: usize) -> bool {
        let began = Instant::now();
        let (mut changed, mut whole) = (false, vec![]);
        for path in self.changes.due(began) {
            if whole.len() >= width || began.elapsed() >= TURN {
                break;
            }
            let Some(waiting) = self.changes.take(&path) else {
                continue;
            };
            let at = Instant::now();
            // While a listing waits to be compared with the disk, a few names
            // are not enough: once patched, no pass would come by it again.
            let fresh = self.tree.dirs.fresh(&path);
            let next = (waiting.names.filter(|_| fresh == Some(true))).and_then(|names| {
                self.tree
                    .dirs
                    .get(&path)?
                    .patch_files(&names, self.settings)
            });
            if next.is_some() && self.left(&path) {
                changed = true;
            } else if let Some(next) = next {
                self.tree.insert(Arc::new(next));
                self.changes.done(&path, at.elapsed());
                changed = true;
            } else if fresh.is_some() {
                whole.push(Arc::from(path));
            }
        }
        if !whole.is_empty() {
            changed |= self.read(whole, Why::Change);
        }
        changed
    }

    // Read a batch of folders and take in what they hold now.
    fn read(&mut self, batch: Vec<Arc<Path>>, why: Why) -> bool {
        let (settings, stop) = (self.settings, self.stop);
        let sweep = matches!(why, Why::Sweep | Why::Check);
        // One thread at a time makes up for lost changes, which can go on for
        // as long as changes are lost.
        let threads = match why {
            Why::Check if self.recheck && self.checking => 1,
            _ => self.threads,
        };
        let jobs: Vec<_> = batch
            .into_iter()
            .map(|path| (self.tree.dirs.get(&path), path))
            .collect();
        let tree = &self.tree;
        let mut loaded = spread(&jobs, threads, |(old, path)| {
            let began = Instant::now();
            let loaded = load(path, old.as_deref(), sweep, tree, settings, stop);
            (loaded, began.elapsed())
        });
        // All of it was read while the drive was there if it still is.
        let mut asked = HashSet::new();
        let mut away = vec![];
        for ((old, path), ((_, loaded), _)) in jobs.iter().zip(&loaded) {
            let root = self.roots.iter().find(|root| path.starts_with(root));
            // Another folder in the place of a location is seen to below.
            let same = match loaded {
                Loaded::Kept => false,
                Loaded::Read(Ok((dir, _)), _) => {
                    root.is_none_or(|r| **r != **path)
                        || old.as_ref().is_some_and(|old| old.id == dir.id)
                }
                _ => true,
            };
            if let Some(root) = root.filter(|_| same)
                && asked.insert(root)
                && self.left(root)
            {
                away.push(root);
            }
        }
        // A folder that was held and could not be read may have been deleted, or
        // its drive dropped out and is back already. A second look tells, if
        // the drive is there before and after it.
        let failed = |loaded: &Loaded| matches!(loaded, Loaded::Gone | Loaded::Read(Err(_), _));
        let again: Vec<usize> = (0..jobs.len())
            .filter(|&i| jobs[i].0.is_some() && failed(&loaded[i].0.1))
            .filter(|&i| !away.iter().any(|root| jobs[i].1.starts_with(root)))
            .collect();
        if !again.is_empty() && !stop.load(Ordering::Relaxed) {
            let tree = &self.tree;
            let second = spread(&again, threads, |&i| {
                let (old, path) = &jobs[i];
                let began = Instant::now();
                let (watch, mut loaded) = load(path, old.as_deref(), sweep, tree, settings, stop);
                if failed(&loaded) && !deleted(path, &loaded, settings) {
                    loaded = Loaded::Unsure;
                }
                ((watch, loaded), began.elapsed())
            });
            asked.clear();
            for (i, second) in again.into_iter().zip(second) {
                let path = &jobs[i].1;
                let root = self.roots.iter().find(|root| path.starts_with(root));
                if let Some(root) = root.filter(|_| failed(&second.0.1))
                    && asked.insert(root)
                    && self.left(root)
                {
                    away.push(root);
                }
                loaded[i] = second;
            }
        }
        let mut changed = !away.is_empty();
        for ((old, path), ((watch, loaded), took)) in jobs.into_iter().zip(loaded) {
            let began = Instant::now();
            let had = old.is_some();
            if away.iter().any(|root| path.starts_with(root)) {
                continue;
            }
            if self.roots.iter().any(|root| **root == *path) {
                match &loaded {
                    // Gone, or an empty folder where another was, as a
                    // mount point is once its volume has been taken away.
                    Loaded::Gone if had => self.retire(&path),
                    Loaded::Read(Ok((dir, _)), _) if dir.entries.is_empty() => {
                        if old.as_ref().is_some_and(|old| old.id != dir.id) {
                            self.retire(&path);
                        }
                    }
                    Loaded::Read(Ok(_), _) => {
                        self.dormant.remove(&path, |_, _| {});
                        self.kept.retain(|c| *c.root != *path);
                        if !had {
                            self.unsure.remove(&*path);
                        }
                    }
                    _ => {}
                }
            }
            let (pending, found) = (&mut self.pending, &mut self.found);
            let mut push = |id, path| match why {
                Why::Scan | Why::Sweep => pending.push(id, path),
                _ => found.push(id, path),
            };
            // It is tried once more in a while. After that it is one that
            // cannot be read, and what is known of it stays. It is still
            // tried, at growing distances, for as long as it does not answer.
            let unsure = matches!(loaded, Loaded::Unsure);
            let retry = unsure
                && !(self.tree.skipped.contains_key(&path)
                    && old.as_ref().is_some_and(|old| old.stamp == 0));
            changed |= (self.tree).apply(path.clone(), had, watch, loaded, &mut push, settings);
            if why == Why::Change {
                self.changes.done(&path, took + began.elapsed());
            }
            if unsure && !retry {
                let last = self.silent.get(&path).map_or(RECHECK, |s| s.1);
                let wait = rest(last, 2, RECHECK);
                self.silent.insert(path, (Instant::now() + wait, wait));
                continue;
            } else if !self.silent.is_empty() && !unsure {
                self.silent.remove(&path);
            }
            if retry {
                self.changes.whole(&path, self.journal.map_or(0, |j| j.1));
                self.changes.later(&path);
            }
        }
        changed
    }

    // Outside Linux one watch covers a whole location. Set it on every
    // location already held before any folder is compared with the disk,
    // whichever of them comes first there.
    fn guard(&mut self, roots: &[PathBuf]) {
        let Some(watcher) = self
            .tree
            .watcher
            .as_ref()
            .filter(|_| !cfg!(any(target_os = "linux", target_os = "android")))
        else {
            return;
        };
        for root in roots {
            // A location that has gone away is no failure to watch.
            if self.tree.dirs.contains(root) {
                let path = Arc::from(root.as_path());
                let top = watch::rank(0, 0);
                self.tree.watch_failed |= !watcher.watch(&path, top) && path.exists();
            }
        }
    }

    // Folders held but not watched, which only a timed pass keeps current.
    // A change journal leaves none of them.
    fn unwatched(&self) -> usize {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if self.journal.is_none() {
            let watched = self.tree.watcher.as_ref().map_or(0, Watcher::count);
            return self.tree.dirs.len().saturating_sub(watched);
        }
        0
    }

    // Look at a share of the folders without a watch, paced so that each
    // pass takes about half of `every` and starts `every` after the last.
    // A folder whose time or id differs from what is held is read again,
    // and each is offered a watch in case one has come free. Returns
    // whether anything the index holds has changed.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn patrol(&mut self, every: Duration) -> bool {
        if self.patrolled >= self.patrol.len() {
            if self.patrol_began.elapsed() < every {
                return false;
            }
            self.patrol_began = Instant::now();
            self.patrolled = 0;
            self.patrol.clear();
            // With every folder watched there is nothing to check.
            if self.unwatched() == 0 {
                return false;
            }
            let view = self.tree.dirs.view();
            let watcher = self.tree.watcher.as_ref();
            view.each(|f, _| {
                let path = f.path();
                if watcher.is_none_or(|w| !w.watching(&path)) {
                    let (stamp, id) = (f.block.stamp(f.index), f.block.id(f.index));
                    self.patrol.push((path, stamp, id));
                }
            });
            trace(|| {
                format!(
                    "{:?}: {} folders to check on a timer",
                    self.roots,
                    self.patrol.len()
                )
            });
            return false;
        }
        // Catch up with the share of the pass due by now, a little at a time.
        let len = self.patrol.len();
        let share = self.patrol_began.elapsed().as_secs_f64() / (every / 2).as_secs_f64();
        let due = ((len as f64 * share).ceil() as usize)
            .clamp(self.patrolled + 1, len)
            .min(self.patrolled + 2048);
        let mut batch = vec![];
        for (path, stamp, id) in &self.patrol[self.patrolled..due] {
            if !self.tree.dirs.contains(path) || !self.settings.allows(path) {
                continue;
            }
            let path: Arc<Path> = Arc::from(path.as_path());
            // Watch first, so that no change can fall between the look and
            // the watch.
            if let Some(w) = &self.tree.watcher {
                w.watch(&path, self.tree.rank(&path, *stamp, self.settings));
            }
            let now = system::stamp(&path);
            let dated = |volume| self.tree.dated.lock().unwrap().get(&volume) == Some(&Some(true));
            let same = now
                .is_some_and(|n| *stamp != 0 && n.time == *stamp && n.id == *id && dated(n.volume));
            if !same {
                batch.push(path);
            }
        }
        self.patrolled = due;
        !batch.is_empty() && self.read(batch, Why::Check)
    }

    // Folders that did not answer count as changed once it is time to try them
    // again. One that has left the index is forgotten.
    fn ask_again(&mut self) {
        let now = Instant::now();
        let from = self.journal.map_or(0, |j| j.1);
        let (dirs, changes) = (&self.tree.dirs, &mut self.changes);
        self.silent.retain(|path, (at, wait)| {
            if *at <= now {
                changes.whole(path, from);
                // Until it is known how that went.
                *at = now + *wait;
            }
            dirs.contains(path)
        });
    }

    // Locations come and go without a word: a drive is unplugged or comes
    // back, a folder above one is renamed. Compare each with what is held.
    // Returns whether anything the index holds has changed.
    fn look(&mut self, volume: &mut Option<Volume>, catching: &mut bool) -> bool {
        let (mut changed, mut back) = (false, vec![]);
        let again = std::mem::take(&mut self.again);
        for root in self.roots {
            let now = system::stamp(root).map(|s| s.id);
            if now == self.tree.dirs.id(root) {
                if now.is_some() && again.contains(root) {
                    self.tree.dated.lock().unwrap().clear();
                    if self.dormant.contains(root) {
                        // An empty folder a drive left behind is not that
                        // drive. It is read, and watched, once more.
                        self.found.push(0, root.clone());
                    } else {
                        self.retire(root);
                        back.push(root.clone());
                    }
                }
                continue;
            }
            // Another drive was mounted in the place of this one at once. None
            // of its folders is the one of that name there was before.
            if now.is_some() && again.contains(root) && !is_empty(root) {
                changed |= self.tree.remove(root);
            }
            // What comes in the place of another drive may date its folders
            // differently.
            self.tree.dated.lock().unwrap().clear();
            if now.is_some() && now == self.dormant.id(root) {
                back.push(root.clone());
            } else if now.is_some() && self.tree.dirs.id(root).is_none() {
                // A location that was not there before is scanned like one
                // there at the launch, once it is known that it can be read.
                changed |= self.read(vec![Arc::from(root.as_path())], Why::Scan);
                if self.tree.dirs.contains(root) && !self.pending.waiting.is_empty() {
                    self.settled = false;
                }
            } else if !self.found.holds(root) {
                self.found.push(0, root.clone());
            }
        }
        if back.is_empty() {
            return changed;
        }
        self.take_back(&back, volume, catching);
        true
    }

    // These locations are back as they were known. Take up what was set aside
    // for them, and check it by the journal or by comparing it with the disk.
    fn take_back(&mut self, back: &[PathBuf], volume: &mut Option<Volume>, catching: &mut bool) {
        // Folders are lined up by where they are held, which changes now.
        self.unline();
        for root in back {
            self.tree.remove(root);
        }
        let from = self.resume(back, volume);
        for root in back {
            let was = self.dormant.split_off(root);
            self.tree.dirs.join(was);
            self.kept.retain(|c| c.root != *root);
        }
        self.tree.dirs.stale(back);
        self.restored = true;
        self.guard(back);
        // Comparing all of it can take long and may have to rest first. A
        // journal tells of the folders that changed by itself.
        self.shown = 0;
        if from.is_none() {
            let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH);
            let now = now.map_or(i64::MAX, |t| t.as_secs() as i64);
            for root in back {
                let first = self.tree.dirs.foremost(root, FOREMOST, now);
                self.look_first(first);
            }
        }
        // A drive can go while its folders are being read. One that a listing
        // names and that was never read shows by no time and in no journal.
        for path in self.tree.dirs.unheld(back) {
            if self.settings.allows(&path) {
                self.pending.push(0, path);
            }
        }
        // Comparing a location that comes and goes rests, but not the first
        // time, nor when another volume may have come in its place.
        let now = Instant::now();
        let (mut until, mut first) = (now, false);
        for root in back {
            let which = system::identity(root);
            match self.rests.get(root) {
                Some((rests, was)) if *rests > now && which.is_some() && *was == which => {
                    until = until.max(*rests);
                }
                _ => {
                    self.rests.insert(root.clone(), (now, which));
                    first = true;
                }
            }
            self.owe(root);
            self.unsure.insert(root.clone());
        }
        trace(|| {
            let rest = until - now;
            format!("{back:?}: back, journal from {from:?}, {rest:.1?} of rest")
        });
        if from.is_some() {
            // The comparison follows in the background, as at a launch.
            // What stayed was followed all along, and is right as it is held.
            *catching = true;
            for path in self.tree.dirs.undated() {
                if back.iter().any(|root| path.starts_with(root)) {
                    self.list(path);
                }
            }
        } else if first {
            return self.compare();
        } else {
            (self.lost, self.proven, self.safe) = (true, false, None);
        }
        self.resting = self.resting.max(until);
    }

    // Go on in the journal from where these locations, about to be taken back,
    // were exact. Returns that position, or None if every folder has to be
    // compared instead.
    fn resume(&mut self, back: &[PathBuf], volume: &mut Option<Volume>) -> Option<i64> {
        // One watcher or journal serves all locations here. While others are
        // held it stays the one there is.
        let others = !self.tree.dirs.is_empty();
        if self.bare || (others && self.journal.is_none()) {
            return None;
        }
        // The handle there was does not outlive the drive going away.
        let again = Volume::open(back.first()?)?;
        let (id, newest) = again.journal()?;
        if others && self.journal.is_some_and(|j| j.0 != id) {
            return None;
        }
        let held = |root: &PathBuf| {
            let was = (self.kept.iter().find(|c| c.root == *root)).map(|c| (c.journal, c.next));
            let holds = was.is_some_and(|(id, from)| again.holds(id, from));
            ntfs::resume(was, Some((id, newest)), holds)
        };
        let from: Option<Vec<i64>> = back.iter().map(held).collect();
        let from = from.and_then(|all| all.into_iter().min());
        *volume = Some(again);
        if !others {
            self.tree.watcher = None;
            self.tree.watch_failed = false;
            self.tree.dirs.keep_ids();
            self.journal = Some((id, from.unwrap_or(newest)));
            (self.proven, self.safe) = (from.is_some(), from);
            self.owed.clear();
            self.lost = false;
        } else if let (Some(from), Some((_, at))) = (from, &mut self.journal) {
            // Taking in again what the others know already changes nothing.
            *at = from.min(*at);
            self.safe = self.safe.map(|safe| safe.min(from));
        }
        from
    }

    // Queue a folder to be read again before the scan is done.
    fn list(&mut self, path: PathBuf) {
        let id = self.tree.dirs.id(&path).unwrap_or(0);
        self.pending.push(id, path);
    }

    // Something was mounted at `path` or unmounted from it. Unlike a folder
    // someone empties, a location that is an empty folder after that has gone
    // away, and one that is as it was set aside is back.
    // Returns whether anything the index holds has changed.
    fn mounted(&mut self, path: PathBuf, volume: &mut Option<Volume>, catching: &mut bool) -> bool {
        // One that is as it is held was away as well, and its watches went.
        // One further down says nothing of itself.
        for root in self.roots.iter().filter(|root| root.starts_with(&path)) {
            let held = self.tree.dirs.id(root);
            let same = held.is_some() && held == system::stamp(root).map(|s| s.id);
            if (same || *root != path) && !self.again.contains(root) {
                self.again.push(root.clone());
            }
            if same && *root == path {
                return false;
            }
        }
        if self.roots.contains(&path)
            && let Some(now) = system::stamp(&path).map(|s| s.id)
            && self.tree.dirs.id(&path).is_some_and(|held| held != now)
        {
            if is_empty(&path) {
                self.retire(&path);
            } else if self.dormant.id(&path) == Some(now) {
                // Not in the middle of a scan. It is looked at again after.
                return self.settled && self.look(volume, catching);
            }
        }
        self.note(path, true)
    }

    // Take note that something at `path` changed. Returns whether anything
    // the index holds has changed by that alone.
    fn note(&mut self, path: PathBuf, structural: bool) -> bool {
        let settings = self.settings;
        if let Some(p) = path.parent()
            && self.tree.dirs.contains(p)
            && settings.allows_item(&path)
        {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if settings.hidden || !name.starts_with('.') {
                    self.changes.name(p, name, 0);
                }
            } else {
                self.changes.whole(p, 0);
            }
        }
        if self.tree.dirs.contains(&path) && (structural || !path.exists()) {
            let root = self.roots.contains(&path);
            if !root && self.left(&path) {
                return true;
            }
            // A location that is as it is held went and came back before this
            // was heard, which a Mac can tell of long after. What is known of
            // it stays, and is compared.
            let held = self.tree.dirs.id(&path);
            if root && held == system::stamp(&path).map(|s| s.id) {
                if !self.again.contains(&path) {
                    self.again.push(path);
                }
                return false;
            }
            if root && !path.exists() {
                self.retire(&path);
            }
            self.tree.remove(&path);
            if is_folder(&path) && settings.allows(&path) {
                self.found.push(0, path);
            }
            return true;
        }
        false
    }

    // Lay out roots from the NTFS file table: one sequential read in place
    // of a visit to every folder. `whole` picks the roots that are entire
    // volumes, and otherwise the rest. Returns whether anything was read.
    fn survey(&mut self, volume: &mut Volume, whole: bool) -> bool {
        // The table on disk lags what the system still holds in memory. The
        // journal has those changes, so it is replayed from before they
        // could have been written out, as measured before the read begins.
        let began = Instant::now();
        let lag = self
            .journal
            .and_then(|(id, next)| Some((id, volume.since(id, LAG).ok()?.min(next))));
        trace(|| {
            format!(
                "journal position found in {:.2} s: {lag:?} of {:?}",
                began.elapsed().as_secs_f64(),
                self.journal
            )
        });
        let mut read = false;
        for root in self.roots {
            let wanted = whole == root.parent().is_none() && self.settings.allows(root);
            let began = Instant::now();
            let Some((dirs, skipped)) = wanted
                .then(|| volume.survey(root, self.settings, self.stop, self.threads))
                .flatten()
            else {
                continue;
            };
            trace(|| {
                let took = began.elapsed().as_secs_f64();
                format!(
                    "{} read from the file table in {took:.2} s, {} folders",
                    root.display(),
                    dirs.len()
                )
            });
            self.tree.remove(root);
            if skipped > 0 {
                self.tree.surveyed.insert(root.clone(), skipped);
            }
            self.tree.dirs.adopt(crate::folders::build(dirs));
            self.pending.waiting.retain(|_, p| !p.starts_with(root));
            (self.swept, self.verified, self.safe) = (0, 0, None);
            read = true;
        }
        if !read {
            return false;
        }
        // Without a journal, every folder's time is compared instead.
        match lag {
            Some(journal) => self.journal = Some(journal),
            None => self.distrust(),
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn shard<F: Fn(Arc<Snapshot>)>(
    index: usize,
    roots: &[PathBuf],
    saved: Vec<Run>,
    cursors: &[Cursor],
    unread: &[PathBuf],
    forced: &[PathBuf],
    settings: &Settings,
    stop: &AtomicBool,
    hub: &Hub<F>,
    before: Option<&AtomicBool>,
    done: &AtomicBool,
    threads: usize,
) {
    // `BIT_NO_JOURNAL` does without a volume's change journal and file table,
    // for testing what Windows does where neither can be read.
    let bare = std::env::var_os("BIT_NO_JOURNAL").is_some_and(|v| !v.is_empty());
    #[cfg(test)]
    let bare = bare || drives::bare(&roots[0]);
    // Before anything there is opened.
    let hold = Hold::on(&roots[0]);
    let mut volume = match bare {
        true => None,
        false => Volume::open(&roots[0]),
    };
    let journal = volume.as_ref().and_then(Volume::journal);
    trace(|| {
        let table = volume.is_some();
        format!("{roots:?}: {threads} threads, file table {table}, journal {journal:?}")
    });
    // A change journal reports every change on its volume in order and
    // cannot overflow, so it replaces the watcher wherever one can be read.
    let watcher = if journal.is_none() {
        Watcher::new()
    } else {
        None
    };
    let mut s = Shard {
        settings,
        stop,
        roots,
        tree: Tree {
            dirs: Folders::with_ids(journal.is_some()),
            // On Linux folders without a watch are checked on a timer.
            watch_failed: journal.is_none()
                && watcher.is_none()
                && !cfg!(any(target_os = "linux", target_os = "android")),
            watcher,
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|h| h.is_absolute())
                .map(|h| real(&h)),
            skipped: HashMap::new(),
            surveyed: HashMap::new(),
            dated: Mutex::default(),
        },
        hold,
        asked: false,
        pending: Queue::default(),
        found: Found::default(),
        changes: Changes::default(),
        owed: vec![],
        resting: Instant::now(),
        lost: false,
        vouched: false,
        again: vec![],
        silent: HashMap::new(),
        unsure: HashSet::new(),
        shown: 0,
        rests: HashMap::new(),
        bare,
        recheck: false,
        took: Duration::ZERO,
        // Start the background pass somewhere new each launch, so short
        // sessions still cover every folder between them.
        offset: std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_secs() as usize / 60),
        order: vec![],
        swept: 0,
        cut: HashMap::new(),
        onward: false,
        verified: 0,
        about: vec![],
        journal,
        proven: false,
        safe: None,
        settled: false,
        checking: false,
        restored: false,
        threads,
        dormant: Folders::default(),
        kept: vec![],
        #[cfg(any(target_os = "linux", target_os = "android"))]
        patrol: vec![],
        #[cfg(any(target_os = "linux", target_os = "android"))]
        patrolled: 0,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        patrol_began: Instant::now(),
        unwatched: 0,
        skipped: 0,
        checked: 0,
    };
    // How often folders without a watch are checked. `BIT_SWEEP` sets it in
    // seconds, for testing.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let every = std::env::var("BIT_SWEEP")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map_or(PATROL, Duration::from_secs);

    // A location set aside while an empty folder stood in its place was
    // saved beside that folder, so two listings share its path. Keep the
    // one the disk has now. Only one of them can hold anything, and what
    // lies beneath belongs to that one.
    let mut runs = saved;
    if runs.is_empty() {
        runs.push(Run::default());
    }
    let mut aside: Vec<&PathBuf> = vec![];
    for root in roots {
        // The copies still standing in each run: the saved copy, and the
        // changes logged after it.
        let copies: Vec<(usize, usize)> = runs
            .iter()
            .enumerate()
            .flat_map(|(r, run)| {
                let live = run.copies(root).into_iter().filter(|&o| !run.dead(o));
                live.map(move |o| (r, o))
            })
            .collect();
        if copies.len() < 2 {
            continue;
        }
        let now = system::stamp(root).map(|s| s.id);
        let newest = copies.iter().map(|c| c.0).max().unwrap_or(0);
        let keep = copies
            .iter()
            .copied()
            .find(|&(r, o)| Some(runs[r].id_at(o)) == now)
            .or_else(|| copies.iter().copied().find(|c| c.0 == newest))
            .unwrap_or(copies[0]);
        if runs[keep.0].entries_at(keep.1) == 0 {
            aside.push(root);
        }
        for &(r, o) in copies.iter().filter(|&&c| c != keep) {
            if runs[r].entries_at(o) > 0 {
                s.dormant.insert(Arc::new(runs[r].directory(o)));
            }
            runs[r].remove_at(o);
        }
    }

    // A location is absent when it is not there, or when an empty folder
    // sits where another was saved, as a mount point does once its volume
    // has been taken away. What was saved is then kept for its return.
    let absent: Vec<_> = roots
        .iter()
        .filter(|root| {
            // The newest copy saved, wherever it was logged.
            let was = runs
                .iter()
                .rev()
                .find_map(|run| run.find_path(root).map(|o| run.id_at(o)));
            match (system::stamp(root), was) {
                (None, _) => true,
                (Some(now), Some(was)) => now.id != was && is_empty(root),
                _ => false,
            }
        })
        .collect();
    s.kept = cursors
        .iter()
        .filter(|c| absent.contains(&&c.root))
        .cloned()
        .collect();
    s.tree.dirs = Folders::from_runs(runs, s.journal.is_some());
    for root in &absent {
        let away = s.tree.dirs.split_off(root);
        // A second copy of the location already set aside is the one kept.
        if s.dormant.contains(root) {
            s.dormant.join(away.filter(|p| p != root.as_path()));
        } else {
            s.dormant.join(away);
        }
    }
    for root in &aside {
        // The empty folder now in its place stays; what lay beneath is set aside.
        let here = s.tree.dirs.get(root);
        let away = s.tree.dirs.split_off(root);
        s.dormant.join(away.filter(|p| p != root.as_path()));
        if let Some(here) = here {
            s.tree.dirs.insert(here);
        }
    }
    // The file lists each folder after the one that holds it. A folder
    // whose parent is missing has nothing leading to it and is dropped.
    s.tree.dirs.drop_orphans(roots);
    let unread = unread
        .iter()
        .filter(|p| roots.iter().any(|root| p.starts_with(root)));
    for path in roots.iter().chain(unread.filter(|p| settings.allows(p))) {
        if !s.tree.dirs.contains(path) {
            s.pending.push(0, path.clone());
        }
    }
    s.restored = !s.tree.dirs.is_empty();
    // A listing saved under other exclusions is read under the current ones.
    for parent in forced {
        if s.tree.dirs.contains(parent) {
            s.list(parent.clone());
        }
    }
    // A saved position continues exactly where the last run stopped when
    // the same journal still holds every record since. Then nothing on the
    // volume needs to be visited beyond the changes themselves.
    let resume = s.journal.and_then(|(id, _)| {
        let held: Vec<_> = roots
            .iter()
            .filter(|r| s.tree.dirs.contains(r))
            .map(|r| cursors.iter().find(|c| c.root == *r && c.journal == id))
            .collect::<Option<_>>()?;
        let from = held.iter().map(|c| c.next).min()?;
        volume.as_ref()?.holds(id, from).then_some(from)
    });
    let mut catching = false;
    s.guard(roots);
    if let (Some(from), Some((id, _))) = (resume, s.journal) {
        s.journal = Some((id, from));
        (s.proven, s.safe) = (true, Some(from));
        catching = true;
        // The journal has nothing on a listing that was not to be trusted
        // when it was saved. Those are read again.
        for path in s.tree.dirs.undated() {
            s.list(path);
        }
        // A journal knows only what Windows wrote. Another system that
        // mounts the volume keeps none. Where looking costs no seek, each
        // folder's time is still compared in the background, so that such
        // changes surface as well.
        if threads > 1 {
            s.about = roots.to_vec();
            s.order = s.tree.dirs.disk_order(RECORD, roots);
            (s.verified, s.checking) = (s.order.len(), true);
        }
    } else if s.tree.dirs.any_stale() {
        s.distrust();
    }
    // Reading the file table costs the same however little of it is wanted.
    // A whole volume is read that way at once, and anything else only when
    // a scan has not finished by itself within a few seconds. Counts the
    // two readings. Neither follows a resumed journal, nor helps a saved
    // index without one, whose folders are compared with the disk regardless.
    let mut tabled = if catching || (s.restored && s.journal.is_none()) {
        2
    } else {
        0
    };
    let mut started = None;

    // `show` asks for the results to be published and `changed` also for the
    // saved index to be written. Restored results are shown without either.
    let mut show = s.restored;
    let mut changed = false;
    let mut reported = true;
    let mut last = Instant::now()
        .checked_sub(PROGRESS)
        .unwrap_or_else(Instant::now);
    // How often results were shown at once since the last quiet moment.
    let mut quick = 0;
    let mut polled = Instant::now();
    // How often in a row the journal could not be read.
    let mut tries = 0;
    // What changes may still take, and when to read on after a pass.
    let mut allowance = Allowance::new(hub.short.clone());
    let mut reading = Instant::now();
    let mut told = s.journal.map_or(0, |j| j.1);
    // Folders the journal reports a change in, by file reference.
    let mut dirty = HashSet::new();
    // How far the changes are known to be saved.
    let mut kept = 0;
    let mut looked = Instant::now();
    // Enough folders to keep every thread busy between two looks at
    // what else has happened.
    let width = if threads > 1 { threads * 128 } else { 1 };
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let there = roots.iter().any(|root| s.tree.dirs.contains(root));
        if s.hold.is_none() && s.asked != there {
            s.asked = there;
            s.hold = roots
                .iter()
                .find(|root| s.tree.dirs.contains(root))
                .and_then(|root| Hold::on(root));
        }
        if let Some(hold) = &mut s.hold {
            let (leaving, gone) = (hold.leaving(), hold.gone());
            let back = !leaving && !gone && !hold.open();
            if back {
                hold.reopen();
            } else if gone || hold.open() && hold.asked() {
                s.let_go(&mut volume);
                (changed, catching, tries) = (true, false, 0);
            }
            if gone {
                (s.hold, s.asked) = (None, false);
            }
            // It is there again, or another one is already.
            if back || gone {
                looked = Instant::now().checked_sub(LOOK).unwrap_or(looked);
            }
        }
        let waiting = before.is_some_and(|b| !b.load(Ordering::Relaxed));
        // A scan ends once every folder there was has been read. What is
        // reported or found meanwhile is taken in beside it and after it, or
        // it would never end where something always changes.
        let working =
            catching || !s.pending.waiting.is_empty() || (s.swept < s.order.len() && !s.checking);
        let scanning = working && !s.settled;
        if !working {
            if !s.settled {
                let count = s.tree.dirs.len();
                trace(|| format!("{roots:?}: settled with {count} folders"));
            }
            s.settled = true;
            tabled = 2;
            // Names are right from here. Whoever shares this disk need not
            // wait for the background pass as well.
            done.store(true, Ordering::Relaxed);
            if !s.owed.is_empty()
                && !waiting
                && s.swept >= s.order.len()
                && Instant::now() >= s.resting
            {
                s.recheck();
            }
        }
        let sweeping = s.swept < s.order.len();
        let unread = !s.found.is_empty();
        let busy = working || sweeping || unread;
        if !busy && !s.lost && s.verified >= s.order.len() && !s.proven {
            // Nothing is left unchecked. From here a journal position is
            // enough to resume.
            s.proven = true;
            changed |= s.journal.is_some();
        }
        if s.proven && !working && !unread {
            // Folders reported to have changed but not listed yet hold the
            // position back to before they did.
            let from = s.changes.from();
            s.safe = s.journal.map(|j| from.map_or(j.1, |from| from.min(j.1)));
        }
        // The names of changes that were saved are let go of here at the next
        // showing. After a first scan they are every folder there is, which
        // is worth a showing of its own.
        let written = hub.saved[index].0.load(Ordering::Relaxed);
        if written != kept {
            kept = written;
            show |= s.tree.dirs.saved(written) >= 4096;
        }
        // A change in how many folders go without a watch is news for the
        // footer, even when nothing else has changed.
        // Nor when all that came or went is a name it cannot show, or a drive
        // that was away has been compared.
        let news = (s.unwatched(), s.tree.skipped(), s.checking().count());
        if news != (s.unwatched, s.skipped, s.checked) {
            (s.unwatched, s.skipped, s.checked) = news;
            show = true;
        }
        // Publish before waiting, so restored results show at once and a
        // finished scan is never held back behind a quiet filesystem.
        let since = last.elapsed();
        if since >= PROGRESS * 5 {
            quick = 0;
        }
        // A pass in the background does not hold back what changed meanwhile.
        let now = since >= PROGRESS || (!working && !unread && quick < QUICK);
        if ((show || changed) && now) || scanning != reported {
            let began = Instant::now();
            s.tree
                .dirs
                .saved(hub.saved[index].0.load(Ordering::Relaxed));
            s.dormant.saved(hub.saved[index].1.load(Ordering::Relaxed));
            hub.update(index, s.part(scanning, changed));
            if changed {
                told = s.journal.map_or(0, |j| j.1);
            }
            (show, changed) = (false, false);
            reported = scanning;
            last = Instant::now();
            quick += 1;
            if s.settled {
                allowance.spend(last - began, last);
            }
        }

        if !waiting {
            started.get_or_insert_with(Instant::now);
        }
        if tabled < 2
            && (tabled == 0 || started.is_some_and(|at| at.elapsed() >= PATIENCE))
            && let Some(v) = volume.as_mut().filter(|_| !waiting)
        {
            // What the journal holds from before the table was read has
            // still to be taken in.
            if s.survey(v, tabled == 0) {
                (changed, catching) = (true, s.journal.is_some());
            }
            tabled += 1;
        }

        // Without any time left for changes they wait where they are told.
        // What is lost there is made up for by the pass that follows.
        let short = allowance.wait(Instant::now());
        // Wait until there is something to do. A journal is looked at every
        // TICK, and at once when a launch or a scan is to be caught up.
        let now = Instant::now();
        let until = |at: Instant| at.saturating_duration_since(now);
        let poll = match catching && tries == 0 {
            true => Duration::ZERO,
            false => until(polled + TICK).max(short),
        };
        let mut pause = if waiting { TICK / 10 } else { TICK };
        if s.journal.is_some() {
            pause = pause.min(poll);
        }
        if !waiting {
            let sweeping = s.swept < s.order.len() && !s.checking;
            if !s.pending.waiting.is_empty() || !s.found.new.waiting.is_empty() || sweeping {
                pause = Duration::ZERO;
            } else if s.swept.min(s.verified) < s.order.len() {
                pause = pause.min(until(reading));
            }
            if !s.owed.is_empty() && s.swept >= s.order.len() {
                pause = pause.min(until(s.resting));
            }
            if show || changed {
                pause = pause.min(until(last + PROGRESS));
            }
        }
        let next = match !s.found.again.waiting.is_empty() && !waiting {
            true => Some(Duration::ZERO),
            false => s.changes.next(now),
        };
        if let Some(next) = next {
            pause = pause.min(next.max(short));
        }
        let mut heard = vec![];
        let mut cost = Duration::ZERO;
        if short.is_zero() {
            heard = watch::heard(&mut s.tree.watcher, pause);
        } else {
            std::thread::sleep(pause.min(short));
        }
        if !pause.is_zero() && !sweeping && !heard.is_empty() {
            // Let a burst of changes finish, then take it in as one. Keep
            // reading meanwhile so the kernel's queue cannot overflow.
            let until = Instant::now() + Duration::from_millis(125);
            while let Some(left) = until.checked_duration_since(Instant::now())
                && !left.is_zero()
            {
                std::thread::sleep(left.min(Duration::from_millis(5)));
                let began = Instant::now();
                heard.extend(watch::heard(&mut s.tree.watcher, Duration::ZERO));
                cost += began.elapsed();
            }
        }
        #[cfg(test)]
        if tests::lost(roots) {
            s.lose();
        }
        #[cfg(test)]
        heard.extend(drives::late(roots).map(|root| watch::Change::At(root, true)));
        let began = Instant::now();
        // Catching up is part of a scan, and takes what it takes.
        let caught = catching;
        for change in heard {
            match change {
                watch::Change::At(path, named) => changed |= s.note(path, named),
                watch::Change::Mount(path) => {
                    changed |= s.mounted(path, &mut volume, &mut catching);
                }
                watch::Change::Lost => s.lose(),
            }
        }
        if s.settled && !s.again.is_empty() {
            changed |= s.look(&mut volume, &mut catching);
        }
        if let (Some(v), Some((id, from))) = (&mut volume, s.journal)
            && (catching && tries == 0 || short.is_zero() && polled.elapsed() >= TICK)
        {
            polled = Instant::now();
            let dirs = &s.tree.dirs;
            // A record names the folder a name changed in, and what changed.
            // The latter matters when it is itself a folder, such as a root
            // that was renamed away.
            let mut known = |c: ntfs::Change| {
                let known = |id: &u64| dirs.ids() && dirs.has_id(*id);
                dirty.extend([c.parent, c.id].into_iter().filter(known));
            };
            // Take every record there is by now: days of them on a launch
            // that resumes, a handful after that.
            let (to, read) = match v.journal() {
                Some((same, until)) if same == id => {
                    ntfs::follow(from, until, stop, |from| {
                        // An eject waits for this, however much there is to read.
                        match eject::leaving(&roots[0]) {
                            true => Err(io::ErrorKind::Interrupted.into()),
                            false => v.changes(id, from, &mut known),
                        }
                    })
                }
                _ => (from, false),
            };
            s.journal = Some((id, to));
            // List each changed folder once, however many records named it.
            for id in dirty.drain() {
                match s.tree.dirs.by_id(id) {
                    Some(path) if catching => s.pending.push(id, path),
                    Some(path) => s.changes.whole(&path, from),
                    None => {}
                }
            }
            if read {
                if catching {
                    trace(|| {
                        let (bytes, folders) = (to - from, s.pending.waiting.len());
                        format!(
                            "{roots:?}: caught up {bytes} bytes of journal, {folders} folders to list again"
                        )
                    });
                }
                (tries, catching) = (0, false);
                // Keep the saved position within reach of the journal even
                // when nothing in the index itself has changed.
                changed |= !working && to - told > 8 << 20;
            } else {
                // It may answer the next time, or once it is opened again.
                // One that outran us or was made anew goes on from here.
                tries += 1;
                let again = Volume::open(&roots[0]);
                let now = again.as_ref().and_then(Volume::journal);
                let holds = again.as_ref().is_some_and(|v| v.holds(id, to));
                let next = ntfs::mend(tries, (id, to), now, holds);
                trace(|| format!("{roots:?}: journal not read, {tries} in a row: {next:?}"));
                match next {
                    Mend::Again => volume = again.or(volume),
                    Mend::Anew(id, next) => (volume, s.journal) = (again, Some((id, next))),
                    Mend::Without => {
                        // Fall back to watching.
                        (volume, s.journal, tries) = (None, None, 0);
                        s.tree.dirs.drop_ids();
                        s.tree.watcher = Watcher::new();
                        s.tree.watch_failed = s.tree.watcher.is_none();
                        s.guard(roots);
                    }
                }
                if next != Mend::Again {
                    // Either way every folder has to be compared with the
                    // disk. A launch has nothing yet that was.
                    if std::mem::take(&mut catching) {
                        s.distrust();
                    } else {
                        s.lose();
                    }
                }
            }
        }
        s.look_at_shown(&hub.shown);
        if short.is_zero() {
            changed |= s.take_changes(width);
            if !waiting && !s.found.again.waiting.is_empty() {
                let batch = s.found.again.batch(width);
                changed |= s.read(batch, Why::Look);
            }
            if !caught {
                let now = Instant::now();
                allowance.spend(cost + (now - began), now);
            }
        }
        if waiting {
            continue;
        }
        if !s.found.new.waiting.is_empty() {
            let batch = s.found.new.batch(width);
            changed |= s.read(batch, Why::Look);
        }
        let working = working || catching || !s.settled;
        if !working && s.swept >= s.order.len() && looked.elapsed() >= LOOK {
            looked = Instant::now();
            s.ask_again();
            changed |= s.look(&mut volume, &mut catching);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if !working
            && s.swept >= s.order.len()
            && !s.owed.iter().any(|r| s.rests.contains_key(r))
            && s.journal.is_none()
        {
            changed |= s.patrol(every);
        }

        let sweeping = s.swept < s.order.len();
        let rested = Instant::now() >= reading;
        if sweeping && (!s.checking || s.pending.waiting.is_empty() && rested) {
            // In the background little is read at a time, by what it takes
            // and not by how many, so that changes are heard meanwhile.
            let began = Instant::now();
            let mut most = match s.checking {
                true if s.recheck => 8,
                true => threads * 8,
                false => width,
            };
            loop {
                let end = s.order.len().min(s.swept + most);
                let batch = s.order[s.swept..end]
                    .iter()
                    .filter_map(|&p| s.tree.dirs.path_at(p))
                    .map(|p| Arc::from(p.as_path()))
                    .collect();
                let why = if s.checking { Why::Check } else { Why::Sweep };
                changed |= s.read(batch, why);
                // Only now, as none of it counts if the drive went meanwhile.
                s.swept = end;
                if !s.checking || end == s.order.len() || began.elapsed() >= SLICE {
                    break;
                }
                most *= 2;
            }
            let took = began.elapsed();
            s.spent(took);
            let ended = s.swept == s.order.len();
            if ended {
                changed |= s.compared();
            }
            if s.checking {
                // At half speed.
                reading = Instant::now() + took;
                if ended {
                    s.checking = false;
                    if s.recheck {
                        let rest = rest(s.took, TIMES, RECHECK);
                        s.resting = Instant::now() + rest;
                        trace(|| {
                            let (took, folders) = (s.took, s.swept);
                            format!(
                                "{roots:?}: checked {folders} folders in {took:.1?}, then {rest:.1?} of rest"
                            )
                        });
                    }
                }
            }
        } else if !s.pending.waiting.is_empty() {
            let batch = s.pending.batch(width);
            changed |= s.read(batch, Why::Scan);
        } else if !sweeping && s.verified < s.order.len() && rested {
            // Sizes and dates of files edited in place while the app was
            // closed, or while changes were lost, are the one thing a
            // folder's time cannot reveal. Read them back at half speed so
            // the disk stays responsive, and slower where changes may go on
            // being lost.
            let began = Instant::now();
            while s.verified < s.order.len() && began.elapsed() < Duration::from_millis(4) {
                let place = s.order[(s.verified + s.offset) % s.order.len()];
                s.verified += 1;
                if let Some(path) = s.tree.dirs.path_at(place)
                    && !s.tree.dirs.fresh_at(place)
                {
                    changed |= s.read(vec![Arc::from(path.as_path())], Why::Look);
                }
            }
            let (took, times) = (began.elapsed(), if s.recheck { TIMES } else { 1 });
            reading = Instant::now() + took * times;
            s.spent(took);
        }
        if s.swept >= s.order.len() && s.verified >= s.order.len() && !s.order.is_empty() {
            s.order = vec![];
            s.tree.dirs.unpin();
            (s.swept, s.verified) = (0, 0);
        }
    }
}

// The locations on one filesystem, which one worker looks after.
struct Group {
    device: Option<u64>,
    // The mechanical disk beneath, if it is one.
    spindle: Option<u64>,
    roots: Vec<PathBuf>,
    // The saved copy's folders here, and the changes logged after it.
    saved: Vec<Run>,
}

const SAVE_SCANNING: Duration = Duration::from_secs(5 * 60);
const TIDY: Duration = Duration::from_secs(3);
const SAVE_SETTLED: Duration = Duration::from_secs(30 * 60);

/// The spelling a folder is known by: links resolved and, on Windows, the
/// letter case and long names the disk holds. A folder that cannot be
/// resolved, or that would turn into a path on another drive, keeps the
/// spelling it was given.
pub fn real(path: &Path) -> PathBuf {
    let Ok(found) = fs::canonicalize(path) else {
        return path.to_owned();
    };
    if cfg!(windows) {
        let text = found.to_string_lossy();
        let Some(plain) = text.strip_prefix(r"\\?\") else {
            return found;
        };
        let drive = |p: &str| p.get(..2).map(str::to_ascii_lowercase);
        let given = path.to_string_lossy();
        if plain.as_bytes().get(1) == Some(&b':') && drive(plain) == drive(&given) {
            return PathBuf::from(plain);
        }
        return path.to_owned();
    }
    found
}

/// Index `settings.roots` and keep the index current until `stop` is set.
/// With a `cache` file the previous index is searchable immediately and only
/// what changed since is read from disk.
pub fn run(
    mut settings: Settings,
    cache: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    publish: impl Fn(Arc<Snapshot>) + Sync,
) {
    // A location inside another is already covered by it. Listed twice, its
    // folders would be read twice and found twice.
    // A folder is known by one spelling, so it cannot be held twice.
    trace(|| "started".into());
    let mut own = own_folders();
    own.extend(settings.excluded.iter().filter(|p| !is_pattern(p)).cloned());
    settings = settings.spelled();
    let mut roots = std::mem::take(&mut settings.roots);
    roots.sort();
    roots.dedup();
    let outermost = |root: &&PathBuf| !roots.iter().any(|r| r != *root && root.starts_with(r));
    settings.roots = roots.iter().filter(outermost).cloned().collect();
    for folder in own {
        settings.leave_out(folder);
    }
    // Only the program holding the index file writes it. Others start from
    // it and keep their changes to themselves. The claim comes first, so
    // nobody else can write between reading the file and adding to it.
    let _lock = cache.as_deref().and_then(|path| store::claim(path).ok());
    let mut saved = cache
        .as_deref()
        .and_then(|path| store::load(path, settings.hidden))
        .unwrap_or_default();
    let mut ledger = std::mem::take(&mut saved.ledger);
    let cache = cache.filter(|_| _lock.is_some());
    // A file read under other locations or exclusions names folders these
    // settings do not cover, until it is written again.
    let mut owed = saved.roots != settings.roots || saved.excluded != settings.excluded;
    if !saved.covered(&settings) {
        let mut judge = rules::Judge::new(&settings);
        saved.run = saved.run.filter(|p| judge.allows(p));
        for run in &mut saved.extra {
            *run = run.filter(|p| judge.allows(p));
        }
    }
    // The folders that stay still list what a pattern now leaves out. What
    // one left out that is gone since can be anywhere, so then every folder
    // is read again, and shown as it was saved until then.
    let gone = |a: &[PathBuf], b: &[PathBuf]| a.iter().any(|p| is_pattern(p) && !b.contains(p));
    let again = gone(&saved.excluded, &settings.excluded);
    if again || gone(&settings.excluded, &saved.excluded) {
        saved.run = rules::fit(&saved.run, &settings, again);
        for run in &mut saved.extra {
            *run = rules::fit(run, &settings, again);
        }
    }
    if again {
        // A journal has nothing on what did not change.
        saved.cursors.clear();
    }
    // A folder listed under different exclusions has to be listed again.
    // Patterns are seen to above. Without its time a listing is not trusted
    // by the next launch either, should this one end before it was read.
    let forced: Vec<PathBuf> = saved
        .excluded
        .iter()
        .filter(|p| !settings.excluded.contains(p))
        .chain(
            settings
                .excluded
                .iter()
                .filter(|p| !saved.excluded.contains(p)),
        )
        .filter(|p| !is_pattern(p))
        .filter_map(|p| p.parent().map(Path::to_owned))
        .collect();
    let doubt = |run: &Run| {
        if !forced.iter().any(|p| run.find_path(p).is_some()) {
            return run.clone();
        }
        run.rewrite(|f, path| {
            let mut dir = forced
                .iter()
                .any(|p| p == path)
                .then(|| f.block.directory(f.index))?;
            dir.stamp = 0;
            Some(dir)
        })
    };
    saved.run = doubt(&saved.run);
    for run in &mut saved.extra {
        *run = doubt(run);
    }
    // Which filesystem and disk a location is on can take long to learn
    // from a sleeping drive or a server that has gone. Each is asked on a
    // thread of its own and given only so long to answer.
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, root) in settings.roots.iter().cloned().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || tx.send((i, system::device(&root), system::spindle(&root))));
    }
    drop(tx);
    let mut places = vec![(None, None); settings.roots.len()];
    let until = Instant::now() + PATIENCE;
    while let Ok((i, device, spindle)) = rx.recv_timeout(until - Instant::now()) {
        places[i] = (device, spindle);
    }
    // One worker per filesystem: separate disks are read side by side and a
    // slow or sleeping drive never holds up another.
    let mut groups: Vec<Group> = vec![];
    trace(|| format!("disks known: {places:?}"));
    for (root, (device, spindle)) in settings.roots.iter().zip(places) {
        match groups
            .iter_mut()
            .find(|g| device.is_some() && g.device == device)
        {
            Some(group) => group.roots.push(root.clone()),
            None => groups.push(Group {
                device,
                spindle,
                roots: vec![root.clone()],
                saved: vec![],
            }),
        }
    }
    // Each location's saved folders are a range of the saved ones.
    let roots: Vec<Vec<PathBuf>> = groups.iter().map(|g| g.roots.clone()).collect();
    let runs =
        std::iter::once(std::mem::take(&mut saved.run)).chain(std::mem::take(&mut saved.extra));
    for run in runs {
        for (group, share) in groups.iter_mut().zip(run.split(&roots)) {
            group.saved.push(share);
        }
    }
    // Loading freed many small pieces across threads. Hand them back, so
    // the app holds what the index takes and no more.
    system::hand_back();
    // Until its worker has looked, what was saved of a location is set aside:
    // not shown, but in every file written meanwhile.
    let parts: Vec<Part> = groups
        .iter()
        .map(|group| Part {
            touched: false,
            view: View::default(),
            scanning: true,
            unread: false,
            skipped: 0,
            missing: false,
            watch_failed: false,
            unwatched: 0,
            restored: false,
            checking: vec![],
            cursors: (saved.cursors.iter())
                .filter(|c| group.roots.contains(&c.root))
                .cloned()
                .collect(),
            parked: View::of_runs(group.saved.clone()),
        })
        .collect();
    let sizes = Arc::default();
    let shown = Arc::default();
    let first = together(&parts, &sizes, &shown);
    let hub = Hub {
        short: Arc::default(),
        sizes,
        shown,
        saved: groups
            .iter()
            .map(|_| (AtomicU64::new(0), AtomicU64::new(0)))
            .collect(),
        publish,
        state: Mutex::new((parts, first, 0)),
    };
    if groups.is_empty() {
        (hub.publish)(Arc::default());
    }
    // Volumes that share a mechanical disk take turns instead of dragging
    // its heads back and forth between them.
    let spindles: Vec<_> = groups.iter().map(|g| g.spindle).collect();
    let cores = system::cores();
    let done: Vec<_> = groups.iter().map(|_| AtomicBool::new(false)).collect();
    std::thread::scope(|scope| {
        for (i, group) in groups.iter_mut().enumerate() {
            let before = (0..i)
                .rev()
                .find(|&j| spindles[i].is_some() && spindles[j] == spindles[i])
                .map(|j| &done[j]);
            let (dirs, roots) = (std::mem::take(&mut group.saved), &*group.roots);
            let (hub, done, settings, stop) = (&hub, &done[i], &settings, &*stop);
            let (cursors, unread, forced) = (&saved.cursors, &saved.unread, &forced);
            let threads = if spindles[i].is_some() { 1 } else { cores };
            scope.spawn(move || {
                shard(
                    i, roots, dirs, cursors, unread, forced, settings, stop, hub, before, done,
                    threads,
                )
            });
        }
        // Write the index when the first scan settles and now and then after,
        // so that a crash or a long scan costs minutes of work, not all of it.
        // A scan under way is written only once it has run that long: a
        // moment's work on one changed folder is not a scan. `owed` is set
        // while the file still holds what the settings no longer cover.
        let (mut written, mut since, mut first, mut failed) = (0, Instant::now(), true, false);
        let (mut began, mut positions) = (Some(Instant::now()), 0);
        // A scan and a save leave many small pieces of memory behind, on a
        // first scan as much as the index itself. They are handed back a
        // moment later, once whoever shows results has let go of the index
        // as it was before.
        let mut littered = false;
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(TICK / 2);
            if littered && since.elapsed() >= TIDY {
                littered = false;
                system::hand_back();
            }
            let Some(path) = &cache else {
                continue;
            };
            let (snapshot, revision) = {
                let state = hub.state.lock().unwrap();
                (state.1.clone(), state.2)
            };
            began = began.filter(|_| snapshot.scanning);
            if snapshot.scanning && began.is_none() {
                began = Some(Instant::now());
            }
            let due = match began {
                Some(at) => at.elapsed().min(since.elapsed()) >= SAVE_SCANNING,
                // A write that failed is tried again later, not at once.
                None if failed => since.elapsed() >= SAVE_SCANNING,
                // A journal position that was not in the file before spares
                // the next launch a look at every folder.
                None => {
                    first || snapshot.cursors.len() > positions || since.elapsed() >= SAVE_SETTLED
                }
            };
            if !due || (revision == written && !owed) {
                continue;
            }
            failed = ledger.save(path, &settings, &snapshot, &stop).is_err();
            since = Instant::now();
            littered = !snapshot.scanning;
            if !failed {
                // What is written need not be logged any more.
                for (i, (view, parked)) in snapshot.views.iter().zip(&snapshot.parked).enumerate() {
                    hub.saved[i].0.store(view.seq, Ordering::Relaxed);
                    hub.saved[i].1.store(parked.seq, Ordering::Relaxed);
                }
                (written, positions) = (revision, snapshot.cursors.len());
                first &= snapshot.scanning;
                owed &= snapshot.scanning;
            }
        }
        // One last write on the way out, so that the next launch starts
        // from where this one stopped, even part of the way through a scan.
        let state = hub.state.lock().unwrap();
        if let Some(path) = cache.as_ref().filter(|_| state.2 != written || owed) {
            let _ = ledger.save(path, &settings, &state.1, &AtomicBool::new(false));
        }
    });
}

#[cfg(test)]
mod drives;

#[cfg(all(test, unix))]
#[test]
fn a_file_deleted_while_it_is_listed_is_not_passed_over() {
    let root = std::env::temp_dir().join(format!("bit-raced-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("brief.txt"), b"1").unwrap();
    let file = fs::read_dir(&root).unwrap().next().unwrap().unwrap();
    fs::remove_dir_all(&root).unwrap();
    let settings = Settings {
        roots: vec![root.clone()],
        hidden: true,
        excluded: vec![],
    };
    let (mut dir, mut skipped) = (Directory::new(Arc::from(root.as_path())), 0);
    let leaves = settings.leaves(&root);
    assert!(!add(&mut dir, &file, &leaves, &settings, &mut skipped));
    assert_eq!((skipped, dir.entries.len()), (0, 0));
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reading a folder beneath one of this name takes as long as on a slow
    // disk or a share, however many are read at once.
    const SLOW: &str = "bit-slow-";
    pub fn slow(path: &Path) {
        if path.to_string_lossy().contains(SLOW) {
            std::thread::sleep(Duration::from_micros(2000) * system::cores() as u32);
        }
    }

    // Changes are lost once when this file stands beside such a location.
    pub fn lost(roots: &[PathBuf]) -> bool {
        roots.iter().any(|r| {
            r.to_string_lossy().contains(SLOW) && fs::remove_file(r.with_file_name("lost")).is_ok()
        })
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{tag}{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(real(&path))
        }
        fn grow(&self, name: &str, folders: usize) {
            for i in 0..folders {
                fs::create_dir_all(self.0.join(format!("{name}/{}/{i}", i / 50))).unwrap();
            }
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // Index `root` while `scene` runs, which can look at the latest state.
    fn indexed(root: PathBuf, scene: impl FnOnce(&dyn Fn() -> Arc<Snapshot>)) {
        // The share of watches is one for the whole program.
        #[cfg(target_os = "linux")]
        let _alone = watch::ALONE.lock();
        let last = Mutex::new(Arc::new(Snapshot {
            scanning: true,
            ..Snapshot::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let settings = Settings {
            roots: vec![root],
            hidden: true,
            excluded: vec![],
        };
        // Ends the index also when the scene fails.
        struct End(Arc<AtomicBool>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        std::thread::scope(|threads| {
            let _end = End(stop.clone());
            threads.spawn(|| run(settings, None, stop.clone(), |s| *last.lock().unwrap() = s));
            scene(&|| last.lock().unwrap().clone());
        });
    }

    fn until(what: &str, secs: u64, done: impl Fn() -> bool) -> Duration {
        let began = Instant::now();
        while !done() {
            let late = began.elapsed().as_secs() >= secs;
            assert!(!late, "{what} took over {secs} s");
            std::thread::sleep(Duration::from_millis(5));
        }
        began.elapsed()
    }

    // With a file number for each folder, as a change journal needs.
    fn tree() -> Tree {
        Tree {
            dirs: Folders::with_ids(true),
            watcher: None,
            skipped: HashMap::new(),
            surveyed: HashMap::new(),
            watch_failed: false,
            home: None,
            dated: Mutex::default(),
        }
    }

    #[test]
    fn a_folder_seen_at_two_places_is_kept_at_one() {
        let tmp = Temp::new("bit-twin-");
        let (first, second) = (tmp.0.join("first"), tmp.0.join("second"));
        for path in [&first, &second] {
            fs::create_dir_all(path.join("below")).unwrap();
        }
        let id = system::stamp(&first).unwrap().id;
        let settings = Settings {
            roots: vec![tmp.0.clone()],
            hidden: true,
            excluded: vec![],
        };
        let mut tree = tree();
        // Both paths list the same folder. Returns what is to be read next.
        let mut read = |path: &Path| {
            let mut dir = Directory::new(Arc::from(path));
            dir.id = id;
            dir.push("below", true, 0, 0);
            let (mut next, loaded) = (vec![], Loaded::Read(Ok((dir, vec![0])), 0));
            let mut push = |_, path| next.push(path);
            let had = tree.dirs.contains(path);
            tree.apply(Arc::from(path), had, None, loaded, &mut push, &settings);
            let held = [&first, &second].map(|p| tree.dirs.contains(p));
            (held, next)
        };
        assert_eq!(read(&first), ([true, false], vec![first.join("below")]));
        for _ in 0..3 {
            assert_eq!(read(&second), ([true, false], vec![]));
        }
        // Moved for good, it is held where it is now.
        fs::remove_dir_all(&first).unwrap();
        let (held, next) = read(&second);
        assert_eq!(held, [false, true]);
        assert!(next.contains(&second.join("below")));
    }

    #[test]
    fn what_is_found_again_waits_for_its_turn() {
        let mut found = Found::default();
        for _ in 0..3 {
            found.push(0, "a".into());
        }
        found.push(0, "b".into());
        let count = |q: &Queue| q.waiting.len();
        assert_eq!((count(&found.new), count(&found.again)), (2, 2));
        found.since = Instant::now().checked_sub(MOST);
        if found.since.is_some() {
            found.push(0, "a".into());
            assert_eq!((count(&found.new), count(&found.again)), (3, 2));
        }
    }

    // A folder redirected by Windows has another name than the one given, as
    // one reached through a link has.
    #[cfg(unix)]
    #[test]
    fn an_excluded_folder_is_left_out_under_both_its_names() {
        let tmp = Temp::new("bit-names-");
        let (link, target) = (tmp.0.join("link"), tmp.0.join("target"));
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut settings = Settings {
            roots: vec![tmp.0.clone()],
            hidden: true,
            excluded: vec![],
        };
        settings.leave_out(link.clone());
        settings.leave_out(target.clone());
        settings.leave_out(tmp.0.clone());
        assert_eq!(settings.excluded, [link, target]);
    }

    #[test]
    fn a_location_that_turns_up_later_is_scanned() {
        let tmp = Temp::new("bit-slow-late-");
        tmp.grow("away", 300);
        let root = tmp.0.join("drive");
        indexed(root.clone(), |now| {
            until("a scan of nothing", 20, || !now().scanning);
            fs::rename(tmp.0.join("away"), &root).unwrap();
            until("the location", 20, || now().count > 0);
            assert!(now().scanning, "half read and shown as if it were done");
            until("its scan", 20, || !now().scanning);
            assert_eq!(now().count, 306);
        });
    }

    // As fast as a first scan of it on the same machine, which takes seven
    // seconds or more. With no more than the share of time that changes get it
    // takes over twice as long.
    #[test]
    fn a_large_folder_moved_in_is_read_at_full_speed() {
        let tmp = Temp::new("bit-slow-moved-");
        tmp.grow("away", 3450);
        let root = tmp.0.join("tree");
        fs::create_dir(&root).unwrap();
        let mut first = Duration::ZERO;
        indexed(tmp.0.join("away"), |now| {
            first = until("a first scan", 60, || !now().scanning);
            assert_eq!(now().count, 3519);
        });
        indexed(root.clone(), |now| {
            until("a scan of nothing", 20, || !now().scanning);
            fs::rename(tmp.0.join("away"), root.join("moved")).unwrap();
            let took = until("the folder", 60, || now().count == 3520 && !now().unread);
            assert!(
                took < first.mul_f64(1.6),
                "{took:.1?}, {first:.1?} at first"
            );
        });
    }

    #[test]
    fn a_change_shows_while_lost_ones_are_made_up_for() {
        let tmp = Temp::new("bit-slow-lost-");
        tmp.grow("tree", 1000);
        let root = tmp.0.join("tree");
        indexed(root.clone(), |now| {
            until("the scan", 30, || !now().scanning);
            fs::write(tmp.0.join("lost"), "").unwrap();
            until("the loss", 10, || !tmp.0.join("lost").exists());
            let mut waits = vec![];
            for i in 0..5 {
                std::thread::sleep(Duration::from_millis(150));
                fs::write(root.join(format!("{i}.txt")), "1").unwrap();
                let shown = until("a new file", 20, || now().count == 1021 + i);
                waits.push(shown);
            }
            // A disk that stalls once makes the folder rest once.
            waits.sort_unstable();
            assert!(waits[3].as_secs_f64() < 1.2, "{waits:.1?}");
        });
    }
}
