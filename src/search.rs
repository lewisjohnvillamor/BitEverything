use crate::index::{Directory, Entry, Kind, Snapshot};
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
        let word = crate::index::fold(&word.replace('"', ""));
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
    // The folders holding at least one match, in index order.
    folders: Vec<u32>,
}

impl Results {
    /// What a later, narrower search can start from: the snapshot and the
    /// folders that held a match, without the page of results.
    pub fn basis(&self) -> Results {
        Results {
            snapshot: self.snapshot.clone(),
            folders: self.folders.clone(),
            ..Results::default()
        }
    }
    pub fn row(&self, index: usize) -> (&Directory, &Entry) {
        self.snapshot.resolve(self.hits[index])
    }
    pub fn path(&self, index: usize) -> PathBuf {
        let (d, e) = self.row(index);
        d.path.join(&*d.name(e))
    }
    pub fn position(&self, path: &Path) -> Option<usize> {
        let parent = path.parent()?;
        let name = path.file_name()?.to_str()?;
        (0..self.hits.len()).find(|&i| {
            let (d, e) = self.row(i);
            d.name(e) == name && d.path.as_ref() == parent
        })
    }
}

impl Snapshot {
    fn resolve(&self, h: Hit) -> (&Directory, &Entry) {
        let dir = &self.dirs[h.dir as usize];
        (dir, &dir.entries[h.entry as usize])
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
            Some(&earlier.folders[..]).filter(|w| w.len() * 2 < earlier.snapshot.dirs.len());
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
                Sort::Location => ad.path.cmp(&bd.path),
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
                .then_with(|| ad.path.as_os_str().cmp(bd.path.as_os_str()))
                .then_with(|| ad.name(ae).cmp(&bd.name(be)))
        };
        // Every pair of adjacent bytes in a required name term must occur in
        // a folder for it to hold a match. Its fingerprint rules folders out.
        let mut need = [0_u64; 2];
        for f in required
            .iter()
            .chain(terms.iter().filter_map(|t| match &t.field {
                Field::Name(f) if !t.negate => Some(f),
                _ => None,
            }))
        {
            let [a, b] = crate::index::pairs(f.needle());
            need[0] |= a;
            need[1] |= b;
        }
        // A match for an extension ends in a dot and that extension, so a
        // folder holds the pairs of one of them, and at least those all share.
        for term in &terms {
            if let Field::Extension(alternatives) = &term.field
                && !term.negate
            {
                let mut common = [u64::MAX; 2];
                for ext in alternatives {
                    let [a, b] = crate::index::pairs(format!(".{ext}").as_bytes());
                    common[0] &= a;
                    common[1] &= b;
                }
                if !alternatives.is_empty() {
                    need[0] |= common[0];
                    need[1] |= common[1];
                }
            }
        }
        let limit = self.limit;
        // A prefix of k results is sufficient. After every batch discard
        // everything beyond the kth element. The cutoff can only improve,
        // so later candidates behind it never need to enter the buffer.
        // The best k of all folders are among the best k of each share of
        // them, so shares can be searched apart and merged exactly.
        let at = |pos: usize| within.map_or(pos, |w| w[pos] as usize);
        let scan = |dirs: std::ops::Range<usize>| -> Option<(usize, Vec<Hit>, Vec<u32>)> {
            let mut total = 0;
            let mut folders = vec![];
            let mut cutoff = None;
            let batch = limit.saturating_mul(4).max(256);
            let mut hits = Vec::new();
            for di in dirs.map(at) {
                let dir = &snapshot.dirs[di];
                let before = total;
                if cancel() {
                    return None;
                }
                if dir.pairs[0] & need[0] != need[0] || dir.pairs[1] & need[1] != need[1] {
                    continue;
                }
                if !self.within.is_empty() && !self.within.iter().any(|w| dir.path.starts_with(w)) {
                    continue;
                }
                if let Some(scope) = &self.scope
                    && !dir.path.starts_with(scope)
                {
                    continue;
                }
                let bytes = dir.names.as_bytes();
                let mut position = None;
                if !paths.is_empty() {
                    let path = crate::index::fold(&dir.path.to_string_lossy());
                    if paths.iter().any(|t| {
                        matches!(&t.field, Field::Path(f) if f.find(path.as_bytes()).is_some() == t.negate)
                    }) {
                        continue;
                    }
                }
                'entries: for (ei, e) in dir.entries.iter().enumerate() {
                    if ei % 4096 == 0 && cancel() {
                        return None;
                    }
                    if self.kind.is_some_and(|k| k != e.kind()) {
                        continue;
                    }
                    let name = dir.folded(e);
                    let mut rank = 2;
                    if let Some(f) = &required {
                        let start = e.start as usize;
                        if position.is_none_or(|p| p < start) {
                            let Some(offset) = f.find(&bytes[start..]) else {
                                break;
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
                    for term in &terms {
                        let found = match &term.field {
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
                                    && name
                                        .rsplit_once('.')
                                        .is_some_and(|(_, suffix)| ext.iter().any(|s| s == suffix))
                            }
                            Field::Path(_) => unreachable!(),
                        };
                        if found == term.negate {
                            continue 'entries;
                        }
                    }
                    total += 1;
                    if limit == 0 {
                        continue;
                    }
                    let hit = Hit {
                        dir: di as u32,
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
                if total > before {
                    folders.push(di as u32);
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
        let len = within.map_or(snapshot.dirs.len(), <[u32]>::len);
        let count: usize = match within {
            None => snapshot.count,
            Some(w) => w
                .iter()
                .map(|&d| snapshot.dirs[d as usize].entries.len())
                .sum(),
        };
        if threads > 1 && count >= 1 << 16 {
            let size = count / (threads * 4) + 1;
            let (mut from, mut held) = (0, 0);
            for pos in 0..len {
                held += snapshot.dirs[at(pos)].entries.len();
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
