//! The text found in pictures. Android recognises it, one picture at a time.
//! Here it is kept, searched, and matched with the pictures there are now.
use biteverything::{
    index::{Kind, Snapshot, fold},
    search::Sort,
};
use std::{
    cmp::Reverse,
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

// Smaller ones are icons and the like, with no text to look for.
const LEAST: u64 = 4096;
// More than this is kept of no picture.
const MOST: usize = 20_000;
// A picture that takes the app down with it is given up after this many tries.
const TRIES: u32 = 3;

struct Read {
    size: u64,
    modified: i64,
    // As `plain` leaves it, words parted by one space. Empty without any.
    text: String,
}

/// A picture whose text matches.
#[derive(Debug, PartialEq)]
pub struct Picture {
    pub path: PathBuf,
    pub size: u64,
    pub modified: i64,
}

/// What there is to do next.
#[derive(Debug, PartialEq)]
pub enum Next {
    Read(Picture),
    /// The index is not ready to say.
    Wait,
    Done,
}

pub struct Pictures {
    file: PathBuf,
    log: Option<fs::File>,
    read: HashMap<PathBuf, Read>,
    // Pictures to read, the newest last, and how many there are in all.
    queue: Vec<Picture>,
    all: usize,
    // The index these were last listed from.
    seen: Weak<Snapshot>,
}

type Line = (String, u64, i64, String);

impl Pictures {
    pub fn load(file: PathBuf) -> Self {
        let mut read = HashMap::new();
        let mut whole = true;
        let text = fs::read(&file).unwrap_or_default();
        for line in text.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            match serde_json::from_slice::<Line>(line) {
                Ok((path, size, modified, text)) => {
                    let one = Read {
                        size,
                        modified,
                        text,
                    };
                    read.insert(path.into(), one);
                }
                Err(_) => whole = false,
            }
        }
        whole &= text.is_empty() || text.ends_with(b"\n");
        let mut all = Self {
            file,
            log: None,
            read,
            queue: vec![],
            all: 0,
            seen: Weak::new(),
        };
        // Cut short when the app was stopped. What is added goes after a
        // whole line only.
        if !whole {
            let _ = all.write();
        }
        all
    }

    // Write everything afresh, leaving out what has been replaced.
    fn write(&mut self) -> io::Result<()> {
        self.log = None;
        let new = self.file.with_extension("new");
        let mut out = io::BufWriter::new(fs::File::create(&new)?);
        for (path, r) in &self.read {
            line(&mut out, path, r)?;
        }
        out.into_inner()?.sync_data()?;
        fs::rename(new, &self.file)
    }

    fn trying(&self) -> PathBuf {
        self.file.with_extension("trying")
    }

    /// The next picture to read, the newest first.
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
                return Next::Read(Picture {
                    path: next.path.clone(),
                    ..*next
                });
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

    // List the pictures not read yet, or changed since.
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
                if e.kind() != Kind::Image || e.size() < LEAST {
                    continue;
                }
                let name = folder.name(e);
                if !readable(&name) {
                    continue;
                }
                self.all += 1;
                let picture = Picture {
                    path: path.join(&*name),
                    size: e.size(),
                    modified: e.modified(),
                };
                let known = self.read.get(&picture.path);
                there += usize::from(known.is_some());
                if known.is_none_or(|r| r.size != picture.size || r.modified != picture.modified) {
                    self.queue.push(picture);
                }
            }
        });
        self.queue.sort_unstable_by_key(|p| p.modified);
        // Deleted and moved pictures leave their text behind. It is let go
        // once there is as much of it as of the rest.
        if !snapshot.scanning && self.read.len() > 1000 && there * 2 < self.read.len() {
            let mut left = std::mem::take(&mut self.read);
            snapshot.each(|folder| {
                let path = folder.path();
                for e in folder.entries().iter().filter(|e| e.kind() == Kind::Image) {
                    let path = path.join(&*folder.name(e));
                    if let Some(r) = left.remove(&path) {
                        self.read.insert(path, r);
                    }
                }
            });
            let _ = self.write();
        }
    }

    /// Keep the text of a picture `next` gave.
    pub fn put(&mut self, path: &Path, text: &str) {
        let Some(at) = self.queue.iter().rposition(|p| p.path == path) else {
            return;
        };
        let picture = self.queue.remove(at);
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut text = plain(&words.join(" "));
        let end = (0..=MOST.min(text.len()))
            .rev()
            .find(|&i| text.is_char_boundary(i));
        text.truncate(end.unwrap_or(0));
        let one = Read {
            size: picture.size,
            modified: picture.modified,
            text,
        };
        if self.log.is_none() {
            let open = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.file);
            self.log = open.ok();
        }
        if let Some(log) = &mut self.log {
            let mut out = vec![];
            // In one go, so that a line is cut short only by a power cut.
            let _ = line(&mut out, path, &one).and_then(|_| log.write_all(&out));
        }
        self.read.insert(picture.path, one);
    }

    /// The picture under way was left for another time, by choice.
    pub fn leave(&self) {
        let _ = fs::remove_file(self.trying());
    }

    /// How many pictures are read, of how many.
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
        for file in [self.file.clone(), self.trying()] {
            let _ = fs::remove_file(file);
        }
        *self = Self::load(self.file.clone());
    }

    /// Pictures with every word of `text` in them, of those `snapshot` has
    /// as they were when read.
    pub fn search(&self, text: &str, sort: Sort, snapshot: &Snapshot) -> Vec<Picture> {
        let text = plain(text);
        let words: Vec<_> = text
            .split(|c: char| c.is_whitespace() || c == '"')
            .filter(|w| !w.is_empty())
            .map(|w| memchr::memmem::Finder::new(w.as_bytes()))
            .collect();
        if words.is_empty() {
            return vec![];
        }
        let mut folders: HashMap<&Path, HashMap<&str, &Read>> = HashMap::new();
        for (path, r) in &self.read {
            if words.iter().all(|w| w.find(r.text.as_bytes()).is_some())
                && let (Some(folder), Some(name)) = (path.parent(), path.file_name())
                && let Some(name) = name.to_str()
            {
                folders.entry(folder).or_default().insert(name, r);
            }
        }
        let mut found = vec![];
        for (path, names) in folders {
            let Some(folder) = snapshot.find(path) else {
                continue;
            };
            for e in folder.entries().iter().filter(|e| e.kind() == Kind::Image) {
                let name = folder.name(e);
                let same = names.get(&*name);
                if same.is_some_and(|r| r.size == e.size() && r.modified == e.modified()) {
                    found.push(Picture {
                        path: path.join(&*name),
                        size: e.size(),
                        modified: e.modified(),
                    });
                }
            }
        }
        match sort {
            Sort::Name => {
                found.sort_by_cached_key(|p| p.path.file_name().map(|n| fold(&n.to_string_lossy())))
            }
            Sort::Size => found.sort_unstable_by_key(|p| Reverse(p.size)),
            _ => found.sort_unstable_by_key(|p| Reverse(p.modified)),
        }
        found
    }
}

// Folded as names are. The recogniser often takes 0 for o, so both are one.
fn plain(text: &str) -> String {
    fold(text).replace('0', "o")
}

fn line(out: &mut impl Write, path: &Path, r: &Read) -> io::Result<()> {
    let one = (path.to_string_lossy(), r.size, r.modified, &r.text);
    serde_json::to_writer(&mut *out, &one)?;
    out.write_all(b"\n")
}

// What Android itself can open.
fn readable(name: &str) -> bool {
    let end = name.rsplit_once('.').map(|n| n.1.to_ascii_lowercase());
    matches!(
        end.as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "heic" | "bmp" | "avif" | "gif")
    )
}
