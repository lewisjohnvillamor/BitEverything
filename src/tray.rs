//! Windows shell integration lives on winit's window thread. No polling,
//! secondary message loop, elevated service or background process.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static RESTART: AtomicU32 = AtomicU32::new(0);
const CALLBACK: u32 = WM_APP + 238;
const PROPERTY: *const u16 = w!("BitEverything.Window.1");

pub fn activate_existing() -> bool {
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
            restore(window);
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
}

unsafe fn attach(hwnd: HWND) {
    // The subclass is installed and removed on the owning thread. It holds
    // no pointers to Rust application state and runs only while HWND is live.
    unsafe {
        if SetWindowSubclass(hwnd, Some(procedure), 1, 0) == 0 {
            return;
        }
        SetPropW(hwnd, PROPERTY, 1usize as HANDLE);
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
        let ok = Shell_NotifyIconW(op, &data) != 0;
        ACTIVE.store(ok && op == NIM_ADD, Ordering::Relaxed);
    }
}

unsafe fn restore(hwnd: HWND) {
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
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => restore(hwnd),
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
                            2 => {
                                update(hwnd, NIM_DELETE);
                                ShowWindow(hwnd, SW_SHOW);
                                PostMessageW(hwnd, WM_CLOSE, 0, 0);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            WM_CLOSE if active() => {
                ShowWindow(hwnd, SW_HIDE);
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

#[test]
fn window_close_and_restore() {
    let _alone = SHOWN.write().unwrap();
    // A native top-level test window exercises the same subclass as winit
    // without requiring a GPU or sending input to the user's desktop.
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
