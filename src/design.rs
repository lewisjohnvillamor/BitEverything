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
/// Whether to look as Windows 11 does: its typeface, accent colour,
/// neutral greys and control shapes. Always on Windows; elsewhere only with
/// `BIT_LOOK=windows`, to see it.
pub fn fluent() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(windows) || std::env::var_os("BIT_LOOK").is_some_and(|v| v == "windows")
    })
}

// The system's accent colour as Windows 11 shows it on light and on dark
// backgrounds, or its default blue.
fn accent() -> (u32, u32) {
    static ACCENT: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *ACCENT.get_or_init(|| crate::platform::accent().unwrap_or((0x005fb8, 0x4cc2ff)))
}

// A mix of `a` and `b`, `t` of the way to `b`.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let at = |c: u32, shift: u32| ((c >> shift) & 0xff) as f32;
    [16, 8, 0].into_iter().fold(0, |out, shift| {
        let v = at(a, shift) + (at(b, shift) - at(a, shift)) * t;
        out | (v.round() as u32) << shift
    })
}

// The colours of Windows 11 for those of the app's own look.
fn fluent_tone(c: u32, dark: bool) -> u32 {
    let (light_accent, dark_accent) = accent();
    let (accent, base) = if dark {
        (dark_accent, 0x202020)
    } else {
        (light_accent, 0xffffff)
    };
    match (c, dark) {
        (0x076bef, _) => accent,
        (0xe4efff | 0xdfeeff | 0xe1eeff, _) => mix(base, accent, if dark { 0.22 } else { 0.12 }),
        (0xb5d7ff, _) => mix(base, accent, if dark { 0.45 } else { 0.3 }),
        (0xffffff, false) => 0xffffff,
        (0xffffff, true) => 0x202020,
        (0x1c2431, false) => 0x1a1a1a,
        (0x1c2431, true) => 0xffffff,
        (0x364052, false) => 0x262626,
        (0x364052, true) => 0xe4e4e4,
        (0x687385 | 0x617087 | 0x7b889d, false) => 0x616161,
        (0x687385 | 0x617087 | 0x7b889d, true) => 0xc0c0c0,
        (0xe4e8ef, false) => 0xe5e5e5,
        (0xe4e8ef, true) => 0x383838,
        (0xf2f5fa | 0xecf0f5, false) => 0xf3f3f3,
        (0xf2f5fa | 0xecf0f5, true) => 0x2d2d2d,
        (0xf6f8fb, false) => 0xf3f3f3,
        (0xf6f8fb, true) => 0x1c1c1c,
        (0xcfd6e0, false) => 0xd1d1d1,
        (0xcfd6e0, true) => 0x454545,
        (0xbf3737, false) => 0xc42b1c,
        (0xbf3737, true) => 0xff99a4,
        (0x21b371, false) => 0x0f7b0f,
        (0x21b371, true) => 0x6ccb5f,
        (0xc77512, false) => 0x9d5d00,
        (0xc77512, true) => 0xfce100,
        // A card sitting on the window, as Windows Settings draws its groups.
        (0xfbfbfb, false) => 0xfbfbfb,
        (0xfbfbfb, true) => 0x2b2b2b,
        _ => c,
    }
}

/// A group's background, a step off the window's.
pub fn card() -> Color32 {
    rgb(0xfbfbfb)
}

/// Text on the accent colour, dark where the accent is light.
pub fn on_accent() -> Color32 {
    let c = blue();
    let light = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if light > 160. {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

pub fn rgb(c: u32) -> Color32 {
    let c = if fluent() {
        fluent_tone(c, DARK.get())
    } else if DARK.get() {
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
            0xfbfbfb => 0x23252b,
            _ => c,
        }
    } else {
        // Secondary text a step darker, so it keeps WCAG AA (4.5:1) on hovered
        // and selected rows too; the status dot deep enough for 3:1.
        match c {
            0x687385 | 0x617087 | 0x7b889d => 0x5b6577,
            0x21b371 => 0x1a9a5e,
            _ => c,
        }
    };
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
/// Text that says something needs changing, with 4.5:1 on the window.
pub fn warning() -> Color32 {
    rgb_raw(if DARK.get() { 0xe79a3c } else { 0x9a5600 })
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Semibold".into()))
}

// The app's own typeface, Inter, with egui's fonts behind it for symbols
// and emoji.
#[cfg(not(windows))]
fn fonts(fallback: &[(&'static [u8], u32)]) -> FontDefinitions {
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
    // Fonts of the system for scripts Inter and egui's fonts lack, such as
    // Japanese, Chinese, Korean, Arabic, Hebrew, Thai and Hindi. They go last,
    // so Latin text keeps its look and only missing letters come from them.
    let mut extra = vec![];
    for (i, &(bytes, index)) in fallback.iter().enumerate() {
        let name = format!("System {i}");
        let mut data = FontData::from_static(bytes);
        data.index = index;
        fonts.font_data.insert(name.clone(), data.into());
        extra.push(name);
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        if let Some(list) = fonts.families.get_mut(&family) {
            list.extend(extra.iter().cloned());
        }
    }
    let normal = fonts.families.get_mut(&FontFamily::Proportional).unwrap();
    normal.insert(0, "Inter".into());
    let mut strong = normal.clone();
    strong.insert(0, "Semibold".into());
    fonts.families.insert(bold(12.).family, strong);
    fonts
}

// A font file mapped from disk for the life of the program, so it costs no
// private memory. egui stops the app at start on a font it cannot read, so a
// file that fails the checks in font_ok is passed over.
#[cfg(not(windows))]
fn mapped_font(path: &std::path::Path, index: u32) -> Option<&'static [u8]> {
    let map = biteverything::map::Map::open(path).ok()?;
    if !font_ok(map.bytes(), index) {
        return None;
    }
    let map: &'static std::sync::Arc<biteverything::map::Map> = Box::leak(Box::new(map));
    Some(map.bytes())
}

// Whether egui can load face `index` of a font file: the face exists, and
// the tables egui needs are present and lie inside the file, so a truncated
// or broken file is caught here instead of stopping the app.
#[cfg(not(windows))]
fn font_ok(data: &[u8], index: u32) -> bool {
    let u16_at = |at: usize| Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let face = if data.starts_with(b"ttcf") {
        let Some(faces) = u32_at(8) else {
            return false;
        };
        if index >= faces {
            return false;
        }
        match u32_at(12 + 4 * index as usize) {
            Some(offset) => offset as usize,
            None => return false,
        }
    } else if index == 0 {
        0
    } else {
        return false;
    };
    let tags: [&[u8]; 3] = [&[0, 1, 0, 0], b"OTTO", b"true"];
    if !tags
        .iter()
        .any(|t| data[face.min(data.len())..].starts_with(t))
    {
        return false;
    }
    let Some(tables) = u16_at(face + 4) else {
        return false;
    };
    // Tables egui needs, each with the least size it reads from it. Every
    // table must lie inside the file, which also catches a cut off file.
    let mut needed: [(&[u8], u32, bool); 4] = [
        (b"head", 54, false),
        (b"hhea", 36, false),
        (b"maxp", 6, false),
        (b"cmap", 4, false),
    ];
    for i in 0..tables as usize {
        let record = face + 12 + 16 * i;
        let (Some(tag), Some(offset), Some(length)) = (
            data.get(record..record + 4),
            u32_at(record + 8),
            u32_at(record + 12),
        ) else {
            return false;
        };
        if offset as u64 + length as u64 > data.len() as u64 {
            return false;
        }
        for (want, least, seen) in &mut needed {
            if tag == *want {
                *seen = length >= *least;
            }
        }
    }
    needed.iter().all(|&(_, _, seen)| seen)
}

// The face number in an index fontconfig reports. For a named instance of
// a variable font it puts the instance number in the upper 16 bits, which
// egui cannot open; the lower 16 bits give the face, at its default instance.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn face_number(index: Option<&str>) -> u32 {
    index
        .and_then(|i| i.trim().parse::<u32>().ok())
        .map_or(0, |i| i & 0xffff)
}

/// A search for the system's fonts that is under way.
#[cfg(not(windows))]
pub type Fallback = std::thread::JoinHandle<Vec<(&'static [u8], u32)>>;

/// Begin to look for the system's fonts. On Linux that asks a program of
/// its own for each script, which should not hold up the window.
#[cfg(not(windows))]
pub fn find_fallback() -> Fallback {
    std::thread::spawn(fallback_fonts)
}

// Files of the system fonts to fall back on, each with the face to use in it.
#[cfg(not(windows))]
fn fallback_fonts() -> Vec<(&'static [u8], u32)> {
    #[cfg(target_os = "macos")]
    let found: Vec<(std::path::PathBuf, u32)> = [
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        "/System/Library/Fonts/Supplemental/AppleSDGothicNeo.ttc",
        "/System/Library/Fonts/GeezaPro.ttc",
        "/System/Library/Fonts/Supplemental/GeezaPro.ttc",
        "/System/Library/Fonts/ArialHB.ttc",
        "/System/Library/Fonts/Supplemental/ArialHB.ttc",
        "/System/Library/Fonts/Thonburi.ttc",
        "/System/Library/Fonts/Supplemental/Thonburi.ttc",
        "/System/Library/Fonts/Kohinoor.ttc",
        "/System/Library/Fonts/Supplemental/Kohinoor.ttc",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ]
    .into_iter()
    .map(|file| (file.into(), 0))
    .collect();
    #[cfg(not(target_os = "macos"))]
    let found = {
        let found = fontconfig_fonts();
        if found.is_empty() {
            scanned_fonts()
        } else {
            found
        }
    };
    let mut seen = std::collections::HashSet::new();
    found
        .into_iter()
        .filter(|f| seen.insert(f.clone()))
        .filter_map(|(path, index)| Some((mapped_font(&path, index)?, index)))
        .collect()
}

// Ask fontconfig which file it would draw each script with. Any failure,
// including no fc-match on the system, gives an empty list.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn fontconfig_fonts() -> Vec<(std::path::PathBuf, u32)> {
    let ask = |pattern: &str| {
        let out = std::process::Command::new("fc-match")
            .args(["-f", "%{file}\n%{index}", pattern])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let (file, index) = (lines.next()?, lines.next());
        // Color emoji fonts hold pictures, not outlines, and egui cannot
        // draw them; its own emoji font already covers that case.
        if !out.status.success() || file.is_empty() || file.contains("Color") {
            return None;
        }
        Some((file.into(), face_number(index)))
    };
    let patterns = [
        "sans:lang=ja",
        "sans:lang=zh-cn",
        "sans:lang=ko",
        "sans:lang=ar",
        "sans:lang=he",
        "sans:lang=th",
        "sans:lang=hi",
        "emoji",
    ];
    // Side by side, since each is mostly the start of a program.
    std::thread::scope(|scope| {
        let asked: Vec<_> = patterns
            .iter()
            .map(|pattern| scope.spawn(|| ask(pattern)))
            .collect();
        asked
            .into_iter()
            .filter_map(|answer| answer.join().ok()?)
            .collect()
    })
}

// Without fontconfig, look for well known font files in the usual folders.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn scanned_fonts() -> Vec<(std::path::PathBuf, u32)> {
    let mut folders = vec![std::path::PathBuf::from("/usr/share/fonts")];
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(std::path::Path::new(&home).join(".local/share/fonts"));
    }
    let mut files = vec![];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => folders.push(path),
                Ok(_) => files.push(path),
                Err(_) => {}
            }
        }
    }
    files.sort();
    let mut found = vec![];
    for wanted in [
        "NotoSansCJK",
        "NotoSansArabic",
        "NotoSansHebrew",
        "NotoSansThai",
        "NotoSansDevanagari",
        "DroidSansFallback",
        "wqy-microhei",
        "wqy-zenhei",
        "DejaVuSans",
        "FreeSans",
        "Loma",
    ] {
        let named = |f: &&std::path::PathBuf| {
            f.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(wanted))
        };
        // The regular face: one named so, or else the shortest name, which
        // has no weight or style in it.
        let regular = files
            .iter()
            .filter(named)
            .find(|f| f.to_string_lossy().contains("Regular"));
        let shortest = || {
            files
                .iter()
                .filter(named)
                .min_by_key(|f| f.as_os_str().len())
        };
        if let Some(file) = regular.or_else(shortest) {
            found.push((file.clone(), 0));
        }
    }
    found
}

// Windows' own typefaces: Segoe UI as every Windows app has it, then the
// fonts Windows draws other scripts and emoji with, so that any name shows.
// None is built into the app.
#[cfg(windows)]
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut family = |names: &[(&str, &str)]| -> Vec<String> {
        let mut found = vec![];
        for &(name, file) in names {
            if let Some(bytes) = crate::platform::system_font(file) {
                fonts
                    .font_data
                    .insert(name.into(), FontData::from_static(bytes).into());
                found.push(name.to_owned());
            }
        }
        found
    };
    let regular = family(&[
        ("Segoe UI", "segoeui.ttf"),
        ("Arial", "arial.ttf"),
        ("Tahoma", "tahoma.ttf"),
    ]);
    let semibold = family(&[
        ("Segoe UI Semibold", "seguisb.ttf"),
        ("Arial Bold", "arialbd.ttf"),
    ]);
    let mono = family(&[
        ("Cascadia Mono", "CascadiaMono.ttf"),
        ("Consolas", "consola.ttf"),
    ]);
    let rest = family(&[
        ("Segoe UI Symbol", "seguisym.ttf"),
        ("Segoe UI Emoji", "seguiemj.ttf"),
        ("Microsoft YaHei", "msyh.ttc"),
        ("Yu Gothic", "YuGothM.ttc"),
        ("Malgun Gothic", "malgun.ttf"),
        ("Leelawadee UI", "LeelawUI.ttf"),
        ("Nirmala UI", "Nirmala.ttc"),
        ("Nirmala UI, Windows 10", "Nirmala.ttf"),
        ("Ebrima", "ebrima.ttf"),
    ]);
    let with_rest = |first: &[String], then: &[String]| -> Vec<String> {
        first.iter().chain(then).chain(&rest).cloned().collect()
    };
    fonts
        .families
        .insert(FontFamily::Proportional, with_rest(&regular, &[]));
    fonts
        .families
        .insert(bold(12.).family, with_rest(&semibold, &regular));
    fonts
        .families
        .insert(FontFamily::Monospace, with_rest(&mono, &regular));
    fonts
}

pub fn setup(ctx: &Context, #[cfg(not(windows))] fallback: Fallback) {
    #[cfg(windows)]
    ctx.set_fonts(fonts());
    // The window does not wait for the system's fonts. Until they are
    // found, which is mostly before now, only names in other scripts miss
    // their letters.
    #[cfg(not(windows))]
    if fallback.is_finished() {
        ctx.set_fonts(fonts(&fallback.join().unwrap_or_default()));
    } else {
        ctx.set_fonts(fonts(&[]));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let found = fallback.join().unwrap_or_default();
            if !found.is_empty() {
                ctx.set_fonts(fonts(&found));
                ctx.request_repaint();
            }
        });
    }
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
            // What scroll bars are drawn in: at full strength once the pointer
            // is over one, where it is nearly black in the light theme.
            style.visuals.widgets.inactive.fg_stroke.color = muted();
            style.visuals.widgets.hovered.fg_stroke.color = rgb(0x617087);
            style.visuals.widgets.active.fg_stroke.color = rgb(0x617087);
            style.visuals.window_corner_radius = 14.into();
            if fluent() {
                // Windows 11: dialogs 8, menus 6 and controls 4 points round.
                style.visuals.window_corner_radius = 8.into();
                style.visuals.menu_corner_radius = 6.into();
                let w = &mut style.visuals.widgets;
                for state in [
                    &mut w.noninteractive,
                    &mut w.inactive,
                    &mut w.hovered,
                    &mut w.active,
                    &mut w.open,
                ] {
                    state.corner_radius = 4.into();
                }
            }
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
    Usage,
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
        Usage => {
            boxy(3., 3., 18., 18., 3.);
            line(&[(12., 3.), (12., 21.)]);
            line(&[(12., 14.), (21., 14.)]);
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
    #[cfg(windows)]
    setup(&ctx);
    #[cfg(not(windows))]
    setup(&ctx, find_fallback());
    ctx.enable_accesskit();
    let frame = ctx.run(RawInput::default(), |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            let _ = icon_button(ui, rect(30., 30., 32., 32.), Icon::Help, "Search tips");
            let _ = super::sidebar::nav_button(ui, 85., 34., "Documents", Icon::Doc, true, false);
            for (on, name) in [(true, "Inside files"), (false, "Pictures")] {
                let one = (name, on, "What it does", "Ctrl I");
                let _ = foot_switches(ui, 300., 200., [one]);
            }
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
    for (name, state) in [
        ("Inside files", accesskit::Toggled::True),
        ("Pictures", accesskit::Toggled::False),
    ] {
        let switch = nodes.iter().find(|(_, node)| node.label() == Some(name));
        let switch = &switch.unwrap().1;
        assert_eq!(switch.toggled(), Some(state));
        assert_eq!(switch.description(), Some("What it does"));
    }
}

// Controls of one size each, drawn the same way everywhere, in the shapes
// Windows 11 gives its own.

/// Corners of buttons and fields.
pub fn round() -> u8 {
    if fluent() { 4 } else { 6 }
}

/// Height of a row in a group of folders.
pub const LIST_ROW: f32 = 52.;
/// Width of a menu or a text box on the right of a setting.
pub const CONTROL: f32 = 160.;

// The face of a button or box: a step lighter than the card it sits on.
fn control(hovered: bool, pressed: bool) -> Color32 {
    let dark = DARK.get();
    let c = match (dark, pressed, hovered) {
        (false, true, _) => 0xf5f5f5,
        (false, false, true) => 0xf9f9f9,
        (false, false, false) => 0xffffff,
        (true, true, _) => 0x323232,
        (true, false, true) => 0x3c3c3c,
        (true, false, false) => 0x373737,
    };
    let c = if fluent() || !dark { c } else { c + 0x020306 };
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

// A control's frame: a hairline, and a darker edge along the bottom as
// Windows draws to lift it off the card.
fn raised(p: &Painter, r: Rect, fill: Color32, bottom: Color32) {
    let radius = f32::from(round());
    p.rect(
        r,
        radius,
        fill,
        Stroke::new(1_f32, line()),
        StrokeKind::Inside,
    );
    p.hline(
        r.left() + radius..=r.right() - radius,
        r.bottom() - 0.5,
        Stroke::new(1_f32, bottom),
    );
}

fn edge() -> Color32 {
    if DARK.get() {
        rgb_raw(0x303030)
    } else {
        rgb_raw(0xd1d1d1)
    }
}

fn rgb_raw(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn focus_ring(ui: &Ui, resp: &Response, r: Rect, radius: f32) {
    // Come to with Tab, it may be further down a list that scrolls.
    if resp.gained_focus() {
        ui.scroll_to_rect(resp.rect.expand(24.), None);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(
            r.expand(2.),
            radius + 2.,
            Stroke::new(2_f32, ink()),
            StrokeKind::Outside,
        );
    }
}

/// A push button 32 points high and at least `min` wide, so that buttons
/// side by side match. A primary one is filled with the accent colour.
pub fn action_sized(ui: &mut Ui, text: &str, primary: bool, min: f32) -> Response {
    let font = FontId::proportional(14.);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2((galley.size().x + 24.).max(min), 32.);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let radius = f32::from(round());
    let pressed = resp.is_pointer_button_down_on();
    let p = ui.painter();
    let color = if primary {
        // Toward the window's colour as the pointer rests on it, and
        // further while pressed.
        let base = if DARK.get() {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        let t = if pressed {
            0.2
        } else if resp.hovered() {
            0.1
        } else {
            0.
        };
        p.rect_filled(r, radius, blue().lerp_to_gamma(base, t));
        on_accent()
    } else {
        raised(p, r, control(resp.hovered(), pressed), edge());
        if pressed { muted() } else { ink() }
    };
    p.galley(r.center() - galley.size() / 2., galley, color);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, resp.enabled(), text));
    focus_ring(ui, &resp, r, radius);
    resp
}

/// A push button of the standard width.
pub fn action(ui: &mut Ui, text: &str, primary: bool) -> Response {
    action_sized(ui, text, primary, 96.)
}

/// An on/off switch. In the Windows look it says which, as Windows does.
pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let said = if fluent() { 40. } else { 0. };
    let (whole, mut resp) = ui.allocate_exact_size(vec2(40. + said, 20.), Sense::click());
    let r = Rect::from_min_size(pos2(whole.right() - 40., whole.top()), vec2(40., 20.));
    let hovered = resp.hovered();
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, resp.enabled(), *on, name));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.1);
    let p = ui.painter();
    let radius = r.height() / 2.;
    if *on {
        p.rect_filled(r, radius, blue());
    } else {
        let fill = if hovered {
            hover()
        } else {
            Color32::TRANSPARENT
        };
        p.rect(
            r,
            radius,
            fill,
            Stroke::new(1_f32, muted()),
            StrokeKind::Inside,
        );
    }
    if fluent() {
        let word = if *on { "On" } else { "Off" };
        p.text(
            pos2(r.left() - 12., r.center().y),
            Align2::RIGHT_CENTER,
            word,
            FontId::proportional(14.),
            ink(),
        );
    }
    let x = r.left() + radius + (r.width() - 2. * radius) * t;
    let knob = if hovered { 7. } else { 6. };
    let color = if *on { on_accent() } else { muted() };
    p.circle_filled(pos2(x, r.center().y), knob, color);
    focus_ring(ui, &resp, r, radius);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A box to tick, in the middle of `r`, all of which takes the click.
pub fn tick_box(ui: &Ui, r: Rect, id: Id, on: &mut bool, name: &str) -> Response {
    let mut resp = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, resp.enabled(), *on, name));
    let shape = Rect::from_center_size(r.center(), vec2(18., 18.));
    let p = ui.painter();
    if *on {
        p.rect_filled(shape, 4, blue());
        let at = |x: f32, y: f32| shape.min + vec2(x, y);
        let mark = vec![at(4.5, 9.3), at(7.8, 12.5), at(13.5, 6.)];
        p.add(Shape::line(mark, Stroke::new(1.8_f32, on_accent())));
    } else {
        let fill = if resp.hovered() { hover() } else { surface() };
        let edge = Stroke::new(1_f32, muted());
        p.rect(shape, 4, fill, edge, StrokeKind::Inside);
    }
    focus_ring(ui, &resp, shape, 4.);
    resp
}

/// Room a switch takes beside a setting.
pub fn toggle_width() -> f32 {
    if fluent() { 80. } else { 40. }
}

/// One of a few named choices, picked from a menu below the button.
pub fn choice(ui: &mut Ui, value: &mut String, options: &[&str], name: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(CONTROL, 32.), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let radius = f32::from(round());
    let p = ui.painter();
    raised(
        p,
        r,
        control(resp.hovered(), resp.is_pointer_button_down_on()),
        edge(),
    );
    label(
        p,
        pos2(r.left() + 11., r.center().y),
        value.as_str(),
        FontId::proportional(14.),
        ink(),
    );
    symbol(
        p,
        pos2(r.right() - 16., r.center().y),
        14.,
        muted(),
        Icon::Down,
    );
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, resp.enabled(), name));
    ui.ctx()
        .accesskit_node_builder(resp.id, |n| n.set_value(value.as_str()));
    focus_ring(ui, &resp, r, radius);
    Popup::menu(&resp).show(|ui| {
        ui.set_min_width(r.width());
        for option in options {
            if ui.selectable_label(value == option, *option).clicked() {
                *value = (*option).to_owned();
                ui.close();
            }
        }
    });
    resp
}

/// A single-line box exactly 32 points high and `width` wide, framed as
/// Windows frames its text boxes: a darker line beneath at rest, and the
/// accent colour there while typing.
pub fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let (r, _) = ui.allocate_exact_size(vec2(width, 32.), Sense::hover());
    let id = ui.id().with(("field", hint));
    let typing = ui.memory(|m| m.has_focus(id));
    let hovered = ui.rect_contains_pointer(r);
    let dark = DARK.get();
    let fill = match (typing, dark) {
        (true, true) => rgb_raw(0x1f1f1f),
        (true, false) => Color32::WHITE,
        _ => control(hovered, false),
    };
    let under = if dark {
        rgb_raw(0x9a9a9a)
    } else {
        rgb_raw(0x868686)
    };
    let p = ui.painter().clone();
    raised(&p, r, fill, under);
    let resp = ui.put(
        r.shrink2(vec2(11., 0.)),
        TextEdit::singleline(text)
            .id(id)
            .frame(false)
            .margin(Margin::ZERO)
            .vertical_align(Align::Center)
            .hint_text(hint)
            .font(FontId::proportional(14.)),
    );
    if resp.gained_focus() {
        ui.scroll_to_rect(resp.rect.expand(24.), None);
    }
    if resp.has_focus() {
        let radius = f32::from(round());
        p.hline(
            r.left() + radius..=r.right() - radius,
            r.bottom() - 1.,
            Stroke::new(2_f32, blue()),
        );
    }
    resp
}

/// A heading over a group of settings, with what the group is for.
pub fn group_heading(ui: &mut Ui, title: &str, about: &str, first: bool) {
    ui.add_space(if first { 4. } else { 18. });
    ui.label(RichText::new(title).font(bold(14.)).color(ink()));
    if !about.is_empty() {
        ui.label(RichText::new(about).size(12.).color(muted()));
    }
    ui.add_space(2.);
}

/// A group of settings on a card, rows separated by hairlines.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(card())
        .stroke(Stroke::new(1_f32, line()))
        .corner_radius(if fluent() { 6 } else { 10 })
        .inner_margin(Margin::symmetric(16, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            add(ui)
        })
        .inner
}

/// A hairline between two rows of a group, across the card.
pub fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(
        r.left() - 16.0..=r.right() + 16.,
        r.center().y,
        Stroke::new(1_f32, line()),
    );
}

/// A row of a group: what it is and what it does on the left, and the
/// control, `width` wide, on the right, centred on the row's height.
pub fn setting(ui: &mut Ui, title: &str, about: &str, width: f32, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let text_width = (w - width - 24.).max(120.);
    let painter = ui.painter().clone();
    let title = painter.layout(
        title.to_owned(),
        FontId::proportional(14.),
        ink(),
        text_width,
    );
    let about = (!about.is_empty()).then(|| {
        painter.layout(
            about.to_owned(),
            FontId::proportional(12.),
            muted(),
            text_width,
        )
    });
    let text = title.size().y + about.as_ref().map_or(0., |g| 2. + g.size().y);
    let h = (text + 32.).max(64.);
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let top = r.center().y - text / 2.;
    let below = top + title.size().y + 2.;
    painter.galley(pos2(r.left(), top), title, ink());
    if let Some(about) = about {
        painter.galley(pos2(r.left(), below), about, muted());
    }
    let place = Rect::from_min_max(pos2(r.right() - width, r.top()), r.max);
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(place)
            .layout(Layout::right_to_left(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.;
    control(&mut child);
}

/// A few words in a thin frame, ending at `right`. Returns the width.
pub fn tag(p: &Painter, right: Pos2, text: &str) -> f32 {
    let text = p.layout_no_wrap(text.to_owned(), FontId::proportional(11.), muted());
    let size = text.size() + vec2(12., 4.);
    let r = Rect::from_min_size(right - vec2(size.x, size.y / 2.), size);
    p.rect_stroke(r, 5, Stroke::new(1_f32, rgb(0xcfd6e0)), StrokeKind::Inside);
    p.galley(r.center() - text.size() / 2., text, muted());
    size.x
}

/// The same as a small drawing, of a file or a `picture`, where there is no
/// room for words. They are told when it is pointed at, and to screen readers.
pub fn found_mark(ui: &Ui, right: Pos2, text: &str, picture: bool) -> Response {
    let r = Rect::from_min_size(right - vec2(18., 13.), vec2(18., 26.));
    let resp = ui.interact(r, ui.next_auto_id().with(text), Sense::hover());
    let icon = if picture { Icon::Image } else { Icon::Doc };
    symbol(ui.painter(), r.center(), 16., muted(), icon);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, text));
    resp.on_hover_text(text)
}

/// Small switches for the footer, ending at `right`, each with its name,
/// whether it is on, its tip and its keys. A knob is on the right while its
/// switch is on, beside a tick. Returns where they begin.
pub fn foot_switches<const N: usize>(
    ui: &mut Ui,
    right: f32,
    y: f32,
    all: [(&str, bool, &str, &str); N],
) -> (f32, [Response; N]) {
    let texts = all.map(|(name, on, ..)| {
        let color = if on { ink() } else { muted() };
        let font = FontId::proportional(12.);
        ui.painter().layout_no_wrap(name.to_owned(), font, color)
    });
    let width = |text: &std::sync::Arc<Galley>| 8. + 26. + 6. + text.size().x + 8.;
    let left = right - texts.iter().map(width).sum::<f32>();
    // The first on screen is added first, as the Tab key goes by that.
    let mut x = left;
    let mut texts = texts.into_iter();
    let switches = all.map(|switch| {
        let text = texts.next().unwrap();
        let r = rect(x, y - 13., width(&text), 26.);
        x = r.right();
        foot_switch(ui, r, text, switch)
    });
    (left, switches)
}

fn foot_switch(
    ui: &mut Ui,
    r: Rect,
    text: std::sync::Arc<Galley>,
    (name, on, tip, keys): (&str, bool, &str, &str),
) -> Response {
    let color = if on { ink() } else { muted() };
    let y = r.center().y;
    let resp = ui
        .interact(r, Id::new(("foot", name)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 7, hover());
    }
    let track = rect(r.left() + 8., y - 7., 26., 14.);
    if on {
        p.rect_filled(track, 7, blue());
        p.circle_filled(track.right_center() - vec2(7., 0.), 4.5, on_accent());
        let tick = [(6., 7.2), (8., 9.2), (11.6, 5.)];
        let tick = tick.map(|(x, y)| track.min + vec2(x, y));
        p.add(Shape::line(
            tick.to_vec(),
            Stroke::new(1.4_f32, on_accent()),
        ));
    } else {
        let edge = Stroke::new(1_f32, muted());
        p.rect_stroke(track, 7, edge, StrokeKind::Inside);
        p.circle_filled(track.left_center() + vec2(7., 0.), 3.5, muted());
    }
    let at = pos2(track.right() + 6., y - text.size().y / 2.);
    p.galley(at, text, color);
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, name));
    ui.ctx().accesskit_node_builder(resp.id, |n| {
        n.set_description(tip);
        n.set_keyboard_shortcut(keys);
    });
    if resp.has_focus() {
        let ring = Stroke::new(2_f32, blue());
        p.rect_stroke(r, 7, ring, StrokeKind::Inside);
    }
    resp.on_hover_text(format!("{tip}\n\n{keys}"))
}

/// A key as printed on a keyboard, then what it does; returns the width.
pub fn keycap(p: &Painter, right: f32, y: f32, key: &str, does: &str) -> f32 {
    let does = p.layout_no_wrap(does.to_owned(), FontId::proportional(12.), muted());
    let mut x = right - does.size().x;
    p.galley(pos2(x, y - does.size().y / 2.), does, muted());
    x -= 6.;
    for part in key.split(' ').rev() {
        let g = p.layout_no_wrap(part.to_owned(), FontId::proportional(11.), ink());
        let w = (g.size().x + 10.).max(20.);
        let r = Rect::from_min_size(pos2(x - w, y - 9.), vec2(w, 18.));
        p.rect(
            r,
            4.,
            hover(),
            Stroke::new(1_f32, line()),
            StrokeKind::Inside,
        );
        p.galley(r.center() - g.size() / 2., g, ink());
        x -= w + 3.;
    }
    right - x - 3.
}

#[cfg(test)]
mod order {
    use super::*;

    #[test]
    fn the_tab_key_goes_through_the_footer_from_the_left() {
        let ctx = Context::default();
        let mut on = vec![];
        for _ in 0..3 {
            let tab = Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            let input = RawInput {
                screen_rect: Some(rect(0., 0., 800., 600.)),
                focused: true,
                events: vec![tab],
                ..RawInput::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let all = ["Inside files", "Pictures"].map(|name| (name, true, "", ""));
                    let (left, all) = foot_switches(ui, 700., 500., all);
                    assert_eq!(all[0].rect.left(), left);
                    assert_eq!(all[0].rect.right(), all[1].rect.left());
                    assert!((all[1].rect.right() - 700.).abs() < 0.1);
                    on.push(all.map(|r| r.has_focus()));
                });
            });
        }
        on.retain(|on| on.contains(&true));
        assert_eq!(on[..2], [[true, false], [false, true]]);
    }
}

#[cfg(test)]
mod mark {
    use super::*;

    #[test]
    fn a_mark_without_room_for_words_is_a_small_drawing_that_tells_them() {
        let ctx = Context::default();
        // The same letters everywhere. On Windows egui brings none of its
        // own, and words without letters have no width.
        let inter = include_bytes!("../assets/Inter-420.ttf").as_slice();
        let mut fonts = FontDefinitions::empty();
        let named = FontData::from_static(inter).into();
        fonts.font_data.insert("Inter".into(), named);
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.insert(family, vec!["Inter".into()]);
        }
        ctx.set_fonts(fonts);
        ctx.enable_accesskit();
        let mut all = vec![];
        // The pointer rests on the first until its tip shows.
        for i in 0..4 {
            let input = RawInput {
                screen_rect: Some(rect(0., 0., 800., 600.)),
                time: Some(f64::from(i)),
                events: match i {
                    0 => vec![Event::PointerMoved(pos2(191., 100.))],
                    _ => vec![],
                },
                ..RawInput::default()
            };
            all.clear();
            let out = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    for (text, picture, y) in [("in file", false, 100.), ("in picture", true, 140.)]
                    {
                        ui.allocate_space(vec2(1., 1.));
                        let words = tag(ui.painter(), pos2(500., y), text);
                        let mark = found_mark(ui, pos2(200., y), text, picture);
                        assert_eq!(mark.rect.right(), 200.);
                        assert!(mark.rect.width() + 20. < words, "{words}");
                        all.push((mark.id, text));
                    }
                });
            });
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            for (id, text) in &all {
                let node = nodes.iter().find(|n| n.0.0 == id.value()).unwrap();
                assert_eq!(node.1.role(), accesskit::Role::Image);
                assert_eq!(node.1.label(), Some(*text));
            }
            // The tip is the one text the mark itself writes.
            let written = |text: &str| {
                let is = |s: &epaint::ClippedShape| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text);
                out.shapes.iter().filter(|s| is(s)).count()
            };
            if i == 3 {
                assert_eq!((written("in file"), written("in picture")), (2, 1));
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn face_number_drops_the_instance() {
        assert_eq!(face_number(Some("458752")), 0);
        assert_eq!(face_number(Some("65537")), 1);
        assert_eq!(face_number(Some(" 2 ")), 2);
        assert_eq!(face_number(Some("x")), 0);
        assert_eq!(face_number(None), 0);
    }

    #[test]
    fn font_ok_takes_good_fonts_only() {
        let inter = include_bytes!("../assets/Inter-420.ttf").as_slice();
        assert!(font_ok(inter, 0));
        assert!(!font_ok(inter, 1));
        assert!(!font_ok(&inter[..inter.len() / 2], 0));
        assert!(!font_ok(&inter[..20], 0));
        assert!(!font_ok(b"not a font at all", 0));

        // A collection holding Inter as its one face.
        let mut ttc = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        let mut face = inter.to_vec();
        // Table offsets count from the start of the file, so move them.
        let tables = u16::from_be_bytes([face[4], face[5]]) as usize;
        for i in 0..tables {
            let at = 12 + 16 * i + 8;
            let offset = u32::from_be_bytes(face[at..at + 4].try_into().unwrap()) + 16;
            face[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        ttc.extend(face);
        assert!(font_ok(&ttc, 0));
        assert!(!font_ok(&ttc, 1));
        assert!(!font_ok(&ttc[..ttc.len() - 1000], 0));
    }
}
