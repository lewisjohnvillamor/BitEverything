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
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
pub fn share(limit: usize) -> usize {
    limit / 2
}

pub enum Change {
    /// Something at this path changed. The flag is set when a name appeared
    /// or moved, rather than a file's contents changing.
    At(PathBuf, bool),
    /// Something was mounted at this path or unmounted from it. Told before
    /// what the unmounting does to the folders that were there.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    Mount(PathBuf),
    /// Reports were dropped, so anything may have changed.
    Lost,
}

// Held by a test that takes watches, so that tests which count the app's
// share of watches do not run alongside it.
#[cfg(all(test, unix))]
pub static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

// The most reports taken in one go, so a storm cannot hold up everything else.
#[cfg(any(target_os = "linux", target_os = "android"))]
const MOST: usize = 4096;

#[cfg(any(target_os = "linux", target_os = "android"))]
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
        // Every mount point it has listed so far.
        points: HashSet<PathBuf>,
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
            let mounts = File::open("/proc/self/mountinfo").ok().map(|mut table| {
                let points = mounted(&mut table);
                (table, points)
            });
            Some(Self {
                kernel: unsafe { File::from_raw_fd(fd) },
                paths,
                points: mounts.iter().flat_map(|m| m.1.clone()).collect(),
                mounts,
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
                (self.points).extend(self.mounts.iter().flat_map(|m| m.1.clone()));
            }
            let mut told = HashSet::new();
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
                        (self.points).extend(self.mounts.iter().flat_map(|m| m.1.clone()));
                        compared = true;
                    }
                    // Every folder that was watched there says so, and the
                    // table shows nothing where the same is mounted again by
                    // now. One word about the whole of it is enough.
                    if mask & UNMOUNT != 0
                        && let Some((folder, _)) = all.paths.get(&watch)
                        && let Some(point) = (folder.ancestors())
                            .find(|at| at.parent().is_some() && self.points.contains(*at))
                    {
                        if told.insert(point.to_owned()) {
                            each(Change::Mount(point.to_owned()));
                        }
                        all.forget(watch);
                        continue;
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

// What a watcher outside Linux has heard and nobody has taken yet. Each path
// is kept once, however often it changes, so one busy file cannot fill it.
#[cfg(any(test, not(any(target_os = "linux", target_os = "android"))))]
mod told {
    use super::Change;
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Condvar, Mutex},
        time::Duration,
    };

    // As many as Linux queues by default.
    pub const ROOM: usize = 1 << 14;

    #[derive(Default)]
    pub struct Told {
        // Paths, each with whether a name appeared or moved there, and
        // whether anything was lost.
        heard: Mutex<(HashMap<PathBuf, bool>, bool)>,
        any: Condvar,
    }

    impl Told {
        pub fn tell(&self, paths: impl Iterator<Item = (PathBuf, bool)>) {
            let mut heard = self.heard.lock().unwrap();
            for (path, named) in paths {
                if heard.0.len() < ROOM || heard.0.contains_key(&path) {
                    *heard.0.entry(path).or_default() |= named;
                } else {
                    heard.1 = true;
                }
            }
            drop(heard);
            self.any.notify_one();
        }

        pub fn lose(&self) {
            self.heard.lock().unwrap().1 = true;
            self.any.notify_one();
        }

        #[cfg(test)]
        pub fn heard_len(&self) -> (usize, bool) {
            let heard = self.heard.lock().unwrap();
            (heard.0.len(), heard.1)
        }

        /// Wait up to `timeout` for anything and pass on all there is.
        pub fn take(&self, timeout: Duration, mut each: impl FnMut(Change)) {
            let heard = self.heard.lock().unwrap();
            let none = |h: &mut (HashMap<_, _>, bool)| h.0.is_empty() && !h.1;
            let mut heard = self.any.wait_timeout_while(heard, timeout, none).unwrap().0;
            let (paths, lost) = std::mem::take(&mut *heard);
            drop(heard);
            for (path, named) in paths {
                each(Change::At(path, named));
            }
            if lost {
                each(Change::Lost);
            }
        }
    }
}

// The library other systems use here cannot tell when Windows had more to
// say than fits: it is handed an empty answer and passes nothing on. So
// Windows is asked directly, and an empty answer is taken for what it is.
#[cfg(any(test, windows))]
mod records {
    /// The records of one answer from `ReadDirectoryChangesW`: what happened
    /// and the name it happened to. Malformed input ends them early.
    pub fn decode(mut rest: &[u8]) -> impl Iterator<Item = (u32, Vec<u16>)> + '_ {
        std::iter::from_fn(move || {
            let (head, tail) = rest.split_first_chunk::<12>()?;
            let field = |i: usize| u32::from_ne_bytes(*head[i..].first_chunk().unwrap());
            let (next, action, len) = (field(0) as usize, field(4), field(8) as usize);
            let name = tail.get(..len)?.chunks_exact(2);
            let name = name.map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
            rest = match next {
                0 => &[],
                _ => rest.get(next..).unwrap_or(&[]),
            };
            Some((action, name))
        })
    }
}

#[cfg(windows)]
mod system {
    use super::{Change, Rank, records, told::Told};
    use crate::{pace::retry, system::open};
    use std::{
        collections::HashMap,
        ffi::OsString,
        io,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        path::{Path, PathBuf},
        sync::{Arc, Mutex, mpsc},
        thread::JoinHandle,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_NOTIFY_ENUM_DIR, HANDLE, WAIT_OBJECT_0},
        Storage::FileSystem::*,
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::{
                CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    };

    // The most a network drive takes.
    const ROOM: usize = 1 << 16;
    // Names, and what a listing holds of each: size, date and hidden or not.
    const FILTER: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    struct Event(OwnedHandle);

    impl Event {
        fn new() -> io::Result<Self> {
            // Without a name or attributes. Stays set until it is reset. The
            // handle returned is ours alone.
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(unsafe { OwnedHandle::from_raw_handle(event.cast()) }))
        }
        fn handle(&self) -> HANDLE {
            self.0.as_raw_handle() as HANDLE
        }
        fn set(&self) {
            unsafe { SetEvent(self.handle()) };
        }
        // Whether it was set within `timeout`.
        fn wait(&self, timeout: Duration) -> bool {
            let timeout = timeout.as_millis() as u32;
            WAIT_OBJECT_0 == unsafe { WaitForSingleObject(self.handle(), timeout) }
        }
    }

    // One location being watched, by a thread of its own.
    struct Watch {
        stop: Arc<Event>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for Watch {
        // Gone at once as a rule, and the folder is let go of with it. One
        // that hangs on a server that is away is left to end by itself.
        fn drop(&mut self) {
            self.stop.set();
            let gone = || self.thread.as_ref().is_none_or(JoinHandle::is_finished);
            for _ in 0..200 {
                if gone() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    pub struct Watcher {
        told: Arc<Told>,
        watches: Mutex<HashMap<PathBuf, Watch>>,
    }

    // Pass on what changes beneath `path` until told to stop. `armed` is
    // called once nothing can be missed any more. Returns whether that was so
    // when something other than being stopped ended it, as an error or the
    // end of the folder does.
    fn listen(path: &Path, told: &Told, stop: &Event, mut armed: impl FnMut()) -> Option<bool> {
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED;
        let (Ok(folder), Ok(ready)) = (open(path, FILE_LIST_DIRECTORY, flags), Event::new()) else {
            return Some(false);
        };
        let handle = folder.as_raw_handle() as HANDLE;
        // Records are aligned to 4 bytes.
        let mut buffer = vec![0_u32; ROOM / 4];
        let mut over = OVERLAPPED {
            hEvent: ready.handle(),
            ..Default::default()
        };
        let full =
            || io::Error::last_os_error().raw_os_error() == Some(ERROR_NOTIFY_ENUM_DIR as i32);
        // Not again and again without a pause, as a server that always answers
        // so would have it. Returns whether to stop.
        let lost = || {
            told.lose();
            stop.wait(Duration::from_millis(100))
        };
        let mut first = true;
        loop {
            // The buffer and the structure stay where they are, and nothing
            // leaves this loop while Windows may still write to them.
            let ok = unsafe {
                ReadDirectoryChangesW(
                    handle,
                    buffer.as_mut_ptr().cast(),
                    ROOM as u32,
                    1,
                    FILTER,
                    std::ptr::null_mut(),
                    &mut over,
                    None,
                )
            };
            if ok == 0 && !full() {
                return Some(!first);
            }
            if std::mem::take(&mut first) {
                armed();
            }
            if ok == 0 {
                if lost() {
                    return None;
                }
                continue;
            }
            let events = [stop.handle(), ready.handle()];
            let which = unsafe { WaitForMultipleObjects(2, events.as_ptr(), 0, INFINITE) };
            let mut got = 0;
            if which != WAIT_OBJECT_0 + 1 {
                // Take the request back, and wait until it is.
                unsafe {
                    CancelIoEx(handle, &over);
                    GetOverlappedResult(handle, &over, &mut got, 1);
                }
                return (which != WAIT_OBJECT_0).then_some(true);
            }
            if unsafe { GetOverlappedResult(handle, &over, &mut got, 0) } == 0 {
                if !full() {
                    return Some(true);
                }
                got = 0;
            }
            // More happened than fits, and none of it is told.
            if got == 0 {
                if lost() {
                    return None;
                }
                continue;
            }
            // Initialised plain data of the stated size, which Windows is
            // done writing.
            let bytes = unsafe {
                std::slice::from_raw_parts(buffer.as_ptr().cast(), ROOM.min(got as usize))
            };
            told.tell(records::decode(bytes).map(|(action, name)| {
                let named = matches!(
                    action,
                    FILE_ACTION_ADDED | FILE_ACTION_RENAMED_OLD_NAME | FILE_ACTION_RENAMED_NEW_NAME
                );
                (path.join(OsString::from_wide(&name)), named)
            }));
        }
    }

    // Watch `path` until told to stop. Says once whether that worked at all.
    // What ends it later, as a drive that drops out for a moment does, is
    // tried again, and whatever changed meanwhile is lost and said to be.
    fn follow(path: &Path, told: &Told, stop: &Event, answer: mpsc::Sender<bool>) {
        let (mut answer, mut pause) = (Some(answer), Duration::ZERO);
        loop {
            let mut since = None;
            let worked = listen(path, told, stop, || {
                since = Some(Instant::now());
                match answer.take() {
                    Some(answer) => _ = answer.send(true),
                    None => told.lose(),
                }
            });
            let Some(worked) = worked else {
                return;
            };
            if let Some(answer) = answer.take() {
                let _ = answer.send(false);
                return;
            }
            if worked {
                told.lose();
            }
            pause = retry(pause, since.map_or(Duration::ZERO, |at| at.elapsed()));
            if stop.wait(pause) {
                return;
            }
        }
    }

    impl Watcher {
        pub fn new() -> Option<Self> {
            Some(Self {
                told: Arc::default(),
                watches: Mutex::default(),
            })
        }

        /// Watch a folder and everything beneath it. One watch covers a
        /// whole location, so there is no share to keep and rank is unused.
        /// What was watched at that path may since be another folder, so a
        /// new watch takes the place of the one before.
        pub fn watch(&self, path: &Arc<Path>, _rank: Rank) -> bool {
            let Ok(stop) = Event::new().map(Arc::new) else {
                return false;
            };
            let (tx, rx) = mpsc::channel();
            let (at, told, quit) = (path.clone(), self.told.clone(), stop.clone());
            // Windows drops a request with the thread that made it, so the
            // thread that waits makes them all.
            let thread = std::thread::Builder::new()
                .name("watch".into())
                .spawn(move || follow(&at, &told, &quit, tx));
            let watch = Watch {
                stop,
                thread: thread.ok(),
            };
            let works = rx.recv().unwrap_or(false);
            if works {
                // The one before ends only now, so that nothing falls between.
                let before = self
                    .watches
                    .lock()
                    .unwrap()
                    .insert(path.to_path_buf(), watch);
                drop(before);
            }
            works
        }

        pub fn unwatch(&self, path: &Path) {
            let watch = self.watches.lock().unwrap().remove(path);
            drop(watch);
        }

        /// Wait up to `timeout` for reports and pass on those that came.
        pub fn changes(&mut self, timeout: Duration, each: impl FnMut(Change)) {
            self.told.take(timeout, each);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
mod system {
    use super::{Change, Rank, told::Told};
    use notify::{
        Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _, event::ModifyKind,
    };
    use std::{
        path::Path,
        sync::{Arc, Mutex},
        time::Duration,
    };

    pub struct Watcher {
        inner: Mutex<RecommendedWatcher>,
        told: Arc<Told>,
    }

    impl Watcher {
        pub fn new() -> Option<Self> {
            let told = Arc::<Told>::default();
            let tell = told.clone();
            let inner =
                notify::recommended_watcher(move |event: notify::Result<Event>| match event {
                    Ok(e) if !e.need_rescan() => {
                        if matches!(e.kind, EventKind::Access(_)) {
                            return;
                        }
                        let named = matches!(
                            e.kind,
                            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
                        );
                        tell.tell(e.paths.into_iter().map(|path| (path, named)));
                    }
                    _ => tell.lose(),
                });
            Some(Self {
                inner: Mutex::new(inner.ok()?),
                told,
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
        pub fn changes(&mut self, timeout: Duration, each: impl FnMut(Change)) {
            self.told.take(timeout, each);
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
    use super::{Change, rank, records::decode, share, told};
    use std::{path::PathBuf, time::Duration};

    #[test]
    fn a_path_waits_once_and_what_does_not_fit_is_said_to_be_lost() {
        let told = told::Told::default();
        let take = || {
            let (mut paths, mut lost) = (vec![], 0);
            told.take(Duration::ZERO, |change| match change {
                Change::At(path, named) => paths.push((path, named)),
                _ => lost += 1,
            });
            (paths, lost)
        };
        for named in [false, true, false] {
            told.tell([(PathBuf::from("a"), named)].into_iter());
        }
        assert_eq!(take(), (vec![(PathBuf::from("a"), true)], 0));
        let many = |n: usize| (0..n).map(|i| (PathBuf::from(i.to_string()), false));
        told.tell(many(told::ROOM));
        told.tell(many(5));
        assert_eq!(told.heard_len(), (told::ROOM, false));
        told.tell(many(told::ROOM + 1));
        let (paths, lost) = take();
        assert_eq!((paths.len(), lost), (told::ROOM, 1));
        told.lose();
        assert_eq!(take(), (vec![], 1));
        assert_eq!(take(), (vec![], 0));
    }

    #[test]
    fn windows_records_are_read_as_far_as_they_go() {
        let record = |next: u32, action: u32, name: &str| {
            let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_ne_bytes).collect();
            let mut all = [next, action, name.len() as u32]
                .map(u32::to_ne_bytes)
                .concat();
            all.extend(name);
            all.resize(all.len().max(next as usize), 0);
            all
        };
        let names = |bytes: &[u8]| -> Vec<(u32, String)> {
            decode(bytes)
                .map(|(action, name)| (action, String::from_utf16(&name).unwrap()))
                .collect()
        };
        let two = [record(20, 1, "abc"), record(0, 2, "d\\é")].concat();
        let both = [(1, "abc".to_owned()), (2, "d\\é".to_owned())];
        assert_eq!(names(&two), both);
        // Cut short, or leading out of the answer.
        assert_eq!(names(&two[..34]), both[..1]);
        assert_eq!(names(&record(4000, 3, "e")[..14]).len(), 1);
        assert!(names(&[]).is_empty());
    }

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

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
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
