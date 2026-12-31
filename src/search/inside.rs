//! Plain words looked for inside files too, and in the words read in
//! pictures. What only that finds is listed after the names, which come as
//! they always do and at once.
//!
//! Nobody asked for a certain file here, so unlike `content:` this looks only
//! at documents, text and code, never where programs keep files, and it ends
//! after so many files and so long.
use super::*;
use crate::{ocr::ENDINGS, pictures::words::Key};
use std::{
    hash::{BuildHasher, RandomState},
    ops::Range,
    sync::OnceLock,
};

pub(super) struct Bounds {
    // The largest file looked into, in bytes.
    size: u64,
    // The most files looked into, and for how long at most.
    files: usize,
    time: Duration,
}

pub(super) const BOUNDS: Bounds = Bounds {
    size: 32 << 20,
    files: 200_000,
    time: Duration::from_secs(10),
};

// How long after a letter was typed files begin to be opened.
const PAUSE: Duration = Duration::from_millis(150);

// How long files are read at a time where a few change again and again. One
// begun by then is read to its end. Many at once, and the first after a
// while, are read in one go for as long as `BOUNDS` allow.
const SHARE: Duration = Duration::from_secs(1);
const FEW: usize = 20;
const AGAIN: Duration = Duration::from_secs(60);

// Files read in the order they lie in, out of the many in the order they
// matter in.
const TOGETHER: usize = 2048;

// Set in the place of a document, beside what `turn` goes by.
const DOCUMENT: u64 = 1 << 40;

// Where a file is in the index: its block and its entry there.
type At = (u32, u32);

fn at(hit: &Hit) -> At {
    (hit.dir, hit.entry)
}

/// What a finished search knows of the files it looked into.
pub(super) struct Inside {
    // Those found, in the order they are shown.
    found: Vec<Hit>,
    // All it looked into and read as far as it had to, in the order of the
    // index.
    seen: Vec<At>,
    // Those it could not read, or not to their end, and whether that was for
    // the work they take.
    unsure: Vec<(At, bool)>,
    // Those that came or changed since and are still to be looked into. One
    // found before stays among those found until then.
    owed: Vec<Hit>,
    // When any of those were last read.
    read: Option<Instant>,
    since: SystemTime,
    revision: u64,
    // Whether it ended before the last file.
    pub cut: bool,
}

impl Inside {
    pub fn saw(&self, at: At) -> bool {
        self.seen.binary_search(&at).is_ok()
    }

    pub fn owes(&self, behind: impl Fn(u64) -> bool) -> bool {
        !self.owed.is_empty() || behind(self.revision)
    }

    fn short(&self) -> usize {
        self.unsure.iter().filter(|u| u.1).count()
    }
}

// Tells the paths of files apart, by a number each.
fn paths<'a>(data: &'a Snapshot, hasher: &'a RandomState) -> impl FnMut(At) -> u64 + 'a {
    // The folder of the last one, which most often has the next.
    let mut folder: Option<(u32, usize, PathBuf)> = None;
    move |(dir, entry)| {
        let (d, e) = data.resolve(Hit {
            dir,
            entry,
            place: 0,
        });
        let last = folder.take().filter(|f| (f.0, f.1) == (dir, d.index));
        let last = last.unwrap_or_else(|| (dir, d.index, d.path()));
        let path = last.2.join(&*d.name(e));
        folder = Some(last);
        hasher.hash_one(path.as_os_str().as_encoded_bytes())
    }
}

// What was known of a file by its path, where its block was made anew.
struct Was {
    size: u64,
    modified: i64,
    found: bool,
    seen: bool,
    // As in `Inside`.
    unsure: Option<bool>,
}

// Files to look into: pictures by their saved words, and the others, those
// that matter most first.
#[derive(Default)]
struct Files {
    pictures: Vec<Hit>,
    others: Vec<Hit>,
    // Whether there were more than are looked into.
    cut: bool,
}

impl Files {
    fn add(&mut self, more: &mut Files, most: usize) {
        self.pictures.append(&mut more.pictures);
        self.others.append(&mut more.others);
        self.cut |= more.cut;
        if self.others.len() >= most * 2 {
            self.trim(most);
        }
    }

    fn trim(&mut self, most: usize) {
        if self.others.len() > most {
            self.others.select_nth_unstable_by_key(most, turn);
            self.others.truncate(most);
            self.cut = true;
        }
    }
}

// When a file has its turn: a person's own first, and of those the newest.
fn turn(hit: &Hit) -> (u64, u32, u32) {
    (hit.place & !DOCUMENT, hit.dir, hit.entry)
}

// Puts files that have their turn close to each other together, and those in
// the order they lie in.
fn line_up(files: &mut [Hit], cancel: &(dyn Fn() -> bool + Sync)) -> Option<()> {
    if cancel() {
        return None;
    }
    if files.len() <= TOGETHER {
        files.sort_unstable_by_key(at);
        return Some(());
    }
    let half = (files.len() / 2).next_multiple_of(TOGETHER);
    files.select_nth_unstable_by_key(half, turn);
    let (first, last) = files.split_at_mut(half);
    line_up(first, cancel)?;
    line_up(last, cancel)
}

// Those that are only to be read, and those that are documents.
fn part(files: &[Hit]) -> (Vec<Hit>, Vec<Hit>) {
    files.iter().partition(|h| h.place & DOCUMENT == 0)
}

// Whether the next change to a file read at `when` is sure to show in the
// index, which keeps whole seconds. Read this soon after it was saved, it
// could be saved again and look the same.
fn settled(e: &Entry, when: SystemTime) -> bool {
    let time = Duration::from_secs(e.modified().max(0) as u64 + 3);
    SystemTime::UNIX_EPOCH + time < when
}

/// Whether the file is text, code or a document by its name.
fn has_text(kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Document | Kind::Code => true,
        Kind::Other => match name.rsplit_once('.') {
            Some((_, x)) => TEXT.binary_search(&x).is_ok() || crate::documents::known(x),
            None => PLAIN.contains(&name),
        },
        _ => false,
    }
}

// Text and code that are no `Kind` of their own. In order, to be looked up.
#[rustfmt::skip]
const TEXT: &[&str] = &[
    "adoc", "asm", "astro", "bash", "bat", "bib", "cc", "cfg", "cjs", "clj", "cmake", "cmd",
    "conf", "csproj", "cxx", "dart", "diff", "ex", "exs", "fish", "fs", "gradle", "graphql",
    "groovy", "hh", "hpp", "hs", "htm", "ics", "ini", "ipynb", "jl", "jsonc", "jsonl", "kts",
    "less", "log", "lua", "m", "markdown", "mjs", "mk", "ml", "mm", "mts", "nfo", "nim", "org",
    "pas", "patch", "php", "pl", "plist", "properties", "proto", "ps1", "psm1", "r", "rst", "sass",
    "scala", "scss", "sln", "sql", "srt", "sub", "svelte", "tex", "text", "tf", "tsv", "url",
    "vb", "vbs", "vcf", "vtt", "xhtml", "xml", "yml", "zig", "zsh",
];
// Names of text that has no ending.
const PLAIN: &[&str] = &[
    "changelog",
    "copying",
    "dockerfile",
    "license",
    "makefile",
    "notes",
    "readme",
    "todo",
];

// The person's own folder.
fn home() -> Option<&'static Path> {
    static HOME: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOME.get_or_init(|| {
        let user = directories::UserDirs::new()?;
        Some(crate::index::real(user.home_dir()))
    })
    .as_deref()
}

impl Query {
    /// The terms of a query whose plain words are looked for inside files, or
    /// None where they are not.
    pub(super) fn inside_terms(&self) -> Option<Vec<Term>> {
        if !self.inside && !(self.pictures && self.words.is_some()) {
            return None;
        }
        syntax::parse_inside(&self.text, self.kind == Some(Kind::Folder))
    }

    // Whether the other one looks for the same, in whatever order it lists it
    // and however much of it.
    fn asks_the_same(&self, other: &Query) -> bool {
        self.text == other.text
            && self.kind == other.kind
            && self.looks_alike(other)
            && self.scope == other.scope
            && self.within == other.within
    }

    fn looks_alike(&self, other: &Query) -> bool {
        self.inside == other.inside
            && self.pictures == other.pictures
            && (!self.pictures || self.words == other.words)
    }

    pub(super) fn with_inside(
        &self,
        terms: &[Term],
        before: Option<(&Query, &Results)>,
        snapshot: Arc<Snapshot>,
        cancel: &(dyn Fn() -> bool + Sync),
        mut show: Show<'_>,
        bounds: &Bounds,
    ) -> Option<Results> {
        let began = Instant::now();
        let bare = before.filter(|b| b.1.deep > 0).map(|b| b.1.basis());
        let names = before.map(|(was, earlier)| (was, bare.as_ref().unwrap_or(earlier)));
        let names = self.follow_live(names, snapshot.clone(), cancel, None)?;
        let order = self.order(&snapshot);
        let page = |found: &mut Vec<Hit>, partial| {
            sort_while(found, &|a, b| order.compare(a, b), cancel)?;
            // Never between names that are still to come.
            let whole = names.hits.len() == names.total && self.limit > 0;
            let rows = if whole { &found[..] } else { &[] };
            Some(Results {
                total: names.total + found.len(),
                deep: found.len(),
                hits: [&names.hits, rows].concat(),
                elapsed: names.elapsed,
                partial,
                unread: 0,
                ..names.basis()
            })
        };
        let done = |mut inside: Inside| {
            let all = page(&mut inside.found, false)?;
            Some(Results {
                short: inside.short(),
                unread: inside.owed.len(),
                inside: Some(Arc::new(inside)),
                ..all
            })
        };
        // More of the same page, or in another order. What it shows is not
        // looked for once more, which could tell something else by now.
        if let Some((was, earlier)) = before
            && let Some(inside) = &earlier.inside
            && Arc::ptr_eq(&earlier.snapshot, &snapshot)
            && self.asks_the_same(was)
        {
            let placed = |h: &Hit| self.placed(&order, h.dir, h.entry);
            return done(Inside {
                found: inside.found.iter().map(placed).collect(),
                seen: inside.seen.clone(),
                unsure: inside.unsure.clone(),
                owed: inside.owed.clone(),
                ..**inside
            });
        }
        if let Some(show) = &mut show {
            show(page(&mut vec![], true)?);
        }
        let (since, revision) = (SystemTime::now(), self.revision());
        let mut files = self.gather(terms, &snapshot, None, self.kinds(), cancel, bounds)?;
        let known = match before {
            Some((was, earlier)) => self.known(terms, was, earlier, cancel)?,
            None => None,
        };
        sort_while(&mut files.pictures, &|a, b| at(a).cmp(&at(b)), cancel)?;
        line_up(&mut files.others, cancel)?;
        let (others, documents) = part(&files.others);
        let compose = |mut found: Vec<Hit>| page(&mut found, true);
        let texts = syntax::paths(terms);
        // Of what the last search found every file is still to be looked at,
        // and little else. That need not wait.
        let wait = known.is_none() && show.is_some();
        let mut reading = Reading {
            snapshot: &snapshot,
            terms,
            texts: &texts,
            limit: usize::MAX,
            page: usize::MAX,
            threads: crate::system::cores(),
            start: began,
            order: &order,
            named: Some(&[]),
            words: self.words.as_deref().filter(|_| self.pictures),
            known,
            unsure: Mutex::default(),
            short: Mutex::default(),
            until: None,
            whole: false,
            late: AtomicBool::new(false),
            plain: true,
            compose: Some(&compose),
        };
        // The words are in one file, which takes no pause.
        let pictures = (&files.pictures[..], &[][..]);
        let (mut found, _) = reading.read(pictures, cancel, (0, &[]), &mut show)?;
        if let Some(show) = &mut show
            && !found.is_empty()
        {
            show(compose(found.clone())?);
        }
        let mut taken = [0; 2];
        if !files.others.is_empty() {
            while wait && began.elapsed() < PAUSE {
                if cancel() {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            reading.until = Some(Instant::now() + bounds.time);
            let some = (&others[..], &documents[..]);
            let more = reading.read(some, cancel, (0, &found), &mut show)?;
            found.extend(more.0);
            taken = more.1;
        }
        let late = reading.late.load(Relaxed);
        let cut = files.cut || late || taken != [others.len(), documents.len()];
        let unsure = reading.unread();
        let taken = others[..taken[0]].iter().chain(&documents[..taken[1]]);
        // One just saved is not taken for read: see `settled`.
        let taken = taken.filter(|h| settled(snapshot.resolve(**h).1, since));
        let mut seen: Vec<_> = files.pictures.iter().chain(taken).map(at).collect();
        seen.retain(|at| unsure.binary_search_by_key(at, |u| u.0).is_err());
        sort_while(&mut seen, &At::cmp, cancel)?;
        seen.shrink_to_fit();
        done(Inside {
            found,
            seen,
            unsure,
            owed: vec![],
            read: None,
            since,
            revision,
            cut,
        })
    }

    // Whether files are looked into, and whether pictures are.
    fn kinds(&self) -> (bool, bool) {
        (self.inside, self.pictures && self.words.is_some())
    }

    /// Whether `keep_up` goes on from what `was` gave, rather than look into
    /// every file again.
    pub fn keeps_up(&self, was: &Query, earlier: &Results) -> bool {
        // Counting back from now, another day may have begun.
        let dated = || self.asks(|f| matches!(f, Field::Date(..)));
        earlier.inside.is_some() && self.asks_the_same(was) && !dated()
    }

    /// The same search as `was`, which gave `earlier`, over the index as it is
    /// now or with more words read in pictures. Files are taken for unchanged
    /// where the index says so, and none of those is opened or asked about.
    /// The names are always up to date. With `read` some of the files that
    /// came or changed are looked into, all of them unless that takes longer
    /// than a new search may. The results tell by `owes` whether any are left
    /// for the next time. Where it cannot go on
    /// from there, as `keeps_up` tells, it is the same as `follow`.
    pub fn keep_up(
        &self,
        was: &Query,
        earlier: &Results,
        snapshot: Arc<Snapshot>,
        read: bool,
        cancel: impl Fn() -> bool + Sync,
    ) -> Option<Results> {
        let terms = self.inside_terms().filter(|_| self.keeps_up(was, earlier));
        match (terms, &earlier.inside) {
            (Some(terms), Some(inside)) => {
                self.catch_up(&terms, (was, earlier, inside), snapshot, read, &cancel)
            }
            _ => self.follow(was, earlier, snapshot, cancel),
        }
    }

    fn catch_up(
        &self,
        terms: &[Term],
        (was, earlier, inside): (&Query, &Results, &Inside),
        snapshot: Arc<Snapshot>,
        read: bool,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Option<Results> {
        let bare = earlier.basis();
        let names = if Arc::ptr_eq(&earlier.snapshot, &snapshot) && self == was {
            bare
        } else {
            self.follow_live(Some((was, &bare)), snapshot.clone(), cancel, None)?
        };
        let order = self.order(&snapshot);
        let (began, revision) = (SystemTime::now(), self.revision());
        let old = &*earlier.snapshot;
        // Where each block is now, and those that were not there.
        let (mut now, mut new) = (vec![None; old.shelves.len()], vec![]);
        for (i, known) in carried(old, &snapshot).into_iter().enumerate() {
            match known {
                Some(o) => now[o] = Some(i as u32),
                None => new.push(i as u32),
            }
        }
        // Of files in the other blocks what is known goes by their paths.
        let hasher = RandomState::new();
        let mut gone: HashMap<u64, Was> = HashMap::new();
        let mut path = paths(old, &hasher);
        // Pictures with other words now are all asked again.
        let again = read && self.kinds().1 && inside.revision != revision;
        let picture = |data: &Snapshot, at: At| {
            let block = &data.shelves[at.0 as usize].block;
            block.entries[at.1 as usize].kind() == Kind::Image
        };
        let mut carry = |at: At, note: &dyn Fn(&mut Was)| {
            if again && picture(old, at) {
                return None;
            }
            if let Some(dir) = now[at.0 as usize] {
                return Some((dir, at.1));
            }
            let e = &old.shelves[at.0 as usize].block.entries[at.1 as usize];
            let was = gone.entry(path(at)).or_insert(Was {
                size: e.size(),
                modified: e.modified(),
                found: false,
                seen: false,
                unsure: None,
            });
            note(was);
            None
        };
        let mut looked = 0;
        let mut wanted = || {
            looked += 1;
            (looked % 4096 != 0 || !cancel()).then_some(())
        };
        let (mut seen, mut unsure) = (Vec::with_capacity(inside.seen.len()), vec![]);
        let (mut found, mut owed) = (Vec::with_capacity(inside.found.len()), vec![]);
        for &at in &inside.seen {
            wanted()?;
            seen.extend(carry(at, &|w| w.seen = true));
        }
        for &(at, short) in &inside.unsure {
            let at = carry(at, &|w| w.unsure = Some(short));
            unsure.extend(at.map(|at| (at, short)));
        }
        for h in &inside.found {
            wanted()?;
            let at = carry(at(h), &|w| w.found = true);
            found.extend(at.map(|(dir, _)| Hit { dir, ..*h }));
        }
        for h in &inside.owed {
            let at = carry(at(h), &|_| {});
            owed.extend(at.map(|(dir, _)| Hit { dir, ..*h }));
        }
        let (mut cut, mut last) = (inside.cut, inside.read);
        if !new.is_empty() {
            let kinds = (self.inside, self.kinds().1 && !again);
            let files = self.gather(terms, &snapshot, Some(&new), kinds, cancel, &BOUNDS)?;
            cut |= files.cut;
            let mut path = paths(&snapshot, &hasher);
            for h in files.pictures.into_iter().chain(files.others) {
                wanted()?;
                let (_, e) = snapshot.resolve(h);
                let was = gone.get(&path(at(&h)));
                if was.is_some_and(|w| w.found) {
                    found.push(self.placed(&order, h.dir, h.entry));
                }
                let was = was.filter(|w| (w.size, w.modified) == (e.size(), e.modified()));
                match was {
                    Some(w) if w.seen => seen.push(at(&h)),
                    Some(Was {
                        unsure: Some(short),
                        ..
                    }) => unsure.push((at(&h), *short)),
                    _ => owed.push(h),
                }
            }
        }
        if (self.sort, self.descending) != (was.sort, was.descending) {
            for h in &mut found {
                *h = self.placed(&order, h.dir, h.entry);
            }
        }
        if read {
            if again {
                let all = (false, true);
                let files = self.gather(terms, &snapshot, None, all, cancel, &BOUNDS)?;
                owed.extend(files.pictures);
            }
            let (mut pictures, mut others): (Vec<Hit>, Vec<Hit>) =
                owed.iter().partition(|h| picture(&snapshot, at(h)));
            sort_while(&mut pictures, &|a, b| at(a).cmp(&at(b)), cancel)?;
            let mut rest = vec![];
            if others.len() > BOUNDS.files {
                others.select_nth_unstable_by_key(BOUNDS.files, turn);
                rest = others.split_off(BOUNDS.files);
            }
            line_up(&mut others, cancel)?;
            let (others, documents) = part(&others);
            let texts = syntax::paths(terms);
            let mut reading = Reading {
                snapshot: &snapshot,
                terms,
                texts: &texts,
                limit: usize::MAX,
                page: usize::MAX,
                threads: crate::system::cores(),
                start: Instant::now(),
                order: &order,
                named: Some(&[]),
                words: self.words.as_deref().filter(|_| self.pictures),
                known: None,
                unsure: Mutex::default(),
                short: Mutex::default(),
                until: None,
                whole: true,
                late: AtomicBool::new(false),
                plain: true,
                compose: None,
            };
            let all = (&pictures[..], &[][..]);
            let (mut fresh, _) = reading.read(all, cancel, (0, &[]), &mut None)?;
            let start = Instant::now();
            let again = inside.read.is_some_and(|last| start - last < AGAIN);
            let few = others.len() + documents.len() <= FEW;
            let most = if few && again { SHARE } else { BOUNDS.time };
            reading.until = Some(start + most);
            last = Some(start);
            let all = (&others[..], &documents[..]);
            let (more, taken) = reading.read(all, cancel, (0, &[]), &mut None)?;
            fresh.extend(more);
            let (others, late) = others.split_at(taken[0]);
            let (documents, later) = documents.split_at(taken[1]);
            owed = [late, later, &rest].concat();
            let read = [&pictures, others, documents].concat();
            let read: HashSet<At> = read.iter().map(at).collect();
            found.retain(|h| !read.contains(&at(h)));
            found.extend(fresh);
            let failed = reading.unread();
            let known = |a: &At| {
                let e = &snapshot.shelves[a.0 as usize].block.entries[a.1 as usize];
                failed.binary_search_by_key(a, |u| u.0).is_err()
                    && (picture(&snapshot, *a) || settled(e, began))
            };
            seen.extend(read.iter().filter(|a| known(a)));
            unsure.extend(failed);
        }
        if cancel() {
            return None;
        }
        // Mostly in order already, which these make use of.
        seen.sort();
        unsure.sort();
        found.sort_by(|a, b| order.compare(a, b));
        let whole = names.hits.len() == names.total && self.limit > 0;
        let rows = if whole { &found[..] } else { &[] };
        let inside = Inside {
            found: vec![],
            seen,
            unsure,
            owed,
            read: last,
            since: inside.since,
            // Not caught up with where they were only owed.
            revision: match again || !self.kinds().1 {
                true => revision,
                false => inside.revision,
            },
            cut,
        };
        Some(Results {
            total: names.total + found.len(),
            deep: found.len(),
            hits: [&names.hits, rows].concat(),
            elapsed: names.elapsed,
            short: inside.short(),
            unread: inside.owed.len(),
            inside: Some(Arc::new(Inside { found, ..inside })),
            ..names.basis()
        })
    }

    // As a row where the order asked for has it. Inside a file no match is
    // better than another.
    fn placed(&self, order: &Order<'_>, dir: u32, entry: u32) -> Hit {
        let block = &order.snapshot.shelves[dir as usize].block;
        let place = order.place(block, &block.entries[entry as usize], INSIDE);
        Hit { dir, entry, place }
    }

    // What an earlier search tells of files now.
    fn known(
        &self,
        terms: &[Term],
        was: &Query,
        earlier: &Results,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Option<Option<Known>> {
        let Some(inside) = &earlier.inside else {
            return Some(None);
        };
        let dated = self.asks(|f| matches!(f, Field::Date(..)));
        let same = self.asks_the_same(was) && !dated;
        // Every file it looked into and did not find lacks one of these words
        // too, or is ruled out by something else that still stands.
        let narrower = || {
            self.kind == was.kind
                && self.scope == was.scope
                && self.within == was.within
                && self.looks_alike(was)
                && was
                    .inside_terms()
                    .is_some_and(|was| was.iter().all(|w| syntax::implies(terms, w)))
        };
        if !same && !narrower() || inside.since > SystemTime::now() {
            return Some(None);
        }
        let mut found = HashSet::with_capacity(inside.found.len());
        for some in inside.found.chunks(4096) {
            if cancel() {
                return None;
            }
            found.extend(some.iter().map(at));
        }
        let shelves = earlier.snapshot.shelves.iter().enumerate();
        Some(Some(Known {
            blocks: shelves
                .map(|(i, s)| (Arc::as_ptr(&s.block).addr(), i as u32))
                .collect(),
            found,
            unsure: HashSet::new(),
            since: inside.since,
            same,
            pictures: inside.revision == self.revision(),
            seen: Some(inside.clone()),
        }))
    }

    // The files in which the words their names lack may be, in these blocks or
    // in all. `kinds` is as `Self::kinds` tells it.
    fn gather(
        &self,
        terms: &[Term],
        snapshot: &Snapshot,
        within: Option<&[u32]>,
        kinds: (bool, bool),
        cancel: &(dyn Fn() -> bool + Sync),
        bounds: &Bounds,
    ) -> Option<Files> {
        let (scoped, allowed) = self.allowed(snapshot);
        let own: Vec<Range<usize>> = snapshot
            .runs
            .iter()
            .map(|run| home().map_or(0..0, |h| run.subtree_of(h)))
            .collect();
        let above = |t: &&Term| matches!(t.field, Field::Path(..));
        let paths: Vec<&Term> = terms.iter().filter(above).collect();
        let texts = syntax::paths(terms);
        let words = self.words.as_deref().filter(|_| kinds.1);
        let all = Mutex::new(Files::default());
        let look = |shelves: &Range<usize>| -> Option<()> {
            let mut vendors = Vendors::default();
            let mut some = Files::default();
            for si in shelves.clone().map(|i| within.map_or(i, |w| w[i] as usize)) {
                let shelf = &snapshot.shelves[si];
                let block = &*shelf.block;
                let run = &snapshot.runs[shelf.run as usize];
                let (mut walk, mut path) = (block.paths(), vec![]);
                for fi in 0..block.len() {
                    if fi % 256 == 0 && cancel() {
                        return None;
                    }
                    walk.next_into(&mut path);
                    let o = shelf.start + fi;
                    let in_scope = || allowed[shelf.run as usize].iter().any(|r| r.contains(&o));
                    if run.dead(o) || scoped && !in_scope() {
                        continue;
                    }
                    let span = block.range(fi);
                    let has = |t: &&Term| match &t.field {
                        Field::Path(f, _) => (under(&[f], &path) != 0) != t.negate,
                        _ => true,
                    };
                    if span.is_empty() || !paths.iter().all(has) {
                        continue;
                    }
                    let (mut under_it, mut noisy) = (None, None);
                    for ei in span {
                        if ei % 4096 == 0 && cancel() {
                            return None;
                        }
                        let e = &block.entries[ei];
                        let start = e.start as usize;
                        let name = &block.names[start..start + e.len()];
                        let kind = e.kind();
                        let picture = kind == Kind::Image;
                        if self.kind.is_some_and(|k| k != kind)
                            || picture && words.is_none()
                            || !picture
                                && !(kinds.0
                                    && (1..=bounds.size).contains(&e.size())
                                    && has_text(kind, name))
                        {
                            continue;
                        }
                        // Pictures were read only in folders the person chose.
                        if !picture
                            && *noisy.get_or_insert_with(|| {
                                block.noisy(fi)
                                    || block.vendored(fi) && vendors.hold(snapshot, block, fi)
                            })
                        {
                            continue;
                        }
                        // With the words inside it may fit, and by its name
                        // alone it does not, or it would be listed already.
                        let under = *under_it.get_or_insert_with(|| under(&texts, &path));
                        let agrees = |inside| {
                            let rest = terms.chunks(1).filter(|t| !above(&&t[0]));
                            let takes = || None;
                            { rest }.all(|t| all_agree(t, block, e, under, &takes, &mut |_| inside))
                        };
                        if !agrees(None) || agrees(Some(false)) {
                            continue;
                        }
                        let hit = |place| Hit {
                            dir: si as u32,
                            entry: ei as u32,
                            place,
                        };
                        if picture {
                            let ending = name.rsplit('.').next().unwrap_or_default();
                            let read = |w: &Words| {
                                let path = crate::folders::path_ref(&path);
                                let path = path.join(&*crate::index::spelled(&block.names, e));
                                w.known(Key::new(&path, e.size(), e.modified())) == Some(true)
                            };
                            if ENDINGS.contains(&ending) && words.is_some_and(read) {
                                some.pictures.push(hit(0));
                            }
                            continue;
                        }
                        let far = u64::from(!own[shelf.run as usize].contains(&o));
                        let ending = name.rsplit_once('.').map(|n| n.1);
                        let document = ending.is_some_and(crate::documents::known);
                        let kind = if document { DOCUMENT } else { 0 };
                        some.others.push(hit(kind | far << 32 | best(0, e)));
                    }
                }
                if some.others.len() > 1 << 14 {
                    all.lock().unwrap().add(&mut some, bounds.files);
                }
            }
            all.lock().unwrap().add(&mut some, bounds.files);
            Some(())
        };
        let threads = crate::system::cores();
        let count = within.map_or(snapshot.shelves.len(), <[u32]>::len);
        let size = count / (threads * 4) + 1;
        let shares: Vec<_> = (0..count)
            .step_by(size)
            .map(|from| from..(from + size).min(count))
            .collect();
        for done in crate::system::spread(&shares, threads, look) {
            done?;
        }
        let mut all = all.into_inner().unwrap();
        all.trim(bounds.files);
        Some(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Directory;

    fn ask(
        q: &Query,
        before: Option<(&Query, &Results)>,
        data: &Arc<Snapshot>,
        b: &Bounds,
    ) -> Results {
        let terms = q.inside_terms().unwrap();
        let found = q.with_inside(&terms, before, data.clone(), &|| false, None, b);
        found.unwrap()
    }

    fn query(text: &str) -> Query {
        Query {
            text: text.into(),
            inside: true,
            ..Query::default()
        }
    }

    // Each step of putting many in order asks whether it is still wanted.
    #[test]
    fn order_is_kept_and_given_up_at_once() {
        const MANY: u32 = 300_000;
        let hits = || -> Vec<Hit> {
            let hit = |i: u32| Hit {
                dir: i.wrapping_mul(2_654_435_761) % 5_000,
                entry: i,
                place: u64::from(i.wrapping_mul(40_503) % 9_000),
            };
            (0..MANY).map(hit).collect()
        };
        let mut want: Vec<_> = hits().iter().map(turn).collect();
        want.sort_unstable();
        let mut sorted = hits();
        sort_while(&mut sorted, &|a, b| turn(a).cmp(&turn(b)), &|| false).unwrap();
        assert!(sorted.iter().map(turn).eq(want.iter().copied()));
        // The same files at a time, each time in the order they lie in.
        let mut lined = hits();
        line_up(&mut lined, &|| false).unwrap();
        for (some, want) in lined.chunks(TOGETHER).zip(want.chunks(TOGETHER)) {
            assert!(some.iter().map(at).is_sorted());
            let mut some: Vec<_> = some.iter().map(turn).collect();
            some.sort_unstable();
            assert_eq!(some, want);
        }
        let asked = AtomicUsize::new(0);
        let wanted = || asked.fetch_add(1, Relaxed) == 5;
        assert!(line_up(&mut hits(), &wanted).is_none());
        let order = |a: &Hit, b: &Hit| turn(a).cmp(&turn(b));
        assert_eq!(asked.swap(0, Relaxed), 6);
        assert!(sort_while(&mut hits(), &order, &wanted).is_none());
        assert_eq!(asked.load(Relaxed), 6);
    }

    #[test]
    fn a_persons_own_newest_files_come_first() {
        assert!(TEXT.is_sorted() && PLAIN.is_sorted());
        let home = home().expect("a home folder");
        let own = home.join("Papers");
        let dir = |path: &Path, times: &[i64]| {
            let mut dir = Directory::new(Arc::from(path));
            for t in times {
                dir.push(&format!("{t}.txt"), false, 9, *t);
            }
            dir.push("large.txt", false, (32 << 20) + 1, 9);
            dir.push("empty.txt", false, 0, 9);
            dir
        };
        let other = Path::new(if cfg!(windows) { "D:\\work" } else { "/work" });
        let data = Snapshot::from_dirs(vec![dir(&own, &[1, 5, 3]), dir(other, &[2, 9])]);
        let q = query("budget");
        let few = |files| {
            let some = Bounds { files, ..BOUNDS };
            let terms = q.inside_terms().unwrap();
            let mut found = q
                .gather(&terms, &data, None, q.kinds(), &|| false, &some)
                .unwrap();
            found.others.sort_unstable_by_key(turn);
            let time = |h: &Hit| data.resolve(*h).1.modified();
            (found.others.iter().map(time).collect::<Vec<_>>(), found.cut)
        };
        assert_eq!(few(9), (vec![5, 3, 1, 9, 2], false));
        assert_eq!(few(5), (vec![5, 3, 1, 9, 2], false));
        assert_eq!(few(4), (vec![5, 3, 1, 9], true));
        assert_eq!(few(2), (vec![5, 3], true));
    }

    #[test]
    fn an_end_before_the_last_file_is_told_and_gone_on_from() {
        // Windows and macOS keep the temporary folder where no file is looked
        // into.
        let place = match cfg!(any(windows, target_os = "macos")) {
            true => Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
            false => std::env::temp_dir(),
        };
        let folder = place.join(format!("bit-bounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let folder = crate::index::real(&folder);
        let mut dir = Directory::new(Arc::from(&*folder));
        for i in 0..50 {
            let name = format!("{i}.txt");
            std::fs::write(folder.join(&name), "a budget").unwrap();
            dir.push(&name, false, 8, i);
        }
        let data = Arc::new(Snapshot::from_dirs(vec![dir]));
        std::thread::sleep(Duration::from_millis(4100));
        let q = query("budget");
        let few = Bounds {
            files: 10,
            ..BOUNDS
        };
        let some = ask(&q, None, &data, &few);
        assert_eq!(
            (some.total, some.cut_short(), some.partial),
            (10, true, false)
        );
        let none = Bounds {
            time: Duration::ZERO,
            ..BOUNDS
        };
        let r = ask(&q, None, &data, &none);
        assert_eq!((r.total, r.cut_short()), (0, true));
        // The page filled on keeps to what was shown.
        let more = Query {
            limit: 9000,
            ..q.clone()
        };
        let r = ask(&more, Some((&q, &some)), &data, &BOUNDS);
        assert_eq!((r.total, r.cut_short()), (10, true));
        // A longer word, and the same over another index, go on from there.
        let next = Arc::new(Snapshot::from_dirs(data.listings()));
        for (now, data) in [
            (query("a budget"), &data),
            (q.clone(), &data),
            (q.clone(), &next),
        ] {
            let was = query("budge");
            let before = ask(&was, None, data, &few);
            let r = ask(&now, Some((&was, &before)), data, &BOUNDS);
            assert_eq!((r.total, r.cut_short()), (50, false));
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
