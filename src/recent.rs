//! The last few searches, to have one back at once: when they are taken down,
//! where they are kept, and the list of them below the empty search box.
//!
//! They are in recent.json, on this computer only, each with what a saved
//! search keeps. What a search found is not kept: it is found again as fast.
use super::*;
use crate::saved::Saved;
use std::{
    fs, io,
    io::Read as _,
    sync::mpsc::{Sender, channel},
    thread::JoinHandle,
};

/// How many are kept.
pub const MOST: usize = 5;
/// How long words are left as they are once they are what was looked for, and
/// not a part of it.
const REST: Duration = Duration::from_secs(3);
/// Longer words are pasted by mistake more often than searched for again.
const LONGEST: usize = 1000;
/// The file is never near this large.
const LARGEST: u64 = 1 << 20;
const ROW: f32 = 34.;
const HEAD: f32 = 32.;

/// Whether the file is there but could not be opened.
static UNREAD: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub(super) struct Recent {
    /// The newest first.
    pub all: Vec<Saved>,
    writer: Option<Writer<Vec<Saved>>>,
    // What the file has, or will once it is written: `all`, and before them
    // the search on screen once that rested, in case the app does not live to
    // see it done with.
    written: Vec<Saved>,
    /// Since when the search on screen is as it is, unless it is done with.
    pub since: Option<Instant>,
    // One that rested, of which it is not yet known whether more is to come.
    pub rested: Option<Saved>,
    /// Whether the list is on screen.
    pub open: bool,
    // It was put away, so that the Down key is for the files.
    passed: bool,
    // The row to have the keys next.
    wanted: Option<usize>,
    // What in the list can have the keys, and the row each is in.
    parts: Vec<(Id, Option<usize>)>,
    place: Option<Rect>,
}

/// Have the keys go to this. egui heeds which of them it takes for itself only
/// from the next frame on, and an arrow before that would lead elsewhere.
pub(super) fn keys_to(ctx: &Context, id: Id) {
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

fn row_id(i: usize) -> Id {
    Id::new(("recent", i))
}

/// Whether a search is one to keep.
fn worth(saved: &Saved) -> bool {
    let text = &saved.text;
    !text.trim().is_empty()
        && text.len() <= LONGEST
        && !text.contains(char::is_control)
        // Any other cannot be written down.
        && saved.place.as_ref().is_none_or(|p| p.to_str().is_some())
}

/// Whether both are one search. Capitals make no difference to what is found,
/// but for a pattern: \D is not \d.
pub(super) fn same(a: &Saved, b: &Saved) -> bool {
    let text = |s: &Saved| s.text.to_lowercase();
    (a.kind, &a.place) == (b.kind, &b.place)
        && (a.text == b.text || text(a) == text(b) && !text(a).contains("regex:"))
}

/// Put `new` first in `all`, once, and let go of the oldest.
fn put_first(all: &mut Vec<Saved>, mut new: Saved) {
    new.text = new.text.trim().to_owned();
    if !worth(&new) {
        return;
    }
    all.retain(|s| !same(s, &new));
    all.insert(0, new);
    all.truncate(MOST);
}

#[derive(Debug, PartialEq)]
enum Turn {
    /// More was typed, so the words before were only a part.
    More,
    /// The same words, or some of them are being taken away.
    Open,
    /// They are gone, or are others now.
    Done,
}

fn turn(old: &str, new: &str) -> Turn {
    let (old, new) = (old.trim(), new.trim());
    if new.len() > old.len() && new.starts_with(old) {
        Turn::More
    } else if !new.is_empty() && old.starts_with(new) {
        Turn::Open
    } else {
        Turn::Done
    }
}

/// Where they are kept.
fn file() -> io::Result<PathBuf> {
    preferences::local("recent.json")
}

/// Those kept in the file at `path`, and a note when some could not be read.
fn load(path: &Path) -> (Vec<Saved>, Option<String>) {
    const LOST: &str = "Some recent searches could not be read.";
    // Never a pipe, nor a file of any size, in its place.
    let read = || {
        if !fs::metadata(path)?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = vec![];
        fs::File::open(path)?
            .take(LARGEST)
            .read_to_end(&mut bytes)?;
        Ok::<_, io::Error>(bytes)
    };
    let mut tries = 0;
    let bytes = loop {
        match read() {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (vec![], None),
            // Something may hold it for a moment at sign-in.
            Err(_) if tries < 10 => tries += 1,
            Err(e) => {
                UNREAD.store(true, Ordering::Relaxed);
                let why = format!("Recent searches could not be opened. {e}");
                return (vec![], Some(why));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let Some((list, mut lost)) = saved::read_list(&bytes) else {
        return (vec![], Some(LOST.into()));
    };
    let mut all: Vec<Saved> = vec![];
    for saved in list {
        if !worth(&saved) {
            lost = true;
        } else if all.len() < MOST && !all.iter().any(|s| same(s, &saved)) {
            all.push(saved);
        }
    }
    (all, lost.then(|| LOST.into()))
}

/// Write `all` to the file at `path`. Without any there is no file.
fn store(all: &[Saved], path: &Path) -> io::Result<()> {
    // What a write cut short left has searches in it too.
    biteverything::store::clear(path, false);
    if all.is_empty() {
        for path in [path, &path.with_extension("json.bad")] {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        return Ok(());
    }
    platform::make_way(path, &UNREAD, "recent searches")?;
    platform::put(path, &saved::write_list(all)?)
}

/// Writes a file away from the window's thread. Dropping it waits until the
/// last of it is written.
pub(super) struct Writer<T> {
    tx: Option<Sender<T>>,
    thread: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Writer<T> {
    pub(super) fn new(write: impl Fn(T) + Send + 'static) -> Self {
        let (tx, all) = channel::<T>();
        let thread = std::thread::spawn(move || {
            while let Ok(first) = all.recv() {
                write(all.try_iter().last().unwrap_or(first));
            }
        });
        Self {
            tx: Some(tx),
            thread: Some(thread),
        }
    }

    pub(super) fn send(&self, all: T) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(all);
        }
    }
}

/// The one for recent searches. `failed` is told why they could not be written.
fn writer(path: PathBuf, failed: impl Fn(String) + Send + 'static) -> Writer<Vec<Saved>> {
    Writer::new(move |all: Vec<Saved>| {
        if let Err(e) = store(&all, &path) {
            let what = if all.is_empty() { "delete" } else { "save" };
            failed(format!("Could not {what} recent searches. {e}"));
        }
    })
}

impl<T> Drop for Writer<T> {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Recent {
    /// The folders that those in the file are limited to.
    pub(super) fn places(&self) -> impl Iterator<Item = &PathBuf> {
        let all = self.all.iter().chain(&self.written);
        all.filter_map(|s| s.place.as_ref())
    }
}

impl App {
    /// Take in those of the last time.
    pub(super) fn load_recent(&mut self) {
        if !self.prefs.recent_searches {
            return;
        }
        if let Ok(path) = file() {
            let (all, told) = load(&path);
            self.recent.written.clone_from(&all);
            self.recent.all = all;
            if let Some(told) = told {
                self.warn(told);
            }
        }
    }

    /// Have these as the recent searches, here and in the file.
    pub(super) fn set_recent(&mut self, all: Vec<Saved>) {
        self.recent.all.clone_from(&all);
        self.write_recent(all);
    }

    fn write_recent(&mut self, all: Vec<Saved>) {
        let path = match file() {
            Ok(path) => path,
            Err(e) => return self.warn(format!("Could not save recent searches. {e}")),
        };
        let (send, window) = (self.news.0.clone(), self.window.clone());
        let writer = self.recent.writer.get_or_insert_with(|| {
            writer(path, move |why| {
                let _ = send.send(News::Failed(why));
                if let Some(ctx) = window.get() {
                    ctx.request_repaint();
                }
            })
        });
        writer.send(all.clone());
        self.recent.written = all;
        self.settle_marks();
    }

    /// Have the search on screen in the file once it rested, and out of it when
    /// it was only a part of another. Called with every frame.
    pub(super) fn hold_recent(&mut self, ctx: &Context) {
        if !self.prefs.recent_searches || preferences::unread() {
            return;
        }
        // Put away, a search does not grow old.
        let since = *self.recent.since.get_or_insert_with(Instant::now);
        let left = REST.saturating_sub(since.elapsed());
        if !left.is_zero() && !self.asked.text.is_empty() {
            ctx.request_repaint_after(left);
        }
        let mut all = self.recent.all.clone();
        if let Some(now) = self.at_rest().or_else(|| self.recent.rested.clone()) {
            put_first(&mut all, now);
        }
        if all != self.recent.written {
            self.write_recent(all);
        }
    }

    /// Delete the file, before it is written down that none are kept: cut short
    /// in between, nothing would delete it any more.
    pub(super) fn delete_recent(&mut self) -> io::Result<()> {
        // Waits for a write under way.
        self.recent.writer = None;
        store(&[], &file()?)?;
        // Should they be kept after all, they are written anew.
        self.recent.written = vec![];
        Ok(())
    }

    /// Forget them, once that is turned off in Settings. `back` is whether it
    /// was turned on.
    pub(super) fn settle_recent(&mut self, back: bool) {
        if !self.prefs.recent_searches {
            self.recent.rested = None;
            self.set_recent(vec![]);
        } else if back && self.recent.writer.is_none() {
            // It was only off as damaged preferences could not tell, and what
            // was there before still is.
            self.load_recent();
        }
    }

    fn take_down(&mut self, search: Saved) {
        // Where the preferences could not be opened, it may be off in them.
        if !self.prefs.recent_searches || preferences::unread() {
            return;
        }
        let mut all = self.recent.all.clone();
        put_first(&mut all, search);
        if all != self.recent.all {
            self.set_recent(all);
        }
    }

    /// Something was done with a result, so its search was of use.
    pub(super) fn searched(&mut self) {
        self.take_down(Saved::of(&self.query));
    }

    // The search on screen, if it was left alone for long enough and found
    // something by the words typed.
    fn at_rest(&self) -> Option<Saved> {
        let long = self.recent.since.is_some_and(|s| s.elapsed() >= REST);
        let found = !self.waiting && self.results.total > 0 && self.results.corrected.is_none();
        let now = (long && found).then(|| Saved::of(&self.asked));
        now.filter(worth)
    }

    // Set the search on screen aside if it rested.
    fn rest_recent(&mut self) {
        if let Some(now) = self.at_rest() {
            let before = self.recent.rested.replace(now);
            let before = before.filter(|b| b.text != self.asked.text);
            if let Some(before) = before {
                self.take_down(before);
            }
        }
    }

    /// The folder `from` that the search on screen is limited to is at `to`
    /// now. It is still the same search, and none in the old place is kept.
    pub(super) fn carry_recent(&mut self, from: &Path, to: &Path) {
        self.rest_recent();
        self.recent.since = self.recent.since.map(|_| Instant::now());
        if let Some(rested) = &mut self.recent.rested
            && rested.place.as_deref() == Some(from)
        {
            rested.place = Some(to.to_owned());
        }
    }

    /// The search on screen is about to be another.
    pub(super) fn turn_recent(&mut self) {
        self.rest_recent();
        self.recent.since = Some(Instant::now());
        self.recent.passed = false;
        let old = self.recent.rested.as_ref();
        match old.map(|old| turn(&old.text, &self.query.text)) {
            Some(Turn::More) => self.recent.rested = None,
            Some(Turn::Done) => {
                if let Some(old) = self.recent.rested.take() {
                    self.take_down(old);
                }
            }
            Some(Turn::Open) | None => {}
        }
    }

    /// The window is left, so the search on screen is done with.
    pub(super) fn leave_recent(&mut self) {
        let last = self.at_rest().or_else(|| self.recent.rested.take());
        (self.recent.since, self.recent.rested) = (None, None);
        // Down in the empty box brings the list again the next time.
        self.recent.passed = false;
        if let Some(last) = last {
            self.take_down(last);
        }
    }

    /// Wait until the last of it is written.
    pub(super) fn finish_recent(&mut self) {
        self.leave_recent();
        if self.prefs.recent_searches && self.recent.written != self.recent.all {
            self.write_recent(self.recent.all.clone());
        }
        self.recent.writer = None;
    }

    fn may_list_recent(&self) -> bool {
        self.query.text.is_empty()
            && !self.recent.all.is_empty()
            && self.disk.is_none()
            && self.dialog.is_none()
    }

    /// Show the list, as the person came to the search box.
    pub(super) fn open_recent(&mut self) {
        self.recent.open = self.may_list_recent();
    }

    fn close_recent(&mut self, ctx: &Context, editor: Id) {
        self.recent.open = false;
        self.recent.passed = true;
        self.recent.wanted = None;
        keys_to(ctx, editor);
    }

    /// The keys that are for the list: Down from the empty box goes to it, and
    /// from its last row on to the files. None is where words came `early`, in
    /// the same frame, as the box is not empty then.
    pub(super) fn recent_keys(&mut self, ctx: &Context, editor: Id, early: bool) {
        if early {
            self.recent.open = false;
            return;
        }
        let key = |code| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, code));
        let focused = ctx.memory(|m| m.focused());
        if !self.recent.open {
            let ours = focused.is_none_or(|id| id == editor) && !self.row_focus;
            // With a kind or a folder chosen the files are what is looked at.
            let filter = self.query.kind.is_some() || self.query.scope.is_some();
            if ours
                && !filter
                && !self.recent.passed
                && self.may_list_recent()
                && key(Key::ArrowDown)
            {
                (self.recent.open, self.recent.wanted) = (true, Some(0));
            }
            return;
        }
        // egui lets go of the keys at Escape by itself.
        if key(Key::Escape) {
            return self.close_recent(ctx, editor);
        }
        let on = self.recent.parts.iter().find(|p| Some(p.0) == focused);
        let row = on.and_then(|p| p.1);
        let last = self.recent.all.len().saturating_sub(1);
        if key(Key::ArrowDown) {
            match row {
                None => self.recent.wanted = Some(0),
                Some(i) if i < last => self.recent.wanted = Some(i + 1),
                Some(_) => {
                    self.close_recent(ctx, editor);
                    self.step(0, false);
                    self.show_row(ctx);
                }
            }
        } else if key(Key::ArrowUp) {
            match row {
                Some(0) | None => keys_to(ctx, editor),
                Some(i) => self.recent.wanted = Some(i - 1),
            }
        } else if let Some(i) = row
            && (key(Key::Delete) || MAC && key(Key::Backspace))
        {
            self.drop_recent(ctx, i, editor);
        } else if on.is_none() {
            // The first file is behind the list, so Enter is not for it.
            key(Key::Enter);
        } else if ctx.input(|i| {
            let typed = |e: &Event| matches!(e, Event::Text(t) if t != " ");
            i.events.iter().any(typed)
        }) {
            keys_to(ctx, editor);
        }
    }

    // Take one off, and have the keys go to the one now in its place.
    fn drop_recent(&mut self, ctx: &Context, i: usize, editor: Id) {
        let mut all = self.recent.all.clone();
        if i < all.len() {
            all.remove(i);
        }
        match all.len() {
            0 => keys_to(ctx, editor),
            left => self.recent.wanted = Some(i.min(left - 1)),
        }
        self.set_recent(all);
    }

    /// The list, below the search box at `bar` that `edit` is in.
    pub(super) fn recent_list(&mut self, ui: &mut Ui, edit: &Response, bar: Rect) {
        if edit.clicked() || edit.changed() {
            self.open_recent();
        }
        if !self.recent.open {
            return;
        }
        let ctx = ui.ctx().clone();
        let focused = ctx.memory(|m| m.focused());
        let pointed = ctx.input(|i| i.pointer.interact_pos());
        let within = self.focus
            || self.recent.wanted.is_some()
            || focused == Some(edit.id)
            || self.recent.parts.iter().any(|p| Some(p.0) == focused)
            || (self.recent.place.zip(pointed)).is_some_and(|(r, at)| r.contains(at));
        if !within || self.row_focus || !self.may_list_recent() {
            self.recent.open = false;
            self.recent.wanted = None;
            self.recent.parts.clear();
            return;
        }
        let all = self.recent.all.clone();
        let size = vec2(bar.width(), HEAD + all.len() as f32 * ROW + 6.);
        let place = Rect::from_min_size(bar.left_bottom() + vec2(0., 5.), size);
        let (mut chosen, mut gone, mut clear) = (None, None, false);
        let mut parts = vec![];
        Area::new(Id::new("recent-list"))
            .order(Order::Foreground)
            .movable(false)
            .fade_in(false)
            .fixed_pos(place.min)
            .show(&ctx, |ui| {
                ui.allocate_rect(place, Sense::hover());
                let (visuals, p) = (ui.visuals().clone(), ui.painter().clone());
                let corner = visuals.menu_corner_radius;
                p.add(visuals.popup_shadow.as_shape(place, corner));
                p.rect(
                    place,
                    corner,
                    surface(),
                    Stroke::new(1_f32, line()),
                    StrokeKind::Inside,
                );
                let middle = place.top() + HEAD / 2. + 2.;
                let at = pos2(place.left() + 14., middle);
                label(&p, at, "Recent searches", bold(12.), muted());
                clear = clear_button(ui, pos2(place.right() - 8., middle), &mut parts);
                for (i, saved) in all.iter().enumerate() {
                    let top = place.top() + HEAD + i as f32 * ROW;
                    let r = rect(place.left() + 5., top, place.width() - 10., ROW - 2.);
                    let resp = ui
                        .interact(r, row_id(i), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    parts.push((resp.id, Some(i)));
                    if self.recent.wanted == Some(i) {
                        keys_to(&ctx, resp.id);
                        // In its first frame the list is only measured.
                        if !ui.is_sizing_pass() {
                            self.recent.wanted = None;
                        }
                    }
                    if resp.has_focus() || resp.contains_pointer() {
                        let fill = if resp.has_focus() { select() } else { hover() };
                        p.rect_filled(r, 6, fill);
                    }
                    let about = self.about_recent(saved, &all);
                    recent_row(&p, r, saved, &about);
                    accessible(ui, &resp, &saved.text, None);
                    let whole = saved.whole().replace('\n', ", ");
                    ctx.accesskit_node_builder(resp.id, |n| n.set_description(whole));
                    if resp.clicked() {
                        chosen = Some(i);
                    }
                    let cross = rect(r.right() - 30., r.center().y - 13., 26., 26.);
                    let off = ui.push_id(i, |ui| {
                        icon_button(ui, cross, Icon::Close, "Remove from recent searches")
                    });
                    let off = off.inner;
                    ctx.accesskit_node_builder(off.id, |n| n.set_description(&*saved.text));
                    parts.push((off.id, Some(i)));
                    if off.clicked() {
                        gone = Some(i);
                    }
                    if !resp.contains_pointer() || off.contains_pointer() {
                        continue;
                    }
                    resp.on_hover_text(saved.whole());
                }
            });
        // egui leaves the arrows to us then.
        if let Some(id) = focused.filter(|id| parts.iter().any(|p| p.0 == *id)) {
            let arrows = EventFilter {
                vertical_arrows: true,
                horizontal_arrows: true,
                ..Default::default()
            };
            ctx.memory_mut(|m| m.set_focus_lock_filter(id, arrows));
        }
        (self.recent.parts, self.recent.place) = (parts, Some(place));
        if clear {
            self.set_recent(vec![]);
            keys_to(&ctx, edit.id);
        } else if let Some(i) = gone {
            self.drop_recent(&ctx, i, edit.id);
        } else if let Some(i) = chosen {
            self.query = all[i].query();
            self.recent.open = false;
            self.focus = true;
        }
    }

    // What there is to a search beside its words, on one line.
    fn about_recent(&self, saved: &Saved, among: &[Saved]) -> String {
        let place = self.saved_place(saved, among);
        let place = (!place.is_empty()).then(|| format!("in {place}"));
        let kind = saved.kind_name().map(str::to_owned);
        let order = saved.order().map(str::to_owned);
        let all: Vec<_> = [kind, place, order].into_iter().flatten().collect();
        all.join("  ·  ")
    }
}

fn recent_row(p: &Painter, r: Rect, saved: &Saved, about: &str) {
    let y = r.center().y;
    symbol(p, pos2(r.left() + 16., y), 17., muted(), saved.icon());
    let room = r.width() - 34. - 40.;
    let small = FontId::proportional(12.);
    let size = |text: &str, font| p.layout_no_wrap(text.into(), font, ink()).size().x;
    let mut wide = room;
    if !about.is_empty() {
        // Each gets what the other leaves, and half at the least.
        const GAP: f32 = 12.;
        let whole = size(about, small.clone()) + 1.;
        let least = whole.min((room - GAP) / 2.);
        let text = size(&saved.text, FontId::proportional(14.)) + 1.;
        wide = text.min(room - GAP - least);
        let left = room - GAP - wide;
        let at = pos2(r.left() + 34. + wide + GAP, y + 0.5);
        clipped(p, at, left, about, small, muted());
    }
    let at = pos2(r.left() + 34., y);
    clipped(p, at, wide, &saved.text, FontId::proportional(14.), ink());
}

// The button that clears the list, up to `right`.
fn clear_button(ui: &Ui, right: Pos2, parts: &mut Vec<(Id, Option<usize>)>) -> bool {
    let font = FontId::proportional(12.);
    let text = ui
        .painter()
        .layout_no_wrap("Clear all".into(), font, blue());
    let size = text.size();
    let r = rect(right.x - size.x - 16., right.y - 12., size.x + 16., 24.);
    let resp = ui
        .interact(r, Id::new("recent-clear"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(r, 6, hover());
    }
    ui.painter().galley(r.center() - size / 2., text, blue());
    accessible(ui, &resp, "Clear all recent searches", None);
    parts.push((resp.id, None));
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(all: &[Saved]) -> Vec<&str> {
        all.iter().map(|s| &*s.text).collect()
    }

    fn place(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("bit-recent-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder.join("recent.json")
    }

    #[test]
    fn five_are_kept_the_newest_first_and_each_once() {
        let mut all = vec![];
        for text in ["a", "b", "c", "d", "e", "f"] {
            put_first(&mut all, text.to_owned().into());
        }
        assert_eq!(words(&all), ["f", "e", "d", "c", "b"]);
        put_first(&mut all, " D ".to_owned().into());
        assert_eq!(words(&all), ["D", "f", "e", "c", "b"]);
        // Another order is the same search, another kind is not.
        let mut sorted = Saved::from("d".to_owned());
        sorted.sort = Sort::Size;
        put_first(&mut all, sorted.clone());
        assert_eq!(all.len(), MOST);
        assert_eq!(all[0], sorted);
        let images = Saved {
            kind: Some(Kind::Image),
            ..sorted
        };
        put_first(&mut all, images);
        assert_eq!(words(&all), ["d", "d", "f", "e", "c"]);
        // Capitals tell two patterns apart: one is digits, one all but them.
        let mut patterns = vec![];
        for text in [r"regex:^\d+$", r"regex:^\D+$", r"regex:^\D+$"] {
            put_first(&mut patterns, text.to_owned().into());
        }
        assert_eq!(words(&patterns), [r"regex:^\D+$", r"regex:^\d+$"]);
        let kept = all.clone();
        for text in ["", "  ", "a\u{7}b", &"x".repeat(LONGEST + 1)] {
            put_first(&mut all, text.to_owned().into());
        }
        assert_eq!(all, kept);
    }

    #[test]
    fn only_words_that_are_done_with_count() {
        assert_eq!(turn("inv", "invoice"), Turn::More);
        assert_eq!(turn("report", "report 2025"), Turn::More);
        assert_eq!(turn("invoice", "invoi"), Turn::Open);
        assert_eq!(turn("invoice", "invoice "), Turn::Open);
        assert_eq!(turn("invoice", ""), Turn::Done);
        assert_eq!(turn("invoice 2025", "invoice 2026"), Turn::Done);
        assert_eq!(turn("invoice", "tax"), Turn::Done);
    }

    #[test]
    fn they_come_back_whole_and_a_damaged_file_does_no_harm() {
        let file = place("file");
        assert!(load(&file) == (vec![], None));
        let all = vec![
            Saved {
                text: "tax".into(),
                kind: Some(Kind::Image),
                place: Some("/home/ana/Work".into()),
                sort: Sort::Size,
                descending: true,
            },
            Saved::from("content:budget".to_owned()),
        ];
        store(&all, &file).unwrap();
        assert!(load(&file) == (all.clone(), None));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for (text, left) in [
            ("[{", &[][..]),
            ("", &[]),
            (r#"{"text": "a"}"#, &[]),
            (r#"[1, {"text": "a"}, {"text": ""}]"#, &["a"]),
            (r#"[{"text": "a", "kind": "smell"}]"#, &["a"]),
            (r#"[{"text": "a\nb"}, {"text": "c"}]"#, &["c"]),
        ] {
            fs::write(&file, text).unwrap();
            let (all, told) = load(&file);
            assert_eq!(words(&all), left, "{text}");
            assert!(told.is_some(), "{text}");
        }
        // By another program, with too many and one twice.
        let many = r#"[{"text":"a"},{"text":"A"},{"text":"b"},{"text":"c"},
            {"text":"d"},{"text":"e"},{"text":"f"}]"#;
        fs::write(&file, many).unwrap();
        assert_eq!(words(&load(&file).0), ["a", "b", "c", "d", "e"]);
        // Not read to its end.
        fs::write(&file, vec![b' '; 3 << 20]).unwrap();
        assert!(load(&file).1.is_some());
        // One of these is what a write that was cut short leaves.
        let left = file.with_file_name("recent.1.tmp");
        fs::write(&left, "tax").unwrap();
        store(&[], &file).unwrap();
        assert!(!file.exists() && !left.exists());
        store(&[], &file).unwrap();
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_last_is_written_and_a_failure_is_told() {
        let file = place("writer");
        let (send, told) = channel();
        let tell = move |why| send.send(why).unwrap();
        let keep = writer(file.clone(), tell.clone());
        for n in 0..50 {
            let all = vec![Saved::from(n.to_string())];
            keep.send(all);
        }
        drop(keep);
        assert_eq!(words(&load(&file).0), ["49"]);
        assert!(told.try_recv().is_err());
        // A folder in its place cannot be replaced.
        fs::remove_file(&file).unwrap();
        fs::create_dir_all(file.join("in the way")).unwrap();
        let keep = writer(file.clone(), tell);
        keep.send(vec![Saved::from("tax".to_owned())]);
        let why = told.recv().unwrap();
        assert!(why.starts_with("Could not save recent searches."), "{why}");
        keep.send(vec![]);
        assert!(told.recv().unwrap().starts_with("Could not delete"));
        drop(keep);
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
