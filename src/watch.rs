//! Reports of what changes beneath the indexed folders while the app runs.
//! Linux hands out one watch per folder, taken here straight from the
//! kernel. Elsewhere one watch covers a whole tree.
use std::{path::PathBuf, time::Duration};

pub enum Change {
    /// Something at this path changed. The flag is set when a name appeared
    /// or moved, rather than a file's contents changing.
    At(PathBuf, bool),
    /// Reports were dropped, so anything may have changed.
    Lost,
}

// The most reports taken in one go, so a storm cannot hold up everything else.
const MOST: usize = 4096;

#[cfg(target_os = "linux")]
mod system {
    use super::{Change, MOST};
    use std::{
        collections::{HashMap, HashSet},
        ffi::{CString, OsStr, c_char, c_int, c_ulong},
        fs::File,
        io::Read,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
        time::Duration,
    };

    #[repr(C)]
    struct Poll {
        fd: c_int,
        events: i16,
        returned: i16,
    }

    unsafe extern "C" {
        fn inotify_init1(flags: c_int) -> c_int;
        fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
        fn inotify_rm_watch(fd: c_int, watch: c_int) -> c_int;
        fn poll(fds: *mut Poll, count: c_ulong, timeout: c_int) -> c_int;
    }

    // From <sys/inotify.h>: contents or attributes changed, a name moved
    // out or in, was created or deleted, and the folder itself was deleted
    // or moved.
    const NAMED: u32 = 0x40 | 0x80 | 0x100;
    // The filesystem beneath a watched folder was unmounted: what is listed
    // there now is another folder.
    const UNMOUNT: u32 = 0x2000;
    const WATCHED: u32 = 0x2 | 0x4 | 0x200 | 0x400 | 0x800 | NAMED;
    const MOVED: u32 = 0x800;
    const OVERFLOW: u32 = 0x4000;
    const IGNORED: u32 = 0x8000;
    // Only a folder, never the target of a link, and nothing about files
    // already unlinked from it.
    const ONLY: u32 = 0x0100_0000 | 0x0200_0000 | 0x0400_0000;
    // O_NONBLOCK and O_CLOEXEC, on every architecture Rust runs Linux on
    // except MIPS, SPARC and Alpha.
    const QUIET: c_int = 0o4000 | 0o2000000;

    pub struct Watcher {
        kernel: File,
        // The folder behind each watch, and the watch on each folder. The
        // kernel forgets a deleted folder by itself and says so, but keeps
        // watching one moved away.
        paths: Mutex<Watches>,
        // The mount table, which marks itself when something is mounted or
        // unmounted, and the mount points it listed last.
        mounts: Option<(File, HashSet<PathBuf>)>,
    }

    #[derive(Default)]
    struct Watches {
        paths: HashMap<c_int, Arc<Path>>,
        watches: HashMap<Arc<Path>, c_int>,
    }

    // Every mount point the table lists, from the fifth field of each line,
    // where a space, tab, newline or backslash is written in octal.
    fn mounted(table: &mut File) -> HashSet<PathBuf> {
        use std::io::Seek;
        let mut text = Vec::new();
        if table.rewind().is_err() || table.read_to_end(&mut text).is_err() {
            return HashSet::new();
        }
        text.split(|&b| b == b'\n')
            .filter_map(|line| line.split(|&b| b == b' ').nth(4))
            .map(|field| {
                let mut out = Vec::with_capacity(field.len());
                let mut i = 0;
                while i < field.len() {
                    match field.get(i..i + 4) {
                        Some([b'\\', a, b, c])
                            if [a, b, c].iter().all(|d| (b'0'..=b'7').contains(d)) =>
                        {
                            out.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                            i += 4;
                        }
                        _ => {
                            out.push(field[i]);
                            i += 1;
                        }
                    }
                }
                PathBuf::from(OsStr::from_bytes(&out))
            })
            .collect()
    }

    impl Watcher {
        pub fn new() -> Option<Self> {
            // The call takes no pointers. A descriptor it returns is ours alone.
            let fd = unsafe { inotify_init1(QUIET) };
            (fd >= 0).then(|| Self {
                kernel: unsafe { File::from_raw_fd(fd) },
                paths: Mutex::default(),
                mounts: File::open("/proc/self/mountinfo").ok().map(|mut table| {
                    let points = mounted(&mut table);
                    (table, points)
                }),
            })
        }

        /// Watch one folder. Safe to call from several threads at once.
        pub fn watch(&self, path: &Arc<Path>) -> bool {
            let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            // The path is NUL terminated and outlives the call.
            let watch = unsafe {
                inotify_add_watch(self.kernel.as_raw_fd(), name.as_ptr(), WATCHED | ONLY)
            };
            if watch >= 0 {
                let mut all = self.paths.lock().unwrap();
                // The same folder under a new name keeps its watch.
                if let Some(was) = all.paths.insert(watch, path.clone()) {
                    all.watches.remove(&was);
                }
                all.watches.insert(path.clone(), watch);
            }
            watch >= 0
        }

        /// Stop watching a folder that has left the index.
        pub fn unwatch(&self, path: &Path) {
            let mut all = self.paths.lock().unwrap();
            if let Some(watch) = all.watches.remove(path) {
                all.paths.remove(&watch);
                // A descriptor this watcher was given. A stale one is refused.
                unsafe { inotify_rm_watch(self.kernel.as_raw_fd(), watch) };
            }
        }

        /// Wait up to `timeout` for reports and pass on those that came.
        pub fn changes(&mut self, timeout: Duration, mut each: impl FnMut(Change)) {
            let mut ready = [
                Poll {
                    fd: self.kernel.as_raw_fd(),
                    events: 1,
                    returned: 0,
                },
                Poll {
                    fd: self.mounts.as_ref().map_or(-1, |m| m.0.as_raw_fd()),
                    events: 2,
                    returned: 0,
                },
            ];
            // Two descriptor entries, a negative one ignored, for the stated
            // number of milliseconds.
            unsafe { poll(ready.as_mut_ptr(), 2, timeout.as_millis() as c_int) };
            // A folder something was mounted on or unmounted from now lists
            // another filesystem. A mount sends no other report.
            if ready[1].returned != 0
                && let Some((table, before)) = &mut self.mounts
            {
                let now = mounted(table);
                for point in now.symmetric_difference(before) {
                    each(Change::At(point.clone(), true));
                }
                *before = now;
            }
            let all = self.paths.get_mut().unwrap();
            let mut buffer = [0_u8; 1 << 16];
            let mut seen = 0;
            // Reading ends with an error once the kernel has nothing queued.
            while seen < MOST
                && let Ok(len) = self.kernel.read(&mut buffer)
                && len > 0
            {
                let mut rest = &buffer[..len];
                // Each report is a watch, what happened, a cookie and the
                // length of the padded name that follows.
                while let Some((head, tail)) = rest.split_first_chunk::<16>() {
                    let field = |i: usize| u32::from_ne_bytes(*head[i..].first_chunk().unwrap());
                    let (watch, mask) = (field(0) as c_int, field(4));
                    let Some((name, tail)) = tail.split_at_checked(field(12) as usize) else {
                        break;
                    };
                    rest = tail;
                    seen += 1;
                    if mask & OVERFLOW != 0 {
                        each(Change::Lost);
                    } else if mask & IGNORED != 0 {
                        // The kernel let a watch go that was not given up
                        // here: its folder was deleted or unmounted. Whatever
                        // stands at that path now needs reading and watching.
                        if let Some(was) = all.paths.remove(&watch) {
                            all.watches.remove(&was);
                            each(Change::At(was.to_path_buf(), true));
                        }
                    } else if let Some(folder) = all.paths.get(&watch) {
                        // A report without a name is about the folder itself.
                        let name = name.split(|&b| b == 0).next().unwrap_or_default();
                        let path = match name {
                            [] => folder.to_path_buf(),
                            _ => folder.join(OsStr::from_bytes(name)),
                        };
                        each(Change::At(path, mask & (NAMED | MOVED | UNMOUNT) != 0));
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::{Change, MOST};
    use notify::{
        Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _, event::ModifyKind,
    };
    use std::{
        path::Path,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    pub struct Watcher {
        inner: Mutex<RecommendedWatcher>,
        queue: Mutex<mpsc::Receiver<notify::Result<Event>>>,
        lost: Arc<AtomicBool>,
    }

    impl Watcher {
        pub fn new() -> Option<Self> {
            let (tx, queue) = mpsc::sync_channel(MOST);
            let lost = Arc::new(AtomicBool::new(false));
            let full = lost.clone();
            let inner = notify::recommended_watcher(move |event: notify::Result<Event>| {
                if let Ok(e) = &event
                    && matches!(e.kind, EventKind::Access(_))
                    && !e.need_rescan()
                {
                    return;
                }
                if tx.try_send(event).is_err() {
                    full.store(true, Ordering::Release);
                }
            });
            Some(Self {
                inner: Mutex::new(inner.ok()?),
                queue: Mutex::new(queue),
                lost,
            })
        }

        /// Watch a folder and everything beneath it.
        pub fn watch(&self, path: &Arc<Path>) -> bool {
            let mut inner = self.inner.lock().unwrap();
            inner.watch(path, RecursiveMode::Recursive).is_ok()
        }

        pub fn unwatch(&self, path: &Path) {
            let _ = self.inner.lock().unwrap().unwatch(path);
        }

        /// Wait up to `timeout` for reports and pass on those that came.
        pub fn changes(&mut self, timeout: Duration, mut each: impl FnMut(Change)) {
            let queue = self.queue.get_mut().unwrap();
            let first = queue.recv_timeout(timeout).ok();
            for event in first.into_iter().chain(queue.try_iter().take(MOST)) {
                match event {
                    Ok(e) if !e.need_rescan() => {
                        let named = matches!(
                            e.kind,
                            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
                        );
                        e.paths
                            .into_iter()
                            .for_each(|path| each(Change::At(path, named)));
                    }
                    _ => each(Change::Lost),
                }
            }
            if self.lost.swap(false, Ordering::AcqRel) {
                each(Change::Lost);
            }
        }
    }
}

pub use system::Watcher;

/// What `watcher` hears within `timeout`. Without one the time just passes.
pub fn heard(watcher: &mut Option<Watcher>, timeout: Duration) -> Vec<Change> {
    let mut all = vec![];
    match watcher {
        Some(watcher) => watcher.changes(timeout, |change| all.push(change)),
        None => std::thread::sleep(timeout),
    }
    all
}
