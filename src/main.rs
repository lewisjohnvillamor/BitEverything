#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod album;
mod design;
mod dialogs;
mod duplicates;
mod excludes;
mod export;
mod follow;
mod footer;
#[cfg(any(windows, test))]
mod holders;
#[cfg(unix)]
mod instance;
mod messages;
mod offer;
mod paste;
mod place;
mod platform;
mod preferences;
mod preview;
mod quick;
mod recent;
mod rename;
mod saved;
mod scope;
mod selection;
mod shell;
mod sidebar;
mod table;
mod trash;
#[cfg(windows)]
mod tray;
mod turns;
mod usage;
#[cfg(test)]
mod window_tests;
mod worker;

use biteverything::{
    index::{Kind, Settings, trace},
    opened::{Keeper, Opened},
    search::{PAGE, Query, Results, Sort},
};
use design::*;
use eframe::egui::*;
use messages::News;
use platform::number;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use worker::{Album, Worker};

#[cfg(unix)]
type Listener = std::os::unix::net::UnixListener;
#[cfg(not(unix))]
type Listener = ();

const LIBRARY: [(&str, Icon, Option<Kind>); 8] = [
    ("All files", Icon::All, None),
    ("Folders", Icon::Folder, Some(Kind::Folder)),
    ("Documents", Icon::Doc, Some(Kind::Document)),
    ("Images", Icon::Image, Some(Kind::Image)),
    ("Videos", Icon::Video, Some(Kind::Video)),
    ("Audio", Icon::Audio, Some(Kind::Audio)),
    ("Archives", Icon::Archive, Some(Kind::Archive)),
    ("Code", Icon::Code, Some(Kind::Code)),
];
/// The orders to choose from, each with whether it begins with the last.
const SORTS: [(Sort, bool, &str); 8] = [
    (Sort::Best, false, "Best match"),
    (Sort::Modified, true, "Newest first"),
    (Sort::Modified, false, "Oldest first"),
    (Sort::Name, false, "Name A–Z"),
    (Sort::Name, true, "Name Z–A"),
    (Sort::Size, true, "Largest first"),
    (Sort::Size, false, "Smallest first"),
    (Sort::Location, false, "Location"),
];
/// Whether the app has put its own window out of sight. No system says so
/// in the same way.
static HIDDEN: AtomicBool = AtomicBool::new(false);
const TABLE_ROW: f32 = 36.;
/// How often the footer reads what the app itself takes, while that changes.
const USAGE: Duration = Duration::from_secs(2);
/// How long a frame may wait for the search its keystroke began, about one
/// refresh of a common display. Results that come within it are painted together with the letter typed, where
/// they would otherwise take the next frame, a display refresh or two later.
const WAIT: Duration = Duration::from_millis(16);
/// How long rows found inside files stay on screen after another letter, until
/// their files were looked at again.
const SETTLE: Duration = Duration::from_millis(100);
/// How long it is still told that files are to be read after the last were, a
/// little longer than it takes for the next that changed to be read.
const CALM: Duration = Duration::from_secs(3);
/// How long a key pressed right after the last letter waits for the results of
/// what was typed. Later than that nobody expects a file to open.
const HOLD: Duration = Duration::from_secs(2);
/// How long an item just opened is not opened again, about as long as its
/// window takes to come up.
const TWICE: Duration = Duration::from_secs(1);
const MOD: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};
const ROW: f32 = 46.;
const MAC: bool = cfg!(target_os = "macos");
/// Revealing an item, in the words of the system's file manager.
const REVEAL: &str = if MAC {
    "Show in Finder"
} else {
    "Show in folder"
};
/// The keys that open and reveal the selected item. On a Mac they follow
/// Spotlight, which opens with Return and shows in Finder with Cmd Return.
const OPEN_KEY: &str = if MAC { "Return" } else { "Enter" };
const REVEAL_KEY: &str = if MAC { "Cmd Return" } else { "Shift Enter" };

#[derive(Debug, PartialEq)]
enum Dialog {
    Preview(PathBuf, preview::Seen),
    Help,
    Settings,
    Open(Vec<PathBuf>),
    // And whether there are folders among them.
    Trash(Vec<PathBuf>, bool),
    // Duplicates, each of which goes only while a copy stays.
    Thin(Vec<PathBuf>, Arc<Vec<duplicates::Going>>),
}

#[derive(Copy, Clone)]
enum Action {
    Preview,
    Open,
    OpenWith,
    Reveal,
    Copy,
    CopyNames,
    CopyFiles,
    Cut,
    Rename,
    Trash,
    Properties,
    // Search in this folder.
    Within,
    Usage,
    Duplicates,
}

fn still_unread(now: usize, was: Option<(usize, Instant)>) -> usize {
    match (now, was) {
        (0, Some((n, at))) if at.elapsed() < CALM => n,
        _ => now,
    }
}

#[test]
fn files_still_to_be_read_do_not_come_and_go() {
    let now = Instant::now();
    let long_ago = now.checked_sub(CALM);
    assert_eq!(still_unread(0, None), 0);
    assert_eq!(still_unread(7, None), 7);
    assert_eq!(still_unread(7, Some((9, now))), 7);
    assert_eq!(still_unread(0, Some((9, now))), 9);
    assert_eq!(still_unread(0, long_ago.map(|at| (9, at))), 0);
}

/// An item being opened, or shown in its folder where that is set, and since
/// when it is.
type Launching = (PathBuf, bool, Option<Instant>);

struct App {
    prefs: preferences::Preferences,
    options: preferences::Preferences,
    shortcut: preferences::Shortcut,
    // Whether the global shortcut took. Closing keeps the app running on
    // Linux only while it did, so there is a way back to the window.
    hotkey_live: bool,
    // Why it did not.
    hotkey_problem: Option<String>,
    // Set by Ctrl Q, which quits even when closing would only hide.
    #[cfg(target_os = "linux")]
    quitting: bool,
    // A folder dialog open on another thread, and the list it is for.
    #[cfg(target_os = "linux")]
    picking: Option<(dialogs::List, dialogs::Picked)>,
    quick: bool,
    // How the full window was when last seen: its size while it was not
    // maximized, and whether it was. And the size the quick window had, which
    // it can have for a moment more.
    full_size: Vec2,
    maximized: bool,
    left: Option<Vec2>,
    // Files a drag was begun with.
    drag: Vec<PathBuf>,
    initial: bool,
    row_focus: bool,
    // Set when a later launch asks for the quick panel.
    called: Option<Arc<AtomicBool>>,
    home: Option<PathBuf>,
    config: Settings,
    draft: Settings,
    input: String,
    // A folder typed in to be excluded, a name, and a folder of pictures.
    excluding: String,
    naming: String,
    picturing: String,
    dialog: Option<Dialog>,
    launching: Vec<Launching>,
    error: String,
    // Filled in from another thread each time Settings opens.
    drives: Arc<Mutex<Vec<PathBuf>>>,
    // Frames in which to bring the search locations into view there.
    show_locations: u8,
    brand: TextureHandle,
    locations: Vec<(String, Icon, PathBuf)>,
    window: Arc<OnceLock<Context>>,
    worker: Worker,
    // What reads the words in pictures, and what Settings shows of it.
    album: Arc<Album>,
    reading: album::Reading,
    query: Query,
    // Which folders the places searched are, to know them by another name.
    follow: follow::Follow,
    // The query last handed to the worker.
    asked: Query,
    // What was opened from here, while that is remembered, and its file's
    // writer once there was something to write.
    opened: Arc<Opened>,
    keeper: Option<Keeper>,
    // Whether the question to remember that is asked.
    offer: offer::Offer,
    // The last few searches, and the list of them.
    recent: recent::Recent,
    results: Results,
    // When letters were last added to a search that had found something
    // inside files, and what has come of it so far.
    longer: Option<Instant>,
    held: Option<Results>,
    // How many files that came or changed were still to be read, and when.
    unread: Option<(usize, Instant)>,
    loading: bool,
    waiting: bool,
    // The row the arrow keys go on from.
    selected: usize,
    selection: selection::Selection,
    clicks: actions::Clicks,
    // Every match is to be picked once they are all here.
    all: bool,
    renaming: Option<actions::Renaming>,
    // What the last keys asked for before the results they are meant for were
    // there, and when.
    held_back: Option<(Action, Instant)>,
    // What a file was called and is now, until the index has it.
    renamed: Option<(PathBuf, PathBuf)>,
    // A dialog just opened, whose button Enter is to press.
    confirm: bool,
    focus: bool,
    scroll: Option<f32>,
    offset: f32,
    messages: messages::Messages,
    // What came of something done away from the window, such as why an item
    // could not be opened.
    news: (mpsc::Sender<News>, mpsc::Receiver<News>),
    // What there is to see of the file being previewed, until it is read. None
    // where the system shows the file itself. With each file it is another
    // channel, so what comes late for one before goes nowhere.
    previewing: Option<mpsc::Receiver<Option<preview::Seen>>>,
    // Held only here while someone waits for that, and let go to stop it.
    preview_wanted: Arc<()>,
    // Who may read for a preview. One given up still waits for its drive.
    preview_turns: turns::Turns,
    // The file being previewed, until there is a turn for it.
    preview_next: Option<PathBuf>,
    // When the app's own use was last read, its processor time then, and
    // what the footer shows of it, and how long until it is read again.
    usage: (Instant, Duration, String, Duration),
    // The disk usage view, while it is open.
    disk: Option<usage::Disk>,
}

/// What is begun before there is a window. Opening one takes the system
/// longer than reading most saved indexes, so the two go side by side.
struct Early {
    config: Settings,
    prefs: preferences::Preferences,
    // What could not be read of either.
    unread: Option<String>,
    window: Arc<OnceLock<Context>>,
    worker: Worker,
    album: Arc<Album>,
    #[cfg(not(windows))]
    fonts: design::Fallback,
}

impl Early {
    fn begin() -> Self {
        let (config, message) = platform::load();
        let (prefs, unread) = preferences::Preferences::load();
        let window = Arc::new(OnceLock::new());
        let album = Arc::<Album>::default();
        let worker = Worker::new(
            window.clone(),
            album.clone(),
            config.clone(),
            Query {
                own: own(&prefs, &config),
                ..Query::default()
            },
            prefs.keep_index,
            prefs.low_memory,
            false,
            None,
        );
        Self {
            config,
            prefs,
            unread: message.or(unread),
            window,
            worker,
            album,
            #[cfg(not(windows))]
            fonts: design::find_fallback(),
        }
    }
}

/// What has files of programs left out of the list until something is typed,
/// unless that is turned off. See `Query::own`.
fn own(prefs: &preferences::Preferences, config: &Settings) -> Option<Arc<Vec<PathBuf>>> {
    prefs.calm_start.then(|| Arc::new(config.roots.clone()))
}

fn locations(config: &Settings) -> Vec<(String, Icon, PathBuf)> {
    let home = platform::home().map(|h| biteverything::index::real(&h));
    let mut list = Vec::new();
    for path in &config.roots {
        let (name, icon) = if Some(path) == home.as_ref() {
            ("Home".into(), Icon::Home)
        } else if let Some(name) = path.file_name() {
            (name.to_string_lossy().into_owned(), Icon::Folder)
        } else {
            // A whole volume, such as C:\ or /.
            let name = path.to_string_lossy();
            let short = name.trim_end_matches('\\');
            (
                if short.is_empty() { &name } else { short }.to_owned(),
                Icon::Drive,
            )
        };
        list.push((name, icon, path.clone()));
    }
    if let Some(user) = directories::UserDirs::new() {
        for (name, icon, path) in [
            ("Desktop", Icon::Desktop, user.desktop_dir()),
            ("Downloads", Icon::Download, user.download_dir()),
            ("Documents", Icon::Doc, user.document_dir()),
        ] {
            if let Some(p) = path
                && config.allows(p)
                && p.is_dir()
                && !config
                    .roots
                    .iter()
                    .any(|root| *root == biteverything::index::real(p))
            {
                list.push((name.into(), icon, p.to_owned()));
            }
        }
    }
    list
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        logo: &IconData,
        listener: Option<Listener>,
        early: Early,
    ) -> Self {
        let Early {
            config,
            prefs,
            unread,
            window,
            worker,
            album,
            #[cfg(not(windows))]
            fonts,
        } = early;
        let ctx = &cc.egui_ctx;
        trace(|| "window: made".into());
        let _ = window.set(ctx.clone());
        #[cfg(windows)]
        design::setup(ctx);
        #[cfg(not(windows))]
        design::setup(ctx, fonts);
        trace(|| "window: fonts and style set".into());
        #[cfg(unix)]
        let called = listener.map(|l| instance::serve(l, ctx.clone()));
        #[cfg(not(unix))]
        let called = listener.map(|()| Arc::new(AtomicBool::new(false)));
        #[cfg(windows)]
        {
            tray::install(cc);
            tray::keep(prefs.keep_running);
            tray::before_the_end(last(&worker, &album));
        }
        let query = Query::default();
        // An entry written by an older version starts without --background,
        // so bring it up to date.
        // In Flatpak the desktop's background portal keeps the entry.
        #[cfg(unix)]
        if prefs.startup && biteverything::share::flatpak().is_none() {
            let _ = preferences::startup(true);
        }
        prefs.apply_theme(ctx);
        let mut shortcut = preferences::Shortcut::new(ctx.clone());
        let hotkey = shortcut.set(&prefs.hotkey).err();
        let hotkey_live = hotkey.is_none() && !prefs.hotkey.is_empty();
        let message = unread.or(hotkey.as_deref().map(dialogs::shortcut_note));
        trace(|| "window: shortcut set".into());
        let opened = preferences::Preferences::opened()
            .filter(|_| prefs.remember_opened)
            .map(|file| Opened::load(&file));
        let brand = ctx.load_texture(
            "brand",
            ColorImage::from_rgba_unmultiplied(
                [logo.width as usize, logo.height as usize],
                &logo.rgba,
            ),
            TextureOptions::LINEAR,
        );
        let mut app = Self {
            options: prefs.clone(),
            prefs,
            shortcut,
            hotkey_live,
            hotkey_problem: hotkey,
            #[cfg(target_os = "linux")]
            quitting: false,
            #[cfg(target_os = "linux")]
            picking: None,
            quick: false,
            full_size: place::FULL,
            maximized: false,
            left: None,
            drag: vec![],
            initial: true,
            row_focus: false,
            called,
            home: platform::home(),
            locations: locations(&config),
            draft: config.clone(),
            config,
            dialog: None,
            launching: vec![],
            input: String::new(),
            excluding: String::new(),
            naming: String::new(),
            picturing: String::new(),
            error: String::new(),
            drives: Arc::default(),
            show_locations: 0,
            brand,
            window,
            worker,
            album,
            reading: Default::default(),
            asked: query.clone(),
            query,
            follow: Default::default(),
            opened: Arc::new(opened.unwrap_or_default()),
            keeper: None,
            offer: Default::default(),
            recent: Default::default(),
            results: Results::default(),
            longer: None,
            held: None,
            unread: None,
            loading: true,
            waiting: true,
            selected: 0,
            selection: Default::default(),
            clicks: Default::default(),
            all: false,
            renaming: None,
            held_back: None,
            renamed: None,
            confirm: false,
            focus: true,
            scroll: None,
            offset: 0.,
            messages: Default::default(),
            news: mpsc::channel(),
            previewing: None,
            preview_wanted: Arc::default(),
            preview_turns: turns::Turns::new(2),
            preview_next: None,
            usage: (
                Instant::now(),
                biteverything::usage().map_or(Duration::ZERO, |u| u.1),
                String::new(),
                USAGE,
            ),
            disk: None,
        };
        if let Some(message) = message {
            app.warn(message);
        }
        app.load_recent();
        if let Err(e) = app.read_pictures(true) {
            app.warn(e);
        }
        app
    }
    /// Start indexing again under the current settings. `fresh` discards
    /// the saved index, as Refresh does.
    fn restart(&mut self, fresh: bool) {
        self.locations = locations(&self.config);
        self.settle_scope();
        self.query.limit = PAGE;
        // The new indexer waits for the previous one before it reuses or
        // removes the saved index.
        let before = self.worker.stop();
        let (config, query) = (self.config.clone(), self.asking());
        let (keep, low) = (self.prefs.keep_index, self.prefs.low_memory);
        let (window, album) = (self.window.clone(), self.album.clone());
        self.worker = Worker::new(window, album, config, query, keep, low, fresh, before);
        #[cfg(windows)]
        tray::before_the_end(last(&self.worker, &self.album));
        self.forget_results();
    }

    /// Show nothing of what the indexer before had until the new one tells.
    fn forget_results(&mut self) {
        self.asked = self.query.clone();
        self.results = Results::default();
        // Duplicates are to be looked for anew, too.
        if let Some(disk) = &mut self.disk {
            disk.kept = None;
            if let Some(view) = &mut disk.duplicates {
                view.again();
            }
        }
        (self.longer, self.held, self.unread) = (None, None, None);
        self.unpick();
        self.scroll = Some(0.);
        self.loading = true;
        self.waiting = true;
        self.focus = true;
    }

    fn poll(&mut self) {
        if let Some(result) = self.worker.poll().or_else(|| self.held.take()) {
            // The rows found inside files would go with each letter and come
            // back once their files were looked at again. All of them are
            // among those on screen, so these wait for that, but not long.
            let left = self.longer.map(|at| SETTLE.saturating_sub(at.elapsed()));
            if result.partial && left.is_some_and(|l| !l.is_zero()) {
                self.held = Some(result);
                if let (Some(ctx), Some(left)) = (self.window.get(), left) {
                    ctx.request_repaint_after(left);
                }
                return;
            }
            (self.longer, self.held) = (None, None);
            // While a search inside files goes on, the top row stays chosen
            // unless the user picked it.
            let top = self.results.partial && self.selected == 0 && !self.row_focus;
            if self.selection.chosen() {
                self.follow(&result);
                // Picked from the list before a new search, and not in it.
                if self.waiting && self.selection.is_empty() {
                    self.unpick();
                }
            } else if !self.waiting && !top && self.selected < self.results.hits.len() {
                self.selected = result
                    .position(&self.results.path(self.selected))
                    .unwrap_or(0);
            } else {
                self.selected = 0;
            }
            if result.unread > 0 {
                self.unread = Some((result.unread, Instant::now()));
            } else if let (Some((_, at)), Some(ctx)) = (self.unread, self.window.get()) {
                ctx.request_repaint_after(CALM.saturating_sub(at.elapsed()));
            }
            self.results = result;
            self.loading = false;
            self.waiting = false;
            if self.all && !self.results.partial {
                self.pick_all();
            }
        }
    }

    /// Whether the index cannot tell yet what there is.
    fn first_scan(&self) -> bool {
        let snapshot = &self.results.snapshot;
        self.loading || (snapshot.scanning && !snapshot.restored)
    }

    /// How many files that came or changed are still to be read. Where one
    /// changes every second this stays, rather than come and go with each.
    fn unread(&self) -> usize {
        still_unread(self.results.unread, self.unread)
    }

    /// Start over with nothing picked and the first row next.
    fn unpick(&mut self) {
        self.selected = 0;
        self.selection.clear();
        self.all = false;
        self.renaming = None;
        self.renamed = None;
    }

    /// Search anew if what is asked for has changed, and wait a moment for
    /// the results, so that this very frame can show them.
    fn ask(&mut self) {
        self.switches();
        self.asked.limit = self.query.limit;
        if self.query == self.asked {
            return;
        }
        self.turn_recent();
        self.disk = None;
        self.row_focus = false;
        self.unpick();
        self.scroll = Some(0.);
        self.query.limit = PAGE;
        // A search far slower than a frame is not waited for: the letters
        // typed matter more then. Nor is the list of everything, which the
        // shortcut asks for while its window has yet to appear.
        let hopeful =
            !self.loading && !self.query.text.is_empty() && self.results.elapsed < WAIT * 4;
        let narrower = self.query.narrows(&self.asked) && self.query.sort == self.asked.sort;
        let kept = narrower && self.results.found_inside() > 0;
        // Several letters in a row do not add up to more.
        self.longer = match self.longer {
            since if self.waiting => since.filter(|_| kept),
            _ => kept.then(Instant::now),
        };
        (self.held, self.unread) = (None, None);
        self.asked = self.query.clone();
        self.waiting = true;
        self.worker.submit(self.asking());
        if hopeful {
            self.worker.wait(WAIT);
            self.poll();
        }
    }

    /// Ask for a longer page, near the end of this one.
    fn more(&mut self) {
        let shown = self.results.hits.len();
        if !self.waiting
            && !self.results.partial
            && self.query.limit <= shown
            && shown < self.results.total
        {
            self.query.limit = shown.saturating_mul(2);
            self.worker.submit(self.asking());
        }
    }

    /// Open these in turn, or show one in its folder. A disk that sleeps or
    /// has gone can take long to answer, so none is asked from here.
    fn launch(&mut self, ctx: &Context, paths: &[PathBuf], reveal: bool) {
        let done = |at: &Option<Instant>| at.is_some_and(|at| at.elapsed() >= TWICE);
        self.launching.retain(|l| !done(&l.2));
        let (mut new, mut slow) = (vec![], None);
        for path in paths {
            let known = |l: &&Launching| l.0 == *path && l.1 == reveal;
            match self.launching.iter().find(known) {
                Some((_, _, Some(_))) => {}
                Some(_) => slow = Some(path),
                None => {
                    self.launching.push((path.clone(), reveal, None));
                    new.push(path.clone());
                }
            }
        }
        if new.is_empty() {
            if let Some(path) = slow {
                self.notify(format!("Still opening {}", actions::quoted(path)));
            }
            return;
        }
        let (send, ctx) = (self.news.0.clone(), ctx.clone());
        let tell = move |path, result| {
            let _ = send.send(News::Launched(path, reveal, result));
            ctx.request_repaint();
        };
        std::thread::spawn(move || {
            for path in new {
                let (late, item) = (tell.clone(), path.clone());
                let failed = move |e: String| late(item, Err(e));
                let result = platform::launch(&path, reveal, failed);
                tell(path, result.map_err(|e| e.to_string()));
            }
        });
    }

    /// Take in what came of opening an item, or showing it in its folder.
    fn launched(&mut self, path: PathBuf, reveal: bool, result: Result<(), String>) {
        let at = |l: &Launching| l.0 == path && l.1 == reveal;
        if let Err(e) = result {
            // It can be tried again at once.
            self.launching.retain(|l| !at(l));
            let what = match (reveal, MAC) {
                (false, _) => "Could not open item.",
                (true, false) => "Could not show in folder.",
                (true, true) => "Could not show in Finder.",
            };
            return self.warn(format!("{what} {e}"));
        }
        if let Some(launching) = self.launching.iter_mut().find(|l| at(l)) {
            launching.2 = Some(Instant::now());
        }
        if !reveal {
            self.remember(&path);
            self.count_opening();
        }
    }

    /// Keep in mind that this was opened, so that it comes first.
    fn remember(&mut self, path: &Path) {
        if self.prefs.remember_opened
            && let Some(file) = preferences::Preferences::opened()
        {
            Arc::make_mut(&mut self.opened).add(path, biteverything::opened::now());
            self.keeper
                .get_or_insert_with(|| Keeper::new(file))
                .keep(self.opened.clone());
        }
    }

    /// Forget what was opened, here and in its file.
    fn forget_opened(&mut self) {
        if !self.opened.is_empty() {
            self.opened = Arc::default();
            self.worker.submit(self.asking());
        }
        // Waits for a write under way, which would bring the file back.
        self.keeper = None;
        if let Some(file) = preferences::Preferences::opened()
            && let Err(e) = std::fs::remove_file(file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.warn(format!("Could not forget opened items. {e}"));
        }
    }

    /// The query to search with: what is typed, and what was opened before.
    fn asking(&self) -> Query {
        Query {
            own: own(&self.prefs, &self.config),
            opened: (!self.opened.is_empty()).then(|| self.opened.clone()),
            ..self.query.clone()
        }
    }

    fn keyboard(&mut self, ctx: &Context) {
        let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        // Settings and Help tell of it, so it works there as well.
        #[cfg(target_os = "linux")]
        if key(Modifiers::COMMAND, Key::Q) {
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        #[cfg(windows)]
        if key(Modifiers::COMMAND, Key::Q) && !tray::quit() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        // Held down, Enter opens a file once, and does not agree to what the
        // dialog it brought up asks.
        ctx.input_mut(|i| i.events.retain(|e| !again(e)));
        if self.dialog.is_some() || Popup::is_any_open(ctx) {
            return;
        }
        // Whatever comes next, a key held back for the results is no longer
        // what the person is waiting for.
        if ctx.input(|i| i.events.iter().any(is_input)) {
            self.held_back = None;
        }
        // Everything typed goes into the name.
        if self.renaming.is_some() {
            if key(Modifiers::NONE, Key::Escape) {
                self.renaming = None;
            }
            return;
        }
        let editor = Id::new(if self.quick { "quick" } else { "search" });
        let early = self.typed_before(ctx, editor);
        self.recent_keys(ctx, editor, early);
        let cmd = Modifiers::COMMAND;
        if key(cmd, Key::B) && !self.quick {
            self.set_sidebar(!self.prefs.sidebar_expanded);
        }
        if key(cmd, Key::J) {
            self.switch_mode(ctx, !self.quick);
        }
        if key(cmd, Key::D) {
            self.bookmark();
        }
        if key(cmd, Key::U) {
            let row = (self.row_focus && self.selected < self.results.hits.len())
                .then(|| self.results.row(self.selected).1.kind());
            let at = match row {
                Some(Kind::Folder) => Some(self.results.path(self.selected)),
                _ => self.query.scope.clone(),
            };
            if self.disk.is_none() {
                self.show_usage(ctx, at);
            } else {
                self.close_usage();
            }
        }
        if self.disk.is_none() && key(Modifiers::NONE, Key::F3)
            || (self.row_focus && key(Modifiers::NONE, Key::Space))
        {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e,Event::Text(t) if t==" ")));
            self.key_action(ctx, Action::Preview, early);
        }
        if key(cmd, Key::K) || key(cmd, Key::F) {
            self.focus = true;
            self.row_focus = false;
            self.open_recent();
        }
        if key(cmd, Key::R) {
            self.restart(true)
        }
        if key(cmd, Key::Comma) {
            self.settings(ctx);
        }
        if key(Modifiers::NONE, Key::F1) {
            self.dialog = Some(Dialog::Help)
        }
        if self.disk.is_some() {
            return self.usage_keys(ctx);
        }
        // The quick window shows no switches, only what they are set to.
        if !self.quick {
            if key(cmd, Key::I) {
                self.switch_inside();
            }
            if key(cmd, Key::P) {
                self.switch_pictures(ctx);
            }
        }
        if key(Modifiers::NONE, Key::Escape) {
            if self.quick {
                if MAC {
                    HIDDEN.store(true, Ordering::Release);
                }
                self.leave_recent();
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                return;
            }
            if std::mem::take(&mut self.all) | self.many() {
                self.selection.clear();
                return;
            }
            if self.query.text.is_empty() {
                self.query.scope = None;
                self.query.kind = None;
            }
            self.query.text.clear();
            self.focus = true;
            self.row_focus = false;
        }
        if actions::path_key(ctx) {
            self.key_action(ctx, Action::Copy, early)
        }
        if key(cmd, Key::E) {
            self.export(ctx);
        }
        // What is typed after a click on a row or in a dialog is a search.
        let typed = ctx.input(|i| {
            let back = !self.row_focus && i.key_pressed(Key::Backspace);
            back || i.events.iter().any(|e| matches!(e, Event::Text(_)))
        });
        if typed && ctx.memory(|m| m.focused().is_none()) {
            self.row_focus = false;
            ctx.memory_mut(|m| m.request_focus(editor));
        }
        if ctx.memory(|m| m.focused().is_some_and(|id| id != editor)) && !self.row_focus {
            return;
        }
        self.file_keys(ctx, early);
        // In one frame Enter can come after the arrow that chose its row.
        const ARROWS: [Key; 4] = [Key::ArrowDown, Key::ArrowUp, Key::PageDown, Key::PageUp];
        let (enter, arrow) = ctx.input(|i| (pressed(i, &[Key::Enter]), pressed(i, &ARROWS)));
        let arrow_first = arrow.is_some() && arrow < enter;
        if arrow_first {
            self.arrows(ctx);
        }
        // A Mac also takes Cmd Return to show in Finder and Cmd O to open,
        // as Spotlight and Finder do.
        let reveal = (MAC && key(cmd, Key::Enter)) || key(Modifiers::SHIFT, Key::Enter);
        let open = !reveal && ((MAC && key(cmd, Key::O)) || key(Modifiers::NONE, Key::Enter));
        // The row such an arrow was for is not there yet.
        if (reveal || open) && !(early && arrow_first) {
            self.key_action(
                ctx,
                if reveal { Action::Reveal } else { Action::Open },
                early,
            )
        }
        self.arrows(ctx);
    }

    /// Whether letters came in this frame that the search box has yet to take,
    /// before a key that acts on a file. The results on show are not those the
    /// key is for.
    fn typed_before(&self, ctx: &Context, editor: Id) -> bool {
        let focused = ctx.memory(|m| m.focused());
        if focused.is_some_and(|id| id != editor) || self.disk.is_some() {
            return false;
        }
        ctx.input(|i| {
            let typed = i.events.iter().position(|e| match e {
                Event::Text(text) => !(self.row_focus && text == " "),
                Event::Paste(_) | Event::Cut | Event::Ime(ImeEvent::Commit(_)) => true,
                Event::Key {
                    key, pressed: true, ..
                } => match key {
                    Key::Backspace => focused.is_some() || !self.row_focus,
                    Key::Delete => focused.is_some() && !self.row_focus,
                    _ => false,
                },
                _ => false,
            });
            let acts = i.events.iter().position(|e| match e {
                Event::Copy => true,
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => match key {
                    Key::Enter | Key::F2 | Key::F3 => true,
                    // Letters of their own otherwise.
                    Key::C | Key::O => modifiers.command,
                    _ => false,
                },
                _ => false,
            });
            typed.is_some_and(|typed| acts.is_none_or(|acts| typed < acts))
        })
    }

    /// Do what a key asks for, or once the results it is for are there.
    fn key_action(&mut self, ctx: &Context, action: Action, early: bool) {
        if early || (self.waiting && !self.query.text.is_empty()) {
            self.held_back = Some((action, Instant::now()));
        } else {
            self.action(ctx, action);
        }
    }

    /// Do what a key was held back for, now that the results may be there.
    fn catch_up(&mut self, ctx: &Context) {
        let Some((action, at)) = self.held_back.take() else {
            return;
        };
        let elsewhere = self.dialog.is_some() || self.disk.is_some() || self.renaming.is_some();
        if elsewhere || at.elapsed() > HOLD {
            return;
        }
        if self.waiting {
            self.held_back = Some((action, at));
        } else if !self.results.loose {
            // Nobody has seen yet that these are only close matches.
            self.action(ctx, action);
        }
    }

    fn arrows(&mut self, ctx: &Context) {
        let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        let (row, height) = self.rows_shown(ctx);
        let step = (height / row).floor() as isize;
        for (code, delta) in [
            (Key::ArrowDown, 1),
            (Key::ArrowUp, -1),
            (Key::PageDown, step),
            (Key::PageUp, -step),
        ] {
            let reach = key(Modifiers::SHIFT, code);
            if reach || key(Modifiers::NONE, code) {
                self.step(delta, reach);
                self.show_row(ctx);
            }
        }
    }

    /// Height of a row, and of all that are on screen at once.
    fn rows_shown(&self, ctx: &Context) -> (f32, f32) {
        let all = ctx.screen_rect().height();
        if self.quick {
            (ROW, all - 120. - self.quick_top())
        } else {
            (TABLE_ROW, all - self.table_top() - 42. - self.bar_height())
        }
    }

    /// Scroll so that the row the arrow keys are at is on screen.
    fn show_row(&mut self, ctx: &Context) {
        let (row, height) = self.rows_shown(ctx);
        let top = self.selected as f32 * row;
        if top < self.offset {
            self.scroll = Some(top)
        } else if top + row > self.offset + height {
            self.scroll = Some(top + row - height)
        }
    }

    fn table_top(&self) -> f32 {
        if self.prefs.sidebar_expanded {
            return 156. + self.note_height();
        }
        let chips = self.query.kind.is_some() || self.query.scope.is_some();
        (if chips { 130. } else { 96. }) + self.note_height()
    }

    /// What was searched for instead of what was typed, if it was, as there
    /// is room for it and whole.
    fn corrected(&self) -> Option<[String; 2]> {
        let changed = self.results.corrected.as_ref()?;
        let (typed, shown) = (&changed.typed, &changed.shown);
        let whole = [typed, shown].map(|text| format!("“{text}”"));
        let line =
            |[typed, shown]: [String; 2]| format!("No matches for {typed}. Showing {shown}.");
        Some([actions::apart(typed, shown), whole].map(line))
    }

    // The room a message takes under the search box. Above the heading beside
    // an open sidebar there is some already.
    fn note_height(&self) -> f32 {
        let results = &self.results;
        let problem = results.problem.is_some() && !self.quick;
        if !problem && results.corrected.is_none() {
            0.
        } else if self.quick || !self.prefs.sidebar_expanded {
            22.
        } else {
            14.
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, w: f32) {
        let p = ui.painter().clone();
        let compact = !self.prefs.sidebar_expanded;
        let x = self.sidebar_width() + if compact { 16. } else { 24. };
        // Room for two more buttons, where they are not below the box.
        let above = compact && self.disk.is_none();
        let bar = rect(x, 18., w - x - if above { 180. } else { 104. }, 42.);
        let id = Id::new("search");
        let focused = ui.memory(|m| m.has_focus(id)) || self.focus;
        p.rect_filled(bar, 11, surface());
        if focused {
            p.rect_stroke(
                bar.expand(2.),
                12,
                Stroke::new(3_f32, rgb(0xe1eeff)),
                StrokeKind::Inside,
            );
        }
        p.rect_stroke(
            bar,
            10,
            Stroke::new(
                1_f32,
                if focused {
                    rgb(0x609ffc)
                } else {
                    rgb(0xcfd6e0)
                },
            ),
            StrokeKind::Inside,
        );
        symbol(
            &p,
            pos2(x + 21., 39.),
            20.,
            if focused { blue() } else { muted() },
            Icon::Search,
        );
        let edit = rect(x + 39., 19., bar.width() - 110., 40.);
        let resp = ui.put(
            edit,
            TextEdit::singleline(&mut self.query.text)
                .id(id)
                .frame(false)
                .margin(0)
                .vertical_align(Align::Center)
                .desired_width(edit.width())
                .font(FontId::proportional(16.))
                .hint_text(RichText::new("Search files and folders").color(muted())),
        );
        ui.ctx()
            .accesskit_node_builder(resp.id, |n| n.set_label("Search files and folders"));
        self.ask();
        if self.focus {
            recent::keys_to(ui.ctx(), id);
            if let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
                let cursor = eframe::egui::text::CCursorRange::two(
                    eframe::egui::text::CCursor::new(0),
                    eframe::egui::text::CCursor::new(self.query.text.chars().count()),
                );
                state.cursor.set_char_range(Some(cursor));
                state.store(ui.ctx(), id);
            }
            self.focus = false;
        }
        if self.query.text.is_empty() {
            let key = rect(bar.right() - 62., 28., 52., 22.);
            p.rect_filled(key, 5, hover());
            p.rect_stroke(key, 5, Stroke::new(1_f32, line()), StrokeKind::Inside);
            p.text(
                key.center(),
                Align2::CENTER_CENTER,
                format!("{MOD} K"),
                FontId::proportional(11.),
                muted(),
            );
        } else if icon_button(
            ui,
            rect(bar.right() - 36., 24., 30., 30.),
            Icon::Close,
            "Clear search",
        )
        .clicked()
        {
            self.query.text.clear();
            self.focus = true;
            self.open_recent();
        }
        self.recent_list(ui, &resp, bar);
        if icon_button(
            ui,
            rect(w - 91., 23., 32., 32.),
            Icon::Refresh,
            "Rebuild index",
        )
        .clicked()
        {
            self.restart(true);
        }
        if icon_button(
            ui,
            rect(w - 53., 23., 32., 32.),
            Icon::Help,
            "Search tips and shortcuts",
        )
        .clicked()
        {
            self.dialog = Some(Dialog::Help)
        }
        // The view has a heading of its own.
        if self.disk.is_some() {
            return;
        }
        let line = rect(x + 2., 63., w - x - 26., 20.);
        if let Some(problem) = &self.results.problem {
            note(ui, line, [problem, problem], warning());
        } else if let Some([short, whole]) = self.corrected() {
            note(ui, line, [&short, &whole], ink());
        }
        // Everything below makes room for the line.
        let y = 98. + self.note_height();
        let mut start = x;
        let kind = LIBRARY
            .iter()
            .find(|t| self.query.kind.is_some() && t.2 == self.query.kind)
            .filter(|_| compact || !self.query.text.is_empty());
        let both = kind.is_some() && self.query.scope.is_some();
        if !compact {
            let title = if self.results.loose && !self.query.text.is_empty() {
                "Close matches"
            } else if !self.query.text.is_empty() && both && w < 920. {
                // The names of both filters need the room.
                "Results"
            } else if !self.query.text.is_empty() {
                "Search results"
            } else {
                LIBRARY.iter().find(|t| t.2 == self.query.kind).unwrap().0
            };
            let title_rect = p.text(pos2(x, y), Align2::LEFT_CENTER, title, bold(23.), ink());
            let count = if self.loading {
                "…".into()
            } else {
                number(self.results.total)
            };
            let galley = p.layout_no_wrap(count, bold(12.), muted());
            let badge = rect(
                title_rect.right() + 10.,
                y - 11.,
                galley.size().x + 16.,
                22.,
            );
            p.rect_filled(badge, 11, hover());
            p.galley(badge.center() - galley.size() / 2., galley, muted());
            start = badge.right() + 12.;
        }
        let cy = if compact { y - 16. } else { y };
        let chips = w - if compact { 154. } else { 192. };
        if let Some((name, ..)) = kind {
            let end = if both {
                start + (chips - start - 6.) / 2.
            } else {
                chips
            };
            if chip(ui, &mut start, name, None, end, cy) {
                self.query.kind = None;
            }
        }
        if let Some(path) = &self.query.scope {
            let (name, whole) = (self.place_name(path), path.display().to_string());
            if chip(ui, &mut start, &name, Some(&whole), chips, cy) {
                self.query.scope = None;
            }
        }
        let export = if compact {
            rect(w - 167., 23., 32., 32.)
        } else {
            rect(w - 187., y - 16., 32., 32.)
        };
        // In the row above it keeps its place while there is nothing yet.
        if (compact || self.results.total > 0)
            && icon_button(ui, export, Icon::Download, "Export all results").clicked()
        {
            self.export(ui.ctx());
        }
        let sort = if compact {
            rect(w - 129., 23., 32., 32.)
        } else {
            rect(w - 151., y - 16., 130., 32.)
        };
        let resp = ui
            .interact(sort, Id::new("sort"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() {
            p.rect_filled(sort, 7, hover());
        }
        let sort_name = match self.query.sort {
            Sort::Best if self.query.text.is_empty() => "Newest first",
            Sort::Best => "Best match",
            Sort::Modified => "Modified",
            Sort::Name => "Name",
            Sort::Location => "Location",
            Sort::Size => "Size",
        };
        accessible(ui, &resp, &format!("Sort by {sort_name}"), None);
        if compact {
            symbol(&p, sort.center(), 19., muted(), Icon::Sort);
            resp.clone().on_hover_text(format!("Sort by {sort_name}"));
        } else {
            symbol(&p, pos2(sort.left() + 14., y), 17., muted(), Icon::Sort);
            label(
                &p,
                pos2(sort.left() + 30., y),
                sort_name,
                FontId::proportional(13.),
                text_color(),
            );
            symbol(&p, pos2(sort.right() - 11., y), 14., muted(), Icon::Down);
        }
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(145.);
            for (sort, desc, name) in SORTS {
                if ui
                    .selectable_label(
                        self.query.sort == sort && self.query.descending == desc,
                        name,
                    )
                    .clicked()
                {
                    self.query.sort = sort;
                    self.query.descending = desc;
                    ui.close();
                }
            }
        });
    }
}

/// Where among what came in this frame the first of these keys was pressed.
fn pressed(input: &InputState, keys: &[Key]) -> Option<usize> {
    let mut events = input.events.iter();
    events.position(|e| matches!(e, Event::Key { key, pressed: true, .. } if keys.contains(key)))
}

/// Whether the system took a drag. The crate that asks it ends in a panic for
/// a file the system knows nothing of, which may be one on a network drive.
#[cfg(any(windows, target_os = "macos", test))]
fn went<E>(drag: impl FnOnce() -> Result<(), E>) -> bool {
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(drag));
    matches!(done, Ok(Ok(())))
}

#[test]
fn a_drag_that_is_refused_does_not_end_the_app() {
    assert!(went(|| Ok::<(), ()>(())));
    assert!(!went(|| Err(())));
    assert!(!went(|| -> Result<(), ()> { panic!() }));
}

/// Whether this is Enter held down, or on a Mac the O of Cmd O.
fn again(event: &Event) -> bool {
    matches!(
        event,
        Event::Key {
            key: Key::Enter | Key::O,
            repeat: true,
            ..
        }
    )
}

/// Whether someone typed or clicked, and not only moved the pointer.
fn is_input(event: &Event) -> bool {
    match event {
        Event::Key { pressed, .. } | Event::PointerButton { pressed, .. } => *pressed,
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Copy | Event::Ime(_) => true,
        _ => false,
    }
}

/// Whether putting the window out of sight minimizes it. Wayland cannot hide
/// a window, and the macOS Dock brings back a minimized one with a click.
fn minimizes() -> bool {
    cfg!(target_os = "macos")
        || cfg!(target_os = "linux")
            && (std::env::var_os("WAYLAND_DISPLAY").is_some()
                || std::env::var_os("WAYLAND_SOCKET").is_some())
}

/// Whether the person has minimized the window. On a Mac egui looks only when
/// it makes the window and believes ever after that it is as the app last
/// asked. One brought back from the Dock would pass for minimized for good,
/// so there `HIDDEN` alone says it.
fn minimized(ctx: &Context) -> bool {
    !MAC && ctx.input(|i| i.viewport().minimized == Some(true))
}

/// Whether the window is.
fn maximized(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().maximized == Some(true))
}

/// Whether nobody can see the window.
fn out_of_sight(ctx: &Context) -> bool {
    let away = HIDDEN.load(Ordering::Acquire) || minimized(ctx);
    #[cfg(windows)]
    let away = away || tray::hidden();
    away
}

/// Put the window out of sight while the app keeps running.
#[cfg(unix)]
fn hide(ctx: &Context) {
    HIDDEN.store(true, Ordering::Release);
    if minimizes() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    } else {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }
}

// Why nothing was searched for, or what was instead, on one line, whole when
// pointed at.
fn note(ui: &Ui, r: Rect, [text, whole]: [&str; 2], color: Color32) {
    clipped(
        ui.painter(),
        r.left_center(),
        r.width(),
        text,
        FontId::proportional(13.),
        color,
    );
    let resp = ui.interact(r, Id::new("search-problem"), Sense::hover());
    accessible(ui, &resp, whole, None);
    resp.on_hover_text(whole);
}

/// What the search is limited to, at `x` and not beyond `max`. The name of a
/// folder gets more room, and its `whole` path when pointed at. Returns whether
/// it is to be removed.
fn chip(ui: &mut Ui, x: &mut f32, name: &str, whole: Option<&str>, max: f32, y: f32) -> bool {
    let words = |ui: &Ui| {
        let text = ui.painter().layout_no_wrap(name.into(), bold(12.), blue());
        text.size().x + 31.
    };
    let most = whole.map_or(114., |_| words(ui).clamp(114., 220.));
    let width = (max - *x).min(most);
    if width < 48. {
        return false;
    }
    let r = rect(*x, y - 12., width, 24.);
    *x += width + 6.;
    ui.painter().rect_filled(r, 7, select());
    clipped(
        ui.painter(),
        pos2(r.left() + 8., y),
        width - 30.,
        name,
        bold(12.),
        blue(),
    );
    symbol(
        ui.painter(),
        pos2(r.right() - 12., y),
        12.,
        blue(),
        Icon::Close,
    );
    let resp = ui
        .interact(
            r,
            ui.make_persistent_id(("chip", r.left() as i32)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    accessible(ui, &resp, &format!("Remove {name} filter"), None);
    let clicked = resp.clicked();
    if let Some(whole) = whole {
        ui.ctx()
            .accesskit_node_builder(resp.id, |n| n.set_description(whole));
        resp.on_hover_text(whole);
    }
    clicked
}

/// What is saved where Windows ends the app without a word to the window
/// loop, as it does at sign-out.
#[cfg(windows)]
fn last(worker: &Worker, album: &Arc<Album>) -> impl FnOnce() + Send + use<> {
    // Windows gives an app about 5 seconds at sign-out.
    const MOST: Duration = Duration::from_secs(4);
    let (finish, album) = (worker.finisher(), album.clone());
    move || {
        within(
            MOST,
            vec![Box::new(finish), Box::new(move || drop(album.set(None)))],
        );
    }
}

/// Do all of `jobs` at once, but wait for no longer than `most`. The indexer
/// ends only when every location has answered, long after the index is saved
/// where one is a share that is gone. Returns whether all were done.
#[cfg(any(windows, test))]
fn within(most: Duration, jobs: Vec<Box<dyn FnOnce() + Send>>) -> bool {
    let until = Instant::now() + most;
    let (done, all) = std::sync::mpsc::channel();
    let count = jobs.len();
    for job in jobs {
        let done = done.clone();
        std::thread::spawn(move || {
            job();
            let _ = done.send(());
        });
    }
    (0..count).all(|_| {
        let left = until.saturating_duration_since(Instant::now());
        all.recv_timeout(left).is_ok()
    })
}

#[test]
fn the_end_waits_for_what_is_saved_but_not_for_a_dead_share() {
    let saved = Arc::new(AtomicBool::new(false));
    let save = saved.clone();
    let (gone, share) = std::sync::mpsc::channel::<()>();
    let began = Instant::now();
    let all = within(
        Duration::from_millis(300),
        vec![
            Box::new(move || _ = share.recv()),
            Box::new(move || save.store(true, Ordering::Release)),
        ],
    );
    assert!(!all && saved.load(Ordering::Acquire));
    assert!(began.elapsed() < Duration::from_secs(20));
    drop(gone);
    let slow = || std::thread::sleep(Duration::from_millis(50));
    assert!(within(Duration::from_secs(60), vec![Box::new(slow)]));
}

impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.keeper = None;
        self.finish_recent();
        self.follow.finish();
        self.worker.finish();
        drop(self.album.set(None));
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        trace(|| {
            let typed = ctx.input(|i| {
                i.events
                    .iter()
                    .filter(|e| matches!(e, Event::Text(_) | Event::Key { pressed: true, .. }))
                    .count()
            });
            format!(
                "window: frame {} begins, {typed} keys, because {:?}",
                ctx.cumulative_pass_nr(),
                ctx.repaint_causes()
            )
        });
        // A new name is known before the results that have it come in.
        self.hear();
        self.hear_preview(ctx);
        self.poll();
        self.follow_moves();
        palette(ctx.theme() == Theme::Dark);
        let called = self
            .called
            .as_ref()
            .is_some_and(|c| c.swap(false, Ordering::AcqRel));
        let called = self.shortcut.take()
            || called
            || (self.initial && std::env::args_os().any(|a| a == "--quick"));
        // One called back from out of sight may no longer be as it was.
        if !called || self.initial {
            self.measure(ctx);
        }
        if called {
            // The window may have been hidden by closing it or by
            // --background, and the Linux shortcut only restores it.
            #[cfg(target_os = "linux")]
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            HIDDEN.store(false, Ordering::Release);
            self.dialog = None;
            self.held_back = None;
            self.query = Query::default();
            self.switch_mode(ctx, true);
        }
        #[cfg(windows)]
        if self.initial && tray::active() && tray::quiet() {
            tray::put_away();
        }
        // A minimized window can come back without the app's doing, and then
        // takes the focus. One hidden on X11 is only ever shown by the app,
        // and may yet be told of a focus and a pointer it has already lost.
        let back = ctx.input(|i| {
            i.events.iter().any(|e| match e {
                Event::PointerButton { pressed: true, .. } => true,
                Event::WindowFocused(true) => minimizes(),
                _ => false,
            })
        });
        if back {
            HIDDEN.store(false, Ordering::Release);
        }
        // Started at sign-in. The index builds while the window stays out of sight.
        #[cfg(unix)]
        if self.initial && std::env::args_os().any(|a| a == "--background") {
            hide(ctx);
        }
        #[cfg(target_os = "linux")]
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.prefs.keep_running
            && self.hotkey_live
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = None;
            hide(ctx);
        }
        // The first frame comes before a start out of sight has taken effect.
        let first = std::mem::take(&mut self.initial);
        let away = out_of_sight(ctx);
        self.worker.show(!away);
        self.worker.show_whole(self.disk.is_some());
        if away {
            self.leave_recent();
        }
        self.begin_offer(ctx, !away && !first);
        // Moving in the text typed gives the keys back to the search box.
        let typing = [
            Key::Tab,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Home,
            Key::End,
        ];
        if self.focus
            || ctx.input(|i| i.pointer.any_pressed() || typing.iter().any(|k| i.key_pressed(*k)))
        {
            self.row_focus = false;
        }
        self.keyboard(ctx);
        CentralPanel::default()
            .frame(Frame::NONE.fill(surface()))
            .show(ctx, |ui| {
                let (w, h) = (ui.max_rect().width(), ui.max_rect().height());
                if self.quick {
                    self.quick_panel(ui)
                } else {
                    self.sidebar(ui, h);
                    self.toolbar(ui, w);
                    self.ask();
                    if self.disk.is_some() {
                        self.usage_view(ui, w, h);
                    } else {
                        self.table(ui, w, h);
                        self.selection_bar(ui, w, h);
                        self.offer_bar(ui, w, h);
                    }
                    self.footer(ui, w, h);
                }
                let status = ui.interact(
                    Rect::from_min_size(pos2(0., h - 32.), vec2(1., 1.)),
                    Id::new("results-status"),
                    Sense::hover(),
                );
                ctx.accesskit_node_builder(status.id, |n| {
                    n.set_role(accesskit::Role::Status);
                    n.set_live(accesskit::Live::Polite);
                    let kind = if self.results.loose {
                        "close matches"
                    } else {
                        "results"
                    };
                    let mut label = match &self.results.problem {
                        Some(problem) => problem.clone(),
                        None => quick::counted(self.results.total, kind),
                    };
                    if let Some([_, whole]) = self.corrected() {
                        label = format!("{whole} {label}");
                    }
                    if self.results.hits.is_empty()
                        && let Some((_, why)) = self.scope_says()
                    {
                        label = format!("{label}. {why}");
                    }
                    if self.results.found_inside() > 0 {
                        let inside = self.results.found_inside();
                        label.push_str(&format!(", {inside} of them by what is inside"));
                    }
                    if self.unread() > 0 {
                        label.push_str(", files still to read");
                    }
                    if self.results.left_out {
                        label.push_str(&format!(", {}", footer::LEFT_OUT));
                    }
                    if self.selection.len() > 1 {
                        label.push_str(&format!(", {}", self.picked_text()));
                    } else if self.selected < self.results.hits.len()
                        && !(self.selection.chosen() && self.selection.is_empty())
                    {
                        let (d, e) = self.results.row(self.selected);
                        label.push_str(&format!(", selected {}", d.name(e)));
                    }
                    n.set_label(label);
                });
                // A filter chosen below the search box.
                self.ask();
                self.catch_up(ctx);
                if !away {
                    self.hold_recent(ctx);
                }

                // The window cannot be seen when the app starts at sign-in.
                self.messages(ui, w, h, !away && !first);
            });
        self.dialogs(ctx);
        self.clicks.settle(ctx);
        self.settle_rename(ctx);
        if let Some(disk) = &mut self.disk {
            disk.settle(ctx);
        }
        let dragged = std::mem::take(&mut self.drag);
        if !dragged.is_empty() {
            #[cfg(any(windows, target_os = "macos"))]
            if !went(|| {
                drag::start_drag(
                    _frame,
                    drag::DragItem::Files(dragged),
                    drag::Image::Raw(include_bytes!("../assets/window.png").to_vec()),
                    |_, _| {},
                    Default::default(),
                )
            }) {
                self.warn("Drag unavailable")
            }
            #[cfg(target_os = "linux")]
            if let Ok(mut child) = std::process::Command::new("dragon-drop")
                // One thing to drag, whatever the number of files.
                .args(["--and-exit", "--all"])
                .args(dragged)
                .spawn()
            {
                std::thread::spawn(move || child.wait());
            } else {
                // The Flatpak sandbox cannot run a dragon-drop installed on
                // the computer.
                self.warn(if biteverything::share::flatpak().is_some() {
                    "Drag is not available in the Flatpak version"
                } else {
                    "Install dragon-drop for drag support"
                })
            }
        }
        trace(|| {
            format!(
                "window: frame laid out, {} of {} results for {:?}",
                self.results.hits.len(),
                self.results.total,
                self.query.text
            )
        });
    }
}

fn main() -> eframe::Result {
    // Started by the app itself, as the program that reads pictures for it.
    // Before everything else, as that one has no window, settings or index.
    #[cfg(any(windows, target_os = "linux"))]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == biteverything::photo::ASK)
    {
        biteverything::photo::serve(std::env::args_os().skip(2));
    }
    #[cfg(any(windows, target_os = "macos"))]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == biteverything::pictures::ASK)
    {
        biteverything::pictures::serve();
    }
    trace(|| "window: program began".into());
    #[cfg(windows)]
    if !tray::claim() {
        return Ok(());
    }
    #[cfg(unix)]
    let Some(listener) = instance::claim() else {
        return Ok(());
    };
    #[cfg(not(unix))]
    let listener: Option<Listener> = None;
    let early = Early::begin();
    #[cfg(windows)]
    {
        tray::begin();
        trace(|| format!("window: stays in the tray: {}", tray::quiet()));
    }
    // Share a single decoded 128px icon between the window and sidebar.
    let icon = Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/window.png")).unwrap(),
    );
    let viewport = ViewportBuilder::default();
    // Wayland matches the window to packaging/biteverything.desktop by
    // this, or in Flatpak to the desktop file named after the app id.
    #[cfg(target_os = "linux")]
    let viewport = viewport
        .with_app_id(biteverything::share::flatpak().unwrap_or_else(|| "biteverything".into()));
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_icon(icon.clone())
            .with_inner_size(place::FULL)
            .with_min_inner_size(place::SMALLEST),
        centered: true,
        window_builder: Some(Box::new(place::first)),
        ..Default::default()
    };
    let result = eframe::run_native(
        "BitEverything",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, &icon, listener, early)))),
    );
    #[cfg(unix)]
    instance::release();
    result
}
