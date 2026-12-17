//! One window per person on Linux and macOS. A second launch, such as a
//! compositor shortcut bound to `biteverything --quick`, hands its request
//! to the window already open and ends, rather than indexing all over again.
use eframe::egui::{Context, ViewportCommand};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn place() -> Option<PathBuf> {
    Some(crate::platform::cache()?.with_file_name("window.sock"))
}

/// The open window's listener, or `None` once the request went to it.
pub fn claim() -> Option<Option<UnixListener>> {
    let Some(path) = place() else {
        return Some(None);
    };
    let _ = std::fs::create_dir_all(path.parent()?);
    match UnixListener::bind(&path) {
        Ok(listener) => Some(Some(listener)),
        Err(_) => {
            if let Ok(mut open) = UnixStream::connect(&path) {
                let quick = std::env::args_os().any(|a| a == "--quick");
                let _ = open.set_write_timeout(Some(Duration::from_secs(2)));
                if open
                    .write_all(if quick { b"quick\n" } else { b"show\n" })
                    .is_ok()
                {
                    return None;
                }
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
