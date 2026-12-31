use super::*;
use crate::saved::{self, Saved};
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
    /// Leave files of programs out of the list until something is typed.
    pub calm_start: bool,
    /// Only their words are written here. See src/saved.rs.
    pub saved: Vec<Saved>,
    /// Keep the last few searches. Off deletes them. See src/recent.rs.
    pub recent_searches: bool,
    pub startup: bool,
    /// Closing the window hides it and the app keeps running: on Linux while
    /// a global shortcut is set, on Windows in the tray. Off quits on close.
    pub keep_running: bool,
    pub theme: String,
    /// Remember what is opened from the app and list it first. Off unless
    /// asked for: while it is off nothing is written.
    pub remember_opened: bool,
    /// How many files were opened before the question whether to turn that on,
    /// and in how many runs it was asked. See `offer`.
    pub openings: u8,
    pub offers: u8,
    /// The switches in the footer: whether plain words are looked for inside
    /// files too, and in the words read in pictures.
    pub search_inside: bool,
    pub search_pictures: bool,
    /// Read the words in the pictures of `picture_folders` and keep them. None
    /// until someone chooses, and where the choice could not be read. Only
    /// what was turned off here has its words deleted.
    pub read_pictures: Option<bool>,
    /// Each as `index::real` spells it.
    pub picture_folders: Vec<PathBuf>,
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
            calm_start: true,
            saved: vec![],
            recent_searches: true,
            startup: false,
            keep_running: true,
            theme: "System".into(),
            remember_opened: false,
            openings: 0,
            offers: 0,
            search_inside: false,
            search_pictures: false,
            read_pictures: None,
            picture_folders: vec![],
        }
    }
}
impl Preferences {
    /// The saved preferences, and a note when some could not be read. A
    /// value of the wrong kind loses only itself, and a file that is not
    /// readable at all is kept beside the new one.
    ///
    /// Recent searches stay off then until someone turns them on: they may
    /// have been off, and nothing is to be written down against that.
    pub fn load() -> (Self, Option<String>) {
        let Some(path) = platform::config()
            .ok()
            .map(|p| p.with_file_name("preferences.json"))
        else {
            return (Self::default(), None);
        };
        Self::load_from(&path)
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        let searches = saved::beside(path);
        let bytes = match biteverything::patient(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                UNREAD.store(true, Ordering::Relaxed);
                platform::keep_bad(&searches);
                let why = format!("Preferences could not be opened, so defaults are used. {e}");
                return (Self::lost(), Some(why));
            }
        };
        match Self::lenient(&bytes) {
            Some((mut prefs, false)) => {
                let told = saved::complete(&mut prefs.saved, &searches);
                (prefs, told)
            }
            Some((mut prefs, true)) => {
                let what = "Some preferences could not be read and were reset.";
                platform::keep_bad(&searches);
                saved::complete(&mut prefs.saved, &searches);
                (prefs, Some(format!("{what}{}", platform::keep_bad(path))))
            }
            None => {
                let what = "Preferences could not be read.";
                platform::keep_bad(&searches);
                let why = format!("{what}{}", platform::keep_bad(path));
                (Self::lost(), Some(why))
            }
        }
    }

    // For when it cannot be told what was chosen.
    fn lost() -> Self {
        Self {
            recent_searches: false,
            ..Self::default()
        }
    }

    // Take each saved value that fits on its own. Returns whether any did not.
    fn lenient(bytes: &[u8]) -> Option<(Self, bool)> {
        let serde_json::Value::Object(file) = serde_json::from_slice(bytes).ok()? else {
            return None;
        };
        let mut merged = serde_json::to_value(Self::default()).ok()?;
        let mut lost = false;
        let (mut folders, mut recent) = (false, true);
        for (key, value) in file {
            let mut trial = merged.clone();
            trial[&key] = value;
            if serde_json::from_value::<Self>(trial.clone()).is_ok() {
                merged = trial;
                folders |= key == "picture_folders";
            } else {
                lost = true;
                recent &= key != "recent_searches";
            }
        }
        let mut prefs: Self = serde_json::from_value(merged).ok()?;
        prefs.recent_searches &= recent;
        // Without the folders all words would be of pictures elsewhere, which
        // are deleted.
        if !folders && prefs.read_pictures == Some(true) {
            prefs.read_pictures = None;
        }
        Some((prefs, lost))
    }
    /// The folders whose pictures are to be read, or none where that is off.
    pub fn reading(&self) -> Option<&[PathBuf]> {
        let on = self.read_pictures == Some(true) && !self.picture_folders.is_empty();
        on.then_some(&self.picture_folders)
    }
    pub fn save(&self) -> io::Result<()> {
        self.save_to(&platform::config()?.with_file_name("preferences.json"))
    }

    fn save_to(&self, path: &Path) -> io::Result<()> {
        platform::make_way(path, &UNREAD, "preferences")?;
        platform::put(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Where what was opened is remembered.
    pub fn opened() -> Option<PathBuf> {
        let here = local("opened.json").ok()?;
        if !cfg!(windows) {
            return Some(here);
        }
        let beside = platform::config().ok()?.with_file_name("opened.json");
        Some(moved(beside, here))
    }
    pub fn apply_theme(&self, ctx: &Context) {
        ctx.set_theme(match self.theme.as_str() {
            "Light" => ThemePreference::Light,
            "Dark" => ThemePreference::Dark,
            _ => ThemePreference::System,
        });
    }
}

/// Where a file called `name` is kept that is for this computer only. On
/// Windows that is not beside the preferences: a network may copy that folder
/// from computer to computer.
pub fn local(name: &str) -> io::Result<PathBuf> {
    let beside = platform::config()?.with_file_name(name);
    if !cfg!(windows) {
        return Ok(beside);
    }
    let cache = platform::cache();
    let here = cache.and_then(|c| Some(c.parent()?.with_file_name(name)));
    here.ok_or_else(|| io::Error::other("No local data directory available"))
}

/// Whether the preferences are there but could not be opened.
static UNREAD: AtomicBool = AtomicBool::new(false);

/// The same, for what is not to be written unasked while that is so.
pub fn unread() -> bool {
    UNREAD.load(Ordering::Relaxed)
}

/// Where a file is that was kept at `old` until 1.1 and is to be at `new`.
fn moved(old: PathBuf, new: PathBuf) -> PathBuf {
    if !old.exists() {
        return new;
    }
    if new.exists() {
        // An earlier version ran again since.
        let _ = fs::remove_file(old);
        return new;
    }
    let made = new.parent().map_or(Ok(()), fs::create_dir_all);
    match made.and_then(|()| fs::rename(&old, &new)) {
        Ok(()) => new,
        Err(_) => old,
    }
}

/// Where it is remembered that the notice of the tray was given. A file of its
/// own, written at once: the app may never draw again before the computer is
/// turned off.
#[cfg(windows)]
pub fn tray_notice() -> Option<PathBuf> {
    Some(platform::config().ok()?.with_file_name("tray-notice"))
}

/// Whether `file` was not there yet, and make it.
#[cfg(any(windows, test))]
pub fn first_time(file: &Path) -> bool {
    let _ = file.parent().map(fs::create_dir_all);
    match fs::File::create_new(file) {
        Ok(_) => true,
        Err(_) => !file.exists(),
    }
}

/// What keeps the keys `s` from being the shortcut.
fn in_use(s: &str) -> String {
    format!("{} is used by another app.", s.trim())
}

#[cfg(target_os = "linux")]
#[path = "x11_shortcut.rs"]
mod x11;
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
                // Heard on the window's own thread, where `set` is called.
                // A window closed to the tray only comes back this way.
                #[cfg(windows)]
                tray::show();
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
            manager.register(key).map_err(|e| match e {
                // A key Windows has no code for.
                global_hotkey::Error::FailedToRegister(_) if cfg!(windows) => {
                    format!("{} cannot be a shortcut.", s.trim())
                }
                _ => in_use(s),
            })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn words(prefs: &Preferences) -> Vec<&str> {
        prefs.saved.iter().map(|s| s.text.as_str()).collect()
    }

    fn read(file: &str) -> (Preferences, bool) {
        Preferences::lenient(file.as_bytes()).unwrap()
    }

    #[test]
    fn preferences_of_1_0_1_load_with_what_is_new_off() {
        // As that version writes them, with everything changed.
        let file = r#"{
            "keep_index": false, "low_memory": true, "sidebar_expanded": true,
            "hotkey": "Ctrl+Alt+F", "saved": ["ext:pdf", "tax 2025"], "startup": false,
            "keep_running": false, "theme": "Dark", "remember_opened": true
        }"#;
        let (prefs, lost) = read(file);
        assert!(!lost && !prefs.keep_index && prefs.low_memory && prefs.sidebar_expanded);
        assert_eq!((&*prefs.hotkey, &*prefs.theme), ("Ctrl+Alt+F", "Dark"));
        assert_eq!(words(&prefs), ["ext:pdf", "tax 2025"]);
        assert!(!prefs.keep_running && prefs.remember_opened);
        assert!(!prefs.search_inside && !prefs.search_pictures);
        // The one that is on, for who had none before.
        assert!(prefs.recent_searches);
        assert_eq!((prefs.openings, prefs.offers), (0, 0));
        assert!(prefs.read_pictures.is_none() && prefs.reading().is_none());
        // Nothing of what was there changes when it is written again.
        let old: serde_json::Value = serde_json::from_str(file).unwrap();
        let new = serde_json::to_value(&prefs).unwrap();
        for (key, value) in old.as_object().unwrap() {
            assert_eq!(&new[key], value, "{key}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_not_written_over() {
        let folder = std::env::temp_dir().join(format!("bit-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let (file, bad) = (
            folder.join("preferences.json"),
            folder.join("preferences.json.bad"),
        );
        // Nothing there yet is nothing to tell of.
        assert!(Preferences::load_from(&file).1.is_none());
        // A folder stands for a file that no account may open.
        fs::create_dir_all(file.join("kept")).unwrap();
        let (mut prefs, told) = Preferences::load_from(&file);
        assert!(told.is_some() && !prefs.recent_searches);
        prefs.search_inside = true;
        prefs.save_to(&file).unwrap();
        assert!(bad.join("kept").is_dir());
        assert!(Preferences::load_from(&file).0.search_inside);
        // One that could be read by then is left for the next start.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(Preferences::load_from(&file).1.is_some());
        fs::remove_dir(&file).unwrap();
        fs::write(&file, r#"{"saved": ["tax"]}"#).unwrap();
        assert!(prefs.save_to(&file).is_err());
        assert_eq!(words(&Preferences::load_from(&file).0), ["tax"]);
        UNREAD.store(false, Ordering::Relaxed);
        // What is reset is kept beside it.
        fs::remove_dir_all(&bad).unwrap();
        let some = r#"{"saved": ["tax"], "theme": 1}"#;
        fs::write(&file, some).unwrap();
        let (prefs, told) = Preferences::load_from(&file);
        assert!(words(&prefs) == ["tax"] && told.unwrap().contains("preferences.json.bad"));
        assert_eq!(fs::read_to_string(&bad).unwrap(), some);
        fs::remove_dir_all(&folder).unwrap();
    }

    // On for whoever comes from a version that did not have it. One that does
    // not know it passes over it, as this one does over what is newer.
    #[test]
    fn the_start_list_is_calm_unless_that_is_turned_off() {
        assert!(Preferences::default().calm_start);
        for (file, on) in [
            (r#"{"theme": "Dark", "saved": ["tax"]}"#, true),
            (r#"{"calm_start": false, "of_a_later_version": [1]}"#, false),
        ] {
            let (prefs, lost) = read(file);
            assert!(!lost && prefs.calm_start == on, "{file}");
        }
        let written = serde_json::to_value(Preferences::default()).unwrap();
        assert_eq!(written["calm_start"], true);
    }

    #[test]
    fn recent_searches_stay_off_where_it_cannot_be_told_that_they_were_on() {
        assert!(
            !read(r#"{"recent_searches": false, "theme": 1}"#)
                .0
                .recent_searches
        );
        assert!(!read(r#"{"recent_searches": "no"}"#).0.recent_searches);
        // Another value that is lost says nothing of them.
        assert!(
            read(r#"{"recent_searches": true, "theme": 1}"#)
                .0
                .recent_searches
        );
        assert!(read(r#"{"theme": 1}"#).0.recent_searches);
        let folder = std::env::temp_dir().join(format!("bit-lost-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("preferences.json");
        fs::write(&file, r#"{"recent_searches": fal"#).unwrap();
        let (prefs, told) = Preferences::load_from(&file);
        assert!(!prefs.recent_searches && told.is_some());
        // Who has none yet has made no choice.
        fs::remove_file(&file).unwrap();
        assert!(Preferences::load_from(&file).0.recent_searches);
        fs::remove_dir_all(&folder).unwrap();
    }

    // Both would go from computer to computer with the preferences.
    #[cfg(windows)]
    #[test]
    fn what_is_for_this_computer_only_is_not_beside_the_preferences() {
        let roaming = platform::config().unwrap();
        for name in ["opened.json", "recent.json", "places.json"] {
            let file = local(name).unwrap();
            assert!(!file.starts_with(roaming.parent().unwrap().parent().unwrap()));
            // In the folder that uninstalling removes.
            let base = directories::BaseDirs::new().unwrap();
            let whole = base.data_local_dir().join(r"BitEverything\BitEverything");
            assert_eq!(file, whole.join(name));
        }
    }

    #[test]
    fn a_first_time_comes_once() {
        let folder = std::env::temp_dir().join(format!("bit-once-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let file = folder.join("made/tray-notice");
        assert!(first_time(&file));
        assert!(!first_time(&file));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_was_opened_moves_once() {
        let folder = std::env::temp_dir().join(format!("bit-moved-{}", std::process::id()));
        let (old, new) = (folder.join("old.json"), folder.join("local/new.json"));
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(moved(old.clone(), new.clone()), new);
        fs::write(&old, "1").unwrap();
        assert_eq!(moved(old.clone(), new.clone()), new);
        assert_eq!(fs::read_to_string(&new).unwrap(), "1");
        fs::write(&old, "2").unwrap();
        assert_eq!(moved(old.clone(), new.clone()), new);
        assert!(!old.exists() && fs::read_to_string(&new).unwrap() == "1");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_choice_that_cannot_be_read_is_no_choice() {
        let on = r#"{"read_pictures": true, "picture_folders": ["/a"]}"#;
        let (prefs, lost) = read(on);
        assert!(!lost && prefs.reading() == Some(&[PathBuf::from("/a")][..]));
        for file in [
            r#"{"read_pictures": "yes", "picture_folders": ["/a"]}"#,
            r#"{"read_pictures": true, "picture_folders": "/a"}"#,
            r#"{"read_pictures": true}"#,
        ] {
            assert_eq!(read(file).0.read_pictures, None, "{file}");
        }
        assert!(Preferences::lenient(b"{\"read_pictures\": false").is_none());
        assert_eq!(Preferences::default().read_pictures, None);
        let off = r#"{"read_pictures": false, "picture_folders": ["/a"]}"#;
        assert_eq!(read(off).0.read_pictures, Some(false));
        assert_eq!(read(off).0.reading(), None);
    }
}
