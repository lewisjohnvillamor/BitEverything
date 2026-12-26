//! The disk usage view: what takes the space in a folder, biggest first,
//! as areas that lie in their proportions, with the kinds of file above and
//! the biggest files beside them. All of it comes from the index, so it
//! opens at once and nothing is read from the disk.
use super::*;
use crate::{
    actions::{Click, Clicks, From},
    duplicates::Duplicates,
};
use biteverything::{
    index::Snapshot,
    report::{self, Taken, Usage},
};
use std::sync::Weak;

/// How often a view that stands open is made again while files change.
const REST: Duration = Duration::from_secs(1);
/// Files named beside the map.
const LARGEST: usize = 100;
/// What the sums leave out, and what they cannot know.
const NOTE: &str = "Not counted: excluded and unreadable folders. Hard links, compressed and online-only files can take less on disk.";
/// The width of the list of the biggest files.
const LIST: f32 = 268.;
/// An area smaller than this, in points, joins the smaller items.
const LEAST: f32 = 420.;

/// What was made for a place, if the index holds anything there.
struct Made {
    of: Option<PathBuf>,
    snapshot: Weak<Snapshot>,
    // The locations indexed, outermost only.
    locations: Vec<PathBuf>,
    usage: Option<Usage>,
}

/// The view while it is open.
pub struct Disk {
    // The folder shown, or every location.
    at: Option<PathBuf>,
    made: Option<Made>,
    // Being made, for which snapshot, and since when.
    asked: Option<(Option<PathBuf>, Weak<Snapshot>)>,
    last: Instant,
    answers: (mpsc::Sender<Made>, mpsc::Receiver<Made>),
    chosen: Option<PathBuf>,
    clicks: Clicks,
    // The areas as last drawn, for the arrow keys.
    areas: Vec<(Rect, PathBuf, bool)>,
    // Shown in the place of the map while it is open.
    pub(super) duplicates: Option<Duplicates>,
    // Those found last, for as long as this is open.
    pub(super) kept: Option<Duplicates>,
}

impl Disk {
    /// At the end of a frame. See `Clicks::settle`.
    pub(super) fn settle(&mut self, ctx: &Context) {
        self.clicks.settle(ctx);
        if let Some(view) = &mut self.duplicates {
            view.settle(ctx);
        }
    }

    fn go(&mut self, to: Option<PathBuf>) {
        // Coming out of a folder leaves it chosen.
        self.chosen = match (&self.at, &to) {
            (Some(from), Some(to)) => from
                .strip_prefix(to)
                .ok()
                .and_then(|rest| rest.components().next())
                .map(|part| to.join(part)),
            (Some(from), None) => self
                .made
                .iter()
                .flat_map(|m| &m.locations)
                .find(|l| from.starts_with(l))
                .cloned(),
            _ => None,
        };
        self.at = to;
    }

    // What is chosen, in the map or among the biggest files, and whether it
    // is a folder.
    fn picked(&self) -> Option<(PathBuf, bool)> {
        let chosen = self.chosen.as_ref()?;
        let area = self.areas.iter().find(|a| a.1 == *chosen).map(|a| a.2);
        let usage = || self.made.as_ref()?.usage.as_ref();
        let file = || usage()?.largest.iter().find(|f| f.path == *chosen);
        let folder = area.or_else(|| file().map(|_| false))?;
        Some((chosen.clone(), folder))
    }

    // The place one step up, if there is any.
    fn above(&self) -> Option<Option<PathBuf>> {
        let at = self.at.as_ref()?;
        let locations = &self.made.as_ref()?.locations;
        if locations.contains(at) {
            return (locations.len() > 1).then_some(None);
        }
        at.parent().map(|p| Some(p.to_owned()))
    }

    // Take in what has been made and ask for what is wanted now.
    fn refresh(&mut self, ctx: &Context, snapshot: &Arc<Snapshot>) {
        let mut take = |made: Made| {
            self.asked = None;
            self.last = Instant::now();
            if made.of == self.at {
                self.made = Some(made);
            }
        };
        while let Ok(made) = self.answers.1.try_recv() {
            take(made);
        }
        let now = Arc::downgrade(snapshot);
        let moved = self.made.as_ref().is_none_or(|m| m.of != self.at);
        let stale = self.made.as_ref().is_none_or(|m| !m.snapshot.ptr_eq(&now));
        if !moved && !stale {
            return;
        }
        if self
            .asked
            .as_ref()
            .is_some_and(|(of, s)| *of == self.at && (!moved || s.ptr_eq(&now)))
        {
            return;
        }
        if !moved && self.last.elapsed() < REST {
            ctx.request_repaint_after(REST - self.last.elapsed());
            return;
        }
        self.asked = Some((self.at.clone(), now.clone()));
        let (send, of, snapshot) = (self.answers.0.clone(), self.at.clone(), snapshot.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let locations = report::locations(&snapshot);
            // One location is as good as all of them.
            let root = match (&of, &locations[..]) {
                (None, [only]) => Some(only.as_path()),
                (of, _) => of.as_deref(),
            };
            let usage = snapshot
                .sizes
                .at(&snapshot)
                .and_then(|totals| report::usage(&snapshot, &totals, root, &locations, LARGEST));
            let _ = send.send(Made {
                of,
                snapshot: now,
                locations,
                usage,
            });
            ctx.request_repaint();
        });
        // Most often there in time for this very frame.
        if moved && let Ok(made) = self.answers.1.recv_timeout(WAIT) {
            self.asked = None;
            self.last = Instant::now();
            if made.of == self.at {
                self.made = Some(made);
            }
        }
    }

    // The area next to the chosen one that way.
    fn step(&mut self, way: Vec2) {
        let from = self
            .areas
            .iter()
            .find(|a| Some(&a.1) == self.chosen.as_ref())
            .map(|a| a.0);
        let next = match from {
            None => self.areas.first(),
            Some(from) => self
                .areas
                .iter()
                .filter_map(|a| {
                    // How far on, and how far to the side of what faces it.
                    let (on, side) = if way.x != 0. {
                        let on = if way.x > 0. {
                            a.0.left() - from.right()
                        } else {
                            from.left() - a.0.right()
                        };
                        let side = (a.0.top() - from.center().y)
                            .max(from.center().y - a.0.bottom())
                            .max(0.);
                        (on, side)
                    } else {
                        let on = if way.y > 0. {
                            a.0.top() - from.bottom()
                        } else {
                            from.top() - a.0.bottom()
                        };
                        let side = (a.0.left() - from.center().x)
                            .max(from.center().x - a.0.right())
                            .max(0.);
                        (on, side)
                    };
                    (on >= 0.).then_some((on + side * 2., a))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|a| a.1),
        };
        if let Some(next) = next {
            self.chosen = Some(next.1.clone());
        }
    }
}

/// Divide `area` among `parts`, given biggest first, in their proportions
/// and as near to squares as they go.
fn divide(parts: &[f64], area: Rect) -> Vec<Rect> {
    let total: f64 = parts.iter().sum();
    let mut out = Vec::with_capacity(parts.len());
    if total <= 0. {
        return vec![Rect::from_min_size(area.min, Vec2::ZERO); parts.len()];
    }
    let scale = f64::from(area.width()) * f64::from(area.height()) / total;
    let mut left = area;
    let mut from = 0;
    while from < parts.len() {
        // A row along the shorter side, for as long as one more makes its
        // least square member squarer.
        let side = f64::from(left.width().min(left.height())).max(1e-3);
        let worst = |sum: f64, big: f64, small: f64| {
            let deep = sum * scale / side;
            let long = |part: f64| part * scale / deep.max(1e-9);
            (long(big) / deep).max(deep / long(small).max(1e-9))
        };
        let (mut to, mut sum) = (from + 1, parts[from]);
        while to < parts.len()
            && worst(sum + parts[to], parts[from], parts[to])
                <= worst(sum, parts[from], parts[to - 1])
        {
            sum += parts[to];
            to += 1;
        }
        let deep = (sum * scale / side) as f32;
        let wide = left.width() >= left.height();
        let mut at = if wide { left.top() } else { left.left() };
        for part in &parts[from..to] {
            let long = (part / sum.max(1e-9) * side) as f32;
            out.push(if wide {
                rect(left.left(), at, deep, long)
            } else {
                rect(at, left.top(), long, deep)
            });
            at += long;
        }
        if wide {
            left.min.x = (left.left() + deep).min(left.right());
        } else {
            left.min.y = (left.top() + deep).min(left.bottom());
        }
        from = to;
    }
    out
}

// The same with one more that stands for all that is not shown one by one,
// put among them by its size. It comes apart from the others.
fn divide_with(mut parts: Vec<f64>, rest: f64, area: Rect) -> (Vec<Rect>, Option<Rect>) {
    if rest <= 0. {
        return (divide(&parts, area), None);
    }
    let at = parts.partition_point(|p| *p >= rest);
    parts.insert(at, rest);
    let mut places = divide(&parts, area);
    let rest = places.remove(at);
    (places, Some(rest))
}

// The colour a kind of file has in the map, which is that of its icon where
// those are apart enough. None is a folder of a bit of everything.
fn color(kind: Option<Kind>) -> Color32 {
    rgb(match kind {
        Some(Kind::Document) => 0x287dee,
        Some(Kind::Image) => 0x8760e8,
        Some(Kind::Video) => 0xe75c91,
        Some(Kind::Audio) => 0x18a66d,
        Some(Kind::Archive) => 0xdd8c20,
        Some(Kind::Code) => 0x198caa,
        _ => 0x7b889d,
    })
}

fn tint(kind: Option<Kind>, strength: f32) -> Color32 {
    surface().lerp_to_gamma(color(kind), strength)
}

/// How much stronger the area under the pointer is tinted.
const OVER: f32 = 0.06;

fn strength(folder: bool, dark: bool) -> f32 {
    match (folder, dark) {
        (true, false) => 0.11,
        (true, true) => 0.17,
        (false, false) => 0.27,
        (false, true) => 0.36,
    }
}

// The size on an area. Secondary text is too faint on the tint of a file.
fn size_color(folder: bool) -> Color32 {
    if folder { muted() } else { text_color() }
}

fn plural(kind: Kind) -> &'static str {
    match kind {
        Kind::Folder => "Folders",
        Kind::Document => "Documents",
        Kind::Image => "Images",
        Kind::Video => "Videos",
        Kind::Audio => "Audio",
        Kind::Archive => "Archives",
        Kind::Code => "Code",
        Kind::Other => "Other files",
    }
}

fn share(part: u64, whole: u64) -> String {
    let percent = part as f64 * 100. / whole.max(1) as f64;
    match percent {
        p if p < 1. => "under 1%".into(),
        p => format!("{p:.0}%"),
    }
}

// What the view wants done once it is drawn.
enum Wish {
    Into(Option<PathBuf>),
    Act(Action, PathBuf),
    Duplicates(Option<PathBuf>),
    // Every file of a kind here, biggest first.
    Kind(Kind),
    Settings,
    Close,
}

// The actions a result has, save for renaming.
fn menu(resp: &Response, item: &Taken, wish: &mut Option<Wish>) {
    resp.context_menu(|ui| {
        let folders = usize::from(item.kind == Kind::Folder);
        match actions::menu(ui, 1, folders, From::Usage) {
            Some(Action::Usage) => *wish = Some(Wish::Into(Some(item.path.clone()))),
            Some(Action::Duplicates) => {
                *wish = Some(Wish::Duplicates(Some(item.path.clone())));
            }
            Some(action) => *wish = Some(Wish::Act(action, item.path.clone())),
            None => {}
        }
    });
}

impl App {
    /// Show what takes the space in the folder at `at`, or in every location.
    pub(super) fn show_usage(&mut self, ctx: &Context, at: Option<PathBuf>) {
        // The quick window has no room for it.
        if self.quick {
            self.switch_mode(ctx, false);
        }
        self.disk = Some(Disk {
            at,
            made: None,
            asked: None,
            last: Instant::now(),
            answers: mpsc::channel(),
            chosen: None,
            clicks: Clicks::default(),
            areas: vec![],
            duplicates: None,
            kept: None,
        });
        self.focus = false;
        self.row_focus = false;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }

    /// Close the view. What was picked in the list still is, and the keys
    /// are for that again. Without it they are for the search box.
    pub(super) fn close_usage(&mut self) {
        self.disk = None;
        self.row_focus = !self.selection.is_empty();
        self.focus = !self.row_focus;
    }

    /// The keys of the view. Whatever the search box is given stays its own.
    pub(super) fn usage_keys(&mut self, ctx: &Context) {
        let Some(disk) = &mut self.disk else {
            return;
        };
        if disk.duplicates.is_some() {
            return self.duplicate_keys(ctx);
        }
        let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if key(Key::Escape) {
            self.close_usage();
            return;
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        // Typing starts a search, as it does in the list. The space previews.
        if ctx.input(|i| (i.events.iter()).any(|e| matches!(e, Event::Text(t) if t != " "))) {
            self.disk = None;
            ctx.memory_mut(|m| m.request_focus(Id::new("search")));
            return;
        }
        for (code, way) in [
            (Key::ArrowLeft, vec2(-1., 0.)),
            (Key::ArrowRight, vec2(1., 0.)),
            (Key::ArrowUp, vec2(0., -1.)),
            (Key::ArrowDown, vec2(0., 1.)),
        ] {
            if key(code) {
                disk.step(way);
            }
        }
        if key(Key::Backspace)
            && let Some(above) = disk.above()
        {
            disk.go(above);
            return;
        }
        let Some((path, folder)) = disk.picked() else {
            return;
        };
        let reveal = |m: Modifiers| ctx.input_mut(|i| i.consume_key(m, Key::Enter));
        let action = if actions::path_key(ctx) {
            Action::Copy
        } else if let Some(action) = actions::files_key(ctx) {
            action
        } else if reveal(Modifiers::SHIFT) || (MAC && reveal(Modifiers::COMMAND)) {
            Action::Reveal
        } else if key(Key::Enter) {
            if folder {
                disk.go(Some(path));
                return;
            }
            Action::Open
        } else if key(Key::Space) || key(Key::F3) {
            Action::Preview
        } else {
            return;
        };
        self.act(ctx, action, vec![path]);
    }

    // A location goes by the name it has at the side.
    pub(super) fn place_name(&self, path: &Path) -> String {
        let known = self.locations.iter().find(|l| l.2 == path);
        known.map_or_else(
            || {
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                )
            },
            |l| l.0.clone(),
        )
    }

    pub(super) fn usage_view(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let snapshot = self.results.snapshot.clone();
        let Some(mut disk) = self.disk.take() else {
            return;
        };
        if let Some(mut view) = disk.duplicates.take() {
            self.duplicates_view(ui, &mut view, w, h);
            disk.duplicates = Some(view);
            self.disk = Some(disk);
            let ctx = ui.ctx().clone();
            return self.duplicates_wishes(&ctx);
        }
        if !self.loading {
            disk.refresh(ui.ctx(), &snapshot);
        }
        let left = self.sidebar_width()
            + if self.prefs.sidebar_expanded {
                24.
            } else {
                16.
            };
        let right = w - 24.;
        let mut wish = None;
        self.usage_head(ui, &disk, left, right, &mut wish);
        let made = disk.made.as_ref().filter(|m| m.of == disk.at);
        // The note takes a second line in a narrow window.
        let note = ui.painter().layout(
            NOTE.into(),
            FontId::proportional(12.),
            muted(),
            right - left,
        );
        let bottom = h - 41. - (note.size().y - 15.).max(0.);
        match made.and_then(|m| m.usage.as_ref()) {
            Some(usage) if usage.bytes > 0 => {
                let y = kinds(ui, usage, left, right, &mut wish);
                let list = right - left > 640. && !usage.largest.is_empty();
                let edge = if list { right - LIST - 20. } else { right };
                let area = Rect::from_min_max(pos2(left, y), pos2(edge, bottom - 38.));
                let mut areas = vec![];
                let whole = disk.at.as_deref().map(|p| self.place_name(p));
                let whole = whole.as_deref().unwrap_or("everything");
                self.map(
                    ui,
                    usage,
                    whole,
                    area,
                    &mut disk.chosen,
                    &mut disk.clicks,
                    &mut areas,
                    &mut wish,
                );
                disk.areas = areas;
                if list {
                    let r = Rect::from_min_max(pos2(right - LIST, y), pos2(right, bottom - 38.));
                    self.largest(
                        ui,
                        usage,
                        r,
                        &disk.at,
                        &mut disk.chosen,
                        &mut disk.clicks,
                        &mut wish,
                    );
                }
            }
            got => {
                disk.areas.clear();
                let scanning = self.first_scan();
                let nowhere = self.config.roots.is_empty();
                let empty = !scanning && (nowhere || snapshot.count == 0);
                // A blink before the first answer is not worth a word.
                let text = match (got, made) {
                    _ if scanning => Some((
                        "Still indexing",
                        "Sizes are added up when the first scan is done.",
                    )),
                    _ if nowhere => Some(("Choose a location", "Add a folder in Settings.")),
                    _ if empty => Some((
                        "No files indexed",
                        "Check your locations and folder permissions in Settings.",
                    )),
                    (Some(_), _) => Some((
                        "Nothing here takes any space",
                        "No file in here has any content.",
                    )),
                    (None, Some(_)) => Some((
                        "Not in the index",
                        "This folder is excluded, unreadable or gone.",
                    )),
                    _ => None,
                };
                if let Some((title, about)) = text {
                    let center = pos2((left + right) / 2., (150. + bottom) / 2.);
                    let p = ui.painter();
                    p.circle_filled(center - vec2(0., 53.), 32., select());
                    symbol(p, center - vec2(0., 53.), 31., blue(), Icon::Usage);
                    p.text(center, Align2::CENTER_CENTER, title, bold(19.), ink());
                    p.text(
                        center + vec2(0., 30.),
                        Align2::CENTER_CENTER,
                        about,
                        FontId::proportional(14.),
                        muted(),
                    );
                    if empty {
                        let place = Rect::from_center_size(center + vec2(0., 74.), vec2(135., 32.));
                        let mut button = ui.new_child(
                            UiBuilder::new()
                                .max_rect(place)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        if action_sized(&mut button, "Open settings", true, 135.).clicked() {
                            wish = Some(Wish::Settings);
                        }
                    }
                }
            }
        }
        ui.painter().galley(pos2(left, bottom - 26.), note, muted());
        let ctx = ui.ctx().clone();
        match wish {
            Some(Wish::Close) => {
                self.close_usage();
                return;
            }
            Some(Wish::Settings) => self.settings(&ctx),
            Some(Wish::Into(to)) => {
                disk.go(to);
                ctx.request_repaint();
            }
            Some(Wish::Duplicates(at)) => {
                self.disk = Some(disk);
                return self.show_duplicates(&ctx, at);
            }
            // The view is left for the list.
            Some(Wish::Act(Action::Within, path)) => return self.search_in(&ctx, path),
            Some(Wish::Act(action, path)) => {
                disk.chosen = Some(path.clone());
                self.act(&ctx, action, vec![path]);
            }
            Some(Wish::Kind(kind)) => {
                self.query = Query {
                    kind: Some(kind),
                    scope: disk.at.clone(),
                    sort: Sort::Size,
                    descending: true,
                    ..Query::default()
                };
                self.focus = true;
                return;
            }
            None => {}
        }
        self.disk = Some(disk);
    }

    // Where this is, step by step, and all it takes.
    fn usage_head(&self, ui: &mut Ui, disk: &Disk, left: f32, right: f32, wish: &mut Option<Wish>) {
        let y = 95.;
        let p = ui.painter().clone();
        if icon_button(
            ui,
            rect(right - 32., y - 16., 32., 32.),
            Icon::Close,
            "Close disk usage  ·  Esc",
        )
        .clicked()
        {
            *wish = Some(Wish::Close);
        }
        let mut end = right - 44.;
        if disk.made.as_ref().is_some_and(|m| m.usage.is_some()) {
            let words = "Find duplicates";
            let font = FontId::proportional(13.);
            let wide = p.layout_no_wrap(words.into(), font.clone(), ink()).size().x;
            let r = rect(end - wide - 20., y - 14., wide + 20., 28.);
            let resp = ui
                .interact(r, Id::new("usage duplicates"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if resp.hovered() {
                p.rect_filled(r, 7, hover());
            }
            label(&p, pos2(r.left() + 10., y), words, font, blue());
            accessible(ui, &resp, words, None);
            if resp.clicked() {
                *wish = Some(Wish::Duplicates(disk.at.clone()));
            }
            resp.on_hover_text("Find files here that hold the same");
            end = r.left() - 8.;
        }
        if let Some(usage) = disk.made.as_ref().and_then(|m| m.usage.as_ref()) {
            let size = p.text(
                pos2(end, y),
                Align2::RIGHT_CENTER,
                platform::bytes(usage.bytes),
                bold(21.),
                ink(),
            );
            let files = if usage.files == 1 { "file" } else { "files" };
            let count = p.text(
                pos2(size.left() - 12., y + 1.),
                Align2::RIGHT_CENTER,
                format!("{} {files}", number(usage.files as usize)),
                FontId::proportional(13.),
                muted(),
            );
            end = count.left() - 16.;
        }
        // Every folder on the way here, the last first.
        let none = vec![];
        let locations = disk.made.as_ref().map_or(&none, |m| &m.locations);
        let mut steps: Vec<(String, Option<PathBuf>)> = vec![];
        if let Some(at) = &disk.at {
            for folder in at.ancestors() {
                steps.push((self.place_name(folder), Some(folder.to_owned())));
                if locations.iter().any(|l| l == folder) || locations.is_empty() {
                    break;
                }
            }
        }
        if disk.at.is_none() || locations.len() > 1 {
            let name = match &locations[..] {
                [only] => self.place_name(only),
                _ => "All locations".into(),
            };
            steps.push((name, None));
        }
        let mut x = left;
        if let Some(above) = disk.above() {
            if icon_button(
                ui,
                rect(x - 6., y - 16., 32., 32.),
                Icon::Up,
                "Up one folder  ·  Backspace",
            )
            .clicked()
            {
                *wish = Some(Wish::Into(above));
            }
            x += 32.;
        }
        // The nearest are kept when they do not all fit.
        let font = |last| {
            if last {
                bold(21.)
            } else {
                FontId::proportional(16.)
            }
        };
        let width = |n: usize, name: &str| {
            let name = name.to_owned();
            p.layout_no_wrap(name, font(n == 0), ink()).size().x
        };
        let mut fits = 1;
        let mut used = width(0, &steps[0].0);
        while fits < steps.len() {
            used += width(fits, &steps[fits].0) + 26.;
            if x + used > end - 26. {
                break;
            }
            fits += 1;
        }
        let next = |x: &mut f32| {
            let at = pos2(*x + 13., y + 1.);
            let s = Stroke::new(1.5_f32, muted());
            p.line_segment([at + vec2(-2.5, -4.), at + vec2(1.5, 0.)], s);
            p.line_segment([at + vec2(1.5, 0.), at + vec2(-2.5, 4.)], s);
            *x += 26.;
        };
        if fits < steps.len() {
            label(&p, pos2(x, y), "…", font(false), muted());
            x += 12.;
            next(&mut x);
        }
        for (n, (name, to)) in steps[..fits].iter().enumerate().rev() {
            let wide = width(n, name).min(end - x);
            if n == 0 {
                clipped(&p, pos2(x, y), wide + 1., name, font(true), ink());
                break;
            }
            let r = rect(x - 5., y - 14., wide + 10., 28.);
            let resp = ui
                .interact(r, Id::new(("usage step", n)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if resp.hovered() {
                p.rect_filled(r, 7, hover());
            }
            let c = if resp.hovered() { blue() } else { muted() };
            label(&p, pos2(x, y), name, font(false), c);
            accessible(ui, &resp, &format!("Go to {name}"), None);
            if resp.clicked() {
                *wish = Some(Wish::Into(to.clone()));
            }
            x += wide;
            next(&mut x);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn map(
        &self,
        ui: &mut Ui,
        usage: &Usage,
        whole: &str,
        area: Rect,
        chosen: &mut Option<PathBuf>,
        clicks: &mut Clicks,
        areas: &mut Vec<(Rect, PathBuf, bool)>,
        wish: &mut Option<Wish>,
    ) {
        // Slivers join the smaller items instead of littering a corner.
        let points = f64::from(area.width() * area.height()) / usage.bytes.max(1) as f64;
        let seen = usage
            .items
            .iter()
            .take_while(|i| i.bytes as f64 * points >= f64::from(LEAST))
            .count();
        let (mut count, mut bytes) = usage.smaller;
        for item in &usage.items[seen..] {
            (count, bytes) = (count + 1, bytes + item.bytes);
        }
        let parts = usage.items[..seen].iter().map(|i| i.bytes as f64).collect();
        // Never so small that it cannot be seen to be there.
        let least = f64::from(LEAST) / points;
        let rest = if bytes > 0 {
            (bytes as f64).max(least)
        } else {
            0.
        };
        let (places, rest) = divide_with(parts, rest, area.expand(2.));
        let p = ui.painter().with_clip_rect(area.expand(3.));
        let dark = ui.visuals().dark_mode;
        if let Some(place) = rest {
            let r = place.shrink(2.);
            p.rect_filled(r, 7, hover());
            let text = if count == 1 {
                "1 smaller item".into()
            } else {
                format!("{} smaller items", number(count as usize))
            };
            caption(&p, r, &text, &platform::bytes(bytes), muted(), muted());
            let resp = ui.interact(r, Id::new("usage smaller"), Sense::hover());
            resp.on_hover_text(format!("{text}\n{}", platform::bytes(bytes)));
        }
        for (item, place) in usage.items[..seen].iter().zip(&places) {
            let r = place.shrink(2.);
            let folder = item.kind == Kind::Folder;
            let resp = ui
                .interact(r, Id::new(("usage area", &item.path)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let over = resp.contains_pointer();
            let c = color(item.mostly);
            let base = strength(folder, dark);
            p.rect_filled(r, 7, tint(item.mostly, base + if over { OVER } else { 0. }));
            let mut tip = item;
            // What a folder holds, where there is room to tell it apart.
            let inner = Rect::from_min_max(r.min + vec2(5., 27.), r.max - vec2(5., 5.));
            if folder && inner.width() > 34. && inner.height() > 22. {
                let points = f64::from(inner.width() * inner.height()) / item.bytes.max(1) as f64;
                let parts: Vec<f64> = item.inside.iter().map(|i| i.bytes as f64).collect();
                let rest = (item.bytes as f64 - parts.iter().sum::<f64>()).max(0.);
                let (places, rest) = divide_with(parts, rest, inner.expand(1.));
                if let Some(r) = rest.map(|r| r.shrink(1.))
                    && r.width() > 3.
                    && r.height() > 3.
                {
                    p.rect_filled(r, 4, tint(item.mostly, base + 0.06));
                    if r.width() > 84. && r.height() > 19. {
                        let at = pos2(r.left() + 7., r.top() + 12.);
                        let font = FontId::proportional(11.5);
                        label(&p, at, "Smaller items", font, muted());
                    }
                }
                for (one, place) in item.inside.iter().zip(places) {
                    let r = place.shrink(1.);
                    if one.bytes as f64 * points < 24. || r.width() < 3. || r.height() < 3. {
                        continue;
                    }
                    let strong = if dark { 0.4 } else { 0.3 };
                    p.rect_filled(r, 4, tint(one.mostly, strong));
                    if ui.rect_contains_pointer(place) {
                        tip = one;
                        p.rect_stroke(
                            r,
                            4,
                            Stroke::new(1_f32, color(one.mostly)),
                            StrokeKind::Inside,
                        );
                    }
                    if r.width() > 54. && r.height() > 19. {
                        let at = if r.height() > 30. {
                            pos2(r.left() + 7., r.top() + 12.)
                        } else {
                            pos2(r.left() + 7., r.center().y)
                        };
                        clipped(
                            &p,
                            at,
                            r.width() - 14.,
                            &one.name,
                            FontId::proportional(11.5),
                            text_color(),
                        );
                    }
                }
                caption(
                    &p,
                    rect(r.left(), r.top(), r.width(), 27.),
                    &self.item_name(item),
                    &platform::bytes(item.bytes),
                    ink(),
                    size_color(folder),
                );
            } else {
                caption(
                    &p,
                    r,
                    &self.item_name(item),
                    &platform::bytes(item.bytes),
                    ink(),
                    size_color(folder),
                );
            }
            let picked = chosen.as_ref() == Some(&item.path);
            if picked {
                p.rect_stroke(r, 7, Stroke::new(2_f32, blue()), StrokeKind::Inside);
            } else if over {
                p.rect_stroke(r, 7, Stroke::new(1_f32, c), StrokeKind::Inside);
            }
            let says = format!(
                "{}, {}, {} of {whole}",
                self.item_name(item),
                platform::bytes(item.bytes),
                share(item.bytes, usage.bytes)
            );
            accessible(ui, &resp, &says, Some(picked));
            let click = resp.clicked().then(|| clicks.of(&item.path, &resp));
            // Going into a folder puts other items under the pointer, which
            // the rest of a double click is not for.
            if click.is_some_and(|c| c != Click::Late) {
                if folder {
                    *wish = Some(Wish::Into(Some(item.path.clone())));
                } else if resp.clicked_by(PointerButton::Primary) {
                    *chosen = Some(item.path.clone());
                } else {
                    *wish = Some(Wish::Act(Action::Open, item.path.clone()));
                }
            }
            if click == Some(Click::Second) && !folder {
                *wish = Some(Wish::Act(Action::Open, item.path.clone()));
            }
            if resp.secondary_clicked() {
                *chosen = Some(item.path.clone());
            }
            areas.push((r, item.path.clone(), folder));
            menu(&resp, item, wish);
            resp.on_hover_ui_at_pointer(|ui| {
                let (of, all) = if std::ptr::eq(tip, item) {
                    (whole.to_owned(), usage.bytes)
                } else {
                    (self.item_name(item), item.bytes)
                };
                ui.label(RichText::new(self.item_name(tip)).font(bold(14.)));
                ui.label(format!(
                    "{}, {} of {of}",
                    platform::bytes(tip.bytes),
                    share(tip.bytes, all)
                ));
                if tip.kind == Kind::Folder {
                    ui.label(
                        RichText::new(match tip.mostly {
                            Some(kind) => format!("Mostly {}", plural(kind).to_lowercase()),
                            None => "A mix of files".into(),
                        })
                        .color(muted()),
                    );
                }
            });
        }
    }

    fn item_name(&self, item: &Taken) -> String {
        match self.locations.iter().find(|l| l.2 == item.path) {
            Some(known) if self.config.roots.contains(&item.path) => known.0.clone(),
            _ => item.name.clone(),
        }
    }

    // The biggest files at any depth, each with where it is.
    #[allow(clippy::too_many_arguments)]
    fn largest(
        &self,
        ui: &mut Ui,
        usage: &Usage,
        area: Rect,
        root: &Option<PathBuf>,
        chosen: &mut Option<PathBuf>,
        clicks: &mut Clicks,
        wish: &mut Option<Wish>,
    ) {
        label(
            ui.painter(),
            pos2(area.left(), area.top() + 9.),
            "Biggest files",
            bold(13.),
            ink(),
        );
        const ROW: f32 = 46.;
        let body = Rect::from_min_max(area.min + vec2(0., 30.), area.max);
        let mut body = ui.new_child(UiBuilder::new().max_rect(body));
        body.spacing_mut().item_spacing.y = 0.;
        ScrollArea::vertical()
            .id_salt("usage files")
            .auto_shrink([false; 2])
            .show_rows(&mut body, ROW, usage.largest.len(), |ui, rows| {
                for item in &usage.largest[rows] {
                    let size = vec2(ui.available_width(), ROW);
                    let (raw, _) = ui.allocate_exact_size(size, Sense::hover());
                    let r = Rect::from_min_max(
                        raw.min + vec2(0., 1.),
                        pos2(raw.right() - 8., raw.bottom() - 1.),
                    );
                    let resp = ui
                        .interact(r, Id::new(("usage file", &item.path)), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    let picked = chosen.as_ref() == Some(&item.path);
                    let p = ui.painter();
                    if picked || resp.contains_pointer() {
                        p.rect_filled(r, 8, if picked { select() } else { hover() });
                    }
                    let y = r.center().y;
                    file_icon(
                        p,
                        pos2(r.left() + 19., y),
                        item.kind,
                        &item.name.to_lowercase(),
                    );
                    let size = p.text(
                        pos2(r.right() - 8., y - 8.),
                        Align2::RIGHT_CENTER,
                        platform::bytes(item.bytes),
                        FontId::proportional(12.),
                        text_color(),
                    );
                    let x = r.left() + 39.;
                    clipped(
                        p,
                        pos2(x, y - 8.),
                        size.left() - x - 8.,
                        &item.name,
                        FontId::proportional(13.),
                        ink(),
                    );
                    let folder = item.path.parent().unwrap_or(&item.path);
                    let inner = root.as_ref().and_then(|r| folder.strip_prefix(r).ok());
                    let place = match inner.or_else(|| {
                        let home = self.home.as_ref()?;
                        folder.strip_prefix(home).ok()
                    }) {
                        Some(rest) if rest.as_os_str().is_empty() => "Here".into(),
                        Some(rest) => rest.display().to_string(),
                        None => folder.display().to_string(),
                    };
                    clipped(
                        p,
                        pos2(x, y + 9.),
                        r.right() - x - 8.,
                        &place,
                        FontId::proportional(11.5),
                        muted(),
                    );
                    let says = format!("{}, {}", item.name, platform::bytes(item.bytes));
                    accessible(ui, &resp, &says, Some(picked));
                    if resp.clicked() || resp.secondary_clicked() {
                        *chosen = Some(item.path.clone());
                    }
                    let click = resp.clicked().then(|| clicks.of(&item.path, &resp));
                    if click == Some(Click::Second)
                        || (resp.clicked() && !resp.clicked_by(PointerButton::Primary))
                    {
                        *wish = Some(Wish::Act(Action::Open, item.path.clone()));
                    }
                    menu(&resp, item, wish);
                    resp.on_hover_text(item.path.display().to_string());
                }
            });
    }
}

// The name of an area and its size after it, or beneath where it is narrow.
fn caption(p: &Painter, r: Rect, name: &str, size: &str, c: Color32, faint: Color32) {
    if r.width() < 40. || r.height() < 18. {
        return;
    }
    let font = FontId::proportional(12.);
    let size = p.layout_no_wrap(size.to_owned(), font.clone(), faint);
    let room = r.width() - 18.;
    let low = r.height() < 44.;
    let y = if low { r.center().y } else { r.top() + 15. };
    let name = {
        let mut job = epaint::text::LayoutJob::simple_singleline(name.to_owned(), bold(12.5), c);
        job.wrap.max_width = room;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        p.layout_job(job)
    };
    let beside = name.size().x + 8. + size.size().x <= room;
    let after = pos2(r.left() + 9. + name.size().x + 8., y - size.size().y / 2.);
    p.galley(pos2(r.left() + 9., y - name.size().y / 2.), name, c);
    if beside {
        p.galley(after, size, faint);
    } else if !low && size.size().x <= room {
        p.galley(pos2(r.left() + 9., y + 9.), size, faint);
    }
}

// The kinds of file as one bar, each with its name and size beneath. They
// tell the colours of the map as well. Returns where the map may begin.
fn kinds(ui: &mut Ui, usage: &Usage, left: f32, right: f32, wish: &mut Option<Wish>) -> f32 {
    let p = ui.painter().clone();
    let (y, width) = (124., right - left);
    let shown: Vec<_> = usage.kinds.iter().filter(|k| k.2 > 0).collect();
    let mut x = left;
    for (n, (kind, _, bytes)) in shown.iter().enumerate() {
        let wide = width * (*bytes as f64 / usage.bytes.max(1) as f64) as f32;
        let end = if n + 1 == shown.len() {
            right
        } else {
            x + wide
        };
        let bar = Rect::from_min_max(pos2(x, y), pos2((end - 2.).max(x + 1.), y + 9.));
        p.rect_filled(
            bar.intersect(rect(left, y, width, 9.)),
            3,
            color(Some(*kind)),
        );
        x = end;
    }
    let mut x = left;
    for (kind, files, bytes) in shown {
        let name = p.layout_no_wrap(plural(*kind).into(), FontId::proportional(12.5), ink());
        let size = p.layout_no_wrap(platform::bytes(*bytes), FontId::proportional(12.5), muted());
        let wide = 16. + name.size().x + 6. + size.size().x;
        if x + wide > right {
            break;
        }
        let r = rect(x - 6., y + 15., wide + 12., 26.);
        let resp = ui
            .interact(r, Id::new(("usage kind", *kind as u8)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if resp.hovered() {
            p.rect_filled(r, 7, hover());
        }
        let line = r.center().y;
        p.circle_filled(pos2(x + 5., line), 4.5, color(Some(*kind)));
        let after = x + 16. + name.size().x + 6.;
        p.galley(pos2(x + 16., line - name.size().y / 2.), name, ink());
        p.galley(pos2(after, line - size.size().y / 2.), size, muted());
        let says = format!("Show {} by size", plural(*kind).to_lowercase());
        accessible(ui, &resp, &says, None);
        if resp.clicked() {
            *wish = Some(Wish::Kind(*kind));
        }
        resp.on_hover_text(format!(
            "{} {}, {}. Click to list them by size.",
            number(*files as usize),
            if *files == 1 { "file" } else { "files" },
            share(*bytes, usage.bytes)
        ));
        x += wide + 22.;
    }
    y + 52.
}

#[test]
fn areas_keep_their_proportions_and_fill_the_whole() {
    let area = rect(10., 20., 600., 400.);
    for parts in [
        vec![1.],
        vec![6., 6., 4., 3., 2., 2., 1.],
        vec![1e12, 5e9, 5e9, 1e3, 1., 0.],
        (1..60).rev().map(f64::from).collect(),
    ] {
        let total: f64 = parts.iter().sum();
        let places = divide(&parts, area);
        assert_eq!(places.len(), parts.len());
        let mut sum = 0.;
        for (part, r) in parts.iter().zip(&places) {
            let size = f64::from(r.width()) * f64::from(r.height());
            assert!((size - part / total * 240_000.).abs() < 40., "{part} {r:?}");
            assert!(area.expand(0.1).contains_rect(*r), "{r:?}");
            sum += size;
        }
        assert!((sum - 240_000.).abs() < 60.);
    }
    assert_eq!(divide(&[0., 0.], area).len(), 2);
    let (places, rest) = divide_with(vec![5., 1.], 3., area);
    assert!(places[0].area() > rest.unwrap().area() && rest.unwrap().area() > places[1].area());
}

#[test]
fn sizes_on_areas_can_be_read() {
    let light = |c: Color32| {
        let of = |v: u8| {
            let v = f64::from(v) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * of(c.r()) + 0.7152 * of(c.g()) + 0.0722 * of(c.b())
    };
    for dark in [false, true] {
        palette(dark);
        for kind in LIBRARY.map(|l| l.2).into_iter().chain([Some(Kind::Other)]) {
            for (folder, more) in [(false, 0.), (false, OVER), (true, 0.), (true, OVER)] {
                let area = light(tint(kind, strength(folder, dark) + more));
                let text = light(size_color(folder));
                let ratio = (area.max(text) + 0.05) / (area.min(text) + 0.05);
                assert!(
                    ratio >= 4.5,
                    "{ratio:.2} dark {dark} {kind:?} folder {folder} {more}"
                );
            }
        }
    }
    palette(false);
}
