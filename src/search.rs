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
        let word = word.replace('"', "").to_lowercase();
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
}

#[derive(Default)]
pub struct Results {
    pub snapshot: Arc<Snapshot>,
    pub total: usize,
    pub suggestion: Option<String>,
    pub hits: Vec<Hit>,
    pub elapsed: Duration,
}

impl Results {
    pub fn row(&self, index: usize) -> (&Directory, &Entry) {
        self.snapshot.resolve(self.hits[index])
    }
    pub fn path(&self, index: usize) -> PathBuf {
        let (d, e) = self.row(index);
        d.path.join(d.name(e))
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
    pub fn search(&self, snapshot: Arc<Snapshot>, cancel: impl Fn() -> bool) -> Option<Results> {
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
        let compare = |a: &Hit, b: &Hit| -> Ordering {
            let (ad, ae) = snapshot.resolve(*a);
            let (bd, be) = snapshot.resolve(*b);
            let order = match self.sort {
                Sort::Best => a
                    .rank
                    .cmp(&b.rank)
                    .then_with(|| be.modified.cmp(&ae.modified)),
                Sort::Name => ad.folded(ae).cmp(bd.folded(be)),
                Sort::Location => ad.path.cmp(&bd.path),
                Sort::Modified => ae.modified.cmp(&be.modified),
                Sort::Size => {
                    (ae.kind != Kind::Folder, ae.size).cmp(&(be.kind != Kind::Folder, be.size))
                }
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order
                .then_with(|| ad.folded(ae).cmp(bd.folded(be)))
                .then_with(|| ad.path.cmp(&bd.path))
                .then_with(|| ad.name(ae).cmp(bd.name(be)))
        };
        // A prefix of k results is sufficient. After every batch discard
        // everything beyond the kth element. The cutoff can only improve,
        // so later candidates behind it never need to enter the buffer.
        let mut total = 0;
        let mut cutoff = None;
        let batch = self.limit.saturating_mul(4).max(256);
        let mut hits = Vec::new();
        for (di, dir) in snapshot.dirs.iter().enumerate() {
            if cancel() {
                return None;
            }
            if let Some(scope) = &self.scope
                && !dir.path.starts_with(scope)
            {
                continue;
            }
            let bytes = dir.names.as_bytes();
            let mut position = None;
            if !paths.is_empty() {
                let path = dir.path.to_string_lossy().to_lowercase();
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
                if self.kind.is_some_and(|k| k != e.kind) {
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
                        Field::Size(op, n) => e.kind != Kind::Folder && e.size.cmp(n) == *op,
                        Field::Date(a, b) => (*a..=*b).contains(&e.modified),
                        Field::Extension(ext) => {
                            e.kind != Kind::Folder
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
                if self.limit == 0 {
                    continue;
                }
                let hit = Hit {
                    dir: di as u32,
                    entry: ei as u32,
                    rank,
                };
                if cutoff
                    .as_ref()
                    .is_some_and(|end| compare(&hit, end) != Ordering::Less)
                {
                    continue;
                }
                hits.push(hit);
                if hits.len() == batch {
                    let (_, last, _) = hits.select_nth_unstable_by(self.limit - 1, compare);
                    cutoff = Some(*last);
                    hits.truncate(self.limit);
                }
            }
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
        })
    }
}
