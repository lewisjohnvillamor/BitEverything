//! The question, asked once, whether to list first what is opened. Until it
//! was asked the openings are counted, and only that: a number says how many
//! there were, nothing of what.
use super::*;
use preferences::Preferences;

/// How many times something is opened before it is asked.
const ENOUGH: u8 = 5;
/// In how many runs it is asked at most, while it is passed over. As many
/// also stand for an answer.
pub(super) const RUNS: u8 = 2;

const TITLE: &str = "List what you open first?";
const ABOUT: &str = "Remembered only on this computer.";

/// How it stands in this run.
#[derive(Copy, Clone, Default, PartialEq)]
pub(super) enum Offer {
    #[default]
    Waiting,
    Shown,
    Over,
}

impl Preferences {
    /// Never ask again, and leave no count behind.
    pub(super) fn settle_offer(&mut self) {
        (self.openings, self.offers) = (0, RUNS);
    }

    fn may_offer(&self) -> bool {
        !self.remember_opened && self.offers < RUNS && !preferences::unread()
    }
}

impl App {
    /// Count a file or folder opened, until there are enough of them.
    pub(super) fn count_opening(&mut self) {
        if self.prefs.may_offer() && self.prefs.openings < ENOUGH {
            self.prefs.openings += 1;
            // Nobody asked for this, so nobody is told where it fails.
            let _ = self.prefs.save();
        }
    }

    /// Begin to ask if it is time and the full window with its list is `seen`.
    pub(super) fn begin_offer(&mut self, ctx: &Context, seen: bool) {
        if self.offer != Offer::Waiting
            || !seen
            || self.quick
            || self.disk.is_some()
            || self.many()
            || self.results.hits.is_empty()
            || self.dialog.is_some()
            || self.renaming.is_some()
            || self.prefs.openings < ENOUGH
            || !self.prefs.may_offer()
        {
            return;
        }
        self.prefs.offers += 1;
        if self.prefs.offers >= RUNS {
            self.prefs.settle_offer();
        }
        let (row, height) = self.rows_shown(ctx);
        let below = self.selected as f32 * row - self.offset;
        // Where it cannot be kept that it was asked, it would be for ever.
        self.offer = match self.prefs.save() {
            Ok(()) => Offer::Shown,
            Err(_) => Offer::Over,
        };
        // The row just opened is not left behind the bar.
        if self.offering() && (0. ..height).contains(&below) {
            self.show_row(ctx);
        }
    }

    /// Whether the question is at the foot of the table. The bar of a
    /// selection takes its place for as long as that is there, and a page that
    /// says why nothing is listed needs the room.
    pub(super) fn offering(&self) -> bool {
        self.offer == Offer::Shown
            && !self.prefs.remember_opened
            && !self.quick
            && self.disk.is_none()
            && !self.many()
            && !self.results.hits.is_empty()
    }

    /// The bar below the table that asks.
    pub(super) fn offer_bar(&mut self, ui: &mut Ui, w: f32, h: f32) {
        if !self.offering() {
            return;
        }
        let side = self.sidebar_width();
        let high = self.bar_height();
        let r = rect(side, h - 41. - high, w - side, high);
        let p = ui.painter().clone();
        p.rect_filled(r, 0, surface());
        p.hline(r.x_range(), r.top(), Stroke::new(1_f32, line()));
        let (left, end) = (r.left() + 24., r.right() - 24.);
        const BUTTON: f32 = 100.;
        let buttons = end - 2. * (BUTTON + 8.) - 28.;
        let text = Rect::from_min_max(pos2(left, r.top()), pos2(buttons - 12., r.bottom()));
        let (font, y) = (FontId::proportional(12.), r.center().y);
        let room = text.width();
        clipped(&p, pos2(left, y - 9.), room, TITLE, bold(13.), ink());
        clipped(&p, pos2(left, y + 9.), room, ABOUT, font, muted());
        // Read out when the screen reader is done with what it is at.
        let told = ui.interact(text, Id::new("offer"), Sense::hover());
        let words = format!("{TITLE} {ABOUT}");
        told.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, &words));
        ui.ctx().accesskit_node_builder(told.id, |n| {
            n.set_role(accesskit::Role::Status);
            n.set_live(accesskit::Live::Polite);
        });
        // The first on screen is added first, as the Tab key goes by that.
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_max(pos2(buttons, r.top()), r.max))
                .layout(Layout::left_to_right(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 8.;
        let yes = action_sized(&mut row, "Turn on", false, BUTTON);
        let no = action_sized(&mut row, "No, thanks", false, BUTTON);
        for button in [&yes, &no] {
            ui.ctx()
                .accesskit_node_builder(button.id, |n| n.set_description(TITLE));
        }
        let place = row.allocate_space(vec2(28., 28.)).1;
        let close = icon_button(&mut row, place, Icon::Close, "Do not ask again");
        if yes.clicked() {
            self.answer_offer(ui.ctx(), true);
        } else if no.clicked() || close.clicked() {
            self.answer_offer(ui.ctx(), false);
        }
    }

    fn answer_offer(&mut self, ctx: &Context, yes: bool) {
        let mut prefs = self.prefs.clone();
        prefs.settle_offer();
        prefs.remember_opened = yes;
        match prefs.save() {
            Ok(()) => {
                self.prefs = prefs;
                if yes {
                    self.notify("Turned on. You can turn it off in Settings.");
                }
            }
            Err(e) => {
                if !yes {
                    self.prefs.settle_offer();
                }
                self.warn(format!("Could not save preferences. {e}"));
            }
        }
        self.offer = Offer::Over;
        // The keyboard goes back to the search box, its text as it was.
        ctx.memory_mut(|m| m.request_focus(Id::new("search")));
        ctx.request_repaint();
    }
}
