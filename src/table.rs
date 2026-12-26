use super::*;
use time::OffsetDateTime;

/// What an empty page says once the search is done. `unread` files that came
/// or changed since are still to be read, `cut` tells that not every file was,
/// and `left` how many pictures are not yet. `places` are those searched where
/// that is not a whole drive, and `filter` tells that one is set.
fn nothing_found(
    unread: usize,
    cut: bool,
    left: Option<String>,
    places: Option<String>,
    filter: bool,
) -> (&'static str, String) {
    let why = match left {
        _ if unread > 0 => "New and changed files are still to be read.".into(),
        _ if cut => "Not every file was read. Choose a location or add a filter.".into(),
        Some(left) => left,
        None => {
            let or = match (filter, &places) {
                (true, _) => " or remove a filter",
                (false, Some(_)) => " or add a drive",
                (false, None) => "",
            };
            let places = places.map_or_else(String::new, |p| p + " ");
            return ("No matches", format!("{places}Try a shorter name{or}."));
        }
    };
    ("No matches so far", why)
}

/// What an empty page has a button for.
enum Way {
    Tips,
    Settings,
    Clear,
    Everywhere,
    Drive,
}

/// Which places are searched, by their names.
fn only_searched(places: &[&str]) -> String {
    match places {
        [one] => format!("Only {one} is searched."),
        [some @ .., last] if some.len() < 3 => {
            format!("Only {} and {last} are searched.", some.join(", "))
        }
        all => format!("Only {} folders are searched.", all.len()),
    }
}

#[test]
fn an_empty_page_tells_whether_more_is_to_be_read() {
    assert_eq!(nothing_found(0, false, None, None, false).0, "No matches");
    let so_far = [
        (1, false, None),
        (0, true, None),
        (0, false, Some("9 left".to_owned())),
    ];
    for (unread, cut, left) in so_far {
        assert_eq!(
            nothing_found(unread, cut, left, None, false).0,
            "No matches so far"
        );
    }
    assert!(
        nothing_found(2, true, Some("9 left".into()), None, false)
            .1
            .starts_with("New")
    );
}

#[test]
fn an_empty_page_tells_where_was_searched() {
    let page = |places: &[&str], filter| {
        let places = (!places.is_empty()).then(|| only_searched(places));
        nothing_found(0, false, None, places, filter).1
    };
    assert_eq!(page(&[], false), "Try a shorter name.");
    assert_eq!(page(&[], true), "Try a shorter name or remove a filter.");
    assert_eq!(
        page(&["Home"], false),
        "Only Home is searched. Try a shorter name or add a drive."
    );
    assert_eq!(
        page(&["Home", "Work"], true),
        "Only Home and Work are searched. Try a shorter name or remove a filter."
    );
    assert!(page(&["a", "b", "c"], false).starts_with("Only a, b and c are"));
    assert!(page(&["a"; 5], false).starts_with("Only 5 folders are"));
}

impl App {
    /// Which places are searched, unless a whole drive is among them.
    pub(super) fn only_searched(&self) -> Option<String> {
        if let Some(name) = self.scope_name() {
            return Some(only_searched(&[&name]));
        }
        let roots = &self.config.roots;
        if roots.is_empty() || roots.iter().any(|r| r.parent().is_none()) {
            return None;
        }
        // They come first there.
        let places = self.locations.iter().take(roots.len());
        let names: Vec<_> = places.map(|l| &*l.0).collect();
        Some(only_searched(&names))
    }

    /// Where the words were found in a row that does not have them in its
    /// name.
    pub(super) fn found_in(&self, i: usize) -> Option<&'static str> {
        let picture = self.results.row(i).1.kind() == Kind::Image;
        let place = if picture { "in picture" } else { "in file" };
        self.results.is_inside(i).then_some(place)
    }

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
            }
        }
        let area = rect(
            side + 5.,
            top,
            w - side - 5.,
            h - top - 42. - self.bar_height(),
        );
        if self.results.hits.is_empty() {
            let problem = self.results.problem.is_some();
            let left = self.pictures_left().map(|s| s.to_string());
            let scoped = self.query.scope.is_some();
            let filter = self.query.kind.is_some() || scoped;
            let nowhere = problem || self.config.roots.is_empty();
            let gone = self.scope_gone().filter(|_| !nowhere);
            let (title, sub): (_, String) = if problem {
                (
                    "Check your search",
                    "The line under the search box says what to change.".into(),
                )
            } else if let Some(gone) = gone {
                gone.says(&self.scope_name().unwrap_or_default())
            } else if self.loading || self.results.snapshot.scanning {
                (
                    "Indexing folders…",
                    "Results appear as folders are scanned.".into(),
                )
            } else if self.results.partial {
                (
                    "No name matches",
                    "Files are still being read. Matches appear as they are found.".into(),
                )
            } else if self.config.roots.is_empty() {
                (
                    "Choose a location",
                    "Add a folder in Settings to start searching.".into(),
                )
            } else if self.results.snapshot.count == 0 {
                (
                    "No files indexed",
                    "Check your locations and folder permissions in Settings.".into(),
                )
            } else if let Some(name) = self.scope_name()
                && self.query.text.trim().is_empty()
                && self.query.kind.is_none()
            {
                (
                    "Nothing in this folder",
                    format!("The index has no files or folders in {name}."),
                )
            } else {
                let places = self.only_searched();
                nothing_found(
                    self.unread(),
                    self.results.cut_short(),
                    left,
                    places,
                    filter,
                )
            };
            let center = area.center();
            p.circle_filled(center - vec2(0., 53.), 32., select());
            symbol(&p, center - vec2(0., 53.), 31., blue(), Icon::Search);
            p.text(center, Align2::CENTER_CENTER, title, bold(19.), ink());
            let font = FontId::proportional(14.);
            let mut about = text::LayoutJob::simple(sub, font, muted(), area.width() - 48.);
            about.halign = Align::Center;
            let about = p.layout_job(about);
            let mut y = center.y + 21. + about.size().y;
            p.galley(center + vec2(0., 21.), about, muted());
            let busy = self.loading || self.results.snapshot.scanning || self.results.partial;
            if busy && !problem && gone.is_none() {
                return;
            }
            y += 34.;
            let ways = if problem {
                [Some(Way::Tips), None]
            } else if let Some(gone) = gone {
                let settings = gone.settings().then_some(Way::Settings);
                [Some(Way::Everywhere), settings]
            } else if self.results.snapshot.count == 0 {
                [Some(Way::Settings), None]
            } else {
                let drive = title == "No matches" && !scoped && self.only_searched().is_some();
                let clear = match self.query.kind {
                    None if scoped => Some(Way::Everywhere),
                    kind => kind.map(|_| Way::Clear),
                };
                [clear, drive.then_some(Way::Drive)]
            };
            let ways: Vec<_> = ways.into_iter().flatten().collect();
            // As wide as the longest of their words needs.
            let each = if matches!(ways.first(), Some(Way::Everywhere)) {
                160.
            } else {
                135.
            };
            let wide = ways.len() as f32 * (each + 8.) - 8.;
            for (i, way) in ways.into_iter().enumerate() {
                let x = center.x - wide / 2. + i as f32 * (each + 8.);
                let mut button = ui.new_child(
                    UiBuilder::new()
                        .max_rect(rect(x, y - 16., each, 32.))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let text = match way {
                    Way::Tips => "Search tips",
                    Way::Settings => "Open settings",
                    Way::Clear => "Clear filters",
                    Way::Everywhere => "Search everywhere",
                    Way::Drive => "Add a drive",
                };
                if !action_sized(&mut button, text, i == 0, each).clicked() {
                    continue;
                }
                match way {
                    Way::Tips => self.dialog = Some(Dialog::Help),
                    Way::Settings => self.settings(ui.ctx()),
                    Way::Clear => {
                        (self.query.kind, self.query.scope) = (None, None);
                        self.focus = true;
                    }
                    Way::Everywhere => {
                        self.query.scope = None;
                        self.focus = true;
                    }
                    Way::Drive => self.settings_at_locations(ui.ctx()),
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
        // A row's own buttons are for that row, whatever is picked.
        let mut button = None;
        let sizes = self.results.snapshot.sizes.latest();
        let mut next = false;
        let output = scroll.show_rows(&mut body, TABLE_ROW, self.results.hits.len(), |ui, rows| {
            next = rows.end + 30 >= self.results.hits.len()
                && self.results.hits.len() < self.results.total;
            for i in rows {
                let (raw, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), TABLE_ROW), Sense::hover());
                let r = rect(left - 8., raw.top() + 1., width + 16., TABLE_ROW - 2.);
                let item = self.results.path(i);
                let id = ui.make_persistent_id(("row", &item));
                let resp = ui
                    .interact(r, id, Sense::click_and_drag())
                    .on_hover_cursor(CursorIcon::PointingHand);
                if self.row_input(ui, i, &item, &resp) {
                    action = Some(Action::Open);
                }
                let selected = self.picked_row(i, &item);
                if selected || resp.contains_pointer() {
                    ui.painter()
                        .rect_filled(r, 8, if selected { select() } else { hover() });
                }
                let y = r.center().y;
                let place = rect(left + 38., y - 13., location - left - 44., 26.);
                let renaming = self.rename_box(ui, &item, place);
                let (dir, e) = self.results.row(i);
                let folder = dir.path();
                let (name, path) = (dir.name(e), folder.to_string_lossy());
                let short = actions::homely(&folder, self.home.as_deref());
                let mark = self.found_in(i);
                // Little is left of the name otherwise.
                let narrow = location - left < 300.;
                let picture = e.kind() == Kind::Image;
                // The mark tells about itself.
                let mut on_mark = false;
                let p = ui.painter();
                file_icon(p, pos2(left + 21., y), e.kind(), dir.folded(e));
                if !renaming {
                    let taken = mark.map_or(0., |m| {
                        let end = pos2(location - 8., y);
                        if !narrow {
                            return tag(p, end, m) + 8.;
                        }
                        let shown = found_mark(ui, end, m, picture);
                        on_mark = shown.contains_pointer();
                        shown.rect.width() + 6.
                    });
                    clipped(
                        p,
                        pos2(left + 46., y),
                        location - left - 52. - taken,
                        &name,
                        if selected {
                            bold(14.)
                        } else {
                            FontId::proportional(14.)
                        },
                        ink(),
                    );
                }
                clipped(
                    p,
                    pos2(location + 8., y),
                    modified - location - 16.,
                    &short,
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
                ui.ctx().accesskit_node_builder(resp.id, |n| {
                    n.set_description(match mark {
                        Some(mark) => format!("Found {mark}. {path}"),
                        None => path.to_string(),
                    })
                });
                if resp.contains_pointer() {
                    if icon_button(ui, rect(w - 99., y - 15., 30., 30.), Icon::Reveal, REVEAL)
                        .clicked()
                    {
                        button = Some((Action::Reveal, item.clone()));
                    }
                    if icon_button(
                        ui,
                        rect(w - 64., y - 15., 30., 30.),
                        Icon::Copy,
                        "Copy full path",
                    )
                    .clicked()
                    {
                        button = Some((Action::Copy, item.clone()));
                    }
                } else {
                    p.text(
                        pos2(w - 32., y),
                        Align2::RIGHT_CENTER,
                        // A folder takes what all beneath it does. Blank until
                        // that is added up, and where it is not indexed.
                        if e.kind() == Kind::Folder {
                            sizes
                                .as_ref()
                                .and_then(|s| s.folder(&item))
                                .map_or(String::new(), platform::bytes)
                        } else {
                            platform::bytes(e.size())
                        },
                        FontId::proportional(13.),
                        text_color(),
                    );
                }
                // Over a dialog the tip would hide what is being asked.
                let resp = if self.dialog.is_none() && !on_mark {
                    resp.on_hover_text(match mark {
                        Some(mark) => format!("{name}\n{path}\nFound {mark}"),
                        None => format!("{name}\n{path}"),
                    })
                } else {
                    resp
                };
                resp.context_menu(|ui| {
                    if let Some(chosen) = self.menu(ui) {
                        action = Some(chosen);
                    }
                });
            }
        });
        self.offset = output.state.offset.y;
        if let Some(a) = action {
            self.action(ui.ctx(), a)
        }
        if let Some((a, path)) = button
            && !self.waiting
        {
            self.searched();
            self.act(ui.ctx(), a, vec![path]);
        }
        if next {
            self.more();
        }
    }
}
