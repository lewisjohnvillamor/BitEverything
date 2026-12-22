//! Reports of what changes beneath the indexed folders while the app runs.
//! Linux hands out one watch per folder, taken here straight from the
//! kernel. Elsewhere one watch covers a whole tree.
use std::{cmp::Reverse, path::PathBuf, time::Duration};

/// How much a folder's watch matters, least first in order. Shallow folders
/// come first, then those that changed most recently.
pub type Rank = (usize, Reverse<i64>);

/// The rank of a folder `depth` levels below the nearest location or the
/// home folder, whose listing last changed at `time` in nanoseconds. A time
/// of 0 means it changed a moment ago.
pub fn rank(depth: usize, time: i64) -> Rank {
    (depth, Reverse(if time == 0 { i64::MAX } else { time }))
}

/// The share of the system's watches this app keeps to itself: half, so
/// that other programs always have the other half.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn share(limit: usize) -> usize {
    limit / 2
}

pub enum Change {
    /// Something at this path changed. The flag is set when a name appeared
    /// or moved, rather than a file's contents changing.
    At(PathBuf, bool),
    /// Something was mounted at this path or unmounted from it. Told before
    /// what the unmounting does to the folders that were there.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Mount(PathBuf),
    /// Reports were dropped, so anything may have changed.
    Lost,
}

// Held by a test that takes watches, so that tests which count the app's
// share of watches do not run alongside it.
#[cfg(all(test, unix))]
pub static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

// The most reports taken in one go, so a storm cannot hold up everything else.
const MOST: usize = 4096;

#[cfg(target_os = "linux")]
mod system {
    use super::{Change, MOST, Rank};
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        ffi::{CString, OsStr, c_char, c_int, c_ulong},
        fs::File,
        io::Read,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex, Weak,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    // Watches the whole app holds, across every watcher. The kernel counts
    // them per user, against fs.inotify.max_user_watches.
    static HELD: AtomicUsize = AtomicUsize::new(0);

    // Every watch the app holds by rank, with the watcher that holds it, so
    // that the one that matters least is let go first whichever watcher
    // asks. Each location on its own drive has its own watcher.
    static ORDER: Mutex<BTreeSet<(Rank, usize, c_int)>> = Mutex::new(BTreeSet::new());

    // The watches of each live watcher, by its number. Taken on its own,
    // never while a watcher's watches are locked.
    static OWNERS: Mutex<BTreeMap<usize, Weak<Mutex<Watches>>>> = Mutex::new(BTreeMap::new());

    // The number the next watcher is given.
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    // A share set by a test, which wins over the system's limit when not 0.
    #[cfg(test)]
    pub static TEST_SHARE: AtomicUsize = AtomicUsize::new(0);

    // How often the limit is read again, so that a raised limit is used
    // without a restart.
    const RECHECK: Duration = Duration::from_secs(20);

    /// The most watches the app takes: half the system's limit, or the
    /// number in `BIT_WATCHES` when that is set, for testing.
    fn allowed() -> usize {
        #[cfg(test)]
        if TEST_SHARE.load(Ordering::Relaxed) > 0 {
            return TEST_SHARE.load(Ordering::Relaxed);
        }
        static KNOWN: Mutex<Option<(Instant, usize)>> = Mutex::new(None);
        let mut known = KNOWN.lock().unwrap();
        if let Some((at, most)) = *known
            && at.elapsed() < RECHECK
        {
            return most;
        }
        let given = std::env::var("BIT_WATCHES")
            .ok()
            .and_then(|v| v.trim().parse().ok());
        let most = given.unwrap_or_else(|| {
            std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .map_or(usize::MAX, super::share)
        });
        *known = Some((Instant::now(), most));
        most
    }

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
        // watching one moved away. Shared with other watchers, which may
        // take a watch from here for a more important folder.
        paths: Arc<Mutex<Watches>>,
        // The mount table, which marks itself when something is mounted or
        // unmounted, and the mount points it listed last.
        mounts: Option<(File, HashSet<PathBuf>)>,
    }

    struct Watches {
        paths: HashMap<c_int, (Arc<Path>, Rank)>,
        watches: HashMap<Arc<Path>, c_int>,
        // This watcher's number, and the descriptor its watches belong to.
        id: usize,
        fd: c_int,
        // Set once the watcher is closing, after which nothing here may be
        // given up through the descriptor.
        closed: bool,
    }

    impl Watches {
        // Forget a watch the kernel no longer holds or is about to drop.
        fn forget(&mut self, watch: c_int) -> Option<Arc<Path>> {
            let (path, rank) = self.paths.remove(&watch)?;
            ORDER.lock().unwrap().remove(&(rank, self.id, watch));
            if self.watches.get(&path) == Some(&watch) {
                self.watches.remove(&path);
            }
            HELD.fetch_sub(1, Ordering::Relaxed);
            Some(path)
        }
    }

    // Give up the least important watch the app holds, in whichever watcher
    // holds it, if it matters less than `rank`. Returns whether one went.
    // The caller holds no watcher's watches locked.
    fn give_up(rank: Rank) -> bool {
        // Another thread may take the same watch first; then look again.
        for _ in 0..8 {
            let Some((worst, id, watch)) = ORDER.lock().unwrap().last().copied() else {
                return false;
            };
            if worst <= rank {
                return false;
            }
            let owner = OWNERS.lock().unwrap().get(&id).and_then(Weak::upgrade);
            let Some(owner) = owner else {
                continue;
            };
            let mut all = owner.lock().unwrap();
            if !all.closed && all.paths.get(&watch).map(|p| p.1) == Some(worst) {
                all.forget(watch);
                // A descriptor that watcher was given, still open while its
                // watches are not marked closed.
                unsafe { inotify_rm_watch(all.fd, watch) };
                return true;
            }
        }
        false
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

    // Pass on where something was mounted or unmounted since the last look.
    // Such a folder now lists another filesystem.
    fn compare(mounts: &mut Option<(File, HashSet<PathBuf>)>, each: &mut impl FnMut(Change)) {
        if let Some((table, before)) = mounts {
            let now = mounted(table);
            for point in now.symmetric_difference(before) {
                each(Change::Mount(point.clone()));
            }
            *before = now;
        }
    }

    impl Watcher {
        pub fn new() -> Option<Self> {
            // The call takes no pointers. A descriptor it returns is ours alone.
            let fd = unsafe { inotify_init1(QUIET) };
            if fd < 0 {
                return None;
            }
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let paths = Arc::new(Mutex::new(Watches {
                paths: HashMap::new(),
                watches: HashMap::new(),
                id,
                fd,
                closed: false,
            }));
            OWNERS.lock().unwrap().insert(id, Arc::downgrade(&paths));
            Some(Self {
                kernel: unsafe { File::from_raw_fd(fd) },
                paths,
                mounts: File::open("/proc/self/mountinfo").ok().map(|mut table| {
                    let points = mounted(&mut table);
                    (table, points)
                }),
            })
        }

        /// Watch one folder of rank `rank`. Safe to call from several
        /// threads at once. Once the app holds its share of watches, the
        /// folder takes the place of a less important one, held by this
        /// watcher or any other, or goes without.
        pub fn watch(&self, path: &Arc<Path>, rank: Rank) -> bool {
            let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            // Hold a place before asking, so that threads asking at once
            // cannot together go past the share.
            if HELD.fetch_add(1, Ordering::Relaxed) >= allowed() {
                // A folder already watched keeps its watch.
                if self.watching(path) || !give_up(rank) {
                    HELD.fetch_sub(1, Ordering::Relaxed);
                    return self.watching(path);
                }
            }
            // The path is NUL terminated and outlives the call.
            let watch = unsafe {
                inotify_add_watch(self.kernel.as_raw_fd(), name.as_ptr(), WATCHED | ONLY)
            };
            if watch < 0 {
                HELD.fetch_sub(1, Ordering::Relaxed);
                return false;
            }
            let mut all = self.paths.lock().unwrap();
            let id = all.id;
            let mut order = ORDER.lock().unwrap();
            // The same folder under a new name keeps its watch, and the
            // same folder asked again holds no second one.
            if let Some((was, old)) = all.paths.insert(watch, (path.clone(), rank)) {
                order.remove(&(old, id, watch));
                if all.watches.get(&was) == Some(&watch) {
                    all.watches.remove(&was);
                }
                HELD.fetch_sub(1, Ordering::Relaxed);
            }
            order.insert((rank, id, watch));
            drop(order);
            all.watches.insert(path.clone(), watch);
            true
        }

        /// Whether this folder has a watch.
        pub fn watching(&self, path: &Path) -> bool {
            self.paths.lock().unwrap().watches.contains_key(path)
        }

        /// Folders this watcher watches.
        pub fn count(&self) -> usize {
            self.paths.lock().unwrap().paths.len()
        }

        /// Stop watching a folder that has left the index.
        pub fn unwatch(&self, path: &Path) {
            let mut all = self.paths.lock().unwrap();
            if let Some(&watch) = all.watches.get(path) {
                all.forget(watch);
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
            // A mount sends no other report.
            if ready[1].returned != 0 {
                compare(&mut self.mounts, &mut each);
            }
            let mut all = self.paths.lock().unwrap();
            let mut buffer = [0_u8; 1 << 16];
            let mut seen = 0;
            // Reading ends with an error once the kernel has nothing queued.
            while seen < MOST
                && let Ok(len) = self.kernel.read(&mut buffer)
                && len > 0
            {
                let mut rest = &buffer[..len];
                let mut compared = false;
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
                    // It may have come after the wait above. The table shows
                    // it by now.
                    if mask & UNMOUNT != 0 && !compared {
                        compare(&mut self.mounts, &mut each);
                        compared = true;
                    }
                    if mask & OVERFLOW != 0 {
                        each(Change::Lost);
                    } else if mask & IGNORED != 0 {
                        // The kernel let a watch go that was not given up
                        // here: its folder was deleted or unmounted. Whatever
                        // stands at that path now needs reading and watching.
                        if let Some(was) = all.forget(watch) {
                            each(Change::At(was.to_path_buf(), true));
                        }
                    } else if let Some((folder, _)) = all.paths.get(&watch) {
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

    impl Drop for Watcher {
        // Closing the descriptor lets every watch go at once.
        // Its watches leave the app's order first, and are marked closed so
        // that no other watcher gives one up through a closed descriptor.
        fn drop(&mut self) {
            let mut all = self.paths.lock().unwrap();
            all.closed = true;
            let mut order = ORDER.lock().unwrap();
            for (&watch, &(_, rank)) in &all.paths {
                order.remove(&(rank, all.id, watch));
            }
            drop(order);
            HELD.fetch_sub(all.paths.len(), Ordering::Relaxed);
            all.paths.clear();
            all.watches.clear();
            let id = all.id;
            drop(all);
            OWNERS.lock().unwrap().remove(&id);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::{Change, MOST, Rank};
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

        /// Watch a folder and everything beneath it. One watch covers a
        /// whole location, so there is no share to keep and rank is unused.
        pub fn watch(&self, path: &Arc<Path>, _rank: Rank) -> bool {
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

#[cfg(test)]
mod tests {
    use super::{rank, share};

    #[test]
    fn shallow_and_recent_folders_rank_first() {
        // Less is more important.
        assert!(rank(0, 5) < rank(1, 9));
        assert!(rank(1, 9) < rank(1, 5));
        // A folder that changed a moment ago is the newest of all.
        assert!(rank(2, 0) < rank(2, i64::MAX - 1));
        assert!(rank(1, 1) < rank(2, 0));
    }

    #[test]
    fn half_the_limit_is_kept_for_other_programs() {
        assert_eq!(share(8192), 4096);
        assert_eq!(share(3000), 1500);
        assert_eq!(share(1), 0);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shared {
    use super::{Watcher, rank, system::TEST_SHARE};
    use std::{fs, path::Path, sync::Arc, sync::atomic::Ordering};

    // Two watchers, as for two locations on separate drives, keep to one
    // share between them, and a shallow folder in either one takes the
    // place of a deep folder in the other.
    #[test]
    fn the_least_important_watch_goes_whichever_watcher_holds_it() {
        let _alone = super::ALONE.lock();
        TEST_SHARE.store(4, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("bit-share-{}", std::process::id()));
        let folder = |name: &str| -> Arc<Path> {
            let path = tmp.join(name);
            fs::create_dir_all(&path).unwrap();
            Arc::from(path.as_path())
        };
        let deep: Vec<_> = (0..4).map(|i| folder(&format!("a/x/y/{i}"))).collect();
        let (top, near, deeper) = (folder("b"), folder("b/c"), folder("b/c/d/e/f/g"));

        let first = Watcher::new().unwrap();
        let second = Watcher::new().unwrap();
        for path in &deep {
            assert!(first.watch(path, rank(3, 1)));
        }
        assert!(second.watch(&top, rank(0, 1)));
        assert!(second.watch(&near, rank(1, 1)));
        assert!(!second.watch(&deeper, rank(5, 1)));
        assert_eq!((first.count(), second.count()), (2, 2));
        // A folder already watched keeps its watch when asked again.
        assert!(second.watch(&top, rank(0, 1)));
        assert_eq!(second.count(), 2);

        // Once a watcher closes, its place is free for the other.
        drop(second);
        assert!(first.watch(&deeper, rank(5, 1)));
        assert_eq!(first.count(), 3);
        drop(first);
        TEST_SHARE.store(0, Ordering::Relaxed);
        let _ = fs::remove_dir_all(&tmp);
    }
}
