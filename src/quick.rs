use super::*;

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
            edit.request_focus();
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
        let area = rect(8., 75., w - 16., h - 120.);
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
                symbol(
                    p,
                    r.left_center() + vec2(24., 0.),
                    20.,
                    blue(),
                    if e.kind() == Kind::Folder {
                        Icon::Folder
                    } else {
                        Icon::Doc
                    },
                );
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
                    &d.path().to_string_lossy(),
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
            note(ui, rect(57., 78., w - 77., 20.), problem);
        } else if self.results.hits.is_empty() {
            if let Some(word) = &self.results.suggestion {
                if ui
                    .put(
                        Rect::from_center_size(area.center(), vec2(260., 34.)),
                        Button::new(format!("Search for “{word}”")),
                    )
                    .clicked()
                {
                    self.query.text = word.clone();
                    self.focus = true
                }
            } else {
                let waits = self.loading
                    || self.results.partial
                    || self.unread() > 0
                    || self.pictures_left().is_some();
                if let Some(places) = self.only_searched().filter(|_| !waits) {
                    let font = FontId::proportional(13.);
                    let below = area.center() + vec2(0., 24.);
                    p.text(below, Align2::CENTER_CENTER, places, font, muted());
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
            counted(self.results.total, status)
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
