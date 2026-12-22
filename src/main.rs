#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod design;
mod dialogs;
mod excludes;
mod export;
#[cfg(unix)]
mod instance;
mod paste;
mod platform;
mod preferences;
mod quick;
mod rename;
mod selection;
mod shell;
mod sidebar;
mod table;
mod trash;
#[cfg(windows)]
mod tray;
mod usage;
mod worker;

use biteverything::{
    index::{Kind, Settings, trace},
    opened::{Keeper, Opened},
    search::{PAGE, Query, Results, Sort},
};
use design::*;
use eframe::egui::*;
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
use worker::Worker;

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

enum Dialog {
    Preview(PathBuf, String),
    Help,
    Settings,
    Open(Vec<PathBuf>),
    // And whether there are folders among them.
    Trash(Vec<PathBuf>, bool),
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
    Usage,
}

struct App {
    prefs: preferences::Preferences,
    options: preferences::Preferences,
    shortcut: preferences::Shortcut,
    // Whether the global shortcut took. Closing keeps the app running on
    // Linux only while it did, so there is a way back to the window.
    hotkey_live: bool,
    // Set by Ctrl Q, which quits even when closing would only hide.
    #[cfg(target_os = "linux")]
    quitting: bool,
    // A folder dialog open on another thread, and whether it is for an exclusion.
    #[cfg(target_os = "linux")]
    picking: Option<(bool, dialogs::Picked)>,
    quick: bool,
    full_size: Vec2,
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
    // A folder typed in to be excluded, and a name.
    excluding: String,
    naming: String,
    dialog: Option<Dialog>,
    error: String,
    // Filled in from another thread each time Settings opens.
    drives: Arc<Mutex<Vec<PathBuf>>>,
    brand: TextureHandle,
    locations: Vec<(String, Icon, PathBuf)>,
    window: Arc<OnceLock<Context>>,
    worker: Worker,
    query: Query,
    // The query last handed to the worker.
    asked: Query,
    // What was opened from here, while that is remembered, and its file's
    // writer once there was something to write.
    opened: Arc<Opened>,
    keeper: Option<Keeper>,
    results: Results,
    loading: bool,
    waiting: bool,
    // The row the arrow keys go on from.
    selected: usize,
    selection: selection::Selection,
    clicks: actions::Clicks,
    // Every match is to be picked once they are all here.
    all: bool,
    renaming: Option<actions::Renaming>,
    // What a file was called and is now, until the index has it.
    renamed: Option<(PathBuf, PathBuf)>,
    // A dialog just opened, whose button Enter is to press.
    confirm: bool,
    focus: bool,
    scroll: Option<f32>,
    offset: f32,
    toast: Option<(String, Instant)>,
    // What came of something done away from the window, such as why an item
    // could not be opened.
    failed: (mpsc::Sender<String>, mpsc::Receiver<String>),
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
    #[cfg(not(windows))]
    fonts: design::Fallback,
}

impl Early {
    fn begin() -> Self {
        let (config, message) = platform::load();
        let (prefs, unread) = preferences::Preferences::load();
        let window = Arc::new(OnceLock::new());
        let worker = Worker::new(
            window.clone(),
            config.clone(),
            Query::default(),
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
            #[cfg(not(windows))]
            fonts: design::find_fallback(),
        }
    }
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
        tray::install(cc);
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
        let message = unread.or(hotkey);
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
        Self {
            options: prefs.clone(),
            prefs,
            shortcut,
            hotkey_live,
            #[cfg(target_os = "linux")]
            quitting: false,
            #[cfg(target_os = "linux")]
            picking: None,
            quick: false,
            full_size: vec2(1080., 720.),
            drag: vec![],
            initial: true,
            row_focus: false,
            called,
            home: platform::home(),
            locations: locations(&config),
            draft: config.clone(),
            config,
            dialog: None,
            input: String::new(),
            excluding: String::new(),
            naming: String::new(),
            error: String::new(),
            drives: Arc::default(),
            brand,
            window,
            worker,
            asked: query.clone(),
            query,
            opened: Arc::new(opened.unwrap_or_default()),
            keeper: None,
            results: Results::default(),
            loading: true,
            waiting: true,
            selected: 0,
            selection: Default::default(),
            clicks: Default::default(),
            all: false,
            renaming: None,
            renamed: None,
            confirm: false,
            focus: true,
            scroll: None,
            offset: 0.,
            toast: message.map(|s| (s, Instant::now())),
            failed: mpsc::channel(),
            usage: (
                Instant::now(),
                biteverything::usage().map_or(Duration::ZERO, |u| u.1),
                String::new(),
                USAGE,
            ),
            disk: None,
        }
    }
    /// Start indexing again under the current settings. `fresh` discards
    /// the saved index, as Refresh does.
    fn restart(&mut self, fresh: bool) {
        self.locations = locations(&self.config);
        if self
            .query
            .scope
            .as_ref()
            .is_some_and(|p| !self.locations.iter().any(|(_, _, v)| v == p))
        {
            self.query.scope = None;
        }
        self.query.limit = PAGE;
        // The new indexer waits for the previous one before it reuses or
        // removes the saved index.
        let before = self.worker.stop();
        let (config, query) = (self.config.clone(), self.asking());
        let (keep, low) = (self.prefs.keep_index, self.prefs.low_memory);
        self.worker = Worker::new(self.window.clone(), config, query, keep, low, fresh, before);
        self.asked = self.query.clone();
        self.results = Results::default();
        self.unpick();
        self.scroll = Some(0.);
        self.loading = true;
        self.waiting = true;
        self.focus = true;
    }

    fn poll(&mut self) {
        if let Some(result) = self.worker.poll() {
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
            self.results = result;
            self.loading = false;
            self.waiting = false;
            if self.all {
                self.pick_all();
            }
        }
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
        self.asked.limit = self.query.limit;
        if self.query == self.asked {
            return;
        }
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

    fn notify(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    fn launch(&mut self, ctx: &Context, path: &Path, reveal: bool) {
        let what = match (reveal, MAC) {
            (false, _) => "Could not open item.",
            (true, false) => "Could not show in folder.",
            (true, true) => "Could not show in Finder.",
        };
        let (send, ctx) = (self.failed.0.clone(), ctx.clone());
        let failed = move |e: String| {
            let _ = send.send(format!("{what} {e}"));
            ctx.request_repaint();
        };
        if let Err(e) = platform::launch(path, reveal, failed) {
            self.notify(format!("{what} {e}"));
        } else if self.prefs.remember_opened
            && !reveal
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
            self.notify(format!("Could not forget opened items. {e}"));
        }
    }

    /// The query to search with: what is typed, and what was opened before.
    fn asking(&self) -> Query {
        Query {
            opened: (!self.opened.is_empty()).then(|| self.opened.clone()),
            ..self.query.clone()
        }
    }

    fn keyboard(&mut self, ctx: &Context) {
        if self.dialog.is_some() || Popup::is_any_open(ctx) {
            return;
        }
        let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        // Everything typed goes into the name.
        if self.renaming.is_some() {
            if key(Modifiers::NONE, Key::Escape) {
                self.renaming = None;
            }
            return;
        }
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
            self.action(ctx, Action::Preview);
        }
        if key(cmd, Key::K) || key(cmd, Key::F) {
            self.focus = true;
        }
        if key(cmd, Key::R) {
            self.restart(true)
        }
        if key(cmd, Key::Comma) {
            self.settings(ctx);
        }
        #[cfg(target_os = "linux")]
        if key(cmd, Key::Q) {
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if key(Modifiers::NONE, Key::F1) {
            self.dialog = Some(Dialog::Help)
        }
        if self.disk.is_some() {
            return self.usage_keys(ctx);
        }
        if key(Modifiers::NONE, Key::Escape) {
            if self.quick {
                if MAC {
                    HIDDEN.store(true, Ordering::Release);
                }
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                return;
            }
            if self.many() {
                self.selection.clear();
                return;
            }
            if self.query.text.is_empty() {
                self.query.scope = None;
                self.query.kind = None;
            }
            self.query.text.clear();
            self.focus = true;
        }
        if actions::path_key(ctx) {
            self.action(ctx, Action::Copy)
        }
        if key(cmd, Key::E) {
            self.export(ctx);
        }
        let editor = Id::new(if self.quick { "quick" } else { "search" });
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
        self.file_keys(ctx);
        // A Mac also takes Cmd Return to show in Finder and Cmd O to open,
        // as Spotlight and Finder do.
        if (MAC && key(cmd, Key::Enter)) || key(Modifiers::SHIFT, Key::Enter) {
            self.action(ctx, Action::Reveal)
        } else if (MAC && key(cmd, Key::O)) || key(Modifiers::NONE, Key::Enter) {
            self.action(ctx, Action::Open)
        }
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
            (ROW, all - 120.)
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
            return 156.;
        }
        let chips = self.query.kind.is_some() || self.query.scope.is_some();
        (if chips { 130. } else { 96. }) + self.note_height()
    }

    // The room a message takes under the search box, where there is none.
    fn note_height(&self) -> f32 {
        if self.results.problem.is_some() && !self.prefs.sidebar_expanded {
            22.
        } else {
            0.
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
            resp.request_focus();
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
        }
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
        if let Some(problem) = &self.results.problem {
            note(ui, rect(x + 2., 63., w - x - 26., 20.), problem);
        }
        let mut start = x;
        if !compact {
            let title = if self.results.loose && !self.query.text.is_empty() {
                "Close matches"
            } else if !self.query.text.is_empty() {
                "Search results"
            } else {
                LIBRARY.iter().find(|t| t.2 == self.query.kind).unwrap().0
            };
            let title_rect = p.text(pos2(x, 98.), Align2::LEFT_CENTER, title, bold(23.), ink());
            let count = if self.loading {
                "…".into()
            } else {
                number(self.results.total)
            };
            let galley = p.layout_no_wrap(count, bold(12.), muted());
            let badge = rect(title_rect.right() + 10., 87., galley.size().x + 16., 22.);
            p.rect_filled(badge, 11, hover());
            p.galley(badge.center() - galley.size() / 2., galley, muted());
            start = badge.right() + 12.;
        }
        let cy = if compact { 82. } else { 98. } + self.note_height();
        let chips = w - if compact { 154. } else { 192. };
        if self.query.kind.is_some() && (compact || !self.query.text.is_empty()) {
            let name = LIBRARY.iter().find(|t| t.2 == self.query.kind).unwrap().0;
            if chip(ui, &mut start, name, chips, cy) {
                self.query.kind = None;
            }
        }
        if let Some(path) = &self.query.scope {
            let name = self
                .locations
                .iter()
                .find(|t| &t.2 == path)
                .map_or("Folder", |t| t.0.as_str());
            if chip(ui, &mut start, name, chips, cy) {
                self.query.scope = None;
            }
        }
        let export = if compact {
            rect(w - 167., 23., 32., 32.)
        } else {
            rect(w - 187., 82., 32., 32.)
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
            rect(w - 151., 82., 130., 32.)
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
            symbol(&p, pos2(sort.left() + 14., 98.), 17., muted(), Icon::Sort);
            label(
                &p,
                pos2(sort.left() + 30., 98.),
                sort_name,
                FontId::proportional(13.),
                text_color(),
            );
            symbol(&p, pos2(sort.right() - 11., 98.), 14., muted(), Icon::Down);
        }
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(145.);
            for (sort, desc, name) in [
                (Sort::Best, false, "Best match"),
                (Sort::Modified, true, "Newest first"),
                (Sort::Modified, false, "Oldest first"),
                (Sort::Name, false, "Name A–Z"),
                (Sort::Name, true, "Name Z–A"),
                (Sort::Size, true, "Largest first"),
                (Sort::Size, false, "Smallest first"),
                (Sort::Location, false, "Location"),
            ] {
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

    fn footer(&mut self, ui: &Ui, w: f32, h: f32) {
        let p = ui.painter();
        let side = self.sidebar_width();
        let y = h - 20.;
        p.hline(side..=w, h - 41., Stroke::new(1_f32, line()));
        let s = &self.results.snapshot;
        // The count of the search before says nothing of this one.
        let stale = self.waiting && self.query.reads_contents();
        let (color, status) = if self.loading || s.scanning {
            (blue(), format!("Indexing  ·  {}", number(s.count)))
        } else if self.results.partial || stale {
            (blue(), "Reading files…".into())
        } else if s.watch_failed {
            (
                rgb(0xc77512),
                "Live updates limited · Refresh to sync".into(),
            )
        } else if s.unwatched > 0 {
            (
                rgb(0xc77512),
                format!(
                    "{} indexed  ·  {} {} checked each minute",
                    number(s.count),
                    number(s.unwatched),
                    if s.unwatched == 1 {
                        "folder"
                    } else {
                        "folders"
                    }
                ),
            )
        } else if s.skipped > 0 {
            (
                rgb(0xc77512),
                format!(
                    "{} indexed  ·  {} skipped",
                    number(s.count),
                    number(s.skipped)
                ),
            )
        } else {
            (rgb(0x21b371), format!("{} indexed", number(s.count)))
        };
        let status = if !self.prefs.sidebar_expanded
            && !self.loading
            && !stale
            && (!self.query.text.is_empty()
                || self.query.scope.is_some()
                || self.query.kind.is_some())
        {
            format!(
                "{} {}  ·  {status}",
                number(self.results.total),
                match (self.results.loose, self.results.total) {
                    (true, 1) => "close match",
                    (true, _) => "close matches",
                    (_, 1) => "result",
                    _ => "results",
                }
            )
        } else {
            status
        };
        let unwatched = (!self.loading && !s.scanning && !s.watch_failed).then_some(s.unwatched);
        p.circle_filled(pos2(side + 24., y), 4., color);
        let shown = p.text(
            pos2(side + 36., y),
            Align2::LEFT_CENTER,
            status,
            FontId::proportional(12.),
            muted(),
        );
        // Linux lets each user watch only so many folders for changes, and
        // the app keeps to half of that. Say how to raise the limit, without
        // changing any system setting here.
        if let Some(n) = unwatched.filter(|&n| n > 0) {
            let resp = ui.interact(shown, Id::new("unwatched"), Sense::click());
            if resp.hovered() || resp.clicked() {
                // At least 524288, and never less than twice the limit now,
                // so the command only ever raises it.
                let now = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
                    .ok()
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0);
                let raise = format!(
                    "echo fs.inotify.max_user_watches={} | sudo tee /etc/sysctl.d/90-biteverything.conf && sudo sysctl --system",
                    (now * 2).max(524_288)
                );
                if resp.clicked() {
                    ui.ctx().copy_text(raise.clone());
                }
                resp.on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "Linux limits how many folders one user can watch for changes, and \
                         BitEverything takes no more than half, leaving the rest for other \
                         programs. {} folders have no watch and are checked about once a \
                         minute, so new, renamed and deleted files there show up within a \
                         minute instead of at once.\n\n\
                         To watch every folder live, raise the limit by running this in a \
                         terminal. BitEverything picks up the new limit within a minute.\n\n\
                         {raise}\n\nClick to copy the command.",
                        number(n)
                    ));
            }
        }
        // What the app itself takes, as Task Manager counts it. Processor
        // use is measured over the last two seconds or so, never less than
        // one, so that a moment's work does not read as all of it.
        let at = self.usage.0.elapsed();
        if (at >= USAGE || self.usage.2.is_empty())
            && let Some((memory, cpu)) = biteverything::usage()
        {
            let memory = format!("Memory {}", platform::bytes(memory));
            if at >= Duration::from_secs(1) {
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
                let busy = cpu.saturating_sub(self.usage.1).as_secs_f64()
                    / (at.as_secs_f64() * cores as f64);
                let busy = (busy * 100.).clamp(0., 100.);
                let shown = format!("{memory}  ·  CPU {busy:.0}%");
                // An idle app is not woken again and again to paint the
                // same words. Anything that keeps it busy paints anyway.
                let pause = if shown == self.usage.2 {
                    (self.usage.3 * 2).min(USAGE * 16)
                } else {
                    USAGE
                };
                self.usage = (Instant::now(), cpu, shown, pause);
            } else {
                self.usage.2 = memory;
            }
        }
        // Only while someone can see it change.
        if ui.ctx().input(|i| i.focused) && !minimized(ui.ctx()) {
            ui.ctx().request_repaint_after(self.usage.3);
        }
        // Keys drawn as keys, as many as there is room for.
        let mut keys = vec![(OPEN_KEY, "Open")];
        if self.disk.is_some() {
            keys.push(("Backspace", "Up"));
            keys.push(("Esc", "Close"));
        }
        if w - side > 640. && self.disk.is_none() {
            keys.push((REVEAL_KEY, REVEAL));
        }
        let copy = format!("{MOD} Shift C");
        if w - side > 840. && self.disk.is_none() {
            keys.push((&copy, "Copy path"));
        }
        let mut right = w - 24.;
        for (key, does) in keys.iter().rev() {
            right -= keycap(p, right, y, key, does) + 16.;
        }
        if shown.right() + 24. + 150. < right {
            let usage = p.text(
                pos2(shown.right() + 24., y),
                Align2::LEFT_CENTER,
                &self.usage.2,
                FontId::proportional(12.),
                muted(),
            );
            ui.interact(usage, Id::new("usage"), Sense::hover())
                .on_hover_text("Memory the app holds of its own, and its share of the processor, as Task Manager counts them");
        }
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

// Why nothing was searched for, on one line, whole when pointed at.
fn note(ui: &Ui, r: Rect, text: &str) {
    clipped(
        ui.painter(),
        r.left_center(),
        r.width(),
        text,
        FontId::proportional(13.),
        warning(),
    );
    let resp = ui.interact(r, Id::new("search-problem"), Sense::hover());
    accessible(ui, &resp, text, None);
    resp.on_hover_text(text);
}

fn chip(ui: &mut Ui, x: &mut f32, name: &str, max: f32, y: f32) -> bool {
    let width = (max - *x).min(114.);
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
    resp.clicked()
}

impl eframe::App for App {
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.keeper = None;
        self.worker.finish();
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
        self.poll();
        while let Ok(problem) = self.failed.1.try_recv() {
            self.notify(problem);
        }
        palette(ctx.theme() == Theme::Dark);
        let called = self
            .called
            .as_ref()
            .is_some_and(|c| c.swap(false, Ordering::AcqRel));
        if self.shortcut.take()
            || called
            || (self.initial && std::env::args_os().any(|a| a == "--quick"))
        {
            // The window may have been hidden by closing it or by
            // --background, and the Linux shortcut only restores it.
            #[cfg(target_os = "linux")]
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            HIDDEN.store(false, Ordering::Release);
            self.dialog = None;
            self.query = Query::default();
            self.switch_mode(ctx, true);
        }
        #[cfg(windows)]
        if self.initial && tray::active() && std::env::args_os().any(|a| a == "--tray") {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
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
        self.initial = false;
        let away = HIDDEN.load(Ordering::Acquire) || minimized(ctx);
        #[cfg(windows)]
        let away = away || tray::hidden();
        self.worker.show(!away);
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
                        None => format!("{} {kind}", self.results.total),
                    };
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

                if let Some((msg, start)) = &self.toast
                    && start.elapsed() < Duration::from_secs(4)
                {
                    let side = if self.quick { 0. } else { self.sidebar_width() };
                    let y = h - 90. - self.bar_height();
                    let r = rect(side + 24., y, w - side - 48., 38.);
                    ui.painter().rect_filled(r, 10, ink());
                    clipped(
                        ui.painter(),
                        r.left_center() + vec2(14., 0.),
                        r.width() - 28.,
                        msg,
                        FontId::proportional(14.),
                        surface(),
                    );
                    ctx.request_repaint_after(
                        Duration::from_secs(4) - start.elapsed().min(Duration::from_secs(4)),
                    );
                }
            });
        self.dialogs(ctx);
        self.clicks.settle(ctx);
        if let Some(disk) = &mut self.disk {
            disk.settle(ctx);
        }
        let dragged = std::mem::take(&mut self.drag);
        if !dragged.is_empty() {
            #[cfg(any(windows, target_os = "macos"))]
            if drag::start_drag(
                _frame,
                drag::DragItem::Files(dragged),
                drag::Image::Raw(include_bytes!("../assets/window.png").to_vec()),
                |_, _| {},
                Default::default(),
            )
            .is_err()
            {
                self.notify("Drag unavailable")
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
                self.notify(if biteverything::share::flatpak().is_some() {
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
    #[cfg(any(windows, target_os = "macos"))]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == biteverything::pictures::ASK)
    {
        biteverything::pictures::serve();
    }
    trace(|| "window: program began".into());
    #[cfg(windows)]
    if tray::activate_existing() {
        return Ok(());
    }
    #[cfg(unix)]
    let Some(listener) = instance::claim() else {
        return Ok(());
    };
    #[cfg(not(unix))]
    let listener: Option<Listener> = None;
    let early = Early::begin();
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
            .with_inner_size([1080., 720.])
            .with_min_inner_size([780., 520.]),
        centered: true,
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
