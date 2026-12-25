//! Lets go of a drive someone ejects. Windows refuses to remove a drive while
//! a program has anything on it open, be it only a folder it watches. It asks
//! first, and then everything here that has something open on the drive closes
//! it, and nothing is opened there until it is known how that went. To the
//! index the drive is away meanwhile. See "Drives that come and go" in
//! docs/startup.md.
//!
//! Only Windows asks. Elsewhere no drive is ever known here, and asking costs
//! one look at a number.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Instant,
};

#[cfg(any(windows, test))]
use std::time::Duration;

// How long whoever ejects a drive is kept waiting for what is open there.
#[cfg(any(windows, test))]
const PATIENCE: Duration = Duration::from_secs(3);
// How long a drive is left alone when nothing says how it went.
#[cfg(any(windows, test))]
const LONGEST: Duration = Duration::from_secs(30);
// And after a lock was refused, as whoever wants one tries a few times.
#[cfg(any(windows, test))]
const AGAIN: Duration = Duration::from_secs(5);

/// What the system says of a drive.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum News {
    /// It is about to be removed, if nobody has anything open there.
    Removal,
    /// It stays after all.
    Refused,
    Gone,
    /// A program wants it to itself, as one that ejects or formats it does.
    Lock,
    LockRefused,
    Unlocked,
}

/// A drive with a location on it.
#[derive(Debug, Default)]
struct Drive {
    // The folder it is mounted at, such as `E:\`.
    top: PathBuf,
    leaving: AtomicBool,
    // It was at some time since the index last took it up.
    asked: AtomicBool,
    gone: AtomicBool,
    // How many hold a pass.
    passes: AtomicUsize,
    // Until when it is left alone for a removal and for a lock.
    until: Mutex<[Option<Instant>; 2]>,
    // Rung when the last pass is given back.
    bell: Condvar,
}

static DRIVES: RwLock<Vec<Arc<Drive>>> = RwLock::new(vec![]);
// How many there are, to tell without a lock that there are none.
static KNOWN: AtomicUsize = AtomicUsize::new(0);

/// Kept while something on a drive is open, which an eject waits for.
#[derive(Debug, Default)]
pub struct Pass(Option<Arc<Drive>>);

impl Pass {
    /// Whether to stop and give it back.
    pub fn leaving(&self) -> bool {
        self.0.as_ref().is_some_and(|drive| drive.leaving())
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        if let Some(drive) = &self.0
            && drive.passes.fetch_sub(1, SeqCst) == 1
            && drive.leaving.load(SeqCst)
        {
            // Not between the look at the count and the wait that follows.
            drop(drive.until());
            drive.bell.notify_all();
        }
    }
}

/// Asked for before anything at `path` is opened. None while its drive is
/// being ejected.
pub fn pass(path: &Path) -> Option<Pass> {
    match find(path) {
        Some(drive) => drive.pass(),
        None => Some(Pass::default()),
    }
}

/// Whether the drive `path` is on is being ejected.
pub fn leaving(path: &Path) -> bool {
    find(path).is_some_and(|drive| drive.leaving())
}

fn find(path: &Path) -> Option<Arc<Drive>> {
    if KNOWN.load(SeqCst) == 0 {
        return None;
    }
    let drives = DRIVES.read().unwrap_or_else(PoisonError::into_inner);
    let here = |d: &&Arc<Drive>| !d.gone.load(SeqCst) && within(&d.top, path);
    // One mounted in a folder of another is the one the path is on.
    let best = drives.iter().filter(here);
    best.max_by_key(|d| (d.top.as_os_str().len(), d.leaving.load(SeqCst)))
        .cloned()
}

// Whether `path` is on the drive mounted at `top`, also where it is spelled
// `\\?\E:\`.
fn within(top: &Path, path: &Path) -> bool {
    use std::path::{Component, Prefix::*};
    let letter = |p: &Path| match p.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Disk(letter) | VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
            _ => None,
        },
        _ => None,
    };
    match letter(top) {
        Some(drive) if top.parent().is_none() => letter(path) == Some(drive),
        _ => path.starts_with(top),
    }
}

impl Drive {
    fn until(&self) -> MutexGuard<'_, [Option<Instant>; 2]> {
        self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pass(self: &Arc<Self>) -> Option<Pass> {
        // Counted first, so that an eject beginning now sees it or is seen.
        self.passes.fetch_add(1, SeqCst);
        let pass = Pass(Some(self.clone()));
        (!self.leaving()).then_some(pass)
    }

    fn leaving(&self) -> bool {
        if !self.leaving.load(SeqCst) {
            return false;
        }
        let mut until = self.until();
        let now = Instant::now();
        for at in until.iter_mut() {
            *at = at.filter(|at| *at > now);
        }
        let still = until.iter().any(Option::is_some);
        self.leaving.store(still, SeqCst);
        still
    }

    // Take in what the system says. Before a removal or a lock this returns
    // once nothing of ours is open there, or after PATIENCE.
    #[cfg(any(windows, test))]
    fn tell(&self, news: News) {
        let mut until = self.until();
        let after = |wait| Some(Instant::now() + wait);
        match news {
            News::Removal => until[0] = after(LONGEST),
            News::Refused => until[0] = None,
            News::Lock => until[1] = after(LONGEST),
            News::LockRefused => until[1] = after(AGAIN),
            News::Unlocked => until[1] = None,
            News::Gone => self.gone.store(true, SeqCst),
        }
        let leaving = until.iter().any(Option::is_some);
        // First, so that whoever finds it leaving finds this as well.
        self.asked.fetch_or(leaving, SeqCst);
        self.leaving.store(leaving, SeqCst);
        if matches!(news, News::Removal | News::Lock) {
            #[cfg(windows)]
            system::step_off(&self.top);
            let busy = |_: &mut _| self.passes.load(SeqCst) > 0;
            let _ = self.bell.wait_timeout_while(until, PATIENCE, busy);
        }
    }
}

/// What the index has of a drive: word of it being ejected, for as long as
/// this lives, and a pass of its own while it keeps anything open there.
pub(crate) struct Hold {
    drive: Arc<Drive>,
    pass: Option<Pass>,
    #[cfg(windows)]
    line: Option<system::Line>,
}

impl Hold {
    /// None where the system tells nothing, as of a network drive, and for
    /// the drive the system itself is on.
    pub fn on(location: &Path) -> Option<Self> {
        #[cfg(test)]
        if location.to_string_lossy().contains(MADE) {
            return Some(Self::of(location.to_owned()));
        }
        #[cfg(windows)]
        {
            let (name, _) = crate::system::volume(location)?;
            if system::home() == Some(&name) {
                return None;
            }
            let mut hold = Self::of(crate::system::top(location)?);
            hold.line = Some(system::listen(&name, &hold.drive)?);
            Some(hold)
        }
        #[cfg(not(windows))]
        {
            let _ = location;
            None
        }
    }

    #[cfg(any(windows, test))]
    fn of(top: PathBuf) -> Self {
        let drive = Arc::new(Drive {
            top,
            ..Drive::default()
        });
        let mut all = DRIVES.write().unwrap_or_else(PoisonError::into_inner);
        all.push(drive.clone());
        KNOWN.store(all.len(), SeqCst);
        drop(all);
        Self {
            pass: drive.pass(),
            drive,
            #[cfg(windows)]
            line: None,
        }
    }

    pub fn leaving(&self) -> bool {
        self.drive.leaving()
    }
    /// Whether it was being ejected at any time since it was opened. Folders
    /// were passed over then, even if it stays after all.
    pub fn asked(&self) -> bool {
        self.drive.asked.load(SeqCst)
    }
    /// It was removed. Another one may come in its place.
    pub fn gone(&self) -> bool {
        self.drive.gone.load(SeqCst)
    }
    /// Whether the index may have anything open there.
    pub fn open(&self) -> bool {
        self.pass.is_some()
    }
    /// Nothing is open there any more.
    pub fn close(&mut self) {
        self.pass = None;
    }
    pub fn reopen(&mut self) {
        // An eject that begins from here on is seen to by the next look.
        self.drive.asked.store(false, SeqCst);
        self.pass = self.drive.pass();
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.close();
        let mut all = DRIVES.write().unwrap_or_else(PoisonError::into_inner);
        all.retain(|d| !Arc::ptr_eq(d, &self.drive));
        KNOWN.store(all.len(), SeqCst);
        drop(all);
        // Before the drive goes, which the system has a pointer to.
        #[cfg(windows)]
        drop(self.line.take());
    }
}

#[cfg(windows)]
mod system {
    use super::{Drive, News, within};
    use crate::system::open;
    use std::{
        ffi::c_void,
        os::windows::io::AsRawHandle,
        path::Path,
        sync::{Arc, OnceLock},
    };
    use windows_sys::{
        Win32::{
            Devices::DeviceAndDriverInstallation::*,
            Foundation::ERROR_SUCCESS,
            Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES},
            UI::WindowsAndMessaging::*,
        },
        core::GUID,
    };

    /// The volume Windows is on, which nobody ejects.
    pub fn home() -> Option<&'static String> {
        static HOME: OnceLock<Option<String>> = OnceLock::new();
        let find = || Some(crate::system::volume(Path::new(&windows()?))?.0);
        HOME.get_or_init(find).as_ref()
    }

    fn windows() -> Option<std::ffi::OsString> {
        std::env::var_os("SystemRoot")
    }

    /// A program's working folder is one it has open, and a file dialog may
    /// have left it on the drive.
    pub fn step_off(top: &Path) {
        if std::env::current_dir().is_ok_and(|at| within(top, &at))
            && let Some(away) = windows()
        {
            let _ = std::env::set_current_dir(away);
        }
    }

    /// What Windows tells a drive over, until dropped.
    pub struct Line(HCMNOTIFICATION);

    impl Drop for Line {
        // Waits for a call under way, so this is never done in one.
        fn drop(&mut self) {
            unsafe { CM_Unregister_Notification(self.0) };
        }
    }

    /// Have `drive` told of what becomes of the volume of this name. It has to
    /// outlive what is returned.
    pub fn listen(name: &str, drive: &Arc<Drive>) -> Option<Line> {
        // Only to say which one is meant. It is closed again below, and Windows
        // goes on telling.
        let top = open(
            Path::new(name),
            FILE_READ_ATTRIBUTES,
            FILE_FLAG_BACKUP_SEMANTICS,
        );
        let top = top.ok()?;
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
            u: CM_NOTIFY_FILTER_0 {
                DeviceHandle: CM_NOTIFY_FILTER_0_1 {
                    hTarget: top.as_raw_handle().cast(),
                },
            },
            ..Default::default()
        };
        let mut line = std::ptr::null_mut();
        // The filter is read during the call, and the drive stays where it is
        // until the line is closed.
        let status = unsafe {
            CM_Register_Notification(&filter, Arc::as_ptr(drive).cast(), Some(told), &mut line)
        };
        crate::index::trace(|| format!("{name}: told of an eject {}", status == CR_SUCCESS));
        (status == CR_SUCCESS).then_some(Line(line))
    }

    // On a thread of the system's, which holds up the eject until it returns.
    unsafe extern "system" fn told(
        _: HCMNOTIFICATION,
        drive: *const c_void,
        action: CM_NOTIFY_ACTION,
        event: *const CM_NOTIFY_EVENT_DATA,
        _: u32,
    ) -> u32 {
        let news = match action {
            CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => Some(News::Removal),
            CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => Some(News::Refused),
            CM_NOTIFY_ACTION_DEVICEREMOVEPENDING => Some(News::Removal),
            CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => Some(News::Gone),
            // Such an event says in itself which one it is.
            CM_NOTIFY_ACTION_DEVICECUSTOMEVENT => {
                lock(unsafe { &(*event).u.DeviceHandle.EventGuid })
            }
            _ => None,
        };
        if let Some(news) = news {
            // Registered with a drive that outlives the registration.
            let drive = unsafe { &*drive.cast::<Drive>() };
            crate::index::trace(|| format!("{}: {news:?}", drive.top.display()));
            drive.tell(news);
        }
        // Whatever is still open here speaks for itself.
        ERROR_SUCCESS
    }

    fn lock(event: &GUID) -> Option<News> {
        let is = |g: GUID| {
            (event.data1, event.data2, event.data3, event.data4)
                == (g.data1, g.data2, g.data3, g.data4)
        };
        match () {
            _ if is(GUID_IO_VOLUME_LOCK) => Some(News::Lock),
            _ if is(GUID_IO_VOLUME_LOCK_FAILED) => Some(News::LockRefused),
            _ if is(GUID_IO_VOLUME_UNLOCK) || is(GUID_IO_VOLUME_MOUNT) => Some(News::Unlocked),
            _ => None,
        }
    }
}

// Beneath a name like this each location is a drive a test ejects.
#[cfg(test)]
pub(crate) const MADE: &str = "bit-eject-";

/// Tell the drive at `top` as the system would. Returns how long that took.
#[cfg(test)]
pub(crate) fn tell(top: &Path, news: News) -> Duration {
    let began = Instant::now();
    find(top).expect("the drive is known").tell(news);
    began.elapsed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(name: &str) -> (PathBuf, Hold) {
        let top = PathBuf::from(format!("/{MADE}{name}"));
        let hold = Hold::on(&top).unwrap();
        (top, hold)
    }

    #[test]
    fn an_eject_waits_for_what_is_open_and_lets_nothing_new_in() {
        let (top, mut hold) = drive("waits");
        let file = top.join("a.txt");
        let reading = pass(&file).unwrap();
        std::thread::scope(|threads| {
            let eject = threads.spawn(|| tell(&top, News::Removal));
            while !reading.leaving() {
                std::thread::yield_now();
            }
            assert!(pass(&file).is_none() && leaving(&file));
            assert!(pass(Path::new("/elsewhere/a.txt")).is_some());
            hold.close();
            std::thread::sleep(Duration::from_millis(50));
            assert!(!eject.is_finished(), "a file is still open");
            drop(reading);
            assert!(eject.join().unwrap() < PATIENCE);
        });
        tell(&top, News::Refused);
        assert!(pass(&file).is_some());
        // Also when that is all the index gets to see.
        assert!(hold.asked() && !hold.leaving());
        hold.reopen();
        assert!(hold.open() && !hold.asked());
    }

    #[test]
    fn an_eject_is_not_held_up_for_long() {
        let (top, _hold) = drive("stuck");
        let took = tell(&top, News::Removal);
        assert!(took >= PATIENCE && took < PATIENCE * 2, "{took:?}");
    }

    #[test]
    fn a_drive_nothing_more_is_heard_of_is_used_again() {
        let (top, mut hold) = drive("silent");
        hold.close();
        tell(&top, News::Removal);
        assert!(hold.leaving());
        let until = hold.drive.until()[0].unwrap();
        assert!(until > Instant::now() + LONGEST / 2);
        hold.drive.until()[0] = Some(Instant::now());
        assert!(!hold.leaving());
    }

    #[test]
    fn the_end_of_a_lock_does_not_end_a_removal() {
        let (top, mut hold) = drive("lock");
        hold.close();
        for news in [News::Lock, News::Removal, News::Unlocked] {
            tell(&top, news);
            assert!(hold.leaving(), "after {news:?}");
        }
        tell(&top, News::Refused);
        assert!(!hold.leaving());
        // Whoever was refused a lock tries again.
        tell(&top, News::Lock);
        tell(&top, News::LockRefused);
        assert!(hold.leaving());
        let until = hold.drive.until()[1].unwrap();
        assert!(until <= Instant::now() + AGAIN);
        hold.drive.until()[1] = Some(Instant::now());
        assert!(!hold.leaving());
    }

    #[test]
    fn a_drive_that_is_gone_makes_way_for_the_next() {
        let (top, mut hold) = drive("gone");
        hold.close();
        tell(&top, News::Removal);
        tell(&top, News::Gone);
        assert!(hold.gone() && !leaving(&top));
        drop(hold);
        assert!(find(&top).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_is_known_by_its_letter_however_it_is_spelled() {
        let on = |top: &str, path: &str| within(Path::new(top), Path::new(path));
        assert!(on(r"E:\", r"E:\a") && on(r"E:\", r"e:\a") && on(r"E:\", r"\\?\E:\a"));
        assert!(!on(r"E:\", r"F:\a") && !on(r"E:\", r"\\server\share\a"));
        assert!(on(r"C:\mnt\usb\", r"C:\mnt\usb\a") && !on(r"C:\mnt\usb\", r"C:\mnt\a"));
    }
}
