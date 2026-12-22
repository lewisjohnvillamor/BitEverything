//! What the person opened from the app, so it comes first when it matches
//! again. Kept in a small file of its own beside the preferences, never in
//! the index and never shared with programs that search it.
use crate::index::fold;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Sender, channel},
    },
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};

// The most items remembered. The one that counts least goes first.
const MOST: usize = 500;
// An opening counts half as much after this many seconds: 30 days.
const HALF: f64 = 30. * 86_400.;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Item {
    path: String,
    // Openings, each counting less the longer ago, as of `at`.
    count: f64,
    at: i64,
    // The folded name, to pass over most items without their folders.
    #[serde(skip)]
    name: String,
}

impl Item {
    fn weight(&self, now: i64) -> f64 {
        // A clock set back counts as no time passed.
        self.count * 0.5_f64.powf((now - self.at).max(0) as f64 / HALF)
    }
}

/// Files and folders opened before, and how much each counts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    items: Vec<Item>,
    // When it was read or last added to. All count as of then, so that the
    // same search gives the same order until something else is opened.
    #[serde(skip)]
    now: i64,
}

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Opened {
    /// What the file at `path` remembers, or nothing when it is missing or
    /// cannot be read.
    pub fn load(path: &Path) -> Self {
        let mut all: Self = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        all.now = now();
        all.items.truncate(MOST);
        all.items.retain(|i| i.count.is_finite() && i.count > 0.);
        for item in &mut all.items {
            item.name = name_of(Path::new(&item.path)).unwrap_or_default();
        }
        all
    }

    /// Write it, for the person's own account alone to read.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut open = fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        io::Write::write_all(&mut open.open(&tmp)?, &serde_json::to_vec(self)?)?;
        fs::rename(tmp, path)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Count one opening of `path` at `now`.
    pub fn add(&mut self, path: &Path, now: i64) {
        // A name that is not text cannot be kept, nor often typed.
        let (Some(text), Some(name)) = (path.to_str(), name_of(path)) else {
            return;
        };
        self.now = now;
        if let Some(item) = self.items.iter_mut().find(|i| i.path == text) {
            item.count = item.weight(now) + 1.;
            item.at = now;
            return;
        }
        if self.items.len() >= MOST
            && let Some((least, _)) = self
                .items
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.weight(now).total_cmp(&b.1.weight(now)))
        {
            self.items.swap_remove(least);
        }
        self.items.push(Item {
            path: text.into(),
            count: 1.,
            at: now,
            name,
        });
    }

    /// The items whose folded name has `term` in it, and what each counts.
    pub(crate) fn named<'a>(
        &'a self,
        term: &'a memchr::memmem::Finder<'_>,
    ) -> impl Iterator<Item = (&'a Path, f64)> {
        self.items
            .iter()
            .filter(|i| term.find(i.name.as_bytes()).is_some())
            .map(|i| (Path::new(&i.path), i.weight(self.now)))
    }
}

/// Writes what was opened to its file, away from the window's thread.
/// Dropping it waits until the last of it is written.
pub struct Keeper {
    tx: Option<Sender<Arc<Opened>>>,
    thread: Option<JoinHandle<()>>,
}

impl Keeper {
    pub fn new(path: PathBuf) -> Self {
        let (tx, all) = channel::<Arc<Opened>>();
        let thread = std::thread::spawn(move || {
            while let Ok(first) = all.recv() {
                let last = all.try_iter().last().unwrap_or(first);
                let _ = last.save(&path);
            }
        });
        Self {
            tx: Some(tx),
            thread: Some(thread),
        }
    }

    pub fn keep(&self, all: Arc<Opened>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(all);
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn name_of(path: &Path) -> Option<String> {
    Some(fold(path.file_name()?.to_str()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    fn weight(all: &Opened, name: &str, now: i64) -> f64 {
        let term = memchr::memmem::Finder::new(name);
        let all = Opened { now, ..all.clone() };
        all.named(&term).map(|(_, w)| w).sum()
    }

    #[test]
    fn openings_count_less_with_time_and_the_least_goes_first() {
        let mut all = Opened::default();
        all.add(Path::new("/a/Résumé.pdf"), 0);
        all.add(Path::new("/a/Résumé.pdf"), 0);
        assert_eq!(all.len(), 1);
        assert!((weight(&all, "resume", 30 * DAY) - 1.).abs() < 1e-9);
        // A clock set back does not make it count more.
        assert_eq!(weight(&all, "resume", -DAY), 2.);
        for i in 0..MOST {
            all.add(Path::new(&format!("/b/{i}.txt")), 60 * DAY);
        }
        assert_eq!(all.len(), MOST);
        assert_eq!(weight(&all, "resume", 60 * DAY), 0.);
    }

    #[test]
    fn what_is_saved_loads_again_and_damage_loads_as_nothing() {
        let dir = std::env::temp_dir().join(format!("biteverything-opened-{}", std::process::id()));
        let file = dir.join("opened.json");
        let mut all = Opened::default();
        all.add(Path::new("/a/Report.pdf"), 5);
        let keeper = Keeper::new(file.clone());
        keeper.keep(Arc::new(all.clone()));
        all.add(Path::new("/a/Notes.txt"), 6);
        keeper.keep(Arc::new(all.clone()));
        drop(keeper);
        assert_eq!(Opened::load(&file).items, all.items);
        fs::write(&file, b"{\"items\": [{").unwrap();
        assert!(Opened::load(&file).is_empty());
        fs::remove_dir_all(dir).unwrap();
        assert!(Opened::load(&file).is_empty());
    }
}
