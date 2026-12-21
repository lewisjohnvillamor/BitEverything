//! One window per person on Linux and macOS. A second launch, such as a
//! compositor shortcut bound to `biteverything --quick`, hands its request
//! to the window already open and ends, rather than indexing all over again.
use eframe::egui::{Context, ViewportCommand};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// The socket, in the session's runtime folder where there is one and
/// beside the index otherwise.
fn place() -> Option<PathBuf> {
    match biteverything::share::runtime() {
        Some(dir) => Some(dir.join("window.sock")),
        None => legacy(),
    }
}

/// Where versions before the runtime folder kept the socket.
fn legacy() -> Option<PathBuf> {
    Some(crate::platform::cache()?.with_file_name("window.sock"))
}

/// Pass this launch's request to the window listening at `path`.
fn hand_off(path: &Path) -> bool {
    let Ok(mut open) = UnixStream::connect(path) else {
        return false;
    };
    let quick = std::env::args_os().any(|a| a == "--quick");
    let _ = open.set_write_timeout(Some(Duration::from_secs(2)));
    open.write_all(if quick { b"quick\n" } else { b"show\n" })
        .is_ok()
}

/// The open window's listener, or `None` once the request went to it.
pub fn claim() -> Option<Option<UnixListener>> {
    let Some(path) = place() else {
        return Some(None);
    };
    let _ = std::fs::create_dir_all(path.parent()?);
    match UnixListener::bind(&path) {
        Ok(listener) => {
            // A window of an earlier version may still be open and
            // listening at the old place, as during an upgrade.
            if let Some(old) = legacy().filter(|old| *old != path)
                && hand_off(&old)
            {
                drop(listener);
                let _ = std::fs::remove_file(&path);
                return None;
            }
            Some(Some(listener))
        }
        Err(_) => {
            if hand_off(&path) {
                return None;
            }
            // Left behind by a window that has closed.
            let _ = std::fs::remove_file(&path);
            Some(UnixListener::bind(&path).ok())
        }
    }
}

/// Answer later launches. Returns the flag a request for the quick panel sets.
pub fn serve(listener: UnixListener, ctx: Context) -> Arc<AtomicBool> {
    let quick = Arc::new(AtomicBool::new(false));
    let flag = quick.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_err() {
                continue;
            }
            if line.trim() == "quick" {
                flag.store(true, Ordering::Release);
            }
            crate::HIDDEN.store(false, Ordering::Release);
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.request_repaint();
        }
    });
    quick
}

/// Let the next launch open a window of its own.
pub fn release() {
    if let Some(path) = place() {
        let _ = std::fs::remove_file(path);
    }
}
