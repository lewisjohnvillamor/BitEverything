use super::*;

const RAIL: f32 = 56.;
const FULL: f32 = 206.;
const STEP: f32 = 36.;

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
            self.notify(format!("Could not save sidebar layout. {e}"))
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
        let row = |ui: &mut Ui, y, name: &str, icon, active| {
            nav_button(ui, y, name, icon, active, expanded)
        };
        let mut nav = ui.new_child(UiBuilder::new().max_rect(rect(0., 68., width, h - 129.)));
        ScrollArea::vertical().id_salt("nav").show(&mut nav, |ui| {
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
                y += STEP;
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
                y += STEP;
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
            y += STEP;
            if row(ui, y, "Quick search", Icon::Search, false)
                .on_hover_text(format!("{MOD} J"))
                .clicked()
            {
                self.switch_mode(ui.ctx(), true)
            }
            y += STEP;
            let saved = self.prefs.saved.contains(&self.query.text);
            if row(
                ui,
                y,
                if saved {
                    "Unsave search"
                } else {
                    "Save search"
                },
                Icon::Bookmark,
                saved,
            )
            .on_hover_text(format!("{MOD} D"))
            .clicked()
            {
                self.bookmark()
            }
            y += STEP;
            for name in &self.prefs.saved {
                if row(ui, y, name, Icon::Search, *name == self.query.text).clicked() {
                    self.disk = None;
                    self.query = Query {
                        text: name.clone(),
                        ..Default::default()
                    };
                    self.focus = true;
                }
                y += STEP;
            }
            ui.set_min_height(y - top + 4.);
        });
        p.hline(13. ..=width - 13., h - 53., Stroke::new(1_f32, line()));
        if row(ui, h - 44., "Settings", Icon::Settings, false).clicked() {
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
    name: &str,
    icon: Icon,
    active: bool,
    expanded: bool,
) -> Response {
    let r = if expanded {
        rect(12., y, FULL - 24., 34.)
    } else {
        rect(10., y, 36., 34.)
    };
    let resp = ui
        .interact(r, ui.auto_id_with("nav"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    ui.skip_ahead_auto_ids(1);
    let p = ui.painter();
    if active || resp.hovered() {
        p.rect_filled(r, 8, if active { rgb(0xdfeeff) } else { rgb(0xecf0f5) });
    }
    symbol(
        p,
        pos2(if expanded { 34. } else { RAIL / 2. }, y + 17.),
        19.,
        if active { blue() } else { rgb(0x617087) },
        icon,
    );
    accessible(ui, &resp, name, Some(active));
    if expanded {
        clipped(
            p,
            pos2(54., y + 17.),
            FULL - 78.,
            name,
            if active {
                bold(14.)
            } else {
                FontId::proportional(14.)
            },
            if active { blue() } else { text_color() },
        );
        resp
    } else {
        resp.on_hover_text(name)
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
    assert_eq!(restored.saved, ["invoice"]);
    assert_eq!(restored.theme, "Dark");
}
