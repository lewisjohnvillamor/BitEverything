//! Put files themselves on the clipboard, so that the file manager pastes
//! them. Text goes there through egui, which has no say in files.
use std::path::PathBuf;

/// Whether cutting is offered: pasting in the file manager then moves the
/// files. Finder has no such thing, and on Wayland the program that sets the
/// clipboard can say only one thing about it.
pub fn can_cut() -> bool {
    #[cfg(target_os = "linux")]
    return !wayland();
    #[cfg(not(target_os = "linux"))]
    cfg!(windows)
}

/// Offer `paths` to paste, to be moved rather than copied with `cut`.
pub fn files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    system::files(paths, cut)
}

#[cfg(target_os = "linux")]
fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("WAYLAND_SOCKET").is_some()
}

#[cfg(target_os = "linux")]
mod system {
    use crate::platform::file_uri;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
    };
    use x11rb::{
        COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE,
        connection::{Connection, RequestConnection},
        errors::ReplyOrIdError,
        protocol::{
            Event,
            xproto::{
                AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
                SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
            },
        },
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
    };

    pub fn files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
        if super::wayland() {
            return wl_copy(paths);
        }
        static OFFER: Mutex<Option<Offer>> = Mutex::new(None);
        let mut offer = OFFER.lock().unwrap();
        // A connection of its own, kept while the app runs: on X11 whoever
        // copied something hands it over when it is pasted.
        if offer.is_none() {
            let new = Offer::new().map_err(|e| format!("The clipboard did not answer. {e}"))?;
            *offer = Some(new);
        }
        let done = offer.as_ref().unwrap().set(forms(paths, cut));
        if done.is_err() {
            *offer = None;
        }
        done
    }

    /// What to paste, in each of the forms programs ask for.
    pub(super) fn forms(paths: &[PathBuf], cut: bool) -> Vec<(&'static str, Vec<u8>)> {
        let uris: Vec<String> = paths.iter().map(|p| file_uri(p)).collect();
        let verb = if cut { "cut" } else { "copy" };
        let list = format!("{}\r\n", uris.join("\r\n")).into_bytes();
        let marked = format!("{verb}\n{}", uris.join("\n")).into_bytes();
        let text = crate::actions::lines(paths).into_bytes();
        let mut forms = vec![
            // Files, Nemo, Thunar and PCManFM, then Caja.
            ("x-special/gnome-copied-files", marked.clone()),
            ("x-special/mate-copied-files", marked),
            // Dolphin and most others.
            ("text/uri-list", list),
            // Editors and terminals get the paths.
            ("UTF8_STRING", text.clone()),
            ("text/plain;charset=utf-8", text),
        ];
        if cut {
            forms.push(("application/x-kde-cutselection", b"1".to_vec()));
        }
        forms
    }

    type Forms = Arc<Mutex<Vec<(u32, Vec<u8>)>>>;

    struct Offer {
        conn: Arc<RustConnection>,
        window: u32,
        clipboard: u32,
        forms: Forms,
    }

    impl Offer {
        fn new() -> Result<Self, ReplyOrIdError> {
            let (conn, screen) = x11rb::connect(None).map_err(|_| {
                ReplyOrIdError::ConnectionError(x11rb::errors::ConnectionError::UnknownError)
            })?;
            let conn = Arc::new(conn);
            let window = conn.generate_id()?;
            // Never shown. It only stands for the owner of the clipboard.
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                conn.setup().roots[screen].root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                COPY_FROM_PARENT,
                &CreateWindowAux::new(),
            )?
            .check()?;
            let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
            let targets = conn.intern_atom(false, b"TARGETS")?.reply()?.atom;
            let forms = Forms::default();
            let (served, held) = (conn.clone(), forms.clone());
            // Asleep until someone pastes or copies.
            std::thread::spawn(move || {
                while let Ok(event) = served.wait_for_event() {
                    match event {
                        Event::SelectionRequest(ask) => {
                            if answer(&served, &ask, targets, &held.lock().unwrap()).is_err() {
                                break;
                            }
                        }
                        // Something else was copied since.
                        Event::SelectionClear(_) => held.lock().unwrap().clear(),
                        _ => {}
                    }
                }
            });
            Ok(Self {
                conn,
                window,
                clipboard,
                forms,
            })
        }

        fn set(&self, forms: Vec<(&'static str, Vec<u8>)>) -> Result<(), String> {
            let all = |e: String| format!("The clipboard did not answer. {e}");
            // One answer is one message to the X server, which takes a few
            // megabytes at most. Longer ones would need a way of handing
            // over in parts that few file managers get right.
            let most = self.conn.maximum_request_bytes().saturating_sub(1024);
            if forms.iter().any(|(_, data)| data.len() > most) {
                return Err("That is too many files to copy at once.".into());
            }
            let set = || -> Result<bool, ReplyOrIdError> {
                let mut known = Vec::with_capacity(forms.len());
                for (name, data) in forms {
                    let atom = self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
                    known.push((atom, data));
                }
                *self.forms.lock().unwrap() = known;
                self.conn
                    .set_selection_owner(self.window, self.clipboard, CURRENT_TIME)?
                    .check()?;
                let owner = self
                    .conn
                    .get_selection_owner(self.clipboard)?
                    .reply()?
                    .owner;
                Ok(owner == self.window)
            };
            match set() {
                Ok(true) => Ok(()),
                Ok(false) => Err(all("Another program holds it.".into())),
                Err(e) => Err(all(e.to_string())),
            }
        }
    }

    /// Hand over what was asked for, or say that there is none.
    fn answer(
        conn: &RustConnection,
        ask: &SelectionRequestEvent,
        targets: u32,
        forms: &[(u32, Vec<u8>)],
    ) -> Result<(), ReplyOrIdError> {
        // Programs from before 1994 name no property and mean the target.
        let property = if ask.property == NONE {
            ask.target
        } else {
            ask.property
        };
        let put = if ask.target == targets {
            let mut list = vec![targets];
            list.extend(forms.iter().map(|f| f.0));
            conn.change_property32(
                PropMode::REPLACE,
                ask.requestor,
                property,
                AtomEnum::ATOM,
                &list,
            )?
            .check()
            .is_ok()
        } else if let Some((kind, data)) = forms.iter().find(|f| f.0 == ask.target) {
            conn.change_property8(PropMode::REPLACE, ask.requestor, property, *kind, data)?
                .check()
                .is_ok()
        } else {
            false
        };
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: ask.time,
            requestor: ask.requestor,
            selection: ask.selection,
            target: ask.target,
            property: if put { property } else { NONE },
        };
        conn.send_event(false, ask.requestor, EventMask::NO_EVENT, event)?;
        conn.flush()?;
        Ok(())
    }

    /// Only the window with the keyboard may set the clipboard on Wayland,
    /// and winit does not let a program use that right for files. wl-copy,
    /// of the wl-clipboard package, does it on its own.
    fn wl_copy(paths: &[PathBuf]) -> Result<(), String> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        if biteverything::share::flatpak().is_some() {
            return Err("The Flatpak version cannot copy files on Wayland.".into());
        }
        let mut child = Command::new("wl-copy")
            .args(["--type", "text/uri-list"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Install wl-clipboard to copy files on Wayland.".to_owned())?;
        let list = forms(paths, false)
            .into_iter()
            .find(|f| f.0 == "text/uri-list")
            .map(|f| f.1)
            .unwrap_or_default();
        let sent = child.stdin.take().map(|mut pipe| pipe.write_all(&list));
        // It leaves a copy of itself behind to hand the files over and ends.
        std::thread::spawn(move || child.wait());
        match sent {
            Some(Ok(())) => Ok(()),
            _ => Err("wl-copy did not take the files.".into()),
        }
    }
}

/// NSPasteboard with the address of each file, which Finder pastes.
#[cfg(target_os = "macos")]
mod system {
    use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
    use std::{ffi::CString, os::unix::ffi::OsStrExt, path::PathBuf, ptr::null_mut};

    pub fn files(paths: &[PathBuf], _cut: bool) -> Result<(), String> {
        // Called on the main thread. Every object is the system's or
        // released with the pool, and each path outlives the call it is in.
        let taken = autoreleasepool(|_| unsafe {
            let list: *mut AnyObject = msg_send![class!(NSMutableArray), array];
            for path in paths {
                let folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
                let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
                    continue;
                };
                let url: *mut AnyObject = msg_send![
                    class!(NSURL),
                    fileURLWithFileSystemRepresentation: text.as_ptr(),
                    isDirectory: folder,
                    relativeToURL: null_mut::<AnyObject>()
                ];
                if !url.is_null() {
                    let _: () = msg_send![list, addObject: url];
                }
            }
            let board: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
            if board.is_null() {
                return false;
            }
            let _: isize = msg_send![board, clearContents];
            let taken: bool = msg_send![board, writeObjects: list];
            taken
        });
        if taken {
            Ok(())
        } else {
            Err("The clipboard did not take the files.".into())
        }
    }
}

/// CF_HDROP, a list of paths, and beside it whether to copy or move them.
#[cfg(windows)]
mod system {
    use std::{os::windows::ffi::OsStrExt, path::PathBuf};
    use windows_sys::{
        Win32::{
            Foundation::GlobalFree,
            System::{DataExchange::*, Memory::*},
        },
        core::w,
    };

    pub(super) const CF_HDROP: u32 = 15;

    /// A DROPFILES header, 20 bytes: where the names begin, a point and a
    /// flag not used here, and that the names are UTF-16. Then each name
    /// with a NUL, and one more NUL at the end.
    pub(super) fn list(paths: &[PathBuf]) -> Vec<u8> {
        let mut all: Vec<u8> = [20_u32, 0, 0, 0, 1]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        for path in paths {
            all.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
            all.extend([0, 0]);
        }
        all.extend([0, 0]);
        all
    }

    /// Give `data` to the open clipboard.
    unsafe fn give(kind: u32, data: &[u8]) -> bool {
        // The clipboard takes memory of this sort and frees it. It is ours
        // to free only when it was not taken. The copy stays inside the
        // block, which is as long as the data.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, data.len());
            if block.is_null() {
                return false;
            }
            let at = GlobalLock(block);
            if at.is_null() {
                GlobalFree(block);
                return false;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), at.cast(), data.len());
            GlobalUnlock(block);
            if SetClipboardData(kind, block).is_null() {
                GlobalFree(block);
                return false;
            }
        }
        true
    }

    pub fn files(paths: &[PathBuf], cut: bool) -> Result<(), String> {
        // 1 is DROPEFFECT_COPY and 2 DROPEFFECT_MOVE.
        let effect = if cut { 2_u32 } else { 1 };
        let list = list(paths);
        // The window owns the clipboard while it is open, which SetClipboardData
        // asks for. Another program may have it for a moment, so it is tried
        // a few times.
        let window = crate::tray::window();
        let opened = (0..10).any(|_| {
            let open = unsafe { OpenClipboard(window) } != 0;
            if !open {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            open
        });
        if !opened {
            return Err("Another program is using the clipboard. Try again.".into());
        }
        // Opened above and closed here whatever happens between.
        let given = unsafe {
            let given = EmptyClipboard() != 0 && {
                let kind = RegisterClipboardFormatW(w!("Preferred DropEffect"));
                give(CF_HDROP, &list) && (kind != 0 && give(kind, &effect.to_le_bytes()) || !cut)
            };
            // Files without the word that they are to be moved would be
            // copied, which is not what was asked for.
            if !given {
                EmptyClipboard();
            }
            CloseClipboard();
            given
        };
        if given {
            Ok(())
        } else {
            Err("The clipboard did not take the files.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "macos"))]
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn files_are_offered_in_the_forms_file_managers_read() {
        let paths = [PathBuf::from("/a b/é.txt"), PathBuf::from("/c")];
        let of = |cut| {
            system::forms(&paths, cut)
                .into_iter()
                .map(|(name, data)| (name, String::from_utf8(data).unwrap()))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let copied = of(false);
        assert_eq!(
            copied["x-special/gnome-copied-files"],
            "copy\nfile:///a%20b/%C3%A9.txt\nfile:///c"
        );
        assert_eq!(
            copied["text/uri-list"],
            "file:///a%20b/%C3%A9.txt\r\nfile:///c\r\n"
        );
        assert_eq!(copied["UTF8_STRING"], "/a b/é.txt\n/c");
        assert!(!copied.contains_key("application/x-kde-cutselection"));
        let cut = of(true);
        assert!(cut["x-special/gnome-copied-files"].starts_with("cut\n"));
        assert_eq!(cut["application/x-kde-cutselection"], "1");
    }

    #[cfg(windows)]
    #[test]
    fn copied_files_are_read_back_from_the_clipboard() {
        use windows_sys::Win32::{System::DataExchange::*, UI::Shell::DragQueryFileW};
        // No window of another test comes or goes meanwhile.
        let _shown = crate::tray::SHOWN.read().unwrap_or_else(|e| e.into_inner());
        let paths = [PathBuf::from("C:\\a b\\é.txt"), PathBuf::from("D:\\")];
        let list = system::list(&paths);
        // Two names, a NUL each and one more, after the header.
        assert_eq!(list.len(), 20 + 2 * (12 + 1 + 3 + 1 + 1));
        assert!(list.ends_with(&[0; 4]));
        if let Err(e) = files(&paths, true) {
            println!("Clipboard: not available here, {e}");
            return;
        }
        // Closed again before anything is asserted. The name is copied into
        // a buffer whose length is given.
        let (count, first) = unsafe {
            assert_ne!(OpenClipboard(std::ptr::null_mut()), 0);
            let held = GetClipboardData(system::CF_HDROP);
            let count = DragQueryFileW(held, u32::MAX, std::ptr::null_mut(), 0);
            let mut name = [0_u16; 64];
            let n = DragQueryFileW(held, 0, name.as_mut_ptr(), 64) as usize;
            CloseClipboard();
            (count, String::from_utf16_lossy(&name[..n]))
        };
        assert_eq!(count, 2);
        assert_eq!(first, "C:\\a b\\é.txt");
        println!("Clipboard: read back {count} files");
    }
}
