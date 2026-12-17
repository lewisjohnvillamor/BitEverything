use biteverything::index::Settings;
use directories::{ProjectDirs, UserDirs};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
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
        let mut found = vec![];
        for place in places {
            let inside = device(&place);
            for item in fs::read_dir(&place).into_iter().flatten().flatten() {
                let path = item.path();
                if path.is_dir() && device(&path) != inside {
                    found.push(path);
                }
            }
        }
        found
    }
}

pub fn load() -> (Settings, Option<String>) {
    let default = Settings {
        roots: home().into_iter().collect(),
        hidden: false,
        excluded: vec![],
    };
    let default = default.spelled();
    match config().and_then(fs::read) {
        Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
            Ok(s) => (s.spelled(), None),
            Err(_) => (
                Settings {
                    roots: vec![],
                    ..default
                },
                Some("Check your locations. Settings could not be read.".into()),
            ),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (default, None),
        Err(e) => (
            Settings {
                roots: vec![],
                ..default
            },
            Some(e.to_string()),
        ),
    }
}

pub fn save(settings: &Settings) -> io::Result<()> {
    let path = config()?;
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    fs::rename(tmp, path)
}

pub fn launch(path: &Path, reveal: bool) -> io::Result<()> {
    if !path.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "This item has moved or been deleted.",
        ));
    }
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(if reveal {
            path.parent().unwrap_or(path)
        } else {
            path
        });
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(path);
        cmd
    };
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        if !reveal {
            let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // file is a NUL-terminated absolute filesystem path, never shell text.
            let result = unsafe {
                ShellExecuteW(
                    null_mut(),
                    null(),
                    file.as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                )
            };
            return if result as usize > 32 {
                Ok(())
            } else {
                Err(io::Error::other("Windows could not open this item."))
            };
        }
    }
    #[cfg(windows)]
    let mut command = {
        let mut cmd = Command::new("explorer.exe");
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path);
        cmd.arg(arg);
        cmd
    };
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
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
    "—".into()
}

pub fn number(n: usize) -> String {
    let mut s = n.to_string();
    for i in (1..s.len()).rev().skip(2).step_by(3) {
        s.insert(i, ',');
    }
    s
}

pub fn modified(ts: i64, now: OffsetDateTime) -> String {
    if ts == 0 {
        return "—".into();
    }
    let Ok(date) = OffsetDateTime::from_unix_timestamp(ts) else {
        return "—".into();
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
