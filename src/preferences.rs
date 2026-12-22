use super::*;
#[cfg(not(target_os = "linux"))]
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{fs, io};
#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(default)]
pub struct Preferences {
    /// Keep the index on disk so the next launch starts from it. Named
    /// anew so that the off switch of the old, riskier cache does not carry over.
    pub keep_index: bool,
    /// Keep a large index in a file the system maps into memory, so it can
    /// give the memory back when other programs need it.
    pub low_memory: bool,
    pub sidebar_expanded: bool,
    pub hotkey: String,
    pub saved: Vec<String>,
    pub startup: bool,
    /// On Linux, closing the window hides it and the app keeps running
    /// while a global shortcut is set. Off quits on close.
    pub keep_running: bool,
    pub theme: String,
    /// Remember what is opened from the app and list it first. Off unless
    /// asked for: while it is off nothing is written.
    pub remember_opened: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            keep_index: true,
            low_memory: false,
            sidebar_expanded: false,
            // Cmd Space is Spotlight and Ctrl Space switches input sources on
            // a Mac. Option Space types a non-breaking space and is the usual
            // launcher key (Alfred, Raycast), so a Mac takes the counterpart
            // of Ctrl Shift Space instead.
            hotkey: if cfg!(target_os = "macos") {
                "Cmd+Shift+Space"
            } else {
                "Ctrl+Shift+Space"
            }
            .into(),
            saved: vec![],
            startup: false,
            keep_running: true,
            theme: "System".into(),
            remember_opened: false,
        }
    }
}
impl Preferences {
    /// The saved preferences, and a note when some could not be read. A
    /// value of the wrong kind loses only itself, and a file that is not
    /// readable at all is kept beside the new one.
    pub fn load() -> (Self, Option<String>) {
        let Some(path) = platform::config()
            .ok()
            .map(|p| p.with_file_name("preferences.json"))
        else {
            return (Self::default(), None);
        };
        let Ok(bytes) = fs::read(&path) else {
            return (Self::default(), None);
        };
        match Self::lenient(&bytes) {
            Some((prefs, false)) => (prefs, None),
            Some((prefs, true)) => (
                prefs,
                Some("Some preferences could not be read and were reset.".into()),
            ),
            None => {
                let _ = fs::copy(&path, path.with_extension("json.bad"));
                (
                    Self::default(),
                    Some(
                        "Preferences could not be read. A copy was kept as preferences.json.bad."
                            .into(),
                    ),
                )
            }
        }
    }

    // Take each saved value that fits on its own. Returns whether any did not.
    fn lenient(bytes: &[u8]) -> Option<(Self, bool)> {
        let serde_json::Value::Object(file) = serde_json::from_slice(bytes).ok()? else {
            return None;
        };
        let mut merged = serde_json::to_value(Self::default()).ok()?;
        let mut lost = false;
        for (key, value) in file {
            let mut trial = merged.clone();
            trial[&key] = value;
            if serde_json::from_value::<Self>(trial.clone()).is_ok() {
                merged = trial;
            } else {
                lost = true;
            }
        }
        Some((serde_json::from_value(merged).ok()?, lost))
    }
    pub fn save(&self) -> io::Result<()> {
        let p = platform::config()?.with_file_name("preferences.json");
        fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, p)
    }
    /// Where what was opened is remembered, beside the preferences.
    pub fn opened() -> Option<PathBuf> {
        Some(platform::config().ok()?.with_file_name("opened.json"))
    }
    pub fn apply_theme(&self, ctx: &Context) {
        ctx.set_theme(match self.theme.as_str() {
            "Light" => ThemePreference::Light,
            "Dark" => ThemePreference::Dark,
            _ => ThemePreference::System,
        });
    }
}
#[cfg(target_os = "linux")]
#[path = "x11_shortcut.rs"]
mod x11;
#[cfg(not(target_os = "linux"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
pub use x11::Shortcut;
#[cfg(not(target_os = "linux"))]
pub struct Shortcut {
    manager: Option<GlobalHotKeyManager>,
    key: Option<HotKey>,
    pending: Arc<AtomicBool>,
}
#[cfg(not(target_os = "linux"))]
impl Shortcut {
    pub fn new(ctx: Context) -> Self {
        let pending = Arc::new(AtomicBool::new(false));
        let signal = pending.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                signal.store(true, Ordering::Release);
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
            }
        }));
        Self {
            manager: None,
            key: None,
            pending,
        }
    }
    pub fn take(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }
    pub fn set(&mut self, s: &str) -> Result<(), String> {
        let new = if s.is_empty() {
            None
        } else {
            let key = s.parse::<HotKey>().map_err(|e| e.to_string())?;
            if key.mods.is_empty() {
                return Err("Include a modifier in the shortcut.".into());
            }
            Some(key)
        };
        if self.key == new {
            return Ok(());
        }
        if self.manager.is_none() {
            self.manager = Some(GlobalHotKeyManager::new().map_err(|e| e.to_string())?)
        }
        let manager = self.manager.as_ref().unwrap();
        if let Some(key) = new {
            manager
                .register(key)
                .map_err(|_| "Shortcut unavailable. Choose another combination.".to_string())?;
        }
        if let Some(key) = self.key {
            let _ = manager.unregister(key);
        }
        self.key = new;
        Ok(())
    }
}
pub fn startup(enabled: bool) -> io::Result<()> {
    // A Flatpak app cannot write the desktop's autostart folder, so it asks
    // the background portal, which writes the entry for it.
    #[cfg(target_os = "linux")]
    if biteverything::share::flatpak().is_some() {
        return background(enabled);
    }
    let base = directories::BaseDirs::new().ok_or(io::ErrorKind::NotFound)?;
    let exe = std::env::current_exe()?;
    let path = exe.to_str().ok_or(io::ErrorKind::InvalidData)?;
    if path.contains(['\n', '\r', '"']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // macOS runs an app opened from a disk image, or not yet moved out of
    // Downloads, from a temporary copy that is gone at the next login.
    #[cfg(target_os = "macos")]
    if enabled && (path.contains("/AppTranslocation/") || path.starts_with("/Volumes/")) {
        return Err(io::Error::other(
            "Move BitEverything to the Applications folder and open it from there, then turn this on.",
        ));
    }
    #[cfg(target_os = "linux")]
    let (file, data) = (
        base.config_dir().join("autostart/biteverything.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=BitEverything\nExec=\"{}\" --background\n",
            path.replace('\\', "\\\\\\\\")
                .replace('$', "\\\\$")
                .replace('`', "\\\\`")
                .replace('%', "%%")
        ),
    );
    #[cfg(target_os = "macos")]
    let (file, data) = (
        base.home_dir()
            .join("Library/LaunchAgents/com.biteverything.search.plist"),
        format!(
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
                "<plist version=\"1.0\"><dict><key>Label</key><string>com.biteverything.search</string>",
                "<key>ProgramArguments</key><array><string>{}</string><string>--background</string></array>",
                "<key>RunAtLoad</key><true/></dict></plist>\n"
            ),
            path.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        ),
    );
    #[cfg(windows)]
    let (file, data) = (
        base.config_dir()
            .join("Microsoft/Windows/Start Menu/Programs/Startup/BitEverything.cmd"),
        format!(
            "@echo off\r\nsetlocal DisableDelayedExpansion\r\nstart \"\" \"{}\" --tray\r\n",
            path.replace('%', "%%")
        ),
    );
    if enabled {
        if fs::read_to_string(&file).is_ok_and(|old| old == data) {
            return Ok(());
        }
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, data)
    } else if file.try_exists()? {
        fs::remove_file(file)
    } else {
        Ok(())
    }
}

/// Ask the desktop's background portal to start the app at sign-in, or to
/// stop doing so, and wait for its answer. The desktop may ask the person
/// first, so this waits until they choose, as the folder picker does.
#[cfg(target_os = "linux")]
fn background(enabled: bool) -> io::Result<()> {
    use ashpd::desktop::background::Background;
    let answer = pollster::block_on(async {
        Background::request()
            .reason("Keep the search index up to date from sign-in")
            .auto_start(enabled)
            .command(["biteverything", "--background"])
            .dbus_activatable(false)
            .send()
            .await?
            .response()
    });
    match answer {
        Ok(answer) => granted(enabled, answer.auto_start()),
        Err(ashpd::Error::Response(_)) => Err(io::Error::other(
            "Launch at sign-in was not allowed. You can allow it for BitEverything in your desktop's app settings.",
        )),
        Err(_) => Err(io::Error::other(
            "The desktop's background portal did not answer. Start BitEverything from your desktop's startup settings instead.",
        )),
    }
}

/// Whether the portal's answer does what was asked.
#[cfg(target_os = "linux")]
fn granted(enabled: bool, auto_start: bool) -> io::Result<()> {
    if enabled && !auto_start {
        Err(io::Error::other(
            "Launch at sign-in was not allowed. You can allow it for BitEverything in your desktop's app settings.",
        ))
    } else {
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod portal_tests {
    #[test]
    fn only_a_granted_start_counts_as_on() {
        assert!(super::granted(true, true).is_ok());
        assert!(super::granted(true, false).is_err());
        assert!(super::granted(false, false).is_ok());
        // Turning it off cannot fail by the portal keeping it on.
        assert!(super::granted(false, true).is_ok());
    }
}
