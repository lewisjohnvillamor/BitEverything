use super::*;
use crate::saved::Saved;

/// A number of these, which are named in the plural.
pub fn counted(n: usize, what: &str) -> String {
    let one = |what: &str| {
        let one = what.replacen("results", "result", 1);
        one.replacen("matches", "match", 1)
    };
    format!(
        "{} {}",
        number(n),
        if n == 1 { one(what) } else { what.into() }
    )
}

#[test]
fn one_result_is_not_several() {
    assert_eq!(counted(1, "results"), "1 result");
    assert_eq!(counted(1, "close matches"), "1 close match");
    assert_eq!(counted(1, "results so far"), "1 result so far");
    assert_eq!(counted(0, "results"), "0 results");
    assert_eq!(counted(2, "results so far"), "2 results so far");
}

/// How many of these, from the end, fit in `room` with `gap` before each.
fn fitting(widths: &[f32], gap: f32, room: f32) -> usize {
    let mut left = room;
    let fits = |w: &&f32| {
        left -= *w + gap;
        left >= 0.
    };
    widths.iter().rev().take_while(fits).count()
}

#[test]
fn key_hints_give_way_from_the_first_on() {
    let widths = [60., 140., 70.];
    assert_eq!(fitting(&widths, 20., 330.), 3);
    assert_eq!(fitting(&widths, 20., 329.), 2);
    assert_eq!(fitting(&widths, 20., 100.), 1);
    assert_eq!(fitting(&widths, 20., 50.), 0);
}

impl App {
    pub fn switch_mode(&mut self, ctx: &Context, quick: bool) {
        self.left = (self.quick && !quick).then(|| ctx.screen_rect().size());
        // Either of the two can be maximized, and only then is told not to be.
        if maximized(ctx) || (quick && !self.quick && self.maximized) {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        self.quick = quick;
        self.disk = None;
        self.focus = true;
        self.scroll = Some(0.);
        self.unpick();
        let (min, size) = if quick {
            (vec2(500., 310.), vec2(660., 422.))
        } else {
            (place::SMALLEST, self.full_size)
        };
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(min));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        // Last, so that the size above is the one it goes back to.
        if !quick && self.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }
    /// Keep in mind how the full window is, for when quick search is left.
    pub fn measure(&mut self, ctx: &Context) {
        let size = ctx.screen_rect().size();
        if self.quick || self.left == Some(size) || out_of_sight(ctx) {
            return;
        }
        self.left = None;
        self.maximized = maximized(ctx);
        if !self.maximized {
            self.full_size = size;
        }
    }
    // The room the kind and the place take below the search box.
    fn quick_filters(&self) -> f32 {
        let any = self.query.kind.is_some() || self.query.scope.is_some();
        if any { 32. } else { 0. }
    }

    /// The room above the list for all there is to say of the search.
    pub fn quick_top(&self) -> f32 {
        self.quick_filters() + self.note_height()
    }

    // The kind and the place kept from the full window, as files elsewhere
    // would be missed without a word of it. A click takes one off.
    fn quick_chips(&mut self, ui: &mut Ui, w: f32) {
        const Y: f32 = 88.;
        let (font, end) = (FontId::proportional(12.), w - 20.);
        let at = pos2(57., Y);
        let only = (ui.painter()).text(at, Align2::LEFT_CENTER, "Only", font, muted());
        let mut start = only.right() + 8.;
        let kind = Saved::of(&self.query).kind_name();
        let place =
            (self.query.scope.as_ref()).map(|p| (self.place_name(p), p.display().to_string()));
        if let Some(name) = kind
            && chip(ui, &mut start, name, None, end, Y)
        {
            self.query.kind = None;
            self.focus = true;
        }
        if let Some((name, whole)) = place
            && chip(ui, &mut start, &name, Some(&whole), end, Y)
        {
            self.query.scope = None;
            self.focus = true;
        }
    }

    pub fn quick_panel(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let h = ui.available_height();
        let p = ui.painter().clone();
        symbol(&p, pos2(31., 34.), 24., blue(), Icon::Search);
        let edit = ui.put(
            rect(56., 12., w - 194., 44.),
            TextEdit::singleline(&mut self.query.text)
                .id(Id::new("quick"))
                .frame(false)
                .vertical_align(Align::Center)
                .font(FontId::proportional(21.))
                .hint_text("Search files and folders"),
        );
        ui.ctx()
            .accesskit_node_builder(edit.id, |n| n.set_label("Quick search"));
        self.ask();
        if self.focus {
            recent::keys_to(ui.ctx(), edit.id);
            if let Some(mut s) = TextEdit::load_state(ui.ctx(), edit.id) {
                s.cursor.set_char_range(Some(text::CCursorRange::two(
                    text::CCursor::new(0),
                    text::CCursor::new(self.query.text.chars().count()),
                )));
                s.store(ui.ctx(), edit.id)
            }
            self.focus = false;
        }
        if ui
            .put(rect(w - 131., 18., 114., 32.), Button::new("Full search"))
            .clicked()
        {
            self.switch_mode(ui.ctx(), false);
        }
        p.hline(0. ..=w, 67., Stroke::new(1_f32, line()));
        let filters = self.quick_filters();
        if filters > 0. {
            self.quick_chips(ui, w);
        }
        self.recent_list(ui, &edit, rect(12., 12., w - 24., 52.));
        let lower = self.quick_top();
        let area = rect(8., 75. + lower, w - 16., h - 120. - lower);
        let mut body = ui.new_child(UiBuilder::new().max_rect(area));
        body.spacing_mut().item_spacing.y = 0.;
        let mut scroll = ScrollArea::vertical().id_salt("quick-list");
        if let Some(y) = self.scroll.take() {
            scroll = scroll.vertical_scroll_offset(y)
        }
        let mut open = false;
        let mut action = None;
        let mut next = false;
        let out = scroll.show_rows(&mut body, ROW, self.results.hits.len(), |ui, rows| {
            next = rows.end + 24 >= self.results.hits.len()
                && self.results.hits.len() < self.results.total;
            for i in rows {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                let item = self.results.path(i);
                let id = ui.make_persistent_id(("row", &item));
                let resp = ui.interact(r, id, Sense::click());
                open |= self.row_input(ui, i, &item, &resp);
                let selected = self.picked_row(i, &item);
                if selected || resp.hovered() {
                    ui.painter().rect_filled(
                        r.shrink(1.),
                        8,
                        if selected { select() } else { hover() },
                    );
                }
                let place =
                    Rect::from_min_size(r.left_top() + vec2(39., 3.), vec2(r.width() - 60., 24.));
                let renaming = self.rename_box(ui, &item, place);
                let (d, e) = self.results.row(i);
                let mark = self.found_in(i);
                let p = ui.painter();
                let at = r.left_center() + vec2(24., 0.);
                file_icon(p, at, e.kind(), d.folded(e));
                if !renaming {
                    let at = pos2(r.right() - 16., r.top() + 15.);
                    let taken = mark.map_or(0., |m| tag(p, at, m) + 8.);
                    clipped(
                        p,
                        r.left_top() + vec2(47., 15.),
                        r.width() - 68. - taken,
                        &d.name(e),
                        bold(14.),
                        ink(),
                    );
                }
                clipped(
                    p,
                    r.left_top() + vec2(47., 33.),
                    r.width() - 68.,
                    &actions::homely(&d.path(), self.home.as_deref()),
                    FontId::proportional(12.),
                    muted(),
                );
                accessible(ui, &resp, &d.name(e), Some(selected));
                if let Some(mark) = mark {
                    ui.ctx().accesskit_node_builder(resp.id, |n| {
                        n.set_description(format!("Found {mark}"))
                    });
                }
                resp.context_menu(|ui| {
                    if let Some(chosen) = self.menu(ui) {
                        action = Some(chosen);
                    }
                });
            }
        });
        self.offset = out.state.offset.y;
        if next {
            self.more();
        }
        if open {
            action = Some(Action::Open);
        }
        if let Some(a) = action {
            self.action(ui.ctx(), a)
        }
        if let Some(problem) = &self.results.problem {
            note(
                ui,
                rect(57., 78. + filters, w - 77., 20.),
                [problem, problem],
                warning(),
            );
        } else if let Some([short, whole]) = self.corrected() {
            let line = rect(55., 74. + filters, w - 75., 20.);
            note(ui, line, [&short, &whole], ink());
        } else if self.results.hits.is_empty() {
            let waits = self.loading
                || self.results.partial
                || self.unread() > 0
                || self.pictures_left().is_some();
            let gone = self.scope_says().map(|(_, why)| why);
            let places = || self.only_searched().filter(|_| !waits);
            if let Some(about) = gone.or_else(places) {
                let font = FontId::proportional(13.);
                let mut job = text::LayoutJob::simple(about, font, muted(), area.width() - 24.);
                job.halign = Align::Center;
                let about = p.layout_job(job);
                p.galley(area.center() + vec2(0., 16.), about, muted());
            }
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                if self.loading {
                    "Indexing…"
                } else if self.results.partial {
                    "Reading files…"
                } else if self.unread() > 0 || self.pictures_left().is_some() {
                    "No matches so far"
                } else {
                    "No matches"
                },
                bold(16.),
                muted(),
            );
        }
        p.hline(0. ..=w, h - 38., Stroke::new(1_f32, line()));
        let status = if self.results.snapshot.scanning {
            "Updating"
        } else if self.results.partial {
            "results so far"
        } else if self.unread() > 0 {
            "results so far, files still to read"
        } else if self.results.cut_short() {
            "results, stopped before every file was read"
        } else if self.results.loose {
            "close matches"
        } else {
            "results"
        };
        let text = if self.selection.len() > 1 {
            self.picked_text()
        } else {
            let count = counted(self.results.total, status);
            match self.results.left_out && !self.waiting {
                true => format!("{count}  ·  {}", footer::LEFT_OUT),
                false => count,
            }
        };
        let font = || FontId::proportional(12.);
        let whole = p.layout_no_wrap(text.clone(), font(), muted()).size().x;
        clipped(&p, pos2(20., h - 19.), w - 40., &text, font(), muted());
        // The keys, those there is no room for left out.
        let keys = [(OPEN_KEY, "Open"), (REVEAL_KEY, REVEAL), ("Esc", "Dismiss")]
            .map(|(key, does)| p.layout_no_wrap(format!("{key}   {does}"), font(), muted()));
        let widths = [0, 1, 2].map(|i: usize| keys[i].size().x);
        let shown = fitting(&widths, 20., w - 40. - whole);
        let mut right = w - 20.;
        for galley in keys.into_iter().rev().take(shown) {
            let at = pos2(right - galley.size().x, h - 19. - galley.size().y / 2.);
            right = at.x - 20.;
            p.galley(at, galley, muted());
        }
    }
}
