//! The text found in pictures and documents, which takes too long to read
//! again for every search. Whoever can read them does so one at a time. Here
//! the text is kept, searched, and matched with the files there are now.
use crate::documents;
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
};

/// What the texts are of.
#[derive(Clone, Copy, PartialEq)]
pub enum Of {
    Pictures,
    Documents,
}

impl Of {
    fn name(self) -> &'static str {
        match self {
            Self::Pictures => "pictures",
            Self::Documents => "documents",
        }
    }

    // Whether there is text to look for in a file. Images of a few kilobytes
    // are icons and the like.
    fn takes(self, name: &str, size: u64) -> bool {
        let end = name.rsplit_once('.').map(|n| n.1.to_ascii_lowercase());
        let kinds = match self {
            // What Android itself can open.
            Self::Pictures => &["jpg", "jpeg", "png", "webp", "heic", "bmp", "avif", "gif"][..],
            Self::Documents => documents::KINDS,
        };
        let fits = match self {
            Self::Pictures => size >= 4096,
            Self::Documents => (1..=documents::LARGEST).contains(&size),
        };
        fits && end.is_some_and(|e| kinds.contains(&&*e))
    }

    // More than this is kept of none.
    fn most(self) -> usize {
        match self {
            Self::Pictures => 20_000,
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
            Self::Pictures => text.replace('0', "o"),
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

// A file that takes the app down with it is given up after this many tries.
const TRIES: u32 = 3;

struct Read {
    size: u64,
    modified: i64,
    // Where its text is in the file of texts, and how long.
    at: u64,
    len: usize,
}

/// A file whose text matches, or is to be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub size: u64,
    pub modified: i64,
    pub kind: Kind,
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
    // The index these were last listed from.
    seen: Weak<Snapshot>,
}

type Line = (String, u64, i64, u64, usize);

impl Texts {
    pub fn load(folder: &Path, of: Of) -> Self {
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
        };
        let list = fs::read(all.list()).unwrap_or_default();
        let mut lines = list.split(|&b| b == b'\n');
        let first = lines.next().and_then(|l| serde_json::from_slice(l).ok());
        all.number = first.unwrap_or(0);
        all.open();
        let mut whole = first.is_some() && list.ends_with(b"\n");
        for line in lines.filter(|l| !l.is_empty()) {
            match serde_json::from_slice::<Line>(line) {
                Ok((path, size, modified, at, len)) if at + len as u64 <= all.end => {
                    let one = Read {
                        size,
                        modified,
                        at,
                        len,
                    };
                    all.read.insert(path.into(), one);
                }
                _ => whole = false,
            }
        }
        // Cut short when the app was stopped. What is added goes after a
        // whole line only.
        if !whole {
            let _ = all.write();
        }
        all
    }

    fn list(&self) -> PathBuf {
        self.folder.join(format!("{}.jsonl", self.of.name()))
    }

    fn body(&self, number: u64) -> PathBuf {
        self.folder.join(format!("{}.{number}.txt", self.of.name()))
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

    // Write everything afresh, leaving out what has been replaced.
    fn write(&mut self) -> io::Result<()> {
        let number = self.number + 1;
        let new = self.list().with_extension("new");
        let mut list = io::BufWriter::new(fs::File::create(&new)?);
        let mut body = io::BufWriter::new(fs::File::create(self.body(number))?);
        writeln!(list, "{number}")?;
        let mut end = 0;
        let mut moved = vec![];
        self.each(|path, text| {
            body.write_all(text)?;
            let r = &self.read[path];
            line(&mut list, path, r, end)?;
            moved.push((path.to_owned(), end));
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
            .filter_map(|(path, at)| {
                let r = self.read.remove(&path)?;
                Some((path, Read { at, ..r }))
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

    /// The next file to read, the newest first.
    pub fn next(&mut self, snapshot: Option<&Arc<Snapshot>>) -> Next {
        let Some(snapshot) = snapshot else {
            return Next::Wait;
        };
        if self.queue.is_empty() {
            self.look(snapshot);
        }
        while let Some(next) = self.queue.last() {
            // Noted before it is read: if reading it ends the app, this is
            // how the next launch knows.
            let trying = self.trying();
            let before: Option<(String, u32)> = fs::read(&trying)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok());
            let name = next.path.to_string_lossy().into_owned();
            let tries = before.filter(|b| b.0 == name).map_or(1, |b| b.1 + 1);
            if tries <= TRIES {
                let _ = fs::write(
                    trying,
                    serde_json::to_vec(&(name, tries)).unwrap_or_default(),
                );
                return Next::Read(next.clone());
            }
            let path = next.path.clone();
            self.put(&path, "");
        }
        if snapshot.scanning {
            return Next::Wait;
        }
        let _ = fs::remove_file(self.trying());
        Next::Done
    }

    // List the files not read yet, or changed since.
    fn look(&mut self, snapshot: &Arc<Snapshot>) {
        if self
            .seen
            .upgrade()
            .is_some_and(|s| Arc::ptr_eq(&s, snapshot))
        {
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
                self.all += 1;
                let picture = Found {
                    path: path.join(&*name),
                    size: e.size(),
                    modified: e.modified(),
                    kind: e.kind(),
                };
                let known = self.read.get(&picture.path);
                there += usize::from(known.is_some());
                if known.is_none_or(|r| r.size != picture.size || r.modified != picture.modified) {
                    self.queue.push(picture);
                }
            }
        });
        self.queue.sort_unstable_by_key(|p| p.modified);
        // Deleted and moved files leave their text behind. It is let go
        // once there is as much of it as of the rest.
        if !snapshot.scanning && self.read.len() > 1000 && there * 2 < self.read.len() {
            let mut left = std::mem::take(&mut self.read);
            snapshot.each(|folder| {
                let path = folder.path();
                for e in folder.entries() {
                    let path = path.join(&*folder.name(e));
                    if let Some(r) = left.remove(&path) {
                        self.read.insert(path, r);
                    }
                }
            });
            let _ = self.write();
        }
    }

    /// Keep the text of a file `next` gave.
    pub fn put(&mut self, path: &Path, text: &str) {
        let Some(at) = self.queue.iter().rposition(|p| p.path == path) else {
            return;
        };
        let file = self.queue.remove(at);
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
        };
        if let (Some(texts), Some(log)) = (&mut self.texts, &mut self.log) {
            // The text first, so that whatever the list tells of is there.
            if texts.write_all(text.as_bytes()).is_err() {
                // No room. It counts as without text until the next launch.
                one.len = 0;
            } else {
                let mut out = vec![];
                // In one go, so that a line is cut short only by a power cut.
                let _ = line(&mut out, path, &one, one.at).and_then(|_| log.write_all(&out));
            }
            self.end = texts.metadata().map_or(self.end, |m| m.len());
        } else {
            one.len = 0;
        }
        self.read.insert(file.path, one);
    }

    /// The file under way was left for another time, by choice.
    pub fn leave(&self) {
        let _ = fs::remove_file(self.trying());
    }

    /// How many files are read, of how many.
    pub fn progress(&mut self, snapshot: Option<&Arc<Snapshot>>) -> (usize, usize) {
        if self.queue.is_empty()
            && let Some(snapshot) = snapshot
        {
            self.look(snapshot);
        }
        (self.all - self.queue.len(), self.all)
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        for file in [self.list(), self.body(self.number), self.trying()] {
            let _ = fs::remove_file(file);
        }
        *self = Self::load(&self.folder, self.of);
    }

    /// Files with `text` in them, of those `snapshot` has as they were when
    /// read. In a picture words stand anywhere, so each may. In a document
    /// they follow one another, as in any other file.
    pub fn search(&self, text: &str, snapshot: &Snapshot) -> Vec<Found> {
        let text = self.of.plain(text);
        let words: Vec<&str> = match self.of {
            Of::Pictures => text.split(' ').filter(|w| !w.is_empty()).collect(),
            Of::Documents => vec![&*text],
        };
        if text.is_empty() {
            return vec![];
        }
        let words: Vec<_> = words
            .iter()
            .map(|w| memchr::memmem::Finder::new(w.as_bytes()))
            .collect();
        let mut folders: HashMap<PathBuf, HashMap<String, &Read>> = HashMap::new();
        let _ = self.each(|path, text| {
            if words.iter().all(|w| w.find(text).is_some())
                && let (Some(folder), Some(name)) = (path.parent(), path.file_name())
                && let Some(name) = name.to_str()
            {
                let names = folders.entry(folder.to_owned()).or_default();
                names.insert(name.to_owned(), &self.read[path]);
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
                let same = names.get(&*name);
                if same.is_some_and(|r| r.size == e.size() && r.modified == e.modified()) {
                    found.push(Found {
                        path: path.join(&*name),
                        size: e.size(),
                        modified: e.modified(),
                        kind: e.kind(),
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

fn line(out: &mut impl Write, path: &Path, r: &Read, at: u64) -> io::Result<()> {
    let one = (path.to_string_lossy(), r.size, r.modified, at, r.len);
    serde_json::to_writer(&mut *out, &one)?;
    out.write_all(b"\n")
}
