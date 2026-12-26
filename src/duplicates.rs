//! The duplicates view: files that hold the same, in groups, those that would
//! free the most space first. It is reached from disk usage and from a
//! folder's menu, and lies over disk usage. Files are read only while it is
//! open.
use super::*;
use crate::{
    actions::{Click, Clicks, From},
    trash::{self, MOVE_TO_TRASH, Went, trash},
};
use biteverything::{
    index::Snapshot,
    twins::{self, Ask, Group, Left, Progress, Twin},
};
use std::collections::{HashMap, HashSet};

const NOTE: &str = "Left out: system, program, temporary and hidden folders, online-only files and other names of the same file.";
const ROW: f32 = 44.;
/// The smallest files to compare, as the menu calls them.
const SIZES: [(&str, u64); 3] = [
    ("1 MB or larger", 1 << 20),
    ("100 KB or larger", 100 << 10),
    ("Any size", 1),
];

/// A file to be moved away, and the copies of it that are to stay.
#[derive(Debug, PartialEq)]
pub(super) struct Going {
    file: Twin,
    stays: Arc<[Twin]>,
}

enum Found {
    Group(Group),
    // Also whether the folder belongs to the system or a program.
    Done(Left, bool),
}

// Dropped, it stops the thread that reads the files.
struct Work {
    stop: Arc<AtomicBool>,
    progress: Arc<Progress>,
    found: mpsc::Receiver<Found>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Work {
    fn begin(ctx: &Context, snapshot: Arc<Snapshot>, scope: Option<PathBuf>, least: u64) -> Self {
        let (send, found) = mpsc::channel();
        let (stop, progress) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let work = Self {
            stop: stop.clone(),
            progress: Arc::clone(&progress),
            found,
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let ask = Ask {
                scope,
                least,
                // The folder for temporary files is one of the system.
                programs: cfg!(test),
            };
            let tell = |found| {
                let _ = send.send(found);
                ctx.request_repaint();
            };
            let stopped = || stop.load(Ordering::Relaxed);
            let each = &mut |group| tell(Found::Group(group));
            let left = twins::find(&snapshot, &ask, &progress, &stopped, each);
            let at = ask.scope.as_deref();
            let programs = !ask.programs && at.is_some_and(|p| twins::programs(&snapshot, p));
            tell(Found::Done(left, programs));
        });
        work
    }

    fn percent(&self) -> u64 {
        let all = self.progress.all.load(Ordering::Relaxed).max(1);
        (self.progress.bytes.load(Ordering::Relaxed) as f64 * 100. / all as f64).min(99.) as u64
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    // Until the index can tell what there is.
    Waiting,
    Reading,
    Stopped,
    Done { programs: bool },
}

// What is to be done once the view is drawn.
enum Wish {
    Act(Action, PathBuf),
    // Move what is ticked away.
    Thin,
    Leave,
    Close,
}

/// The view while it is open.
pub(super) struct Duplicates {
    // The folder looked in, or every location.
    at: Option<PathBuf>,
    // Whether disk usage was open before.
    pub(super) from_usage: bool,
    least: String,
    state: State,
    work: Option<Work>,
    groups: Vec<Group>,
    // The row each group starts at, and after them how many rows there are.
    starts: Vec<usize>,
    // The bytes all groups could give back, kept as they are shown in every
    // frame, and those of what is ticked.
    free: u64,
    left: Left,
    ticked: HashSet<PathBuf>,
    weight: u64,
    chosen: Option<PathBuf>,
    clicks: Clicks,
    offset: f32,
    // Where to scroll to, for a frame.
    scroll: Option<f32>,
    // Whether to bring what is chosen into view.
    follow: bool,
    wish: Option<Wish>,
}

impl Duplicates {
    pub(super) fn new(at: Option<PathBuf>, from_usage: bool) -> Self {
        Self {
            at,
            from_usage,
            least: SIZES[0].0.into(),
            state: State::Waiting,
            work: None,
            groups: vec![],
            starts: vec![0],
            free: 0,
            left: Left::default(),
            ticked: HashSet::new(),
            weight: 0,
            chosen: None,
            clicks: Clicks::default(),
            offset: 0.,
            scroll: None,
            follow: false,
            wish: None,
        }
    }

    pub(super) fn settle(&mut self, ctx: &Context) {
        self.clicks.settle(ctx);
    }

    /// Whether there is a bar at the foot of the list.
    pub(super) fn barred(&self) -> bool {
        !self.groups.is_empty()
    }

    /// Look for them all anew.
    pub(super) fn again(&mut self) {
        self.work = None;
        self.state = State::Waiting;
        self.groups.clear();
        self.tick_none();
        self.left = Left::default();
        self.count();
    }

    fn stop(&mut self) {
        self.take_in();
        self.work = None;
        self.state = State::Stopped;
    }

    fn count(&mut self) {
        let mut at = 0;
        self.starts.clear();
        self.starts.push(0);
        self.starts.extend(self.groups.iter().map(|g| {
            at += 1 + g.files.len();
            at
        }));
        self.free = self.groups.iter().map(Group::regain).sum();
    }

    fn weigh(&mut self) {
        let sizes = self.groups.iter().map(|g| {
            let ticked = g.files.iter().filter(|f| self.ticked.contains(&f.path));
            ticked.count() as u64 * g.size
        });
        self.weight = sizes.sum();
    }

    fn take_in(&mut self) {
        let Some(work) = &self.work else {
            return;
        };
        let mut done = None;
        let (mut above, mut new) = (0, false);
        let first = (self.offset / ROW) as usize;
        for found in work.found.try_iter() {
            match found {
                Found::Group(group) => {
                    let free = group.regain();
                    let at = self.groups.partition_point(|g| g.regain() >= free);
                    // What is on screen stays there as groups come in above.
                    if self.starts.get(at).is_some_and(|&s| s < first) {
                        above += 1 + group.files.len();
                    }
                    self.groups.insert(at, group);
                    new = true;
                }
                Found::Done(left, programs) => done = Some((left, programs)),
            }
        }
        if above > 0 {
            self.scroll = Some(self.offset + above as f32 * ROW);
        }
        if new {
            self.count();
        }
        if let Some((left, programs)) = done {
            self.work = None;
            self.left = left;
            self.state = State::Done { programs };
        }
    }

    /// Take out files that are no longer there.
    pub(super) fn gone(&mut self, paths: &HashSet<PathBuf>) {
        for group in &mut self.groups {
            group.files.retain(|f| !paths.contains(&f.path));
        }
        self.groups.retain(|g| g.files.len() > 1);
        self.groups.sort_by_key(|g| std::cmp::Reverse(g.regain()));
        let left = self.groups.iter().flat_map(|g| &g.files);
        let left: HashSet<&PathBuf> = left.map(|f| &f.path).collect();
        self.ticked.retain(|p| left.contains(p));
        self.chosen.take_if(|p| !left.contains(p));
        self.count();
        self.weigh();
    }

    /// Take out files that the index no longer has, or has with another size.
    fn catch_up(&mut self, snapshot: &Snapshot) {
        let mut folders = HashMap::new();
        let mut gone = HashSet::new();
        for (group, file) in self
            .groups
            .iter()
            .flat_map(|g| g.files.iter().map(move |f| (g, f)))
        {
            let Some((folder, name)) = file.path.parent().zip(file.path.file_name()) else {
                continue;
            };
            let sizes = folders.entry(folder).or_insert_with(|| {
                let known = snapshot.find(folder);
                let sizes = known.map(|f| f.entries().iter().map(move |e| (f.name(e), e.size())));
                sizes.into_iter().flatten().collect::<HashMap<_, _>>()
            });
            if sizes.get(&name.to_string_lossy()) != Some(&group.size) {
                gone.insert(file.path.clone());
            }
        }
        self.gone(&gone);
    }

    // The group a row is of, and which of its files. The first row has none.
    fn row(&self, row: usize) -> Option<(usize, Option<usize>)> {
        let at = self.starts.partition_point(|&s| s <= row).checked_sub(1)?;
        (at < self.groups.len()).then(|| (at, (row - self.starts[at]).checked_sub(1)))
    }

    fn row_of(&self, path: &Path) -> Option<usize> {
        self.groups.iter().zip(&self.starts).find_map(|(g, start)| {
            let at = g.files.iter().position(|f| f.path == path)?;
            Some(start + 1 + at)
        })
    }

    // The next file up or down the list.
    fn step(&mut self, down: bool) {
        let now = self.chosen.as_deref().and_then(|p| self.row_of(p));
        let rows = self.starts.last().copied().unwrap_or(0);
        let mut row = now.unwrap_or(0);
        loop {
            row = match down {
                true if row + 1 < rows => row + 1,
                false if row > 0 => row - 1,
                _ => return,
            };
            if let Some((group, Some(file))) = self.row(row) {
                self.chosen = Some(self.groups[group].files[file].path.clone());
                self.follow = true;
                return;
            }
        }
    }

    fn tick(&mut self, path: &Path) {
        if !self.ticked.remove(path) {
            self.ticked.insert(path.to_owned());
        }
        self.weigh();
    }

    fn tick_none(&mut self) {
        self.ticked.clear();
        self.weight = 0;
    }

    // Files are in order of age.
    fn tick_all_but_the_oldest(&mut self) {
        let newer = self.groups.iter().flat_map(|g| &g.files[1..]);
        self.ticked = newer.map(|f| f.path.clone()).collect();
        self.weigh();
    }

    // How many files are asked about when this one is to go: all that are
    // ticked if it is one of them, else it alone.
    fn with(&self, path: &Path) -> usize {
        match self.ticked.contains(path) {
            true => self.ticked.len(),
            false => 1,
        }
    }

    /// What Esc does.
    pub(super) fn escape(&self) -> &'static str {
        match (self.ticked.is_empty(), self.from_usage) {
            (false, _) => "Clear",
            (true, true) => "Back",
            (true, false) => "Close",
        }
    }

    fn whole(&self, group: &Group) -> bool {
        group.files.iter().all(|f| self.ticked.contains(&f.path))
    }

    /// What goes when these do, each with the copies that stay. Where none
    /// would, one of that group, and one that is not ticked if there is any.
    fn going(&self, paths: &HashSet<PathBuf>) -> Result<Vec<Going>, PathBuf> {
        let mut all = vec![];
        for group in &self.groups {
            let goes = |f: &&Twin| paths.contains(&f.path);
            if !group.files.iter().any(|f| goes(&f)) {
                continue;
            }
            // What is ticked is meant to go as well, sooner or later.
            let stays = |f: &&Twin| !goes(f) && !self.ticked.contains(&f.path);
            let stays: Arc<[Twin]> = group.files.iter().filter(stays).cloned().collect();
            if stays.is_empty() {
                let free = group.files.iter().find(|f| !self.ticked.contains(&f.path));
                return Err(free.unwrap_or(&group.files[0]).path.clone());
            }
            all.extend(group.files.iter().filter(goes).map(|f| Going {
                file: f.clone(),
                stays: stays.clone(),
            }));
        }
        Ok(all)
    }
}

/// Move each to the trash if a copy of it is sure to stay. Should a copy be
/// gone all the same, nothing more is moved.
fn thinned(all: &[Going], mut each: impl FnMut(&Path) -> Result<Went, String>) -> Vec<News> {
    let paths: Vec<_> = all.iter().map(|g| g.file.path.clone()).collect();
    let (mut next, mut alarm) = (all.iter(), None);
    let said = actions::moved(
        &paths,
        |path| {
            let going = next.next().ok_or("It was not checked.")?;
            if alarm.is_some() {
                return Err("Nothing more was moved.".into());
            }
            let kept = twins::spare(&going.file, &going.stays)?;
            let went = each(path)?;
            if !kept.there() {
                alarm = Some(format!(
                    "{} was to stay, but it went as {} was moved. Look for it in the {}.",
                    kept.path.display(),
                    path.display(),
                    trash::TRASH
                ));
            }
            Ok(went)
        },
        trash::named,
    );
    let missing = |p: &Path| {
        let there = p.symlink_metadata();
        there.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let mut gone: HashSet<PathBuf> = paths.into_iter().filter(|p| missing(p)).collect();
    for same in all.chunk_by(|a, b| Arc::ptr_eq(&a.stays, &b.stays)) {
        let stays = same[0].stays.iter().filter(|s| missing(&s.path));
        gone.extend(stays.map(|s| s.path.clone()));
    }
    let mut news = vec![News::Gone(gone), said];
    news.extend(alarm.map(News::Failed));
    news
}

impl App {
    /// Look for files that hold the same in the folder at `at`, or in every
    /// location.
    pub(super) fn show_duplicates(&mut self, ctx: &Context, at: Option<PathBuf>) {
        let from_usage = self.disk.is_some();
        if !from_usage {
            self.show_usage(ctx, at.clone());
        }
        let scanning = self.first_scan();
        if let Some(disk) = &mut self.disk {
            // What was found here before is still good, but not beside an
            // index that lacks what is still to be read.
            let kept = disk.kept.take().filter(|k| k.at == at && !scanning);
            disk.duplicates = Some(match kept {
                Some(mut kept) => {
                    kept.catch_up(&self.results.snapshot);
                    kept.scroll = Some(kept.offset);
                    kept
                }
                None => Duplicates::new(at, from_usage),
            });
        }
    }

    // Back to disk usage if that was open before, else to the list. For the
    // way back in, disk usage keeps what was found if that is all there is.
    fn leave_duplicates(&mut self) {
        match &mut self.disk {
            Some(disk) if disk.duplicates.as_ref().is_some_and(|d| d.from_usage) => {
                let done = |d: &Duplicates| matches!(d.state, State::Done { .. });
                disk.kept = disk.duplicates.take().filter(done);
            }
            _ => self.close_usage(),
        }
    }

    /// The keys of the view. What has the keyboard keeps its own.
    pub(super) fn duplicate_keys(&mut self, ctx: &Context) {
        let key = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let escape = key(Key::Escape);
        let Some(view) = self.disk.as_mut().and_then(|d| d.duplicates.as_mut()) else {
            return;
        };
        if escape {
            // As in the list, the first is for what is selected.
            return match view.ticked.is_empty() {
                true => self.leave_duplicates(),
                false => view.tick_none(),
            };
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        for (code, down) in [(Key::ArrowUp, false), (Key::ArrowDown, true)] {
            if key(code) {
                view.step(down);
            }
        }
        let Some(path) = view.chosen.clone() else {
            return;
        };
        if key(Key::Space) {
            return view.tick(&path);
        }
        let reveal = |m: Modifiers| ctx.input_mut(|i| i.consume_key(m, Key::Enter));
        let action = if actions::path_key(ctx) {
            Action::Copy
        } else if let Some(action) = actions::files_key(ctx) {
            action
        } else if reveal(Modifiers::SHIFT) || (MAC && reveal(Modifiers::COMMAND)) {
            Action::Reveal
        } else if key(Key::Enter) {
            Action::Open
        } else if key(Key::F3) {
            Action::Preview
        } else {
            return;
        };
        self.act_on_twin(ctx, action, path);
    }

    // Nothing of a group goes to the trash but by way of `thin`.
    pub(super) fn act_on_twin(&mut self, ctx: &Context, action: Action, path: PathBuf) {
        let view = self.disk.as_ref().and_then(|d| d.duplicates.as_ref());
        let ticked = view.is_some_and(|v| v.ticked.contains(&path));
        match action {
            // From the menu and by the key alike.
            Action::Trash => self.thin((!ticked).then_some(path)),
            _ => self.act(ctx, action, vec![path]),
        }
    }

    // Ask before what is ticked goes, or this one file.
    fn thin(&mut self, one: Option<PathBuf>) {
        let Some(view) = self.disk.as_mut().and_then(|d| d.duplicates.as_mut()) else {
            return;
        };
        let going = match one {
            Some(path) => view.going(&HashSet::from([path])),
            None => view.going(&view.ticked),
        };
        match going {
            Ok(going) if going.is_empty() => {}
            Ok(going) => {
                let paths = going.iter().map(|g| g.file.path.clone()).collect();
                self.confirm = true;
                self.dialog = Some(Dialog::Thin(paths, Arc::new(going)));
            }
            Err(path) => {
                view.chosen = Some(path.clone());
                view.follow = true;
                let name = actions::quoted(&path);
                let which = match view.ticked.contains(&path) {
                    true => format!("Every copy of {name} is selected."),
                    false => format!("All other copies of {name} are selected."),
                };
                self.warn(format!("{which} Leave at least one out."));
            }
        }
    }

    /// Move them away from the window, as each is checked first.
    pub(super) fn move_twins(&self, ctx: &Context, going: &Arc<Vec<Going>>) {
        let (going, send, ctx) = (going.clone(), self.news.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            for news in thinned(&going, trash) {
                let _ = send.send(news);
            }
            ctx.request_repaint();
        });
    }

    pub(super) fn duplicates_view(&mut self, ui: &mut Ui, view: &mut Duplicates, w: f32, h: f32) {
        let ctx = ui.ctx().clone();
        let snapshot = self.results.snapshot.clone();
        let scanning = self.first_scan();
        if view.state == State::Waiting && !scanning {
            let least = SIZES.iter().find(|s| s.0 == view.least);
            let least = least.map_or(SIZES[0].1, |s| s.1);
            view.work = Some(Work::begin(&ctx, snapshot, view.at.clone(), least));
            view.state = State::Reading;
        }
        view.take_in();
        if view.state == State::Reading {
            // For the percentage. Each group asks for a frame of its own.
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let side = self.sidebar_width();
        let left = side
            + if self.prefs.sidebar_expanded {
                24.
            } else {
                16.
            };
        let right = w - 24.;
        self.duplicates_head(ui, view, left, right);
        duplicates_state(ui, view, left, right);
        let bar = if view.barred() { actions::BAR } else { 0. };
        let bottom = h - 41. - bar;
        let note = noted(&view.left);
        let galley = ui.painter().layout(
            note.clone(),
            FontId::proportional(12.),
            muted(),
            right - left,
        );
        let place = rect(
            left,
            bottom - 8. - galley.size().y,
            right - left,
            galley.size().y,
        );
        ui.painter().galley(place.min, galley, muted());
        said(ui, place, "duplicates note", &note, None);
        let area = Rect::from_min_max(pos2(left, 154.), pos2(right, place.top() - 12.));
        if view.barred() {
            self.duplicates_list(ui, view, area);
            Self::duplicates_bar(ui, view, rect(side, bottom, w - side, bar), left);
        } else {
            self.no_duplicates(ui, view, area, scanning);
        }
    }

    fn duplicates_head(&self, ui: &mut Ui, view: &mut Duplicates, left: f32, right: f32) {
        let y = 95.;
        let close = rect(right - 32., y - 16., 32., 32.);
        // While something is selected, the key is for that.
        let esc = if view.ticked.is_empty() {
            "  ·  Esc"
        } else {
            ""
        };
        let mut x = left;
        if view.from_usage {
            let back = rect(x - 6., y - 16., 32., 32.);
            if icon_button(ui, back, Icon::Up, &format!("Back to disk usage{esc}")).clicked() {
                view.wish = Some(Wish::Leave);
            }
            x += 32.;
        }
        let esc = if view.from_usage { "" } else { esc };
        if icon_button(ui, close, Icon::Close, &format!("Close duplicates{esc}")).clicked() {
            view.wish = Some(Wish::Close);
        }
        let title = match (&view.at, &self.config.roots[..]) {
            (Some(at), _) | (None, [at]) => format!("Duplicates in {}", self.place_name(at)),
            _ => "Duplicates in all locations".into(),
        };
        let wide = close.left() - x - 12.;
        clipped(ui.painter(), pos2(x, y), wide, &title, bold(21.), ink());
        let place = rect(x, y - 14., wide, 28.);
        let role = Some(accesskit::Role::Heading);
        said(ui, place, "duplicates title", &title, role);
    }

    fn no_duplicates(&self, ui: &mut Ui, view: &Duplicates, area: Rect, scanning: bool) {
        let (title, about) = match view.state {
            _ if self.config.roots.is_empty() => {
                ("Choose a location", "Add a folder in Settings.".into())
            }
            State::Waiting if scanning => (
                "Still indexing",
                "Files are compared when the first scan is done.".into(),
            ),
            State::Waiting | State::Reading => (
                "Comparing files",
                "Those of the same size are read. Groups show up here as they are found.".into(),
            ),
            State::Stopped => ("Stopped", "Nothing was found so far.".into()),
            State::Done { programs: true } => (
                "This folder is not looked in",
                "It belongs to the system or to a program, which may need every copy or delete files itself.".into(),
            ),
            State::Done { .. } if view.left.unsure > 0 => (
                "No sure duplicates found",
                "Some files look the same but may be one file by two paths. This drive does not tell."
                    .into(),
            ),
            State::Done { .. } => (
                "No duplicates found",
                match view.least == SIZES[2].0 {
                    true => "No two files here hold the same.".to_owned(),
                    false => format!(
                        "No copies among files of {}. Choose a smaller size to compare more.",
                        view.least
                    ),
                },
            ),
        };
        let mut place = ui.new_child(UiBuilder::new().max_rect(area));
        place.set_clip_rect(area);
        let ui = &mut place;
        let center = area.center() + vec2(0., 20.);
        let p = ui.painter().clone();
        // In a low window the words are worth more than the picture.
        if area.height() > 190. {
            p.circle_filled(center - vec2(0., 53.), 32., select());
            symbol(&p, center - vec2(0., 53.), 28., blue(), Icon::Copy);
        }
        p.text(center, Align2::CENTER_CENTER, title, bold(19.), ink());
        let galley = p.layout(
            about.clone(),
            FontId::proportional(14.),
            muted(),
            area.width() - 24.,
        );
        let at = center + vec2(-galley.size().x / 2., 20.);
        let words = Rect::from_min_size(at, galley.size());
        p.galley(at, galley, muted());
        said(
            ui,
            words.expand2(vec2(0., 34.)),
            "no duplicates",
            &format!("{title}. {about}"),
            None,
        );
    }

    fn duplicates_list(&self, ui: &mut Ui, view: &mut Duplicates, area: Rect) {
        let rows = view.starts.last().copied().unwrap_or(0);
        if std::mem::take(&mut view.follow)
            && let Some(row) = view.chosen.as_deref().and_then(|p| view.row_of(p))
        {
            // With the row that tells of its group, for the first of one.
            let top = row.saturating_sub(1) as f32 * ROW;
            let end = (row + 1) as f32 * ROW - area.height();
            let to = view.offset.min(top).max(end);
            view.scroll = (to != view.offset).then_some(to);
        }
        let now =
            time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        let mut body = ui.new_child(UiBuilder::new().max_rect(area));
        body.spacing_mut().item_spacing.y = 0.;
        body.set_clip_rect(area);
        let mut list = ScrollArea::vertical()
            .id_salt("duplicates")
            .auto_shrink([false; 2]);
        if let Some(to) = view.scroll.take() {
            list = list.vertical_scroll_offset(to);
        }
        let out = list.show_rows(&mut body, ROW, rows, |ui, rows| {
            for row in rows {
                let size = vec2(ui.available_width(), ROW);
                let r = ui.allocate_exact_size(size, Sense::hover()).0;
                let r = Rect::from_min_max(r.min, r.max - vec2(12., 0.));
                match view.row(row) {
                    Some((group, None)) => group_head(ui, view, group, r),
                    Some((group, Some(file))) => {
                        self.twin_row(ui, view, (group, file), r, now);
                    }
                    None => {}
                }
            }
        });
        view.offset = out.state.offset.y;
    }

    fn twin_row(
        &self,
        ui: &mut Ui,
        view: &mut Duplicates,
        (group, at): (usize, usize),
        r: Rect,
        now: time::OffsetDateTime,
    ) {
        let twin = &view.groups[group].files[at];
        let (path, copies) = (twin.path.clone(), view.groups[group].files.len());
        let name = actions::name(&path);
        let folder = actions::homely(path.parent().unwrap_or(&path), self.home.as_deref());
        let row = Rect::from_min_max(r.min + vec2(32., 1.), r.max - vec2(0., 1.));
        let resp = ui
            .interact(row, Id::new(("duplicate", &path)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let picked = view.chosen.as_ref() == Some(&path);
        let p = ui.painter().clone();
        if picked || resp.contains_pointer() {
            p.rect_filled(row, 8, if picked { select() } else { hover() });
        }
        let y = row.center().y;
        let kind = Kind::of(&name);
        file_icon(&p, pos2(row.left() + 21., y), kind, &name.to_lowercase());
        let date = platform::modified(twin.modified(), now);
        let told = p.text(
            pos2(row.right() - 10., y),
            Align2::RIGHT_CENTER,
            &date,
            FontId::proportional(12.),
            text_color(),
        );
        let x = row.left() + 43.;
        let wide = told.left() - x - 12.;
        clipped(
            &p,
            pos2(x, y - 9.),
            wide,
            &name,
            FontId::proportional(14.),
            ink(),
        );
        // Its space stays taken as long as the other name is there.
        let place = match twin.linked() {
            true => format!("Has another name (hard link)  ·  {folder}"),
            false => folder.clone(),
        };
        clipped(
            &p,
            pos2(x, y + 9.),
            wide,
            &place,
            FontId::proportional(12.),
            muted(),
        );
        let says = format!("{name}, copy {} of {copies}, {place}, {date}", at + 1);
        accessible(ui, &resp, &says, Some(picked));
        let tick = rect(r.left(), r.top() + 6., 32., 32.);
        let mut on = view.ticked.contains(&path);
        let label = format!("Select {name} in {folder}");
        if tick_box(ui, tick, Id::new(("tick", &path)), &mut on, &label).clicked() {
            view.tick(&path);
        }
        if resp.clicked() || resp.secondary_clicked() {
            view.chosen = Some(path.clone());
        }
        let click = resp.clicked().then(|| view.clicks.of(&path, &resp));
        if click == Some(Click::Second)
            || (resp.clicked() && !resp.clicked_by(PointerButton::Primary))
        {
            view.wish = Some(Wish::Act(Action::Open, path.clone()));
        }
        let going = view.with(&path);
        resp.context_menu(|ui| {
            if let Some(action) = actions::menu(ui, 1, 0, From::Duplicates(going)) {
                view.wish = Some(Wish::Act(action, path.clone()));
            }
        });
        resp.on_hover_text(path.display().to_string());
    }

    fn duplicates_bar(ui: &mut Ui, view: &mut Duplicates, r: Rect, left: f32) {
        ui.painter().rect_filled(r, 0, surface());
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1_f32, line()));
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(r.shrink2(vec2(24., 0.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 8.;
        let some = !view.ticked.is_empty();
        if some {
            let place = row.allocate_space(vec2(28., 28.)).1;
            if icon_button(&mut row, place, Icon::Close, "Clear selection  ·  Esc").clicked() {
                view.tick_none();
            }
            if action_sized(&mut row, MOVE_TO_TRASH, false, 64.).clicked() {
                view.wish = Some(Wish::Thin);
            }
        }
        if action_sized(&mut row, "Select all but the oldest", false, 64.)
            .on_hover_text("The copy with the earliest date stays in each group")
            .clicked()
        {
            view.tick_all_but_the_oldest();
        }
        let text = match view.ticked.len() {
            0 => "Nothing selected".into(),
            n => format!(
                "{} selected  ·  {}",
                number(n),
                platform::bytes(view.weight)
            ),
        };
        let wide = row.min_rect().left() - left - 12.;
        clipped(
            ui.painter(),
            pos2(left, r.center().y),
            wide,
            &text,
            bold(13.),
            ink(),
        );
        let place = rect(left, r.top() + 8., wide.max(1.), r.height() - 16.);
        let role = Some(accesskit::Role::Status);
        said(ui, place, "duplicates selected", &text, role);
    }

    /// What was asked for as the view was drawn, now that it is in its place.
    pub(super) fn duplicates_wishes(&mut self, ctx: &Context) {
        let view = self.disk.as_mut().and_then(|d| d.duplicates.as_mut());
        match view.and_then(|v| v.wish.take()) {
            Some(Wish::Act(action, path)) => self.act_on_twin(ctx, action, path),
            Some(Wish::Thin) => self.thin(None),
            Some(Wish::Leave) => self.leave_duplicates(),
            Some(Wish::Close) => self.close_usage(),
            None => {}
        }
    }
}

// Tell a screen reader of words that are only painted.
fn said(ui: &Ui, r: Rect, id: &str, text: &str, role: Option<accesskit::Role>) {
    let resp = ui.interact(r, Id::new(id), Sense::hover());
    let place = [r.left(), r.top(), r.right(), r.bottom()].map(f64::from);
    ui.ctx().accesskit_node_builder(resp.id, |n| {
        let [x0, y0, x1, y1] = place;
        n.set_bounds(accesskit::Rect { x0, y0, x1, y1 });
        n.set_role(role.unwrap_or(accesskit::Role::Label));
        n.set_label(text);
        if role == Some(accesskit::Role::Status) {
            n.set_live(accesskit::Live::Polite);
        }
    });
}

fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { many })
}

fn noted(left: &Left) -> String {
    let mut text = NOTE.to_owned();
    if left.unreadable > 0 {
        let files = count_of(left.unreadable, "file", "files");
        text.push_str(&format!(" {files} could not be read."));
    }
    if left.changed > 0 {
        let files = count_of(left.changed, "file", "files");
        text.push_str(&format!(" {files} changed or went meanwhile."));
    }
    if left.unsure > 0 {
        let files = count_of(left.unsure, "file", "files");
        text.push_str(&format!(
            " {files} may hold the same as another, or be that file by another path."
        ));
    }
    text
}

// How far the work is, what it found, and which sizes it is about.
fn duplicates_state(ui: &mut Ui, view: &mut Duplicates, left: f32, right: f32) {
    let area = rect(left, 116., right - left, 32.);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(area)
            .layout(Layout::right_to_left(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.;
    let sizes = SIZES.map(|s| s.0);
    let was = view.least.clone();
    choice(
        &mut row,
        &mut view.least,
        &sizes,
        "Size of files to compare",
    );
    if view.least != was {
        view.again();
    }
    match view.state {
        State::Reading if action_sized(&mut row, "Stop", false, 64.).clicked() => view.stop(),
        State::Stopped if action_sized(&mut row, "Start again", false, 64.).clicked() => {
            view.again();
        }
        _ => {}
    }
    let groups = count_of(view.groups.len(), "group", "groups");
    let free = format!(
        "{groups}, up to {} can be freed",
        platform::bytes(view.free)
    );
    let none = view.groups.is_empty();
    // Read out once and not with every new number.
    let (text, says) = match (view.state, &view.work) {
        (State::Reading, Some(work)) => {
            let far = format!("Comparing files, {}%", work.percent());
            let text = match none {
                true => far,
                false => format!("{far}  ·  {free}"),
            };
            (text, "Comparing files".into())
        }
        (State::Stopped, _) if !none => (format!("Stopped  ·  {free}"), format!("Stopped, {free}")),
        (State::Done { .. }, _) if !none => (free.clone(), free),
        _ => return,
    };
    let wide = (row.min_rect().left() - left - 12.).max(1.);
    clipped(
        ui.painter(),
        pos2(left, area.center().y),
        wide,
        &text,
        FontId::proportional(13.),
        text_color(),
    );
    let place = rect(left, area.top(), wide, area.height());
    let role = Some(accesskit::Role::Status);
    said(ui, place, "duplicates state", &says, role);
}

fn group_head(ui: &mut Ui, view: &Duplicates, at: usize, r: Rect) {
    let group = &view.groups[at];
    let p = ui.painter().clone();
    if at > 0 {
        let y = r.top() + 6.;
        p.hline(r.x_range(), y, Stroke::new(1_f32, line()));
    }
    let y = r.bottom() - 15.;
    let files = count_of(group.files.len(), "copy", "copies");
    let what = format!("{files} of {}", platform::bytes(group.size));
    let (free, c) = match group.regain() {
        _ if view.whole(group) => ("All selected. Leave one out.".into(), warning()),
        0 => ("Nothing to free".into(), muted()),
        free => (
            format!("Up to {} can be freed", platform::bytes(free)),
            muted(),
        ),
    };
    let font = FontId::proportional(12.5);
    let end = p.text(
        pos2(r.right() - 10., y),
        Align2::RIGHT_CENTER,
        &free,
        font,
        c,
    );
    let x = r.left() + 8.;
    let wide = end.left() - x - 12.;
    clipped(&p, pos2(x, y), wide, &what, bold(13.), ink());
    let id = format!("group of {}", group.files[0].path.display());
    said(ui, r, &id, &format!("{what}. {free}"), None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use biteverything::index::Directory;

    struct Place(PathBuf);
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // A folder with a group of files for each number, of so many copies.
    fn view(name: &str, groups: &[usize]) -> (Place, Duplicates) {
        let folder = std::env::temp_dir().join(format!("bit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        let mut dir = Directory::new(Arc::from(&*folder));
        for (n, copies) in groups.iter().enumerate() {
            for copy in 0..*copies {
                let name = format!("{n}-{copy}");
                std::fs::write(folder.join(&name), vec![1; 5000 - n]).unwrap();
                dir.push(&name, false, 5000 - n as u64, 1);
            }
        }
        let mut view = Duplicates::new(None, false);
        let index = Arc::new(Snapshot::from_dirs(vec![dir]));
        view.work = Some(Work::begin(&Context::default(), index, None, 1));
        while view.work.is_some() {
            view.take_in();
            std::thread::yield_now();
        }
        (Place(folder), view)
    }

    fn left(place: &Place) -> usize {
        std::fs::read_dir(&place.0).unwrap().count()
    }

    fn delete(path: &Path) -> Result<Went, String> {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        Ok(Went::ToTrash)
    }

    #[test]
    fn rows_are_those_of_the_groups() {
        let (_place, mut view) = view("dup-rows", &[2, 3]);
        assert_eq!(view.starts, [0, 4, 7]);
        let all: Vec<_> = (0..8).map(|r| view.row(r)).collect();
        let want = [(0, None), (0, Some(0)), (0, Some(1)), (0, Some(2))];
        assert_eq!(all[..4], want.map(Some));
        assert_eq!(
            all[4..],
            [
                Some((1, None)),
                Some((1, Some(0))),
                Some((1, Some(1))),
                None
            ]
        );
        for _ in 0..9 {
            view.step(true);
        }
        let last = view.groups[1].files[1].path.clone();
        assert_eq!(
            (view.row_of(&last), view.chosen.clone()),
            (Some(6), Some(last.clone()))
        );
        // With one of two gone there is nothing left to choose from.
        view.ticked.insert(last.clone());
        view.gone(&HashSet::from([last]));
        assert_eq!(view.starts, [0, 4]);
        assert!(view.ticked.is_empty() && view.chosen.is_none());
    }

    #[test]
    fn all_but_the_oldest_leaves_one_of_each_group() {
        let (place, mut view) = view("dup-oldest", &[2, 5, 3]);
        view.tick_all_but_the_oldest();
        let going = view.going(&view.ticked).unwrap();
        assert_eq!(going.len(), 7);
        assert!(going.iter().all(|g| g.stays.len() == 1));
        let news = thinned(&going, delete);
        assert_eq!(left(&place), 3);
        assert!(matches!(&news[1], News::Done(_)), "{news:?}");
        let News::Gone(gone) = &news[0] else {
            panic!("{news:?}")
        };
        view.gone(gone);
        assert!(view.groups.is_empty());
    }

    // What the bar and the head show is kept, and has to follow every change.
    #[test]
    fn the_sums_follow_what_is_selected_and_what_is_left() {
        let (_place, mut view) = view("dup-sums", &[2, 3]);
        let oldest = view.groups[0].files[0].path.clone();
        assert_eq!((view.free, view.weight), (2 * 4999 + 5000, 0));
        view.tick(&oldest);
        assert_eq!(view.weight, 4999);
        view.tick(&oldest);
        assert_eq!(view.weight, 0);
        view.tick_all_but_the_oldest();
        assert_eq!(view.weight, 2 * 4999 + 5000);
        view.gone(&HashSet::from([view.groups[1].files[1].path.clone()]));
        assert_eq!((view.free, view.weight), (2 * 4999, 2 * 4999));
        view.tick_none();
        assert_eq!(view.weight, 0);
        view.tick_all_but_the_oldest();
        view.again();
        assert_eq!((view.free, view.weight), (0, 0));
    }

    #[test]
    fn files_that_may_be_one_are_told_of() {
        let left = |unsure| Left {
            unsure,
            ..Left::default()
        };
        assert_eq!(noted(&left(0)), NOTE);
        assert!(noted(&left(2)).contains("2 files may hold the same"));
    }

    // Each file by itself, the box of another ticked, all of them, twice.
    #[test]
    fn no_way_of_asking_takes_the_last_copy() {
        let (place, mut view) = view("dup-last", &[4]);
        let paths: Vec<_> = view.groups[0]
            .files
            .iter()
            .map(|f| f.path.clone())
            .collect();
        assert!(view.going(&paths.iter().cloned().collect()).is_err());
        view.ticked = paths[1..].iter().cloned().collect();
        // The box of this one is empty, and the message is about it.
        let asked = view.going(&HashSet::from([paths[0].clone()]));
        assert_eq!(asked, Err(paths[0].clone()));
        view.ticked.clear();
        // Asked one after another, none knowing of the one before.
        let each = |p: &PathBuf| view.going(&HashSet::from([p.clone()])).unwrap();
        let all: Vec<_> = paths.iter().map(each).collect();
        for going in all.iter().chain(&all) {
            thinned(going, delete);
        }
        assert_eq!(left(&place), 1);
    }

    // Windows does not let go of a copy that is held.
    #[cfg(not(windows))]
    #[test]
    fn nothing_more_goes_once_a_copy_went_that_was_to_stay() {
        let (place, mut view) = view("dup-alarm", &[2, 2, 2]);
        view.tick_all_but_the_oldest();
        let going = view.going(&view.ticked).unwrap();
        // Two paths to one file in a way that nothing told of.
        let news = thinned(&going, |path| {
            let _ = std::fs::remove_file(&going[0].stays[0].path);
            delete(path)
        });
        assert_eq!(left(&place), 4);
        let Some(News::Failed(said)) = news.last() else {
            panic!("{news:?}")
        };
        assert!(news.len() == 3 && said.contains("was to stay"), "{said}");
    }

    #[test]
    fn closing_the_view_ends_the_work() {
        let mut view = Duplicates::new(None, false);
        let index = Arc::new(Snapshot::from_dirs(vec![]));
        let work = Work::begin(&Context::default(), index, None, 1);
        let stop = work.stop.clone();
        view.work = Some(work);
        assert!(!stop.load(Ordering::Relaxed));
        drop(view);
        assert!(stop.load(Ordering::Relaxed));
    }
}
