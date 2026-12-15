//! One X11 connection for the application's lifetime. The listener blocks in
//! wait_for_event. Registration and removal happen on the UI thread.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{ConnectionExt, GrabMode, ModMask},
    },
    rust_connection::RustConnection,
};

pub struct Shortcut {
    ctx: Context,
    pending: Arc<AtomicBool>,
    manager: Option<(Arc<RustConnection>, u32)>,
    active: Option<(u8, ModMask)>,
}
fn parse(s: &str) -> Result<(u32, ModMask), String> {
    let normalized = s.trim().to_ascii_lowercase();
    let mut pieces = normalized.split('+').map(str::trim);
    let key = pieces.next_back().unwrap_or_default();
    let mut mods = ModMask::default();
    for part in pieces {
        mods |= match part {
            "control" | "ctrl" => ModMask::CONTROL,
            "alt" => ModMask::M1,
            "shift" => ModMask::SHIFT,
            "super" | "meta" | "win" => ModMask::M4,
            _ => return Err("Use Ctrl, Shift, Alt or Super.".into()),
        };
    }
    if mods == ModMask::default() {
        return Err("Include a modifier in the shortcut.".into());
    }
    let sym = match key {
        "space" => 32,
        "return" | "enter" => 0xff0d,
        "tab" => 0xff09,
        "escape" | "esc" => 0xff1b,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_graphic() => k.as_bytes()[0] as u32,
        k if k.starts_with('f') && matches!(k[1..].parse::<u32>(), Ok(1..=24)) => {
            0xffbd + k[1..].parse::<u32>().unwrap()
        }
        _ => return Err("Use Space, a letter, a digit or F1–F24.".into()),
    };
    Ok((sym, mods))
}
fn variants(m: ModMask) -> [ModMask; 4] {
    [
        m,
        m | ModMask::LOCK,
        m | ModMask::M2,
        m | ModMask::LOCK | ModMask::M2,
    ]
}
impl Shortcut {
    pub fn new(ctx: Context) -> Self {
        Self {
            ctx,
            pending: Arc::new(AtomicBool::new(false)),
            manager: None,
            active: None,
        }
    }
    pub fn take(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }
    pub fn set(&mut self, s: &str) -> Result<(), String> {
        if !s.is_empty() && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return Err("Bind biteverything --quick in your Wayland compositor.".into());
        }
        if self.manager.is_none() {
            if s.is_empty() {
                return Ok(());
            }
            let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
            let root = conn.setup().roots[screen].root;
            let conn = Arc::new(conn);
            self.manager = Some((conn.clone(), root));
            let ctx = self.ctx.clone();
            let pending = self.pending.clone();
            std::thread::spawn(move || {
                while let Ok(event) = conn.wait_for_event() {
                    if let Event::KeyPress(_) = event {
                        pending.store(true, Ordering::Release);
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                        ctx.request_repaint();
                    }
                }
            });
        }
        let (conn, root) = self.manager.as_ref().unwrap();
        let new = if s.is_empty() {
            None
        } else {
            let (sym, mods) = parse(s)?;
            let first = conn.setup().min_keycode;
            let mapping = conn
                .get_keyboard_mapping(first, conn.setup().max_keycode - first + 1)
                .map_err(|e| e.to_string())?
                .reply()
                .map_err(|e| e.to_string())?;
            let offset = mapping
                .keysyms
                .chunks(mapping.keysyms_per_keycode.max(1) as usize)
                .position(|row| row.contains(&sym))
                .ok_or("Key unavailable on this layout")?;
            Some((first + offset as u8, mods))
        };
        if self.active == new {
            return Ok(());
        }
        if let Some((key, mods)) = new {
            let masks = variants(mods);
            for (i, mask) in masks.iter().enumerate() {
                if conn
                    .grab_key(false, *root, *mask, key, GrabMode::ASYNC, GrabMode::ASYNC)
                    .map_err(|e| e.to_string())?
                    .check()
                    .is_err()
                {
                    for old in &masks[..i] {
                        let _ = conn.ungrab_key(key, *root, *old);
                    }
                    let _ = conn.flush();
                    return Err("Shortcut unavailable. Choose another combination.".into());
                }
            }
        }
        if let Some((key, mods)) = self.active {
            for mask in variants(mods) {
                let _ = conn.ungrab_key(key, *root, mask);
            }
        }
        self.active = new;
        conn.flush().map_err(|e| e.to_string())
    }
}
#[test]
fn shortcut_format() {
    assert_eq!(parse("Ctrl+Shift+Space").unwrap().0, 32);
    assert_eq!(parse("Alt+F1").unwrap().0, 0xffbe);
    assert!(parse("Q").is_err());
    assert!(parse("Alt+F25").is_err());
}
