//! What the window tells the person at its foot, and what threads that do
//! something away from the window tell it.
use super::*;
use std::collections::{HashSet, VecDeque};

/// What came of something done away from the window.
#[derive(Debug, PartialEq)]
pub(super) enum News {
    Done(String),
    // Why something could not be done, or what cannot be brought back.
    Failed(String),
    // Whether an item was opened, or shown in its folder where that is set.
    Launched(PathBuf, bool, Result<(), String>),
    // A new name for a file, whether it was entered, and where the file is
    // now or why it is not.
    Renamed(actions::Renaming, bool, Result<PathBuf, String>),
    // Duplicates that are no longer in their place.
    Gone(HashSet<PathBuf>),
    // Which folders the places searched are, and where some are now.
    Followed(follow::Found),
}

/// How long a message stays.
const BRIEF: Duration = Duration::from_secs(4);
/// And one that nothing else will say again.
const LONG: Duration = Duration::from_secs(12);
/// How many lines one takes at most.
const LINES: usize = 4;
/// And how many are on screen at once.
const SHOWN: usize = 4;

#[derive(Debug)]
struct Message {
    text: String,
    // Its own, so that a screen reader tells of it each time, also of one
    // with the same words as the last.
    number: usize,
    // Since when it is on screen.
    since: Option<Instant>,
    lasting: bool,
}

impl Message {
    // The place on screen that takes the clicks for it.
    fn id(&self) -> Id {
        Id::new(("message", self.number))
    }

    fn left(&self) -> Duration {
        let all = if self.lasting { LONG } else { BRIEF };
        all.saturating_sub(self.since.map_or(Duration::ZERO, |s| s.elapsed()))
    }
}

/// Those yet to be read, the oldest first.
#[derive(Default)]
pub(super) struct Messages(VecDeque<Message>, usize);

impl Messages {
    /// A short message takes the place of the one before it. Those that last
    /// all stay until their time is over.
    fn add(&mut self, text: String, lasting: bool) {
        self.0.retain(|m| m.lasting && m.text != text);
        self.1 += 1;
        self.0.push_back(Message {
            text,
            number: self.1,
            since: None,
            lasting,
        });
    }

    #[cfg(test)]
    pub(super) fn all(&self) -> Vec<(&str, Option<Instant>)> {
        self.0.iter().map(|m| (&*m.text, m.since)).collect()
    }

    /// Whether the pointer is on one.
    pub(super) fn pointed_at(&self, ctx: &Context) -> bool {
        let on = |m: &Message| {
            ctx.read_response(m.id())
                .is_some_and(|r| r.contains_pointer())
        };
        self.0.iter().any(on)
    }
}

impl App {
    pub(super) fn notify(&mut self, s: impl Into<String>) {
        self.messages.add(s.into(), false);
    }

    /// Say why something could not be done, for long enough to read it.
    pub(super) fn warn(&mut self, s: impl Into<String>) {
        self.messages.add(s.into(), true);
    }

    /// Take in what came of things done away from the window.
    pub(super) fn hear(&mut self) {
        while let Ok(news) = self.news.1.try_recv() {
            self.learn(news);
        }
    }

    pub(super) fn learn(&mut self, news: News) {
        match news {
            News::Done(text) => self.notify(text),
            News::Failed(text) => self.warn(text),
            News::Launched(path, reveal, result) => self.launched(path, reveal, result),
            News::Renamed(renaming, entered, to) => self.renamed(renaming, entered, to),
            News::Followed(found) => self.followed(found),
            News::Gone(paths) => {
                if let Some(disk) = &mut self.disk {
                    let views = disk.duplicates.iter_mut().chain(&mut disk.kept);
                    views.for_each(|view| view.gone(&paths));
                }
            }
        }
    }

    /// The messages above the footer, the oldest lowest. Their time begins
    /// once they are `seen`, and those there is no room for wait.
    pub(super) fn messages(&mut self, ui: &mut Ui, w: f32, h: f32, seen: bool) {
        self.messages.0.retain(|m| !m.left().is_zero());
        if !seen {
            return;
        }
        let side = if self.quick { 0. } else { self.sidebar_width() };
        let mut bottom = h - 52. - self.bar_height();
        let mut close = None;
        for (n, message) in self.messages.0.iter_mut().enumerate().take(SHOWN) {
            let mut job = text::LayoutJob::simple(
                message.text.clone(),
                FontId::proportional(14.),
                surface(),
                w - side - 48. - 28. - 24.,
            );
            job.wrap.max_rows = LINES;
            let galley = ui.painter().layout_job(job);
            let high = (galley.size().y + 20.).max(38.);
            if n > 0 && bottom - high < h / 3. {
                break;
            }
            let r = rect(side + 24., bottom - high, w - side - 48., high);
            bottom = r.top() - 8.;
            message.since.get_or_insert_with(Instant::now);
            ui.ctx().request_repaint_after(message.left());
            // What lies below it is not to be dragged by it either.
            let resp = ui
                .interact(r, message.id(), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::PointingHand);
            let p = ui.painter();
            p.rect_filled(r, 10, ink());
            let at = pos2(r.left() + 14., r.center().y - galley.size().y / 2.);
            p.galley(at, galley, surface());
            let cross = pos2(r.right() - 19., r.center().y);
            symbol(p, cross, 13., surface(), Icon::Close);
            accessible(ui, &resp, &message.text, None);
            // Read out as it comes, one that lasts before anything else.
            let (role, live) = if message.lasting {
                (accesskit::Role::Alert, accesskit::Live::Assertive)
            } else {
                (accesskit::Role::Status, accesskit::Live::Polite)
            };
            ui.ctx().accesskit_node_builder(resp.id, |n| {
                n.set_role(role);
                n.set_live(live);
            });
            if resp.clicked() {
                close = Some(n);
            }
        }
        if let Some(n) = close {
            self.messages.0.remove(n);
            ui.ctx().request_repaint();
        }
    }
}

#[test]
fn messages_that_last_are_all_kept() {
    let mut all = Messages::default();
    let texts = |all: &Messages| -> Vec<String> {
        let texts = all.all();
        texts.iter().map(|m| m.0.to_owned()).collect()
    };
    all.add("Copied".into(), false);
    all.add("Not moved".into(), true);
    assert_eq!(texts(&all), ["Not moved"]);
    all.add("Not opened".into(), true);
    all.add("Path copied".into(), false);
    all.add("Name copied".into(), false);
    assert_eq!(texts(&all), ["Not moved", "Not opened", "Name copied"]);
    // Said again it is there once, and as long as if it were new.
    all.0[0].since = Some(Instant::now());
    all.add("Not moved".into(), true);
    assert_eq!(texts(&all), ["Not opened", "Not moved"]);
    assert!(all.0[1].since.is_none());
    let long_ago = Instant::now().checked_sub(BRIEF);
    all.0[1].since = long_ago;
    assert!(!all.0[1].left().is_zero());
    all.0[1].lasting = false;
    assert!(all.0[1].left().is_zero());
}
