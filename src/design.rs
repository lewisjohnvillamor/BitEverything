use biteverything::index::Kind;
use eframe::egui::*;

thread_local! {static DARK:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
pub fn palette(dark: bool) {
    DARK.set(dark)
}
pub fn blue() -> Color32 {
    rgb(0x076bef)
}
pub fn ink() -> Color32 {
    rgb(0x1c2431)
}
pub fn text_color() -> Color32 {
    rgb(0x364052)
}
pub fn muted() -> Color32 {
    rgb(0x687385)
}
pub fn line() -> Color32 {
    rgb(0xe4e8ef)
}
pub fn hover() -> Color32 {
    rgb(0xf2f5fa)
}
pub fn select() -> Color32 {
    rgb(0xe4efff)
}
pub fn surface() -> Color32 {
    rgb(0xffffff)
}
pub fn rgb(c: u32) -> Color32 {
    let c = if DARK.get() {
        match c {
            0xffffff => 0x1b1c20,
            0x076bef => 0x70b4ff,
            0x1c2431 => 0xf5f6fa,
            0x364052 => 0xd6dae2,
            0x687385 | 0x617087 | 0x7b889d => 0xadb5c4,
            0xe4e8ef => 0x36383f,
            0xf2f5fa | 0xecf0f5 => 0x2b2d34,
            0xe4efff | 0xdfeeff | 0xe1eeff | 0xb5d7ff => 0x203f65,
            0xf6f8fb => 0x15161a,
            0xcfd6e0 => 0x464951,
            0xbf3737 => 0xff8585,
            _ => c,
        }
    } else {
        c
    };
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Semibold".into()))
}

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            "Inter",
            include_bytes!("../assets/Inter-420.ttf").as_slice(),
        ),
        (
            "Semibold",
            include_bytes!("../assets/Inter-620.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    let normal = fonts.families.get_mut(&FontFamily::Proportional).unwrap();
    normal.insert(0, "Inter".into());
    let mut strong = normal.clone();
    strong.insert(0, "Semibold".into());
    fonts.families.insert(bold(12.).family, strong);
    ctx.set_fonts(fonts);
    for theme in [Theme::Light, Theme::Dark] {
        palette(theme == Theme::Dark);
        ctx.style_mut_of(theme, |style| {
            // Avoid waking a full OpenGL frame just to animate the caret.
            style.visuals.text_cursor.blink = false;
            style.visuals.panel_fill = surface();
            style.visuals.window_fill = surface();
            style.visuals.window_stroke = Stroke::new(1_f32, line());
            style.visuals.selection.bg_fill = rgb(0xb5d7ff);
            style.visuals.selection.stroke = Stroke::new(1_f32, blue());
            style.visuals.override_text_color = Some(text_color());
            style.visuals.widgets.inactive.weak_bg_fill = hover();
            style.visuals.widgets.inactive.bg_fill = hover();
            style.visuals.widgets.hovered.weak_bg_fill = select();
            style.visuals.window_corner_radius = 14.into();
            style.spacing.button_padding = vec2(12., 7.);
            style.spacing.item_spacing = vec2(8., 6.);
            style
                .text_styles
                .insert(TextStyle::Body, FontId::proportional(14.));
            style
                .text_styles
                .insert(TextStyle::Button, FontId::proportional(14.));
        });
    }
}

pub fn label(p: &Painter, at: Pos2, text: impl ToString, font: FontId, color: Color32) {
    p.text(at, Align2::LEFT_CENTER, text, font, color);
}
pub fn clipped(p: &Painter, at: Pos2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = epaint::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = width.max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    p.galley(pos2(at.x, at.y - galley.size().y / 2.), galley, color);
}

#[derive(Copy, Clone)]
pub enum Icon {
    Panel,
    Bookmark,
    All,
    Folder,
    Doc,
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Home,
    Desktop,
    Download,
    Drive,
    Settings,
    Search,
    Plus,
    Refresh,
    Help,
    Close,
    Up,
    Down,
    Sort,
    Copy,
    Reveal,
}

pub fn symbol(p: &Painter, center: Pos2, size: f32, c: Color32, icon: Icon) {
    let at = |x: f32, y: f32| center + vec2(x - 12., y - 12.) * (size / 24.);
    let s = Stroke::new((size / 12.).max(1.45), c);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), s));
    };
    let boxy = |x, y, w: f32, h: f32, r| {
        p.rect_stroke(
            Rect::from_min_max(at(x, y), at(x + w, y + h)),
            r,
            s,
            StrokeKind::Middle,
        );
    };
    let circle = |x, y, r| {
        p.circle_stroke(at(x, y), r * size / 24., s);
    };
    use Icon::*;
    match icon {
        Panel => {
            boxy(2., 4., 20., 16., 3.);
            line(&[(9., 4.), (9., 20.)]);
        }
        Bookmark => line(&[
            (5., 21.),
            (5., 4.),
            (6., 3.),
            (18., 3.),
            (19., 4.),
            (19., 21.),
            (12., 16.),
            (5., 21.),
        ]),
        All => {
            for x in [3., 14.] {
                for y in [3., 14.] {
                    boxy(x, y, 7., 7., 1.5)
                }
            }
        }
        Folder => {
            line(&[
                (2., 9.),
                (2., 5.),
                (3., 4.),
                (9., 4.),
                (12., 7.),
                (20., 7.),
                (22., 9.),
            ]);
            boxy(2., 9., 20., 11., 2.)
        }
        Doc => {
            line(&[
                (5., 21.),
                (5., 3.),
                (14., 3.),
                (19., 8.),
                (19., 21.),
                (5., 21.),
            ]);
            line(&[(13., 3.), (13., 9.), (19., 9.)]);
            line(&[(8., 13.), (16., 13.)]);
            line(&[(8., 17.), (14., 17.)])
        }
        Image => {
            boxy(3., 3., 18., 18., 3.);
            circle(9., 9., 2.);
            line(&[(4., 19.), (10., 14.), (12., 16.), (17., 11.), (21., 15.)])
        }
        Video => {
            boxy(2., 5., 14., 14., 2.);
            line(&[(16., 10.), (22., 6.), (22., 18.), (16., 14.)])
        }
        Audio => {
            circle(6., 18., 3.);
            circle(17., 16., 3.);
            line(&[(9., 18.), (9., 5.), (20., 3.), (20., 16.)]);
            line(&[(9., 9.), (20., 7.)])
        }
        Archive => {
            boxy(2., 4., 20., 5., 1.);
            boxy(4., 9., 16., 11., 1.);
            line(&[(9., 13.), (15., 13.)]);
        }
        Code => {
            line(&[(7., 6.), (1., 12.), (7., 18.)]);
            line(&[(17., 6.), (23., 12.), (17., 18.)]);
            line(&[(14., 3.), (10., 21.)]);
        }
        Home => {
            line(&[(2., 11.), (12., 2.), (22., 11.)]);
            line(&[
                (5., 9.),
                (5., 21.),
                (10., 21.),
                (10., 14.),
                (14., 14.),
                (14., 21.),
                (19., 21.),
                (19., 9.),
            ]);
        }
        Desktop => {
            boxy(2., 4., 20., 13., 2.);
            line(&[(12., 17.), (12., 21.)]);
            line(&[(7., 21.), (17., 21.)])
        }
        Drive => {
            boxy(2., 5., 20., 14., 2.);
            line(&[(2., 13.), (22., 13.)]);
            line(&[(16., 16.), (18., 16.)])
        }
        Download => {
            line(&[(12., 2.), (12., 16.)]);
            line(&[(6., 10.), (12., 16.), (18., 10.)]);
            line(&[(3., 15.), (3., 20.), (21., 20.), (21., 15.)])
        }
        Settings => {
            for (y, x) in [(5., 9.), (12., 16.), (19., 8.)] {
                line(&[(2., y), (x - 2.5, y)]);
                line(&[(x + 2.5, y), (22., y)]);
                circle(x, y, 2.5);
            }
        }
        Search => {
            circle(10., 10., 7.5);
            line(&[(15., 15.), (22., 22.)])
        }
        Plus => {
            line(&[(12., 4.), (12., 20.)]);
            line(&[(4., 12.), (20., 12.)])
        }
        Close => {
            line(&[(5., 5.), (19., 19.)]);
            line(&[(19., 5.), (5., 19.)])
        }
        Refresh => {
            line(&[(21., 3.), (21., 10.), (14., 10.)]);
            line(&[(3., 21.), (3., 14.), (10., 14.)]);
            for offset in [0., std::f32::consts::PI] {
                p.add(Shape::line(
                    (0..=20)
                        .map(|i| {
                            let a = offset + 3.43 + i as f32 * 0.127;
                            at(12. + 9. * a.cos(), 12. + 9. * a.sin())
                        })
                        .collect(),
                    s,
                ));
            }
        }
        Help => {
            circle(12., 12., 10.);
            p.text(center, Align2::CENTER_CENTER, "?", bold(size * 0.69), c);
        }
        Up => line(&[(5., 15.), (12., 8.), (19., 15.)]),
        Down => line(&[(5., 9.), (12., 16.), (19., 9.)]),
        Sort => {
            line(&[(2., 6.), (22., 6.)]);
            line(&[(2., 12.), (17., 12.)]);
            line(&[(2., 18.), (11., 18.)]);
        }
        Copy => {
            boxy(8., 8., 13., 13., 2.);
            line(&[(5., 16.), (3., 16.), (3., 3.), (16., 3.), (16., 5.)])
        }
        Reveal => {
            boxy(3., 7., 14., 14., 2.);
            line(&[(10., 14.), (21., 3.)]);
            line(&[(12., 3.), (21., 3.), (21., 12.)])
        }
    }
}

pub fn icon_button(ui: &mut Ui, r: Rect, icon: Icon, tip: &str) -> Response {
    let resp = ui
        .interact(r, ui.make_persistent_id(tip), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(r, 7, hover());
    }
    symbol(
        ui.painter(),
        r.center(),
        r.height().min(32.) * 0.62,
        if resp.hovered() { blue() } else { muted() },
        icon,
    );
    accessible(ui, &resp, tip, None);
    resp.on_hover_text(tip)
}

pub fn file_icon(p: &Painter, at: Pos2, kind: Kind, name: &str) {
    use Kind::*;
    if kind == Folder {
        p.rect_filled(
            Rect::from_center_size(at - vec2(6., 7.), vec2(14., 8.)),
            3,
            rgb(0x3696fa),
        );
        p.rect_filled(Rect::from_center_size(at, vec2(26., 17.)), 3, rgb(0x2186f8));
        p.rect_filled(
            Rect::from_center_size(at + vec2(0., 2.), vec2(26., 16.)),
            3,
            rgb(0x65baff),
        );
        p.hline(
            at.x - 11. ..=at.x + 11.,
            at.y - 5.5,
            Stroke::new(1_f32, rgb(0x99d5ff)),
        );
        return;
    }
    let ext = name.rsplit('.').next().unwrap_or("");
    let (color, icon) = match kind {
        Document if ext == "pdf" => (rgb(0xe94b4e), Icon::Doc),
        Document if matches!(ext, "csv" | "xlsx" | "xls" | "numbers") => (rgb(0x18a66d), Icon::All),
        Image => (rgb(0x8760e8), Icon::Image),
        Video => (rgb(0xe75c91), Icon::Video),
        Audio => (rgb(0xe24f65), Icon::Audio),
        Code => (rgb(0x198caa), Icon::Code),
        Archive => (rgb(0xdd8c20), Icon::Archive),
        Other => (rgb(0x7b889d), Icon::Doc),
        _ => (rgb(0x287dee), Icon::Doc),
    };
    let xy = |x, y| at + vec2(x, y);
    p.add(Shape::convex_polygon(
        vec![
            xy(-9., -13.),
            xy(4., -13.),
            xy(11., -6.),
            xy(11., 11.),
            xy(9., 13.),
            xy(-9., 13.),
            xy(-11., 11.),
            xy(-11., -11.),
        ],
        color.gamma_multiply(0.15),
        Stroke::new(1_f32, color.gamma_multiply(0.45)),
    ));
    p.add(Shape::convex_polygon(
        vec![xy(4., -13.), xy(4., -6.), xy(11., -6.)],
        color.gamma_multiply(0.55),
        Stroke::NONE,
    ));
    if ext == "pdf" {
        p.rect_filled(
            Rect::from_center_size(xy(-1., 4.), vec2(24., 12.)),
            3,
            color,
        );
        p.text(
            xy(-1., 4.),
            Align2::CENTER_CENTER,
            "PDF",
            bold(9.),
            Color32::WHITE,
        );
    } else if kind == Document && matches!(icon, Icon::Doc) {
        for y in [-3., 1., 5.] {
            p.hline(
                at.x - 6. ..=at.x + if y == 5. { 2. } else { 6. },
                at.y + y,
                Stroke::new(1.6_f32, color),
            );
        }
    } else {
        symbol(p, xy(0., 2.), 15., color, icon)
    }
}

pub fn accessible(ui: &Ui, resp: &Response, name: &str, selected: Option<bool>) {
    resp.widget_info(|| match selected {
        Some(yes) => WidgetInfo::selected(WidgetType::SelectableLabel, resp.enabled(), yes, name),
        None => WidgetInfo::labeled(WidgetType::Button, resp.enabled(), name),
    });
    if let Some(yes) = selected {
        ui.ctx().accesskit_node_builder(resp.id, |n| {
            n.set_role(accesskit::Role::ListBoxOption);
            n.set_label(name);
            n.set_selected(yes);
        });
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(
            resp.rect.shrink(1.),
            6,
            Stroke::new(2_f32, blue()),
            StrokeKind::Inside,
        );
    }
}

#[test]
fn screen_reader_controls() {
    let ctx = Context::default();
    setup(&ctx);
    ctx.enable_accesskit();
    let frame = ctx.run(RawInput::default(), |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            let _ = icon_button(ui, rect(30., 30., 32., 32.), Icon::Help, "Search tips");
            let _ = super::sidebar::nav_button(ui, 85., "Documents", Icon::Doc, true, false);
        });
    });
    let nodes = frame.platform_output.accesskit_update.unwrap().nodes;
    assert!(
        nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Search tips")
                && node.role() == accesskit::Role::Button)
    );
    assert!(
        nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Documents") && node.is_selected() == Some(true))
    );
}
