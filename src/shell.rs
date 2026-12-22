//! Windows of the system's own for a file: a choice of app to open it with,
//! and its properties. A Mac has both, but only Finder can show them.
use std::path::{Path, PathBuf};

pub const OPEN_WITH: bool = cfg!(any(windows, target_os = "linux"));
pub const PROPERTIES: bool = cfg!(any(windows, target_os = "linux"));

// Why the system could not show an item. Nothing was to be changed, so the
// words are not those for that.
#[cfg(not(target_os = "macos"))]
fn reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "You do not have permission to read it.".into(),
        _ => crate::rename::reason(e),
    }
}

/// Let the person choose what to open `path` with. `failed` hears of a
/// problem found later.
#[cfg(target_os = "linux")]
pub fn open_with(path: &Path, failed: impl FnOnce(String) + Send + 'static) {
    use ashpd::desktop::open_uri::OpenFileRequest;
    let path = path.to_owned();
    std::thread::spawn(move || {
        // The file goes along open, as the portal wants it, which also works
        // from inside the Flatpak sandbox.
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) => return failed(reason(&e)),
        };
        let answer = pollster::block_on(async {
            OpenFileRequest::default()
                .ask(true)
                .send_file(&file)
                .await?
                .response()
        });
        match answer {
            // Cancelled counts as an answer.
            Ok(()) | Err(ashpd::Error::Response(_)) => {}
            Err(_) => failed("This desktop has no portal to choose an app with.".into()),
        }
    });
}

#[cfg(target_os = "linux")]
pub fn properties(paths: &[PathBuf], failed: impl FnOnce(String) + Send + 'static) {
    let mut show = std::process::Command::new("gdbus");
    show.args([
        "call",
        "--session",
        "--timeout",
        "5",
        "--dest",
        "org.freedesktop.FileManager1",
        "--object-path",
        "/org/freedesktop/FileManager1",
        "--method",
        "org.freedesktop.FileManager1.ShowItemProperties",
    ]);
    // Escaping leaves no quote in an address.
    let uris: Vec<_> = paths
        .iter()
        .map(|p| format!("'{}'", crate::platform::file_uri(p)))
        .collect();
    show.arg(format!("[{}]", uris.join(", "))).arg("''");
    std::thread::spawn(move || {
        if crate::platform::run(&mut show).is_err() {
            failed("No file manager here shows them.".into());
        }
    });
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(windows)]
pub fn open_with(path: &Path, failed: impl FnOnce(String) + Send + 'static) {
    use windows_sys::Win32::{System::Com::*, UI::Shell::*};
    let name = wide(path);
    // The dialog holds up the thread it is on until it is closed.
    std::thread::spawn(move || {
        let ask = OPENASINFO {
            pcszFile: name.as_ptr(),
            pcszClass: std::ptr::null(),
            oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
        };
        // COM is set up for this thread and left again. The name is NUL
        // terminated and lives until the dialog is closed.
        let status = unsafe {
            let began = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let status = SHOpenWithDialog(std::ptr::null_mut(), &ask);
            if began >= 0 {
                CoUninitialize();
            }
            status
        };
        // 0x800704C7 says that the person cancelled.
        if status < 0 && status != 0x8007_04c7_u32 as i32 {
            failed(reason(&std::io::Error::from_raw_os_error(status)));
        }
    });
}

/// The shell shows one window for one item. For several it would take a COM
/// object of the shell's, so they are left out.
#[cfg(windows)]
pub fn properties(paths: &[PathBuf], failed: impl FnOnce(String) + Send + 'static) {
    use windows_sys::{Win32::UI::Shell::*, core::w};
    let [path] = paths else {
        return failed("Select one item to see its properties.".into());
    };
    let name = wide(path);
    let mut ask = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd: crate::tray::window(),
        lpVerb: w!("properties"),
        lpFile: name.as_ptr(),
        nShow: windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        ..Default::default()
    };
    // The size is the structure's own and the name outlives the call. The
    // shell keeps the window on a thread of its own.
    if unsafe { ShellExecuteExW(&mut ask) } == 0 {
        failed(reason(&std::io::Error::last_os_error()));
    }
}

#[cfg(target_os = "macos")]
pub fn open_with(_: &Path, _: impl FnOnce(String) + Send + 'static) {}
#[cfg(target_os = "macos")]
pub fn properties(_: &[PathBuf], _: impl FnOnce(String) + Send + 'static) {}

#[cfg(target_os = "linux")]
#[test]
fn a_file_that_cannot_be_read_is_not_about_changing_a_folder() {
    let denied = std::io::ErrorKind::PermissionDenied.into();
    assert_eq!(reason(&denied), "You do not have permission to read it.");
}
