//! The text found in pictures and documents, which takes too long to read
//! again for every search. Whoever can read them does so one at a time. Here
//! the text is kept, searched, and matched with the files there are now.
//! Scanned PDFs are kept page by page: some have hundreds, and whoever reads
//! them may have to stop after any.
use crate::documents::{self, Pages};
use biteverything::{
    index::{Kind, Snapshot, fold},
    search::Sort,
};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

/// What the texts are of.
#[derive(Clone, Copy, PartialEq)]
pub enum Of {
    Pictures,
    /// The pages of PDFs that are pictures of text.
    Scans,
    Documents,
}

impl Of {
    fn name(self) -> &'static str {
        match self {
            Self::Pictures => "pictures",
            Self::Scans => "scans",
            Self::Documents => "papers",
        }
    }

    // What an earlier version kept them under, read in a way that missed some
    // words and made up others. They are read afresh.
    fn before(self) -> Option<&'static str> {
        (self == Self::Documents).then_some("documents")
    }

    // Whether there is text to look for in a file. Images of a few kilobytes
    // are icons and the like.
    fn takes(self, name: &str, size: u64) -> bool {
        let end = name.rsplit_once('.').map(|n| n.1.to_ascii_lowercase());
        let kinds = match self {
            // What Android itself can open.
            Self::Pictures => &["jpg", "jpeg", "png", "webp", "heic", "bmp", "avif", "gif"][..],
            Self::Scans => &["pdf"],
            Self::Documents => documents::KINDS,
        };
        let fits = match self {
            Self::Pictures => size >= 4096,
            Self::Scans => size > 0,
            Self::Documents => (1..=documents::LARGEST).contains(&size),
        };
        fits && end.is_some_and(|e| kinds.contains(&&*e))
    }

    // More than this is kept of none.
    fn most(self) -> usize {
        match self {
            Self::Pictures | Self::Scans => 20_000,
            Self::Documents => documents::MOST,
        }
    }

    // As names are folded, words parted by one space, on a single line. The
    // recogniser often takes 0 for o, so in pictures both are one.
    fn plain(self, text: &str) -> String {
        let words: Vec<&str> = text
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|w| !w.is_empty())
            .collect();
        let text = fold(&words.join(" "));
        match self {
            Self::Pictures | Self::Scans => text.replace('0', "o"),
            // As a keyboard types them.
            Self::Documents => text
                .replace(['\u{2018}', '\u{2019}'], "'")
                .replace(['\u{2010}', '\u{2011}', '\u{2013}', '\u{2014}'], "-")
                .replace(['\u{201c}', '\u{201d}'], "\"")
                .replace('\u{fb01}', "fi")
                .replace('\u{fb02}', "fl")
                .replace('\u{ad}', ""),
        }
    }
}

// Letters that search takes for others, or may one day. What becomes of them
// is kept beside the texts: where it changes, the texts are folded again, or
// a word typed would not meet the same word kept before.
const LETTERS: &str = "É ё ς ł ø ß æ œ þ đ ı “ ’ – か\u{3099} \u{1112}\u{1161}\u{11ab}";

// A file that takes the app down with it is given up after this many tries.
const TRIES: u32 = 3;
/// No more pages than this are read of one PDF.
const PAGES: u32 = 1000;
// The first pages of every PDF come before the rest of any.
const FIRST: u32 = 20;
// How often scans are listed anew while documents are still being read.
const PACE: Duration = Duration::from_secs(2);

struct Read {
    size: u64,
    modified: i64,
    // Where its text is in the file of texts, and how long.
    at: u64,
    len: usize,
    // Of a document, the pages that are scans. Of such a page, how many the
    // whole PDF has.
    pages: Vec<Pages>,
}

/// A file whose text matches, or is to be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub size: u64,
    pub modified: i64,
    pub kind: Kind,
    /// The page to read, counted from 1. 0 is the whole file.
    pub page: u32,
}

impl Found {
    // What its text is kept under. A page's number goes after a line's end,
    // the last one there is, whatever the file is called.
    fn key(&self) -> PathBuf {
        match self.page {
            0 => self.path.clone(),
            n => paged(&self.path, n),
        }
    }
}

fn paged(path: &Path, page: u32) -> PathBuf {
    let mut key = path.as_os_str().to_owned();
    key.push(format!("\n{page}"));
    key.into()
}

/// What there is to do next.
#[derive(Debug, PartialEq)]
pub enum Next {
    Read(Found),
    /// The index is not ready to say.
    Wait,
    Done,
}

pub struct Texts {
    of: Of,
    folder: PathBuf,
    // Every text one after another, and where the next goes. The list tells
    // which file it is in, so both change in one step.
    texts: Option<fs::File>,
    end: u64,
    number: u64,
    log: Option<fs::File>,
    read: HashMap<PathBuf, Read>,
    // Files to read, the newest last, and how many there are in all.
    queue: Vec<Found>,
    all: usize,
    // The index these were last listed from, and for scans when, and how
    // many documents had been read by then.
    seen: Weak<Snapshot>,
    looked: Option<(Instant, usize)>,
    // How many were read since the launch.
    count: usize,
    // What `next` gave last.
    under: Option<Found>,
}

type Line = (String, u64, i64, u64, usize, Vec<Pages>);
// As pictures were kept up to 0.4.0. Documents of then are read again, to
// learn which pages are scans.
type Older = (String, u64, i64, u64, usize);

impl Texts {
    pub fn load(folder: &Path, of: Of) -> Self {
        if let Some(before) = of.before()
            && let Ok(files) = fs::read_dir(folder)
        {
            for file in files.flatten() {
                let name = file.file_name();
                if name.to_str().and_then(|n| n.split('.').next()) == Some(before) {
                    let _ = fs::remove_file(file.path());
                }
            }
        }
        let mut all = Self {
            of,
            folder: folder.to_owned(),
            texts: None,
            end: 0,
            number: 0,
            log: None,
            read: HashMap::new(),
            queue: vec![],
            all: 0,
            seen: Weak::new(),
            looked: None,
            count: 0,
            under: None,
        };
        let list = fs::read(all.list()).unwrap_or_default();
        let mut lines = list.split(|&b| b == b'\n');
        let first = lines.next().and_then(|l| serde_json::from_slice(l).ok());
        all.number = first.unwrap_or(0);
        all.open();
        let mut whole = first.is_some() && list.ends_with(b"\n");
        for line in lines.filter(|l| !l.is_empty()) {
            let one = serde_json::from_slice::<Line>(line).or_else(|e| match of {
                Of::Pictures => serde_json::from_slice::<Older>(line)
                    .map(|(path, size, modified, at, len)| (path, size, modified, at, len, vec![])),
                _ => Err(e),
            });
            match one {
                Ok((path, size, modified, at, len, pages)) if at + len as u64 <= all.end => {
                    let one = Read {
                        size,
                        modified,
                        at,
                        len,
                        pages,
                    };
                    all.read.insert(path.into(), one);
                }
                _ => whole = false,
            }
        }
        // Cut short when the app was stopped. What is added goes after a
        // whole line only.
        let letters = fold(LETTERS);
        let folded = fs::read(all.letters()).is_ok_and(|l| l == letters.as_bytes());
        if (!whole || !folded) && all.write().is_ok() && !folded {
            let _ = fs::write(all.letters(), letters);
        }
        all
    }

    fn list(&self) -> PathBuf {
        self.folder.join(format!("{}.jsonl", self.of.name()))
    }

    fn body(&self, number: u64) -> PathBuf {
        self.folder.join(format!("{}.{number}.txt", self.of.name()))
    }

    fn letters(&self) -> PathBuf {
        self.folder.join(format!("{}.letters", self.of.name()))
    }

    fn trying(&self) -> PathBuf {
        self.folder.join(format!("{}.trying", self.of.name()))
    }

    // Open the file of texts and the list, to add to both.
    fn open(&mut self) {
        let add = |path| {
            let mut how = fs::OpenOptions::new();
            how.create(true).append(true).read(true).open(path).ok()
        };
        self.texts = add(self.body(self.number));
        self.log = add(self.list());
        let about = self.texts.as_ref().and_then(|t| t.metadata().ok());
        self.end = about.map_or(0, |m| m.len());
    }

    // Write everything afresh, leaving out what has been replaced and folding
    // what is left as search does now.
    fn write(&mut self) -> io::Result<()> {
        let number = self.number + 1;
        let new = self.list().with_extension("new");
        let mut list = io::BufWriter::new(fs::File::create(&new)?);
        let mut body = io::BufWriter::new(fs::File::create(self.body(number))?);
        writeln!(list, "{number}")?;
        let mut end = 0;
        let mut moved = vec![];
        self.each(|path, text| {
            let text = self.of.plain(&String::from_utf8_lossy(text));
            body.write_all(text.as_bytes())?;
            let r = &self.read[path];
            line(&mut list, path, r, (end, text.len()))?;
            moved.push((path.to_owned(), (end, text.len())));
            end += text.len() as u64;
            Ok(())
        })?;
        body.into_inner()?.sync_data()?;
        list.into_inner()?.sync_data()?;
        fs::rename(new, self.list())?;
        let before = self.body(self.number);
        self.number = number;
        self.read = moved
            .into_iter()
            .filter_map(|(path, (at, len))| {
                let r = self.read.remove(&path)?;
                Some((path, Read { at, len, ..r }))
            })
            .collect();
        self.open();
        let _ = fs::remove_file(before);
        Ok(())
    }

    // Every text there is, read in the order they are kept in, a stretch of
    // the file at a time.
    fn each(&self, mut take: impl FnMut(&Path, &[u8]) -> io::Result<()>) -> io::Result<()> {
        const STRETCH: usize = 1 << 20;
        let mut all: Vec<_> = self.read.iter().collect();
        all.sort_unstable_by_key(|(_, r)| r.at);
        let mut buffer = vec![];
        let mut from = 0;
        for (path, r) in all {
            if r.len == 0 {
                take(path, &[])?;
                continue;
            }
            if r.at < from || r.at + r.len as u64 > from + buffer.len() as u64 {
                from = r.at;
                let len = STRETCH.max(r.len).min((self.end - from) as usize);
                buffer.resize(len, 0);
                let Some(texts) = &self.texts else {
                    return Ok(());
                };
                texts.read_exact_at(&mut buffer, from)?;
            }
            let at = (r.at - from) as usize;
            take(path, &buffer[at..at + r.len])?;
        }
        Ok(())
    }

    /// The next file to read, the newest first. For scans, `documents` are
    /// the texts of those, which say what is one.
    pub fn next(&mut self, snapshot: Option<&Arc<Snapshot>>, documents: Option<&Texts>) -> Next {
        let Some(snapshot) = snapshot else {
            return Next::Wait;
        };
        self.look(snapshot, documents);
        while let Some(next) = self.queue.last() {
            // Noted before it is read: if reading it ends the app, this is
            // how the next launch knows.
            let trying = self.trying();
            let before: Option<(String, u32)> = fs::read(&trying)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            let name = next.key().to_string_lossy().into_owned();
            let tries = before.filter(|b| b.0 == name).map_or(1, |b| b.1 + 1);
            if tries <= TRIES {
                let _ = fs::write(
                    trying,
                    serde_json::to_vec(&(name, tries)).unwrap_or_default(),
                );
                self.under = Some(next.clone());
                return Next::Read(next.clone());
            }
            // What ends the app over one page would do so over the next.
            // Page 0 stands for the rest of them.
            let mut bad = next.clone();
            bad.page = 0;
            if self.of == Of::Scans {
                self.queue.retain(|p| p.path != bad.path);
                self.keep(&bad, paged(&bad.path, 0), "", vec![]);
            } else {
                self.queue.pop();
                self.keep(&bad, bad.path.clone(), "", vec![]);
            }
        }
        if snapshot.scanning {
            return Next::Wait;
        }
        let _ = fs::remove_file(self.trying());
        Next::Done
    }

    // Which pages of a PDF are to be read, once that is known.
    fn pages(&self, pdf: &Found, documents: &Texts) -> Vec<u32> {
        let same = |r: &&Read| r.size == pdf.size && r.modified == pdf.modified;
        if self.read.get(&paged(&pdf.path, 0)).filter(same).is_some() {
            return vec![];
        }
        let known = documents.read.get(&pdf.path).filter(same);
        let ranges = match known {
            Some(r) => &r.pages[..],
            // Too large to have been looked into.
            None if pdf.size > documents::LARGEST => &[documents::ALL][..],
            None => return vec![],
        };
        // Where nobody could count the pages before, reading the first one
        // tells how many there are.
        let first = self.read.get(&paged(&pdf.path, 1)).filter(same);
        let all = first.and_then(|r| r.pages.first()).map_or(1, |p| p.1);
        let end = |to| if to == u32::MAX { all.max(1) } else { to };
        ranges
            .iter()
            .flat_map(|&(from, to)| from..=end(to).min(PAGES))
            .collect()
    }

    // List the files not read yet, or changed since.
    fn look(&mut self, snapshot: &Arc<Snapshot>, documents: Option<&Texts>) {
        let same = self.seen.upgrade();
        let same = same.is_some_and(|s| Arc::ptr_eq(&s, snapshot));
        if let Some(documents) = documents {
            // Every document read may add to these.
            let read = documents.count;
            let late = self.looked.is_none_or(|(at, had)| {
                (!same || had != read) && (self.queue.is_empty() || at.elapsed() > PACE)
            });
            // A first page may have told how many more there are.
            let counted = self.queue.is_empty() && self.under.take().is_some();
            if !late && !counted {
                return;
            }
            self.looked = Some((Instant::now(), read));
            self.queue.clear();
        } else if same || !self.queue.is_empty() {
            return;
        }
        self.seen = Arc::downgrade(snapshot);
        self.all = 0;
        let mut there = 0;
        snapshot.each(|folder| {
            let path = folder.path();
            for e in folder.entries() {
                if e.kind() == Kind::Folder || self.of == Of::Pictures && e.kind() != Kind::Image {
                    continue;
                }
                let name = folder.name(e);
                if !self.of.takes(&name, e.size()) {
                    continue;
                }
                let mut picture = Found {
                    path: path.join(&*name),
                    size: e.size(),
                    modified: e.modified(),
                    kind: e.kind(),
                    page: 0,
                };
                let pages = match documents {
                    Some(documents) => self.pages(&picture, documents),
                    None => vec![0],
                };
                for page in pages {
                    picture.page = page;
                    self.all += 1;
                    let known = self.read.get(&picture.key());
                    there += usize::from(known.is_some());
                    let same = |r: &Read| r.size == picture.size && r.modified == picture.modified;
                    if !known.is_some_and(same) {
                        self.queue.push(picture.clone());
                    }
                }
            }
        });
        self.queue.sort_unstable_by(|a, b| {
            let order = |f: &Found| (f.page <= FIRST, f.modified);
            // Of one file, the first page comes first.
            let of_one = || a.path.cmp(&b.path).then(b.page.cmp(&a.page));
            order(a).cmp(&order(b)).then_with(of_one)
        });
        // Deleted and moved files leave their text behind. It is let go
        // once there is as much of it as of the rest.
        if !snapshot.scanning && self.read.len() > 1000 && there * 2 < self.read.len() {
            let mut left = std::mem::take(&mut self.read);
            snapshot.each(|folder| {
                let path = folder.path();
                for e in folder.entries() {
                    let path = path.join(&*folder.name(e));
                    let pages = match self.of {
                        Of::Scans if self.of.takes(&folder.name(e), e.size()) => PAGES,
                        _ => 0,
                    };
                    let keys = (0..=pages).map(|n| paged(&path, n)).filter(|_| pages > 0);
                    for key in keys.chain([path.clone()]) {
                        if let Some(r) = left.remove(&key) {
                            self.read.insert(key, r);
                        }
                    }
                }
            });
            let _ = self.write();
        }
    }

    /// Keep the text of a file `next` gave last. `pages` are those of a
    /// document that are scans, or tell how many there are around a page.
    pub fn put(&mut self, file: &Found, text: &str, pages: Vec<Pages>) {
        // Listed anew meanwhile, it may not be the last any more, or gone.
        let same = |p: &Found| p.path == file.path && p.page == file.page;
        if let Some(at) = self.queue.iter().rposition(same) {
            self.queue.remove(at);
            self.keep(file, file.key(), text, pages);
        }
    }

    fn keep(&mut self, file: &Found, key: PathBuf, text: &str, pages: Vec<Pages>) {
        let mut text = self.of.plain(text);
        let end = (0..=self.of.most().min(text.len()))
            .rev()
            .find(|&i| text.is_char_boundary(i));
        text.truncate(end.unwrap_or(0));
        let mut one = Read {
            size: file.size,
            modified: file.modified,
            at: self.end,
            len: text.len(),
            pages,
        };
        if let (Some(texts), Some(log)) = (&mut self.texts, &mut self.log) {
            // The text first, so that whatever the list tells of is there.
            if texts.write_all(text.as_bytes()).is_err() {
                // No room. It counts as without text until the next launch.
                one.len = 0;
            } else {
                let mut out = vec![];
                // In one go, so that a line is cut short only by a power cut.
                let _ =
                    line(&mut out, &key, &one, (one.at, one.len)).and_then(|_| log.write_all(&out));
            }
            self.end = texts.metadata().map_or(self.end, |m| m.len());
        } else {
            one.len = 0;
        }
        self.read.insert(key, one);
        self.count += 1;
    }

    /// The file under way was left for another time, by choice.
    pub fn leave(&self) {
        let _ = fs::remove_file(self.trying());
    }

    /// How many files are read, of how many.
    pub fn progress(
        &mut self,
        snapshot: Option<&Arc<Snapshot>>,
        documents: Option<&Texts>,
    ) -> (usize, usize) {
        if self.queue.is_empty()
            && let Some(snapshot) = snapshot
        {
            self.look(snapshot, documents);
        }
        (self.all - self.queue.len(), self.all)
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        for file in [
            self.list(),
            self.body(self.number),
            self.letters(),
            self.trying(),
        ] {
            let _ = fs::remove_file(file);
        }
        *self = Self::load(&self.folder, self.of);
    }

    /// Files with `text` in them, of those `snapshot` has as they were when
    /// read. In a picture words stand anywhere, so each may, but on one page
    /// of a scan. In a document they follow one another, as in any other file.
    pub fn search(&self, text: &str, snapshot: &Snapshot) -> Vec<Found> {
        let text = self.of.plain(text);
        let words: Vec<&str> = match self.of {
            Of::Pictures | Of::Scans => text.split(' ').filter(|w| !w.is_empty()).collect(),
            Of::Documents => vec![&*text],
        };
        if text.is_empty() {
            return vec![];
        }
        let words: Vec<_> = words
            .iter()
            .map(|w| memchr::memmem::Finder::new(w.as_bytes()))
            .collect();
        let mut folders: HashMap<PathBuf, HashMap<String, Vec<&Read>>> = HashMap::new();
        let _ = self.each(|path, text| {
            if !words.iter().all(|w| w.find(text).is_some()) {
                return Ok(());
            }
            let read = &self.read[path];
            let whole = path.to_str().filter(|_| self.of == Of::Scans);
            let whole = whole.and_then(|p| p.rsplit_once('\n'));
            let path = whole.map_or(path, |p| Path::new(p.0));
            if let (Some(folder), Some(name)) = (path.parent(), path.file_name())
                && let Some(name) = name.to_str()
            {
                let names = folders.entry(folder.to_owned()).or_default();
                // Pages of what the file was before may be among them.
                names.entry(name.to_owned()).or_default().push(read);
            }
            Ok(())
        });
        let mut found = vec![];
        for (path, names) in folders {
            let Some(folder) = snapshot.find(&path) else {
                continue;
            };
            for e in folder.entries() {
                let name = folder.name(e);
                let same = |r: &&Read| r.size == e.size() && r.modified == e.modified();
                if names.get(&*name).is_some_and(|all| all.iter().any(same)) {
                    found.push(Found {
                        path: path.join(&*name),
                        size: e.size(),
                        modified: e.modified(),
                        kind: e.kind(),
                        page: 0,
                    });
                }
            }
        }
        found
    }
}

/// Put what was found in order, only what is in `among` if that is given.
pub fn arrange(found: &mut Vec<Found>, sort: Sort, among: Option<&HashSet<PathBuf>>) {
    if let Some(among) = among {
        found.retain(|f| among.contains(&f.path));
    }
    match sort {
        Sort::Name => {
            found.sort_by_cached_key(|p| p.path.file_name().map(|n| fold(&n.to_string_lossy())));
        }
        Sort::Size => found.sort_unstable_by_key(|p| Reverse(p.size)),
        _ => found.sort_unstable_by_key(|p| Reverse(p.modified)),
    }
}

// `at` is where its text is, and how long.
fn line(out: &mut impl Write, path: &Path, r: &Read, at: (u64, usize)) -> io::Result<()> {
    let one = (
        path.to_string_lossy(),
        r.size,
        r.modified,
        at.0,
        at.1,
        &r.pages,
    );
    serde_json::to_writer(&mut *out, &one)?;
    out.write_all(b"\n")
}
