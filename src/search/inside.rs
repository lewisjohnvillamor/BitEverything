//! Plain words looked for inside files too, and in the words read in
//! pictures. What only that finds is listed after the names, which come as
//! they always do and at once.
//!
//! Nobody asked for a certain file here, so unlike `content:` this looks only
//! at documents, text and code, never where programs keep files, and it ends
//! after so many files and so long.
use super::*;
use crate::{ocr::ENDINGS, pictures::words::Key};
use std::{ops::Range, sync::OnceLock};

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

// Files read in the order they lie in, out of the many in the order they
// matter in.
const TOGETHER: usize = 2048;

/// What a finished search knows of the files it looked into.
pub(super) struct Inside {
    // Those found, in the order they are shown.
    found: Vec<Hit>,
    // All it looked into and read as far as it had to, in the order of the
    // index.
    seen: Vec<(u32, u32)>,
    since: SystemTime,
    revision: u64,
    // Whether it ended before the last file.
    pub cut: bool,
}

impl Inside {
    pub fn saw(&self, at: (u32, u32)) -> bool {
        self.seen.binary_search(&at).is_ok()
    }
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
    (hit.place, hit.dir, hit.entry)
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
            found.sort_unstable_by(|a, b| order.compare(a, b));
            // Never between names that are still to come.
            let whole = names.hits.len() == names.total && self.limit > 0;
            let rows = if whole { &found[..] } else { &[] };
            Results {
                total: names.total + found.len(),
                deep: found.len(),
                hits: [&names.hits, rows].concat(),
                elapsed: names.elapsed,
                partial,
                ..names.basis()
            }
        };
        let done = |mut inside: Inside| {
            let all = page(&mut inside.found, false);
            Some(Results {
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
                ..**inside
            });
        }
        if let Some(show) = &mut show {
            show(page(&mut vec![], true));
        }
        let (since, revision) = (SystemTime::now(), self.revision());
        let mut files = self.gather(terms, &snapshot, cancel, bounds)?;
        let known = before.and_then(|(was, earlier)| self.known(terms, was, earlier));
        files.pictures.sort_unstable_by_key(|h| (h.dir, h.entry));
        files.others.sort_unstable_by_key(turn);
        for some in files.others.chunks_mut(TOGETHER) {
            some.sort_unstable_by_key(|h| (h.dir, h.entry));
        }
        let (documents, others): (Vec<Hit>, Vec<Hit>) =
            files.others.iter().partition(|h| is_document(&snapshot, h));
        for h in &mut files.pictures {
            *h = self.placed(&order, h.dir, h.entry);
        }
        let placed = |some: Vec<Hit>| -> Vec<Hit> {
            let place = |h: &Hit| self.placed(&order, h.dir, h.entry);
            some.iter().map(place).collect()
        };
        let (documents, others) = (placed(documents), placed(others));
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
            until: None,
            late: AtomicBool::new(false),
            compose: Some(&compose),
        };
        // The words are in one file, which takes no pause.
        let pictures = (&files.pictures[..], &[][..]);
        let (mut found, _) = reading.read(pictures, cancel, (0, &[]), &mut show)?;
        if let Some(show) = &mut show
            && !found.is_empty()
        {
            show(compose(found.clone()));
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
        let at = |h: &Hit| (h.dir, h.entry);
        let mut unsure: Vec<_> = reading
            .unsure
            .into_inner()
            .unwrap()
            .iter()
            .map(at)
            .collect();
        unsure.sort_unstable();
        let taken = others[..taken[0]].iter().chain(&documents[..taken[1]]);
        let mut seen: Vec<_> = files.pictures.iter().chain(taken).map(at).collect();
        seen.retain(|at| unsure.binary_search(at).is_err());
        seen.sort_unstable();
        seen.shrink_to_fit();
        done(Inside {
            found,
            seen,
            since,
            revision,
            cut,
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
    fn known(&self, terms: &[Term], was: &Query, earlier: &Results) -> Option<Known> {
        let inside = earlier.inside.as_ref()?;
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
            return None;
        }
        let shelves = earlier.snapshot.shelves.iter().enumerate();
        Some(Known {
            blocks: shelves
                .map(|(i, s)| (Arc::as_ptr(&s.block).addr(), i as u32))
                .collect(),
            found: inside.found.iter().map(|h| (h.dir, h.entry)).collect(),
            unsure: HashSet::new(),
            since: inside.since,
            same,
            pictures: inside.revision == self.revision(),
            seen: Some(inside.clone()),
        })
    }

    // The files in which the words their names lack may be.
    fn gather(
        &self,
        terms: &[Term],
        snapshot: &Snapshot,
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
        let words = self.words.as_deref().filter(|_| self.pictures);
        let all = Mutex::new(Files::default());
        let look = |shelves: &Range<usize>| -> Option<()> {
            let mut vendors = Vendors::default();
            let mut some = Files::default();
            for si in shelves.clone() {
                let shelf = &snapshot.shelves[si];
                let block = &*shelf.block;
                let run = &snapshot.runs[shelf.run as usize];
                let (mut walk, mut path) = (block.paths(), vec![]);
                for fi in 0..block.len() {
                    walk.next_into(&mut path);
                    let o = shelf.start + fi;
                    let in_scope = || allowed[shelf.run as usize].iter().any(|r| r.contains(&o));
                    if run.dead(o) || scoped && !in_scope() {
                        continue;
                    }
                    let span = block.range(fi);
                    if fi % 256 == 0 && cancel() {
                        return None;
                    }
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
                                && !(self.inside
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
                        some.others.push(hit(far << 32 | best(0, e)));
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
        let count = snapshot.shelves.len();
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
            let mut found = q
                .gather(&q.inside_terms().unwrap(), &data, &|| false, &some)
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
        let place = match cfg!(windows) {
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
