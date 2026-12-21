use crate::{
    folders::{Block, Folder, Needs, Paths, order},
    index::{Entry, Kind, Snapshot},
};
use memchr::memmem::Finder;
use std::{
    cmp::Ordering,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Sort {
    #[default]
    Best,
    Name,
    Location,
    Modified,
    Size,
}

#[derive(Clone, PartialEq)]
pub struct Query {
    pub text: String,
    pub kind: Option<Kind>,
    pub scope: Option<PathBuf>,
    /// When not empty, only these folders and what lies inside them. Used
    /// to hold a caller such as an assistant to the folders it may see.
    pub within: Vec<PathBuf>,
    pub sort: Sort,
    pub descending: bool,
    pub limit: usize,
}

pub const PAGE: usize = 2000;

impl Default for Query {
    fn default() -> Self {
        Self {
            text: String::new(),
            kind: None,
            scope: None,
            within: vec![],
            sort: Sort::Best,
            descending: false,
            limit: PAGE,
        }
    }
}

enum Field {
    Name(Finder<'static>),
    Path(Finder<'static>),
    Extension(Vec<String>),
    Size(Ordering, u64),
    Date(i64, i64),
    Regex(crate::regex::Regex),
    // Text inside the file: its ASCII letters lowered, the same as UTF-16
    // spells it, and, where it has other letters, folded as names are.
    Content(Vec<u8>, Vec<u8>, Option<String>),
    // A pattern that does not compile matches nothing.
    Nothing,
}

// Files larger than this are not read for their contents.
const CONTENT_LIMIT: u64 = 64 << 20;

// Whether the file at `path` holds `needle`, with ASCII letters in any case.
// Only a regular file is read, never a link, pipe or device: a pipe or
// device can block a read for ever, and a link can lead out of the folders
// a search may see. Read a piece at a time, so a large file costs no more
// memory than a small one, and given up as soon as `cancel` says.
fn holds(
    path: &Path,
    (needle, wide, folded): (&[u8], &[u8], Option<&str>),
    cancel: &dyn Fn() -> bool,
) -> bool {
    use std::io::Read;
    let Ok(before) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !before.is_file() || before.len() > CONTENT_LIMIT {
        return false;
    }
    // A file kept only in the cloud, such as an iCloud Drive, Dropbox or
    // OneDrive placeholder, would be downloaded by reading it.
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const SF_DATALESS: u32 = 0x4000_0000;
        if before.st_flags() & SF_DATALESS != 0 {
            return false;
        }
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        // Not through a link swapped in since, and never waiting on a pipe.
        const NOFOLLOW: i32 = if cfg!(target_os = "macos") {
            0x100
        } else {
            0o400000
        };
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
    if !now.is_file() || now.len() > CONTENT_LIMIT {
        return false;
    }
    if let Some(folded) = folded {
        return holds_text(&mut file, folded, cancel);
    }
    let mut buffer = vec![0_u8; 1 << 16];
    let mut kept = 0;
    // How far into the file the buffer starts, for UTF-16 alignment.
    let mut offset = 0_u64;
    let mut wider = None;
    loop {
        if cancel() {
            return false;
        }
        let Ok(n) = file.read(&mut buffer[kept..]) else {
            return false;
        };
        // At the end, the tail kept from the last piece is looked at once
        // more, for a match held back there.
        let last = n == 0;
        if last && kept == 0 {
            return false;
        }
        let end = kept + n;
        // Text saved as UTF-16, as Windows often does, starts with its mark.
        let wide_text = *wider.get_or_insert_with(|| buffer[..end].starts_with(&[0xff, 0xfe]));
        let want = if wide_text { wide } else { needle };
        if wide_text {
            // Only code units whose high byte is nothing are ASCII: lower
            // those alone, so other characters are left as they are.
            let first = kept + ((offset + kept as u64) % 2) as usize;
            for unit in buffer[first..end].chunks_exact_mut(2) {
                if unit[1] == 0 {
                    unit[0].make_ascii_lowercase();
                }
            }
        } else {
            buffer[kept..end].make_ascii_lowercase();
        }
        let mut from = 0;
        while let Some(at) = memchr::memmem::find(&buffer[from..end], want) {
            let at = from + at;
            from = at + 1;
            // In UTF-16, a match starts on a code unit.
            if wide_text && !(offset + at as u64).is_multiple_of(2) {
                continue;
            }
            // A letter a combining accent follows is another letter: e and
            // U+0301 is é, which cafe does not find. Until the next two
            // bytes are read, the match waits in the tail kept below.
            let after = &buffer[at + want.len()..end];
            if after.len() < 2 && !last {
                continue;
            }
            if !accented(needle, after, wide_text) {
                return true;
            }
        }
        if last {
            return false;
        }
        // A match may straddle two pieces: keep the tail of this one, with
        // a byte or two more for an accent after it, an even number of
        // bytes for UTF-16, already lowered.
        let mut keep = (want.len() + 1).min(end);
        if wide_text && keep % 2 == 1 && keep < end {
            keep += 1;
        }
        buffer.copy_within(end - keep..end, 0);
        offset += (end - keep) as u64;
        kept = keep;
        if kept == buffer.len() {
            return false;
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

// The same for text with letters beyond ASCII: each piece of the file is
// decoded, as UTF-16 where it starts with that mark and as UTF-8 otherwise,
// and folded in case and composed, so é finds É, and finds é written as e
// and a combining accent. Slower, so used only for such text.
fn holds_text(file: &mut std::fs::File, folded: &str, cancel: &dyn Fn() -> bool) -> bool {
    use std::io::Read;
    let mut raw = vec![0_u8; 1 << 16];
    // Bytes of a character cut off at the end of the last piece.
    let mut pending: Vec<u8> = vec![];
    // The last few characters of text already searched: a match may
    // straddle two pieces. A folded character comes from at most a letter
    // and a few accents, so a match spans no more than four times its own
    // characters.
    let mut carry = String::new();
    let keep = folded.chars().count() * 4;
    let mut wide = None;
    loop {
        if cancel() {
            return false;
        }
        let Ok(n) = file.read(&mut raw) else {
            return false;
        };
        if n == 0 {
            // What was held back from the last piece is searched alone.
            return crate::index::canonical(&carry).contains(folded);
        }
        pending.extend_from_slice(&raw[..n]);
        let wide_text = *wide.get_or_insert_with(|| pending.starts_with(&[0xff, 0xfe]));
        let mut text = std::mem::take(&mut carry);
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
        // which cafe does not find.
        let held = text
            .char_indices()
            .rev()
            .find(|&(_, c)| !('\u{300}'..='\u{36f}').contains(&c))
            .map_or(0, |(i, _)| i);
        if crate::index::canonical(&text[..held]).contains(folded) {
            return true;
        }
        let skip = text.chars().count().saturating_sub(keep);
        let tail = text.char_indices().nth(skip).map_or(text.len(), |(i, _)| i);
        carry = text.split_off(tail.min(held));
    }
}

struct Term {
    field: Field,
    negate: bool,
}

fn parse(text: &str) -> Vec<Term> {
    let mut quoted = false;
    text.split(|c: char| {
        if c == '"' {
            quoted = !quoted;
        }
        c.is_whitespace() && !quoted
    })
    .filter_map(|word| {
        let raw = word.replace('"', "");
        let bare = raw.strip_prefix('-').filter(|w| !w.is_empty());
        let (negated, rest) = (bare.is_some(), bare.unwrap_or(&raw));
        // A pattern keeps its case: \D is not \d.
        if let Some(pattern) = rest
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("regex:"))
            .map(|_| &rest[6..])
        {
            let field = crate::regex::Regex::new(pattern).map_or(Field::Nothing, Field::Regex);
            return Some(Term {
                field,
                negate: negated,
            });
        }
        if let Some(text) = rest
            .get(..8)
            .filter(|p| p.eq_ignore_ascii_case("content:"))
            .map(|_| &rest[8..])
            .filter(|t| !t.is_empty())
        {
            // Lowered as the file's bytes are, ASCII letters alone, so the
            // exact text typed is always found.
            let lower = text.to_ascii_lowercase();
            let wide = lower.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let needle = lower.into_bytes();
            let folded = (!text.is_ascii()).then(|| crate::index::canonical(text));
            return Some(Term {
                field: Field::Content(needle, wide, folded),
                negate: negated,
            });
        }
        let word = crate::index::fold(&raw);
        let negate = word.starts_with('-') && word.len() > 1;
        let word = if negate { &word[1..] } else { &word };
        if word.is_empty() {
            return None;
        }
        let field = if let Some((op, n)) = word.strip_prefix("size:").and_then(crate::filters::size)
        {
            Field::Size(op, n)
        } else if let Some((a, b)) = word.strip_prefix("date:").and_then(crate::filters::date) {
            Field::Date(a, b)
        } else if let Some(ext) = word
            .strip_prefix("ext:")
            .or_else(|| word.strip_prefix("*."))
        {
            Field::Extension(
                ext.split([',', ';'])
                    .map(|s| s.trim_start_matches('.').to_owned())
                    .collect(),
            )
        } else if let Some(path) = word.strip_prefix("path:") {
            Field::Path(Finder::new(path).into_owned())
        } else {
            Field::Name(Finder::new(word).into_owned())
        };
        Some(Term { field, negate })
    })
    .collect()
}

#[derive(Clone, Copy)]
pub struct Hit {
    // The snapshot's block and the entry there.
    dir: u32,
    entry: u32,
    // Where the sort puts it, lower first, as far as one number tells.
    place: u64,
}

// The order a query asks for, over one snapshot.
struct Order<'a> {
    snapshot: &'a Snapshot,
    sort: Sort,
    descending: bool,
}

impl Order<'_> {
    fn place(&self, block: &Block, e: &Entry, rank: u8) -> u64 {
        let place = match self.sort {
            // Newest first among names that match equally well.
            Sort::Best => u64::from(rank) << 62 | (u64::from(u32::MAX) - e.modified() as u64),
            Sort::Modified => e.modified() as u64,
            Sort::Size => u64::from(e.kind() != Kind::Folder) << 63 | e.size(),
            // The first eight bytes order names unless they are equal.
            Sort::Name => {
                let start = e.start as usize;
                let name = &block.names.as_bytes()[start..start + e.len()];
                match name.first_chunk::<8>() {
                    Some(head) => u64::from_be_bytes(*head),
                    None => {
                        let mut head = [0; 8];
                        head[..name.len()].copy_from_slice(name);
                        u64::from_be_bytes(head)
                    }
                }
            }
            Sort::Location => 0,
        };
        if self.descending { !place } else { place }
    }

    // Within a run, blocks and the folders in them are in path order and
    // each folder's entries in name order, so position alone orders by
    // location. Across runs the paths themselves are compared.
    fn by_path(&self, a: &Hit, b: &Hit) -> Ordering {
        let run = |h: &Hit| self.snapshot.shelves[h.dir as usize].run;
        if run(a) == run(b) {
            return (a.dir, a.entry).cmp(&(b.dir, b.entry));
        }
        let (ad, _) = self.snapshot.resolve(*a);
        let (bd, _) = self.snapshot.resolve(*b);
        order(
            ad.path().as_os_str().as_encoded_bytes(),
            bd.path().as_os_str().as_encoded_bytes(),
        )
    }

    fn compare(&self, a: &Hit, b: &Hit) -> Ordering {
        // Times and sizes are told whole by their place.
        if a.place != b.place {
            return a.place.cmp(&b.place);
        }
        let turned = |o: Ordering| if self.descending { o.reverse() } else { o };
        if self.sort == Sort::Location {
            let order = turned(self.by_path(a, b));
            if order != Ordering::Equal {
                return order;
            }
        }
        let (ad, ae) = self.snapshot.resolve(*a);
        let (bd, be) = self.snapshot.resolve(*b);
        let names = ad.folded(ae).cmp(bd.folded(be));
        let names = if self.sort == Sort::Name {
            turned(names)
        } else {
            names
        };
        names
            .then_with(|| self.by_path(a, b))
            .then_with(|| ad.name(ae).cmp(&bd.name(be)))
    }
}

// What one share of the blocks holds: how many hits, the best of them, and
// its blocks with a match, each with how many.
type Share = (usize, Vec<Hit>, Vec<(u32, u32)>);

// The best hits of one share, and how good a hit has to be to matter.
struct Page<'a> {
    order: &'a Order<'a>,
    limit: usize,
    batch: usize,
    hits: Vec<Hit>,
    cutoff: Option<Hit>,
    // The place some share holds `limit` hits at or before: one placed
    // after it is on no page, whichever share finds it.
    bar: &'a AtomicU64,
}

impl Page<'_> {
    // Whether anything placed there can still be on the page.
    fn wants(&self, place: u64) -> bool {
        place <= self.bar.load(Relaxed)
    }

    fn offer(&mut self, hit: Hit) {
        if !self.wants(hit.place)
            || self
                .cutoff
                .as_ref()
                .is_some_and(|end| self.order.compare(&hit, end) != Ordering::Less)
        {
            return;
        }
        self.hits.push(hit);
        // A prefix of k results is sufficient. After every batch discard
        // everything beyond the kth element. The cutoff can only improve,
        // so later candidates behind it never need to enter the buffer.
        if self.hits.len() == self.batch {
            let (_, last, _) = self
                .hits
                .select_nth_unstable_by(self.limit - 1, |a, b| self.order.compare(a, b));
            self.bar.fetch_min(last.place, Relaxed);
            self.cutoff = Some(*last);
            self.hits.truncate(self.limit);
        }
    }

    fn trim(&mut self) {
        trim(&mut self.hits, self.limit, self.order);
    }
}

fn trim(hits: &mut Vec<Hit>, limit: usize, order: &Order<'_>) {
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, |a, b| order.compare(a, b));
        hits.truncate(limit);
    }
}

// A block's folder paths in turn, folded, tested against each path term.
// What a path shares with the one before is neither folded nor searched
// again.
struct Trail<'a> {
    terms: &'a [Term],
    path: Vec<u8>,
    // The path folded, for as long as it is plain ASCII.
    folded: Vec<u8>,
    // Where the first match of each term in `folded` ends.
    ends: Vec<Option<usize>>,
}

impl<'a> Trail<'a> {
    fn new(terms: &'a [Term]) -> Self {
        Self {
            terms,
            path: vec![],
            folded: vec![],
            ends: vec![None; terms.len()],
        }
    }

    // Take the next path in, and whether every term agrees with it.
    fn step(&mut self, walk: &mut Paths<'_>) -> bool {
        let shared = walk.next_into(&mut self.path).min(self.folded.len());
        self.folded.truncate(shared);
        let rest = &self.path[shared..];
        if !rest.is_ascii() {
            self.folded.clear();
            self.ends.fill(None);
            let folded = crate::index::fold(&String::from_utf8_lossy(&self.path));
            return self.terms.iter().all(|t| {
                matches!(&t.field, Field::Path(f) if f.find(folded.as_bytes()).is_some() != t.negate)
            });
        }
        self.folded.extend(rest.iter().map(u8::to_ascii_lowercase));
        let mut all = true;
        for (t, end) in self.terms.iter().zip(&mut self.ends) {
            let Field::Path(f) = &t.field else {
                continue;
            };
            let len = f.needle().len();
            if end.is_none_or(|e| e > shared) {
                // No match lies within what is shared alone.
                let from = (shared + 1).saturating_sub(len.max(1));
                *end = f.find(&self.folded[from..]).map(|at| from + at + len);
            }
            all &= end.is_some() != t.negate;
        }
        all
    }
}

// Whether the name ends in a dot and one of these.
fn extended(name: &[u8], extensions: &[String]) -> bool {
    extensions.iter().any(|x| {
        name.strip_suffix(x.as_bytes())
            .is_some_and(|stem| stem.last() == Some(&b'.'))
    })
}

#[derive(Default)]
pub struct Results {
    pub snapshot: Arc<Snapshot>,
    pub total: usize,
    pub suggestion: Option<String>,
    pub hits: Vec<Hit>,
    pub elapsed: Duration,
    // The next best hits after the page, up to SPARE of them, so that a
    // page still fills when a change takes some of its hits away.
    spare: Vec<Hit>,
    // The blocks holding at least one match, in index order, and how many
    // each holds.
    folders: Vec<(u32, u32)>,
}

const SPARE: usize = 256;

impl Results {
    /// What a later search can start from, whether narrower or the same one
    /// over a later snapshot.
    pub fn basis(&self) -> Results {
        Results {
            snapshot: self.snapshot.clone(),
            total: self.total,
            hits: self.hits.clone(),
            spare: self.spare.clone(),
            folders: self.folders.clone(),
            ..Results::default()
        }
    }
    pub fn row(&self, index: usize) -> (Folder<'_>, &Entry) {
        self.snapshot.resolve(self.hits[index])
    }
    pub fn path(&self, index: usize) -> PathBuf {
        let (d, e) = self.row(index);
        d.path().join(&*d.name(e))
    }
    pub fn position(&self, path: &Path) -> Option<usize> {
        let parent = path.parent()?;
        let name = path.file_name()?.to_str()?;
        (0..self.hits.len()).find(|&i| {
            let (d, e) = self.row(i);
            d.name(e) == name && d.path() == parent
        })
    }
}

impl Snapshot {
    pub(crate) fn resolve(&self, h: Hit) -> (Folder<'_>, &Entry) {
        let shelf = &self.shelves[h.dir as usize];
        let e = h.entry as usize;
        let folder = Folder {
            block: &shelf.block,
            index: shelf.block.holder(e),
        };
        (folder, &shelf.block.entries[e])
    }
}

impl Query {
    /// Whether every name this query matches is also matched by `earlier`,
    /// as when a term grows by a letter or a term is added. Each earlier
    /// term must be contained in one of this query's.
    pub fn narrows(&self, earlier: &Query) -> bool {
        if self.kind != earlier.kind || self.scope != earlier.scope || self.within != earlier.within
        {
            return false;
        }
        let (was, now) = (parse(&earlier.text), parse(&self.text));
        let holds = |a: &Finder, b: &Finder| a.find(b.needle()).is_some();
        !was.is_empty()
            && was.iter().all(|w| {
                now.iter().any(|n| {
                    if w.negate != n.negate {
                        return false;
                    }
                    // Leaving out names with `ab` leaves out those with `abc`.
                    let (wide, narrow) = if w.negate { (n, w) } else { (w, n) };
                    match (&wide.field, &narrow.field) {
                        (Field::Name(a), Field::Name(b)) => holds(a, b),
                        (Field::Path(a), Field::Path(b)) => holds(a, b),
                        (Field::Extension(a), Field::Extension(b)) => {
                            b.iter().all(|x| a.contains(x))
                        }
                        (Field::Size(a, x), Field::Size(b, y)) => a == b && x == y,
                        _ => false,
                    }
                })
            })
    }

    // Whether the same names answer it until a block changes. Files are
    // read afresh, and `date:` counts back from now.
    fn settles(&self) -> bool {
        !parse(&self.text)
            .iter()
            .any(|t| matches!(t.field, Field::Content(..) | Field::Date(..)))
    }

    /// Whether this query reads inside files, as `content:` asks.
    pub fn reads_contents(&self) -> bool {
        parse(&self.text)
            .iter()
            .any(|t| matches!(t.field, Field::Content(..)))
    }

    pub fn search(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        self.search_within(snapshot, None, cancel)
    }

    /// Search again where an earlier search over the same snapshot found
    /// matches, for a query that `narrows` it: no other folder can match.
    pub fn refine(&self, earlier: &Results, cancel: impl Fn() -> bool + Sync) -> Option<Results> {
        // Where most folders matched, going through the list costs more
        // than the few folders it leaves out.
        let within = (earlier.folders.len() * 2 < earlier.snapshot.shelves.len())
            .then(|| earlier.folders.iter().map(|f| f.0).collect::<Vec<_>>());
        self.search_within(earlier.snapshot.clone(), within.as_deref(), cancel)
    }

    /// Search `snapshot` after `was` gave `earlier`, over the same snapshot
    /// or one before it. What is known of blocks both hold is used again:
    /// for the same query only blocks that changed are searched, and for one
    /// that narrows it those and the blocks that held a match.
    pub fn follow(
        &self,
        was: &Query,
        earlier: &Results,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let same = self == was && self.settles();
        if !same && !self.narrows(was) {
            return self.search_within(snapshot, None, cancel);
        }
        if Arc::ptr_eq(&snapshot, &earlier.snapshot) {
            return self.refine(earlier, cancel);
        }
        let start = Instant::now();
        let old = &*earlier.snapshot;
        let places: HashMap<*const Block, usize> = old
            .shelves
            .iter()
            .enumerate()
            .map(|(i, s)| (Arc::as_ptr(&s.block), i))
            .collect();
        let mut found = vec![0; old.shelves.len()];
        for &(shelf, n) in &earlier.folders {
            found[shelf as usize] = n;
        }
        // Where each earlier block is now, if its folders still are what
        // they were, and the blocks to search.
        let mut now = vec![None; old.shelves.len()];
        let mut folders = vec![];
        let mut search = vec![];
        let mut total = 0;
        for (i, shelf) in snapshot.shelves.iter().enumerate() {
            let known = places
                .get(&Arc::as_ptr(&shelf.block))
                .copied()
                .filter(|&o| {
                    let at = &old.shelves[o];
                    let (a, b) = (
                        &old.runs[at.run as usize],
                        &snapshot.runs[shelf.run as usize],
                    );
                    now[o].is_none() && a.same_dead(at.start, b, shelf.start, shelf.block.len())
                });
            match known {
                Some(o) => {
                    now[o] = Some(i as u32);
                    if found[o] > 0 {
                        total += found[o] as usize;
                        folders.push((i as u32, found[o]));
                        if !same {
                            search.push(i as u32);
                        }
                    }
                }
                None => search.push(i as u32),
            }
        }
        if search.len() * 2 >= snapshot.shelves.len() && snapshot.shelves.len() > 8 {
            return self.search_within(snapshot, None, cancel);
        }
        let fresh = self.search_within(snapshot.clone(), Some(&search), &cancel)?;
        if !same {
            return Some(Results {
                elapsed: start.elapsed(),
                ..fresh
            });
        }
        let order = self.order(&snapshot);
        // The earlier hits still there, in the order they were.
        let kept: Vec<Hit> = earlier
            .hits
            .iter()
            .chain(&earlier.spare)
            .filter_map(|h| {
                let dir = now[h.dir as usize]?;
                Some(Hit { dir, ..*h })
            })
            .collect();
        let whole = earlier.total == earlier.hits.len() + earlier.spare.len();
        let last = kept.last().copied();
        total += fresh.total;
        let mut hits = kept;
        hits.extend(fresh.hits);
        hits.extend(fresh.spare);
        hits.sort_unstable_by(|a, b| order.compare(a, b));
        if !whole {
            // Hits that were on no earlier page come after the last of those
            // that were: up to it, nothing is missing.
            let sure = last.map_or(0, |last| {
                hits.partition_point(|h| order.compare(h, &last) != Ordering::Greater)
            });
            hits.truncate(sure);
            if hits.len() < self.limit.min(total) {
                return self.search_within(snapshot, None, cancel);
            }
        }
        folders.extend(fresh.folders);
        folders.sort_unstable();
        let spare = self.split(&mut hits);
        Some(Results {
            suggestion: None,
            snapshot,
            total,
            hits,
            spare,
            elapsed: start.elapsed(),
            folders,
        })
    }

    fn order<'a>(&self, snapshot: &'a Snapshot) -> Order<'a> {
        Order {
            snapshot,
            sort: self.sort,
            descending: self.descending,
        }
    }

    // Cut sorted hits to the page, and give the few after it.
    fn split(&self, hits: &mut Vec<Hit>) -> Vec<Hit> {
        let mut spare = hits.split_off(hits.len().min(self.limit));
        spare.truncate(SPARE);
        spare.shrink_to_fit();
        hits.shrink_to_fit();
        spare
    }

    fn search_within(
        &self,
        snapshot: Arc<Snapshot>,
        within: Option<&[u32]>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let start = Instant::now();
        let terms = parse(&self.text);
        let (paths, mut terms): (Vec<_>, Vec<_>) = terms
            .into_iter()
            .partition(|t| matches!(t.field, Field::Path(_)));
        // Fields kept in the entry itself are told before a name is read.
        terms.sort_by_key(|t| match t.field {
            Field::Nothing | Field::Size(..) | Field::Date(..) => 0,
            Field::Extension(..) => 1,
            Field::Name(_) => 2,
            _ => 3,
        });
        // The kinds a file with one of the wanted extensions can be: its
        // kind comes from its extension alone.
        let mut kinds = [true; Kind::ALL.len()];
        for term in &mut terms {
            if let Field::Extension(list) = &mut term.field {
                // What follows the last dot has none in it.
                list.retain(|x| !x.contains('.'));
                if !term.negate {
                    let mut these = [false; Kind::ALL.len()];
                    for x in list {
                        these[Kind::of(&format!(".{x}")) as usize] = true;
                    }
                    kinds.iter_mut().zip(these).for_each(|(k, t)| *k &= t);
                }
            }
        }
        if let Some(kind) = self.kind {
            for (i, k) in kinds.iter_mut().enumerate() {
                *k &= i == kind as usize;
            }
        }
        // Scan a required literal across each contiguous block: the longest
        // name term, or else the only extension asked for, dot and all. Any
        // other terms are tested only on the candidate names.
        let primary = terms
            .iter()
            .enumerate()
            .filter_map(|(index, t)| match &t.field {
                Field::Name(f) if !t.negate => Some((index, f.needle().len())),
                _ => None,
            })
            .max_by_key(|(_, len)| *len);
        let extension = terms.iter().find_map(|t| match &t.field {
            Field::Extension(list) if !t.negate && list.len() == 1 => {
                Some(Finder::new(format!(".{}", list[0]).as_bytes()).into_owned())
            }
            _ => None,
        });
        // Whether finding it at the start of a name is a better match.
        let mut ranks = true;
        let required = match (primary, extension) {
            // A letter or two are in most names.
            (Some((_, len)), Some(x)) if len < 3 && x.needle().len() > len => {
                ranks = false;
                Some(x)
            }
            (Some((i, _)), _) => match terms.remove(i).field {
                Field::Name(f) => Some(f),
                _ => unreachable!(),
            },
            // Text a pattern's every match contains finds its candidates as a
            // name term would; the pattern itself is checked on each.
            (None, x) => terms
                .iter()
                .find_map(|t| match &t.field {
                    Field::Regex(r) if !t.negate && !r.literal().is_empty() => {
                        // Folded as names are, accents and all shed.
                        let literal = crate::index::fold(r.literal());
                        Some(Finder::new(literal.as_bytes()).into_owned())
                    }
                    _ => None,
                })
                .filter(|f| !f.needle().is_empty())
                .or_else(|| {
                    ranks = false;
                    x
                }),
        };
        let order = self.order(&snapshot);
        // Folders a scope or the caller's limits allow: a range of each run,
        // since everything beneath a folder directly follows it.
        let mut roots: Vec<&Path> = self.within.iter().map(PathBuf::as_path).collect();
        let scoped = self.scope.is_some() || !roots.is_empty();
        if let Some(scope) = &self.scope {
            if roots.is_empty() {
                roots.push(scope);
            } else {
                // Inside both the caller's limits and the scope.
                roots = roots
                    .into_iter()
                    .filter_map(|r| {
                        if r.starts_with(scope) {
                            Some(r)
                        } else if scope.starts_with(r) {
                            Some(scope.as_path())
                        } else {
                            None
                        }
                    })
                    .collect();
            }
        }
        let allowed: Vec<Vec<std::ops::Range<usize>>> = snapshot
            .runs
            .iter()
            .map(|run| roots.iter().map(|r| run.subtree_of(r)).collect())
            .collect();
        // A few more than the page, unless only the count is asked for.
        let limit = match self.limit {
            0 => 0,
            n => n.saturating_add(SPARE),
        };
        let reads = terms.iter().any(|t| matches!(t.field, Field::Content(..)));
        // The text a block has to hold somewhere, whole or in pieces.
        let needs = Needs::of(
            terms
                .iter()
                .filter_map(|t| match &t.field {
                    Field::Name(f) if !t.negate => Some(f.needle()),
                    _ => None,
                })
                .chain(required.iter().map(Finder::needle)),
        );
        // Every entry of an allowed folder matches.
        let every = required.is_none() && terms.is_empty() && kinds == [true; Kind::ALL.len()];
        let bar = AtomicU64::new(u64::MAX);
        // The best k of all blocks are among the best k of each share of
        // them, so shares can be searched apart and merged exactly.
        let at = |pos: usize| within.map_or(pos, |w| w[pos] as usize);
        let scan = |shelves: std::ops::Range<usize>| -> Option<Share> {
            let mut total = 0;
            let mut folders = vec![];
            let mut page = Page {
                order: &order,
                limit,
                batch: limit.saturating_mul(4).max(256),
                hits: vec![],
                cutoff: None,
                bar: &bar,
            };
            let mut spans: Vec<std::ops::Range<usize>> = vec![];
            for si in shelves.map(at) {
                let shelf = &snapshot.shelves[si];
                let block = &*shelf.block;
                let run = &snapshot.runs[shelf.run as usize];
                let ranges = &allowed[shelf.run as usize];
                let before = total;
                if cancel() {
                    return None;
                }
                let span = shelf.start..shelf.start + block.len();
                if scoped
                    && !ranges
                        .iter()
                        .any(|r| r.start < span.end && span.start < r.end)
                {
                    continue;
                }
                if !needs.may_be_in(block) {
                    continue;
                }
                // The entries of folders that can match, those of folders
                // next to each other as one.
                spans.clear();
                let all = !run.any_dead(span.clone())
                    && (!scoped
                        || ranges
                            .iter()
                            .any(|r| r.start <= span.start && span.end <= r.end));
                if all && paths.is_empty() {
                    spans.push(0..block.entries.len());
                } else {
                    let mut walk = block.paths();
                    let mut trail = Trail::new(&paths);
                    for fi in 0..block.len() {
                        if !paths.is_empty() && !trail.step(&mut walk) {
                            continue;
                        }
                        let ordinal = shelf.start + fi;
                        if !all
                            && (run.dead(ordinal)
                                || scoped && !ranges.iter().any(|r| r.contains(&ordinal)))
                        {
                            continue;
                        }
                        let r = block.range(fi);
                        match spans.last_mut() {
                            Some(last) if last.end == r.start => last.end = r.end,
                            _ => spans.push(r),
                        }
                    }
                }
                let names = block.names.as_bytes();
                // Where entry `i`'s name starts, or the names end.
                let start_of = |i: usize| -> usize {
                    block
                        .entries
                        .get(i)
                        .map_or(names.len(), |e| e.start as usize)
                };
                // The folder last read from, and its path.
                let mut folder: Option<(usize, PathBuf)> = None;
                // How well entry `ei` matches the terms still to be tested.
                let mut test = |e: &Entry, ei: usize, mut rank: u8| -> Option<u8> {
                    if !kinds[e.kind() as usize] {
                        return None;
                    }
                    let start = e.start as usize;
                    let name = || &names[start..start + e.len()];
                    let text = || &block.names[start..start + e.len()];
                    let matched = terms.iter().all(|term| {
                        let found = match &term.field {
                            // Read last, once everything else agrees.
                            Field::Content(..) => return true,
                            Field::Name(f) => {
                                let pos = f.find(name());
                                if pos == Some(0) && !term.negate {
                                    rank = rank.min(u8::from(e.len() != f.needle().len()));
                                }
                                pos.is_some()
                            }
                            Field::Size(op, n) => {
                                e.kind() != Kind::Folder && e.size().cmp(n) == *op
                            }
                            Field::Date(a, b) => (*a..=*b).contains(&e.modified()),
                            Field::Extension(list) => {
                                e.kind() != Kind::Folder && extended(name(), list)
                            }
                            // A pattern sees accents, which the folded
                            // name has shed where its own spelling is kept.
                            Field::Regex(r) if e.case() == crate::index::ORIGINAL => r.is_match(
                                &crate::index::canonical(&crate::index::spelled(&block.names, e)),
                            ),
                            Field::Regex(r) => r.is_match(text()),
                            Field::Nothing => false,
                            Field::Path(_) => unreachable!(),
                        };
                        found != term.negate
                    });
                    if !matched {
                        return None;
                    }
                    if reads {
                        // The folder's path, once a file in it is to be read.
                        let fi = block.holder(ei);
                        if folder.as_ref().is_none_or(|f| f.0 != fi) {
                            folder = Some((fi, block.path(fi)));
                        }
                        let file = folder
                            .as_ref()?
                            .1
                            .join(&*crate::index::spelled(&block.names, e));
                        let inside = |needle: &[u8], wide: &[u8], folded: Option<&str>| {
                            e.kind() != Kind::Folder
                                && holds(&file, (needle, wide, folded), &cancel)
                        };
                        if !terms.iter().all(|t| match &t.field {
                            Field::Content(needle, wide, folded) => {
                                inside(needle, wide, folded.as_deref()) != t.negate
                            }
                            _ => true,
                        }) {
                            return None;
                        }
                    }
                    Some(rank)
                };
                let hit = |e: &Entry, ei: usize, rank: u8| Hit {
                    dir: si as u32,
                    entry: ei as u32,
                    place: order.place(block, e, rank),
                };
                let mut looked = 0;
                for span in &spans {
                    if let Some(f) = &required {
                        let len = f.needle().len();
                        let end = start_of(span.end);
                        let mut ei = span.start;
                        let mut from = start_of(ei);
                        while ei < span.end
                            && let Some(offset) = f.find(&names[from..end])
                        {
                            let pos = from + offset;
                            // The entry it is in: the last to start at or
                            // before it, most often close by.
                            let mut step = 1;
                            while ei + step < span.end && start_of(ei + step) <= pos {
                                ei += step;
                                step *= 2;
                            }
                            let far = (ei + step).min(span.end);
                            ei += block.entries[ei + 1..far]
                                .partition_point(|e| e.start as usize <= pos);
                            let e = &block.entries[ei];
                            let start = e.start as usize;
                            // A hit spanning names, or in a display-only spelling,
                            // cannot qualify. Restart at the next folded name.
                            if pos + len <= start + e.len() {
                                let rank = if ranks && pos == start {
                                    u8::from(e.len() != len)
                                } else {
                                    2
                                };
                                if let Some(rank) = test(e, ei, rank) {
                                    total += 1;
                                    if limit > 0 {
                                        page.offer(hit(e, ei, rank));
                                    }
                                }
                                looked += 1;
                                if (reads || looked % 4096 == 0) && cancel() {
                                    return None;
                                }
                            }
                            ei += 1;
                            from = start_of(ei);
                        }
                    } else if every {
                        total += span.len();
                        if limit == 0 {
                            continue;
                        }
                        if self.sort == Sort::Name {
                            // Each folder is in this order already: once one
                            // name comes too late, so does the rest.
                            let mut fi = block.holder(span.start);
                            while fi < block.len() && block.range(fi).start < span.end {
                                let r = block.range(fi);
                                let mut each = |ei: usize| {
                                    let hit = hit(&block.entries[ei], ei, 2);
                                    let wanted = page.wants(hit.place);
                                    if wanted {
                                        page.offer(hit);
                                    }
                                    wanted
                                };
                                if self.descending {
                                    r.rev().all(&mut each);
                                } else {
                                    { r }.all(&mut each);
                                }
                                fi += 1;
                            }
                            continue;
                        }
                        let mut wanted = bar.load(Relaxed);
                        for ei in span.clone() {
                            let hit = hit(&block.entries[ei], ei, 2);
                            if hit.place <= wanted {
                                page.offer(hit);
                                wanted = bar.load(Relaxed);
                            }
                        }
                    } else {
                        for ei in span.clone() {
                            let e = &block.entries[ei];
                            if (reads || ei % 4096 == 0) && cancel() {
                                return None;
                            }
                            if let Some(rank) = test(e, ei, 2) {
                                total += 1;
                                if limit > 0 {
                                    page.offer(hit(e, ei, rank));
                                }
                            }
                        }
                    }
                }
                if total > before {
                    folders.push((si as u32, (total - before) as u32));
                }
            }
            page.trim();
            Some((total, page.hits, folders))
        };
        // Shares of about equal entry counts, more than there are threads so
        // that one slow share does not hold up the rest.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let mut shares = vec![];
        let len = within.map_or(snapshot.shelves.len(), <[u32]>::len);
        let count: usize = match within {
            None => snapshot.count,
            Some(w) => w
                .iter()
                .map(|&d| snapshot.shelves[d as usize].block.entries.len())
                .sum(),
        };
        if threads > 1 && count >= 1 << 16 {
            let size = count / (threads * 4) + 1;
            let (mut from, mut held) = (0, 0);
            for pos in 0..len {
                held += snapshot.shelves[at(pos)].block.entries.len();
                if held >= size {
                    shares.push(from..pos + 1);
                    (from, held) = (pos + 1, 0);
                }
            }
            shares.push(from..len);
        } else {
            shares.push(0..len);
        }
        let parts = crate::system::spread(&shares, threads, |share| scan(share.clone()));
        let mut total = 0;
        let mut hits = Vec::new();
        let mut folders = vec![];
        for part in parts {
            let (n, found, held) = part?;
            total += n;
            hits.extend(found);
            folders.extend(held);
        }
        if cancel() {
            return None;
        }
        // Select only the visible prefix. More results are requested as the
        // user approaches the end, so broad queries need no full sort.
        trim(&mut hits, limit, &order);
        if cancel() {
            return None;
        }
        hits.sort_unstable_by(|a, b| order.compare(a, b));
        let spare = self.split(&mut hits);
        Some(Results {
            suggestion: None,
            snapshot,
            total,
            hits,
            spare,
            elapsed: start.elapsed(),
            folders,
        })
    }
}
