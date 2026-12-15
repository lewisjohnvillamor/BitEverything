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

pub fn load() -> (Settings, Option<String>) {
    let default = Settings {
        roots: home().into_iter().collect(),
        hidden: false,
        excluded: vec![],
    };
    match config().and_then(fs::read) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(s) => (s, None),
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
