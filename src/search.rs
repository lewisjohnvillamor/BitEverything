use crate::{
    folders::{Folder, order},
    index::{Entry, Kind, Snapshot},
};
use memchr::memmem::Finder;
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    sync::Arc,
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
    rank: u8,
    key: u64,
}

#[derive(Default)]
pub struct Results {
    pub snapshot: Arc<Snapshot>,
    pub total: usize,
    pub suggestion: Option<String>,
    pub hits: Vec<Hit>,
    pub elapsed: Duration,
    // The blocks holding at least one match, in index order.
    folders: Vec<u32>,
}

impl Results {
    /// What a later, narrower search can start from: the snapshot and the
    /// blocks that held a match, without the page of results.
    pub fn basis(&self) -> Results {
        Results {
            snapshot: self.snapshot.clone(),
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
        let words = |text: &str| -> Option<Vec<Vec<u8>>> {
            parse(text)
                .into_iter()
                .map(|t| match t.field {
                    Field::Name(f) if !t.negate => Some(f.needle().to_vec()),
                    _ => None,
                })
                .collect()
        };
        let now: Vec<_> = parse(&self.text)
            .into_iter()
            .filter_map(|t| match t.field {
                Field::Name(f) if !t.negate => Some(f.needle().to_vec()),
                _ => None,
            })
            .collect();
        words(&earlier.text).is_some_and(|was| {
            !was.is_empty()
                && was
                    .iter()
                    .all(|w| now.iter().any(|n| memchr::memmem::find(n, w).is_some()))
        })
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
        let within =
            Some(&earlier.folders[..]).filter(|w| w.len() * 2 < earlier.snapshot.shelves.len());
        self.search_within(earlier.snapshot.clone(), within, cancel)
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
        // Scan the longest required literal across each contiguous block.
        // Reuse each match position as we walk the entry offsets, then test
        // any remaining terms only on the candidate names.
        let primary = terms
            .iter()
            .enumerate()
            .filter_map(|(index, t)| match &t.field {
                Field::Name(f) if !t.negate => Some((index, f.needle().len())),
                _ => None,
            })
            .max_by_key(|(_, len)| *len);
        let required = primary.map(|(i, _)| match terms.swap_remove(i).field {
            Field::Name(f) => f,
            _ => unreachable!(),
        });
        // Text a pattern's every match contains finds its candidates as a
        // name term would; the pattern itself is checked on each.
        let required = required.or_else(|| {
            terms.iter().find_map(|t| match &t.field {
                Field::Regex(r) if !t.negate && !r.literal().is_empty() => {
                    // Folded as names are, accents and all shed.
                    let literal = crate::index::fold(r.literal());
                    Some(Finder::new(literal.as_bytes()).into_owned())
                }
                _ => None,
            })
        });
        let key_of = |e: &Entry| -> u64 {
            let time = |t: i64| (t as u64) ^ (1 << 63);
            match self.sort {
                Sort::Best => !time(e.modified()),
                Sort::Modified => time(e.modified()),
                Sort::Size => {
                    u64::from(e.kind() != Kind::Folder) << 63 | e.size().min((1 << 63) - 1)
                }
                Sort::Name | Sort::Location => 0,
            }
        };
        // Within a run, blocks and the folders in them are in path order and
        // each folder's entries in name order, so position alone orders by
        // location. Across runs the paths themselves are compared.
        let by_path = |a: &Hit, b: &Hit| -> Ordering {
            let (ra, rb) = (
                snapshot.shelves[a.dir as usize].run,
                snapshot.shelves[b.dir as usize].run,
            );
            if ra == rb {
                return (a.dir, a.entry).cmp(&(b.dir, b.entry));
            }
            let (ad, _) = snapshot.resolve(*a);
            let (bd, _) = snapshot.resolve(*b);
            order(
                ad.path().as_os_str().as_encoded_bytes(),
                bd.path().as_os_str().as_encoded_bytes(),
            )
        };
        let compare = |a: &Hit, b: &Hit| -> Ordering {
            let quick = a.rank.cmp(&b.rank).then(a.key.cmp(&b.key));
            let quick = if self.descending {
                quick.reverse()
            } else {
                quick
            };
            if quick != Ordering::Equal {
                return quick;
            }
            let (ad, ae) = snapshot.resolve(*a);
            let (bd, be) = snapshot.resolve(*b);
            let order = match self.sort {
                Sort::Best => a
                    .rank
                    .cmp(&b.rank)
                    .then_with(|| be.modified().cmp(&ae.modified())),
                Sort::Name => ad.folded(ae).cmp(bd.folded(be)),
                Sort::Location => by_path(a, b),
                Sort::Modified => ae.modified().cmp(&be.modified()),
                Sort::Size => (ae.kind() != Kind::Folder, ae.size())
                    .cmp(&(be.kind() != Kind::Folder, be.size())),
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order
                .then_with(|| ad.folded(ae).cmp(bd.folded(be)))
                .then_with(|| by_path(a, b))
                .then_with(|| ad.name(ae).cmp(&bd.name(be)))
        };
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
        let limit = self.limit;
        let reads = terms.iter().any(|t| matches!(t.field, Field::Content(..)));
        // A prefix of k results is sufficient. After every batch discard
        // everything beyond the kth element. The cutoff can only improve,
        // so later candidates behind it never need to enter the buffer.
        // The best k of all blocks are among the best k of each share of
        // them, so shares can be searched apart and merged exactly.
        let at = |pos: usize| within.map_or(pos, |w| w[pos] as usize);
        let scan = |shelves: std::ops::Range<usize>| -> Option<(usize, Vec<Hit>, Vec<u32>)> {
            let mut total = 0;
            let mut folders = vec![];
            let mut cutoff = None;
            let batch = limit.saturating_mul(4).max(256);
            let mut hits = Vec::new();
            let mut path = Vec::new();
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
                let names = block.names.as_bytes();
                // The next match of the required term in this block's names.
                let mut position: Option<usize> = None;
                let mut exhausted = false;
                let mut walk = block.paths();
                'folders: for fi in 0..block.len() {
                    if exhausted {
                        break;
                    }
                    let ordinal = shelf.start + fi;
                    if !paths.is_empty() {
                        walk.next_into(&mut path);
                    }
                    if run.dead(ordinal) {
                        continue;
                    }
                    if scoped && !ranges.iter().any(|r| r.contains(&ordinal)) {
                        continue;
                    }
                    let entries = block.range(fi);
                    if entries.is_empty() {
                        continue;
                    }
                    if !paths.is_empty() {
                        let folded = crate::index::fold(&String::from_utf8_lossy(&path));
                        if paths.iter().any(|t| {
                            matches!(&t.field, Field::Path(f) if f.find(folded.as_bytes()).is_some() == t.negate)
                        }) {
                            continue;
                        }
                    }
                    if let Some(f) = &required {
                        let from = block.entries[entries.start].start as usize;
                        let end = block
                            .entries
                            .get(entries.end)
                            .map_or(names.len(), |e| e.start as usize);
                        if position.is_none_or(|p| p < from) {
                            match f.find(&names[from..]) {
                                Some(offset) => position = Some(from + offset),
                                None => {
                                    exhausted = true;
                                    continue;
                                }
                            }
                        }
                        // Nothing in this folder: go on to where the match is.
                        if position.is_some_and(|p| p >= end) {
                            continue;
                        }
                    }
                    // The folder's path, once a file in it is to be read.
                    let mut folder: Option<PathBuf> = None;
                    for ei in entries {
                        let e = &block.entries[ei];
                        if ei % 4096 == 0 && cancel() {
                            return None;
                        }
                        if self.kind.is_some_and(|k| k != e.kind()) {
                            continue;
                        }
                        let start = e.start as usize;
                        let name = &block.names[start..start + e.len()];
                        let mut rank = 2;
                        if let Some(f) = &required {
                            if position.is_none_or(|p| p < start) {
                                let Some(offset) = f.find(&names[start..]) else {
                                    exhausted = true;
                                    continue 'folders;
                                };
                                position = Some(start + offset);
                            }
                            let pos = position.unwrap();
                            // A hit spanning names, or in a display-only spelling,
                            // cannot qualify. Restart at the next folded name.
                            if pos + f.needle().len() > start + name.len() {
                                continue;
                            }
                            if pos == start {
                                rank = u8::from(name.len() != f.needle().len());
                            }
                        }
                        let matched = terms.iter().all(|term| {
                            let found = match &term.field {
                                // Read last, once everything else agrees.
                                Field::Content(..) => return true,
                                Field::Name(f) => {
                                    let pos = f.find(name.as_bytes());
                                    if pos == Some(0) && !term.negate {
                                        rank = rank.min(u8::from(name.len() != f.needle().len()));
                                    }
                                    pos.is_some()
                                }
                                Field::Size(op, n) => {
                                    e.kind() != Kind::Folder && e.size().cmp(n) == *op
                                }
                                Field::Date(a, b) => (*a..=*b).contains(&e.modified()),
                                Field::Extension(ext) => {
                                    e.kind() != Kind::Folder
                                        && name.rsplit_once('.').is_some_and(|(_, suffix)| {
                                            ext.iter().any(|s| s == suffix)
                                        })
                                }
                                // A pattern sees accents, which the folded
                                // name has shed where its own spelling is kept.
                                Field::Regex(r) if e.case() == crate::index::ORIGINAL => r
                                    .is_match(&crate::index::canonical(&crate::index::spelled(
                                        &block.names,
                                        e,
                                    ))),
                                Field::Regex(r) => r.is_match(name),
                                Field::Nothing => false,
                                Field::Path(_) => unreachable!(),
                            };
                            found != term.negate
                        });
                        if !matched {
                            continue;
                        }
                        if reads {
                            let here = folder.get_or_insert_with(|| block.path(fi));
                            let file = here.join(&*crate::index::spelled(&block.names, e));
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
                                continue;
                            }
                        }
                        total += 1;
                        if limit == 0 {
                            continue;
                        }
                        let hit = Hit {
                            dir: si as u32,
                            entry: ei as u32,
                            rank: if self.sort == Sort::Best { rank } else { 0 },
                            key: key_of(e),
                        };
                        if cutoff
                            .as_ref()
                            .is_some_and(|end| compare(&hit, end) != Ordering::Less)
                        {
                            continue;
                        }
                        hits.push(hit);
                        if hits.len() == batch {
                            let (_, last, _) = hits.select_nth_unstable_by(limit - 1, compare);
                            cutoff = Some(*last);
                            hits.truncate(limit);
                        }
                    }
                }
                if total > before {
                    folders.push(si as u32);
                }
            }
            if hits.len() > limit {
                hits.select_nth_unstable_by(limit, compare);
                hits.truncate(limit);
            }
            Some((total, hits, folders))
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
        if hits.len() > self.limit {
            hits.select_nth_unstable_by(self.limit, compare);
            hits.truncate(self.limit);
            hits.shrink_to_fit();
        }
        if cancel() {
            return None;
        }
        hits.sort_unstable_by(compare);
        Some(Results {
            suggestion: None,
            snapshot,
            total,
            hits,
            elapsed: start.elapsed(),
            folders,
        })
    }
}
