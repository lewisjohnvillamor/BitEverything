use super::*;
use crate::saved::Keep;

const RAIL: f32 = 56.;
const FULL: f32 = 206.;
const STEP: f32 = 36.;
/// Rows go this close where there is no room for all of them.
const TIGHT: f32 = 30.;

/// From one row to the next, so that `rows` of them and `rest` go in `room`
/// where they can.
fn step(room: f32, rows: usize, rest: f32) -> f32 {
    ((room - rest) / rows as f32).floor().clamp(TIGHT, STEP)
}

/// The rows of the sidebar, which scroll where they do not fit.
fn list(ui: &mut Ui, area: Rect, rows: impl FnOnce(&mut Ui)) {
    let mut nav = ui.new_child(UiBuilder::new().max_rect(area));
    // Seen before the pointer is there, as a sign that there is more.
    let bar = &mut nav.spacing_mut().scroll;
    bar.dormant_handle_opacity = bar.active_handle_opacity;
    // The rows are drawn where they belong and not laid out, so the list
    // would take itself to have no width and no use for the wheel.
    ScrollArea::vertical()
        .id_salt("nav")
        .auto_shrink([false; 2])
        .show(&mut nav, rows);
}

fn snapped(x: f32) -> bool {
    x >= (RAIL + FULL) / 2.
}

impl App {
    pub(super) fn sidebar_width(&self) -> f32 {
        if self.prefs.sidebar_expanded {
            FULL
        } else {
            RAIL
        }
    }

    pub(super) fn set_sidebar(&mut self, expanded: bool) {
        if self.prefs.sidebar_expanded == expanded {
            return;
        }
        self.prefs.sidebar_expanded = expanded;
        if let Err(e) = self.prefs.save() {
            self.warn(format!("Could not save sidebar layout. {e}"))
        }
        self.focus = true;
    }

    pub(super) fn sidebar(&mut self, ui: &mut Ui, h: f32) {
        let p = ui.painter().clone();
        let expanded = self.prefs.sidebar_expanded;
        let width = self.sidebar_width();
        p.rect_filled(rect(0., 0., width, h), 0, rgb(0xf6f8fb));
        let edge = ui
            .interact(
                rect(width - 4., 0., 9., h),
                Id::new("sidebar-edge"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        let mut next = expanded;
        if edge.double_clicked() {
            next = !expanded
        }
        if edge.dragged() || edge.drag_stopped() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
                let target = snapped(pos.x);
                if edge.drag_stopped() {
                    next = target
                } else {
                    let x = if target { FULL } else { RAIL };
                    ui.ctx()
                        .layer_painter(LayerId::new(Order::Foreground, Id::new("snap-guide")))
                        .vline(x, 0. ..=h, Stroke::new(2_f32, blue()));
                }
            }
        }
        p.vline(
            width,
            0. ..=h,
            Stroke::new(1_f32, if edge.hovered() { blue() } else { line() }),
        );
        if expanded {
            p.image(
                self.brand.id(),
                rect(14., 24., 28., 28.),
                rect(0., 0., 1., 1.),
                Color32::WHITE,
            );
            label(&p, pos2(49., 38.), "BitEverything", bold(15.), ink());
        }
        let hint = if expanded {
            "Collapse sidebar"
        } else {
            "Expand sidebar"
        };
        if icon_button(
            ui,
            rect(if expanded { FULL - 42. } else { 12. }, 22., 32., 32.),
            Icon::Panel,
            &format!("{hint}  ·  {MOD} B"),
        )
        .clicked()
        {
            next = !expanded
        }
        let first = if expanded { 29. } else { 0. };
        let area = rect(0., 68., width, h - 129.);
        let rest = if expanded { 29. + 44. + 21. } else { 17. + 21. };
        let rows = LIBRARY.len() + self.locations.len() + 3 + self.prefs.saved.len();
        let step = step(area.height(), rows, rest);
        let row = |ui: &mut Ui, y, name: &str, icon, active| {
            nav_button(ui, y, step - 2., name, icon, active, expanded)
        };
        list(ui, area, |ui| {
            let top = ui.max_rect().top();
            let p = ui.painter().clone();
            if expanded {
                label(&p, pos2(24., top + 10.), "Library", bold(12.), muted());
            }
            let mut y = top + first;
            for (name, icon, kind) in LIBRARY {
                let active = self.disk.is_none()
                    && self.query.kind == kind
                    && (kind.is_some() || self.query.scope.is_none());
                if row(ui, y, name, icon, active).clicked() {
                    self.disk = None;
                    self.query.kind = kind;
                    if kind.is_none() {
                        self.query.scope = None
                    }
                    self.focus = true;
                }
                y += step;
            }
            if expanded {
                y += 15.;
                label(&p, pos2(24., y + 10.), "Locations", bold(12.), muted());
                if icon_button(
                    ui,
                    rect(width - 42., y - 3., 26., 26.),
                    Icon::Plus,
                    "Manage search locations",
                )
                .clicked()
                {
                    self.settings(ui.ctx())
                }
                y += 29.;
            } else {
                p.hline(13. ..=width - 13., y + 8., Stroke::new(1_f32, line()));
                y += 17.;
            }
            for (name, icon, path) in &self.locations {
                let active = self.disk.is_none() && self.query.scope.as_ref() == Some(path);
                if row(ui, y, name, *icon, active)
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    self.disk = None;
                    self.query.scope = if active { None } else { Some(path.clone()) };
                    self.focus = true;
                }
                y += step;
            }
            p.hline(13. ..=width - 13., y + 8., Stroke::new(1_f32, line()));
            y += 17.;
            let open = self.disk.is_some();
            if row(ui, y, "Disk usage", Icon::Usage, open)
                .on_hover_text(format!("See what takes the space  ·  {MOD} U"))
                .clicked()
            {
                let at = self.query.scope.clone();
                self.show_usage(ui.ctx(), at);
            }
            y += step;
            if row(ui, y, "Quick search", Icon::Search, false)
                .on_hover_text(format!("{MOD} J"))
                .clicked()
            {
                self.switch_mode(ui.ctx(), true)
            }
            y += step;
            let keeps = self.keeps();
            let saved = matches!(keeps, Keep::Remove(_));
            if row(
                ui,
                y,
                match keeps {
                    Keep::Remove(_) => "Unsave search",
                    Keep::Order(_) => "Save this order",
                    Keep::Save => "Save search",
                },
                Icon::Bookmark,
                saved,
            )
            .on_hover_text(format!("{MOD} D"))
            .clicked()
            {
                self.bookmark()
            }
            y += step;
            let on = match keeps {
                Keep::Remove(i) | Keep::Order(i) => Some(i),
                Keep::Save => None,
            };
            let mut chosen = None;
            for (i, saved) in self.prefs.saved.iter().enumerate() {
                let active = self.disk.is_none() && on == Some(i);
                let (place, whole) = (self.saved_place(saved, &self.prefs.saved), saved.whole());
                let button = Nav {
                    name: saved.name(),
                    more: &place,
                    whole: &whole,
                    icon: saved.icon(),
                    active,
                };
                if button.show(ui, y, step - 2., expanded).clicked() {
                    chosen = Some(saved.query());
                }
                y += step;
            }
            if let Some(query) = chosen {
                self.disk = None;
                self.query = query;
                self.focus = true;
            }
            ui.set_min_height(y - top + 4.);
        });
        p.hline(13. ..=width - 13., h - 53., Stroke::new(1_f32, line()));
        let settings = nav_button(
            ui,
            h - 44.,
            34.,
            "Settings",
            Icon::Settings,
            false,
            expanded,
        );
        if settings.clicked() {
            self.settings(ui.ctx())
        }
        if next != expanded {
            self.set_sidebar(next);
            ui.ctx().request_discard("sidebar resized");
        }
    }
}

pub(super) fn nav_button(
    ui: &mut Ui,
    y: f32,
    height: f32,
    name: &str,
    icon: Icon,
    active: bool,
    expanded: bool,
) -> Response {
    let button = Nav {
        name,
        more: "",
        whole: "",
        icon,
        active,
    };
    button.show(ui, y, height, expanded)
}

/// A row of the sidebar.
struct Nav<'a> {
    name: &'a str,
    // Smaller, after the name.
    more: &'a str,
    // All there is to tell, when pointed at. The name where empty.
    whole: &'a str,
    icon: Icon,
    active: bool,
}

impl Nav<'_> {
    fn show(self, ui: &mut Ui, y: f32, height: f32, expanded: bool) -> Response {
        let Self {
            name,
            more,
            whole,
            icon,
            active,
        } = self;
        let r = if expanded {
            rect(12., y, FULL - 24., height)
        } else {
            rect(10., y, 36., height)
        };
        let resp = ui
            .interact(r, ui.auto_id_with("nav"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        ui.skip_ahead_auto_ids(1);
        if resp.gained_focus() {
            // At once: one Tab after another would stop a movement half way.
            resp.scroll_to_me_animation(None, style::ScrollAnimation::none());
        }
        let p = ui.painter();
        if active || resp.hovered() {
            p.rect_filled(r, 8, if active { rgb(0xdfeeff) } else { rgb(0xecf0f5) });
        }
        symbol(
            p,
            pos2(if expanded { 34. } else { RAIL / 2. }, r.center().y),
            19.,
            if active { blue() } else { rgb(0x617087) },
            icon,
        );
        accessible(ui, &resp, name, Some(active));
        if !whole.is_empty() {
            let about = whole.replace('\n', ", ");
            ui.ctx()
                .accesskit_node_builder(resp.id, |n| n.set_description(about));
        }
        if !expanded {
            return resp.on_hover_text(if whole.is_empty() { name } else { whole });
        }
        let font = if active {
            bold(14.)
        } else {
            FontId::proportional(14.)
        };
        let color = if active { blue() } else { text_color() };
        let room = FULL - 78.;
        let mut wide = room;
        if !more.is_empty() {
            // Each gets what the other leaves, and half at the least.
            const GAP: f32 = 7.;
            let small = FontId::proportional(12.);
            let size = |text: &str, font| p.layout_no_wrap(text.into(), font, color).size().x;
            let least = size(more, small.clone()).min((room - GAP) / 2.);
            wide = size(name, font.clone()).min(room - GAP - least) + 1.;
            let at = pos2(54. + wide + GAP, r.center().y + 0.5);
            let faint = if active { blue() } else { muted() };
            clipped(p, at, room - wide - GAP, more, small, faint);
        }
        clipped(p, pos2(54., r.center().y), wide, name, font, color);
        if whole.is_empty() {
            resp
        } else {
            resp.on_hover_text(whole)
        }
    }
}

#[test]
fn sidebar_defaults_and_snap() {
    let mut prefs: preferences::Preferences =
        serde_json::from_str(r#"{"saved":["invoice"],"theme":"Dark"}"#).unwrap();
    assert!(!prefs.sidebar_expanded);
    assert!(!snapped(RAIL + 15.));
    assert!(snapped(FULL - 15.));
    prefs.sidebar_expanded = true;
    let restored: preferences::Preferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert!(restored.sidebar_expanded);
    assert_eq!(restored.saved, [saved::Saved::from("invoice".to_owned())]);
    assert_eq!(restored.theme, "Dark");
}

#[test]
fn every_row_is_reached_in_the_smallest_window() {
    // As they are where there is room, closer where there is less, and never
    // so close that they are hard to hit.
    assert_eq!(step(600., 14, 38.), STEP);
    assert_eq!(step(517., 15, 38.), 31.);
    assert_eq!(step(391., 15, 38.), TIGHT);

    // The room in a window as low as it can be, and more rows than go in it.
    let area = rect(0., 68., RAIL, place::SMALLEST.y - 129.);
    let last = std::cell::Cell::new(Rect::NOTHING);
    let focused = std::cell::Cell::new(false);
    let ctx = Context::default();
    let frame = |events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, place::SMALLEST)),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                list(ui, area, |ui| {
                    let top = ui.max_rect().top();
                    for i in 0..20 {
                        let y = top + i as f32 * TIGHT;
                        let r = nav_button(ui, y, TIGHT - 2., "Row", Icon::Doc, false, false);
                        last.set(r.rect);
                        focused.set(r.has_focus());
                    }
                    ui.set_min_height(20. * TIGHT + 4.);
                });
            });
        });
        last.get()
    };
    let at = area.center();
    assert!(frame(vec![Event::PointerMoved(at)]).top() > area.bottom());
    frame(vec![Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0., -1000.),
        modifiers: Modifiers::NONE,
    }]);
    for _ in 0..60 {
        frame(vec![]);
    }
    assert!(area.contains_rect(last.get()), "{:?}", last.get());
    // And with Tab, from the first row to the last.
    let tab = |pressed| Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut tabs = 0;
    while !focused.get() {
        frame(vec![tab(true)]);
        frame(vec![tab(false)]);
        tabs += 1;
        assert!(tabs < 30, "never on the last row");
    }
    frame(vec![]);
    assert!(area.contains_rect(last.get()), "{:?}", last.get());
}
