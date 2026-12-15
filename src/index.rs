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

// 24 bytes on the supported 64-bit targets. A name lives in the parent
// block, so the index never needs an allocation or a full path per result.
#[derive(Clone, Copy)]
pub struct Entry {
    pub size: u64,
    pub modified: i64,
    pub(crate) start: u32,
    folded_len: u16,
    has_original: bool,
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

    pub fn folded(&self, e: &Entry) -> &str {
        let start = e.start as usize;
        &self.names[start..start + usize::from(e.folded_len)]
    }

    pub fn name(&self, e: &Entry) -> &str {
        if !e.has_original {
            return self.folded(e);
        }
        let original = &self.names[e.start as usize + usize::from(e.folded_len)..];
        // File names cannot contain NUL. Only mixed-case names carry a
        // second spelling, and only display / path operations decode it.
        &original[..memchr::memchr(0, original.as_bytes()).unwrap()]
    }

    pub fn push(&mut self, name: &str, folder: bool, size: u64, modified: i64) {
        let start = self.names.len();
        let has_original = if name.is_ascii() {
            self.names.push_str(name);
            let mixed = name.as_bytes().iter().any(u8::is_ascii_uppercase);
            if mixed {
                self.names[start..].make_ascii_lowercase();
            }
            mixed
        } else {
            let folded = name.to_lowercase();
            self.names.push_str(&folded);
            folded != name
        };
        let folded = &self.names[start..];
        let entry = Entry {
            start: u32::try_from(start).expect("directory name block exceeds 4 GiB"),
            folded_len: u16::try_from(folded.len()).expect("oversize filename"),
            has_original,
            size,
            modified,
            kind: if folder {
                Kind::Folder
            } else {
                Kind::of(folded)
            },
        };
        if has_original {
            self.names.push_str(name);
            self.names.push('\0');
        }
        self.entries.push(entry);
    }

    // Resolve a batch of file events from their final state. A rename can
    // generate create, write and delete notifications for the same name.
    // Return None to fall back to enumeration for a directory change, an
    // ambiguous event, or a large burst. Never read file contents.
    fn patch_files(&self, changes: &HashSet<String>, settings: &Settings) -> Option<Directory> {
        if changes.is_empty() || changes.len() > 128 || !safe_directory(&self.path) {
            return None;
        }
        // On case-insensitive volumes two paths from a case-only rename
        // can both resolve to the new file. Enumerate to get its actual name.
        if cfg!(any(windows, target_os = "macos")) && changes.len() > 1 {
            let mut folded = HashSet::new();
            if changes.iter().any(|n| !folded.insert(n.to_lowercase())) {
                return None;
            }
        }
        let mut updates = Vec::with_capacity(changes.len());
        for name in changes {
            let meta = match fs::symlink_metadata(self.path.join(name)) {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if meta.is_dir() {
                return None;
            }
            if is_visible(&meta, settings.hidden) {
                updates.push((name, meta.len(), modified(&meta)));
            }
        }

        // Copy untouched spans verbatim, without looking up sibling metadata
        // or normalizing their names again. Old readers keep their snapshot.
        let mut next = Directory::new(self.path.clone());
        next.entries
            .reserve_exact(self.entries.len() + updates.len());
        let extra: usize = updates.iter().map(|(name, _, _)| name.len() * 2 + 1).sum();
        next.names.reserve_exact(self.names.len() + extra);
        let single = if changes.len() == 1 {
            changes.iter().next()
        } else {
            None
        };
        for (i, e) in self.entries.iter().enumerate() {
            let name = self.name(e);
            if single.map_or_else(|| changes.contains(name), |s| s == name) {
                if e.kind == Kind::Folder {
                    return None;
                }
                continue;
            }
            let end = self
                .entries
                .get(i + 1)
                .map_or(self.names.len(), |n| n.start as usize);
            next.entries.push(Entry {
                start: next.names.len() as u32,
                ..*e
            });
            next.names.push_str(&self.names[e.start as usize..end]);
        }
        for (name, size, time) in updates {
            next.push(name, false, size, time);
        }
        next.entries.shrink_to_fit();
        next.names.shrink_to_fit();
        Some(next)
    }

    fn folders(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.entries
            .iter()
            .filter(|e| e.kind == Kind::Folder)
            .map(|e| self.path.join(self.name(e)))
    }
}

fn is_visible(meta: &fs::Metadata, _hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if attrs & 0x400 != 0 || (!_hidden && attrs & 2 != 0) {
            return false;
        }
    }
    meta.is_file() || meta.is_dir()
}

fn modified(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs() as i64)
}

fn safe_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        m.is_dir()
    })
}

fn read(
    path: Arc<Path>,
    settings: &Settings,
    skipped: &mut usize,
    stop: &AtomicBool,
) -> io::Result<Directory> {
    let mut dir = Directory::new(path.clone());
    // Filter exclusions once per directory, avoiding full paths in the file loop.
    let excluded: Vec<_> = settings
        .excluded
        .iter()
        .filter(|p| p.parent() == Some(path.as_ref()))
        .filter_map(|p| p.file_name())
        .collect();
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
        if excluded.contains(&os_name.as_os_str()) {
            continue;
        }
        let Ok(meta) = file.metadata() else {
            *skipped += 1;
            continue;
        };
        if is_visible(&meta, settings.hidden) {
            dir.push(name, meta.is_dir(), meta.len(), modified(&meta));
        }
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
    watched_root: Option<PathBuf>,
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
            for child in dir.folders() {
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
        if !safe_directory(&path) || !settings.allows(&path) {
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
            && self.watched_root.as_deref() != Some(&path)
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
                // Preserve native enumeration order and avoid building a hash
                // table of paths on the initial walk. Only a rescan needs a diff.
                if let Some(previous) = old {
                    let mut gone: HashSet<_> = previous.folders().collect();
                    for child in dir.folders() {
                        if !gone.remove(&child) {
                            pending.push_back(child);
                        }
                    }
                    for child in gone {
                        self.remove(&child);
                    }
                } else {
                    pending.extend(dir.folders());
                }
                self.dirs.insert(path, Arc::new(dir));
            }
            Err(_) => {
                self.skipped += 1;
                self.remove(&path);
            }
        }
    }
}

pub fn run(settings: Settings, stop: Arc<AtomicBool>, publish: impl FnMut(Snapshot)) {
    run_seeded(settings, stop, || None, publish)
}
/// Use a complete, verified snapshot only after recursive monitoring starts.
pub fn run_seeded(
    settings: Settings,
    stop: Arc<AtomicBool>,
    seed: impl FnOnce() -> Option<Arc<Snapshot>>,
    mut publish: impl FnMut(Snapshot),
) {
    let (tx, rx) = mpsc::sync_channel(4096);
    let overflow = Arc::new(AtomicBool::new(false));
    let lost = overflow.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if let Ok(e) = &event
            && matches!(e.kind, EventKind::Access(_))
            && !e.need_rescan()
        {
            return;
        }
        if tx.try_send(event).is_err() {
            lost.store(true, Ordering::Release);
        }
    })
    .ok();
    let mut tree = Tree {
        watched_root: None,
        dirs: HashMap::new(),
        watch_failed: watcher.is_none(),
        watcher,
        skipped: 0,
    };
    let mut pending = VecDeque::from(settings.roots.clone());
    let mut reuse = HashMap::new();
    if cfg!(windows)
        && let [root] = settings.roots.as_slice()
        && safe_directory(root)
        && let Some(w) = tree.watcher.as_mut()
        && w.watch(root, RecursiveMode::Recursive).is_ok()
    {
        tree.watched_root = Some(root.clone());
        if let Some(data) = seed() {
            reuse.extend(data.dirs.iter().map(|d| (d.path.clone(), d.clone())));
        }
    }
    let mut last = Instant::now();
    loop {
        while let Some(path) = pending.pop_front() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if !reuse.is_empty()
                && let Some(dir) = reuse.remove(path.as_path())
                && settings.allows(&path)
                && safe_directory(&path)
            {
                pending.extend(dir.folders());
                tree.dirs.insert(dir.path.clone(), dir);
            } else {
                tree.refresh(path, &mut pending, &settings, &stop);
            }
            if last.elapsed() > Duration::from_millis(400) && !pending.is_empty() {
                publish(tree.snapshot(true));
                last = Instant::now();
            }
        }
        if reuse.capacity() > 0 {
            reuse = HashMap::new();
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
            // Keep single saves responsive. Batch longer when writes keep arriving.
            let mut batch = vec![first];
            let start = Instant::now();
            while batch.len() < 4096 && start.elapsed() < Duration::from_millis(180) {
                match rx.recv_timeout(Duration::from_millis(45)) {
                    Ok(e) => batch.push(e),
                    Err(_) => break,
                }
            }
            let mut dirty = HashMap::<PathBuf, HashSet<String>>::new();
            let mut changed = false;
            let mut rebuild = overflow.swap(false, Ordering::AcqRel);
            for event in batch {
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
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            if settings.hidden || !name.starts_with('.') {
                                dirty
                                    .entry(p.to_owned())
                                    .or_default()
                                    .insert(name.to_owned());
                            }
                        } else {
                            pending.push_back(p.to_owned());
                        }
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
                        changed = true;
                        if path.is_dir() && settings.allows(&path) {
                            pending.push_back(path);
                        }
                    }
                }
            }
            if rebuild {
                pending.clear();
                pending.extend(settings.roots.iter().cloned());
                let mut children: Vec<_> = tree
                    .dirs
                    .keys()
                    .filter(|p| !settings.roots.contains(&p.to_path_buf()))
                    .map(|p| p.to_path_buf())
                    .collect();
                children.sort_unstable();
                pending.extend(children);
            } else {
                for (path, names) in dirty {
                    let Some(block) = tree.dirs.get_mut(path.as_path()) else {
                        continue;
                    };
                    if let Some(next) = block.patch_files(&names, &settings) {
                        *block = Arc::new(next);
                        changed = true;
                    } else {
                        pending.push_back(path);
                    }
                }
            }
            if changed || !pending.is_empty() {
                break;
            }
        }
        last = Instant::now();
    }
}
