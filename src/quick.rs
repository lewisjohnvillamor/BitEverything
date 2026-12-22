use super::*;
impl App {
    pub fn switch_mode(&mut self, ctx: &Context, quick: bool) {
        if !self.quick && quick {
            self.full_size = ctx.screen_rect().size();
        }
        self.quick = quick;
        self.disk = None;
        self.focus = true;
        self.scroll = Some(0.);
        self.unpick();
        let (min, size) = if quick {
            (vec2(500., 310.), vec2(660., 422.))
        } else {
            (vec2(780., 520.), self.full_size)
        };
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(min));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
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
        label(
            &p,
            pos2(20., h - 19.),
            if self.selection.len() > 1 {
                self.picked_text()
            } else {
                format!("{} {status}", number(self.results.total))
            },
            FontId::proportional(12.),
            muted(),
        );
        p.text(
            pos2(w - 20., h - 19.),
            Align2::RIGHT_CENTER,
            format!("{OPEN_KEY}   Open      {REVEAL_KEY}   {REVEAL}      Esc   Dismiss"),
            FontId::proportional(12.),
            muted(),
        );
    }
}
