//! Where the window is put the first time, and how large. It is to be seen
//! whole, also on a small screen with much of it taken by a taskbar.
use eframe::egui::*;

/// The size where there is room for it.
pub const FULL: Vec2 = vec2(1080., 720.);
/// And the smallest there is.
pub const SMALLEST: Vec2 = vec2(780., 420.);

/// The part of the first screen that is free, in points, and what the title
/// bar and the edges of a window add to its size.
struct Room {
    free: Rect,
    frame: Vec2,
}

/// The place of the window with its frame, and the size without.
fn fit(room: &Room) -> (Pos2, Vec2) {
    let size = FULL.min(room.free.size() - room.frame).max(SMALLEST);
    let at = room.free.center() - (size + room.frame) / 2.;
    // On a screen that is smaller still the title bar can be reached.
    (at.max(room.free.min).round(), size.floor())
}

/// Called before the window is made, with one in the middle of the screen
/// that knows nothing of a taskbar.
pub fn first(window: ViewportBuilder) -> ViewportBuilder {
    let (Some(at), Some(size)) = (window.position, window.inner_size) else {
        return window;
    };
    let screen = at.to_vec2() * 2. + size;
    let (at, size) = fit(&room(screen));
    window.with_position(at).with_inner_size(size)
}

#[cfg(windows)]
fn room(screen: Vec2) -> Room {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::*,
        UI::{HiDpi::*, WindowsAndMessaging::WS_OVERLAPPEDWINDOW},
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut same) = (0, 0);
    let mut edges = RECT::default();
    // SAFETY: each is given places that outlive the call.
    let known = unsafe {
        let first = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        GetMonitorInfoW(first, &mut info) != 0
            && GetDpiForMonitor(first, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) == 0
            && AdjustWindowRectExForDpi(&mut edges, WS_OVERLAPPEDWINDOW, 0, 0, dpi) != 0
    };
    if !known || dpi == 0 {
        return guess(screen);
    }
    let points = |r: RECT| {
        let scale = dpi as f32 / 96.;
        Rect::from_min_max(
            pos2(r.left as f32, r.top as f32) / scale,
            pos2(r.right as f32, r.bottom as f32) / scale,
        )
    };
    Room {
        free: points(info.rcWork),
        frame: points(edges).size(),
    }
}

#[cfg(target_os = "macos")]
fn room(screen: Vec2) -> Room {
    use objc2::{
        encode::{Encode, Encoding},
        msg_send,
        runtime::{AnyClass, AnyObject},
    };
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Frame([f64; 4]);
    const PAIR: [Encoding; 2] = [Encoding::Double, Encoding::Double];
    // SAFETY: four numbers one after the other, as the system has them.
    unsafe impl Encode for Frame {
        const ENCODING: Encoding = Encoding::Struct(
            "CGRect",
            &[
                Encoding::Struct("CGPoint", &PAIR),
                Encoding::Struct("CGSize", &PAIR),
            ],
        );
    }
    let Some(class) = AnyClass::get(c"NSScreen") else {
        return guess(screen);
    };
    // SAFETY: on the main thread, where the window is made. The first screen
    // is the one with the menu bar.
    let (all, free) = unsafe {
        let screens: *mut AnyObject = msg_send![class, screens];
        let first: *mut AnyObject = msg_send![screens, firstObject];
        if first.is_null() {
            return guess(screen);
        }
        let all: Frame = msg_send![first, frame];
        let free: Frame = msg_send![first, visibleFrame];
        (all.0, free.0)
    };
    // Heights are counted from the bottom there.
    let top = all[3] - (free[1] + free[3]);
    Room {
        free: Rect::from_min_size(
            pos2(free[0] as f32, top as f32),
            vec2(free[2] as f32, free[3] as f32),
        ),
        frame: vec2(0., 32.),
    }
}

#[cfg(target_os = "linux")]
fn room(screen: Vec2) -> Room {
    let mut room = guess(screen);
    // Wayland does not say what is free, nor lets a window choose its place.
    if std::env::var_os("WAYLAND_DISPLAY").is_none()
        && let Some(part) = free_part()
    {
        room.free = Rect::from_min_max(
            (part.min.to_vec2() * screen).to_pos2(),
            (part.max.to_vec2() * screen).to_pos2(),
        );
    }
    room
}

/// How much of the screen the panels of an X11 desktop leave, from 0 to 1
/// each way, as the scale is not known here.
#[cfg(target_os = "linux")]
fn free_part() -> Option<Rect> {
    use x11rb::{connection::Connection, protocol::xproto::*};
    let (conn, screen) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[screen];
    let name = conn.intern_atom(true, b"_NET_WORKAREA").ok()?;
    let name = name.reply().ok()?.atom;
    let area = conn
        .get_property(false, screen.root, name, AtomEnum::CARDINAL, 0, 4)
        .ok()?
        .reply()
        .ok()?;
    let area: Vec<f32> = area.value32()?.map(|n| n as f32).collect();
    let &[x, y, w, h] = &area[..] else {
        return None;
    };
    let all = vec2(
        screen.width_in_pixels.into(),
        screen.height_in_pixels.into(),
    );
    let free = Rect::from_min_size((vec2(x, y) / all).to_pos2(), vec2(w, h) / all);
    (w > 0. && h > 0.).then_some(free)
}

/// What is free where the system does not say: all but a panel at the top and
/// one at the bottom.
fn guess(screen: Vec2) -> Room {
    Room {
        free: Rect::from_min_size(Pos2::ZERO, screen).shrink2(vec2(0., 48.)),
        frame: vec2(0., 40.),
    }
}

#[test]
fn the_first_window_is_seen_whole() {
    // Pixels, scale, and those of the taskbar in points.
    for (w, h, scale) in [
        (1366., 768., 1.),
        (1280., 720., 1.),
        (1920., 1080., 1.),
        (1920., 1080., 1.25),
        (1920., 1080., 1.5),
        (1920., 1080., 1.75),
        (1920., 1080., 2.),
        (2256., 1504., 1.5),
        (2880., 1800., 2.),
        (3840., 2160., 1.5),
        (3840., 2160., 2.),
    ] {
        let screen = vec2(w, h) / scale;
        let below = Rect::from_min_size(Pos2::ZERO, screen - vec2(0., 48.));
        let beside = Rect::from_min_max(pos2(62., 0.), screen.to_pos2());
        for free in [below, beside] {
            let room = Room {
                free,
                frame: vec2(16., 39.),
            };
            let (at, size) = fit(&room);
            let window = Rect::from_min_size(at, size + room.frame);
            assert!(free.expand(0.5).contains_rect(window), "{free} {window}");
            assert!(size.x >= SMALLEST.x && size.y >= SMALLEST.y);
            let ample = free.size() - room.frame;
            assert!(size.x == FULL.x || size.x >= ample.x - 1.);
            assert!(size.y == FULL.y || size.y >= ample.y - 1.);
        }
    }
    // Smaller than the window can be, its title bar is still there.
    let free = Rect::from_min_size(pos2(0., 30.), vec2(640., 360.));
    let frame = vec2(16., 39.);
    assert_eq!(fit(&Room { free, frame }), (free.min, SMALLEST));
}

#[test]
fn the_first_window_goes_by_the_screen_there_is() {
    let centred = |screen: Vec2| {
        ViewportBuilder::default()
            .with_inner_size(FULL)
            .with_position(((screen - FULL) / 2.).to_pos2())
    };
    let window = first(centred(vec2(1280., 720.)));
    let (at, size) = (window.position.unwrap(), window.inner_size.unwrap());
    let room = room(vec2(1280., 720.));
    let taken = Rect::from_min_size(at, size + room.frame);
    let small = room.free.size() - room.frame;
    let fits = small.x >= SMALLEST.x && small.y >= SMALLEST.y;
    println!("free {}, window {taken}", room.free);
    assert!(!fits || room.free.expand(0.5).contains_rect(taken));
    // With no screen to ask, nothing is changed.
    let unknown = ViewportBuilder::default().with_inner_size(FULL);
    assert_eq!(first(unknown.clone()), unknown);
}
