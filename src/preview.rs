//! A look at a file without opening it: a picture as one, a document as the
//! text in it, and anything else as the text it is.
use super::*;
use biteverything::documents::{self, Beginning};
#[cfg(any(windows, target_os = "linux"))]
use biteverything::photo::{self, Photo};
use std::{io::Read, sync::Weak};

/// How much text is shown, in bytes.
const MOST: usize = 16 << 10;
/// What the head and the edges of the dialog take of the window's height, and
/// the line below a picture.
const AROUND: f32 = 185.;
#[cfg(any(windows, target_os = "linux"))]
const CAPTION: f32 = 28.;
/// The widest for text, as longer lines are hard to follow.
const WIDE: f32 = 760.;

/// What there is to see of a file.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Seen {
    text: String,
    // From a document or the app, and so not in letters of one width.
    prose: bool,
    // Let go of with this.
    photo: Option<TextureHandle>,
}

impl<T: Into<String>> From<T> for Seen {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

impl Seen {
    fn prose(text: impl Into<String>) -> Self {
        Self {
            prose: true,
            ..text.into().into()
        }
    }
}

impl std::fmt::Debug for Seen {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:?}", self.text)
    }
}

/// Until something was found.
fn reading() -> Seen {
    Seen::prose("Reading…")
}

/// What was found in a file, before the window has it.
#[derive(Debug, PartialEq)]
enum Found {
    Text(String),
    Prose(String),
    #[cfg(any(windows, target_os = "linux"))]
    Photo(Photo, u64),
}

impl Found {
    /// Not for the window's thread, as a picture is worked on once more.
    fn seen(self, ctx: &Context) -> Seen {
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = ctx;
        match self {
            Self::Text(text) => text.into(),
            Self::Prose(text) => Seen::prose(text),
            #[cfg(any(windows, target_os = "linux"))]
            Self::Photo(photo, bytes) => {
                let [w, h] = photo.of;
                let text = format!("{w} × {h}   ·   {}", platform::bytes(bytes));
                let image = Arc::new(painted(photo));
                Seen {
                    photo: Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
                    ..text.into()
                }
            }
        }
    }
}

/// The picture as it is drawn. What can be seen through gets squares behind
/// it, as black or white drawings would not show on one of the themes.
#[cfg(any(windows, target_os = "linux"))]
fn painted(photo: Photo) -> ColorImage {
    let size = photo.size.map(|side| side as usize);
    let pixel = |(i, p): (usize, &[u8; 4])| {
        let &[r, g, b, a] = p;
        if a == 255 {
            return Color32::from_rgb(r, g, b);
        }
        let (x, y) = (i % size[0], i / size[0]);
        let behind = if (x / 12 + y / 12) % 2 == 0 { 255 } else { 204 };
        let mix =
            |c: u8| ((u32::from(c) * u32::from(a) + behind * (255 - u32::from(a))) / 255) as u8;
        Color32::from_rgb(mix(r), mix(g), mix(b))
    };
    let pixels = photo.rgba.as_chunks().0.iter().enumerate().map(pixel);
    ColorImage::new(size, pixels.collect())
}

/// The extension in lower case.
fn extension(path: &Path) -> String {
    let extension = path.extension().and_then(|x| x.to_str());
    extension.unwrap_or_default().to_ascii_lowercase()
}

/// Whether it is shown as a picture, or would be if that could be read.
fn pictured(path: &Path) -> bool {
    #[cfg(any(windows, target_os = "linux"))]
    return photo::known(&extension(path));
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = path;
        false
    }
}

/// The room a picture has in the dialog, and any other file its text.
fn room(screen: Vec2, picture: bool) -> Vec2 {
    let high = (screen.y - AROUND).max(80.);
    #[cfg(any(windows, target_os = "linux"))]
    if picture {
        let high = (high - CAPTION).max(60.);
        // Three to two, as most cameras have it.
        return vec2((high * 1.5).max(WIDE).min(screen.x - 80.), high);
    }
    let _ = picture;
    vec2(WIDE, high)
}

/// How wide the dialog is. With `steps` to other files it is so for all of
/// them, so that the buttons stay below the pointer.
pub(super) fn wide(screen: Vec2, path: &Path, steps: bool) -> f32 {
    room(screen, steps || pictured(path)).x
}

/// How the file at `path` looks or begins, or why that is not shown. None
/// where the system shows it in a window of its own. A picture is made to fit
/// in `room`, in pixels.
fn previewed(
    path: &Path,
    room: [u32; 2],
    stop: &dyn Fn() -> bool,
    online_only: impl Fn(&std::fs::Metadata) -> bool,
) -> Option<Found> {
    let none = "No preview available";
    let say = |text: String| Some(Found::Prose(text));
    // Kept until it is read, as an eject of its drive waits for that.
    let Some(pass) = biteverything::eject::pass(path) else {
        return say(none.into());
    };
    let meta = path.symlink_metadata();
    let sized = |m: &std::fs::Metadata, why| format!("{}   ·   {why}", platform::bytes(m.len()));
    let online = "This file is only online. Open it to download it.";
    if let Ok(m) = &meta
        && online_only(m)
    {
        // Reading it would download it.
        return say(sized(m, online));
    }
    #[cfg(target_os = "macos")]
    if let Ok(mut child) = std::process::Command::new("qlmanage")
        .arg("-p")
        .arg(path)
        .spawn()
    {
        std::thread::spawn(move || child.wait());
        return None;
    }
    if !meta.is_ok_and(|m| m.is_file()) {
        return say(none.into());
    }
    // Still the regular file looked at, not something put in its place.
    let Some((file, m)) = documents::open(path) else {
        return say(none.into());
    };
    if online_only(&m) {
        return say(sized(&m, online));
    }
    let extension = extension(path);
    #[cfg(any(windows, target_os = "linux"))]
    if photo::known(&extension) {
        let why = "No preview available for this picture";
        return Some(
            match photo::look(&photo::helper(), file, room, pass, stop) {
                Some(photo) => Found::Photo(photo, m.len()),
                None => Found::Prose(sized(&m, why)),
            },
        );
    }
    let _ = room;
    let more = |mut text: String, more| {
        if more {
            text.push_str("\n…");
        }
        text
    };
    let stop = || stop() || pass.leaving();
    match documents::beginning(&extension, &file, MOST, &stop) {
        Some(Beginning::Text(text, cut)) => return Some(Found::Prose(more(text, cut))),
        Some(Beginning::Empty) => return say(sized(&m, "There is no text in this document")),
        Some(Beginning::Unreadable) => {
            let why = "Could not read this document. It may be damaged or locked.";
            return say(sized(&m, why));
        }
        None => {}
    }
    let mut data = Vec::new();
    let read = file.take(MOST as u64 + 1).read_to_end(&mut data);
    if read.is_err() || data.contains(&0) {
        return say(sized(&m, none));
    }
    let cut = data.len() > MOST;
    if cut {
        data.truncate(MOST);
        data.truncate(documents::whole(&data).len());
    }
    let text = String::from_utf8_lossy(&data).into_owned();
    Some(Found::Text(more(text, cut)))
}

impl App {
    /// Show what a file holds. It is read away from the window, as a disk that
    /// sleeps or has gone can take long to answer.
    pub fn preview(&mut self, ctx: &Context, path: PathBuf) {
        self.preview_next = None;
        let room = room(ctx.screen_rect().size(), pictured(&path)) * ctx.pixels_per_point();
        let room = [room.x, room.y].map(|side| side.max(1.) as u32);
        // Whatever is still being read for one before is given up.
        self.preview_wanted = Arc::default();
        let wanted = Arc::downgrade(&self.preview_wanted);
        // While a drive does not answer, those given up still wait for it.
        let Some(turn) = self.preview_turns.take(&path) else {
            self.previewing = None;
            self.preview_next = Some(path.clone());
            self.dialog = Some(Dialog::Preview(path, reading()));
            return;
        };
        let (send, seen) = mpsc::channel();
        let (file, shown) = (path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let stop = || Weak::strong_count(&wanted) == 0;
            let found = previewed(&file, room, &stop, biteverything::online_only);
            // The next may be waiting for it.
            drop(turn);
            if !stop() {
                let _ = send.send(found.map(|found| found.seen(&shown)));
            }
            shown.request_repaint();
        });
        // Most files are read before the window is drawn.
        let early = seen.recv_timeout(WAIT);
        self.previewing = early.is_err().then_some(seen);
        if let Some(seen) = early.unwrap_or_else(|_| Some(reading())) {
            self.dialog = Some(Dialog::Preview(path, seen));
        }
    }

    /// Take in what was found in the file being previewed, if someone still
    /// waits for it.
    pub(super) fn hear_preview(&mut self, ctx: &Context) {
        if let Some(path) = self.preview_next.take() {
            let shown = matches!(&self.dialog, Some(Dialog::Preview(p, _)) if *p == path);
            if shown {
                self.preview(ctx, path);
            }
        }
        let Some(waiting) = &self.previewing else {
            return;
        };
        let Some(Dialog::Preview(_, shown)) = &mut self.dialog else {
            self.previewing = None;
            self.preview_wanted = Arc::default();
            return;
        };
        let seen = match waiting.try_recv() {
            Ok(seen) => seen,
            Err(mpsc::TryRecvError::Empty) => return,
            // What read it failed.
            Err(mpsc::TryRecvError::Disconnected) => Some(Seen::prose("No preview available")),
        };
        self.previewing = None;
        match seen {
            Some(seen) => *shown = seen,
            None => self.dialog = None,
        }
    }

    /// Whether this is a preview of the row the arrow keys are at, with others
    /// to go on to.
    pub(super) fn has_steps(&self, dialog: &Dialog) -> bool {
        let Dialog::Preview(path, _) = dialog else {
            return false;
        };
        let rows = self.results.hits.len();
        if self.disk.is_some() || self.selected >= rows {
            return false;
        }
        if self.results.path(self.selected) == *path {
            return rows > 1;
        }
        // The list changed behind it: the file has gone, or it was the first
        // without being picked and is so no more.
        !self.selection.chosen()
            || self.selection.is_empty() && self.results.position(path).is_none()
    }

    /// Preview the row below or above.
    pub(super) fn preview_next(&mut self, ctx: &Context, down: bool) {
        let Some(Dialog::Preview(shown, _)) = &self.dialog else {
            return;
        };
        let shown = shown.clone();
        let mut delta = if down { 1 } else { -1 };
        if !self.selection.chosen() {
            match self.results.position(&shown) {
                Some(row) => self.selected = row,
                None => delta = 0,
            }
        }
        self.step(delta, false);
        // By its path, as the row of one that has gone is that of the next.
        let next = self.results.path(self.selected);
        if next != shown {
            self.show_row(ctx);
            self.preview(ctx, next);
        }
    }
}

/// After a picture was looked at, give back the few megabytes it took, which
/// are free once the window has been drawn without it.
pub(super) fn closed(seen: &Seen) {
    if seen.photo.is_some() {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            biteverything::hand_back();
        });
    }
}

/// The buttons that go to the file below and above, from the right. Whether
/// one was pressed, and if it is the one for below.
pub(super) fn step_buttons(ui: &mut Ui) -> Option<bool> {
    let mut step = None;
    for (icon, tip, down) in [
        (Icon::Down, "Next file", true),
        (Icon::Up, "Previous file", false),
    ] {
        let r = ui.allocate_space(vec2(28., 28.)).1;
        if icon_button(ui, r, icon, tip).clicked() {
            step = Some(down);
        }
    }
    step
}

/// The same for the keys. Up and down scroll where there is text to read.
pub(super) fn step_keys(ui: &Ui, path: &Path) -> Option<bool> {
    let key = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let (next, before) = (key(Key::ArrowRight), key(Key::ArrowLeft));
    let photo = pictured(path);
    let next = next || photo && key(Key::ArrowDown);
    let before = before || photo && key(Key::ArrowUp);
    (next != before).then_some(next)
}

pub(super) fn show(ui: &mut Ui, path: &Path, seen: &Seen) {
    ui.label(path.display().to_string());
    ui.separator();
    let screen = ui.ctx().screen_rect().size();
    if let Some(photo) = &seen.photo {
        // One no larger than the place for it is shown as it is.
        let room = vec2(ui.available_width(), room(screen, true).y);
        let of = photo.size_vec2();
        let size = of * (room / of).min_elem().min(1.);
        let (place, resp) = ui.allocate_exact_size(room, Sense::hover());
        let at = Rect::from_center_size(place.center(), size);
        let whole = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
        ui.painter().image(photo.id(), at, whole, Color32::WHITE);
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "Picture"));
        ui.vertical_centered(|ui| ui.label(RichText::new(&seen.text).color(muted())));
        return;
    }
    let high = (screen.y - AROUND).max(80.);
    // As high for a short text, so that the buttons stay where they are.
    ScrollArea::vertical()
        .auto_shrink([true, false])
        .max_height(high)
        .min_scrolled_height(high)
        .show(ui, |ui| {
            dialogs::scroll_keys(ui);
            // Room for the scroll bar.
            ui.set_width(ui.available_width() - 18.);
            let text = RichText::new(&seen.text);
            let text = if seen.prose { text } else { text.monospace() };
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(WIDE));
                ui.add(Label::new(text).wrap());
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(found: Option<Found>) -> String {
        match found {
            Some(Found::Text(text) | Found::Prose(text)) => text,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_file_that_is_only_online_is_not_read_for_a_preview() {
        let file = std::env::temp_dir().join(format!("bit-preview-{}.txt", std::process::id()));
        std::fs::write(&file, "secret").unwrap();
        let look = |online: &dyn Fn(&std::fs::Metadata) -> bool| {
            text(previewed(&file, [9; 2], &|| false, online))
        };
        let told = look(&|_| true);
        assert!(told.contains("only online") && !told.contains("secret"));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(look(&|_| false), "secret");
        // As Windows marks a file that is kept elsewhere.
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            let name: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
            // The name is NUL terminated and outlives the call.
            assert!(unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_OFFLINE) } != 0);
            let told = look(&biteverything::online_only);
            assert!(told.contains("only online"), "{told}");
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_document_is_previewed_by_its_text_and_nothing_trips_it_up() {
        let folder = std::env::temp_dir().join(format!("bit-previews-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let look = |name: &str, data: &[u8]| {
            let file = folder.join(name);
            std::fs::write(&file, data).unwrap();
            previewed(&file, [9; 2], &|| false, |_| false)
        };
        let rtf = b"{\\rtf1 Dear Ana}";
        assert_eq!(look("a.RTF", rtf), Some(Found::Prose("Dear Ana".into())));
        let told = text(look("b.pdf", b"%PDF-1.4 and no more"));
        assert!(!told.contains("PDF") && told.starts_with("20 B"), "{told}");
        assert!(text(look("c.bin", b"a\0b")).contains("No preview"));
        // This test is no helper, and what is no picture has none either.
        assert!(text(look("d.jpg", b"text")).contains("No preview"));
        // Cut between letters.
        let long = "é".repeat(MOST);
        let told = text(look("e.txt", format!("a{long}").as_bytes()));
        assert!(told.ends_with("é\n…") && !told.contains('\u{fffd}'));
        let told = text(previewed(&folder, [9; 2], &|| false, |_| false));
        assert_eq!(told, "No preview available");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
