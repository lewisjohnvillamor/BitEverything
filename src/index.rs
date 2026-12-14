//! Immutable per-directory blocks let searches keep reading while a folder changes.
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub roots: Vec<PathBuf>,
    pub hidden: bool,
    #[serde(default)]
    pub excluded: Vec<PathBuf>,
}

impl Settings {
    pub fn allows(&self, path: &Path) -> bool {
        self.roots.iter().any(|p| path.starts_with(p))
            && !self.excluded.iter().any(|p| path.starts_with(p))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Other,
    Folder,
    Document,
    Image,
    Video,
    Audio,
    Archive,
    Code,
}

impl Kind {
    pub fn of(name: &str) -> Self {
        match name.rsplit_once('.').map(|p| p.1).unwrap_or("") {
            "txt" | "pdf" | "md" | "rtf" | "doc" | "docx" | "ppt" | "pptx" | "xls" | "xlsx"
            | "csv" | "pages" | "numbers" | "key" | "odt" | "ods" | "epub" => Self::Document,
            "jpg" | "jpeg" | "png" | "gif" | "avif" | "webp" | "tif" | "tiff" | "heic" | "svg"
            | "bmp" | "ico" | "psd" | "raw" | "dng" => Self::Image,
            "mov" | "mp4" | "mkv" | "webm" | "wmv" | "avi" | "m4v" | "mpeg" => Self::Video,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "aiff" => Self::Audio,
            "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "tgz" => Self::Archive,
            "rs" | "py" | "js" | "ts" | "go" | "java" | "cpp" | "c" | "h" | "cs" | "rb"
            | "swift" | "kt" | "css" | "html" | "json" | "toml" | "yaml" | "sh" | "tsx" | "jsx"
            | "vue" => Self::Code,
            _ => Self::Other,
        }
    }
}

pub struct Entry {
    pub size: u64,
    pub modified: i64,
    start: u32,
    len: u32,
    folded_len: u32,
    pub kind: Kind,
}

pub struct Directory {
    pub path: Arc<Path>,
    pub entries: Vec<Entry>,
    pub(crate) names: String,
}

impl Directory {
    pub fn new(path: Arc<Path>) -> Self {
        Self {
            path,
            entries: vec![],
            names: String::new(),
        }
    }
    pub fn name(&self, e: &Entry) -> &str {
        &self.names[e.start as usize..(e.start + e.len) as usize]
    }
    pub fn folded(&self, e: &Entry) -> &str {
        if e.folded_len == 0 {
            return self.name(e);
        }
        let start = (e.start + e.len) as usize;
        &self.names[start..start + e.folded_len as usize]
    }
    pub fn push(&mut self, name: &str, folder: bool, size: u64, modified: i64) {
        let start = self.names.len() as u32;
        self.names.push_str(name);
        let folded_len = if name.chars().any(char::is_uppercase) {
            let folded = name.to_lowercase();
            self.names.push_str(&folded);
            folded.len() as u32
        } else {
            0
        };
        let mut entry = Entry {
            start,
            len: name.len() as u32,
            folded_len,
            size,
            modified,
            kind: Kind::Folder,
        };
        if !folder {
            entry.kind = Kind::of(self.folded(&entry));
        }
        self.entries.push(entry);
    }
    fn subdirs(&self) -> HashSet<PathBuf> {
        self.entries
            .iter()
            .filter(|e| e.kind == Kind::Folder)
            .map(|e| self.path.join(self.name(e)))
            .collect()
    }
}

fn read(
    path: Arc<Path>,
    settings: &Settings,
    skipped: &mut usize,
    stop: &AtomicBool,
) -> io::Result<Directory> {
    let mut dir = Directory::new(path.clone());
    for item in fs::read_dir(&path)? {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(file) = item else {
            *skipped += 1;
            continue;
        };
        let os_name = file.file_name();
        // Do not offer an action on a different path via lossy UTF-8 conversion.
        let Some(name) = os_name.to_str() else {
            *skipped += 1;
            continue;
        };
        if !settings.hidden && name.starts_with('.') {
            continue;
        }
        if !settings.excluded.is_empty() && settings.excluded.contains(&file.path()) {
            continue;
        }
        let Ok(meta) = file.metadata() else {
            *skipped += 1;
            continue;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let attrs = meta.file_attributes();
            if attrs & 0x400 != 0 || (!settings.hidden && attrs & 2 != 0) {
                continue;
            }
        }
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |t| t.as_secs() as i64);
        dir.push(name, meta.is_dir(), meta.len(), modified);
    }
    dir.entries.shrink_to_fit();
    dir.names.shrink_to_fit();
    Ok(dir)
}

#[derive(Default)]
pub struct Snapshot {
    pub dirs: Vec<Arc<Directory>>,
    pub count: usize,
    pub scanning: bool,
    pub skipped: usize,
    pub watch_failed: bool,
}

struct Tree {
    dirs: HashMap<Arc<Path>, Arc<Directory>>,
    watcher: Option<RecommendedWatcher>,
    skipped: usize,
    watch_failed: bool,
}

impl Tree {
    fn snapshot(&self, scanning: bool) -> Snapshot {
        Snapshot {
            dirs: self
                .dirs
                .values()
                .filter(|d| !d.entries.is_empty())
                .cloned()
                .collect(),
            count: self.dirs.values().map(|d| d.entries.len()).sum(),
            scanning,
            skipped: self.skipped,
            watch_failed: self.watch_failed,
        }
    }
    fn remove(&mut self, path: &Path) {
        if let Some(dir) = self.dirs.remove(path) {
            #[cfg(target_os = "linux")]
            if let Some(w) = &mut self.watcher {
                let _ = w.unwatch(path);
            }
            for child in dir.subdirs() {
                self.remove(&child);
            }
        }
    }
    fn refresh(
        &mut self,
        path: PathBuf,
        pending: &mut VecDeque<PathBuf>,
        settings: &Settings,
        stop: &AtomicBool,
    ) {
        let path: Arc<Path> = path.into();
        // A queued folder can disappear or become a link during a rename.
        // Never follow its replacement outside the selected tree.
        let safe = fs::symlink_metadata(&path).is_ok_and(|m| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return false;
                }
            }
            m.is_dir()
        });
        if !safe || !settings.allows(&path) {
            self.remove(&path);
            if settings.roots.iter().any(|p| p == path.as_ref()) {
                self.skipped += 1;
            }
            return;
        }
        let old = self.dirs.get(&path);
        // Inotify needs one watch per directory. Register just before reading
        // each one, avoiding a second recursive walk and watches on exclusions.
        if old.is_none()
            && (cfg!(target_os = "linux") || settings.roots.iter().any(|p| p == path.as_ref()))
        {
            let mode = if cfg!(target_os = "linux") {
                RecursiveMode::NonRecursive
            } else {
                RecursiveMode::Recursive
            };
            if let Some(w) = &mut self.watcher
                && w.watch(&path, mode).is_err()
            {
                self.watch_failed = true;
            }
        }
        match read(path.clone(), settings, &mut self.skipped, stop) {
            Ok(dir) => {
                let before = old.map_or_else(HashSet::new, |d| d.subdirs());
                let after = dir.subdirs();
                for gone in before.difference(&after) {
                    self.remove(gone);
                }
                pending.extend(after.difference(&before).cloned());
                self.dirs.insert(path, Arc::new(dir));
            }
            Err(_) => {
                self.skipped += 1;
                self.remove(&path);
            }
        }
    }
}

pub fn run(settings: Settings, stop: Arc<AtomicBool>, publish: impl Fn(Snapshot)) {
    let (tx, rx) = mpsc::sync_channel(4096);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if matches!(&event,Ok(e) if matches!(e.kind,EventKind::Access(_)) && !e.need_rescan()) {
            return;
        }
        if tx.try_send(event).is_err() {
            lost.store(true, Ordering::Release);
        }
    })
    .ok();
    let mut tree = Tree {
        dirs: HashMap::new(),
        watch_failed: watcher.is_none(),
        watcher,
        skipped: 0,
    };
    let mut pending = VecDeque::from(settings.roots.clone());
    let mut last = Instant::now();
    loop {
        while let Some(path) = pending.pop_front() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            tree.refresh(path, &mut pending, &settings, &stop);
            if last.elapsed() > Duration::from_millis(400) && !pending.is_empty() {
                publish(tree.snapshot(true));
                last = Instant::now();
            }
        }
        publish(tree.snapshot(false));
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let first = match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(e) => e,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return,
            };
            std::thread::sleep(Duration::from_millis(125));
            let mut dirty = HashSet::new();
            let mut removed = false;
            let mut rebuild = overflow.swap(false, Ordering::AcqRel);
            for event in std::iter::once(first).chain(rx.try_iter().take(4096)) {
                let Ok(e) = event else {
                    rebuild = true;
                    continue;
                };
                if e.need_rescan() {
                    rebuild = true;
                    continue;
                }
                for path in e.paths {
                    if let Some(p) = path.parent()
                        && tree.dirs.contains_key(p)
                        && settings.allows(&path)
                    {
                        dirty.insert(p.to_owned());
                    }
                    if tree.dirs.contains_key(path.as_path())
                        && (!path.exists()
                            || matches!(
                                e.kind,
                                EventKind::Create(_)
                                    | EventKind::Modify(notify::event::ModifyKind::Name(_))
                            ))
                    {
                        tree.remove(&path);
                        removed = true;
                        if path.is_dir() && settings.allows(&path) {
                            dirty.insert(path);
                        }
                    }
                }
            }
            if rebuild {
                pending.extend(tree.dirs.keys().map(|p| p.to_path_buf()));
                pending.extend(settings.roots.iter().cloned());
            } else {
                pending.extend(dirty);
            }
            if removed || !pending.is_empty() {
                break;
            }
        }
        last = Instant::now();
    }
}
