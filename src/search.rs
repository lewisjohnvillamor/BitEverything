use crate::{
    content::{Needle, Reader, media},
    folders::{Block, Folder, Needs, Paths, Vendors, order},
    index::{Entry, Kind, Snapshot},
    pictures::words::Words,
    sizes::{Listed, Totals},
    syntax::{self, Above, Field, SLASH, Term, Under, parse},
};
use memchr::memmem::Finder;
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime},
};

mod inside;
mod start;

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
    /// What the person opened before, which comes first among the best, after
    /// only a name that is exactly what was typed.
    pub opened: Option<Arc<crate::opened::Opened>>,
    /// The words read in pictures, by which `content:` judges a picture that
    /// has some. Private to the person, so never given for another program.
    pub words: Option<Arc<Words>>,
    /// Plain words are looked for inside documents, text and code too. What is
    /// found only there comes after the names.
    pub inside: bool,
    /// Plain words are looked for in `words` too, and listed the same way.
    pub pictures: bool,
    /// Keeps a list of the newest calm: with nothing typed and no folder
    /// chosen, folders where programs keep their own files are left out of it,
    /// such as AppData. Holds the locations the person chose, as one that lies
    /// in such a place is listed all the same. Nothing else goes by this.
    pub own: Option<Arc<Vec<PathBuf>>>,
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
            opened: None,
            words: None,
            inside: false,
            pictures: false,
            own: None,
        }
    }
}

// How well a name fits what was typed, best first: nothing else in it,
// nothing but an extension, every term a word of it, every term at least
// the start of a word, or merely inside. Within each the newest go first.
// A name where programs keep files is put behind by NOISY, so that even an
// exact one there does not hide a word of the person's own.
// What the person opened lately goes behind only such a whole name, by how
// often, and ahead of the others where it is one itself.
const KNOWN: u8 = 0;
const WHOLE: u8 = 1;
const OPENED: u8 = 2;
const BASE: u8 = 3;
const WORDS: u8 = 4;
const STARTS: u8 = 5;
const INSIDE: u8 = 6;
const NOISY: u8 = 5;

/// Whether a word of the entry's name starts at byte `at` of it: after
/// anything but a letter or digit, where letters and digits meet, or at a
/// capital in the name's own spelling, as in InvoiceTable.
pub(crate) fn starts_word(names: &[u8], e: &Entry, at: usize) -> bool {
    let start = e.start as usize;
    let name = &names[start..start + e.len()];
    if at == 0 {
        return true;
    }
    let (a, b) = (name[at - 1], name[at]);
    if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() {
        // Capitals are marked a bit per letter after the folded name.
        let upper = |i: usize| names[start + name.len() + i / 7] >> (i % 7) & 1 != 0;
        return e.case() == crate::index::MASK
            && upper(at)
            && (!upper(at - 1)
                || name.get(at + 1).is_some_and(u8::is_ascii_lowercase) && !upper(at + 1));
    }
    // Chinese, Japanese and Korean have no spaces to go by.
    if !a.is_ascii() || !b.is_ascii() {
        return a.is_ascii() && !a.is_ascii_alphanumeric() || matches!(b, 0xe3..=0xed);
    }
    !(a.is_ascii_digit() && b.is_ascii_digit())
}

// Words an abbreviation may leave out before its last one.
const LEFT_OUT: usize = 3;

/// Whether `short`, of at most 31 letters and digits, is the starts of words
/// of the entry's name, in order and from its first word on, as qr26 is of
/// Quarterly Report 2026, and how many words it leaves out in between. Of a
/// number the end does as well as the start.
fn shortens(short: &[u8], names: &[u8], e: &Entry) -> Option<u8> {
    let start = e.start as usize;
    let mut name = &names[start..start + e.len()];
    if name.first() != short.first() {
        return None;
    }
    // An extension is no word of the name.
    if e.kind() != Kind::Folder
        && let Some(dot) = memchr::memrchr(b'.', name)
    {
        name = &name[..dot];
    }
    // How much of `short` the words so far can have used up, a bit for each
    // length, by how many words were left out.
    let mut used = [0_u32; LEFT_OUT + 1];
    used[0] = 1;
    let mut at = 0;
    while at < name.len() {
        let end = (at + 1..name.len())
            .find(|&i| starts_word(names, e, i))
            .unwrap_or(name.len());
        let word = &name[at..end];
        if !word[0].is_ascii_alphanumeric() {
            at = end;
            continue;
        }
        let mut next = [0; LEFT_OUT + 1];
        for (out, &lengths) in used.iter().enumerate() {
            if at > 0 && out < LEFT_OUT {
                next[out + 1] |= lengths;
            }
            for done in (0..short.len()).filter(|n| lengths >> n & 1 != 0) {
                let rest = &short[done..];
                let same = word.iter().zip(rest).take_while(|(a, b)| a == b).count();
                next[out] |= ((2_u32 << same) - 2) << done;
                let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                if digits > 1 && word.ends_with(&rest[..digits]) {
                    next[out] |= 1 << (done + digits);
                }
            }
        }
        if let Some(out) = next.iter().position(|n| n >> short.len() & 1 != 0) {
            return Some(out as u8);
        }
        used = next;
        at = end;
    }
    None
}

/// How well an entry's name fits the terms it was found by, each with the
/// first place it is at, where that is known already.
fn fit<'a>(
    names: &[u8],
    e: &Entry,
    terms: impl Iterator<Item = (&'a Finder<'static>, Option<usize>)>,
) -> u8 {
    let start = e.start as usize;
    let name = &names[start..start + e.len()];
    let (mut first, mut words) = (false, true);
    // The length of the terms with one character between them.
    let mut joined = 0;
    for (f, mut known) in terms {
        let len = f.needle().len();
        joined += len + usize::from(joined > 0);
        // The first place that is the start of a word. A letter or two match
        // too much to look any further than the first place at all.
        let mut from = 0;
        let at = loop {
            let next = known
                .take()
                .or_else(|| name.get(from..).and_then(|rest| f.find(rest)));
            let Some(next) = next else {
                return INSIDE;
            };
            if starts_word(names, e, from + next) {
                break from + next;
            }
            if len < 3 {
                return INSIDE;
            }
            from += next + 1;
        };
        first |= at == 0;
        words &= at + len == name.len() || starts_word(names, e, at + len);
    }
    if joined == 0 {
        return INSIDE;
    }
    if first && joined == name.len() {
        return WHOLE;
    }
    // Nothing but an extension after them, .tar.gz being one.
    let extension = |end: &[u8]| !end.strip_prefix(b"tar.").unwrap_or(end).contains(&b'.');
    if first
        && e.kind() != Kind::Folder
        && name.get(joined) == Some(&b'.')
        && extension(&name[joined + 1..])
    {
        return BASE;
    }
    // So few letters are hardly a word yet.
    if words || joined < 3 { WORDS } else { STARTS }
}

// Whether an entry is what one field asks for. Of a file's text and of a
// folder's path the entry alone does not tell. `takes` tells what a folder
// takes in all, if that is known.
#[inline(always)]
fn agrees(field: &Field, block: &Block, e: &Entry, takes: impl Fn() -> Option<u64>) -> bool {
    let start = e.start as usize;
    let name = || &block.names.as_bytes()[start..start + e.len()];
    match field {
        Field::Name(f) => f.find(name()).is_some(),
        Field::Size(from, to, total) => match e.kind() {
            Kind::Folder => *total && takes().is_some_and(|bytes| (*from..=*to).contains(&bytes)),
            _ => (*from..=*to).contains(&e.size()),
        },
        Field::Date(a, b) => (*a..=*b).contains(&e.modified()),
        Field::Extension(list) => e.kind() != Kind::Folder && extended(name(), list),
        Field::Glob(g) => {
            g.is_match(name())
                || e.case() == crate::index::ORIGINAL
                    && g.is_match_apart(|| crate::index::spelled(&block.names, e))
        }
        Field::Called(c) => c.is_match(name()),
        // A pattern sees accents, which the folded name has shed where its
        // own spelling is kept.
        Field::Regex(r) if e.case() == crate::index::ORIGINAL => r.is_match(
            &crate::index::canonical(&crate::index::spelled(&block.names, e)),
        ),
        Field::Regex(r) => r.is_match(&block.names[start..start + e.len()]),
        Field::Folder => e.kind() == Kind::Folder,
        Field::Path(..) | Field::Content(_) | Field::Word(..) | Field::Any(_) => unreachable!(),
    }
}

fn named(text: &Finder<'_>, block: &Block, e: &Entry) -> bool {
    let start = e.start as usize;
    text.find(&block.names.as_bytes()[start..start + e.len()])
        .is_some()
}

// The same for terms with alternatives among them, in a folder whose path
// has the texts `under` tells of. `reads` looks inside the file, or says
// nothing while that is not asked for yet, which rules nothing out.
fn all_agree(
    terms: &[Term],
    block: &Block,
    e: &Entry,
    under: Under,
    takes: &dyn Fn() -> Option<u64>,
    reads: &mut dyn FnMut(&Needle) -> Option<bool>,
) -> bool {
    terms.iter().all(|t| {
        let found = match &t.field {
            Field::Content(needle) => match reads(needle) {
                Some(found) => found,
                None => return true,
            },
            Field::Word(name, _) if named(name, block, e) => true,
            Field::Word(_, needle) => match reads(needle) {
                Some(found) => found,
                None => return true,
            },
            Field::Path(_, bit) => under >> bit & 1 != 0,
            Field::Any(ways) => ways
                .iter()
                .any(|way| all_agree(way, block, e, under, takes, reads)),
            field => agrees(field, block, e, takes),
        };
        found != t.negate
    })
}

/// The terms of a query beside its plain words, asked of one entry at a time.
pub(crate) struct Rest {
    paths: Vec<Term>,
    terms: Vec<Term>,
    // What folders take, if a term asks.
    totals: Option<Arc<Totals>>,
}

impl Rest {
    pub fn new(query: &Query, text: &str, snapshot: &Snapshot) -> Option<Self> {
        let terms = syntax::parse(text, query.kind == Some(Kind::Folder)).ok()?;
        let weighs = syntax::any(&terms, &|f| matches!(f, Field::Size(.., true)));
        let (paths, terms) = terms
            .into_iter()
            .partition(|t| matches!(t.field, Field::Path(..)));
        Some(Self {
            paths,
            terms,
            totals: weighs.then(|| snapshot.sizes.at(snapshot)).flatten(),
        })
    }

    /// What `fits` has to know of a folder. None where its path rules it out.
    pub fn at(&self, block: &Block, folder: usize) -> Option<Under> {
        let texts = syntax::paths(&self.terms);
        if self.paths.is_empty() && texts.is_empty() {
            return Some(0);
        }
        let mut path = vec![];
        block.path_into(folder, &mut path);
        let folded = above(&path);
        let holds = |t: &Term| match &t.field {
            Field::Path(f, _) => f.is_in(&folded) != t.negate,
            _ => true,
        };
        self.paths.iter().all(holds).then(|| under(&texts, &path))
    }

    /// Whether entry `ei` of the block agrees, in a folder `at` tells of.
    pub fn fits(&self, at: Option<Under>, block: &Block, ei: usize) -> bool {
        let takes = || Listed::new(self.totals.as_ref()?, block).of(ei);
        let e = &block.entries[ei];
        at.is_some_and(|under| all_agree(&self.terms, block, e, under, &takes, &mut |_| None))
    }
}

// A folder's path as terms are compared with it: folded, with the slash
// that stands before what is in it.
fn above(path: &[u8]) -> Vec<u8> {
    let mut folded = match path.is_ascii() {
        true => path.to_ascii_lowercase(),
        false => crate::index::fold(&String::from_utf8_lossy(path)).into(),
    };
    close(&mut folded);
    folded
}

fn close(path: &mut Vec<u8>) {
    if path.last() != Some(&(SLASH as u8)) {
        path.push(SLASH as u8);
    }
}

// Which of the texts that alternatives ask of a path this one has.
fn under(texts: &[&Above], path: &[u8]) -> Under {
    if texts.is_empty() {
        return 0;
    }
    let folded = above(path);
    let has = |f: &&Above| Under::from(f.is_in(&folded));
    texts.iter().rev().fold(0, |all, f| all << 1 | has(f))
}

// Text one of which every match of some alternatives has in its name, if
// each of them tells of one, the longest of it each.
fn literals(ways: &[Vec<Term>]) -> Option<Vec<Finder<'static>>> {
    ways.iter()
        .map(|way| {
            let texts = way.iter().filter(|t| !t.negate).filter_map(|t| {
                Some(match &t.field {
                    Field::Name(f) => f.needle().to_vec(),
                    Field::Glob(g) => g.literal().into(),
                    Field::Regex(r) => crate::index::fold(r.literal()).into(),
                    Field::Extension(list) if list.len() == 1 => format!(".{}", list[0]).into(),
                    _ => return None,
                })
            });
            let longest = texts.max_by_key(Vec::len).filter(|t| !t.is_empty())?;
            Some(Finder::new(&longest).into_owned())
        })
        .collect()
}

// One of several alternatives, and the text that tells how well a name fits.
struct Way<'a> {
    terms: &'a [Term],
    finders: Vec<Finder<'static>>,
}

impl<'a> Way<'a> {
    fn new(terms: &'a [Term]) -> Self {
        let mut finders: Vec<_> = terms
            .iter()
            .filter_map(|t| match &t.field {
                Field::Name(f) if !t.negate => Some(f.clone()),
                _ => None,
            })
            .collect();
        if finders.is_empty() {
            let text = terms.iter().find_map(|t| match &t.field {
                Field::Glob(g) if !t.negate && !g.literal().is_empty() => Some(g.literal()),
                Field::Called(c) if !t.negate => Some(c.text()),
                _ => None,
            });
            finders.extend(text.map(|t| Finder::new(t.as_bytes()).into_owned()));
        }
        Self { terms, finders }
    }
}

#[derive(Clone, Copy)]
pub struct Hit {
    // The snapshot's block and the entry there.
    dir: u32,
    entry: u32,
    // Where the sort puts it, lower first, as far as one number tells.
    place: u64,
}

// Among names that fit equally well the newest go first.
fn best(rank: u8, e: &Entry) -> u64 {
    u64::from(rank) << 32 | (u64::from(u32::MAX) - e.modified() as u64)
}

// The order a query asks for, over one snapshot.
struct Order<'a> {
    snapshot: &'a Snapshot,
    sort: Sort,
    descending: bool,
    // What folders take, where the query needs it and it is known.
    totals: Option<Arc<Totals>>,
}

impl Order<'_> {
    // Folder totals over one block, where they decide the order.
    fn listed<'b>(&'b self, block: &'b Block) -> Option<Listed<'b>> {
        let totals = self.totals.as_ref().filter(|_| self.sort == Sort::Size)?;
        Some(Listed::new(totals, block))
    }

    // Where a folder that takes `bytes` in all goes, among files by size.
    fn weighed(&self, bytes: u64) -> u64 {
        self.turned(1 << 63 | bytes)
    }

    fn place(&self, block: &Block, e: &Entry, rank: u8) -> u64 {
        let place = match self.sort {
            Sort::Best => best(rank, e),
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
        self.turned(place)
    }

    fn turned(&self, place: u64) -> u64 {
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

// Where a search inside files hands what it has found so far.
type Show<'a> = Option<&'a mut dyn FnMut(Results)>;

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

// What tells how well a name fits.
struct Fits<'a> {
    order: &'a Order<'a>,
    // Where every name fits alike.
    plain: bool,
    // The term that found the name, if it is one, and the other ones.
    required: Option<&'a Finder<'static>>,
    others: Vec<&'a Finder<'static>>,
    // The alternatives of each term that has some.
    ways: Vec<Vec<Way<'a>>>,
    // Where what the person opened is, by block and entry, and how it is
    // placed if it was lately or often enough.
    opened: Vec<(u32, u32, Option<u32>)>,
}

impl Fits<'_> {
    // The terms a name has, and where the required one was found.
    fn terms(&self, at: Option<usize>) -> impl Iterator<Item = (&Finder<'static>, Option<usize>)> {
        let first = self.required.iter().map(move |f| (*f, at));
        first.chain(self.others.iter().map(|f| (*f, None)))
    }

    fn recall(&mut self, all: &crate::opened::Opened) {
        if self.plain {
            return;
        }
        let mut known: Vec<_> = match self.required.or(self.others.first().copied()) {
            Some(f) => all.named(f).collect(),
            None => {
                let finders = self.ways.iter().flatten().flat_map(|w| &w.finders);
                finders.flat_map(|f| all.named(f)).collect()
            }
        };
        // Those that count most, when a letter or two finds many.
        known.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        known.dedup_by_key(|k| k.0);
        known.truncate(16);
        for (path, weight) in known {
            if let Some((shelf, entry)) = self.order.snapshot.locate(path) {
                // Like a time, as other matches go by: the more, the earlier.
                let count = (weight * 1e6).min(4e9) as u32;
                // Opened once within two months, or more often before.
                let lately = (weight >= 0.25).then_some(u32::MAX - count);
                self.opened.push((shelf, entry, lately));
            }
        }
        self.opened.sort_unstable();
    }
}

// The same over one block, of which most matches are behind the page long
// before all is known of them.
struct Fitted<'a> {
    fits: &'a Fits<'a>,
    block: &'a Block,
    shelf: u32,
    // What the person opened in it.
    opened: &'a [(u32, u32, Option<u32>)],
    // The folder last asked about, where its entries end, and how much
    // worse it makes a match.
    folder: (usize, usize, u8),
    // For each folder, where alternatives ask of its path.
    under: &'a [Under],
    // What the folder at an entry takes, where a term asks.
    takes: &'a dyn Fn(usize) -> Option<u64>,
    // What its folders take, when that is the order.
    listed: Option<Listed<'a>>,
    vendors: Vendors,
}

impl<'a> Fitted<'a> {
    fn new(
        fits: &'a Fits<'a>,
        block: &'a Block,
        shelf: u32,
        under: &'a [Under],
        takes: &'a dyn Fn(usize) -> Option<u64>,
    ) -> Self {
        let from = fits.opened.partition_point(|o| o.0 < shelf);
        let here = fits.opened[from..].partition_point(|o| o.0 == shelf);
        Self {
            fits,
            block,
            shelf,
            opened: &fits.opened[from..from + here],
            folder: (0, 0, 0),
            under,
            takes,
            listed: fits.order.listed(block),
            vendors: Vendors::default(),
        }
    }

    // How well a name fits, by the best of the alternatives it was found by.
    fn rank(&self, ei: usize, at: Option<usize>) -> u8 {
        let (fits, e) = (self.fits, &self.block.entries[ei]);
        let names = self.block.names.as_bytes();
        if fits.ways.is_empty() {
            return fit(names, e, fits.terms(at));
        }
        let under = match self.under {
            [] => 0,
            under => under[self.block.holder(ei)],
        };
        let mut found: Vec<&Finder<'static>> = vec![];
        for ways in &fits.ways {
            let way = ways
                .iter()
                .filter(|w| {
                    let takes = || (self.takes)(ei);
                    all_agree(w.terms, self.block, e, under, &takes, &mut |_| None)
                })
                .min_by_key(|w| fit(names, e, w.finders.iter().map(|f| (f, None))));
            found.extend(way.iter().flat_map(|w| &w.finders));
        }
        fit(
            names,
            e,
            fits.terms(at).chain(found.into_iter().map(|f| (f, None))),
        )
    }

    // Biggest first, whether entry `ei` is a folder that comes after `bar`
    // because the one it lies in does, whose folders are then all let go. A
    // bar only ever comes nearer, so what is once after it stays there.
    fn too_small(&mut self, ei: usize, bar: u64) -> bool {
        let order = self.fits.order;
        let folder = self.block.entries[ei].kind() == Kind::Folder;
        let Some(listed) = self.listed.as_mut().filter(|_| folder && order.descending) else {
            return false;
        };
        let small = listed.most(ei).is_some_and(|b| order.weighed(b) > bar);
        if small {
            listed.rule_out();
        }
        small
    }

    fn hit(&mut self, ei: usize, rank: u8) -> Hit {
        let (order, e) = (self.fits.order, &self.block.entries[ei]);
        let weighed = match &mut self.listed {
            Some(listed) if e.kind() == Kind::Folder => listed.of(ei),
            _ => None,
        };
        Hit {
            dir: self.shelf,
            entry: ei as u32,
            place: match weighed {
                Some(bytes) => order.weighed(bytes),
                None => order.place(self.block, e, rank),
            },
        }
    }

    // Offer the page entry `ei`, in whose name the required term is first
    // found at byte `at`.
    fn offer(&mut self, page: &mut Page<'_>, ei: usize, at: Option<usize>) {
        let fits = self.fits;
        if fits.plain {
            if self.too_small(ei, page.bar.load(Relaxed)) {
                return;
            }
            return page.offer(self.hit(ei, INSIDE));
        }
        let e = &self.block.entries[ei];
        let names = self.block.names.as_bytes();
        if !self.opened.is_empty()
            && let Some(known) = self.opened.iter().find(|o| o.1 == ei as u32)
        {
            let place = match (self.rank(ei, at), known.2) {
                (WHOLE, Some(late)) => u64::from(KNOWN) << 32 | u64::from(late),
                (rank, Some(late)) if rank < INSIDE => u64::from(OPENED) << 32 | u64::from(late),
                // Something opened long ago, or found by a piece of a word,
                // at least is no noise.
                (rank, _) => best(rank.min(WORDS), e),
            };
            return page.offer(Hit {
                place: fits.order.turned(place),
                ..self.hit(ei, INSIDE)
            });
        }
        // Each step only ever makes a match worse, which the other way
        // around rules nothing out.
        let behind =
            |page: &Page<'_>, rank: u8| !fits.order.descending && !page.wants(best(rank, e));
        // The best it can be, from as little as can be told at once.
        let least = match (fits.required, at) {
            _ if !fits.others.is_empty() || !fits.ways.is_empty() => WHOLE,
            (Some(f), Some(at)) => {
                let len = f.needle().len();
                match names.get(e.start as usize + len) {
                    _ if at > 0 => WORDS,
                    _ if len == e.len() => WHOLE,
                    Some(b'.') => BASE,
                    _ => WORDS,
                }
            }
            _ => INSIDE,
        };
        if behind(page, least) {
            return;
        }
        // So few letters are in too many names to look at each closely.
        if let (Some(f), Some(at)) = (fits.required, at)
            && f.needle().len() < 3
            && behind(page, INSIDE)
            && !starts_word(names, e, at)
        {
            return;
        }
        let mut rank = self.rank(ei, at);
        // The folder is asked about last: that is the only part not at hand.
        if behind(page, rank) {
            return;
        }
        // Entries come in the order they are kept.
        if ei >= self.folder.1 {
            let fi = self.block.holder_after(self.folder.0, ei);
            let noisy = self.block.noisy(fi)
                || self.block.vendored(fi)
                    && self.vendors.hold(fits.order.snapshot, self.block, fi);
            let worse = if noisy { NOISY } else { 0 };
            self.folder = (fi, self.block.range(fi).end, worse);
        }
        rank += self.folder.2;
        page.offer(self.hit(ei, rank));
    }
}

fn trim(hits: &mut Vec<Hit>, limit: usize, order: &Order<'_>) {
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit, |a, b| order.compare(a, b));
        hits.truncate(limit);
    }
}

// The paths of a block's folders in turn, and each as `above` has it. What
// two of them share is not folded again: that takes long for letters other
// than ASCII, and all in a folder named with them has those in its path.
#[derive(Default)]
struct Folded {
    path: Vec<u8>,
    text: Vec<u8>,
    // The folders in the path with such a name: where it starts, and where it
    // ends in the path and in the text. All else is as long in both.
    odd: Vec<(usize, usize, usize)>,
}

impl Folded {
    // Take in the next path. Returns how much of the text is as it was.
    fn step(&mut self, walk: &mut Paths<'_>) -> usize {
        let mut shared = walk.next_into(&mut self.path);
        let slash = |b: &u8| *b == SLASH as u8;
        while let Some(&(start, end, _)) = self.odd.last()
            && (end > shared || end == shared && !self.path.get(end).is_none_or(slash))
        {
            shared = shared.min(start);
            self.odd.pop();
        }
        let rest = &self.path[shared..];
        if !rest.is_ascii() && !rest.first().is_some_and(slash) {
            // Folders are folded whole: a mark belongs to what is before it.
            let start = self.path[..shared].iter().rposition(slash);
            shared = start.map_or(0, |at| at + 1);
        }
        let (_, from, to) = self.odd.last().copied().unwrap_or_default();
        let kept = to + shared - from;
        self.text.truncate(kept);
        let mut at = shared;
        for name in self.path[shared..].split_inclusive(slash) {
            if name.is_ascii() {
                self.text.extend(name.iter().map(u8::to_ascii_lowercase));
            } else {
                let bare = name.strip_suffix(&[SLASH as u8]).unwrap_or(name);
                let folded = crate::index::fold(&String::from_utf8_lossy(bare));
                self.text.extend(folded.bytes());
                self.odd.push((at, at + bare.len(), self.text.len()));
                self.text.extend(&name[bare.len()..]);
            }
            at += name.len();
        }
        close(&mut self.text);
        kept
    }
}

// A block's folder paths in turn, tested against each path term.
// What a path shares with the one before is neither folded nor searched
// again.
struct Trail<'a> {
    terms: &'a [Term],
    at: Folded,
    // Where the first match of each term in the text ends.
    ends: Vec<Option<usize>>,
}

impl<'a> Trail<'a> {
    fn new(terms: &'a [Term]) -> Self {
        Self {
            terms,
            at: Folded::default(),
            ends: vec![None; terms.len()],
        }
    }

    // Take the next path in, and whether every term agrees with it.
    fn step(&mut self, walk: &mut Paths<'_>) -> bool {
        let shared = self.at.step(walk);
        let mut all = true;
        for (t, end) in self.terms.iter().zip(&mut self.ends) {
            let Field::Path(f, _) = &t.field else {
                continue;
            };
            if end.is_none_or(|e| e > shared) {
                // No match lies within what is shared alone.
                *end = f.find(&self.at.text, shared);
            }
            all &= end.is_some() != t.negate;
        }
        all
    }
}

// Which plain texts the paths of a block's folders have, each in turn. What
// two paths share is not read again for the next.
struct Climb<'a> {
    texts: Vec<&'a Finder<'static>>,
    at: Folded,
    // For each text where the first one in the path ends, or else up to where
    // there is none.
    found: Vec<Result<usize, usize>>,
}

impl<'a> Climb<'a> {
    fn new(texts: Vec<&'a Finder<'static>>) -> Self {
        Self {
            at: Folded::default(),
            found: vec![Err(0); texts.len()],
            texts,
        }
    }

    fn step(&mut self, walk: &mut Paths<'_>) {
        let shared = self.at.step(walk);
        for found in &mut self.found {
            *found = match *found {
                Ok(end) if end <= shared => Ok(end),
                Ok(_) => Err(0),
                Err(upto) => Err(upto.min(shared)),
            };
        }
    }

    fn has(&mut self, text: usize) -> bool {
        let find = self.texts[text];
        if let Err(upto) = self.found[text] {
            let from = upto.saturating_sub(find.needle().len().saturating_sub(1));
            let at = find.find(&self.at.text[from..]);
            let end = at.map(|at| from + at + find.needle().len());
            self.found[text] = end.ok_or(self.at.text.len());
        }
        self.found[text].is_ok()
    }
}

// Pass on each entry of `span` that has the text in its folded name, once.
pub(crate) fn holding(
    block: &Block,
    span: std::ops::Range<usize>,
    f: &Finder<'_>,
    mut each: impl FnMut(usize),
) {
    let names = block.names.as_bytes();
    let start_of = |i: usize| {
        let entry = block.entries.get(i);
        entry.map_or(names.len(), |e| e.start as usize)
    };
    let (mut ei, end) = (span.start, start_of(span.end));
    while ei < span.end
        && let Some(offset) = f.find(&names[start_of(ei)..end])
    {
        let pos = start_of(ei) + offset;
        ei += block.entries[ei + 1..span.end].partition_point(|e| e.start as usize <= pos);
        // Not where it runs into the next name, or is in a spelling kept
        // only to be shown.
        let e = &block.entries[ei];
        if pos + f.needle().len() <= e.start as usize + e.len() {
            each(ei);
        }
        ei += 1;
    }
}

// Whether the name ends in a dot and one of these.
fn extended(name: &[u8], extensions: &[String]) -> bool {
    extensions.iter().any(|x| {
        name.strip_suffix(x.as_bytes())
            .is_some_and(|stem| stem.last() == Some(&b'.'))
    })
}

/// A query with typing mistakes, and what was searched for instead.
#[derive(Clone, Debug, PartialEq)]
pub struct Corrected {
    pub typed: String,
    pub shown: String,
}

#[derive(Default)]
pub struct Results {
    pub snapshot: Arc<Snapshot>,
    pub total: usize,
    /// No name has what was typed. These are what it may have meant.
    pub loose: bool,
    /// The words were changed to find these, which are `loose` too.
    pub corrected: Option<Corrected>,
    /// The page. What was found inside files comes last and once all names are
    /// on it, however many that makes.
    pub hits: Vec<Hit>,
    /// How long it took. Where plain words are looked for inside files, only
    /// the names, which are shown by then.
    pub elapsed: Duration,
    /// Still reading files: `total` and `hits` are what has been found so far.
    pub partial: bool,
    /// Files that came or changed while the search stands and are still to be
    /// looked into. More may match than `total` says.
    pub unread: usize,
    /// Why nothing was searched for, when a filter could not be understood,
    /// in words for the person who typed it.
    pub problem: Option<String>,
    /// Files of programs were left out, as `Query::own` asks.
    pub left_out: bool,
    // All of them are listed instead, as nothing else was there to list.
    all_the_same: bool,
    // What folders took when their totals decided anything here.
    totals: Option<Arc<Totals>>,
    // The next best hits after the page, up to SPARE of them, so that a
    // page still fills when a change takes some of its hits away.
    spare: Vec<Hit>,
    // The blocks holding at least one match, in index order, and how many
    // each holds.
    folders: Vec<(u32, u32)>,
    // After reading inside files: when that began, the files of which it is
    // not known what they hold, and the `revision` of the words in pictures.
    read: Option<(SystemTime, Vec<Hit>, u64)>,
    // How many documents were given up before their end.
    short: usize,
    // How many of `total` were found only inside files.
    deep: usize,
    // All of those, and what else is known of files, once that is done.
    inside: Option<Arc<inside::Inside>>,
}

const SPARE: usize = 256;

impl Results {
    /// What a later search can start from, whether narrower or the same one
    /// over a later snapshot. Of what was found inside files by plain words
    /// only the record is in it, not the rows.
    pub fn basis(&self) -> Results {
        let names = self.total - self.deep;
        Results {
            snapshot: self.snapshot.clone(),
            total: names,
            hits: self.hits[..self.hits.len().min(names)].to_vec(),
            spare: self.spare.clone(),
            folders: self.folders.clone(),
            loose: self.loose,
            corrected: self.corrected.clone(),
            problem: self.problem.clone(),
            totals: self.totals.clone(),
            read: self.read.clone(),
            short: self.short,
            unread: self.unread,
            inside: self.inside.clone(),
            left_out: self.left_out,
            all_the_same: self.all_the_same,
            ..Results::default()
        }
    }
    /// Whether the row was found only inside the file, or in the words of a
    /// picture, and not by its name.
    pub fn is_inside(&self, index: usize) -> bool {
        index >= self.total - self.deep
    }
    /// How many of `total` were found only inside files.
    pub fn found_inside(&self) -> usize {
        self.deep
    }
    /// Whether plain words were not looked for in every file they could be
    /// in: there were too many, or it took too long.
    pub fn cut_short(&self) -> bool {
        self.inside.as_ref().is_some_and(|i| i.cut)
    }
    /// How many documents were not read to their end because they take more
    /// work than any should. What is looked for may be in the rest of them.
    pub fn unfinished(&self) -> usize {
        self.short
    }
    /// Whether files or pictures are still to be looked into for this search,
    /// which gave these: they came or changed since, and were left for later,
    /// or more words were read in pictures.
    pub fn owes(&self, query: &Query) -> bool {
        let behind = |revision| query.words.is_some() && revision != query.revision();
        self.read.as_ref().is_some_and(|r| behind(r.2))
            || self
                .inside
                .as_ref()
                .is_some_and(|i| i.owes(|r| query.pictures && behind(r)))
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
    /// Whether the folder that holds the item at `path` lists it.
    pub fn lists(&self, path: &Path) -> bool {
        self.locate(path).is_some()
    }

    // The block and the entry there of the item at `path`.
    fn locate(&self, path: &Path) -> Option<(u32, u32)> {
        let (parent, name) = (path.parent()?, path.file_name()?.to_str()?);
        let folded = crate::index::fold(name);
        self.runs.iter().enumerate().find_map(|(r, run)| {
            let ordinal = run.find_path(parent).filter(|&o| !run.dead(o))?;
            let shelf = self
                .shelves
                .partition_point(|s| (s.run as usize, s.start) <= (r, ordinal))
                .checked_sub(1)?;
            let block = &self.shelves[shelf].block;
            let entries = block.range(ordinal - self.shelves[shelf].start);
            // Entries of a folder are in the order of their folded names.
            let text = |e: &Entry| &block.names[e.start as usize..e.start as usize + e.len()];
            let list = &block.entries[entries.clone()];
            let first = list.partition_point(|e| text(e) < folded.as_str());
            let at = (first..list.len())
                .take_while(|&i| text(&list[i]) == folded)
                .find(|&i| crate::index::spelled(&block.names, &list[i]) == name)?;
            Some((shelf as u32, (entries.start + at) as u32))
        })
    }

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
        let (Ok(was), Ok(now)) = (earlier.terms(), self.terms()) else {
            return false;
        };
        // Naming one of these has more of such files read.
        let media = |q: &Query| {
            q.reads_contents()
                .then(|| (q.names_media(), q.words.clone()))
        };
        !was.is_empty()
            && was.iter().all(|w| syntax::implies(&now, w))
            && media(earlier).is_none_or(|m| Some(m) == media(self))
    }

    /// What is wrong with the query, when some filter in it cannot be
    /// understood. Such a query finds nothing.
    pub fn problem(&self) -> Option<String> {
        self.terms().err()
    }

    fn terms(&self) -> Result<Vec<Term>, String> {
        parse(&self.text, self.kind == Some(Kind::Folder))
    }

    // Whether some term, among alternatives too, is one of these.
    fn asks(&self, is: impl Fn(&Field) -> bool) -> bool {
        self.terms().is_ok_and(|terms| syntax::any(&terms, &is))
    }

    // Whether what folders take in all decides which are found, or in what
    // order. A size asks for files unless only folders are wanted.
    fn weighs(&self) -> bool {
        let folders = matches!(self.kind, None | Some(Kind::Folder));
        folders && (self.sort == Sort::Size || self.asks(|f| matches!(f, Field::Size(.., true))))
    }

    // Whether the same names answer it until a block changes. Files are
    // read afresh, and `date:` counts back from now.
    fn settles(&self) -> bool {
        !self.asks(|f| matches!(f, Field::Content(..) | Field::Date(..)))
    }

    /// What a query that found nothing may have meant. Several words may name
    /// the folder too, as `atlas readme` does Atlas/README.md. One word may
    /// be the starts of words, as `qr26` is of Quarterly Report 2026. Filters
    /// and words left out hold as they are. None when there is nothing like it
    /// either.
    pub fn loosely(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let start = Instant::now();
        let (terms, rest) = syntax::parse_loose(&self.text, self.kind == Some(Kind::Folder))?;
        let (paths, rest): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|t| matches!(t.field, Field::Path(..)));
        let texts = syntax::paths(&rest);
        // Of a word with a slash in it, what the folder's path is to end with
        // and the name to begin with.
        let edges: Vec<Option<(&[u8], Finder)>> = terms
            .iter()
            .map(|f| {
                let word = f.needle();
                let (head, tail) = word.split_at(memchr::memrchr(SLASH as u8, word)? + 1);
                (!tail.is_empty()).then(|| (head, Finder::new(tail).into_owned()))
            })
            .collect();
        let short = match &terms[..] {
            _ if !self.within.is_empty() || terms.len() > 16 => return None,
            [] => return None,
            [one] => {
                let word = one.needle();
                if !(2..=24).contains(&word.len()) || !word.iter().all(u8::is_ascii_alphanumeric) {
                    return None;
                }
                Some(word)
            }
            _ => None,
        };
        // What a block is to have for a name in it to have each word.
        let needs: Vec<_> = terms
            .iter()
            .zip(&edges)
            .map(|(f, edge)| edge.as_ref().map_or(f, |(_, tail)| tail).needle())
            .map(|text| Needs::of(std::iter::once(text)))
            .collect();
        let order = self.order(&snapshot);
        let weighs = syntax::any(&rest, &|f| matches!(f, Field::Size(.., true)));
        let look = |shelves: &std::ops::Range<usize>| -> Option<(usize, Vec<Hit>)> {
            let (mut total, mut hits) = (0, vec![]);
            for si in shelves.clone() {
                if cancel() {
                    return None;
                }
                let block = &*snapshot.shelves[si].block;
                // The words that some name in it may have, a bit each. The
                // others have to be in the path.
                let mut near = 0_u16;
                for (i, needs) in needs.iter().enumerate() {
                    near |= u16::from(needs.may_be_in(block)) << i;
                }
                if near == 0 && short.is_none() {
                    continue;
                }
                let mut climb = Climb::new(terms.iter().collect());
                let names = block.names.as_bytes();
                let mut walk = block.paths();
                let mut listed = order.listed(block);
                let weighed = order.totals.as_deref().filter(|_| weighs);
                let weighed = weighed.map(|totals| RefCell::new(Listed::new(totals, block)));
                let mut vendors = Vendors::default();
                let mut at = 0;
                for fi in snapshot.live(si, self.scope.as_deref()) {
                    // The terms the folder's own path has, a bit each.
                    let mut has = 0_u16;
                    // Those of which it has the end.
                    let mut ends = 0_u16;
                    let mut beneath = 0;
                    if short.is_none() || !paths.is_empty() || !texts.is_empty() {
                        while at <= fi {
                            climb.step(&mut walk);
                            at += 1;
                        }
                        let far = |i: &usize| near >> i & 1 == 0;
                        if short.is_none() && !(0..terms.len()).filter(far).all(|i| climb.has(i)) {
                            continue;
                        }
                        let holds = |t: &Term| match &t.field {
                            Field::Path(f, _) => f.is_in(&climb.at.text) != t.negate,
                            _ => true,
                        };
                        if !paths.iter().all(holds) {
                            continue;
                        }
                        beneath = under(&texts, &climb.at.path);
                        for (i, edge) in edges.iter().enumerate() {
                            has |= u16::from(climb.has(i)) << i;
                            let edge = edge.as_ref().is_some_and(|e| climb.at.text.ends_with(e.0));
                            ends |= u16::from(edge) << i;
                        }
                        // No name has them all, so the folder has to help.
                        if short.is_none() && has | ends == 0 {
                            continue;
                        }
                    }
                    let mut noisy = None;
                    for ei in block.range(fi) {
                        let e = &block.entries[ei];
                        if self.kind.is_some_and(|k| k != e.kind()) {
                            continue;
                        }
                        let mut rank = match short {
                            Some(word) => match shortens(word, names, e) {
                                Some(skipped) => skipped,
                                None => continue,
                            },
                            None => {
                                let start = e.start as usize;
                                let name = &names[start..start + e.len()];
                                let own = |i: usize| match &edges[i] {
                                    Some((_, tail)) => {
                                        ends >> i & 1 != 0 && name.starts_with(tail.needle())
                                    }
                                    None => terms[i].find(name).is_some(),
                                };
                                // First those that the path has not.
                                let left = |i: &usize| has >> i & 1 == 0;
                                if !(0..terms.len()).filter(left).all(own) {
                                    continue;
                                }
                                let here = (0..terms.len())
                                    .fold(0_u16, |here, i| here | u16::from(own(i)) << i);
                                // The name itself is at least one of them.
                                if here == 0 {
                                    continue;
                                }
                                let own = terms.iter().zip(&edges).enumerate();
                                let own = own.filter(|(i, _)| here >> i & 1 != 0);
                                let text = |(f, edge)| match edge {
                                    &Some((_, ref tail)) => tail,
                                    None => f,
                                };
                                fit(names, e, own.map(|(_, t)| (text(t), None)))
                            }
                        };
                        let takes = || weighed.as_ref()?.borrow_mut().of(ei);
                        if !all_agree(&rest, block, e, beneath, &takes, &mut |_| None) {
                            continue;
                        }
                        if *noisy.get_or_insert_with(|| {
                            block.noisy(fi)
                                || block.vendored(fi) && vendors.hold(&snapshot, block, fi)
                        }) {
                            rank += NOISY;
                        }
                        total += 1;
                        let weighed = match &mut listed {
                            Some(listed) if e.kind() == Kind::Folder => listed.of(ei),
                            _ => None,
                        };
                        hits.push(Hit {
                            dir: si as u32,
                            entry: ei as u32,
                            place: match weighed {
                                Some(bytes) => order.weighed(bytes),
                                None => order.place(block, e, rank),
                            },
                        });
                    }
                }
                trim(&mut hits, self.limit, &order);
            }
            Some((total, hits))
        };
        let threads = crate::system::cores();
        let count = snapshot.shelves.len();
        let size = count / (threads * 4) + 1;
        let shares: Vec<_> = (0..count)
            .step_by(size)
            .map(|from| from..(from + size).min(count))
            .collect();
        let (mut total, mut hits) = (0, vec![]);
        for part in crate::system::spread(&shares, threads, look) {
            let (n, found) = part?;
            total += n;
            hits.extend(found);
        }
        if total == 0 {
            return None;
        }
        hits.sort_unstable_by(|a, b| order.compare(a, b));
        hits.truncate(self.limit);
        Some(Results {
            total,
            hits,
            loose: true,
            elapsed: start.elapsed(),
            snapshot,
            ..Results::default()
        })
    }

    /// Whether this query reads inside files, as `content:` asks.
    pub fn reads_contents(&self) -> bool {
        self.asks(|f| matches!(f, Field::Content(..)))
    }

    /// Whether anything but names is looked into.
    pub fn looks_inside(&self) -> bool {
        self.inside || self.pictures || self.reads_contents()
    }

    pub fn search(
        &self,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        self.answer(None, snapshot, cancel, None)
    }

    /// Search again where an earlier search over the same snapshot found
    /// matches, for a query that `narrows` it: no other folder can match.
    /// Plain words are looked for in names alone.
    pub fn refine(&self, earlier: &Results, cancel: impl Fn() -> bool + Sync) -> Option<Results> {
        self.refine_live(earlier, cancel, None)
    }

    fn refine_live(
        &self,
        earlier: &Results,
        cancel: impl Fn() -> bool + Sync,
        show: Show<'_>,
    ) -> Option<Results> {
        // Where most folders matched, going through the list costs more
        // than the few folders it leaves out.
        let within = (earlier.folders.len() * 2 < earlier.snapshot.shelves.len())
            .then(|| earlier.folders.iter().map(|f| f.0).collect::<Vec<_>>());
        let within = within.as_deref();
        self.search_within(earlier.snapshot.clone(), within, cancel, show, None)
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
        self.answer(Some((was, earlier)), snapshot, cancel, None)
    }

    /// The same as `follow`, or as `search` with no search before it, but a
    /// search that reads inside files hands `show` what it has found so far
    /// a few times a second until it is done. Where plain words are looked for
    /// inside files, the names come first, and files are opened only after a
    /// short pause, for a person who types on.
    pub fn search_live(
        &self,
        before: Option<(&Query, &Results)>,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
        show: &mut dyn FnMut(Results),
    ) -> Option<Results> {
        self.answer(before, snapshot, cancel, Some(show))
    }

    fn answer(
        &self,
        before: Option<(&Query, &Results)>,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
        show: Show<'_>,
    ) -> Option<Results> {
        if let Some(terms) = self.inside_terms() {
            return self.with_inside(&terms, before, snapshot, &cancel, show, &inside::BOUNDS);
        }
        // Rows found inside files are nothing a search of names can go by.
        let names = before.filter(|b| b.1.deep > 0).map(|b| b.1.basis());
        let before = before.map(|(was, earlier)| (was, names.as_ref().unwrap_or(earlier)));
        if self.starts() {
            return self.start_list(before, snapshot, &cancel);
        }
        self.follow_live(before, snapshot, cancel, show)
    }

    fn follow_live(
        &self,
        before: Option<(&Query, &Results)>,
        snapshot: Arc<Snapshot>,
        cancel: impl Fn() -> bool + Sync,
        show: Show<'_>,
    ) -> Option<Results> {
        let Some((was, earlier)) = before else {
            return self.search_within(snapshot, None, cancel, show, None);
        };
        if was.reads_contents() {
            // The index does not tell of every change to a file. Those that
            // did not change need not be read again.
            let known = Known::of(self, was, earlier);
            return self.search_within(snapshot, None, cancel, show, known);
        }
        let same = self == was && self.settles();
        // A query that cannot be understood says so again.
        if !same && !self.narrows(was) || earlier.problem.is_some() {
            return self.search_within(snapshot, None, cancel, show, None);
        }
        if Arc::ptr_eq(&snapshot, &earlier.snapshot) {
            return self.refine_live(earlier, cancel, show);
        }
        let start = Instant::now();
        // A folder's total changes with what lies beneath it, wherever that
        // is, so no block can be passed over.
        if self.weighs()
            && snapshot.sizes.at(&snapshot).as_ref().map(Arc::as_ptr)
                != earlier.totals.as_ref().map(Arc::as_ptr)
        {
            return self.search_within(snapshot, None, cancel, show, None);
        }
        let old = &*earlier.snapshot;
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
        let starts = self.starts();
        for (i, known) in carried(old, &snapshot).into_iter().enumerate() {
            // Whether a `vendor` folder is left out goes by the folder above
            // it, which may be in a block that changed.
            let asks = || starts && snapshot.shelves[i].block.any_vendored();
            match known.filter(|_| !asks()) {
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
            return self.search_within(snapshot, None, cancel, show, None);
        }
        let fresh = self.search_within(snapshot.clone(), Some(&search), &cancel, show, None)?;
        if !same {
            return Some(Results {
                elapsed: start.elapsed(),
                ..fresh
            });
        }
        // The last of them may have gone.
        let left_out = fresh.left_out
            || earlier.left_out
                && start::Programs::of(self, &snapshot).is_some_and(|p| p.leave_out());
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
                // Only names are settled, so there is nothing to show yet.
                return self.search_within(snapshot, None, cancel, None, None);
            }
        }
        folders.extend(fresh.folders);
        folders.sort_unstable();
        let spare = self.split(&mut hits);
        Some(Results {
            corrected: None,
            partial: false,
            loose: false,
            problem: None,
            left_out,
            all_the_same: false,
            totals: order.totals.clone(),
            snapshot,
            total,
            hits,
            spare,
            elapsed: start.elapsed(),
            folders,
            read: None,
            short: 0,
            unread: 0,
            deep: 0,
            inside: None,
        })
    }

    fn order<'a>(&self, snapshot: &'a Snapshot) -> Order<'a> {
        Order {
            snapshot,
            sort: self.sort,
            descending: self.descending,
            totals: self.weighs().then(|| snapshot.sizes.at(snapshot)).flatten(),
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
        show: Show<'_>,
        known: Option<Known>,
    ) -> Option<Results> {
        let start = Instant::now();
        let terms = match self.terms() {
            Ok(terms) => terms,
            Err(problem) => {
                return Some(Results {
                    snapshot,
                    problem: Some(problem),
                    elapsed: start.elapsed(),
                    ..Results::default()
                });
            }
        };
        let (paths, mut terms): (Vec<_>, Vec<_>) = terms
            .into_iter()
            .partition(|t| matches!(t.field, Field::Path(..)));
        // Fields kept in the entry itself are told before a name is read.
        terms.sort_by_key(|t| t.field.cost());
        // The kinds a file with one of the wanted extensions can be: its
        // kind comes from its extension alone.
        let mut kinds = [true; Kind::ALL.len()];
        // Within which sizes and dates it all is: compared straight away,
        // which is the quickest to do for every entry there is.
        let (mut sizes, mut dates) = (0..=u64::MAX, i64::MIN..=i64::MAX);
        terms.retain(|term| {
            let mut these = [false; Kind::ALL.len()];
            match &term.field {
                Field::Extension(list) if !term.negate => {
                    for x in list {
                        these[Kind::of(&format!(".{x}")) as usize] = true;
                    }
                }
                Field::Folder => {
                    these = [term.negate; Kind::ALL.len()];
                    these[Kind::Folder as usize] = !term.negate;
                }
                Field::Size(from, to, false) if !term.negate => {
                    sizes = *sizes.start().max(from)..=*sizes.end().min(to);
                    these = [true; Kind::ALL.len()];
                    these[Kind::Folder as usize] = false;
                }
                Field::Date(from, to) if !term.negate => {
                    dates = *dates.start().max(from)..=*dates.end().min(to);
                    return false;
                }
                _ => return true,
            }
            kinds.iter_mut().zip(these).for_each(|(k, t)| *k &= t);
            matches!(term.field, Field::Extension(_))
        });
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
        // Whether where it is in a name tells how well the name fits.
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
                    Field::Glob(g) if !t.negate => {
                        Some(Finder::new(g.literal().as_bytes()).into_owned())
                    }
                    _ => None,
                })
                .filter(|f| !f.needle().is_empty())
                .or_else(|| {
                    ranks = false;
                    x
                }),
        };
        // Without one, text of which every match has at least one: that of the
        // alternatives that tell the most.
        let ways: Vec<&[Vec<Term>]> = terms
            .iter()
            .filter_map(|t| match &t.field {
                Field::Any(ways) => Some(&**ways),
                _ => None,
            })
            .collect();
        let either = ways
            .iter()
            .filter(|_| required.is_none())
            .filter_map(|ways| literals(ways))
            .max_by_key(|all| all.iter().map(|f| f.needle().len()).min())
            .unwrap_or_default();
        let texts = syntax::paths(&terms);
        let order = self.order(&snapshot);
        let mut fits = Fits {
            order: &order,
            // With nothing typed, the newest come first wherever they are.
            plain: self.sort != Sort::Best || self.text.trim().is_empty(),
            opened: vec![],
            required: required.as_ref().filter(|_| ranks),
            others: terms
                .iter()
                .filter_map(|t| match &t.field {
                    Field::Name(f) if !t.negate => Some(f),
                    _ => None,
                })
                .collect(),
            ways: ways
                .iter()
                .map(|ways| ways.iter().map(|w| Way::new(w)).collect())
                .collect(),
        };
        if let Some(all) = &self.opened {
            fits.recall(all);
        }
        let (scoped, allowed) = self.allowed(&snapshot);
        // A few more than the page, unless only the count is asked for.
        let limit = match self.limit {
            0 => 0,
            n => n.saturating_add(SPARE),
        };
        let reads = syntax::any(&terms, &|f| matches!(f, Field::Content(..)));
        // What a file holds is looked at once a share of the names is done.
        // Until then none can be let go.
        let most = if reads { usize::MAX } else { limit };
        // A folder holds no text.
        if terms
            .iter()
            .any(|t| matches!(t.field, Field::Content(..)) && !t.negate)
        {
            kinds[Kind::Folder as usize] = false;
        }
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
        let or_needs: Vec<Needs> = either
            .iter()
            .map(|f| Needs::of(std::iter::once(f.needle())))
            .collect();
        let weighs = syntax::any(&terms, &|f| matches!(f, Field::Size(.., true)));
        // Every entry of an allowed folder matches.
        let ranged = sizes != (0..=u64::MAX) || dates != (i64::MIN..=i64::MAX);
        let every =
            required.is_none() && terms.is_empty() && !ranged && kinds == [true; Kind::ALL.len()];
        let programs = start::Programs::of(self, &snapshot);
        let left_out = AtomicBool::new(false);
        let bar = AtomicU64::new(u64::MAX);
        // The best k of all blocks are among the best k of each share of
        // them, so shares can be searched apart and merged exactly.
        let at = |pos: usize| within.map_or(pos, |w| w[pos] as usize);
        let scan = |shelves: std::ops::Range<usize>| -> Option<Share> {
            let mut total = 0;
            let mut folders = vec![];
            let mut page = Page {
                order: &order,
                limit: most,
                batch: most.saturating_mul(2).max(256),
                hits: vec![],
                cutoff: None,
                bar: &bar,
            };
            let mut spans: Vec<std::ops::Range<usize>> = vec![];
            let mut found: Vec<u32> = vec![];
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
                if !needs.may_be_in(block)
                    || !or_needs.is_empty() && !or_needs.iter().any(|n| n.may_be_in(block))
                {
                    continue;
                }
                let mut has = vec![];
                if !texts.is_empty() {
                    let (mut walk, mut path) = (block.paths(), vec![]);
                    has.extend((0..block.len()).map(|_| {
                        walk.next_into(&mut path);
                        under(&texts, &path)
                    }));
                }
                // The entries of folders that can match, those of folders
                // next to each other as one.
                spans.clear();
                let all = !run.any_dead(span.clone())
                    && (!scoped
                        || ranges
                            .iter()
                            .any(|r| r.start <= span.start && span.end <= r.end));
                if let Some(programs) = &programs {
                    // With nothing typed there is no term to go by.
                    let live = |fi: usize| all || !run.dead(shelf.start + fi);
                    if programs.others(si, live, &mut spans) {
                        left_out.store(true, Relaxed);
                    }
                } else if all && paths.is_empty() && has.is_empty() {
                    spans.push(0..block.entries.len());
                } else {
                    let mut walk = block.paths();
                    let mut trail = Trail::new(&paths);
                    for fi in 0..block.len() {
                        if !paths.is_empty() && !trail.step(&mut walk)
                            || has.get(fi).is_some_and(|&u| !syntax::possible(&terms, u))
                        {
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
                // What the folder at an entry takes, where a term asks.
                let weighed = order.totals.as_deref().filter(|_| weighs);
                let weighed = weighed.map(|totals| RefCell::new(Listed::new(totals, block)));
                let takes = |ei: usize| weighed.as_ref()?.borrow_mut().of(ei);
                // Whether an entry agrees with the terms still to be tested.
                let test = |ei: usize, e: &Entry| -> bool {
                    kinds[e.kind() as usize]
                        && (!ranged || sizes.contains(&e.size()) && dates.contains(&e.modified()))
                        && terms.iter().all(|term| {
                            let found = match &term.field {
                                // Read later, once everything else agrees.
                                Field::Content(..) => return true,
                                Field::Any(ways) => {
                                    let under = match &*has {
                                        [] => 0,
                                        has => has[block.holder(ei)],
                                    };
                                    ways.iter().any(|w| {
                                        all_agree(w, block, e, under, &|| takes(ei), &mut |_| None)
                                    })
                                }
                                field => agrees(field, block, e, || takes(ei)),
                            };
                            found != term.negate
                        })
                };
                let mut fitted = Fitted::new(&fits, block, si as u32, &has, &takes);
                let mut looked = 0;
                for span in &spans {
                    if let Some(f) = &required {
                        let len = f.needle().len();
                        let find = |text: &[u8]| match f.needle() {
                            // A letter is in nearly every name.
                            [one] => memchr::memchr(*one, text),
                            _ => f.find(text),
                        };
                        let end = start_of(span.end);
                        let mut ei = span.start;
                        let mut from = start_of(ei);
                        while ei < span.end
                            && let Some(offset) = find(&names[from..end])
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
                                if test(ei, e) {
                                    total += 1;
                                    if most > 0 {
                                        fitted.offer(&mut page, ei, Some(pos - start));
                                    }
                                }
                                looked += 1;
                                if looked % 4096 == 0 && cancel() {
                                    return None;
                                }
                            }
                            ei += 1;
                            from = start_of(ei);
                        }
                    } else if every {
                        total += span.len();
                        if most == 0 {
                            continue;
                        }
                        if self.sort == Sort::Name {
                            // Each folder is in this order already: once one
                            // name comes too late, so does the rest.
                            let mut fi = block.holder(span.start);
                            while fi < block.len() && block.range(fi).start < span.end {
                                let r = block.range(fi);
                                let mut each = |ei: usize| {
                                    let hit = fitted.hit(ei, INSIDE);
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
                            if fitted.too_small(ei, wanted) {
                                continue;
                            }
                            let hit = fitted.hit(ei, INSIDE);
                            if hit.place <= wanted {
                                page.offer(hit);
                                wanted = bar.load(Relaxed);
                            }
                        }
                    } else if !either.is_empty() {
                        // The entries with any of the texts, each once.
                        found.clear();
                        for f in &either {
                            holding(block, span.clone(), f, |ei| found.push(ei as u32));
                            if cancel() {
                                return None;
                            }
                        }
                        found.sort_unstable();
                        found.dedup();
                        for (n, &ei) in found.iter().enumerate() {
                            if n % 4096 == 0 && cancel() {
                                return None;
                            }
                            if test(ei as usize, &block.entries[ei as usize]) {
                                total += 1;
                                if most > 0 {
                                    fitted.offer(&mut page, ei as usize, None);
                                }
                            }
                        }
                    } else {
                        for ei in span.clone() {
                            if ei % 4096 == 0 && cancel() {
                                return None;
                            }
                            if test(ei, &block.entries[ei]) {
                                total += 1;
                                if most > 0 {
                                    fitted.offer(&mut page, ei, None);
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
        let mut total = 0;
        let mut hits = Vec::new();
        let mut folders = vec![];
        let (mut read, mut short) = (None, 0);
        if reads {
            let named = self.names_media();
            let (began, revision) = (SystemTime::now(), self.revision());
            let reading = Reading {
                snapshot: &snapshot,
                terms: &terms,
                texts: &texts,
                limit,
                page: self.limit,
                threads,
                start,
                order: &order,
                named: named.as_deref(),
                words: self.words.as_deref(),
                known,
                unsure: Mutex::default(),
                short: Mutex::default(),
                until: None,
                whole: false,
                late: AtomicBool::new(false),
                plain: false,
                compose: None,
            };
            (total, hits, folders) = reading.run(&shares, &scan, &cancel, show)?;
            short = reading.short.into_inner().unwrap().len();
            read = Some((began, reading.unsure.into_inner().unwrap(), revision));
        } else {
            for part in crate::system::spread(&shares, threads, |share| scan(share.clone())) {
                let (n, found, held) = part?;
                total += n;
                hits.extend(found);
                folders.extend(held);
            }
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
            corrected: None,
            partial: false,
            loose: false,
            problem: None,
            left_out: left_out.into_inner(),
            all_the_same: false,
            totals: order.totals.clone(),
            snapshot,
            total,
            hits,
            spare,
            elapsed: start.elapsed(),
            folders,
            read,
            short,
            unread: 0,
            deep: 0,
            inside: None,
        })
    }

    // The folders of each run that the scope and the caller's limits allow: a
    // range for each, since everything beneath a folder directly follows it.
    // The first says whether there is any limit.
    fn allowed(&self, snapshot: &Snapshot) -> (bool, Vec<Vec<std::ops::Range<usize>>>) {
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
        (scoped, allowed)
    }

    fn revision(&self) -> u64 {
        self.words.as_ref().map_or(0, |w| w.revision())
    }

    // The extensions of pictures, video and sound this search names in any
    // way. None where it is about nothing but such files.
    fn names_media(&self) -> Option<Vec<String>> {
        if matches!(self.kind, Some(Kind::Image | Kind::Video | Kind::Audio)) {
            return None;
        }
        let text = self.text.to_ascii_lowercase();
        let words = text.split(|c: char| !c.is_ascii_alphanumeric());
        let named = words.filter(|w| media(w));
        Some(named.map(String::from).collect())
    }
}

// For each block of `new` which one of `old` it is, if its folders still are
// what they were.
fn carried(old: &Snapshot, new: &Snapshot) -> Vec<Option<usize>> {
    let shelves = old.shelves.iter().enumerate();
    let mut places: HashMap<*const Block, usize> =
        shelves.map(|(i, s)| (Arc::as_ptr(&s.block), i)).collect();
    let was = |shelf: &crate::index::Shelf| {
        let block = Arc::as_ptr(&shelf.block);
        let o = *places.get(&block)?;
        let at = &old.shelves[o];
        let (a, b) = (&old.runs[at.run as usize], &new.runs[shelf.run as usize]);
        let same = a.same_dead(at.start, b, shelf.start, shelf.block.len());
        // Each stands for one.
        same.then(|| places.remove(&block)).flatten()
    };
    new.shelves.iter().map(was).collect()
}

// Sorts, but for no longer than that is wanted.
fn sort_while<T>(
    some: &mut [T],
    order: &impl Fn(&T, &T) -> Ordering,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Option<()> {
    if cancel() {
        return None;
    }
    if some.len() <= 1 << 13 {
        some.sort_unstable_by(order);
        return Some(());
    }
    let (first, _, last) = some.select_nth_unstable_by(some.len() / 2, order);
    sort_while(first, order, cancel)?;
    sort_while(last, order, cancel)
}

// What a finished search inside files says of files now: one that has not
// changed since still holds what it held.
struct Known {
    // Where the blocks it looked at were, by their addresses.
    blocks: HashMap<usize, u32>,
    found: HashSet<(u32, u32)>,
    unsure: HashSet<(u32, u32)>,
    since: SystemTime,
    // The very same search, so a file found then is found now.
    same: bool,
    // The words of pictures are what they were.
    pictures: bool,
    // The only files anything is known of, in order. None for all.
    seen: Option<Arc<inside::Inside>>,
}

impl Known {
    fn of(now: &Query, was: &Query, earlier: &Results) -> Option<Self> {
        let (since, unsure, revision) = earlier.read.as_ref()?;
        // Counting back from now, another day may have begun.
        let same = now == was && !now.asks(|f| matches!(f, Field::Date(..)));
        let whole = earlier.total == earlier.hits.len() + earlier.spare.len();
        // Where the clock was set back, no time tells what came later.
        if !whole || !same && !now.narrows(was) || *since > SystemTime::now() {
            return None;
        }
        let shelves = earlier.snapshot.shelves.iter().enumerate();
        let all = |hits: &mut dyn Iterator<Item = &Hit>| hits.map(|h| (h.dir, h.entry)).collect();
        Some(Self {
            blocks: shelves
                .map(|(i, s)| (Arc::as_ptr(&s.block).addr(), i as u32))
                .collect(),
            found: all(&mut earlier.hits.iter().chain(&earlier.spare)),
            unsure: all(&mut unsure.iter()),
            since: *since,
            same,
            pictures: *revision == now.revision(),
            seen: None,
        })
    }

    // Whether the file is among those to find, unless it has to be read.
    fn tells(&self, block: &Block, entry: u32, path: &Path) -> Option<bool> {
        let at = (*self.blocks.get(&std::ptr::from_ref(block).addr())?, entry);
        let found = self.found.contains(&at);
        if found && !self.same
            || self.unsure.contains(&at)
            || self.seen.as_ref().is_some_and(|i| !i.saw(at))
            || !self.pictures && block.entries[entry as usize].kind() == Kind::Image
        {
            return None;
        }
        // The words a picture had go by what the index says of it, which is
        // the same as long as its block is.
        let words = self.seen.is_some() && block.entries[entry as usize].kind() == Kind::Image;
        (words || crate::system::unchanged(path, self.since)).then_some(found)
    }
}

// The second half of a search inside files: the names that fit are known,
// and their files are read, each by whichever thread is free, so neither a
// large file nor a folder with many holds the rest up.
struct Reading<'a> {
    snapshot: &'a Arc<Snapshot>,
    terms: &'a [Term],
    // What alternatives ask of a folder's path.
    texts: &'a [&'a Above],
    // How many of the best to keep, and how many of them a page shows.
    limit: usize,
    page: usize,
    threads: usize,
    start: Instant,
    order: &'a Order<'a>,
    named: Option<&'a [String]>,
    words: Option<&'a Words>,
    known: Option<Known>,
    // Files that could not be read.
    unsure: Mutex<Vec<Hit>>,
    // Those of them given up before their end for the work they take.
    short: Mutex<Vec<(u32, u32)>>,
    // When to stop, and whether a file was given up on for that. With `whole`
    // those begun by then are read to their end.
    until: Option<Instant>,
    whole: bool,
    late: AtomicBool,
    // For plain words, of which what is found has a place of its own and no
    // picture is opened.
    plain: bool,
    // The page with what was found put after the names, unless it is not
    // wanted any more.
    compose: Option<&'a (dyn Fn(Vec<Hit>) -> Option<Results> + Sync)>,
}

// Whether the file is one that takes work to read.
fn is_document(snapshot: &Snapshot, hit: &Hit) -> bool {
    let block = &snapshot.shelves[hit.dir as usize].block;
    let e = &block.entries[hit.entry as usize];
    let name = &block.names[e.start as usize..][..e.len()];
    name.rsplit_once('.')
        .is_some_and(|n| crate::documents::known(n.1))
}

// Files gathered before they are read: enough to keep every thread busy,
// few enough to cost little memory however many files there are.
const WINDOW: usize = 1 << 16;

impl Reading<'_> {
    // The files that could not be read, or not to their end, in the order of
    // the index, and whether that was for the work they take.
    fn unread(self) -> Vec<((u32, u32), bool)> {
        let mut short = self.short.into_inner().unwrap();
        short.sort_unstable();
        let unsure = self.unsure.into_inner().unwrap();
        let of = |h: &Hit| {
            let at = (h.dir, h.entry);
            (at, short.binary_search(&at).is_ok())
        };
        let mut all: Vec<_> = unsure.iter().map(of).collect();
        all.sort_unstable();
        all
    }

    fn run(
        &self,
        shares: &[std::ops::Range<usize>],
        scan: &(dyn Fn(std::ops::Range<usize>) -> Option<Share> + Sync),
        cancel: &(dyn Fn() -> bool + Sync),
        mut show: Show<'_>,
    ) -> Option<Share> {
        let (mut total, mut hits) = (0, vec![]);
        let mut held = std::collections::BTreeMap::new();
        let mut waiting = vec![];
        for (n, some) in shares.chunks(self.threads).enumerate() {
            for part in crate::system::spread(some, self.threads, |s| scan(s.clone())) {
                waiting.extend(part?.1);
            }
            if waiting.len() < WINDOW && (n + 1) * self.threads < shares.len() {
                continue;
            }
            let quick = self.line_up(&mut waiting);
            let files = waiting.split_at(quick);
            let (found, _) = self.read(files, cancel, (total, &hits), &mut show)?;
            waiting.clear();
            total += found.len();
            for hit in &found {
                *held.entry(hit.dir).or_insert(0) += 1;
            }
            hits.extend(found);
            trim(&mut hits, self.limit, self.order);
        }
        Some((total, hits, held.into_iter().collect()))
    }

    // Files only to be read, and after them the documents, which take work as
    // well. Returns how many are of the first.
    fn line_up(&self, files: &mut [Hit]) -> usize {
        let some: Vec<_> = files.chunks(files.len() / self.threads + 1).collect();
        let document = |hit: &Hit| is_document(self.snapshot, hit);
        let work = |some: &&[Hit]| some.iter().map(document).collect::<Vec<_>>();
        let which = crate::system::spread(&some, self.threads, work).concat();
        let mut quick = 0;
        for (i, document) in which.into_iter().enumerate() {
            if !document {
                files.swap(quick, i);
                quick += 1;
            }
        }
        let (files, documents) = files.split_at_mut(quick);
        self.sort(files);
        self.sort(documents);
        quick
    }

    // The files the page would show first, then the rest as they lie in the
    // index, which reads each folder's files together.
    fn sort(&self, files: &mut [Hit]) {
        const FIRST: usize = 256;
        if files.len() > FIRST {
            files.select_nth_unstable_by(FIRST, |a, b| self.order.compare(a, b));
            files[FIRST..].sort_unstable_by_key(|h| (h.dir, h.entry));
        }
        let first = files.len().min(FIRST);
        files[..first].sort_unstable_by(|a, b| self.order.compare(a, b));
    }

    // Those of the files and `documents` that hold what is looked for.
    // `before` is the count and the best hits of the files read earlier. Also
    // gives how many of the files and of the documents were begun with.
    fn read(
        &self,
        (files, documents): (&[Hit], &[Hit]),
        cancel: &(dyn Fn() -> bool + Sync),
        before: (usize, &[Hit]),
        show: &mut Show<'_>,
    ) -> Option<(Vec<Hit>, [usize; 2])> {
        let next = [AtomicUsize::new(0), AtomicUsize::new(0)];
        let found = Mutex::new((vec![], 0));
        let done = Condvar::new();
        // Reading mostly waits for the disk, which answers many requests in
        // about the time of one. Where the files are in memory, more threads
        // than cores cost nothing that can be measured.
        const READERS: usize = 16;
        // Documents keep a core busy each, and take memory. So only as many
        // threads as there are cores turn to them, and do so first, so that
        // neither they nor plain files keep the others waiting.
        let busy = self.threads.min(documents.len());
        let threads = busy + self.threads.max(READERS).min(files.len());
        let threads = threads.min(self.threads.max(READERS));
        let work = |thread: usize| {
            crate::system::give_way();
            let mut reader = Reader::new(self.named);
            // The folder of the last file, which most often has the next.
            let mut folder: Option<(u32, usize, PathBuf)> = None;
            let late = || self.until.is_some_and(|until| Instant::now() > until);
            let stop = || cancel() || late();
            while !stop() {
                let first = || documents.get(next[0].fetch_add(1, Relaxed));
                let hit = (thread < busy).then(first).flatten();
                let Some(hit) = hit.or_else(|| files.get(next[1].fetch_add(1, Relaxed))) else {
                    break;
                };
                let (d, e) = self.snapshot.resolve(*hit);
                if folder
                    .as_ref()
                    .is_none_or(|f| (f.0, f.1) != (hit.dir, d.index))
                {
                    folder = Some((hit.dir, d.index, d.path()));
                }
                let path = folder.as_ref().map(|f| f.2.join(&*d.name(e)));
                let mut holds = |needle: &Needle| {
                    let Some(path) = path.as_ref().filter(|_| e.kind() != Kind::Folder) else {
                        return false;
                    };
                    if e.kind() == Kind::Image {
                        let shown = self.words;
                        let shown = shown.and_then(|w| reader.shows(w, path, e, needle, cancel));
                        // No picture is opened for a plain word.
                        if let Some(found) = shown.or(self.plain.then_some(false)) {
                            return found;
                        }
                    }
                    match self.whole {
                        true => reader.holds(path, needle, cancel),
                        false => reader.holds(path, needle, &stop),
                    }
                };
                let told = match (&self.known, &path) {
                    (Some(known), Some(path)) if e.kind() != Kind::Folder => {
                        known.tells(d.block, hit.entry, path)
                    }
                    _ => None,
                };
                let mut agrees = |t: &Term| match &t.field {
                    Field::Content(needle) => holds(needle) != t.negate,
                    Field::Word(name, needle) => named(name, d.block, e) || holds(needle),
                    Field::Any(ways) => {
                        let above = match self.texts {
                            [] => vec![],
                            _ => d.path().into_os_string().into_encoded_bytes(),
                        };
                        let under = under(self.texts, &above);
                        let takes = || self.order.totals.as_ref()?.folder(path.as_ref()?);
                        ways.iter().any(|way| {
                            all_agree(way, d.block, e, under, &takes, &mut |n| Some(holds(n)))
                        })
                    }
                    _ => true,
                };
                let fits = told.unwrap_or_else(|| self.terms.iter().all(&mut agrees));
                // A file given up on half way was not found to lack it.
                if fits && !cancel() {
                    let place = match self.plain {
                        true => self.order.place(d.block, e, INSIDE),
                        false => hit.place,
                    };
                    found.lock().unwrap().0.push(Hit { place, ..*hit });
                }
                let late = !fits && !self.whole && late();
                if std::mem::take(&mut reader.short) {
                    self.short.lock().unwrap().push((hit.dir, hit.entry));
                }
                if late {
                    self.late.store(true, Relaxed);
                }
                if std::mem::take(&mut reader.unsure) || late {
                    self.unsure.lock().unwrap().push(*hit);
                }
            }
            let mut held = found.lock().unwrap();
            held.1 += 1;
            if held.1 == threads {
                done.notify_one();
            }
        };
        let work = &work;
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|i| scope.spawn(move || work(i))).collect();
            let Some(show) = show else { return };
            // Soon at first, for a match found right away, then seldom
            // enough that the page can be read while it fills.
            let mut pause = Duration::from_millis(40);
            let mut shown = 0;
            let mut held = found.lock().unwrap();
            while held.1 < threads && !workers.iter().all(|w| w.is_finished()) {
                held = done.wait_timeout(held, pause).unwrap().0;
                if held.0.len() == shown || held.1 == threads || cancel() {
                    continue;
                }
                let new = held.0.clone();
                drop(held);
                shown = new.len();
                let mut hits = [before.1, &new].concat();
                if let Some(compose) = self.compose {
                    if let Some(page) = compose(hits) {
                        show(page);
                    }
                    pause = (pause * 2).min(Duration::from_millis(320));
                    held = found.lock().unwrap();
                    continue;
                }
                trim(&mut hits, self.page, self.order);
                hits.sort_unstable_by(|a, b| self.order.compare(a, b));
                show(Results {
                    snapshot: self.snapshot.clone(),
                    total: before.0 + new.len(),
                    hits,
                    elapsed: self.start.elapsed(),
                    partial: true,
                    ..Results::default()
                });
                pause = (pause * 2).min(Duration::from_millis(320));
                held = found.lock().unwrap();
            }
        });
        if cancel() {
            return None;
        }
        let lens = [documents.len(), files.len()];
        let [documents, files] = [0, 1].map(|i| next[i].load(Relaxed).min(lens[i]));
        Some((found.into_inner().unwrap().0, [files, documents]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{folders::Folders, index::Directory};

    #[test]
    fn paths_are_folded_the_same_piece_by_piece() {
        // Each letter in one takes more or less room folded, or belongs to
        // the one before it, also where the next path parts from it.
        let names = [
            "a",
            "ab",
            "abc\u{301}d",
            "abc",
            "É",
            "Éa",
            "e\u{301}",
            "è",
            "Straße 1",
            "STRASSE",
            "\u{301}mark",
            "日本",
            "日月",
            "ｆｕｌｌ",
        ];
        let paths = ["/", "/zoë", "/zoë/è", "/zoë/è/é", "/zoë/è/é/ø"].map(PathBuf::from);
        let mut paths = paths.to_vec();
        for a in names {
            for b in names {
                paths.push(Path::new("/").join(a).join(b));
                for c in names {
                    paths.push(Path::new("/").join(a).join(b).join(c));
                }
            }
        }
        let mut folders = Folders::with_ids(false);
        for path in paths {
            folders.insert(Arc::new(Directory::new(Arc::from(path))));
        }
        let texts = ["a/", "abc", "strasse", "e/a", "日", "/ab/ab", "mark/", "l"];
        let finders = texts.map(|t| Finder::new(t).into_owned());
        let snapshot = Snapshot::of_view(folders.view());
        let mut seen = 0;
        for shelf in &snapshot.shelves {
            let mut walk = shelf.block.paths();
            let mut climb = Climb::new(finders.iter().collect());
            for i in 0..shelf.block.len() {
                climb.step(&mut walk);
                let whole = above(&climb.at.path);
                assert_eq!(climb.at.text, whole, "{:?}", shelf.block.path(i));
                // Not each time, as a search passes over some.
                for (t, find) in finders.iter().enumerate().filter(|(t, _)| (i + t) % 3 > 0) {
                    let has = find.find(&whole).is_some();
                    assert_eq!(climb.has(t), has, "{:?}", shelf.block.path(i));
                }
                seen += 1;
            }
        }
        assert_eq!(seen, 5 + 14 * 14 * 15);
    }
}
