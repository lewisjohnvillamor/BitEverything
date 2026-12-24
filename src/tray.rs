//! Windows shell integration lives on winit's window thread. No polling,
//! secondary message loop, elevated service or background process.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::SYNCHRONIZE,
        System::Threading::{CreateMutexExW, WaitForSingleObject},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static RESTART: AtomicU32 = AtomicU32::new(0);
/// Whether closing the window keeps the app running, as Settings has it.
static KEEP: AtomicBool = AtomicBool::new(true);
static QUIET: AtomicBool = AtomicBool::new(false);
/// Until the first close to the tray, the file that remembers the notice.
static NOTICE: Mutex<Option<PathBuf>> = Mutex::new(None);
/// What to save when Windows ends the app itself.
static LAST: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);
const CALLBACK: u32 = WM_APP + 238;
/// Put away once the first frame is on screen.
const AWAY: u32 = WM_APP + 239;
const PROPERTY: *const u16 = w!("BitEverything.Window.1");
/// What the property holds. Up to 1.1.0 it was 1. From 2 on the window saves
/// and quits at WM_ENDSESSION, by which packaging/windows.iss asks it to leave.
const OBEYS: usize = 2;

/// Held by the one copy of a session, from before it has a window until it is
/// gone. The one from the Store and the one from Setup share it.
const MUTEX: *const u16 = w!("Local\\BitEverything.Window.1");
/// For how long a copy may have neither a window nor an end.
const PATIENCE: Duration = Duration::from_secs(10);

/// Whether this start is to open the app. If there is a copy already its
/// window comes up instead.
pub fn claim() -> bool {
    // Never closed, so Windows lets go of it when this program ends, also
    // when it crashes. No more is asked for than to wait, which a copy run as
    // administrator allows as well.
    let mutex = unsafe { CreateMutexExW(null(), MUTEX, 0, SYNCHRONIZE) };
    if mutex.is_null() {
        return !activate_existing();
    }
    wait(mutex, PATIENCE, activate_existing)
}

/// Wait for the copy that has the mutex to show its window, for which
/// `opened` looks, or to end. One that does neither is not waited for longer
/// than `most`.
fn wait(mutex: HANDLE, most: Duration, opened: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    while !opened() {
        // Taken here, left behind by a copy that ended, or not to be had.
        let busy = unsafe { WaitForSingleObject(mutex, 50) } == WAIT_TIMEOUT;
        if !busy || began.elapsed() >= most {
            return true;
        }
    }
    false
}

fn activate_existing() -> bool {
    unsafe extern "system" fn find(hwnd: HWND, found: LPARAM) -> i32 {
        unsafe {
            if !GetPropW(hwnd, PROPERTY).is_null() {
                *(found as *mut HWND) = hwnd;
                return 0;
            }
        }
        1
    }
    let mut window: HWND = null_mut();
    // EnumWindows calls find synchronously, before the stack slot expires.
    unsafe {
        EnumWindows(Some(find), &mut window as *mut _ as LPARAM);
        if !window.is_null() {
            // Two starts at sign-in, as from Setup's entry and the Store's,
            // leave the window in the tray.
            begin();
            if !quiet() {
                restore(window);
                // Also as a click on the icon, for a copy started at sign-in
                // that has yet to put its window away.
                PostMessageW(window, CALLBACK, 1, WM_LBUTTONUP as LPARAM);
            }
            return true;
        }
    }
    false
}

pub fn install(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    let hwnd = win.hwnd.get() as HWND;
    // The raw handle is valid on the UI thread for this call.
    unsafe {
        attach(hwnd);
    }
    remember(crate::preferences::tray_notice());
}

fn remember(file: Option<PathBuf>) {
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = file;
}

/// Find out whether this start is to stay in the tray: one at sign-in, by the
/// startup entry or by the starter in the Store package.
pub fn begin() {
    let quiet = std::env::args_os().any(|a| a == "--tray");
    QUIET.store(quiet, Ordering::Relaxed);
}

pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

pub fn keep(running: bool) {
    KEEP.store(running, Ordering::Relaxed);
}

/// Set what is saved when Windows ends the app itself, in place of what was
/// set before.
pub fn before_the_end(save: impl FnOnce() + Send + 'static) {
    *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(save));
}

/// Bring the window back, whatever put it away. winit does not know of a
/// window hidden here and would not show it. Any thread may call this, as
/// Windows hands the work to the window's own.
pub fn show() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe { restore(hwnd) }
    }
}

/// Put the window away after a quiet start, once it has come up with its first
/// frame, unless it was asked for by then. winit is not told, as when it is
/// closed. It would hide the window again later, after a click on the icon
/// had brought it back.
pub fn put_away() {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, AWAY, 0, 0) };
    }
}

/// Quit, whatever closing the window does. Returns whether there is a window
/// to close.
pub fn quit() -> bool {
    let hwnd = window();
    if !hwnd.is_null() {
        unsafe { leave(hwnd) }
    }
    !hwnd.is_null()
}

unsafe fn leave(hwnd: HWND) {
    unsafe {
        // Without the icon, closing is quitting.
        update(hwnd, NIM_DELETE);
        ShowWindow(hwnd, SW_SHOW);
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
}

// Say once where the window went.
unsafe fn notice(hwnd: HWND) {
    let file = NOTICE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if !file.is_some_and(|file| crate::preferences::first_time(&file)) {
        return;
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        ..Default::default()
    };
    // Both are shorter than their places, which are zeroed.
    let title = "BitEverything is still running";
    let text = "It stays in the tray and keeps the index up to date. Right-click its icon there to quit. You can change this in Settings.";
    for (dst, ch) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
        *dst = ch;
    }
    for (dst, ch) in data.szInfo.iter_mut().zip(text.encode_utf16()) {
        *dst = ch;
    }
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

unsafe fn attach(hwnd: HWND) {
    // The subclass is installed and removed on the owning thread. It holds
    // no pointers to Rust application state and runs only while HWND is live.
    unsafe {
        if SetWindowSubclass(hwnd, Some(procedure), 1, 0) == 0 {
            return;
        }
        SetPropW(hwnd, PROPERTY, OBEYS as HANDLE);
        WINDOW.store(hwnd as isize, Ordering::Relaxed);
        RESTART.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        update(hwnd, NIM_ADD);
    }
}

/// Whether the window was put away to the tray.
pub fn hidden() -> bool {
    let hwnd = WINDOW.load(Ordering::Relaxed) as HWND;
    // A null handle is no window, which counts as neither.
    !hwnd.is_null() && unsafe { IsWindowVisible(hwnd) == 0 }
}

/// The app's window, or none before it is there.
pub fn window() -> HWND {
    WINDOW.load(Ordering::Relaxed) as HWND
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

unsafe fn update(hwnd: HWND, op: u32) {
    unsafe {
        let mut icon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL as usize, 0) as HICON;
        if icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: CALLBACK,
            hIcon: icon,
            ..Default::default()
        };
        for (dst, ch) in data.szTip.iter_mut().zip("BitEverything".encode_utf16()) {
            *dst = ch;
        }
        // Windows also says that the taskbar is new when the scaling of the
        // display changes, with the icon still there. Then it cannot be added.
        let ok = Shell_NotifyIconW(op, &data) != 0
            || op == NIM_ADD && Shell_NotifyIconW(NIM_MODIFY, &data) != 0;
        ACTIVE.store(ok && op == NIM_ADD, Ordering::Relaxed);
    }
}

unsafe fn restore(hwnd: HWND) {
    QUIET.store(false, Ordering::Relaxed);
    unsafe {
        ShowWindow(
            hwnd,
            if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        match msg {
            CALLBACK => {
                match lp as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => restore(hwnd),
                    WM_RBUTTONUP => {
                        let menu = CreatePopupMenu();
                        if menu.is_null() {
                            restore(hwnd);
                            return 0;
                        }
                        AppendMenuW(menu, MF_STRING, 1, w!("Open BitEverything"));
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        AppendMenuW(menu, MF_STRING, 2, w!("Quit BitEverything"));
                        let mut pos = POINT::default();
                        GetCursorPos(&mut pos);
                        SetForegroundWindow(hwnd);
                        let choice = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            pos.x,
                            pos.y,
                            0,
                            hwnd,
                            null(),
                        );
                        DestroyMenu(menu);
                        PostMessageW(hwnd, WM_NULL, 0, 0);
                        match choice {
                            1 => restore(hwnd),
                            2 => leave(hwnd),
                            _ => {}
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            AWAY => {
                if quiet() {
                    ShowWindow(hwnd, SW_HIDE);
                }
                return 0;
            }
            WM_CLOSE if active() && KEEP.load(Ordering::Relaxed) => {
                ShowWindow(hwnd, SW_HIDE);
                notice(hwnd);
                return 0;
            }
            WM_CLOSE => {
                // A start from now on waits for the end of this copy, and does
                // not count on its window. A hidden one would not hear of it.
                RemovePropW(hwnd, PROPERTY);
                if IsWindowVisible(hwnd) == 0 {
                    ShowWindow(hwnd, SW_SHOW);
                }
            }
            WM_QUERYENDSESSION => return 1,
            // At sign-out and shutdown, and when an installer has Windows
            // close the app. The program may be ended as soon as this
            // returns, so all is saved before.
            WM_ENDSESSION => {
                if wp != 0 {
                    let last = LAST.lock().unwrap_or_else(PoisonError::into_inner).take();
                    if let Some(save) = last {
                        save();
                    }
                    leave(hwnd);
                }
                return 0;
            }
            WM_NCDESTROY => {
                update(hwnd, NIM_DELETE);
                RemovePropW(hwnd, PROPERTY);
                RemoveWindowSubclass(hwnd, Some(procedure), 1);
                // One that is gone is not one put away.
                let (is, none) = (hwnd as isize, 0);
                let _ = WINDOW.compare_exchange(is, none, Ordering::Relaxed, Ordering::Relaxed);
            }
            m if m != 0 && m == RESTART.load(Ordering::Relaxed) => {
                update(hwnd, NIM_ADD);
                if !active() {
                    restore(hwnd)
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

/// The window of the test below is the app's own to every other test in the
/// program. It takes this for itself, and those that ask for the window or
/// whether it is hidden share it.
#[cfg(test)]
pub static SHOWN: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// A native top-level window that exercises the same subclass as winit's
/// without requiring a GPU or sending input to the user's desktop. Returns
/// whether the shell took its icon.
#[cfg(test)]
unsafe fn shown() -> (HWND, bool) {
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("BitEverything tray test"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            100,
            100,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!hwnd.is_null());
        attach(hwnd);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let shell_available = active();
        println!("Shell accepted tray registration: {shell_available}");
        // Hosted CI sometimes has no Explorer process. In that case inject
        // the successful registration state for the hide/restore branch only.
        ACTIVE.store(true, Ordering::Relaxed);
        (hwnd, shell_available)
    }
}

/// Take the messages waiting for this thread.
#[cfg(test)]
unsafe fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&msg);
        }
    }
}

#[test]
fn window_close_and_restore() {
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let (hwnd, shell_available) = shown();
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert_ne!(IsWindow(hwnd), 0);
        assert_eq!(IsWindowVisible(hwnd), 0);
        SendMessageW(hwnd, CALLBACK, 1, WM_LBUTTONUP as LPARAM);
        assert_ne!(IsWindowVisible(hwnd), 0);
        if shell_available {
            update(hwnd, NIM_DELETE);
        }
        ACTIVE.store(false, Ordering::Relaxed);
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert_eq!(IsWindow(hwnd), 0);
        assert!(window().is_null() && !hidden());
    }
}

#[test]
fn a_new_taskbar_leaves_an_icon_that_is_still_there_and_the_window_away() {
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let (hwnd, shell_available) = shown();
        // Setup tells by this how to ask the app to leave.
        assert_eq!(GetPropW(hwnd, PROPERTY) as usize, OBEYS);
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        if shell_available {
            SendMessageW(hwnd, RESTART.load(Ordering::Relaxed), 0, 0);
            assert!(active() && hidden());
        }
        assert!(quit());
        pump();
        assert_eq!(IsWindow(hwnd), 0);
    }
}

#[test]
fn a_quiet_start_puts_the_window_away_unless_it_was_asked_for() {
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let (hwnd, _) = shown();
        for asked in [false, true] {
            show();
            QUIET.store(true, Ordering::Relaxed);
            put_away();
            // It is still to come up with its first frame.
            assert!(!hidden());
            if asked {
                SendMessageW(hwnd, CALLBACK, 1, WM_LBUTTONUP as LPARAM);
            }
            pump();
            assert_eq!(hidden(), !asked);
        }
        assert!(quit());
        pump();
        assert_eq!(IsWindow(hwnd), 0);
    }
}

#[test]
fn the_shortcut_brings_back_a_closed_window() {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let (hwnd, _) = shown();
        let ctx = eframe::egui::Context::default();
        let mut shortcut = crate::preferences::Shortcut::new(ctx);
        // Whether or not another program has these keys, the window that
        // hears of them is made, and on this thread.
        let _ = shortcut.set("Ctrl+Alt+Shift+F23");
        let mut ear: HWND = null_mut();
        loop {
            ear = FindWindowExW(null_mut(), ear, w!("global_hotkey_app"), null());
            assert!(!ear.is_null(), "no window of this thread hears of the keys");
            if GetWindowThreadProcessId(ear, null_mut()) == GetCurrentThreadId() {
                break;
            }
        }
        // As closed, and as put away with Esc from quick search.
        for closed in [true, false] {
            if closed {
                SendMessageW(hwnd, WM_CLOSE, 0, 0);
                assert!(hidden());
            } else {
                ShowWindow(hwnd, SW_MINIMIZE);
                assert_ne!(IsIconic(hwnd), 0);
            }
            SendMessageW(ear, WM_HOTKEY, 0, 0);
            assert_ne!(IsWindowVisible(hwnd), 0);
            assert_eq!(IsIconic(hwnd), 0);
        }
        assert!(quit());
        pump();
        assert_eq!(IsWindow(hwnd), 0);
    }
}

#[test]
fn closing_quits_where_that_is_chosen_and_tells_once_where_not() {
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    let file = std::env::temp_dir().join(format!("bit-notice-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    unsafe {
        let (hwnd, _) = shown();
        remember(Some(file.clone()));
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert!(hidden() && file.exists());
        assert!(NOTICE.lock().unwrap().is_none());
        show();
        assert!(!hidden());
        // Ctrl Q, with closing still set to stay in the tray.
        assert!(quit());
        assert!(!active());
        pump();
        assert_eq!(IsWindow(hwnd), 0);
        assert!(!quit());

        let (hwnd, _) = shown();
        keep(false);
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        keep(true);
        assert_eq!(IsWindow(hwnd), 0);
        ACTIVE.store(false, Ordering::Relaxed);
    }
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn the_end_of_the_session_saves_first_and_then_quits() {
    let _alone = SHOWN.write().unwrap_or_else(|e| e.into_inner());
    static SAVED: AtomicU32 = AtomicU32::new(0);
    unsafe {
        let (hwnd, _) = shown();
        before_the_end(|| panic!("not the last one set"));
        before_the_end(|| {
            SAVED.fetch_add(1, Ordering::Relaxed);
        });
        assert_ne!(SendMessageW(hwnd, WM_QUERYENDSESSION, 0, 0), 0);
        // Another program had the end called off.
        SendMessageW(hwnd, WM_ENDSESSION, 0, 0);
        pump();
        assert_ne!(IsWindow(hwnd), 0);
        assert_eq!(SAVED.load(Ordering::Relaxed), 0);
        // Put away in the tray, as it mostly is.
        SendMessageW(hwnd, WM_CLOSE, 0, 0);
        assert!(hidden());
        SendMessageW(hwnd, WM_ENDSESSION, 1, ENDSESSION_CLOSEAPP as LPARAM);
        assert_eq!(SAVED.load(Ordering::Relaxed), 1);
        assert!(!active());
        pump();
        assert_eq!(IsWindow(hwnd), 0);
    }
}

#[test]
fn a_second_start_waits_for_the_window_or_the_end_of_the_first() {
    use std::{sync::mpsc::channel, thread};
    unsafe fn mutex() -> HANDLE {
        let name: Vec<u16> = format!("Local\\BitEverything test {}\0", std::process::id())
            .encode_utf16()
            .collect();
        unsafe { CreateMutexExW(null(), name.as_ptr(), 0, SYNCHRONIZE) }
    }
    let long = Duration::from_secs(60);
    let (ready, started) = channel();
    let (end, ended) = channel::<()>();
    let first = thread::spawn(move || {
        let took = wait(unsafe { mutex() }, long, || false);
        ready.send(took).unwrap();
        let _ = ended.recv();
    });
    assert!(started.recv().unwrap(), "the first start did not go on");
    let second = unsafe { mutex() };
    // The window of the first comes up a little later.
    let looks = std::cell::Cell::new(0);
    let opened = || {
        looks.set(looks.get() + 1);
        looks.get() == 3
    };
    assert!(!wait(second, long, opened));
    // It never does, as when the first hangs.
    let began = Instant::now();
    assert!(wait(second, Duration::from_millis(200), || false));
    assert!(began.elapsed() >= Duration::from_millis(200));
    // It ends without letting go, as in a crash.
    drop(end);
    first.join().unwrap();
    let began = Instant::now();
    assert!(wait(second, long, || false));
    assert!(began.elapsed() < Duration::from_secs(10));
}
