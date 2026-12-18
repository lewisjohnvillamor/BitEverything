use super::*;
use time::OffsetDateTime;

impl App {
    pub(super) fn table(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let p = ui.painter().clone();
        let side = self.sidebar_width();
        let top = self.table_top();
        let left = side
            + if self.prefs.sidebar_expanded {
                24.
            } else {
                16.
            };
        let width = w - left - 24.;
        let modified = w - 255.;
        let location = left + (width - 225.) * 0.55;
        let cols = [
            (left, location, "Name", Sort::Name),
            (location, modified, "Location", Sort::Location),
            (modified, w - 105., "Modified", Sort::Modified),
            (w - 105., w - 24., "Size", Sort::Size),
        ];
        p.hline(left..=w - 24., top - 2., Stroke::new(1_f32, line()));
        for (x, end, name, sort) in cols {
            let resp = ui
                .interact(
                    rect(x, top - 33., end - x, 31.),
                    ui.make_persistent_id(name),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            let active = self.query.sort == sort
                || (sort == Sort::Modified
                    && self.query.sort == Sort::Best
                    && self.query.text.is_empty());
            let desc = self.query.descending || self.query.sort == Sort::Best;
            let c = if resp.hovered() {
                blue()
            } else if active {
                text_color()
            } else {
                muted()
            };
            let right = sort == Sort::Size;
            let title = p.text(
                pos2(if right { end - 8. } else { x + 8. }, top - 18.),
                if right {
                    Align2::RIGHT_CENTER
                } else {
                    Align2::LEFT_CENTER
                },
                name,
                bold(12.),
                c,
            );
            if active {
                symbol(
                    &p,
                    pos2(
                        if right {
                            title.left() - 10.
                        } else {
                            title.right() + 11.
                        },
                        top - 18.,
                    ),
                    13.,
                    c,
                    if desc { Icon::Down } else { Icon::Up },
                );
            }
            accessible(ui, &resp, &format!("Sort by {name}"), Some(active));
            if resp.clicked() {
                self.query.descending = if active {
                    !desc
                } else {
                    matches!(sort, Sort::Size | Sort::Modified)
                };
                self.query.sort = sort;
                self.query.limit = PAGE;
                self.waiting = true;
                self.worker.submit(self.query.clone());
                self.scroll = Some(0.);
            }
        }
        let area = rect(side + 5., top, w - side - 5., h - top - 42.);
        if self.results.hits.is_empty() {
            let (title, sub) = if self.loading || self.results.snapshot.scanning {
                (
                    "Indexing folders…",
                    "Results appear as folders are scanned.",
                )
            } else if self.config.roots.is_empty() {
                (
                    "Choose a location",
                    "Add a folder in Settings to start searching.",
                )
            } else if self.results.snapshot.count == 0 {
                (
                    "No files indexed",
                    "Check your locations and folder permissions in Settings.",
                )
            } else {
                ("No matches", "Try a shorter name or remove a filter.")
            };
            let center = area.center();
            p.circle_filled(center - vec2(0., 53.), 32., select());
            symbol(&p, center - vec2(0., 53.), 31., blue(), Icon::Search);
            p.text(center, Align2::CENTER_CENTER, title, bold(19.), ink());
            p.text(
                center + vec2(0., 30.),
                Align2::CENTER_CENTER,
                sub,
                FontId::proportional(14.),
                muted(),
            );
            if !self.loading && !self.results.snapshot.scanning {
                if let Some(word) = &self.results.suggestion {
                    if ui
                        .put(
                            Rect::from_center_size(center + vec2(0., 74.), vec2(270., 34.)),
                            Button::new(format!("Search for “{word}”")),
                        )
                        .clicked()
                    {
                        self.query.text = word.clone();
                        self.focus = true
                    }
                    return;
                }
                let settings = self.results.snapshot.count == 0;
                let place = Rect::from_center_size(center + vec2(0., 74.), vec2(135., 32.));
                let mut button = ui.new_child(
                    UiBuilder::new()
                        .max_rect(place)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let text = if settings {
                    "Open settings"
                } else {
                    "Clear filters"
                };
                if action_sized(&mut button, text, true, 135.).clicked() {
                    if settings {
                        self.settings(ui.ctx())
                    } else {
                        self.query = Query::default();
                        self.worker.submit(self.query.clone());
                        self.focus = true;
                        self.waiting = true;
                    }
                }
            }
            return;
        }
        let mut body = ui.new_child(UiBuilder::new().max_rect(area));
        body.spacing_mut().item_spacing.y = 0.;
        let mut scroll = ScrollArea::vertical()
            .id_salt("files")
            .auto_shrink([false; 2]);
        if let Some(offset) = self.scroll.take() {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
        let mut action = None;
        let mut next = false;
        let output = scroll.show_rows(&mut body, TABLE_ROW, self.results.hits.len(), |ui, rows| {
            next = rows.end + 30 >= self.results.hits.len()
                && self.results.hits.len() < self.results.total;
            for i in rows {
                let (raw, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), TABLE_ROW), Sense::hover());
                let r = rect(left - 8., raw.top() + 1., width + 16., TABLE_ROW - 2.);
                let resp = ui
                    .interact(
                        r,
                        ui.make_persistent_id(("row", i)),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if resp.drag_started() && !self.waiting {
                    self.drag = Some(self.results.path(i));
                }
                if resp.clicked() || resp.secondary_clicked() {
                    self.row_focus = true;
                    self.selected = i;
                }
                if resp.double_clicked()
                    || (resp.clicked() && !resp.clicked_by(PointerButton::Primary))
                {
                    action = Some(Action::Open);
                }
                let (dir, e) = self.results.row(i);
                let folder = dir.path();
                let (name, path) = (dir.name(e), folder.to_string_lossy());
                let short = self
                    .home
                    .as_ref()
                    .and_then(|home| folder.strip_prefix(home).ok())
                    .map(|suffix| {
                        if suffix.as_os_str().is_empty() {
                            "~".to_owned()
                        } else {
                            Path::new("~").join(suffix).display().to_string()
                        }
                    });
                let p = ui.painter();
                let y = r.center().y;
                let selected = self.selected == i;
                if selected || resp.contains_pointer() {
                    p.rect_filled(r, 8, if selected { select() } else { hover() });
                }
                file_icon(p, pos2(left + 21., y), e.kind(), dir.folded(e));
                clipped(
                    p,
                    pos2(left + 46., y),
                    location - left - 52.,
                    &name,
                    if selected {
                        bold(14.)
                    } else {
                        FontId::proportional(14.)
                    },
                    ink(),
                );
                clipped(
                    p,
                    pos2(location + 8., y),
                    modified - location - 16.,
                    short.as_deref().unwrap_or(&path),
                    FontId::proportional(13.),
                    muted(),
                );
                label(
                    p,
                    pos2(modified + 8., y),
                    platform::modified(e.modified(), now),
                    FontId::proportional(13.),
                    text_color(),
                );
                accessible(ui, &resp, &name, Some(selected));
                ui.ctx()
                    .accesskit_node_builder(resp.id, |n| n.set_description(path.to_string()));
                if resp.contains_pointer() {
                    if icon_button(
                        ui,
                        rect(w - 99., y - 15., 30., 30.),
                        Icon::Reveal,
                        "Show in folder",
                    )
                    .clicked()
                    {
                        self.selected = i;
                        action = Some(Action::Reveal)
                    }
                    if icon_button(
                        ui,
                        rect(w - 64., y - 15., 30., 30.),
                        Icon::Copy,
                        "Copy full path",
                    )
                    .clicked()
                    {
                        self.selected = i;
                        action = Some(Action::Copy)
                    }
                } else {
                    p.text(
                        pos2(w - 32., y),
                        Align2::RIGHT_CENTER,
                        // Folders have no size of their own; blank, as in File Explorer.
                        if e.kind() == Kind::Folder {
                            String::new()
                        } else {
                            platform::bytes(e.size())
                        },
                        FontId::proportional(13.),
                        text_color(),
                    );
                }
                resp.on_hover_text(format!("{}\n{}", name, path))
                    .context_menu(|ui| {
                        ui.set_min_width(164.);
                        for (name, a) in [
                            ("Open", Action::Open),
                            ("Preview", Action::Preview),
                            ("Show in folder", Action::Reveal),
                            ("Copy full path", Action::Copy),
                        ] {
                            if ui.button(name).clicked() {
                                self.selected = i;
                                action = Some(a);
                                ui.close();
                            }
                        }
                    });
            }
        });
        self.offset = output.state.offset.y;
        if let Some(a) = action {
            self.action(ui.ctx(), a)
        }
        if next && !self.waiting && self.query.limit <= self.results.hits.len() {
            self.query.limit = self.query.limit.saturating_mul(2);
            self.worker.submit(self.query.clone());
        }
    }
}
