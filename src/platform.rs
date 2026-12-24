use biteverything::index::Settings;
use directories::{ProjectDirs, UserDirs};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};
use time::{OffsetDateTime, UtcOffset};

pub fn home() -> Option<PathBuf> {
    UserDirs::new().map(|d| d.home_dir().to_path_buf())
}

pub fn config() -> io::Result<PathBuf> {
    ProjectDirs::from("com", "BitEverything", "BitEverything")
        .map(|p| p.config_dir().join("settings.json"))
        .ok_or_else(|| io::Error::other("No settings directory available"))
}

/// Whether this copy was installed from an MSIX package, such as the
/// Microsoft Store's. Windows then owns sign-in startup.
pub fn packaged() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
        let mut length = 0;
        // Asking for the length alone fails with "insufficient buffer" in a
        // package and "no package" outside one.
        unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) != 15700 }
    }
    #[cfg(not(windows))]
    false
}

/// Show where a newer version would be: the Store's page for a copy from the
/// Store, else the download page in the browser. The app itself connects to
/// nothing, so it cannot tell whether there is one.
pub fn updates(ctx: &eframe::egui::Context) -> io::Result<()> {
    #[cfg(windows)]
    if packaged() {
        let page = "ms-windows-store://pdp/?ProductId=9PL00NB221S7";
        return shown(page.encode_utf16().chain([0]).collect());
    }
    let page = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
    ctx.open_url(eframe::egui::OpenUrl::new_tab(page));
    Ok(())
}

/// Show the page of Windows Settings that turns on starting at sign-in, for a
/// copy whose package leaves that to Windows.
pub fn startup_apps() -> io::Result<()> {
    #[cfg(windows)]
    shown("ms-settings:startupapps\0".encode_utf16().collect())?;
    Ok(())
}

// Have Windows open `what`, which ends with a NUL and is never shell text.
#[cfg(windows)]
fn shown(what: Vec<u16>) -> io::Result<()> {
    use windows_sys::Win32::{
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    };
    let mut ask = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The thread this is on may end right after.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: what.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // COM is set up for this thread and left again. The size is the
    // structure's own, and the text ends with a NUL and outlives the call.
    let went = unsafe {
        let how = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        let began = CoInitializeEx(std::ptr::null(), how as u32);
        let went = ShellExecuteExW(&mut ask) != 0;
        if began >= 0 {
            CoUninitialize();
        }
        went
    };
    if went {
        Ok(())
    } else {
        Err(io::Error::other("Windows could not open this item."))
    }
}

/// Where the index is kept between launches.
pub fn cache() -> Option<PathBuf> {
    ProjectDirs::from("com", "BitEverything", "BitEverything")
        .map(|p| p.cache_dir().join("index.bin"))
}

/// Other disks and volumes a person may want to search, for one-click
/// adding. A dead network mount can take long to say what it is, so this
/// is asked away from the window.
pub fn drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // Bit n of the mask is drive letter n. Fixed and removable disks only.
        let mask = unsafe { GetLogicalDrives() };
        (0..26_u16)
            .filter(|n| mask >> n & 1 != 0)
            .map(|n| [u16::from(b'A') + n, u16::from(b':'), u16::from(b'\\'), 0])
            .filter(|root| matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3))
            .map(|root| PathBuf::from(String::from_utf16_lossy(&root[..3])))
            .collect()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let user = home().and_then(|h| h.file_name().map(PathBuf::from));
        let mut places = vec![PathBuf::from("/Volumes"), "/mnt".into(), "/media".into()];
        for base in ["/media", "/run/media"] {
            places.extend(user.iter().map(|u| Path::new(base).join(u)));
        }
        // A volume is a folder on a different device than the one holding it.
        let device = |p: &Path| fs::metadata(p).map(|m| m.dev()).ok();
        let node = |p: &Path| fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
        // Each volume is offered once, and the startup disk, already "/",
        // not again under another name.
        let mut seen: Vec<_> = node(Path::new("/")).into_iter().collect();
        let mut found = vec![];
        for place in places {
            let inside = device(&place);
            for item in fs::read_dir(&place).into_iter().flatten().flatten() {
                // A link, such as /Volumes/Macintosh HD, leads to a volume
                // offered under its own name.
                if item.file_type().is_ok_and(|t| t.is_symlink()) {
                    continue;
                }
                let path = item.path();
                // The parts macOS splits its startup disk into.
                if cfg!(target_os = "macos")
                    && fs::canonicalize(&path).is_ok_and(|p| p.starts_with("/System/Volumes"))
                {
                    continue;
                }
                let Some(id) = node(&path) else { continue };
                if path.is_dir() && device(&path) != inside && !seen.contains(&id) {
                    seen.push(id);
                    found.push(path);
                }
            }
        }
        found
    }
}

/// Folders that belong to a Flatpak sandbox itself rather than to the
/// computer: the runtime, the app, the sandbox's own `/etc` and the
/// kernel's views of processes and devices. With `host` the computer's
/// `/usr` and `/etc` are visible at `/run/host`, which "/" skips, since
/// paths there do not match the computer's.
#[cfg(target_os = "linux")]
const SANDBOX: [&str; 13] = [
    "/app",
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/etc",
    "/proc",
    "/sys",
    "/dev",
    "/.flatpak-info",
];

/// Why `path` cannot be a location, when the app runs in Flatpak and the
/// folder is the sandbox's own.
pub fn sandbox_only(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    if biteverything::share::flatpak().is_some() && in_sandbox(path) {
        return Some(
            "This folder belongs to the Flatpak sandbox, not your computer. Choose another folder."
                .into(),
        );
    }
    let _ = path;
    None
}

#[cfg(target_os = "linux")]
fn in_sandbox(path: &Path) -> bool {
    SANDBOX.iter().any(|own| path.starts_with(own))
}

/// The locations that stand for `/` when the app runs in Flatpak. The
/// sandbox's `/` holds the runtime and the app, so the whole computer is
/// the computer's folders shown inside it, such as `/home`, `/mnt`,
/// `/media` and `/run/media`.
pub fn whole_computer(path: &Path) -> Option<Vec<PathBuf>> {
    #[cfg(target_os = "linux")]
    if path == Path::new("/") && biteverything::share::flatpak().is_some() {
        return Some(computer_folders(path));
    }
    let _ = path;
    None
}

/// The computer's folders under `root`, a sandbox's `/` or one built for a
/// test.
#[cfg(target_os = "linux")]
fn computer_folders(root: &Path) -> Vec<PathBuf> {
    // The sandbox's own, by name. `/run` and `/var` are the sandbox's too,
    // apart from removable disks under /run/media. A home in /var/home,
    // as on Fedora Silverblue, comes in through the /home link.
    let own = |name: &std::ffi::OsStr| {
        SANDBOX
            .iter()
            .any(|p| Path::new(p).file_name() == Some(name))
            || ["run", "var", "tmp"].iter().any(|n| name == *n)
    };
    let mut found: Vec<PathBuf> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| !own(&item.file_name()))
        .map(|item| item.path())
        .chain([root.join("run/media")])
        // Folders this user can list, under the spelling they are known by.
        .filter(|path| fs::read_dir(path).is_ok())
        .map(|path| biteverything::index::real(&path))
        .collect();
    found.sort();
    found.dedup();
    // Each folder once, not again inside another.
    let all = found.clone();
    found.retain(|p| !all.iter().any(|other| other != p && p.starts_with(other)));
    found
}

/// The computer's own path for a folder the desktop's folder dialog lent
/// the sandbox through the document portal, such as
/// `/run/user/1000/doc/1a2b3c4d/Projects`. Other paths are returned as they
/// are, as is this one when the portal cannot say.
#[cfg(target_os = "linux")]
pub fn lent(path: PathBuf) -> PathBuf {
    if biteverything::share::flatpak().is_some()
        && let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && let Some((id, rest)) = document(&path, Path::new(&runtime))
    {
        let mut ask = Command::new("gdbus");
        ask.args([
            "call",
            "--session",
            "--timeout",
            "5",
            "--dest",
            "org.freedesktop.portal.Documents",
            "--object-path",
            "/org/freedesktop/portal/documents",
            "--method",
            "org.freedesktop.portal.Documents.GetHostPaths",
        ]);
        ask.arg(format!("['{id}']"));
        if let Ok(out) = ask.stderr(std::process::Stdio::null()).output()
            && out.status.success()
            && let Some(host) = bytestring(&String::from_utf8_lossy(&out.stdout))
        {
            use std::os::unix::ffi::OsStringExt;
            let host = PathBuf::from(std::ffi::OsString::from_vec(host));
            if host.is_absolute() {
                return host.join(rest);
            }
        }
    }
    path
}

/// The document id in a document portal path below `runtime`, and the part
/// of the path below the lent item.
#[cfg(target_os = "linux")]
fn document(path: &Path, runtime: &Path) -> Option<(String, PathBuf)> {
    let mut parts = path.strip_prefix(runtime.join("doc")).ok()?.components();
    let id = parts.next()?.as_os_str().to_str()?.to_owned();
    // The lent item itself, named as on the computer.
    parts.next()?;
    let plain = !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    plain.then(|| (id, parts.as_path().to_owned()))
}

/// The first byte string in what gdbus prints, such as
/// `({'1a2b3c4d': b'/home/a/Projects'},)`. GLib escapes quotes, the
/// backslash and every byte outside printable ASCII, or lists the bytes
/// when the string holds no final NUL.
#[cfg(target_os = "linux")]
fn bytestring(text: &str) -> Option<Vec<u8>> {
    let value = text.split_once(": ")?.1.trim_start();
    if let Some(list) = value.strip_prefix('[') {
        let mut bytes = vec![];
        for item in list.split(']').next()?.split(',') {
            let item = item.trim().trim_start_matches("byte").trim();
            bytes.push(u8::from_str_radix(item.strip_prefix("0x")?, 16).ok()?);
        }
        if bytes.last() == Some(&0) {
            bytes.pop();
        }
        return Some(bytes);
    }
    let mut chars = value.strip_prefix('b')?.chars();
    let quote = chars.next().filter(|q| *q == '\'' || *q == '"')?;
    let mut bytes = vec![];
    while let Some(c) = chars.next() {
        if c == quote {
            return Some(bytes);
        }
        if c != '\\' {
            let mut utf8 = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            continue;
        }
        let escaped = chars.next()?;
        bytes.push(match escaped {
            'b' => 8,
            'f' => 12,
            'n' => b'\n',
            'r' => b'\r',
            't' => b'\t',
            'v' => 11,
            '0'..='7' => {
                let mut n = escaped.to_digit(8)?;
                for _ in 0..2 {
                    let rest = chars.as_str();
                    match rest.chars().next().and_then(|d| d.to_digit(8)) {
                        Some(d) => {
                            n = n * 8 + d;
                            chars.next();
                        }
                        None => break,
                    }
                }
                u8::try_from(n).ok()?
            }
            other if other.is_ascii() => other as u8,
            _ => return None,
        });
    }
    None
}

/// Settings as the sandbox can use them: in Flatpak a saved `/` becomes
/// the computer's folders and the sandbox's own folders are left out, so
/// a settings file from anywhere never indexes `/usr`, `/app` or `/proc`.
fn fitted(settings: Settings) -> Settings {
    #[cfg(target_os = "linux")]
    if biteverything::share::flatpak().is_some() {
        return Settings {
            roots: fit(settings.roots, Path::new("/")),
            ..settings
        };
    }
    settings
}

/// `roots` with `root`, the sandbox's `/`, swapped for the computer's
/// folders under it, and without the sandbox's own folders.
#[cfg(target_os = "linux")]
fn fit(roots: Vec<PathBuf>, root: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = vec![];
    for path in roots {
        let found = if path == root {
            computer_folders(root)
        } else if in_sandbox(&Path::new("/").join(path.strip_prefix(root).unwrap_or(&path))) {
            vec![]
        } else {
            vec![path]
        };
        for path in found {
            if !all.iter().any(|p| path.starts_with(p)) {
                all.retain(|p| !p.starts_with(&path));
                all.push(path);
            }
        }
    }
    all
}

pub fn load() -> (Settings, Option<String>) {
    match config() {
        Ok(path) => load_from(&path),
        Err(e) => (nowhere(), Some(e.to_string())),
    }
}

fn nowhere() -> Settings {
    Settings {
        roots: vec![],
        hidden: false,
        excluded: vec![],
    }
}

/// The saved settings, and a note when some could not be read. Then there may
/// be no locations, but never others than were chosen.
fn load_from(path: &Path) -> (Settings, Option<String>) {
    let bytes = match biteverything::patient(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let default = Settings {
                roots: home().into_iter().collect(),
                ..nowhere()
            };
            return (default.spelled(), None);
        }
        Err(e) => {
            UNREAD.store(true, Ordering::Relaxed);
            let why = format!(
                "Your locations could not be opened. Start BitEverything again to try once more. {e}"
            );
            return (nowhere(), Some(why));
        }
    };
    let (settings, lost) = Settings::lenient(&bytes).unwrap_or((nowhere(), true));
    let note = lost.then(|| {
        let what = if settings.roots.is_empty() {
            "Your locations could not be read. Add them again in Settings."
        } else {
            "Some settings could not be read and were reset."
        };
        format!("{what}{}", keep_bad(path))
    });
    (fitted(settings.spelled()), note)
}

pub fn save(settings: &Settings) -> io::Result<()> {
    save_to(&config()?, settings)
}

fn save_to(path: &Path, settings: &Settings) -> io::Result<()> {
    make_way(path, &UNREAD, "settings")?;
    put(path, &serde_json::to_vec_pretty(settings)?)
}

/// Whether the settings are there but could not be opened.
static UNREAD: AtomicBool = AtomicBool::new(false);

/// Keep a copy of a file that is damaged, and say so.
pub fn keep_bad(path: &Path) -> String {
    let bad = path.with_extension("json.bad");
    match (fs::copy(path, &bad), bad.file_name()) {
        (Ok(_), Some(name)) => format!(" A copy was kept as {}.", name.to_string_lossy()),
        _ => String::new(),
    }
}

/// Before the file at `path` is written. One that could not be opened at the
/// start, as `unread` says, is not written over.
pub fn make_way(path: &Path, unread: &AtomicBool, what: &str) -> io::Result<()> {
    if !unread.load(Ordering::Relaxed) {
        return Ok(());
    }
    if fs::read(path).is_ok() {
        return Err(io::Error::other(format!(
            "Your saved {what} can be read again. Start BitEverything again to use them."
        )));
    }
    match fs::rename(path, path.with_extension("json.bad")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => unread.store(false, Ordering::Relaxed),
    }
    Ok(())
}

/// Write a file whole or not at all, for the person's own account alone to
/// read.
pub fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    // One that a crash left could be open to others.
    let _ = fs::remove_file(&tmp);
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let mut file = open.open(&tmp)?;
    // On the disk before it has the name. A power cut could otherwise leave
    // the name on a file of zeros.
    let written = io::Write::write_all(&mut file, bytes).and_then(|()| file.sync_all());
    drop(file);
    let done = written.and_then(|()| fs::rename(&tmp, path));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

#[test]
fn a_file_that_cannot_be_put_in_place_leaves_nothing_behind() {
    let folder = std::env::temp_dir().join(format!("bit-put-{}", std::process::id()));
    let file = folder.join("some.json");
    // A folder with something in it is not replaced.
    fs::create_dir_all(file.join("kept")).unwrap();
    assert!(put(&file, b"{}").is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn settings_that_cannot_be_read_are_not_lost() {
    let folder = std::env::temp_dir().join(format!("bit-settings-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let folder = biteverything::index::real(&folder);
    let (file, bad) = (
        folder.join("settings.json"),
        folder.join("settings.json.bad"),
    );
    assert!(load_from(&file).1.is_none());
    let whole = Settings {
        roots: vec![folder.clone()],
        hidden: true,
        excluded: vec!["*.tmp".into()],
    };
    save_to(&file, &whole).unwrap();
    assert!(load_from(&file) == (whole.clone(), None) && !bad.exists());
    // As a power cut can leave it.
    fs::write(&file, [0; 80]).unwrap();
    let (settings, told) = load_from(&file);
    assert!(settings.roots.is_empty() && told.unwrap().contains("settings.json.bad"));
    assert_eq!(fs::read(&bad).unwrap(), [0; 80]);
    // One value that makes no sense loses itself alone.
    let mut some = serde_json::to_value(&whole).unwrap();
    some["hidden"] = "yes".into();
    fs::write(&file, some.to_string()).unwrap();
    let (settings, told) = load_from(&file);
    assert!(settings.roots == whole.roots && settings.excluded == whole.excluded);
    assert!(told.unwrap().contains("Some settings"));
    some["hidden"] = true.into();
    some["roots"] = 1.into();
    fs::write(&file, some.to_string()).unwrap();
    let settings = load_from(&file).0;
    assert!(settings.hidden && settings.roots.is_empty() && settings.excluded == whole.excluded);
    // A folder stands for a file another program holds. Held for a moment
    // only, it is read.
    let held = |file: &Path| {
        fs::remove_file(file).unwrap();
        fs::create_dir(file).unwrap();
    };
    held(&file);
    let (late, text) = (file.clone(), serde_json::to_vec(&whole).unwrap());
    let let_go = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        let ready = late.with_extension("new");
        fs::write(&ready, text).unwrap();
        fs::remove_dir(&late).unwrap();
        fs::rename(ready, late).unwrap();
    });
    // A look in the instant between the two finds no file, which is no fault.
    let settings = load_from(&file).0;
    let_go.join().unwrap();
    assert!(settings == whole || settings.roots.len() == 1);
    // Held for longer and good again by then, it is not written over.
    held(&file);
    let (none, told) = load_from(&file);
    assert!(none.roots.is_empty() && told.is_some());
    fs::remove_dir(&file).unwrap();
    fs::write(&file, serde_json::to_vec(&whole).unwrap()).unwrap();
    assert!(save_to(&file, &none).is_err());
    assert!(load_from(&file).0 == whole);
    // Still held, it is set aside.
    fs::remove_file(&bad).unwrap();
    held(&file);
    save_to(&file, &whole).unwrap();
    assert!(bad.is_dir() && load_from(&file).0 == whole);
    // Held as a scanner on Windows holds one, it can be neither read nor
    // moved, and stays as it is.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let scanner = fs::File::options().read(true).share_mode(0).open(&file);
        let (none, told) = load_from(&file);
        assert!(none.roots.is_empty() && told.is_some());
        assert!(save_to(&file, &none).is_err());
        drop(scanner);
        assert!(save_to(&file, &none).is_err());
        assert!(load_from(&file).0 == whole);
        UNREAD.store(false, Ordering::Relaxed);
    }
    fs::remove_dir_all(&folder).unwrap();
}

#[cfg(unix)]
#[test]
fn what_is_kept_is_for_its_owner_alone() {
    use std::os::unix::fs::PermissionsExt;
    let folder = std::env::temp_dir().join(format!("bit-owner-{}", std::process::id()));
    let file = folder.join("some.json");
    for text in ["{}", "{\"a\": 1}"] {
        put(&file, text.as_bytes()).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // As versions before 1.1 left it.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(&folder).unwrap();
}

/// What tells Explorer to show the item at `path`. No Windows path has a quote
/// in it, and none but a drive such as `C:\` ends in what could escape one.
#[cfg(any(windows, test))]
fn select(path: &Path) -> std::ffi::OsString {
    let quote = if path.to_string_lossy().ends_with('\\') {
        ""
    } else {
        "\""
    };
    let mut all = std::ffi::OsString::from("/select,");
    all.push(quote);
    all.push(path);
    all.push(quote);
    all
}

#[test]
fn explorer_gets_a_path_with_a_comma_whole() {
    assert_eq!(select(Path::new(r"C:\a,b.txt")), r#"/select,"C:\a,b.txt""#);
    assert_eq!(select(Path::new(r"C:\")), r"/select,C:\");
}

/// Open `path`, or with `reveal` show it in the file manager. A problem
/// found at once is returned. `failed` hears of one found only after the
/// opener has run, such as no app being set for the type.
pub fn launch(
    path: &Path,
    reveal: bool,
    failed: impl FnOnce(String) + Send + 'static,
) -> io::Result<()> {
    if !path.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "This item has moved or been deleted.",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let _ = failed;
        if !reveal {
            return shown(path.as_os_str().encode_wide().chain([0]).collect());
        }
        let mut cmd = Command::new("explorer.exe");
        // Taken as it is: quotes around all of it, or none, and Explorer
        // reads a comma in the path as the end of it.
        std::os::windows::process::CommandExt::raw_arg(&mut cmd, select(path));
        // Explorer ends with code 1 even when it shows the item, so only a
        // failure to start it counts.
        let mut child = cmd.spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(unix)]
    {
        let tries = openers(path, reveal);
        std::thread::spawn(move || {
            let mut problem = String::new();
            for mut command in tries {
                match run(&mut command) {
                    Ok(()) => return,
                    Err(e) => problem = e,
                }
            }
            failed(problem);
        });
        Ok(())
    }
}

/// The commands that open or reveal `path`, to be tried in turn until one
/// works.
#[cfg(unix)]
fn openers(path: &Path, reveal: bool) -> Vec<Command> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(path);
        vec![cmd]
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut tries = vec![];
        if reveal {
            // The file manager's own way to open the folder with the item
            // selected, which Files, Dolphin, Nemo, Caja and Thunar offer.
            let mut show = Command::new("gdbus");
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
                "org.freedesktop.FileManager1.ShowItems",
            ]);
            show.arg(format!("['{}']", file_uri(path))).arg("''");
            tries.push(show);
        }
        let mut open = Command::new("xdg-open");
        open.arg(if reveal {
            path.parent().unwrap_or(path)
        } else {
            path
        });
        tries.push(open);
        tries
    }
}

/// Run an opener to its end. Its output is dropped, so a missing service
/// does not fill the terminal the app was started from.
#[cfg(unix)]
pub fn run(command: &mut Command) -> Result<(), String> {
    use std::process::Stdio;
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                format!("{program} is not installed.")
            } else {
                format!("{program} did not start. {e}")
            }
        })?;
    match status.code() {
        Some(0) => Ok(()),
        Some(code) => Err(format!("{program} stopped with code {code}.")),
        None => Err(format!("{program} was stopped.")),
    }
}

/// A `file://` address for an absolute path. Escaping also keeps quotes out
/// of the text gdbus reads.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn file_uri(path: &Path) -> String {
    format!("file://{}", escaped(path))
}

/// `path` with every byte outside letters, digits, `-._~` and `/` written as
/// `%XX`.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn escaped(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

pub fn bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    let mut n = size as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        n /= 1024.;
        if n < 1024. {
            return if n < 10. {
                format!("{n:.1} {unit}")
            } else {
                format!("{n:.0} {unit}")
            };
        }
    }
    // Nothing to show, as File Explorer leaves an unknown size blank.
    String::new()
}

pub fn number(n: usize) -> String {
    let mut s = n.to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

pub fn modified(ts: i64, now: OffsetDateTime) -> String {
    // An unknown time is left blank rather than drawn as a dash.
    if ts == 0 {
        return String::new();
    }
    let Ok(date) = OffsetDateTime::from_unix_timestamp(ts) else {
        return String::new();
    };
    let date = date.to_offset(UtcOffset::local_offset_at(date).unwrap_or(now.offset()));
    let elapsed = (now.date() - date.date()).whole_days();
    match elapsed {
        0 | 1 => format!(
            "{}  {:02}:{:02}",
            if elapsed == 0 { "Today" } else { "Yesterday" },
            date.hour(),
            date.minute()
        ),
        _ => format!(
            "{} {}, {}",
            &date.month().to_string()[..3],
            date.day(),
            date.year()
        ),
    }
}

/// The accent colour Windows 11 uses on light and on dark backgrounds, from
/// the palette it derives from the one the user chose.
#[cfg(windows)]
pub fn accent() -> Option<(u32, u32)> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");
    let name = wide("AccentPalette");
    // Eight colours of four bytes, lightest first: the second lightest
    // stands on dark backgrounds and the one past the base on light ones.
    let mut palette = [0_u8; 32];
    let mut len = palette.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            palette.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if status != 0 || len < 32 {
        return None;
    }
    let colour = |i: usize| {
        u32::from(palette[i * 4]) << 16
            | u32::from(palette[i * 4 + 1]) << 8
            | u32::from(palette[i * 4 + 2])
    };
    Some((colour(4), colour(1)))
}

#[cfg(not(windows))]
pub fn accent() -> Option<(u32, u32)> {
    None
}

/// Typefaces Windows ships, by file name in its fonts folder, mapped from
/// disk rather than read: the system already holds their pages, so even the
/// large ones for Chinese, Japanese and Korean cost no memory of the app's.
#[cfg(windows)]
pub fn system_font(file: &str) -> Option<&'static [u8]> {
    let folder = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let map = biteverything::map::Map::open(&folder.join("Fonts").join(file)).ok()?;
    // Fonts stay for the life of the program.
    let map: &'static std::sync::Arc<biteverything::map::Map> = Box::leak(Box::new(map));
    // A file that does not begin as a font or a collection of them would
    // stop the app at start, so it is passed over.
    let tags: [&[u8]; 4] = [&[0, 1, 0, 0], b"OTTO", b"true", b"ttcf"];
    Some(map.bytes()).filter(|b| tags.iter().any(|t| b.starts_with(t)))
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn file_uri_escapes_everything_but_plain_characters() {
        assert_eq!(file_uri(Path::new("/home/a/b.txt")), "file:///home/a/b.txt");
        assert_eq!(
            file_uri(Path::new("/tmp/it's a file #1%.txt")),
            "file:///tmp/it%27s%20a%20file%20%231%25.txt"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/résumé")),
            "file:///tmp/r%C3%A9sum%C3%A9"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/[a],'b'")),
            "file:///tmp/%5Ba%5D%2C%27b%27"
        );
    }

    #[test]
    fn the_sandbox_keeps_its_own_folders_out() {
        for own in [
            "/app",
            "/usr",
            "/usr/share",
            "/proc/1",
            "/etc",
            "/.flatpak-info",
        ] {
            assert!(in_sandbox(Path::new(own)), "{own}");
        }
        for host in [
            "/home/a",
            "/media/a/disk",
            "/run/media/a",
            "/mnt",
            "/run/host/usr",
            "/var/home/a",
            "/usrlocal",
        ] {
            assert!(!in_sandbox(Path::new(host)), "{host}");
        }
    }

    #[test]
    fn the_whole_computer_is_its_folders_in_the_sandbox() {
        let root = std::env::temp_dir().join(format!("bit-sandbox-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in [
            "app/bin",
            "usr/lib",
            "proc/1",
            "sys",
            "dev",
            "etc",
            "run/host/usr",
            "run/media/a/disk",
            "var/home/a",
            "tmp",
            "mnt",
            "media",
            "opt",
            "srv",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        // A home that lives in /var/home, as on Fedora Silverblue.
        std::os::unix::fs::symlink("var/home", root.join("home")).unwrap();
        fs::write(root.join(".flatpak-info"), "[Application]\n").unwrap();
        let root = biteverything::index::real(&root);
        let found = computer_folders(&root);
        let mut want: Vec<PathBuf> = ["media", "mnt", "opt", "run/media", "srv", "var/home"]
            .iter()
            .map(|p| root.join(p))
            .collect();
        want.sort();
        assert_eq!(found, want);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_locations_fit_the_sandbox() {
        let root = std::env::temp_dir().join(format!("bit-fit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["usr/lib", "proc/1", "home/a/Music", "mnt/disk", "media"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let root = biteverything::index::real(&root);
        // A saved "/" becomes the computer's folders; the sandbox's own go.
        let roots = vec![
            root.join("usr/lib"),
            root.join("home/a/Music"),
            root.clone(),
            root.join("proc"),
        ];
        assert_eq!(
            fit(roots, &root),
            vec![root.join("home"), root.join("media"), root.join("mnt")]
        );
        // Anything else stays as it was saved.
        let roots = vec![root.join("home/a"), root.join("mnt/disk")];
        assert_eq!(fit(roots.clone(), &root), roots);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_lent_folder_is_traced_back_to_the_computer() {
        let runtime = Path::new("/run/user/1000");
        assert_eq!(
            document(Path::new("/run/user/1000/doc/1a2b3c4d/Projects"), runtime),
            Some(("1a2b3c4d".into(), PathBuf::new()))
        );
        assert_eq!(
            document(
                Path::new("/run/user/1000/doc/1a2b3c4d/Projects/2026"),
                runtime
            ),
            Some(("1a2b3c4d".into(), PathBuf::from("2026")))
        );
        assert_eq!(
            document(Path::new("/run/user/1000/doc/1a2b3c4d"), runtime),
            None
        );
        assert_eq!(document(Path::new("/home/a/Projects"), runtime), None);
        assert_eq!(
            document(Path::new("/run/user/1000/doc/a'b/x"), runtime),
            None
        );
        assert_eq!(
            bytestring("({'1a2b3c4d': b'/home/a/Projects'},)\n"),
            Some(b"/home/a/Projects".to_vec())
        );
        assert_eq!(
            bytestring(r#"({'x': b"/home/a/it's \303\251t\303\251 \\ \"q\""},)"#),
            Some("/home/a/it's été \\ \"q\"".as_bytes().to_vec())
        );
        assert_eq!(
            bytestring("({'x': [byte 0x2f, 0x61, 0xff]},)"),
            Some(vec![b'/', b'a', 0xff])
        );
        assert_eq!(bytestring("(@a{say} {},)"), None);
        assert_eq!(bytestring("({'x': b'/unterminated},)"), None);
    }

    #[test]
    fn reveal_asks_the_file_manager_then_opens_the_folder() {
        let tries = openers(Path::new("/tmp/a b/c.txt"), true);
        let args = |c: &Command| {
            c.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(tries.len(), 2);
        assert_eq!(tries[0].get_program(), "gdbus");
        let show = args(&tries[0]);
        assert_eq!(
            show[show.len() - 2..],
            ["['file:///tmp/a%20b/c.txt']", "''"]
        );
        assert!(show.contains(&"org.freedesktop.FileManager1.ShowItems".to_owned()));
        assert_eq!(tries[1].get_program(), "xdg-open");
        assert_eq!(args(&tries[1]), ["/tmp/a b"]);
        let open = openers(Path::new("/tmp/a b/c.txt"), false);
        assert_eq!(open.len(), 1);
        assert_eq!(args(&open[0]), ["/tmp/a b/c.txt"]);
    }
}
