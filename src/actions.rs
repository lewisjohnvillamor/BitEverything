//! What can be done with results: picking them, and acting on the files
//! picked. Every action is given paths, never rows, so a list that changes
//! meanwhile cannot put another file in the place of one.
use super::*;
use crate::{
    rename::{self, rename},
    trash::{self, MOVE_TO_TRASH, TRASH, Went, promise, trash},
};
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

/// Opening more than this at once asks first.
const ASK: usize = 10;
/// And more than this is not done, since each may start a program.
const MOST: usize = 100;
/// How many rows Ctrl A picks at most. Each one's path is kept.
const ALL: usize = 100_000;
/// Height of the bar shown while several rows are picked.
pub(super) const BAR: f32 = 46.;

/// A file whose name is being typed anew in its row.
#[derive(Debug, PartialEq)]
pub(super) struct Renaming {
    path: PathBuf,
    text: String,
    // Just begun, so the part before the extension is to be selected.
    fresh: bool,
    // Whether its row was drawn in this frame, and in how many it was not.
    drawn: bool,
    missed: u8,
}

/// What a click on an item is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Click {
    First,
    // The second of a double click, on the same item as the first.
    Second,
    // One that follows others so soon that it belongs to them, on an item
    // that has come under the pointer since, or a third on one item.
    Late,
}

/// Which item a run of quick clicks began on. The window system counts them
/// by where the pointer is, and what lies there can change between two.
#[derive(Default)]
pub(super) struct Clicks {
    first: Option<PathBuf>,
    // Whether an item was clicked in this frame.
    fresh: bool,
}

impl Clicks {
    /// Take in a click on `path`, the `nth` in quick succession.
    pub(super) fn on(&mut self, path: &Path, nth: usize) -> Click {
        self.fresh = true;
        if nth < 2 {
            self.first = Some(path.to_owned());
            return Click::First;
        }
        match nth == 2 && self.first.as_deref() == Some(path) {
            true => Click::Second,
            false => Click::Late,
        }
    }

    /// The same from what egui says of an item just clicked.
    pub(super) fn of(&mut self, path: &Path, resp: &Response) -> Click {
        let nth = match (resp.double_clicked(), resp.triple_clicked()) {
            (true, _) => 2,
            (_, true) => 3,
            _ => 1,
        };
        self.on(path, nth)
    }

    /// At the end of a frame: a click that no item took was elsewhere, such
    /// as in a dialog. It may be the first of two, the second on an item, so
    /// the item clicked before that is forgotten.
    pub(super) fn settle(&mut self, ctx: &Context) {
        if !std::mem::take(&mut self.fresh) && ctx.input(|i| i.pointer.any_click()) {
            self.first = None;
        }
    }
}

/// A path as it is shown, with ~ for the home folder.
pub(super) fn homely(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Between a name and its folder.
const GAP: f32 = 12.;

/// Paths or names, one a line.
pub(super) fn lines(paths: &[PathBuf]) -> String {
    let all: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    all.join("\n")
}

pub(super) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A name in a sentence, not longer than a message has room for.
pub(super) fn quoted(path: &Path) -> String {
    let name = name(path);
    if name.chars().count() <= 40 {
        return format!("“{name}”");
    }
    let start: String = name.chars().take(38).collect();
    format!("“{start}…”")
}

/// Two searches in quotes, cut to where they differ if there is no room for
/// all of both.
pub(super) fn apart(typed: &str, shown: &str) -> [String; 2] {
    const ROOM: usize = 28;
    let both = [typed, shown].map(|text| text.chars().collect::<Vec<_>>());
    let same = both[0].iter().zip(&both[1]).take_while(|(a, b)| a == b);
    let same = &both[0][..same.count()];
    let word = same.iter().rposition(|c| c.is_whitespace());
    let from = word.map_or(0, |space| space + 1);
    let long = both.iter().any(|text| text.len() > ROOM);
    both.map(|text| {
        let from = if long { from } else { 0 };
        let part: String = text[from..].iter().take(ROOM).collect();
        let before = if from > 0 { "…" } else { "" };
        let after = if text.len() > from + ROOM { "…" } else { "" };
        format!("“{before}{part}{after}”")
    })
}

fn items(n: usize) -> String {
    match n {
        1 => "1 item".into(),
        n => format!("{} items", number(n)),
    }
}

/// `paths` without those inside another of them, which go with it.
fn outermost(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let all: std::collections::HashSet<_> = paths.iter().cloned().collect();
    paths
        .into_iter()
        .filter(|p| !p.ancestors().skip(1).any(|above| all.contains(above)))
        .collect()
}

/// What became of moving `paths` to the trash, in a sentence. Only the first
/// that stays is named, so `why` may take its time to say more of it.
pub(super) fn moved(
    paths: &[PathBuf],
    mut each: impl FnMut(&Path) -> Result<Went, String>,
    why: impl FnOnce(&Path, String) -> String,
) -> News {
    let mut stayed: Option<(&Path, String)> = None;
    let mut lost = vec![];
    let mut done = 0;
    for path in paths {
        match each(path) {
            Ok(Went::ToTrash) => done += 1,
            Ok(Went::ForGood) => lost.push(path),
            Err(e) if stayed.is_none() => stayed = Some((path, e)),
            Err(_) => {}
        }
    }
    let stayed = stayed.map(|(path, e)| (path, why(path, e)));
    // What cannot be brought back comes first.
    let lost = match &lost[..] {
        [] => String::new(),
        [one] => format!(
            "{} was deleted for good. The {TRASH} did not take it. ",
            quoted(one)
        ),
        some => format!(
            "{} were deleted for good. The {TRASH} did not take them. ",
            items(some.len())
        ),
    };
    if !lost.is_empty() && done == 0 && stayed.is_none() {
        return News::Failed(lost.trim_end().into());
    }
    let well = lost.is_empty() && stayed.is_none();
    let rest = match (stayed, paths) {
        (None, all) if !lost.is_empty() => {
            format!("Moved {} of {}.", number(done), items(all.len()))
        }
        (None, [one]) => format!("Moved {} to the {TRASH}", quoted(one)),
        (None, all) => format!("Moved {} to the {TRASH}", items(all.len())),
        (Some((path, e)), [_]) => format!("{} was not moved. {e}", quoted(path)),
        (Some((path, e)), all) => format!(
            "Moved {} of {}. {} was not moved. {e}",
            number(done),
            items(all.len()),
            quoted(path)
        ),
    };
    match well {
        true => News::Done(rest),
        false => News::Failed(lost + &rest),
    }
}

/// Types the system runs as programs or settings rather than opens as
/// documents.
fn runs(path: &Path) -> bool {
    const RUNS: &[&str] = &[
        "exe",
        "com",
        "scr",
        "pif",
        "msi",
        "msp",
        "msix",
        "msixbundle",
        "appx",
        "appxbundle",
        "appinstaller",
        "application",
        "appref-ms",
        "bat",
        "cmd",
        "ps1",
        "psm1",
        "vbs",
        "vbe",
        "js",
        "jse",
        "wsf",
        "wsh",
        "hta",
        "cpl",
        "msc",
        "reg",
        "inf",
        "scf",
        "lnk",
        "url",
        "library-ms",
        "settingcontent-ms",
        "jar",
        "app",
        "command",
        "tool",
        "terminal",
        "workflow",
        "pkg",
        "mpkg",
        "sh",
        "desktop",
        "appimage",
        "run",
        "py",
        "pyw",
        "pyz",
        "pyzw",
        "chm",
        "vb",
        "ws",
        "xll",
        "diagcab",
    ];
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    RUNS.contains(&ext.as_str())
}

/// Ask where to write the results, or say why that is not possible.
fn pick_file() -> Result<Option<PathBuf>, String> {
    let dialog = || {
        rfd::FileDialog::new()
            .add_filter("Spreadsheet (CSV)", &["csv"])
            .add_filter("List of paths", &["txt"])
            .set_file_name("BitEverything results.csv")
            .save_file()
    };
    #[cfg(not(target_os = "linux"))]
    return Ok(dialog());
    // As with folders, no dialog at all comes back at once.
    #[cfg(target_os = "linux")]
    {
        let start = Instant::now();
        let file = dialog();
        if file.is_none() && start.elapsed() < Duration::from_millis(700) {
            return Err("No file dialog is available on this system.".into());
        }
        Ok(file)
    }
}

/// Which view an item is in.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum From {
    List,
    /// It goes into a folder on Enter and has no row to rename.
    Usage,
    /// There the space selects a file. So many go to the trash with it.
    Duplicates(usize),
}

/// What a right click offers for `n` items, `folders` of which are folders.
pub(super) fn menu(ui: &mut Ui, n: usize, folders: usize, from: From) -> Option<Action> {
    ui.set_min_width(190.);
    let one = n == 1;
    let folder = one && folders == 1;
    let mut chosen = None;
    let mut entry = |ui: &mut Ui, text: &str, key: &str, does: Action| {
        if ui
            .add(Button::new(text).shortcut_text(RichText::new(key).size(12.)))
            .clicked()
        {
            chosen = Some(does);
            ui.close();
        }
    };
    if n == 0 {
        // It has gone from the disk while the menu was open.
        ui.label("No longer there");
        return None;
    }
    let count = items(n);
    if one {
        let inside = from == From::Usage && folder;
        if inside {
            entry(ui, "Look inside", OPEN_KEY, Action::Usage);
        }
        entry(ui, "Open", if inside { "" } else { OPEN_KEY }, Action::Open);
        if shell::OPEN_WITH && !folder {
            entry(ui, "Open with…", "", Action::OpenWith);
        }
        let key = match from {
            From::Duplicates(_) => "F3",
            _ => "Space",
        };
        entry(ui, "Preview", key, Action::Preview);
        entry(ui, REVEAL, REVEAL_KEY, Action::Reveal);
        if folder {
            entry(ui, "Search in this folder", "", Action::Within);
        }
        if folder && !inside {
            entry(ui, "Disk usage", &format!("{MOD} U"), Action::Usage);
        }
        if folder {
            entry(ui, "Find duplicates", "", Action::Duplicates);
        }
    } else {
        entry(ui, &format!("Open {count}"), OPEN_KEY, Action::Open);
    }
    ui.separator();
    let copy = if one {
        "Copy".to_owned()
    } else {
        format!("Copy {count}")
    };
    entry(ui, &copy, &format!("{MOD} C"), Action::CopyFiles);
    if paste::can_cut() {
        entry(ui, "Cut", &format!("{MOD} X"), Action::Cut);
    }
    let (path, name) = if one {
        ("Copy full path", "Copy name")
    } else {
        ("Copy full paths", "Copy names")
    };
    entry(ui, path, &format!("{MOD} Shift C"), Action::Copy);
    entry(ui, name, "", Action::CopyNames);
    ui.separator();
    if one && from == From::List {
        entry(ui, "Rename", "F2", Action::Rename);
    }
    let key = if MAC { "Cmd Delete" } else { "Delete" };
    let trash = match from {
        From::Duplicates(n) if n > 1 => {
            MOVE_TO_TRASH.replacen("Move", &format!("Move {}", items(n)), 1)
        }
        _ => MOVE_TO_TRASH.into(),
    };
    entry(ui, &trash, key, Action::Trash);
    // Windows shows them for one item only. See src/shell.rs.
    if shell::PROPERTIES && (one || !cfg!(windows)) {
        ui.separator();
        entry(ui, "Properties", "Alt Enter", Action::Properties);
    }
    chosen
}

/// The action on whole files that the keys pressed ask for, if any.
pub(super) fn files_key(ctx: &Context) -> Option<Action> {
    let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
    if key(Modifiers::NONE, Key::Delete) || (MAC && key(Modifiers::COMMAND, Key::Backspace)) {
        return Some(Action::Trash);
    }
    if shell::PROPERTIES && key(Modifiers::ALT, Key::Enter) {
        return Some(Action::Properties);
    }
    // The window system has made these of Ctrl C and Ctrl X.
    let (mut copy, mut cut) = (false, false);
    ctx.input_mut(|i| {
        i.events.retain(|e| match e {
            Event::Copy => {
                copy = true;
                false
            }
            Event::Cut => {
                cut = true;
                false
            }
            _ => true,
        })
    });
    if copy {
        Some(Action::CopyFiles)
    } else {
        (cut && paste::can_cut()).then_some(Action::Cut)
    }
}

/// Whether the keys that copy the full path were pressed.
pub(super) fn path_key(ctx: &Context) -> bool {
    // egui-winit translates Command+C to Copy even with Shift held.
    let copied = ctx.input_mut(|i| {
        if !i.modifiers.shift {
            return false;
        }
        let before = i.events.len();
        i.events.retain(|e| !matches!(e, Event::Copy));
        i.events.len() != before
    });
    copied || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::C))
}

impl App {
    /// What an action is for: what is picked, or before anything is, the row
    /// that Enter would open.
    pub(super) fn targets(&self) -> Vec<PathBuf> {
        if self.waiting {
            vec![]
        } else if self.selection.chosen() {
            self.selection.paths(&self.results)
        } else if self.selected < self.results.hits.len() {
            vec![self.results.path(self.selected)]
        } else {
            vec![]
        }
    }

    /// Whether row `i`, of the file at `path`, is shown as picked.
    pub(super) fn picked_row(&self, i: usize, path: &Path) -> bool {
        if self.selection.chosen() {
            self.selection.contains(path)
        } else {
            self.selected == i
        }
    }

    /// Pick row `i` as a click with these keys held does.
    pub(super) fn pick(&mut self, i: usize, keys: Modifiers) {
        if keys.shift {
            self.selection
                .reach(&self.results, self.selected, i, keys.command);
        } else if keys.command {
            self.selection.toggle(&self.results, i);
        } else {
            self.selection.only(&self.results, i);
        }
        self.all = false;
        self.renamed = None;
        self.row_focus = true;
        self.selected = i;
    }

    /// Clicks on row `i`, of the item at `path`, and whether they ask for it
    /// to be opened. `resp` goes by the path and not the row, so that a press
    /// and what follows it are for one item though the list moves meanwhile.
    pub(super) fn row_input(&mut self, ui: &Ui, i: usize, path: &Path, resp: &Response) -> bool {
        let keys = ui.input(|input| input.modifiers);
        let primary = resp.clicked_by(PointerButton::Primary);
        let click = resp.clicked().then(|| self.clicks.of(path, resp));
        if click.is_some() {
            self.pick(i, if primary { keys } else { Modifiers::NONE });
        } else if resp.secondary_clicked() || resp.drag_started() {
            // On a row already picked, the menu and a drag are for all of
            // them. On another they are for that one.
            if self.selection.contains(path) {
                self.row_focus = true;
                self.selected = i;
            } else {
                self.pick(i, Modifiers::NONE);
            }
        }
        if resp.drag_started() && !self.waiting && self.renaming.is_none() {
            let paths = self.targets();
            if self.all_reachable(&paths) {
                self.searched();
                self.drag = paths;
            }
        }
        let plain = !keys.shift && !keys.command;
        (click == Some(Click::Second) && plain) || (click.is_some() && !primary)
    }

    // Whether the system finds all of these by their paths. Says so if not.
    fn all_reachable(&mut self, paths: &[PathBuf]) -> bool {
        let lost = paths.iter().find(|p| !rename::reachable(p));
        if let Some(path) = lost {
            self.warn(format!(
                "Windows cannot reach {}. {}",
                quoted(path),
                rename::UNREACHABLE
            ));
        }
        lost.is_none()
    }

    /// Move the selection by `delta` rows, or with `reach` its near end.
    pub(super) fn step(&mut self, delta: isize, reach: bool) {
        let Some(last) = self.results.hits.len().checked_sub(1) else {
            return;
        };
        // What was picked has gone. The row now in its place comes next.
        let gone = self.selection.chosen() && self.selection.is_empty();
        let to = self
            .selected
            .saturating_add_signed(if gone { 0 } else { delta })
            .min(last);
        if reach {
            self.selection
                .reach(&self.results, self.selected, to, false);
        } else {
            self.selection.only(&self.results, to);
        }
        self.all = false;
        self.renamed = None;
        self.row_focus = true;
        self.selected = to;
    }

    /// Pick every match. Those not loaded yet are asked for first, once the
    /// files are read where that goes on.
    pub(super) fn pick_all(&mut self) {
        let lacks = match self.waiting {
            true => Lacks::Nothing,
            false => lacks(&self.results),
        };
        self.all = lacks != Lacks::Nothing;
        match lacks {
            Lacks::Nothing => {}
            Lacks::Page => {
                self.query.limit = self.results.total.min(ALL);
                self.worker.submit(self.asking());
                return;
            }
            Lacks::Files => {
                self.notify("All are selected once the files are read.");
                return;
            }
        }
        self.selection.all(&self.results, ALL);
        if self.results.total > ALL {
            self.notify(format!(
                "Selected the first {} of {}",
                number(ALL),
                number(self.results.total)
            ));
        }
    }

    /// Take over the selection into new results of the same search.
    pub(super) fn follow(&mut self, new: &Results) {
        let old = &self.results;
        let row = (self.selected < old.hits.len()).then(|| old.path(self.selected));
        let left = self.selection.follow(old, new);
        let mut at = left.or_else(|| row.and_then(|p| new.position(&p)));
        // A file renamed from here is still the one picked.
        if let Some((from, to)) = &self.renamed {
            if !self.selection.is_empty() {
                // Something else was picked since.
                if !self.selection.contains(from) {
                    self.renamed = None;
                }
            } else if let Some(i) = new.position(to) {
                self.selection.only(new, i);
                at = Some(i);
                self.renamed = None;
            }
        }
        self.selected = at
            .unwrap_or(self.selected)
            .min(new.hits.len().saturating_sub(1));
        if self
            .renaming
            .as_ref()
            .is_some_and(|r| new.position(&r.path).is_none())
        {
            self.renaming = None;
        }
    }

    /// The keys that act on files, once the keys are the list's and not the
    /// search box's.
    pub(super) fn file_keys(&mut self, ctx: &Context, early: bool) {
        let key = |mods, key| ctx.input_mut(|i| i.consume_key(mods, key));
        if key(Modifiers::NONE, Key::F2) {
            self.key_action(ctx, Action::Rename, early);
        }
        // What was picked by hand, never the first row standing in for it.
        let ours = self.row_focus || ctx.memory(|m| m.focused().is_none());
        if !ours || !self.selection.chosen() {
            return;
        }
        if key(Modifiers::COMMAND, Key::A) {
            self.pick_all();
        }
        if let Some(action) = files_key(ctx) {
            self.action(ctx, action);
        }
    }

    /// Whether more than one row is picked.
    pub(super) fn many(&self) -> bool {
        self.selection.len() > 1
    }

    /// Room at the foot of the table for the bar of a selection, or for the
    /// question that is there without one.
    pub(super) fn bar_height(&self) -> f32 {
        let view = self.disk.as_ref().map(|d| d.duplicates.as_ref());
        let shown = match view {
            Some(view) => view.is_some_and(|v| v.barred()),
            None => self.many() && !self.quick || self.offering(),
        };
        if shown { BAR } else { 0. }
    }

    /// How many are picked and how large they are.
    pub(super) fn picked_text(&mut self) -> String {
        let n = self.selection.len();
        let totals = self.results.snapshot.sizes.latest();
        let picked = self.selection.sum(totals.as_ref());
        let what = if picked.folders == n { " folders" } else { "" };
        let mut text = format!("{}{what} selected", number(n));
        if picked.unknown < n {
            text.push_str(&format!("  ·  {}", platform::bytes(picked.bytes)));
            // Such as folders not added up yet, or not indexed.
            text.push_str(match picked.unknown {
                0 => "",
                some if some == picked.folders => " without folders",
                _ => " or more",
            });
        }
        text
    }

    /// The bar below the table while several rows are picked.
    pub(super) fn selection_bar(&mut self, ui: &mut Ui, w: f32, h: f32) {
        if !self.many() {
            return;
        }
        let side = self.sidebar_width();
        let r = rect(side, h - 41. - BAR, w - side, BAR);
        ui.painter().rect_filled(r, 0, surface());
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1_f32, line()));
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(r.shrink2(vec2(24., 0.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 8.;
        let mut chosen = None;
        let place = row.allocate_space(vec2(28., 28.)).1;
        let clear = icon_button(&mut row, place, Icon::Close, "Clear selection").clicked();
        for (text, does) in [
            (MOVE_TO_TRASH, Action::Trash),
            ("Copy", Action::CopyFiles),
            ("Open", Action::Open),
        ] {
            if action_sized(&mut row, text, false, 64.).clicked() {
                chosen = Some(does);
            }
        }
        let left = r.left() + 24.;
        let text = self.picked_text();
        clipped(
            ui.painter(),
            pos2(left, r.center().y),
            row.min_rect().left() - left - 12.,
            &text,
            bold(13.),
            ink(),
        );
        if clear {
            self.all = false;
            self.selection.clear();
        }
        if let Some(does) = chosen {
            self.action(ui.ctx(), does);
        }
    }

    /// What a right click offers for what is picked.
    pub(super) fn menu(&self, ui: &mut Ui) -> Option<Action> {
        menu(
            ui,
            self.selection.len(),
            self.selection.folders(),
            From::List,
        )
    }

    pub(super) fn action(&mut self, ctx: &Context, action: Action) {
        let paths = self.targets();
        if !paths.is_empty() {
            self.searched();
        }
        self.act(ctx, action, paths);
    }

    /// Do `action` with these files and no others.
    pub(super) fn act(&mut self, ctx: &Context, action: Action, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let many = paths.len() > 1;
        // The disk usage view shows locations beside what is in them.
        let root = |p: &&PathBuf| self.config.roots.iter().any(|r| r.starts_with(p));
        if matches!(action, Action::Trash | Action::Cut)
            && let Some(path) = paths.iter().find(root)
        {
            self.warn(format!(
                "{} holds a search location. Remove that in Settings first.",
                quoted(path)
            ));
            return;
        }
        let by_name = matches!(
            action,
            Action::Copy
                | Action::CopyNames
                | Action::Rename
                | Action::Within
                | Action::Usage
                | Action::Duplicates
        );
        if !by_name && !self.all_reachable(&paths) {
            return;
        }
        match action {
            Action::Preview if many => self.notify("Select one item to preview it"),
            Action::Preview => self.preview(ctx, paths[0].clone()),
            Action::Reveal if many => {
                self.notify(format!("Select one item to {}", REVEAL.to_lowercase()))
            }
            Action::Reveal => self.launch(ctx, &paths, true),
            Action::Open if paths.len() > MOST => {
                self.notify(format!("Select {MOST} items or fewer to open them at once"))
            }
            Action::Open => {
                if paths.len() > ASK || paths.iter().any(|p| runs(p)) {
                    self.dialog = Some(Dialog::Open(paths));
                } else {
                    self.launch(ctx, &paths, false);
                }
            }
            Action::OpenWith => shell::open_with(&paths[0], self.later(ctx, "Could not open it.")),
            Action::Properties => {
                shell::properties(&paths, self.later(ctx, "Could not show properties."))
            }
            Action::Copy => {
                ctx.copy_text(lines(&paths));
                self.notify(match paths.len() {
                    1 => "Path copied".to_owned(),
                    n => format!("{} paths copied", number(n)),
                });
            }
            Action::CopyNames => {
                let names: Vec<_> = paths.iter().map(|p| name(p).into()).collect();
                ctx.copy_text(lines(&names));
                self.notify(match names.len() {
                    1 => "Name copied".to_owned(),
                    n => format!("{} names copied", number(n)),
                });
            }
            Action::CopyFiles | Action::Cut => {
                let cut = matches!(action, Action::Cut);
                match paste::files(&paths, cut) {
                    Ok(()) => self.notify(format!(
                        "{} {}. Paste in a folder to {} there.",
                        match &paths[..] {
                            [one] => quoted(one),
                            all => items(all.len()),
                        },
                        if cut { "cut" } else { "copied" },
                        match (cut, many) {
                            (true, false) => "move it",
                            (true, true) => "move them",
                            (false, false) => "put a copy",
                            (false, true) => "put copies",
                        },
                    )),
                    Err(e) => self.warn(e),
                }
            }
            Action::Rename if many => self.notify("Select one item to rename it"),
            Action::Rename => {
                let path = paths[0].clone();
                // The first row, standing in for what is picked, is picked by
                // this, so that it stays so under its new name.
                if !self.selection.chosen() {
                    self.selection.only(&self.results, self.selected);
                }
                self.renaming = Some(Renaming {
                    text: name(&path),
                    path,
                    fresh: true,
                    drawn: false,
                    missed: 0,
                });
                self.show_row(ctx);
            }
            Action::Within => self.search_in(ctx, paths[0].clone()),
            Action::Usage => self.show_usage(ctx, Some(paths[0].clone())),
            Action::Duplicates => self.show_duplicates(ctx, Some(paths[0].clone())),
            Action::Trash => {
                // One may come from elsewhere than the list, several never do.
                let folders = match &paths[..] {
                    [one] => self.is_folder(one),
                    _ => self.selection.folders() > 0,
                };
                self.confirm = true;
                self.dialog = Some(Dialog::Trash(outermost(paths), folders));
            }
        }
    }

    /// Something to call with a problem that comes up after `what` was begun.
    fn later(&self, ctx: &Context, what: &'static str) -> impl FnOnce(String) + Send + 'static {
        let (send, ctx) = (self.news.0.clone(), ctx.clone());
        move |e| {
            let _ = send.send(News::Failed(format!("{what} {e}")));
            ctx.request_repaint();
        }
    }

    // Whether this is a folder, by the index. The disk may take long to say.
    fn is_folder(&self, path: &Path) -> bool {
        match self.results.position(path) {
            Some(i) => self.results.row(i).1.kind() == Kind::Folder,
            // From the disk usage view, which has all folders added up.
            None => {
                let totals = self.results.snapshot.sizes.latest();
                totals.is_some_and(|t| t.folder(path).is_some())
            }
        }
    }

    /// The name of row `i` as a box to type in, while it is being renamed.
    /// Returns whether it was drawn.
    pub(super) fn rename_box(&mut self, ui: &mut Ui, path: &Path, place: Rect) -> bool {
        if self.renaming.as_ref().is_none_or(|r| r.path != path) {
            return false;
        }
        let Some(mut renaming) = self.renaming.take() else {
            return false;
        };
        renaming.drawn = true;
        let id = Id::new("rename");
        ui.painter().rect(
            place,
            4,
            surface(),
            Stroke::new(1.5_f32, blue()),
            StrokeKind::Inside,
        );
        // A space of its own, so that the rows below stay where they are.
        let inner = place.shrink2(vec2(6., 1.));
        let mut space = ui.new_child(UiBuilder::new().max_rect(inner));
        let resp = space.put(
            inner,
            TextEdit::singleline(&mut renaming.text)
                .id(id)
                .frame(false)
                .margin(0)
                .vertical_align(Align::Center)
                .font(FontId::proportional(14.)),
        );
        ui.ctx()
            .accesskit_node_builder(resp.id, |n| n.set_label("New name"));
        if resp.lost_focus() {
            // Putting a message away is not leaving the name.
            if self.messages.pointed_at(ui.ctx()) && ui.input(|i| i.pointer.any_pressed()) {
                self.renaming = Some(renaming);
                return true;
            }
            let entered = ui.input(|i| i.key_pressed(Key::Enter));
            self.finish_rename(ui.ctx(), renaming, entered);
            return true;
        }
        if !resp.has_focus() {
            resp.request_focus();
        }
        if renaming.fresh {
            let whole = self.is_folder(&renaming.path);
            let stem = match renaming.path.file_stem() {
                Some(stem) if !whole => stem.to_string_lossy().chars().count(),
                _ => renaming.text.chars().count(),
            };
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(text::CCursorRange::two(
                text::CCursor::new(0),
                text::CCursor::new(stem),
            )));
            state.store(ui.ctx(), id);
            renaming.fresh = false;
        }
        self.renaming = Some(renaming);
        true
    }

    /// At the end of a frame: a name being typed goes with its row when that is
    /// scrolled away, and the old one stays. Out of sight it would keep all
    /// keys to itself and be saved by some later click.
    pub(super) fn settle_rename(&mut self, ctx: &Context) {
        let Some(renaming) = &mut self.renaming else {
            return;
        };
        if std::mem::take(&mut renaming.drawn) {
            renaming.missed = 0;
            return;
        }
        // It takes a frame or two to scroll to a row.
        renaming.missed += 1;
        if renaming.missed > 2 {
            self.renaming = None;
            ctx.memory_mut(|m| m.surrender_focus(Id::new("rename")));
        }
        ctx.request_repaint();
    }

    /// Give the file the name typed, away from the window, as a disk that
    /// sleeps or has gone can take long to answer.
    fn finish_rename(&mut self, ctx: &Context, renaming: Renaming, entered: bool) {
        let (send, ctx) = (self.news.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let to = rename(&renaming.path, &renaming.text);
            let _ = send.send(News::Renamed(renaming, entered, to));
            ctx.request_repaint();
        });
        // Most answer at once, and then the box need not go and come back.
        if let Ok(news) = self.news.1.recv_timeout(WAIT) {
            self.learn(news);
        }
    }

    /// What came of a new name. After Enter one that will not do can be put
    /// right; after a click elsewhere the old name stays.
    pub(super) fn renamed(
        &mut self,
        renaming: Renaming,
        entered: bool,
        to: Result<PathBuf, String>,
    ) {
        // Not once something else was picked or searched for meanwhile.
        let still = self.selection.contains(&renaming.path);
        match to {
            Ok(to) if to == renaming.path => {}
            Ok(to) => {
                self.notify(format!("Renamed to {}", quoted(&to)));
                self.follow_name(&renaming.path, &to);
                if still {
                    self.renamed = Some((renaming.path, to));
                }
            }
            Err(e) => {
                self.warn(e);
                let busy = self.renaming.is_some() || self.dialog.is_some() || self.disk.is_some();
                if entered && still && !busy {
                    self.renaming = Some(renaming);
                }
            }
        }
    }

    /// Ask before many files, or any that may run a program, are opened.
    /// Returns whether the dialog is done with.
    pub(super) fn open_dialog(&mut self, ctx: &Context, ui: &mut Ui, paths: &[PathBuf]) -> bool {
        let risky = paths.iter().filter(|p| runs(p)).count();
        if risky > 0 {
            ui.label(match (risky, paths.len()) {
                (_, 1) => {
                    "This file may run a program. Only open it if you trust its source.".to_owned()
                }
                (1, _) => {
                    "One of them may run a program. Only open it if you trust its source.".into()
                }
                (n, _) => {
                    format!(
                        "{n} of them may run a program. Only open them if you trust their source."
                    )
                }
            });
        } else {
            ui.label("Each opens in the app your system uses for it.");
        }
        // Those that may run something are named first.
        let mut shown: Vec<_> = paths.iter().filter(|p| runs(p)).collect();
        shown.extend(paths.iter().filter(|p| !runs(p)));
        some(ui, &shown, self.home.as_deref());
        let (open, cancel) = self.choice(ui, "Open");
        if open {
            self.launch(ctx, paths, false);
        }
        open || cancel
    }

    /// Ask before anything goes to the trash.
    pub(super) fn trash_dialog(
        &mut self,
        ctx: &Context,
        ui: &mut Ui,
        paths: &[PathBuf],
        folders: bool,
        twins: Option<&Arc<Vec<duplicates::Going>>>,
    ) -> bool {
        some(ui, &paths.iter().collect::<Vec<_>>(), self.home.as_deref());
        let about = format!(
            "{}{}",
            match twins {
                _ if folders => "Folders go with everything in them. ",
                Some(_) => "Each goes only if a copy of it is still there. ",
                None => "",
            },
            promise(paths.len() == 1),
        );
        ui.label(RichText::new(about).size(12.).color(muted()));
        let (go, cancel) = self.choice(ui, MOVE_TO_TRASH);
        if go && let Some(going) = twins {
            self.move_twins(ctx, going);
        } else if go {
            let (paths, send, ctx) = (paths.to_vec(), self.news.0.clone(), ctx.clone());
            // A large folder or a slow disk does not hold up the window.
            std::thread::spawn(move || {
                let _ = send.send(moved(&paths, trash, trash::named));
                ctx.request_repaint();
            });
        }
        go || cancel
    }

    /// The two buttons at the foot of a question.
    fn choice(&mut self, ui: &mut Ui, yes: &str) -> (bool, bool) {
        ui.add_space(8.);
        let size = vec2(ui.available_width(), 32.);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            let (go, cancel) = if fluent() {
                let cancel = action(ui, "Cancel", false);
                (action(ui, yes, true), cancel)
            } else {
                let go = action(ui, yes, true);
                (go, action(ui, "Cancel", false))
            };
            if self.confirm {
                go.request_focus();
                self.confirm = false;
            }
            (go.clicked(), cancel.clicked())
        })
        .inner
    }

    /// Write all matches of the search on show to a file of the person's
    /// choice.
    pub(super) fn export(&mut self, ctx: &Context) {
        if self.waiting || self.results.total == 0 {
            self.notify("There are no results to export");
            return;
        }
        self.searched();
        let (query, snapshot) = (self.asking(), self.results.snapshot.clone());
        let (send, ctx) = (self.news.0.clone(), ctx.clone());
        let shown = self.results.basis();
        let work = move |file: Result<Option<PathBuf>, String>| {
            let say = |news: News| {
                let _ = send.send(news);
                ctx.request_repaint();
            };
            let file = match file {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(e) => return say(News::Failed(e)),
            };
            say(News::Done("Exporting…".into()));
            say(match export::export(&file, query, snapshot, &shown) {
                Ok(1) => News::Done(format!("Exported 1 result to {}", quoted(&file))),
                Ok(n) => News::Done(format!(
                    "Exported {} results to {}",
                    number(n),
                    quoted(&file)
                )),
                Err(e) => News::Failed(format!("Could not export. {}", export::reason(&e, &file))),
            });
        };
        // On Linux the dialog holds up its thread, elsewhere it has to be
        // shown from this one.
        #[cfg(target_os = "linux")]
        std::thread::spawn(move || work(pick_file()));
        #[cfg(not(target_os = "linux"))]
        {
            let file = pick_file();
            std::thread::spawn(move || work(file));
        }
    }
}

/// Take letters out of the middle until it fits. The end of a name tells as
/// much as its start.
fn middle(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.into();
    }
    let all: Vec<char> = text.chars().collect();
    let cut = |keep: usize| -> String {
        let (head, tail) = (keep / 2, keep - keep / 2);
        let mut cut: String = all[..head].iter().collect();
        cut.push('…');
        cut.extend(&all[all.len() - tail..]);
        cut
    };
    let (mut most, mut over) = (0, all.len());
    while most + 1 < over {
        let keep = (most + over) / 2;
        if fits(&cut(keep)) {
            most = keep;
        } else {
            over = keep;
        }
    }
    cut(most)
}

/// Leave out folders in the middle of the path `folder` until it fits. Those
/// that tell it from the most of `others` go last.
fn shorten(folder: &str, others: &[&String], fits: impl Fn(&str) -> bool) -> String {
    let parts: Vec<_> = folder.split(MAIN_SEPARATOR).collect();
    let n = parts.len();
    let mut tells = vec![0; n];
    for other in others {
        let other: Vec<_> = other.split(MAIN_SEPARATOR).collect();
        let same = |(a, b): &(&&str, &&str)| a == b;
        let head = parts.iter().zip(&other).take_while(same).count();
        let tail = parts.iter().rev().zip(other.iter().rev());
        let tail = tail.take_while(same).count().min(n - head);
        tells[head..n - tail].iter_mut().for_each(|t| *t += 1);
    }
    let mut kept = vec![true; n];
    let show = |kept: &[bool]| {
        let mut out = vec![];
        for (i, part) in parts.iter().enumerate() {
            if kept[i] {
                out.push(*part);
            } else if i == 0 || kept[i - 1] {
                out.push("…");
            }
        }
        out.join(MAIN_SEPARATOR_STR)
    };
    let most = *tells.iter().max().unwrap_or(&0);
    // From the middle out, then the last and the first. Before a leading
    // separator there is nothing to leave out.
    let mut order: Vec<_> = (0..n).filter(|&i| !parts[i].is_empty()).collect();
    order.sort_by_key(|&i| {
        let end = (i == 0, i + 1 == n);
        (tells[i] == most, end, (2 * i + 1).abs_diff(n), i)
    });
    // One stays, whatever its length.
    order.pop();
    for i in order {
        if fits(&show(&kept)) {
            break;
        }
        kept[i] = false;
    }
    middle(&show(&kept), fits)
}

/// The first few of `paths`, and how many more there are.
fn some(ui: &mut Ui, paths: &[&PathBuf], home: Option<&Path>) {
    if let [one] = paths {
        ui.add(Label::new(homely(one, home)).wrap_mode(TextWrapMode::Wrap));
        return;
    }
    let few = if paths.len() <= 6 { paths.len() } else { 5 };
    let font = FontId::proportional(14.);
    let width = |ui: &Ui, text: &str| {
        let galley = |f: &text::Fonts| f.layout_no_wrap(text.into(), font.clone(), ink());
        ui.fonts(galley).size().x
    };
    let whole: Vec<_> = paths[..few]
        .iter()
        .map(|p| (name(p), homely(p.parent().unwrap_or(p), home)))
        .collect();
    let room = ui.available_width() - 2.;
    let short: Vec<_> = whole
        .iter()
        .map(|(name, folder)| {
            let both = width(ui, name) + GAP + width(ui, folder) <= room;
            if both {
                return (name.clone(), folder.clone());
            }
            let short = middle(name, |t| width(ui, t) <= room * 0.6);
            let left = room - width(ui, &short) - GAP;
            // Where names differ, the folders need not tell.
            let others: Vec<_> = whole
                .iter()
                .filter(|w| w.0 == *name)
                .map(|w| &w.1)
                .collect();
            let folder = shorten(folder, &others, |t| width(ui, t) <= left);
            (short, folder)
        })
        .collect();
    for (i, line) in short.iter().enumerate() {
        // Two that look alike once shortened are written out.
        let alike = short.iter().filter(|s| *s == line).count() > 1;
        let (name, folder) = if alike { &whole[i] } else { line };
        let mut job = text::LayoutJob::default();
        for (words, before, color) in [(name, 0., ink()), (folder, GAP, muted())] {
            job.append(words, before, text::TextFormat::simple(font.clone(), color));
        }
        let mode = if alike {
            TextWrapMode::Wrap
        } else {
            TextWrapMode::Truncate
        };
        ui.add(Label::new(job).wrap_mode(mode))
            .on_hover_text(paths[i].display().to_string());
    }
    if paths.len() > few {
        ui.label(RichText::new(format!("and {} more", number(paths.len() - few))).color(muted()));
    }
}

/// The question over a dialog about these files.
pub(super) fn question(verb: &str, paths: &[PathBuf], to: &str) -> String {
    match paths {
        [_] if to.is_empty() => format!("{verb} this item?"),
        [one] => format!("{verb} {}{to}?", quoted(one)),
        all => format!("{verb} {}{to}?", items(all.len())),
    }
}

/// What picking every match has to wait for.
#[derive(Debug, PartialEq)]
enum Lacks {
    // They are all there.
    Nothing,
    // A longer page, which can be asked for.
    Page,
    // Files are being read, and asking for more would begin that again.
    Files,
}

fn lacks(results: &Results) -> Lacks {
    match results.hits.len() < results.total.min(ALL) {
        false => Lacks::Nothing,
        true if results.partial => Lacks::Files,
        true => Lacks::Page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_are_picked_once_all_are_there() {
        use biteverything::index::{Directory, Snapshot};
        let mut dir = Directory::new(Arc::from(Path::new("/a")));
        for i in 0..5 {
            dir.push(&format!("{i}.txt"), false, 1, 1);
        }
        let query = Query {
            limit: 3,
            ..Query::default()
        };
        let index = Arc::new(Snapshot::from_dirs(vec![dir]));
        let mut some = query.search(index, || false).unwrap();
        assert_eq!((some.hits.len(), some.total), (3, 5));
        assert_eq!(lacks(&some), Lacks::Page);
        some.partial = true;
        assert_eq!(lacks(&some), Lacks::Files);
        some.total = 3;
        assert_eq!(lacks(&some), Lacks::Nothing);
    }

    fn paths(all: &[&str]) -> Vec<PathBuf> {
        all.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn what_is_inside_a_picked_folder_goes_with_it() {
        assert_eq!(
            outermost(paths(&["/a/b/c", "/a/b", "/a/bc", "/a/b/d/e", "/x"])),
            paths(&["/a/b", "/a/bc", "/x"])
        );
    }

    #[test]
    fn a_double_click_is_two_clicks_on_one_item() {
        let (a, b) = (Path::new("/a"), Path::new("/b"));
        let mut clicks = Clicks::default();
        assert_eq!(clicks.on(a, 1), Click::First);
        assert_eq!(clicks.on(a, 2), Click::Second);
        assert_eq!(clicks.on(a, 3), Click::Late);
        // Another item under the pointer by the second click, or the third.
        assert_eq!(clicks.on(a, 1), Click::First);
        assert_eq!(clicks.on(b, 2), Click::Late);
        assert_eq!(clicks.on(b, 3), Click::Late);
        assert_eq!(clicks.on(b, 1), Click::First);
        assert_eq!(clicks.on(b, 2), Click::Second);
    }

    #[test]
    fn a_click_elsewhere_is_not_the_first_of_two_on_a_row() {
        let ctx = Context::default();
        let (row, away) = (pos2(50., 50.), pos2(300., 50.));
        // Clicks one after the other, a tenth of a second apart, and what
        // each was for the row.
        let run = |from: f64, places: &[Pos2]| {
            let mut clicks = Clicks::default();
            let mut heard = vec![];
            for (n, at) in places.iter().enumerate() {
                for pressed in [true, false] {
                    let button = Event::PointerButton {
                        pos: *at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    };
                    let after = if pressed { 0. } else { 0.02 };
                    let input = RawInput {
                        time: Some(from + n as f64 * 0.1 + after),
                        events: vec![Event::PointerMoved(*at), button],
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            let r = Rect::from_center_size(row, vec2(40., 40.));
                            let resp = ui.interact(r, Id::new("row"), Sense::click());
                            if resp.clicked() {
                                heard.push(clicks.of(Path::new("/a"), &resp));
                            }
                        });
                        clicks.settle(ctx);
                    });
                }
            }
            heard
        };
        run(0., &[away]);
        assert_eq!(run(10., &[row, row]), [Click::First, Click::Second]);
        // The window system counts the second as one of two all the same.
        assert_eq!(run(20., &[away, row]), [Click::Late]);
        assert_eq!(run(30., &[row, away, row]), [Click::First, Click::Late]);
        // Long after the row was first clicked.
        let mut clicks = Clicks::default();
        assert_eq!(clicks.on(Path::new("/a"), 1), Click::First);
        assert_eq!(clicks.first.as_deref(), Some(Path::new("/a")));
    }

    #[test]
    fn a_short_path_keeps_what_tells_it_from_the_others() {
        let home = Some(Path::new("/home/sam"));
        assert_eq!(homely(Path::new("/home/sam"), home), "~");
        assert_eq!(homely(Path::new("/home/samuel/a"), home), "/home/samuel/a");
        assert_eq!(homely(Path::new("/home/sam/a"), None), "/home/sam/a");
        let path = Path::new("/home/sam").join("a").join("b");
        let tail = Path::new("a").join("b");
        assert_eq!(
            homely(&path, home),
            format!("~{MAIN_SEPARATOR}{}", tail.display())
        );

        // By letters here, by width in the window.
        let short = |all: &[&str], most: usize| -> Vec<String> {
            let all: Vec<_> = all
                .iter()
                .map(|p| p.replace('/', MAIN_SEPARATOR_STR))
                .collect();
            (0..all.len())
                .map(|i| {
                    let others: Vec<_> = all.iter().filter(|p| **p != all[i]).collect();
                    let fits = |t: &str| t.chars().count() <= most;
                    shorten(&all[i], &others, fits).replace(MAIN_SEPARATOR, "/")
                })
                .collect()
        };
        let long = "~/Documents/Clients/Hollis and Vane/Invoices/2024";
        assert_eq!(short(&[long], 60), [long]);
        assert_eq!(short(&[long], 40), ["~/Documents/…/Invoices/2024"]);
        assert_eq!(short(&[long], 20), ["~/…/Invoices/2024"]);
        // The year is in the middle, where it would go first.
        let years = [
            "~/Documents/Clients/Hollis/2023/Invoices/Sent",
            "~/Documents/Clients/Hollis/2024/Invoices/Sent",
        ];
        assert_eq!(short(&years, 21), ["~/…/2023/…/Sent", "~/…/2024/…/Sent"]);
        assert_eq!(short(&years, 8), ["…/2023/…", "…/2024/…"]);
        assert_eq!(short(&years, 10), ["~/…/2023/…", "~/…/2024/…"]);
        // One far from both, which every folder of theirs tells them from.
        let more = [years[0], years[1], "~/Downloads"];
        let years = ["~/…/2023/…/Sent", "~/…/2024/…/Sent", "~/Downloads"];
        assert_eq!(short(&more, 21), years);
        // One long name alone is cut inside, and so is one folder.
        assert_eq!(short(&["/abcdefghijklmnop"], 9), ["/abc…mnop"]);
        assert_eq!(
            middle("abcdefghij.pdf", |t| t.chars().count() <= 9),
            "abcd….pdf"
        );
        assert_eq!(middle("ab", |_| false), "…");
        // One folder inside another.
        let nested = ["/data/work/a", "/data/work/a/old/a"];
        assert!(short(&nested, 9)[1].contains("old"));
    }

    #[test]
    fn the_message_says_what_stayed() {
        let all = paths(&["/a/one.txt", "/a/two.txt", "/a/three.txt"]);
        let (done, failed) = (News::Done, |s: &str| News::Failed(s.into()));
        fn told(paths: &[PathBuf], each: impl FnMut(&Path) -> Result<Went, String>) -> News {
            moved(paths, each, |_, e| e)
        }
        assert_eq!(
            told(&all[..1], |_| Ok(Went::ToTrash)),
            done(format!("Moved “one.txt” to the {TRASH}"))
        );
        assert_eq!(
            told(&all, |_| Ok(Went::ToTrash)),
            done(format!("Moved 3 items to the {TRASH}"))
        );
        assert_eq!(
            told(&all[..1], |_| Err("No.".into())),
            failed("“one.txt” was not moved. No.")
        );
        let two = |p: &Path| {
            if p.ends_with("two.txt") {
                Err("No.".into())
            } else {
                Ok(Went::ToTrash)
            }
        };
        assert_eq!(
            told(&all, two),
            failed("Moved 2 of 3 items. “two.txt” was not moved. No.")
        );
        // One deleted for good is never said to have moved.
        assert_eq!(
            told(&all[..1], |_| Ok(Went::ForGood)),
            failed(&format!(
                "“one.txt” was deleted for good. The {TRASH} did not take it."
            ))
        );
        assert_eq!(
            told(&all, |_| Ok(Went::ForGood)),
            failed(&format!(
                "3 items were deleted for good. The {TRASH} did not take them."
            ))
        );
        let some = |p: &Path| match p.file_stem().unwrap().to_str().unwrap() {
            "one" => Ok(Went::ForGood),
            "two" => two(p),
            _ => Ok(Went::ToTrash),
        };
        assert_eq!(
            told(&all, some),
            failed(&format!(
                "“one.txt” was deleted for good. The {TRASH} did not take it. \
                 Moved 1 of 3 items. “two.txt” was not moved. No."
            ))
        );
        assert_eq!(
            told(&[all[0].clone(), all[2].clone()], some),
            failed(&format!(
                "“one.txt” was deleted for good. The {TRASH} did not take it. \
                 Moved 1 of 2 items."
            ))
        );
        // More is asked of the one that is shown, and of no other.
        let named = |p: &Path, e: String| format!("{e} {}", p.display());
        assert_eq!(
            moved(&all, |_| Err("No.".into()), named),
            failed("Moved 0 of 3 items. “one.txt” was not moved. No. /a/one.txt")
        );
    }

    #[test]
    fn questions_name_the_file_or_the_count() {
        let all = paths(&["/a/one.txt", "/a/two.txt"]);
        assert_eq!(
            question("Move", &all[..1], " to the trash"),
            "Move “one.txt” to the trash?"
        );
        assert_eq!(question("Open", &all[..1], ""), "Open this item?");
        assert_eq!(question("Open", &all, ""), "Open 2 items?");
        assert!(runs(Path::new("/a/Setup.EXE")) && !runs(Path::new("/a/exe")));
        for kind in [
            "py", "pyw", "pyz", "pyzw", "chm", "vb", "ws", "xll", "diagcab",
        ] {
            assert!(runs(&Path::new("/a/b").with_extension(kind)), "{kind}");
        }
    }
}
