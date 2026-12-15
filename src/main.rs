#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cache;
mod design;
mod dialogs;
mod journal;
mod platform;
mod preferences;
mod quick;
mod table;
#[cfg(windows)]
mod tray;
mod worker;

use biteverything::{
    index::{Kind, Settings},
    search::{PAGE, Query, Results, Sort},
};
use design::*;
use eframe::egui::*;
use platform::number;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use worker::Worker;

const LIBRARY: [(&str, Icon, Option<Kind>); 8] = [
    ("All Files", Icon::All, None),
    ("Folders", Icon::Folder, Some(Kind::Folder)),
    ("Documents", Icon::Doc, Some(Kind::Document)),
    ("Images", Icon::Image, Some(Kind::Image)),
    ("Videos", Icon::Video, Some(Kind::Video)),
    ("Audio", Icon::Audio, Some(Kind::Audio)),
    ("Archives", Icon::Archive, Some(Kind::Archive)),
    ("Code", Icon::Code, Some(Kind::Code)),
];
const SIDE: f32 = 206.;
const MOD: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};
const ROW: f32 = 46.;

enum Dialog {
    Preview(PathBuf, String),
    Help,
    Settings,
    Open(PathBuf),
}

#[derive(Copy, Clone)]
enum Action {
    Preview,
    Open,
    Reveal,
    Copy,
}

struct App {
    prefs: preferences::Preferences,
    options: preferences::Preferences,
    shortcut: preferences::Shortcut,
    quick: bool,
    full_size: Vec2,
    drag: Option<PathBuf>,
    initial: bool,
    row_focus: bool,
    home: Option<PathBuf>,
    config: Settings,
    draft: Settings,
    input: String,
    dialog: Option<Dialog>,
    error: String,
    brand: TextureHandle,
    locations: Vec<(String, Icon, PathBuf)>,
    worker: Worker,
    query: Query,
    results: Results,
    loading: bool,
    waiting: bool,
    selected: usize,
    focus: bool,
    scroll: Option<f32>,
    offset: f32,
    toast: Option<(String, Instant)>,
}

fn locations(config: &Settings) -> Vec<(String, Icon, PathBuf)> {
    let home = platform::home();
    let mut list = Vec::new();
    for path in &config.roots {
        let (name, icon) = if Some(path) == home.as_ref() {
            ("Home".into(), Icon::Home)
        } else {
            (
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned(),
                Icon::Folder,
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
                && !config.roots.iter().any(|root| root == p)
            {
                list.push((name.into(), icon, p.to_owned()));
            }
        }
    }
    list
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, logo: &IconData) -> Self {
        let ctx = &cc.egui_ctx;
        design::setup(ctx);
        #[cfg(windows)]
        tray::install(cc);
        let (config, message) = platform::load();
        let query = Query::default();
        let prefs = preferences::Preferences::load();
        prefs.apply_theme(ctx);
        let mut shortcut = preferences::Shortcut::new(ctx.clone());
        let message = message.or_else(|| shortcut.set(&prefs.hotkey).err());
        let worker = Worker::new(
            ctx.clone(),
            config.clone(),
            query.clone(),
            prefs.cache,
            true,
        );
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
            quick: false,
            full_size: vec2(1080., 720.),
            drag: None,
            initial: true,
            row_focus: false,
            home: platform::home(),
            locations: locations(&config),
            draft: config.clone(),
            config,
            dialog: None,
            input: String::new(),
            error: String::new(),
            brand,
            worker,
            query,
            results: Results::default(),
            loading: true,
            waiting: true,
            selected: 0,
            focus: true,
            scroll: None,
            offset: 0.,
            toast: message.map(|s| (s, Instant::now())),
        }
    }
    fn restart(&mut self, ctx: &Context) {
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
        self.worker = Worker::new(
            ctx.clone(),
            self.config.clone(),
            self.query.clone(),
            self.prefs.cache,
            false,
        );
        self.results = Results::default();
        self.selected = 0;
        self.scroll = Some(0.);
        self.loading = true;
        self.waiting = true;
        self.focus = true;
    }

    fn poll(&mut self) {
        if let Some(result) = self.worker.poll() {
            if !self.waiting && self.selected < self.results.hits.len() {
                self.selected = result
                    .position(&self.results.path(self.selected))
                    .unwrap_or(0);
            } else {
                self.selected = 0;
            }
            self.results = result;
            self.loading = false;
            self.waiting = false;
        }
    }

    fn notify(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    fn action(&mut self, ctx: &Context, action: Action) {
        if self.waiting || self.selected >= self.results.hits.len() {
            return;
        }
        let path = self.results.path(self.selected);
        match action {
            Action::Preview => self.preview(path),
            Action::Copy => {
                ctx.copy_text(path.to_string_lossy().into_owned());
                self.notify("Path copied");
            }
            Action::Reveal => self.launch(&path, true),
            Action::Open => {
                let ext = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                if matches!(
                    ext.as_str(),
                    "exe"
                        | "app"
                        | "msi"
                        | "bat"
                        | "cmd"
                        | "sh"
                        | "desktop"
                        | "lnk"
                        | "ps1"
                        | "com"
                        | "url"
                        | "scr"
                        | "vbs"
                        | "js"
                        | "command"
                        | "jar"
                        | "appimage"
                ) {
                    self.dialog = Some(Dialog::Open(path))
                } else {
                    self.launch(&path, false)
                }
            }
        }
    }
    fn launch(&mut self, path: &Path, reveal: bool) {
        if let Err(e) = platform::launch(path, reveal) {
            self.notify(format!("Could not open item. {e}"))
        }
    }

    fn keyboard(&mut self, ctx: &Context) {
        if self.dialog.is_some() || Popup::is_any_open(ctx) {
            return;
        }
        let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        let cmd = Modifiers::COMMAND;
        if key(cmd, Key::J) {
            self.switch_mode(ctx, !self.quick);
        }
        if key(cmd, Key::D) {
            self.bookmark();
        }
        if key(Modifiers::NONE, Key::F3) || (self.row_focus && key(Modifiers::NONE, Key::Space)) {
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e,Event::Text(t) if t==" ")));
            self.action(ctx, Action::Preview);
        }
        if key(cmd, Key::K) || key(cmd, Key::F) {
            self.focus = true;
        }
        if key(cmd, Key::R) {
            self.restart(ctx)
        }
        if key(cmd, Key::Comma) {
            self.settings();
        }
        if key(Modifiers::NONE, Key::F1) {
            self.dialog = Some(Dialog::Help)
        }
        if key(Modifiers::NONE, Key::Escape) {
            if self.quick {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                return;
            }
            if self.query.text.is_empty() {
                self.query.scope = None;
                self.query.kind = None;
            }
            self.query.text.clear();
            self.focus = true;
        }
        // egui-winit translates Command+C to Copy even with Shift held.
        let copy_path = ctx.input_mut(|i| {
            if !i.modifiers.shift {
                return false;
            }
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, Event::Copy));
            i.events.len() != before
        });
        if copy_path || key(cmd | Modifiers::SHIFT, Key::C) {
            self.action(ctx, Action::Copy)
        }
        let editor = Id::new(if self.quick { "quick" } else { "search" });
        if ctx.memory(|m| m.focused().is_some_and(|id| id != editor)) && !self.row_focus {
            return;
        }
        if key(Modifiers::SHIFT, Key::Enter) {
            self.action(ctx, Action::Reveal)
        } else if key(Modifiers::NONE, Key::Enter) {
            self.action(ctx, Action::Open)
        }
        let height = ctx.screen_rect().height() - if self.quick { 120. } else { 197. };
        let step = (height / ROW).floor() as isize;
        for (code, delta) in [
            (Key::ArrowDown, 1),
            (Key::ArrowUp, -1),
            (Key::PageDown, step),
            (Key::PageUp, -step),
        ] {
            if key(Modifiers::NONE, code) {
                self.row_focus = true;
                self.selected = self
                    .selected
                    .saturating_add_signed(delta)
                    .min(self.results.hits.len().saturating_sub(1));
                let top = self.selected as f32 * ROW;
                if top < self.offset {
                    self.scroll = Some(top)
                } else if top + ROW > self.offset + height {
                    self.scroll = Some(top + ROW - height)
                }
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, h: f32) {
        let p = ui.painter().clone();
        p.rect_filled(rect(0., 0., SIDE, h), 0, rgb(0xf6f8fb));
        p.vline(SIDE, 0. ..=h, Stroke::new(1_f32, line()));
        p.image(
            self.brand.id(),
            rect(21., 22., 32., 32.),
            rect(0., 0., 1., 1.),
            Color32::WHITE,
        );
        label(&p, pos2(63., 38.), "BitEverything", bold(17.), ink());

        let mut nav = ui.new_child(UiBuilder::new().max_rect(rect(0., 71., SIDE, h - 134.)));
        ScrollArea::vertical().id_salt("nav").show(&mut nav, |ui| {
            let locations_y = 29. + LIBRARY.len() as f32 * 36. + 22.;
            ui.set_min_height(locations_y + 32. + self.locations.len() as f32 * 36.);
            let top = ui.max_rect().top();
            let p = ui.painter().clone();
            label(&p, pos2(24., top + 10.), "Library", bold(12.), muted());
            for (i, (name, icon, kind)) in LIBRARY.iter().enumerate() {
                let active =
                    self.query.kind == *kind && (kind.is_some() || self.query.scope.is_none());
                if nav_button(ui, top + 29. + i as f32 * 36., name, *icon, active).clicked() {
                    self.query.kind = *kind;
                    if kind.is_none() {
                        self.query.scope = None;
                    }
                    self.focus = true;
                }
            }
            let y = top + locations_y;
            label(&p, pos2(24., y + 10.), "Locations", bold(12.), muted());
            if icon_button(
                ui,
                rect(SIDE - 42., y - 3., 26., 26.),
                Icon::Plus,
                "Manage search locations",
            )
            .clicked()
            {
                self.settings();
            }
            for (i, (name, icon, path)) in self.locations.iter().enumerate() {
                if nav_button(
                    ui,
                    y + 29. + i as f32 * 36.,
                    name,
                    *icon,
                    self.query.scope.as_ref() == Some(path),
                )
                .on_hover_text(path.display().to_string())
                .clicked()
                {
                    self.query.scope = if self.query.scope.as_ref() == Some(path) {
                        None
                    } else {
                        Some(path.clone())
                    };
                    self.focus = true;
                }
            }
            let y = y + 29. + self.locations.len() as f32 * 36. + 10.;
            ui.set_min_height(y - top + 78. + self.prefs.saved.len() as f32 * 36.);
            if nav_button(ui, y, "Quick search", Icon::Search, false)
                .on_hover_text(format!("{MOD} J"))
                .clicked()
            {
                self.switch_mode(ui.ctx(), true)
            }
            if nav_button(
                ui,
                y + 36.,
                if self.prefs.saved.contains(&self.query.text) {
                    "Unsave search"
                } else {
                    "Save search"
                },
                Icon::Plus,
                false,
            )
            .on_hover_text(format!("{MOD} D"))
            .clicked()
            {
                self.bookmark()
            }
            for (i, name) in self.prefs.saved.iter().enumerate() {
                if nav_button(
                    ui,
                    y + 72. + i as f32 * 36.,
                    name,
                    Icon::Search,
                    *name == self.query.text,
                )
                .clicked()
                {
                    self.query = Query {
                        text: name.clone(),
                        ..Default::default()
                    };
                    self.focus = true
                }
            }
        });
        p.hline(17. ..=SIDE - 17., h - 61., Stroke::new(1_f32, line()));
        if nav_button(ui, h - 48., "Settings", Icon::Settings, false).clicked() {
            self.settings();
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, w: f32) {
        let p = ui.painter().clone();
        let x = SIDE + 24.;
        let bar = rect(x, 18., w - x - 104., 42.);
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
            self.restart(ui.ctx());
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
        let title = if !self.query.text.is_empty() {
            "Search Results"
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
        let mut start = badge.right() + 12.;
        if self.query.kind.is_some() && !self.query.text.is_empty() {
            let name = LIBRARY.iter().find(|t| t.2 == self.query.kind).unwrap().0;
            if chip(ui, &mut start, name, w - 154.) {
                self.query.kind = None;
            }
        }
        if let Some(path) = &self.query.scope {
            let name = self
                .locations
                .iter()
                .find(|t| &t.2 == path)
                .map_or("Folder", |t| t.0.as_str());
            if chip(ui, &mut start, name, w - 154.) {
                self.query.scope = None;
            }
        }
        let sort = rect(w - 151., 82., 130., 32.);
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
        symbol(&p, pos2(sort.left() + 14., 98.), 17., muted(), Icon::Sort);
        label(
            &p,
            pos2(sort.left() + 30., 98.),
            sort_name,
            FontId::proportional(13.),
            text_color(),
        );
        symbol(&p, pos2(sort.right() - 11., 98.), 14., muted(), Icon::Down);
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
        let y = h - 20.;
        p.hline(SIDE..=w, h - 41., Stroke::new(1_f32, line()));
        let s = &self.results.snapshot;
        let (color, status) = if self.loading || s.scanning {
            (blue(), format!("Indexing  ·  {}", number(s.count)))
        } else if s.watch_failed {
            (
                rgb(0xc77512),
                "Live updates limited · Refresh to sync".into(),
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
        p.circle_filled(pos2(SIDE + 28., y), 4., color);
        label(
            p,
            pos2(SIDE + 40., y),
            status,
            FontId::proportional(12.),
            muted(),
        );
        let hint = if w > 930. {
            format!(
                "Enter   Open       Shift Enter   Show in folder       {MOD} Shift C   Copy path"
            )
        } else {
            "Enter   Open       Shift Enter   Show in folder".to_owned()
        };
        p.text(
            pos2(w - 24., y),
            Align2::RIGHT_CENTER,
            hint,
            FontId::proportional(12.),
            muted(),
        );
    }
}

fn nav_button(ui: &mut Ui, y: f32, name: &str, icon: Icon, active: bool) -> Response {
    let r = rect(12., y, SIDE - 24., 34.);
    let resp = ui
        .interact(r, ui.auto_id_with("nav"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    accessible(ui, &resp, name, Some(active));
    ui.skip_ahead_auto_ids(1);
    let p = ui.painter();
    if active || resp.hovered() {
        p.rect_filled(r, 8, if active { rgb(0xdfeeff) } else { rgb(0xecf0f5) });
    }
    symbol(
        p,
        pos2(34., y + 17.),
        18.,
        if active { blue() } else { rgb(0x617087) },
        icon,
    );
    clipped(
        p,
        pos2(54., y + 17.),
        SIDE - 78.,
        name,
        if active {
            bold(14.)
        } else {
            FontId::proportional(14.)
        },
        if active { blue() } else { text_color() },
    );
    resp
}

fn chip(ui: &mut Ui, x: &mut f32, name: &str, max: f32) -> bool {
    let width = (max - *x).min(114.);
    if width < 48. {
        return false;
    }
    let r = rect(*x, 86., width, 24.);
    *x += width + 6.;
    ui.painter().rect_filled(r, 7, select());
    clipped(
        ui.painter(),
        pos2(r.left() + 8., 98.),
        width - 30.,
        name,
        bold(12.),
        blue(),
    );
    symbol(
        ui.painter(),
        pos2(r.right() - 12., 98.),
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
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll();
        let mut prev = self.query.clone();
        palette(ctx.theme() == Theme::Dark);
        if self.shortcut.take() || (self.initial && std::env::args_os().any(|a| a == "--quick")) {
            self.dialog = None;
            self.query = Query::default();
            self.switch_mode(ctx, true);
        }
        #[cfg(windows)]
        if self.initial && tray::active() && std::env::args_os().any(|a| a == "--tray") {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        self.initial = false;
        if self.focus || ctx.input(|i| i.pointer.any_pressed() || i.key_pressed(Key::Tab)) {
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
                    self.table(ui, w, h);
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
                    let mut label = format!("{} results", self.results.total);
                    if self.selected < self.results.hits.len() {
                        let (d, e) = self.results.row(self.selected);
                        label.push_str(&format!(", selected {}", d.name(e)));
                    }
                    n.set_label(label);
                });
                prev.limit = self.query.limit;
                if self.query != prev {
                    self.row_focus = false;
                    self.selected = 0;
                    self.scroll = Some(0.);
                    self.query.limit = PAGE;
                    self.waiting = true;
                    self.worker.submit(self.query.clone());
                }

                if let Some((msg, start)) = &self.toast
                    && start.elapsed() < Duration::from_secs(4)
                {
                    let r = rect(SIDE + 24., h - 90., w - SIDE - 48., 38.);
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
        if let Some(path) = self.drag.take() {
            #[cfg(any(windows, target_os = "macos"))]
            if drag::start_drag(
                _frame,
                drag::DragItem::Files(vec![path]),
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
                .arg("--and-exit")
                .arg(path)
                .spawn()
            {
                std::thread::spawn(move || child.wait());
            } else {
                self.notify("Install dragon-drop for drag support")
            }
        }
    }
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    if tray::activate_existing() {
        return Ok(());
    }
    // Share a single decoded 128px icon between the window and sidebar.
    let icon = Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/window.png")).unwrap(),
    );
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_icon(icon.clone())
            .with_inner_size([1080., 720.])
            .with_min_inner_size([780., 520.]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "BitEverything",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, &icon)))),
    )
}
