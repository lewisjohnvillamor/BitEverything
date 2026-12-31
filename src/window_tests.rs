//! The window itself, drawn to nowhere and given keys, over an index of the
//! test's own. The files are named as programs, which a key asks about rather
//! than open.
use super::*;
use crate::trash::MOVE_TO_TRASH;
use biteverything::index::{Directory, Snapshot};
use eframe::App as _;

struct Desk {
    ctx: Context,
    app: App,
    folder: PathBuf,
    names: Vec<String>,
    size: Vec2,
    minimized: bool,
    maximized: bool,
    // What the last frame asked of the window.
    asked: Vec<ViewportCommand>,
    // No other test hides a window meanwhile.
    #[cfg(windows)]
    _shown: std::sync::RwLockReadGuard<'static, ()>,
}

impl Desk {
    fn new(tag: &str, names: &[&str]) -> Self {
        #[cfg(windows)]
        let shown = tray::SHOWN.read().unwrap_or_else(|e| e.into_inner());
        // Windows and macOS keep the temporary folder where programs keep files,
        // which are listed after those of a person.
        let place = match cfg!(any(windows, target_os = "macos")) {
            true => std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
            false => std::env::temp_dir(),
        };
        let folder = place.join(format!("bit-desk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let ctx = Context::default();
        let window = Arc::new(OnceLock::new());
        let early = Early {
            config: Settings {
                roots: vec![folder.clone()],
                hidden: false,
                excluded: vec![],
            },
            prefs: preferences::Preferences {
                hotkey: String::new(),
                // Nothing opened is counted, as that is written down.
                offers: offer::RUNS,
                recent_searches: false,
                ..Default::default()
            },
            unread: None,
            window: window.clone(),
            worker: Worker::bare(window),
            album: Arc::default(),
            #[cfg(not(windows))]
            fonts: std::thread::spawn(Vec::new),
        };
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut desk = Self {
            app: App::new(&cc, &IconData::default(), None, early),
            ctx,
            folder,
            names: names.iter().map(|n| n.to_string()).collect(),
            size: vec2(1080., 720.),
            minimized: false,
            maximized: false,
            asked: vec![],
            #[cfg(windows)]
            _shown: shown,
        };
        for name in names {
            std::fs::write(desk.folder.join(name), "1").unwrap();
        }
        desk.index();
        desk.until(|app| !app.waiting && app.results.total == names.len());
        desk
    }

    // Tell the window of the files as they are now.
    fn index(&mut self) {
        let mut dir = Directory::new(Arc::from(&*self.folder));
        for name in &self.names {
            dir.push(name, false, 1, 1);
        }
        self.app
            .worker
            .index(Arc::new(Snapshot::from_dirs(vec![dir])));
    }

    fn frame(&mut self, events: Vec<Event>) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        let viewport = input.viewports.entry(input.viewport_id).or_default();
        viewport.minimized = Some(self.minimized);
        viewport.maximized = Some(self.maximized);
        let app = &mut self.app;
        let mut out = self.ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest());
        });
        let window = out.viewport_output.remove(&ViewportId::ROOT);
        self.asked = window.map(|w| w.commands).unwrap_or_default();
    }

    // What a screen reader is told of what has this text.
    fn told(&mut self, text: &str) -> Option<accesskit::Node> {
        self.node(|n| n.label().or(n.value()) == Some(text))
    }

    // The same by what is told of it beside its name.
    fn described(&mut self, about: &str) -> Option<accesskit::Node> {
        self.node(|n| n.description() == Some(about))
    }

    fn node(&mut self, is: impl Fn(&accesskit::Node) -> bool) -> Option<accesskit::Node> {
        self.ctx.enable_accesskit();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            ..Default::default()
        };
        let app = &mut self.app;
        let shown = self.ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest());
        });
        let tree = shown.platform_output.accesskit_update.unwrap();
        let mut nodes = tree.nodes.into_iter().map(|n| n.1);
        nodes.find(is)
    }

    // Where a button or a message with this text is, if it is on screen.
    fn find(&mut self, text: &str) -> Option<Pos2> {
        let r = self.told(text)?.bounds().unwrap();
        Some(pos2((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.))
    }

    // The same once it moves no more: a panel takes a few frames to be measured.
    fn still(&mut self, text: &str) -> Pos2 {
        let mut last = None;
        for _ in 0..50 {
            self.frame(vec![]);
            let at = self.find(text);
            if let Some(there) = at.filter(|_| at == last) {
                return there;
            }
            last = at;
        }
        panic!("{text} does not come to rest: {last:?}");
    }

    fn until(&mut self, done: impl Fn(&App) -> bool) {
        let begun = Instant::now();
        while !done(&self.app) {
            assert!(
                begun.elapsed() < Duration::from_secs(20),
                "it never came: {:?}, {} rows",
                self.app.query.text,
                self.app.results.total
            );
            std::thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }

    // All that a frame paints, the topmost last.
    fn shapes(&mut self) -> Vec<Shape> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            ..Default::default()
        };
        let app = &mut self.app;
        let shown = self.ctx.run(input, |ctx| {
            app.update(ctx, &mut eframe::Frame::_new_kittest());
        });
        shown.shapes.into_iter().map(|s| s.shape).collect()
    }

    // Where words are painted that need not be told of, the topmost if several are.
    fn painted(&mut self, text: &str) -> Option<Rect> {
        self.shapes().iter().rev().find_map(|s| match s {
            Shape::Text(t) if t.galley.text() == text => Some(s.visual_bounding_rect()),
            _ => None,
        })
    }

    fn press(&mut self, key: Key) {
        self.frame(vec![stroke(key)]);
        self.frame(vec![lift(key)]);
    }

    fn click(&mut self, at: Pos2) {
        self.click_with(PointerButton::Primary, at);
    }

    fn click_with(&mut self, button: PointerButton, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    fn row(&self, i: usize) -> Pos2 {
        let top = self.app.table_top() + (i as f32 + 0.5) * TABLE_ROW;
        pos2(400., top - self.app.offset)
    }

    // The new name typed over the old in the box, and Enter.
    fn call_it(&mut self, stem: &str) {
        self.frame(vec![Event::Text(stem.into())]);
        self.press(Key::Enter);
    }

    fn targets(&self) -> Vec<String> {
        let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        self.app.targets().iter().map(name).collect()
    }

    fn asked(&self) -> Option<&Path> {
        match &self.app.dialog {
            Some(Dialog::Open(paths)) => Some(&paths[0]),
            _ => None,
        }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn lift(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn stroke(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn a_renamed_top_row_stays_the_one_picked_and_is_then_let_go() {
    let mut desk = Desk::new("top", &["a old.sh", "b.sh", "c.sh", "d.sh"]);
    desk.app.query.sort = Sort::Name;
    desk.app.query.descending = false;
    desk.frame(vec![]);
    desk.until(|app| !app.waiting);
    assert_eq!(desk.targets(), ["a old.sh"]);
    desk.press(Key::F2);
    desk.call_it("zz");
    // A slow disk is not waited for by the window.
    desk.until(|app| app.renamed.is_some());
    assert!(desk.folder.join("zz.sh").exists());
    desk.names[0] = "zz.sh".into();
    desk.index();
    desk.until(|app| app.results.path(3).ends_with("zz.sh"));
    // Not the row that is first now.
    assert_eq!(desk.targets(), ["zz.sh"]);
    // Another picked and gone does not bring the renamed one back.
    desk.click(desk.row(1));
    assert_eq!(desk.targets(), ["c.sh"]);
    desk.names.retain(|n| n != "c.sh");
    desk.index();
    desk.until(|app| app.results.total == 3);
    assert_eq!(desk.targets(), [""; 0]);
}

#[test]
fn enter_right_after_the_last_letter_is_for_what_was_typed() {
    let mut desk = Desk::new("enter", &["invoice.sh", "zebra.sh"]);
    desk.frame(vec![Event::Text("zebra".into())]);
    desk.until(|app| !app.waiting && app.results.total == 1);
    let select = Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    desk.frame(vec![
        select.clone(),
        Event::Text("invoice".into()),
        stroke(Key::Enter),
    ]);
    desk.until(|app| app.dialog.is_some());
    assert!(desk.asked().unwrap().ends_with("invoice.sh"));
    // A later key means something else, and long after no file opens.
    let now = Instant::now();
    let long_ago = now.checked_sub(HOLD * 2).unwrap_or(now);
    for (at, events) in [(now, vec![stroke(Key::Home)]), (long_ago, vec![])] {
        desk.app.dialog = None;
        desk.app.held_back = Some((Action::Open, at));
        desk.frame(events);
        assert!(desk.app.dialog.is_none());
    }
}

#[test]
fn enter_right_after_an_arrow_is_for_its_row() {
    let mut desk = Desk::new("arrow", &["a.sh", "b.sh"]);
    let second = desk.app.results.path(1);
    desk.frame(vec![stroke(Key::ArrowDown), stroke(Key::Enter)]);
    assert_eq!(desk.asked(), Some(&*second));
}

#[test]
fn a_name_being_typed_goes_with_its_row() {
    let names: Vec<_> = (0..60).map(|n| format!("hen{n:02}.sh")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut desk = Desk::new("scrolled", &names);
    let old = desk.app.results.path(2);
    desk.click(desk.row(2));
    desk.press(Key::F2);
    desk.frame(vec![Event::Text("half".into())]);
    assert!(desk.app.renaming.is_some());
    desk.app.scroll = Some(1200.);
    for _ in 0..4 {
        desk.frame(vec![]);
    }
    assert!(desk.app.renaming.is_none());
    // The keys are the list's again, and nothing was renamed.
    desk.click(desk.row(39));
    desk.app.scroll = Some(0.);
    desk.frame(vec![]);
    desk.click(desk.row(5));
    assert!(old.exists() && !desk.folder.join("half.sh").exists());
    desk.press(Key::Delete);
    assert!(matches!(desk.app.dialog, Some(Dialog::Trash(..))));
}

#[test]
fn settings_fit_the_narrowest_window_with_large_text() {
    let mut desk = Desk::new("large", &["a.sh"]);
    desk.size = place::SMALLEST / 1.4;
    let ctx = desk.ctx.clone();
    desk.app.settings(&ctx);
    for _ in 0..3 {
        desk.frame(vec![]);
    }
    let id = Id::new("dialog").with(std::mem::discriminant(&Dialog::Settings));
    let place = ctx.memory(|m| m.area_rect(id)).unwrap();
    assert!(
        place.left() >= 0. && place.right() <= desk.size.x,
        "{place}"
    );
}

#[test]
fn the_search_tips_are_as_wide_as_they_are_set_to() {
    let mut desk = Desk::new("tips", &["a.sh"]);
    let id = Id::new("dialog").with(std::mem::discriminant(&Dialog::Help));
    for size in [desk.size, place::SMALLEST / 1.4] {
        desk.size = size;
        desk.app.dialog = Some(Dialog::Help);
        for _ in 0..3 {
            desk.frame(vec![]);
        }
        let place = desk.ctx.memory(|m| m.area_rect(id)).unwrap();
        // The edges beside what is in it.
        let wide = 450_f32.min(size.x - 80.) + 50.;
        assert!((place.width() - wide).abs() < 1.5, "{place} for {wide}");
        let close = desk.told("Close").unwrap().bounds().unwrap();
        assert!(place.right() - (close.x1 as f32) < 30., "{place} {close:?}");
    }
}

#[test]
fn quick_search_shows_a_file_as_the_list_does() {
    let mut desk = Desk::new("homely", &["a.pdf"]);
    desk.app.home = desk.folder.parent().map(Path::to_owned);
    let folder = desk.folder.file_name().unwrap().to_str().unwrap();
    let short = Path::new("~").join(folder).display().to_string();
    for quick in [false, true] {
        desk.app.quick = quick;
        desk.frame(vec![]);
        assert!(desk.painted(&short).is_some(), "quick: {quick}");
        // The band on the icon of a PDF.
        let red = rgb(0xe94b4e);
        let band = |s: &Shape| matches!(s, Shape::Rect(r) if r.fill == red);
        assert!(desk.shapes().iter().any(band), "quick: {quick}");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn ctrl_q_quits() {
    let mut desk = Desk::new("quit", &["a.sh"]);
    let ctx = desk.ctx.clone();
    // Also from the dialogs that tell of it, and while a name is typed.
    for place in ["list", "settings", "help", "name"] {
        desk.app.dialog = None;
        match place {
            "settings" => desk.app.settings(&ctx),
            "help" => desk.app.dialog = Some(Dialog::Help),
            "name" => {
                desk.click(desk.row(0));
                desk.press(Key::F2);
                assert!(desk.app.renaming.is_some());
            }
            _ => {}
        }
        desk.frame(vec![]);
        desk.frame(vec![Event::Key {
            key: Key::Q,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        let asked = &desk.asked;
        assert!(
            asked.contains(&ViewportCommand::Close),
            "{place}: {asked:?}"
        );
    }
}

#[test]
fn enter_held_down_does_not_agree_to_what_it_brought_up() {
    let mut desk = Desk::new("held", &["a.sh"]);
    // Until the key is let go, egui takes each after the first for a repeated
    // one.
    for _ in 0..6 {
        desk.frame(vec![stroke(Key::Enter)]);
    }
    assert!(desk.asked().is_some() && desk.app.launching.is_empty());
    // Nor is anything opened after the dialog is closed.
    desk.press(Key::Escape);
    desk.frame(vec![stroke(Key::Enter)]);
    assert!(desk.asked().is_none());
    desk.frame(vec![lift(Key::Enter)]);
    desk.press(Key::Enter);
    assert!(desk.asked().is_some());
}

#[test]
fn an_item_being_opened_is_not_opened_again() {
    let mut desk = Desk::new("twice", &["a.sh"]);
    let ctx = desk.ctx.clone();
    let slow = desk.folder.join("gone.txt");
    // Its disk has yet to answer.
    desk.app.launching.push((slow.clone(), false, None));
    desk.app.launch(&ctx, std::slice::from_ref(&slow), false);
    assert_eq!(desk.app.launching.len(), 1);
    assert!(desk.app.messages.all()[0].0.starts_with("Still opening"));
    // Opened, it is still left alone for a moment, though not shown.
    desk.app.launched(slow.clone(), false, Ok(()));
    desk.app.launch(&ctx, std::slice::from_ref(&slow), false);
    assert!(desk.app.launching[0].2.is_some());
    desk.app.launch(&ctx, std::slice::from_ref(&slow), true);
    assert_eq!(desk.app.launching.len(), 2);
    // What failed can be tried again at once, and what was opened later on.
    desk.until(|app| app.launching.len() == 1);
    desk.app.launching[0].2 = Instant::now().checked_sub(TWICE);
    desk.app.launch(&ctx, std::slice::from_ref(&slow), false);
    assert!(desk.app.launching[0].2.is_none());
    desk.until(|app| app.launching.is_empty());
}

// How high the text is, on screen or scrolled out of it.
fn shown_at(desk: &mut Desk, text: &str) -> f32 {
    desk.told(text).unwrap().bounds().unwrap().y0 as f32
}

// Every text of the dialog as it is drawn.
fn texts(desk: &mut Desk) -> String {
    fn of(shape: &Shape, out: &mut String) {
        match shape {
            Shape::Text(text) => {
                out.push_str(text.galley.text());
                out.push('\n');
            }
            Shape::Vec(all) => all.iter().for_each(|s| of(s, out)),
            _ => {}
        }
    }
    let app = &mut desk.app;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, desk.size)),
        ..Default::default()
    };
    let drawn = desk.ctx.run(input, |ctx| {
        app.update(ctx, &mut eframe::Frame::_new_kittest());
    });
    let mut out = String::new();
    drawn.shapes.iter().for_each(|s| of(&s.shape, &mut out));
    out
}

#[test]
fn settings_say_that_the_shortcut_does_not_work_until_it_does() {
    // There the compositor has the shortcuts, which another row tells.
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return;
    }
    let mut desk = Desk::new("keys", &["a.sh"]);
    let ctx = desk.ctx.clone();
    // Keys no system takes, so that nothing is registered here.
    desk.app.prefs.hotkey = "Space".into();
    desk.app.register_saved();
    assert!(!desk.app.hotkey_live && desk.app.hotkey_problem.is_some());
    desk.app.settings(&ctx);
    desk.frame(vec![]);
    assert!(texts(&mut desk).contains("Not working. "));
    // Of keys only typed so far nothing is known.
    desk.app.options.hotkey = "Ctrl+Alt+F".into();
    assert!(!texts(&mut desk).contains("Not working. "));
    desk.app.prefs.hotkey.clear();
    desk.app.options.hotkey.clear();
    desk.app.register_saved();
    assert!(!desk.app.hotkey_live && !texts(&mut desk).contains("Not working. "));
}

#[cfg(target_os = "linux")]
#[test]
fn that_the_shortcut_still_does_not_work_after_saving_stays_to_be_read() {
    let name = "that_the_shortcut_still_does_not_work_after_saving_stays_to_be_read";
    // There the compositor has the shortcuts.
    if std::env::var_os("WAYLAND_DISPLAY").is_some() || at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("still", &["a.sh"]);
    let ctx = desk.ctx.clone();
    desk.app.prefs.hotkey = "Space".into();
    desk.app.register_saved();
    desk.app.settings(&ctx);
    desk.app.save_options(&ctx).unwrap();
    desk.app.notify("Something else");
    let all = desk.app.messages.all();
    assert!(all[0].0.contains("shortcut") && all.len() == 2, "{all:?}");
}

#[cfg(windows)]
#[test]
fn keys_another_app_has_are_named_and_taken_once_it_lets_go() {
    use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};
    const KEYS: &str = "Ctrl+Alt+Shift+F22";
    let mut desk = Desk::new("taken", &["a.sh"]);
    let other = GlobalHotKeyManager::new().unwrap();
    let key: HotKey = KEYS.parse().unwrap();
    other.register(key).unwrap();
    desk.app.prefs.hotkey = KEYS.into();
    desk.app.register_saved();
    let problem = desk.app.hotkey_problem.clone();
    assert_eq!(problem.unwrap(), format!("{KEYS} is used by another app."));
    other.unregister(key).unwrap();
    desk.app.register_saved();
    assert!(desk.app.hotkey_live && desk.app.hotkey_problem.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_chosen_after_settings_closed_is_not_taken() {
    let mut desk = Desk::new("late", &["a.sh"]);
    let slot = dialogs::Picked::default();
    let ctx = desk.ctx.clone();
    desk.app.settings(&ctx);
    desk.app.picking = Some((dialogs::List::Locations, slot.clone()));
    desk.frame(vec![]);
    desk.press(Key::Escape);
    assert!(desk.app.dialog.is_none());
    *slot.lock().unwrap() = Some(Ok(Some(std::env::temp_dir())));
    desk.app.settings(&ctx);
    desk.frame(vec![]);
    assert_eq!(desk.app.draft.roots, [desk.folder.clone()]);
}

// On a Mac only the app itself knows.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_message_waits_until_the_window_can_be_seen() {
    let mut desk = Desk::new("told", &["a.sh"]);
    let since = |desk: &Desk| desk.app.messages.all()[0].1;
    desk.minimized = true;
    desk.frame(vec![]);
    desk.app.notify("Something to know");
    desk.frame(vec![]);
    assert!(since(&desk).is_none());
    desk.minimized = false;
    desk.frame(vec![]);
    let shown = since(&desk);
    assert!(shown.is_some());
    desk.frame(vec![]);
    assert_eq!(since(&desk), shown);
}

#[test]
fn the_button_for_updates_opens_the_download_page() {
    let desk = Desk::new("updates", &["a.sh"]);
    let asked = desk.ctx.run(RawInput::default(), |ctx| {
        platform::updates(ctx).unwrap();
    });
    let opened = asked.platform_output.commands;
    assert!(
        matches!(&opened[..], [OutputCommand::OpenUrl(page)]
            if page.url == "https://github.com/lewisjohnvillamor/BitEverything/releases/latest"),
        "{opened:?}"
    );
}

#[test]
fn an_empty_page_offers_a_drive_and_keeps_the_words() {
    let mut desk = Desk::new("none", &["a.sh"]);
    desk.frame(vec![Event::Text("zebra".into())]);
    desk.until(|app| !app.waiting && app.results.total == 0);
    assert!(desk.find("Clear filters").is_none());
    assert!(desk.find("Add a drive").is_some());
    desk.app.query.kind = Some(Kind::Image);
    desk.until(|app| !app.waiting && app.asked.kind.is_some());
    let clear = desk.find("Clear filters").unwrap();
    desk.click(clear);
    assert_eq!(desk.app.query.kind, None);
    assert_eq!(desk.app.query.text, "zebra");
    desk.until(|app| !app.waiting);
    let drive = desk.find("Add a drive").unwrap();
    desk.click(drive);
    assert_eq!(desk.app.dialog, Some(Dialog::Settings));
    // It glides there.
    for _ in 0..60 {
        desk.frame(vec![]);
    }
    let place = desk.find("Search locations").unwrap();
    assert!((60. ..200.).contains(&place.y), "{place}");
}

#[test]
fn a_message_about_a_failure_stays_until_clicked() {
    let mut desk = Desk::new("failed", &["a.sh"]);
    desk.size = place::SMALLEST;
    let long = "Moved 11 of 12 items. “Quarterly budget 2026 final.xlsx” was not moved. It is open in another program. Close it there and try again.";
    let send = desk.app.news.0.clone();
    for text in ["Could not open item.", long] {
        send.send(News::Failed(text.into())).unwrap();
    }
    desk.app.notify("Path copied");
    desk.frame(vec![]);
    let texts = |desk: &Desk| -> Vec<String> {
        let all = desk.app.messages.all();
        all.iter().map(|m| m.0.to_owned()).collect()
    };
    assert_eq!(texts(&desk), ["Could not open item.", long]);
    let first = desk.find("Could not open item.").unwrap();
    let second = desk.find(long).unwrap();
    // One above the other, the long one on more than one line.
    assert!(first.y - second.y > 50., "{first} {second}");
    desk.click(first);
    assert_eq!(texts(&desk), [long]);
}

#[test]
fn a_name_that_will_not_do_stays_to_be_put_right() {
    let mut desk = Desk::new("wrong", &["a.sh", "b.sh"]);
    desk.click(desk.row(0));
    let old = desk.targets()[0].clone();
    desk.press(Key::F2);
    let other = if old == "a.sh" { "b" } else { "a" };
    desk.call_it(other);
    desk.until(|app| app.renaming.is_some());
    let why = desk.app.messages.all()[0].0.to_owned();
    assert!(why.contains("already"), "{why}");
    // Putting the message away keeps the name in the box.
    let at = desk.find(&why).unwrap();
    desk.click(at);
    desk.frame(vec![]);
    assert!(desk.app.messages.all().is_empty());
    assert!(desk.app.renaming.is_some());
    desk.frame(vec![Event::Text("x".into())]);
    desk.press(Key::Enter);
    let new = desk.folder.join(format!("{other}x.sh"));
    desk.until(|_| new.exists());
}

#[test]
fn a_late_answer_to_a_new_name_disturbs_nothing() {
    for elsewhere in [false, true] {
        let mut desk = Desk::new("answer", &["a.sh", "b.sh"]);
        desk.click(desk.row(0));
        desk.press(Key::F2);
        let renaming = desk.app.renaming.take().unwrap();
        if elsewhere {
            desk.click(desk.row(1));
        }
        desk.app.renamed(renaming, true, Err("No.".into()));
        assert_eq!(desk.app.renaming.is_some(), !elsewhere);
    }
}

#[test]
fn what_could_not_be_opened_is_not_remembered() {
    let mut desk = Desk::new("gone", &["a.sh"]);
    let ctx = desk.ctx.clone();
    desk.app.prefs.remember_opened = true;
    let gone = desk.folder.join("gone.txt");
    desk.app.launch(&ctx, &[gone.clone(), gone], false);
    // It is said by the thread that asked the disk.
    assert!(desk.app.messages.all().is_empty());
    desk.until(|app| !app.messages.all().is_empty());
    let why = desk.app.messages.all()[0].0;
    assert!(why.contains("moved or been deleted"), "{why}");
    assert!(desk.app.opened.is_empty());
}

#[cfg(target_os = "linux")]
const OFFER: &str = "List what you open first? Remembered only on this computer.";

// The window as the next start finds it.
#[cfg(target_os = "linux")]
fn started_again(desk: Desk) -> Desk {
    drop(desk);
    let mut desk = Desk::new("offer", &["a.sh", "b.sh"]);
    let (prefs, told) = preferences::Preferences::load();
    assert!(told.is_none());
    desk.app.prefs = prefs;
    desk.frame(vec![]);
    desk
}

#[cfg(target_os = "linux")]
fn open_some(desk: &mut Desk, files: usize) {
    for n in 0..files {
        let path = desk.folder.join(format!("private {n}.txt"));
        desk.app.launched(path, false, Ok(()));
        desk.frame(vec![]);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn listing_what_is_opened_first_is_offered_after_a_few_files() {
    let name = "listing_what_is_opened_first_is_offered_after_a_few_files";
    let Some(home) = at_home(name) else { return };
    let file = platform::config().unwrap();
    let file = file.with_file_name("preferences.json");
    assert!(file.starts_with(&home));
    let mut desk = started_again(Desk::new("offer", &[]));
    // Showing in a folder is no opening, nor is what failed.
    let path = desk.folder.join("a.sh");
    for _ in 0..9 {
        desk.app.launched(path.clone(), true, Ok(()));
        desk.app.launched(path.clone(), false, Err("No.".into()));
    }
    assert!(!file.exists());
    // Counted from one start to the next, and nothing else is kept.
    open_some(&mut desk, 3);
    desk = started_again(desk);
    open_some(&mut desk, 1);
    assert!(desk.told(OFFER).is_none());
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(kept.contains("\"openings\": 4") && !kept.contains("private"));
    // The last one while someone types.
    desk.frame(vec![Event::Text("s".into())]);
    let rows = desk.app.rows_shown(&desk.ctx).1;
    let row = desk.row(0);
    open_some(&mut desk, 1);
    let told = desk.told(OFFER).unwrap();
    assert_eq!(told.role(), accesskit::Role::Status);
    assert_eq!(told.live(), Some(accesskit::Live::Polite));
    desk.frame(vec![Event::Text("h".into())]);
    assert_eq!(desk.app.query.text, "sh");
    // The list makes room and does not move.
    assert_eq!(desk.app.rows_shown(&desk.ctx).1, rows - actions::BAR);
    assert_eq!(desk.row(0), row);
    let yes = desk.told("Turn on").unwrap();
    assert_eq!(yes.role(), accesskit::Role::Button);
    assert_eq!(yes.description(), Some("List what you open first?"));
    // A selection has the place while there is one, and quick search and
    // Disk usage do not ask.
    desk.app.pick_all();
    assert!(desk.app.many() && desk.told(OFFER).is_none());
    desk.app.unpick();
    desk.app.quick = true;
    assert!(desk.told(OFFER).is_none());
    assert_eq!(desk.app.bar_height(), 0.);
    desk.app.quick = false;
    assert!(desk.told(OFFER).is_some());
    // Passed over, it comes once more and then no longer.
    desk = started_again(desk);
    assert!(desk.told(OFFER).is_some());
    desk = started_again(desk);
    open_some(&mut desk, 9);
    assert!(desk.told(OFFER).is_none());
    let kept = std::fs::read_to_string(&file).unwrap();
    assert!(kept.contains("\"openings\": 0") && !kept.contains("private"));
    let opened = preferences::Preferences::opened().unwrap();
    assert!(!opened.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn an_answer_to_the_offer_is_for_good() {
    let name = "an_answer_to_the_offer_is_for_good";
    let Some(home) = at_home(name) else { return };
    let file = platform::config().unwrap();
    assert!(file.starts_with(&home));
    let file = file.with_file_name("preferences.json");
    let opened = preferences::Preferences::opened().unwrap();
    let mut desk = Desk::new("offer", &["a.sh"]);
    for (answer, keyboard) in [
        ("No, thanks", false),
        ("Do not ask again", false),
        ("No, thanks", true),
        ("Turn on", true),
        ("Turn on", false),
    ] {
        let _ = std::fs::remove_file(&file);
        desk = started_again(desk);
        open_some(&mut desk, 5);
        if keyboard {
            // Every control is come to with Tab, from the left.
            let steps = ["Turn on", "No, thanks", "Do not ask again"].map(|text| {
                desk.app.focus = true;
                desk.frame(vec![]);
                (0..40)
                    .find(|_| {
                        desk.press(Key::Tab);
                        focused(&mut desk).as_deref() == Some(text)
                    })
                    .expect(text)
            });
            assert!(steps[0] < steps[1] && steps[1] < steps[2], "{steps:?}");
            desk.app.focus = true;
            desk.frame(vec![]);
            while focused(&mut desk).as_deref() != Some(answer) {
                desk.press(Key::Tab);
            }
            desk.press(Key::Enter);
        } else {
            let at = desk.find(answer).unwrap();
            desk.click(at);
        }
        let on = answer == "Turn on";
        assert_eq!(desk.app.prefs.remember_opened, on, "{answer}");
        assert!(desk.told(OFFER).is_none() && desk.app.dialog.is_none());
        desk.frame(vec![Event::Text("a".into())]);
        assert_eq!(desk.app.query.text, "a");
        desk = started_again(desk);
        assert_eq!(desk.app.prefs.remember_opened, on);
        open_some(&mut desk, 9);
        assert!(desk.told(OFFER).is_none(), "{answer}");
        // Only what is opened after it was turned on is remembered.
        assert_eq!(desk.app.opened.len(), if on { 9 } else { 0 });
        desk.app.keeper = None;
        assert_eq!(opened.exists(), on);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn who_chose_in_settings_is_offered_nothing() {
    let name = "who_chose_in_settings_is_offered_nothing";
    let Some(home) = at_home(name) else { return };
    assert!(platform::config().unwrap().starts_with(&home));
    let mut desk = started_again(Desk::new("offer", &[]));
    let ctx = desk.ctx.clone();
    let save = |desk: &mut Desk, change: &dyn Fn(&mut App)| {
        desk.app.settings(&ctx);
        change(&mut desk.app);
        // Something is opened just then.
        open_some(desk, 1);
        desk.app.save_options(&ctx).unwrap();
        desk.app.dialog = None;
    };
    // Something else changed there is no choice.
    save(&mut desk, &|app| app.options.theme = "Dark".into());
    assert_eq!((desk.app.prefs.openings, desk.app.prefs.offers), (1, 0));
    save(&mut desk, &|app| app.options.remember_opened = true);
    save(&mut desk, &|app| app.options.remember_opened = false);
    open_some(&mut desk, 9);
    assert!(desk.told(OFFER).is_none());
    desk = started_again(desk);
    open_some(&mut desk, 9);
    assert!(desk.told(OFFER).is_none());
    // The same while it is being asked.
    let file = platform::config().unwrap();
    std::fs::remove_file(file.with_file_name("preferences.json")).unwrap();
    desk = started_again(desk);
    open_some(&mut desk, 5);
    save(&mut desk, &|app| app.options.theme = "Dark".into());
    assert!(desk.told(OFFER).is_some());
    for on in [true, false] {
        save(&mut desk, &|app| app.options.remember_opened = on);
        assert!(desk.told(OFFER).is_none(), "{on}");
    }
    open_some(&mut desk, 9);
    assert!(desk.told(OFFER).is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn the_offer_leaves_an_empty_page_its_room() {
    let name = "the_offer_leaves_an_empty_page_its_room";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = started_again(Desk::new("offer", &[]));
    desk.size = place::SMALLEST;
    let search = |desk: &mut Desk, text: &str| {
        desk.app.query.text = text.into();
        desk.until(|app| !app.waiting && app.asked.text == text);
    };
    // Not asked, and no asking used up, where it would not be seen.
    search(&mut desk, "regex:(");
    open_some(&mut desk, 5);
    assert!(desk.app.results.hits.is_empty());
    assert!(desk.told(OFFER).is_none());
    assert_eq!((desk.app.prefs.openings, desk.app.prefs.offers), (5, 0));
    search(&mut desk, "");
    assert!(desk.told(OFFER).is_some());
    assert_eq!(desk.app.prefs.offers, 1);
    for text in ["regex:(", "zebra"] {
        search(&mut desk, text);
        assert!(desk.told(OFFER).is_none(), "{text}");
        assert_eq!(desk.app.bar_height(), 0.);
        search(&mut desk, "");
        assert!(desk.told(OFFER).is_some());
    }
    assert_eq!(desk.app.prefs.offers, 1);
}

#[cfg(target_os = "linux")]
#[test]
fn the_offer_does_not_hide_the_row_just_opened() {
    let name = "the_offer_does_not_hide_the_row_just_opened";
    if at_home(name).is_none() {
        return;
    }
    let names: Vec<String> = (0..40).map(|n| format!("{n:02}.sh")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // The last row on screen, and one that was scrolled away from.
    for away in [false, true] {
        let file = platform::config().unwrap();
        let _ = std::fs::remove_file(file.with_file_name("preferences.json"));
        let mut desk = Desk::new("offer", &names);
        desk.app.prefs.offers = 0;
        desk.size = place::SMALLEST;
        desk.frame(vec![]);
        let (row, height) = desk.app.rows_shown(&desk.ctx);
        for _ in 1..(height / row) as usize {
            desk.press(Key::ArrowDown);
        }
        if away {
            desk.app.scroll = Some(20. * row);
        }
        desk.frame(vec![]);
        let before = desk.app.offset;
        open_some(&mut desk, 5);
        desk.frame(vec![]);
        assert!(desk.told(OFFER).is_some());
        let (_, less) = desk.app.rows_shown(&desk.ctx);
        assert_eq!(less, height - actions::BAR);
        if away {
            assert_eq!(desk.app.offset, before);
        } else {
            let end = (desk.app.selected + 1) as f32 * row;
            assert!(end > before + less, "the bar would not have hidden it");
            assert!(end <= desk.app.offset + less + 0.5);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_offer_fits_the_smallest_window() {
    let name = "the_offer_fits_the_smallest_window";
    if at_home(name).is_none() {
        return;
    }
    for expanded in [false, true] {
        let _ = std::fs::remove_file(
            platform::config()
                .unwrap()
                .with_file_name("preferences.json"),
        );
        let mut desk = started_again(Desk::new("offer", &[]));
        desk.size = place::SMALLEST;
        desk.app.prefs.sidebar_expanded = expanded;
        open_some(&mut desk, 5);
        let mut last = f64::from(desk.app.sidebar_width());
        for text in [OFFER, "Turn on", "No, thanks", "Do not ask again"] {
            let r = desk.told(text).expect(text).bounds().unwrap();
            assert!(r.x0 >= last && r.x1 <= f64::from(desk.size.x), "{text}");
            assert!(r.y1 <= f64::from(desk.size.y - 41.), "{text}");
            last = r.x1;
        }
        // Whole, and not ending in dots.
        let shapes = desk.shapes();
        for text in [&OFFER[..25], &OFFER[26..]] {
            let whole = shapes.iter().any(
                |s| matches!(s, Shape::Text(t) if t.galley.text() == text && !t.galley.elided),
            );
            assert!(whole, "{text}");
        }
    }
}

// What the keyboard is at, by its name.
#[cfg(target_os = "linux")]
fn focused(desk: &mut Desk) -> Option<String> {
    let id = desk.ctx.memory(|m| m.focused())?;
    ["Turn on", "No, thanks", "Do not ask again"]
        .into_iter()
        .find(|text| {
            let at = desk.find(text);
            let r = desk.ctx.read_response(id).map(|r| r.rect);
            r.zip(at).is_some_and(|(r, at)| r.contains(at))
        })
        .map(str::to_owned)
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_preview_shows_only_the_file_asked_for_last() {
    let mut desk = Desk::new("preview", &["a.sh"]);
    let ctx = desk.ctx.clone();
    let shown = |desk: &Desk| match &desk.app.dialog {
        Some(Dialog::Preview(_, seen)) => Some(seen.clone()),
        _ => None,
    };
    let one = Some("1".into());
    let file = desk.folder.join("a.sh");
    desk.app.preview(&ctx, file.clone());
    desk.until(|app| app.previewing.is_none());
    assert_eq!(shown(&desk), one);
    // A disk that is slow to answer, and another file meanwhile.
    let (slow, text) = mpsc::channel();
    desk.app.previewing = Some(text);
    desk.app.preview(&ctx, file);
    desk.until(|app| app.previewing.is_none());
    assert!(slow.send(Some("late".into())).is_err());
    assert_eq!(shown(&desk), one);
    // Closed before the answer.
    let (slow, text) = mpsc::channel();
    desk.app.previewing = Some(text);
    desk.app.dialog = None;
    desk.frame(vec![]);
    assert!(slow.send(Some("late".into())).is_err());
    assert_eq!(shown(&desk), None);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_keys_go_from_one_preview_to_the_next() {
    let mut desk = Desk::new("steps", &["a.sh", "b.sh", "c.sh"]);
    let ctx = desk.ctx.clone();
    let shown = |desk: &Desk| match &desk.app.dialog {
        Some(Dialog::Preview(path, _)) => path.file_name().unwrap().to_owned(),
        other => panic!("{other:?}"),
    };
    let names: Vec<_> = (0..3)
        .map(|i| desk.app.results.path(i).file_name().unwrap().to_owned())
        .collect();
    desk.app.action(&ctx, Action::Preview);
    for (key, row) in [
        (Key::ArrowLeft, 0),
        (Key::ArrowRight, 1),
        (Key::ArrowRight, 2),
        (Key::ArrowRight, 2),
        // The text is short, so this has nothing to scroll and does nothing.
        (Key::ArrowUp, 2),
        (Key::ArrowLeft, 1),
    ] {
        desk.press(key);
        assert_eq!((shown(&desk), desk.app.selected), (names[row].clone(), row));
    }
    let next = desk.still("Next file");
    desk.click(next);
    assert_eq!(shown(&desk), names[2]);
    // One that is not the row the keys are at has none to go on to.
    let path = desk.app.results.path(0);
    desk.app.preview(&ctx, path);
    desk.press(Key::ArrowRight);
    assert_eq!(shown(&desk), names[0]);
    assert!(desk.told("Next file").is_none());
    // Escape closes it, and the row chosen last keeps the keys.
    desk.press(Key::Escape);
    assert!(desk.app.dialog.is_none() && desk.app.row_focus && desk.app.selected == 2);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_button_for_the_next_file_stays_below_the_pointer() {
    let mut desk = Desk::new("beneath", &["a.png", "b.txt", "c.txt"]);
    let ctx = desk.ctx.clone();
    for size in [
        vec2(1080., 720.),
        vec2(1366., 768.),
        vec2(1440., 850.),
        vec2(1920., 1000.),
        vec2(2560., 1400.),
    ] {
        desk.size = size;
        desk.app.unpick();
        desk.app.action(&ctx, Action::Preview);
        let next = desk.still("Next file");
        for row in 1..3 {
            desk.click(next);
            desk.until(|app| app.previewing.is_none());
            let path = desk.app.results.path(row);
            assert!(
                matches!(&desk.app.dialog, Some(Dialog::Preview(p, _)) if *p == path),
                "{size}, row {row}"
            );
            assert_eq!(desk.still("Next file"), next, "{size}, row {row}");
        }
        desk.app.dialog = None;
        desk.frame(vec![]);
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_long_text_in_a_preview_stays_inside_a_small_window() {
    let mut desk = Desk::new("narrow", &["a.txt", "b.txt"]);
    let ctx = desk.ctx.clone();
    let long = "words that go on ".repeat(60);
    for name in ["a.txt", "b.txt"] {
        std::fs::write(desk.folder.join(name), &long).unwrap();
    }
    for size in [vec2(500., 310.), vec2(700., 500.), vec2(1080., 720.)] {
        desk.size = size;
        desk.app.unpick();
        desk.app.action(&ctx, Action::Preview);
        desk.until(|app| app.previewing.is_none());
        let close = desk.still("Close");
        assert!(close.x > 0. && close.x < size.x, "{size}: {close}");
        let text = desk
            .painted(long.as_str())
            .or(desk.painted(long.trim_end()));
        let text = text.expect("the text is on show");
        assert!(text.min.x > 0. && text.max.x < size.x, "{size}: {text}");
        desk.app.dialog = None;
        desk.frame(vec![]);
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_keys_go_on_from_a_preview_whose_file_left_the_list() {
    let all = ["b.sh", "c.sh", "d.sh", "e.sh"];
    let mut desk = Desk::new("adrift", &all);
    desk.app.query.sort = Sort::Name;
    desk.until(|app| !app.waiting);
    let ctx = desk.ctx.clone();
    let shown = |desk: &Desk| match &desk.app.dialog {
        Some(Dialog::Preview(path, _)) => actions::name(path),
        other => panic!("{other:?}"),
    };
    // The files in the list change while one is on show.
    let change = |desk: &mut Desk, names: &[&str]| {
        for name in names {
            std::fs::write(desk.folder.join(name), "1").unwrap();
        }
        desk.names = names.iter().map(|n| n.to_string()).collect();
        desk.index();
        desk.until(|app| !app.waiting && app.results.total == names.len());
    };
    desk.app.action(&ctx, Action::Preview);
    desk.press(Key::ArrowRight);
    assert_eq!(shown(&desk), "c.sh");
    change(&mut desk, &["b.sh", "d.sh", "e.sh"]);
    assert_eq!(shown(&desk), "c.sh");
    assert!(desk.told("Next file").is_some());
    // The one now in its place, and on from there.
    for (key, name) in [
        (Key::ArrowRight, "d.sh"),
        (Key::ArrowRight, "e.sh"),
        (Key::ArrowLeft, "d.sh"),
        (Key::ArrowLeft, "b.sh"),
    ] {
        desk.press(key);
        assert_eq!(shown(&desk), name);
    }
    // The first row, never picked, while results still come in: another file
    // is above it then.
    for (left, name) in [
        (&["a.sh", "b.sh", "c.sh"][..], "c.sh"),
        // And where it is gone altogether.
        (&["c.sh", "d.sh"], "c.sh"),
    ] {
        desk.app.dialog = None;
        desk.app.unpick();
        desk.app.row_focus = false;
        change(&mut desk, &all);
        desk.app.action(&ctx, Action::Preview);
        assert_eq!(shown(&desk), "b.sh");
        assert!(!desk.app.selection.chosen());
        desk.app.row_focus = false;
        desk.app.results.partial = true;
        change(&mut desk, left);
        assert_eq!(desk.app.selected, 0);
        desk.press(Key::ArrowRight);
        assert_eq!(shown(&desk), name);
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn up_and_down_go_past_a_picture_that_cannot_be_shown() {
    let mut desk = Desk::new("past", &["a.png", "b.png", "c.png"]);
    let ctx = desk.ctx.clone();
    desk.app.action(&ctx, Action::Preview);
    // Also while the first is still being read.
    for (key, row) in [(Key::ArrowDown, 1), (Key::ArrowDown, 2), (Key::ArrowUp, 1)] {
        desk.press(key);
        assert_eq!(desk.app.selected, row);
        desk.until(|app| app.previewing.is_none());
    }
}

#[test]
fn reading_pictures_is_not_saved_without_a_folder() {
    let mut desk = Desk::new("pictures", &["a.sh"]);
    let ctx = desk.ctx.clone();
    desk.app.settings(&ctx);
    assert!(desk.app.pictures_have_folder());
    desk.app.options.read_pictures = Some(true);
    let save = desk.still("Save");
    desk.click(save);
    assert_eq!(desk.app.dialog, Some(Dialog::Settings));
    let error = &desk.app.error;
    assert!(error.contains("needs a folder"), "{error:?}");
    assert_eq!(desk.app.prefs.read_pictures, None);
    // Outside the search locations is as good as none.
    desk.app.options.picture_folders = vec!["/elsewhere".into()];
    assert!(!desk.app.pictures_have_folder());
    desk.app.options.picture_folders = vec![desk.folder.join("in")];
    assert!(desk.app.pictures_have_folder());
}

/// Run a test in a process of its own, with settings and an index of its own,
/// as the others share this one. There it gets their folder, and here nothing.
/// Only Linux takes these folders from the environment.
#[cfg(target_os = "linux")]
fn at_home(test: &str) -> Option<PathBuf> {
    const HOME: &str = "BIT_DESK_HOME";
    if let Some(home) = std::env::var_os(HOME) {
        return Some(home.into());
    }
    // Not shared with another run of the tests at the same time.
    let home = format!("bit-desk-home-{test}-{}", std::process::id());
    let home = std::env::temp_dir().join(home);
    let _ = std::fs::remove_dir_all(&home);
    let done = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("window_tests::{test}")])
        .env(HOME, &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_DATA_HOME", home.join("data"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&home);
    assert!(done.status.success(), "{done:?}");
    None
}

#[cfg(target_os = "linux")]
#[test]
fn locations_that_got_lost_take_no_picture_words_with_them() {
    let name = "locations_that_got_lost_take_no_picture_words_with_them";
    let Some(home) = at_home(name) else { return };
    let mut desk = Desk::new("lost", &["a.sh"]);
    let ctx = desk.ctx.clone();
    let settings = platform::config().unwrap();
    let words = platform::cache().unwrap().with_file_name("pictures.bin");
    assert!(settings.starts_with(&home) && words.starts_with(&home));
    for file in [&settings, &words] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    }
    let (pictures, other) = (desk.folder.join("pictures"), PathBuf::from("/other/scans"));
    let folders = vec![pictures.clone(), other.clone()];
    desk.app.prefs.read_pictures = Some(true);
    desk.app.prefs.picture_folders = folders.clone();
    std::fs::write(&words, "words").unwrap();
    // As a launch finds it after a power cut.
    std::fs::write(&settings, [0; 80]).unwrap();
    let (config, told) = platform::load();
    assert!(config.roots.is_empty() && told.is_some());
    desk.app.config = config;
    desk.app.read_pictures(true).unwrap();
    assert_eq!(desk.app.prefs.picture_folders, folders);
    // Another setting is changed and saved.
    let save = |app: &mut App, root: Option<&Path>| {
        app.settings(&ctx);
        app.options.theme = "Dark".into();
        app.draft.roots.extend(root.map(Path::to_owned));
        app.pictures_have_folder() && app.save_options(&ctx).is_ok()
    };
    assert!(save(&mut desk.app, None));
    assert_eq!(desk.app.prefs.picture_folders, folders);
    assert!(words.exists());
    // Nor do they go because one location is back and the other is not.
    let folder = desk.folder.clone();
    assert!(!save(&mut desk.app, Some(&folder)));
    assert!(desk.app.error.contains("/other/scans"));
    assert_eq!(desk.app.prefs.picture_folders, folders);
    // The same where the file of the locations is gone.
    desk.app.config.roots = vec![folder.clone()];
    std::fs::remove_file(&settings).unwrap();
    desk.app.read_pictures(true).unwrap();
    assert_eq!(desk.app.prefs.picture_folders, folders);
    assert!(!save(&mut desk.app, None));
    // A preference without its folders asks for nothing to be deleted.
    desk.app.prefs.picture_folders.clear();
    desk.app.read_pictures(false).unwrap();
    assert!(words.exists());
    // With the locations known, a folder whose location is taken off goes.
    desk.app.prefs.picture_folders = folders;
    platform::save(&desk.app.config).unwrap();
    assert!(save(&mut desk.app, None));
    assert_eq!(desk.app.prefs.picture_folders, [pictures]);
    // And turned off, the words do.
    desk.app.prefs.read_pictures = Some(false);
    desk.app.read_pictures(false).unwrap();
    assert!(!words.exists());
}

#[test]
fn quick_search_gives_the_window_back_as_it_was() {
    use ViewportCommand::{InnerSize, Maximized, MinInnerSize};
    let mut desk = Desk::new("back", &["a.sh"]);
    let toggle = Event::Key {
        key: Key::J,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    // What is asked about its size, in the order it is asked.
    let asked = |desk: &Desk| -> Vec<ViewportCommand> {
        let ours = |c: &&ViewportCommand| matches!(c, InnerSize(_) | Maximized(_));
        assert!(matches!(
            desk.asked.iter().find(|c| !matches!(c, Maximized(_))),
            Some(MinInnerSize(_))
        ));
        desk.asked.iter().filter(ours).cloned().collect()
    };
    let (normal, quick, whole) = (vec2(1000., 650.), vec2(660., 422.), vec2(1920., 1017.));
    desk.size = normal;
    desk.frame(vec![]);
    for maximized in [true, false, true] {
        desk.maximized = maximized;
        desk.size = if maximized { whole } else { normal };
        desk.frame(vec![]);
        desk.frame(vec![toggle.clone()]);
        let mut want = vec![InnerSize(quick)];
        if maximized {
            want.insert(0, Maximized(false));
        }
        assert_eq!(asked(&desk), want);
        (desk.maximized, desk.size) = (false, quick);
        // Put away and called back.
        desk.minimized = true;
        desk.frame(vec![]);
        desk.minimized = false;
        desk.frame(vec![]);
        desk.frame(vec![toggle.clone()]);
        let mut want = vec![InnerSize(normal)];
        if maximized {
            want.push(Maximized(true));
        }
        assert_eq!(asked(&desk), want);
        // The window takes a moment to have that size.
        desk.frame(vec![]);
        assert_eq!(desk.app.full_size, normal);
    }
}

#[test]
fn a_window_put_away_maximized_is_maximized_after_quick_search() {
    let mut desk = Desk::new("away", &["a.sh"]);
    desk.maximized = true;
    desk.size = vec2(1920., 1017.);
    desk.frame(vec![]);
    // One minimized or hidden does not say that it was maximized. On a Mac
    // neither is ever said anew, only what the app last asked for.
    (desk.maximized, desk.minimized) = (MAC, true);
    desk.frame(vec![]);
    desk.minimized = false;
    desk.app.called = Some(Arc::new(AtomicBool::new(true)));
    desk.frame(vec![]);
    assert!(desk.app.quick);
    assert!(desk.asked.contains(&ViewportCommand::Maximized(false)));
    let ctx = desk.ctx.clone();
    desk.app.switch_mode(&ctx, false);
    desk.frame(vec![]);
    assert!(
        desk.asked
            .contains(&ViewportCommand::InnerSize(place::FULL))
    );
    assert!(desk.asked.contains(&ViewportCommand::Maximized(true)));
}

#[test]
fn a_screen_reader_is_told_of_messages_and_choices() {
    let mut desk = Desk::new("aloud", &["a.sh"]);
    let long = "“Quarterly budget 2026 final.xlsx” was not moved. ".repeat(20);
    desk.app.warn(long.clone());
    desk.app.notify("Path copied");
    let failure = desk.told(&long).unwrap();
    assert_eq!(failure.role(), accesskit::Role::Alert);
    assert_eq!(failure.live(), Some(accesskit::Live::Assertive));
    let done = desk.told("Path copied").unwrap();
    assert_eq!(done.role(), accesskit::Role::Status);
    assert_eq!(done.live(), Some(accesskit::Live::Polite));
    assert!(done.supports_action(accesskit::Action::Click));
    let ctx = desk.ctx.clone();
    desk.app.settings(&ctx);
    desk.app.options.theme = "Dark".into();
    let menu = desk.told("Appearance").unwrap();
    assert_eq!(menu.value(), Some("Dark"));
}

#[test]
fn what_is_there_to_be_read_scrolls_with_the_keys() {
    let mut desk = Desk::new("read", &["a.sh"]);
    let text: String = (0..300).map(|n| format!("Line {n}\n")).collect();
    let preview = Dialog::Preview(desk.folder.join("a.sh"), text.clone().into());
    for (dialog, first) in [
        (
            Dialog::Help,
            "regex: and content: ignore case but keep accents.",
        ),
        (preview, &text),
    ] {
        desk.app.dialog = Some(dialog);
        for _ in 0..3 {
            desk.frame(vec![]);
        }
        let top = shown_at(&mut desk, first);
        for (key, back) in [
            (Key::ArrowDown, Key::ArrowUp),
            (Key::PageDown, Key::PageUp),
            (Key::End, Key::Home),
        ] {
            desk.press(key);
            let moved = top - shown_at(&mut desk, first);
            match key {
                Key::ArrowDown => assert_eq!(moved, 40.),
                Key::PageDown => assert!((400. ..600.).contains(&moved), "{moved}"),
                _ => assert!(moved > 500., "{moved}"),
            }
            desk.press(back);
            assert_eq!(shown_at(&mut desk, first), top);
        }
    }
    // The shortcuts are at the end of the tips.
    desk.app.dialog = Some(Dialog::Help);
    desk.press(Key::End);
    let last = shown_at(&mut desk, "Clear the selection, search and filters");
    assert!((0. ..desk.size.y).contains(&last), "{last}");
}

const LARGE: usize = 1_100_000;

// Files of a megabyte, each filled with one byte and so many days old, and
// the duplicates among them.
fn duplicates(tag: &str, files: &[(&str, u8, u64)]) -> Desk {
    let names: Vec<_> = files.iter().map(|f| f.0).collect();
    let mut desk = Desk::new(tag, &names);
    let mut dir = Directory::new(Arc::from(&*desk.folder));
    let now = std::time::SystemTime::now();
    for (name, holds, days) in files {
        let path = desk.folder.join(name);
        std::fs::write(&path, vec![*holds; LARGE]).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(now - Duration::from_secs(days * 86_400))
            .unwrap();
        dir.push(name, false, LARGE as u64, 1);
    }
    let index = Arc::new(Snapshot::from_dirs(vec![dir]));
    desk.app.worker.index(index);
    desk.until(|app| app.results.snapshot.count > 0 && !app.waiting);
    desk.until(|app| (0..app.results.hits.len()).all(|i| app.results.row(i).1.size() > 1));
    let ctx = desk.ctx.clone();
    desk.app.show_duplicates(&ctx, None);
    desk
}

fn there(desk: &Desk) -> Vec<String> {
    let all = std::fs::read_dir(&desk.folder).unwrap().flatten();
    let mut all: Vec<_> = all.map(|e| e.file_name().into_string().unwrap()).collect();
    all.sort();
    all
}

// Until a screen reader is told of this.
fn wait_for(desk: &mut Desk, text: &str) -> accesskit::Node {
    let begun = Instant::now();
    loop {
        if let Some(node) = desk.told(text) {
            return node;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "no {text}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn warned(desk: &Desk, part: &str) -> bool {
    desk.app.messages.all().iter().any(|m| m.0.contains(part))
}

#[test]
fn not_every_copy_can_be_selected_to_go() {
    let files = [("old.sh", 1, 9), ("mid.sh", 1, 5), ("new.sh", 1, 1)];
    let mut desk = duplicates("copies", &files);
    wait_for(&mut desk, "1 group, up to 2.1 MB can be freed");
    assert!(desk.told("Nothing selected").is_some());
    assert!(desk.told(MOVE_TO_TRASH).is_none());
    // The keys go from the oldest to the newest. The space selects.
    for _ in 0..3 {
        desk.press(Key::ArrowDown);
        desk.press(Key::Space);
    }
    let text = "3 copies of 1.0 MB. All selected. Leave one out.";
    assert!(desk.told(text).is_some());
    let go = desk.find(MOVE_TO_TRASH).unwrap();
    desk.click(go);
    assert!(desk.app.dialog.is_none() && warned(&desk, "Every copy of “old.sh” is selected"));
    desk.press(Key::Delete);
    assert!(desk.app.dialog.is_none());
    // One is not selected, and is asked for by itself.
    desk.press(Key::Space);
    let (ctx, old) = (desk.ctx.clone(), desk.folder.join("old.sh"));
    desk.app.act_on_twin(&ctx, Action::Trash, old);
    assert!(desk.app.dialog.is_none());
    assert!(warned(&desk, "All other copies of “old.sh” are selected"));
    // One of the others is asked about with the other.
    desk.press(Key::ArrowDown);
    desk.press(Key::Delete);
    assert_eq!(asked_to_go(&desk), ["mid.sh", "new.sh"]);
    assert_eq!(there(&desk).len(), 3);
}

fn asked_to_go(desk: &Desk) -> Vec<String> {
    let Some(Dialog::Thin(paths, _)) = &desk.app.dialog else {
        panic!("{:?}", desk.app.dialog)
    };
    paths.iter().map(|p| actions::name(p)).collect()
}

#[test]
fn the_menu_and_the_key_move_the_same_files() {
    let files = [
        ("a.sh", 1, 9),
        ("b.sh", 1, 5),
        ("c.sh", 1, 1),
        ("d.sh", 2, 9),
        ("e.sh", 2, 5),
    ];
    let mut desk = duplicates("same", &files);
    wait_for(&mut desk, "2 groups, up to 3.1 MB can be freed");
    let folder = actions::homely(&desk.folder, desk.app.home.as_deref());
    // The last is ticked, and one of the others.
    for steps in [2, 3] {
        for _ in 0..steps {
            desk.press(Key::ArrowDown);
        }
        desk.press(Key::Space);
    }
    let several = MOVE_TO_TRASH.replacen("Move", "Move 2 items", 1);
    // From one that is ticked to one that is not.
    for (up, says, goes) in [
        (0, several.as_str(), &["b.sh", "e.sh"][..]),
        (2, MOVE_TO_TRASH, &["c.sh"]),
    ] {
        for _ in 0..up {
            desk.press(Key::ArrowUp);
        }
        desk.press(Key::Delete);
        assert_eq!(asked_to_go(&desk), goes);
        desk.press(Key::Escape);
        assert!(desk.app.dialog.is_none());
        let name = goes[goes.len() - 1];
        let row = desk.find(&format!("Select {name} in {folder}")).unwrap();
        desk.click_with(PointerButton::Secondary, row + vec2(100., 0.));
        for _ in 0..3 {
            desk.frame(vec![]);
        }
        let entry = desk.painted(says).unwrap().center();
        desk.click(entry);
        assert_eq!(asked_to_go(&desk), goes);
        desk.press(Key::Escape);
        assert!(desk.app.dialog.is_none());
    }
}

#[test]
fn escape_is_for_what_is_selected_before_it_leaves() {
    let files = [("a.sh", 1, 9), ("b.sh", 1, 5), ("c.sh", 1, 1)];
    let mut desk = duplicates("escape", &files);
    let (ctx, at) = (desk.ctx.clone(), Some(desk.folder.clone()));
    desk.app.show_usage(&ctx, at);
    let open = |desk: &Desk| desk.app.disk.as_ref().map(|d| d.duplicates.is_some());
    let link = desk.still("Find duplicates");
    desk.click(link);
    let found = "1 group, up to 2.1 MB can be freed";
    wait_for(&mut desk, found);
    let select = desk.still("Select all but the oldest");
    desk.click(select);
    assert!(desk.told("2 selected  ·  2.1 MB").is_some());
    desk.press(Key::Escape);
    assert_eq!(open(&desk), Some(true));
    assert!(desk.told("Nothing selected").is_some() && desk.told(found).is_some());
    desk.press(Key::Escape);
    assert_eq!(open(&desk), Some(false));
    // Back in, it is all there at once, but for what went meanwhile.
    let link = desk.still("Find duplicates");
    desk.click(link);
    assert!(desk.told(found).is_some());
    desk.press(Key::Escape);
    let gone = desk.folder.join("b.sh");
    desk.app.learn(News::Gone([gone].into()));
    let link = desk.still("Find duplicates");
    desk.click(link);
    assert!(desk.told("1 group, up to 1.0 MB can be freed").is_some());
    desk.press(Key::Escape);
    // The index tells of others, here of all being another size now.
    desk.index();
    desk.until(|app| app.results.row(0).1.size() == 1);
    let link = desk.still("Find duplicates");
    desk.click(link);
    assert!(desk.told("1 group, up to 1.0 MB can be freed").is_none());
    // Another place is looked in anew, and so is all once this is closed.
    desk.press(Key::Escape);
    desk.app.show_duplicates(&ctx, None);
    assert!(desk.app.disk.as_ref().unwrap().kept.is_none());
    desk.app.close_usage();
    desk.app.show_usage(&ctx, None);
    assert!(desk.app.disk.as_ref().unwrap().kept.is_none());
}

#[test]
fn duplicates_are_looked_for_anew_after_a_refresh() {
    let mut desk = duplicates("refresh", &[("a.sh", 1, 9), ("b.sh", 1, 5)]);
    let (ctx, index) = (desk.ctx.clone(), desk.app.results.snapshot.clone());
    let found = "1 group, up to 1.0 MB can be freed";
    desk.app.show_usage(&ctx, None);
    desk.app.show_duplicates(&ctx, None);
    // The view is left before the new index tells anything, or stays open.
    for leave in [true, false] {
        wait_for(&mut desk, found);
        // As Refresh does, but not with the saved index of who runs this.
        desk.app.worker = Worker::bare(desk.app.window.clone());
        desk.app.forget_results();
        if leave {
            desk.press(Key::Escape);
            assert!(desk.app.disk.as_ref().unwrap().duplicates.is_none());
            desk.app.show_duplicates(&ctx, None);
        }
        assert!(desk.told(found).is_none(), "leave: {leave}");
        desk.app.worker.index(index.clone());
    }
    wait_for(&mut desk, found);
    // Nor is what was kept held against an index that is half read.
    desk.press(Key::Escape);
    let mut half = Snapshot::from_dirs(vec![]);
    half.scanning = true;
    desk.app.worker.index(Arc::new(half));
    desk.until(|app| app.results.snapshot.scanning);
    desk.app.show_duplicates(&ctx, None);
    desk.app.worker.index(index);
    wait_for(&mut desk, found);
}

#[test]
fn a_box_is_told_to_a_screen_reader_and_takes_a_click() {
    let mut desk = duplicates("boxes", &[("a.sh", 1, 9), ("b.sh", 1, 5), ("c.sh", 2, 5)]);
    wait_for(&mut desk, "1 group, up to 1.0 MB can be freed");
    let home = desk.app.home.clone();
    let folder = actions::homely(&desk.folder, home.as_deref());
    let label = format!("Select b.sh in {folder}");
    // Nothing is selected before someone does.
    for on in [accesskit::Toggled::False, accesskit::Toggled::True] {
        let node = desk.told(&label).unwrap();
        assert_eq!(node.role(), accesskit::Role::CheckBox);
        assert_eq!(node.toggled(), Some(on));
        let at = desk.find(&label).unwrap();
        desk.click(at);
    }
    assert!(desk.told("Nothing selected").is_some());
    assert!(desk.told(&format!("Select c.sh in {folder}")).is_none());
}

#[test]
fn duplicates_go_back_to_where_they_were_asked_for() {
    let mut desk = duplicates("back", &[("a.sh", 1, 9)]);
    let ctx = desk.ctx.clone();
    let at = Some(desk.folder.clone());
    let title = format!("Duplicates in {}", desk.app.place_name(&desk.folder));
    // From the list, and then from disk usage.
    desk.app.disk = None;
    desk.app
        .act(&ctx, Action::Duplicates, vec![desk.folder.clone()]);
    wait_for(&mut desk, &title);
    desk.press(Key::Escape);
    assert!(desk.app.disk.is_none());
    desk.app.show_usage(&ctx, at);
    let link = desk.still("Find duplicates");
    desk.click(link);
    wait_for(
        &mut desk,
        "No duplicates found. No copies among files of 1 MB or larger. \
         Choose a smaller size to compare more.",
    );
    desk.press(Key::Escape);
    assert!(desk.app.disk.as_ref().unwrap().duplicates.is_none());
    desk.press(Key::Escape);
    assert!(desk.app.disk.is_none());
}

#[test]
fn everything_in_the_duplicates_view_fits_the_smallest_window() {
    let files = [("a.sh", 1, 9), ("b.sh", 1, 5), ("c.sh", 1, 5)];
    let mut desk = duplicates("small", &files);
    desk.size = place::SMALLEST;
    wait_for(&mut desk, "1 group, up to 2.1 MB can be freed");
    let select = desk.still("Select all but the oldest");
    desk.click(select);
    let mut last = f32::MAX;
    for text in [
        "Close duplicates",
        "Size of files to compare",
        "2 selected  ·  2.1 MB",
        "Clear selection  ·  Esc",
        MOVE_TO_TRASH,
        "Select all but the oldest",
    ] {
        let r = desk.told(text).expect(text).bounds().unwrap();
        assert!(r.x0 >= 0. && r.x1 <= f64::from(desk.size.x), "{text} {r:?}");
        assert!(r.y0 >= 0. && r.y1 <= f64::from(desk.size.y), "{text} {r:?}");
        if [
            "Clear selection  ·  Esc",
            MOVE_TO_TRASH,
            "Select all but the oldest",
        ]
        .contains(&text)
        {
            assert!(r.x1 as f32 <= last, "{text} lies on another");
            last = r.x0 as f32;
        }
    }
}

/// The whole way, with the trash of the system.
#[cfg(target_os = "linux")]
#[test]
fn all_but_the_oldest_go_to_the_trash_and_it_stays() {
    let name = "all_but_the_oldest_go_to_the_trash_and_it_stays";
    let Some(home) = at_home(name) else { return };
    let files = [
        ("a new.sh", 1, 1),
        ("b old.sh", 1, 9),
        ("c mid.sh", 1, 5),
        ("d new.sh", 2, 1),
        ("e old.sh", 2, 9),
        ("f alone.sh", 3, 9),
    ];
    let mut desk = duplicates("thin", &files);
    wait_for(&mut desk, "2 groups, up to 3.1 MB can be freed");
    let select = desk.still("Select all but the oldest");
    desk.click(select);
    // One of them is another file by the time it would go.
    std::fs::write(desk.folder.join("d new.sh"), vec![7; LARGE]).unwrap();
    let go = desk.still(MOVE_TO_TRASH);
    desk.click(go);
    assert!(matches!(desk.app.dialog, Some(Dialog::Thin(..))));
    assert_eq!(there(&desk).len(), 6);
    for _ in 0..3 {
        desk.frame(vec![]);
    }
    // The button that goes on has the keyboard.
    desk.press(Key::Enter);
    desk.until(|app| !app.messages.all().is_empty());
    let said = desk.app.messages.all();
    let part = "Moved 2 of 3 items. “d new.sh” was not moved. It is no longer";
    assert!(said.iter().any(|m| m.0.contains(part)), "{said:?}");
    assert_eq!(
        there(&desk),
        ["b old.sh", "d new.sh", "e old.sh", "f alone.sh"]
    );
    let trash = std::fs::read_dir(home.join("data/Trash/files")).unwrap();
    assert_eq!(trash.count(), 2);
    // The list holds what is still there twice.
    wait_for(&mut desk, "1 group, up to 1.0 MB can be freed");
}

#[test]
fn a_typing_mistake_shows_what_was_meant_and_says_so() {
    let names = ["invoice.sh", "invoice 2.sh", "zebra.sh"];
    let mut desk = Desk::new("typo", &names);
    desk.frame(vec![Event::Text("invocie".into())]);
    desk.until(|app| !app.waiting && app.results.total == 2);
    let line = "No matches for “invocie”. Showing “invoice”.";
    // What was typed stays, to be put right or saved.
    assert_eq!(desk.app.query.text, "invocie");
    for (quick, sidebar, size) in [
        (false, true, vec2(1080., 720.)),
        (false, false, place::SMALLEST),
        (true, true, vec2(500., 310.)),
    ] {
        (desk.app.quick, desk.app.prefs.sidebar_expanded) = (quick, sidebar);
        desk.size = size;
        desk.frame(vec![]);
        let told = desk.told(line).unwrap().bounds().unwrap();
        assert!(told.x0 >= 0. && told.x1 <= f64::from(size.x));
        // Not close to the heading, where there is one.
        if sidebar && !quick {
            let head = desk.painted("Close matches").unwrap();
            assert!(head.top() - told.y1 as f32 >= 8., "{told:?} {head}");
        }
        // Above the rows, and over none of them.
        let first = desk.app.results.path(0);
        let name = first.file_name().unwrap().to_str().unwrap();
        let row = desk.told(name).unwrap().bounds().unwrap();
        assert!(told.y1 <= row.y0, "{told:?} {row:?}");
        let status = format!("{line} 2 close matches, selected {name}");
        assert!(desk.told(&status).is_some(), "{status}");
    }
    // Nothing of it stays with the next search.
    let select = Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    desk.app.quick = false;
    desk.app.focus = true;
    desk.frame(vec![]);
    desk.frame(vec![select, Event::Text("zebra".into())]);
    desk.until(|app| !app.waiting && app.results.total == 1);
    assert!(desk.told(line).is_none() && !desk.app.results.loose);
}

#[test]
fn a_mistyped_folder_shows_what_is_in_it_and_says_so() {
    let mut desk = Desk::new("folder-typo", &["zebra.sh"]);
    let mut top = Directory::new(Arc::from(&*desk.folder));
    top.push("Atlas", true, 0, 1);
    let mut atlas = Directory::new(Arc::from(desk.folder.join("Atlas")));
    atlas.push("readme.sh", false, 1, 1);
    let index = Arc::new(Snapshot::from_dirs(vec![top, atlas]));
    desk.app.worker.index(index);
    for (text, want) in [
        ("atals readme", "atlas readme"),
        ("path:atals", "path:atlas"),
        ("atals/readme", "atlas/readme"),
    ] {
        desk.app.query.text.clear();
        desk.app.focus = true;
        desk.frame(vec![]);
        desk.frame(vec![Event::Text(text.into())]);
        let shown = |app: &App| Some(app.results.corrected.as_ref()?.shown.clone());
        desk.until(|app| !app.waiting && shown(app).as_deref() == Some(want));
        assert_eq!(desk.app.results.total, 1, "{text}");
        let line = format!("No matches for “{text}”. Showing “{want}”.");
        assert!(desk.told(&line).is_some(), "{line}");
    }
}

#[test]
fn the_line_about_a_mistake_far_into_a_search_shows_it() {
    let name = "annual report for the whole company and its people report.sh";
    let mut desk = Desk::new("far", &[name]);
    let typed = name.replace("report.sh", "reprot");
    desk.frame(vec![Event::Text(typed.clone())]);
    desk.until(|app| !app.waiting && app.results.total == 1);
    let [line, whole] = desk.app.corrected().unwrap();
    assert_eq!(line, "No matches for “…reprot”. Showing “…report”.");
    // Pointing at it and a screen reader give all of it.
    let right = name.trim_end_matches(".sh");
    assert_eq!(
        whole,
        format!("No matches for “{typed}”. Showing “{right}”.")
    );
    desk.frame(vec![]);
    assert!(desk.told(&whole).is_some());
    let [typed, shown] = actions::apart("anual reprot of all there is to say", "annual report");
    assert_eq!(typed, "“anual reprot of all there is…”");
    assert_eq!(shown, "“annual report”");
}

#[test]
fn enter_before_close_matches_are_seen_opens_none() {
    let mut desk = Desk::new("early", &["invoice.sh", "zebra.sh"]);
    desk.frame(vec![Event::Text("invocie".into()), stroke(Key::Enter)]);
    desk.until(|app| !app.waiting && app.results.total == 1 && app.held_back.is_none());
    assert_eq!(desk.app.dialog, None);
    // They stay on screen until the next are there, which are as new.
    desk.frame(vec![lift(Key::Enter)]);
    desk.frame(vec![Event::Text("e".into()), stroke(Key::Enter)]);
    desk.until(|app| !app.waiting && app.held_back.is_none());
    assert!(desk.app.results.loose || desk.app.results.total == 0);
    desk.frame(vec![lift(Key::Enter)]);
    assert_eq!(desk.app.dialog, None);
    // Once there, the first of them opens like any other.
    desk.frame(vec![stroke(Key::Backspace)]);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.press(Key::Enter);
    assert!(desk.asked().unwrap().ends_with("invoice.sh"));
}

// The folder of the test with others in it, and what each of those holds.
fn shelves(desk: &mut Desk, folders: &[(&str, &[&str])]) {
    let mut top = Directory::new(Arc::from(&*desk.folder));
    let mut all = vec![];
    for (name, files) in folders {
        top.push(name, true, 0, 1);
        let mut dir = Directory::new(Arc::from(&*desk.folder.join(name)));
        for file in *files {
            dir.push(file, false, 10, 1);
        }
        all.push(dir);
    }
    all.insert(0, top);
    let total = all.iter().map(|d| d.entries.len()).sum::<usize>();
    let index = Arc::new(Snapshot::from_dirs(all));
    desk.app.worker.index(index);
    desk.until(|app| !app.waiting && app.results.snapshot.count == total);
}

fn rows(desk: &Desk) -> Vec<String> {
    let results = &desk.app.results;
    let all = (0..results.hits.len()).map(|i| actions::name(&results.path(i)));
    let mut all: Vec<_> = all.collect();
    all.sort();
    all
}

fn type_in(desk: &mut Desk, text: &str) {
    desk.frame(vec![Event::Text(text.into())]);
    desk.until(|app| !app.waiting);
}

fn choose(desk: &mut Desk, at: Pos2, entry: &str) {
    desk.click_with(PointerButton::Secondary, at);
    for _ in 0..3 {
        desk.frame(vec![]);
    }
    let entry = desk.painted(entry).unwrap().center();
    desk.click(entry);
}

#[test]
fn a_search_is_limited_to_the_folder_chosen_in_its_menu() {
    let mut desk = Desk::new("within", &[]);
    let folders: [(&str, &[&str]); 2] = [("Reports", &["tax.sh", "plan.sh"]), ("Old", &["tax.sh"])];
    shelves(&mut desk, &folders);
    let reports = desk.folder.join("Reports");
    // Found among folders only, which its files are not.
    desk.app.query.kind = Some(Kind::Folder);
    type_in(&mut desk, "rep");
    desk.until(|app| app.results.total == 1);
    let row = desk.row(0);
    choose(&mut desk, row, "Search in this folder");
    desk.until(|app| !app.waiting && app.asked.scope.is_some());
    assert_eq!(desk.app.query.scope.as_ref(), Some(&reports));
    assert_eq!((&*desk.app.query.text, desk.app.query.kind), ("", None));
    assert_eq!(rows(&desk), ["plan.sh", "tax.sh"]);
    // What is typed next goes in the box.
    type_in(&mut desk, "tax");
    assert_eq!(desk.app.query.text, "tax");
    assert_eq!(rows(&desk), ["tax.sh"]);
    let chip = desk.told("Remove Reports filter").unwrap();
    assert_eq!(chip.description(), reports.to_str());
    let chip = desk.find("Remove Reports filter").unwrap();
    desk.click(chip);
    desk.until(|app| !app.waiting && app.asked.scope.is_none());
    assert_eq!(rows(&desk), ["tax.sh", "tax.sh"]);

    // From disk usage, which it leaves.
    let ctx = desk.ctx.clone();
    desk.app.show_usage(&ctx, None);
    let name = "Reports, 20 B, 67% of everything";
    wait_for(&mut desk, name);
    let area = desk.still(name);
    choose(&mut desk, area, "Search in this folder");
    desk.until(|app| !app.waiting && app.asked.scope.is_some());
    assert!(desk.app.disk.is_none());
    assert_eq!(desk.app.query.scope.as_ref(), Some(&reports));
    // The quick window keeps the place, and says so.
    type_in(&mut desk, "tax");
    let ctx = desk.ctx.clone();
    desk.app.switch_mode(&ctx, true);
    assert!(desk.painted("Only").is_some() && desk.painted("Reports").is_some());
    assert!(desk.painted("1 result").is_some());
    let chip = desk.find("Remove Reports filter").unwrap();
    desk.click(chip);
    desk.until(|app| !app.waiting && app.results.total == 2);
    assert!(desk.painted("Only").is_none());
    assert!(desk.painted("2 results").is_some());
    // The menu there opens the full window.
    desk.app.act(&ctx, Action::Within, vec![reports]);
    assert!(!desk.app.quick);
}

#[test]
fn a_folder_that_is_gone_is_said_to_be() {
    let mut desk = Desk::new("gone", &[]);
    shelves(&mut desk, &[("Reports", &["tax.sh"]), ("Empty", &[])]);
    let ctx = desk.ctx.clone();
    let reports = desk.folder.join("Reports");
    desk.app.search_in(&ctx, reports.clone());
    desk.until(|app| !app.waiting && app.results.total == 1);
    // Renamed by another program.
    shelves(&mut desk, &[("Papers", &["tax.sh"]), ("Empty", &[])]);
    desk.until(|app| app.results.total == 0);
    let about = "“Reports” was renamed, moved or deleted, or is left out of the index.";
    assert!(desk.painted("This folder is not there").is_some() && desk.painted(about).is_some());
    let status = format!("0 results. {about}");
    assert!(desk.told(&status).is_some());
    // The quick window says it too.
    desk.app.switch_mode(&ctx, true);
    assert!(desk.painted(about).is_some());
    desk.app.switch_mode(&ctx, false);
    let button = desk.still("Search everywhere");
    desk.click(button);
    assert_eq!(desk.app.query.scope, None);
    desk.until(|app| !app.waiting && app.results.total == 3);
    // There, but with nothing in it.
    desk.app.search_in(&ctx, desk.folder.join("Empty"));
    desk.until(|app| !app.waiting && app.results.total == 0);
    assert!(desk.painted("Nothing in this folder").is_some());
    assert!(desk.find("Search everywhere").is_some() && desk.find("Add a drive").is_none());
    type_in(&mut desk, "tax");
    let only = "Only “Empty” is searched. Try a shorter name or remove a filter.";
    assert!(desk.painted(only).is_some());
    // Listed by its parent and not read.
    let mut top = Directory::new(Arc::from(&*desk.folder));
    top.push("Reports", true, 0, 1);
    let index = Arc::new(Snapshot::from_dirs(vec![top]));
    desk.app.query.scope = Some(reports.clone());
    desk.app.worker.index(index);
    desk.until(|app| app.scope_gone() == Some(scope::Gone::Shut));
    // Left out, or in no location, as after a change in Settings.
    desk.app.config.excluded = vec![reports];
    assert_eq!(desk.app.scope_gone(), Some(scope::Gone::Excluded));
    let edges = ["Search everywhere", "Open settings"].map(|b| desk.told(b).unwrap());
    let [left, right] = edges.map(|n| n.bounds().unwrap());
    assert!(left.x1 < right.x0, "{left:?} {right:?}");
    desk.app.config.excluded.clear();
    desk.app.config.roots = vec!["/elsewhere".into()];
    assert!(desk.find("Open settings").is_some());
    desk.app.settle_scope();
    assert_eq!(desk.app.query.scope, None);
    assert!(warned(
        &desk,
        "“Reports” is in none of your search locations"
    ));
}

#[test]
fn both_filters_can_be_removed_in_the_smallest_window() {
    let mut desk = Desk::new("chips", &["a.sh"]);
    desk.size = place::SMALLEST;
    desk.app.query.kind = Some(Kind::Document);
    desk.app.query.scope = Some(desk.folder.join("Reports of the year 2026"));
    desk.app.query.text = "zebra".into();
    for open in [false, true] {
        desk.app.prefs.sidebar_expanded = open;
        for _ in 0..3 {
            desk.frame(vec![]);
        }
        let mut last = 0.;
        for name in ["Documents", "Reports of the year 2026"] {
            let chip = desk.told(&format!("Remove {name} filter")).expect(name);
            let r = chip.bounds().unwrap();
            assert!(r.x0 >= last && r.x1 - r.x0 > 80., "{open} {name} {r:?}");
            last = r.x1;
        }
        let export = desk.told("Export all results");
        let edge = export.map_or(f64::from(desk.size.x), |n| n.bounds().unwrap().x0);
        assert!(!open || last <= edge, "{last} {edge}");
    }
}

#[test]
fn saved_searches_that_look_the_same_show_where_they_differ() {
    let mut desk = Desk::new("twins", &["a.sh"]);
    let saved = |place: &str, kind| saved::Saved {
        text: "tax".into(),
        place: Some(place.split('/').collect()),
        kind,
        ..Default::default()
    };
    desk.app.prefs.saved = vec![
        saved("a/Work/Reports", None),
        saved("a/Documents/Reports", None),
        // Told apart by its icon already.
        saved("a/Old/Reports", Some(Kind::Image)),
        saved("ClientA/2026/Taxes", None),
        saved("ClientB/2026/Taxes", None),
        saved("a/Plans", None),
    ];
    let shown = desk.app.prefs.saved.iter().map(|s| {
        let place = desk.app.saved_place(s, &desk.app.prefs.saved);
        place.replace(std::path::MAIN_SEPARATOR, "/")
    });
    let shown: Vec<_> = shown.collect();
    let right = [
        "Work/Reports",
        "Documents/Reports",
        "Reports",
        "ClientA/…/Taxes",
        "ClientB/…/Taxes",
        "Plans",
    ];
    assert_eq!(shown, right);
}

#[test]
fn a_search_without_words_is_saved_by_its_kind_or_folder() {
    let mut desk = Desk::new("bare", &["a.sh"]);
    desk.app.prefs.sidebar_expanded = true;
    // Nothing chosen and only spaces typed is nothing to save.
    desk.app.query.text = "  ".into();
    desk.app.query.sort = Sort::Size;
    let button = desk.find("Save search").unwrap();
    desk.click(button);
    assert!(warned(
        &desk,
        "Type a search or choose a kind or folder to save it"
    ));
    assert!(desk.app.prefs.saved.is_empty());
    // In the list each has a name.
    let folder = desk.folder.join("Trips");
    let saved = |kind, place| saved::Saved {
        kind,
        place,
        ..Default::default()
    };
    desk.app.prefs.saved = vec![
        saved(Some(Kind::Video), Some(folder.clone())),
        saved(None, Some(folder.clone())),
    ];
    for expanded in [true, false] {
        desk.app.prefs.sidebar_expanded = expanded;
        for (name, kind) in [("Videos", Some(Kind::Video)), ("All files", None)] {
            let about = format!("{name}, In {}", folder.display());
            let node = desk.described(&about).expect(name);
            assert_eq!(node.label(), Some(name));
            let r = node.bounds().unwrap();
            desk.app.query = Query::default();
            desk.click(pos2((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.));
            assert!(desk.app.query == saved(kind, Some(folder.clone())).query());
            let keep = desk.told("Unsave search");
            assert!(keep.is_some(), "{name}");
        }
    }
}

#[test]
fn a_mount_point_without_its_drive_is_not_called_deleted() {
    let mut desk = Desk::new("mount", &["a.sh"]);
    let drive = desk.folder.join("drive");
    desk.app.config.roots.push(drive.clone());
    desk.app.query.scope = Some(drive.join("Reports"));
    shelves(&mut desk, &[("drive", &[])]);
    assert_eq!(desk.app.scope_gone(), Some(scope::Gone::Away));
    // With other things on it the folder itself is what is missing.
    shelves(&mut desk, &[("drive", &["tax.sh"])]);
    assert_eq!(desk.app.scope_gone(), Some(scope::Gone::Missing));
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_renamed_or_moved_outside_the_app_is_followed() {
    let name = "a_folder_renamed_or_moved_outside_the_app_is_followed";
    let Some(home) = at_home(name) else { return };
    let mut desk = Desk::new("follow", &[]);
    let [old, new, deep] = ["Reports", "Papers", "Old/2025"].map(|n| desk.folder.join(n));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::create_dir_all(old.join("May")).unwrap();
    std::fs::write(old.join("May/tax.sh"), "1").unwrap();
    if biteverything::moves::mark(&old).is_none() {
        println!("follow: folders cannot be told apart here");
        return;
    }
    let file = preferences::local("places.json").unwrap();
    assert!(file.starts_with(&home));
    let ready = |app: &App| !app.waiting && !app.loading && !app.results.snapshot.scanning;
    desk.app.restart(true);
    desk.until(ready);
    // Without words, one for the folder and one for another in it.
    let within = |place: PathBuf| Query {
        scope: Some(place),
        ..Query::default()
    };
    desk.app.query = within(old.join("May"));
    desk.app.bookmark();
    desk.app.query = within(old.clone());
    desk.app.bookmark();
    desk.until(|app| app.results.total == 2);
    let kept = |file: &Path, path: &Path| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.contains(&format!("{:?}", path.display().to_string()))
    };
    desk.until(|_| kept(&file, &old) && kept(&file, &old.join("May")));

    // Another name, and the search on screen and the saved ones go with it.
    std::fs::rename(&old, &new).unwrap();
    desk.until(|app| app.query.scope.as_ref() == Some(&new) && app.results.total == 2);
    let places = |desk: &Desk| -> Vec<_> {
        let saved = desk.app.prefs.saved.iter();
        saved.map(|s| s.place.clone().unwrap()).collect()
    };
    assert_eq!(places(&desk), [new.join("May"), new.clone()]);
    assert_eq!(
        preferences::Preferences::load().0.saved,
        desk.app.prefs.saved
    );
    let said = desk.app.messages.all();
    assert!(said.iter().any(|m| m.0.contains("follow.")), "{said:?}");
    desk.until(|_| kept(&file, &new) && !kept(&file, &old));

    // Moved and renamed at once while the app does not run.
    desk.app.worker.finish();
    let there = deep.join("Archive");
    std::fs::rename(&new, &there).unwrap();
    // A folder of the old name is another one, and so is none of its own.
    std::fs::create_dir_all(new.join("May")).unwrap();
    std::fs::remove_dir(new.join("May")).unwrap();
    std::fs::remove_dir(&new).unwrap();
    desk.app.follow = Default::default();
    desk.app.query = Query::default();
    desk.app.restart(false);
    desk.until(|app| app.prefs.saved[1].place.as_ref() == Some(&there));
    assert_eq!(places(&desk), [there.join("May"), there.clone()]);

    // With its drive away it stays where it is.
    desk.app.query = desk.app.prefs.saved[1].query();
    desk.until(|app| app.results.total == 2);
    let away = desk.folder.with_extension("away");
    std::fs::rename(&desk.folder, &away).unwrap();
    desk.until(|app| app.scope_gone() == Some(scope::Gone::Away));
    assert_eq!(places(&desk)[1], there);
    std::fs::rename(&away, &desk.folder).unwrap();
    desk.until(|app| app.scope_gone().is_none() && app.results.total == 2);

    // In the trash it is gone, and said to be.
    let bin = desk.folder.join(".Trash-1000/files");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::rename(&there, bin.join("Archive")).unwrap();
    let begun = Instant::now();
    desk.until(|app| {
        app.scope_gone() == Some(scope::Gone::Missing) && begun.elapsed() > Duration::from_secs(3)
    });
    assert_eq!(places(&desk)[1], there);
    assert!(texts(&mut desk).contains("This folder is not there"));
    // Taken out again it is found, under any name.
    std::fs::rename(bin.join("Archive"), &old).unwrap();
    desk.until(|app| app.query.scope.as_ref() == Some(&old) && app.results.total == 2);

    // The system may give the drive another number at the next start. A new
    // name given from then on is followed all the same.
    desk.until(|_| kept(&file, &old) && kept(&file, &old.join("May")));
    desk.app.worker.finish();
    let text = std::fs::read_to_string(&file).unwrap();
    let other = text.replace("\"volume\": ", "\"volume\": 7");
    assert_ne!(text, other);
    std::fs::write(&file, other).unwrap();
    desk.app.follow = Default::default();
    desk.app.restart(false);
    desk.until(ready);
    let whole = |text: &str| serde_json::from_str::<serde_json::Value>(text).ok();
    desk.until(|_| whole(&std::fs::read_to_string(&file).unwrap()) == whole(&text));
    std::fs::rename(&old, &new).unwrap();
    desk.until(|app| app.query.scope.as_ref() == Some(&new) && app.results.total == 2);
    desk.until(|_| kept(&file, &new) && kept(&file, &new.join("May")));
    assert_eq!(places(&desk), [new.join("May"), new.clone()]);

    // Preferences that could not be opened say nothing of the places.
    let prefs = file.with_file_name("preferences.json");
    std::fs::remove_file(&prefs).unwrap();
    std::fs::create_dir(&prefs).unwrap();
    let saved = std::mem::take(&mut desk.app.prefs.saved);
    assert!(preferences::Preferences::load().1.is_some() && preferences::unread());
    desk.app.query = Query::default();
    desk.app.follow = Default::default();
    desk.frame(vec![]);
    desk.until(ready);
    desk.frame(vec![]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(kept(&file, &new));
    desk.app.prefs.saved = saved;
    desk.app.follow = Default::default();

    // With no saved search of a folder there is no file either.
    for _ in 0..2 {
        desk.app.query = desk.app.prefs.saved[0].query();
        desk.app.bookmark();
    }
    desk.until(|_| !file.exists());
    desk.app.worker.finish();
}

#[cfg(target_os = "linux")]
#[test]
fn saved_searches_come_back_with_their_kind_place_and_order() {
    let name = "saved_searches_come_back_with_their_kind_place_and_order";
    let Some(home) = at_home(name) else { return };
    let mut desk = Desk::new("saved", &[]);
    shelves(&mut desk, &[("Reports", &["tax.sh"]), ("Old", &["tax.sh"])]);
    desk.app.prefs.sidebar_expanded = true;
    let file = platform::config()
        .unwrap()
        .with_file_name("preferences.json");
    assert!(file.starts_with(&home));
    let (reports, old) = (desk.folder.join("Reports"), desk.folder.join("Old"));
    let find = |scope: Option<&PathBuf>, kind| Query {
        text: "tax".into(),
        scope: scope.cloned(),
        kind,
        ..Query::default()
    };
    let by_size = Query {
        sort: Sort::Size,
        descending: true,
        ..find(Some(&reports), None)
    };
    let all = [
        find(None, None),
        find(Some(&reports), None),
        find(Some(&old), None),
        find(None, Some(Kind::Image)),
    ];
    for query in &all {
        desk.app.query = query.clone();
        let button = desk.find("Save search").unwrap();
        desk.click(button);
        assert!(desk.find("Unsave search").is_some());
    }
    assert_eq!(desk.app.prefs.saved.len(), 4);
    // The same in another order is not a fifth.
    desk.app.query = by_size.clone();
    let button = desk.find("Save this order").unwrap();
    desk.click(button);
    assert_eq!(desk.app.prefs.saved.len(), 4);

    // As the next launch, and as an older version reads them.
    let words = |bytes: &[u8]| {
        let old: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        old["saved"].clone()
    };
    let four = serde_json::json!(["tax", "tax", "tax", "tax"]);
    assert_eq!(words(&std::fs::read(&file).unwrap()), four);
    let (prefs, told) = preferences::Preferences::load();
    assert!(told.is_none() && prefs.saved == desk.app.prefs.saved);
    // The older one changes a setting and writes only what it knows.
    let mut other = prefs.clone();
    other.theme = "Dark".into();
    other.save().unwrap();
    let (prefs, _) = preferences::Preferences::load();
    assert!(prefs.theme == "Dark" && prefs.saved == desk.app.prefs.saved);

    // How they differ is there to be seen, and the rest when pointed at.
    let seen = texts(&mut desk);
    assert!(
        seen.contains("\nReports\n") && seen.contains("\nOld\n"),
        "{seen}"
    );
    let saved = desk.app.prefs.saved[1].clone();
    let whole = format!("tax\nIn {}\nSorted by: Largest first", reports.display());
    assert_eq!(saved.whole(), whole);
    // A click brings all of it back.
    desk.app.query = Query::default();
    desk.frame(vec![]);
    // The sidebar is painted before the list, which has the folder too.
    let place = desk.shapes().iter().find_map(|s| match s {
        Shape::Text(t) if t.galley.text() == "Reports" => Some(s.visual_bounding_rect()),
        _ => None,
    });
    desk.click(place.unwrap().center());
    assert!(desk.app.query == by_size);

    // Saved in both files or in neither.
    desk.app.prefs.save().unwrap();
    let more = file.with_file_name("searches.json");
    let (words, kept) = (std::fs::read(&file).unwrap(), desk.app.prefs.saved.clone());
    let rest = std::fs::read(&more).unwrap();
    std::fs::remove_file(&more).unwrap();
    std::fs::create_dir_all(more.join("in the way")).unwrap();
    desk.app.query = find(Some(&old), Some(Kind::Image));
    desk.app.bookmark();
    assert!(warned(&desk, "Could not save searches."));
    assert_eq!(std::fs::read(&file).unwrap(), words);
    assert_eq!(desk.app.prefs.saved, kept);
    std::fs::remove_dir_all(&more).unwrap();
    std::fs::write(&more, rest).unwrap();

    // A new name given here goes for its saved searches as well.
    let new = desk.folder.join("Papers");
    std::fs::create_dir(&reports).unwrap();
    desk.app.query = Query {
        text: "rep".into(),
        kind: Some(Kind::Folder),
        ..Query::default()
    };
    desk.frame(vec![]);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.click(desk.row(0));
    desk.press(Key::F2);
    desk.call_it("Papers");
    desk.until(|app| app.renamed.is_some());
    assert!(new.is_dir() && !reports.exists());
    assert_eq!(desk.app.prefs.saved[1].place.as_ref(), Some(&new));
    assert_eq!(
        preferences::Preferences::load().0.saved,
        desk.app.prefs.saved
    );
    // And for the place searched, also one further down.
    desk.app.query = Query {
        scope: Some(reports.join("2026")),
        ..by_size.clone()
    };
    desk.app.follow_name(&reports, &new);
    assert_eq!(desk.app.query.scope, Some(new.join("2026")));
    desk.app.query.scope = Some(new.clone());

    // Refresh keeps the place, and so does saving Settings.
    desk.until(|app| !app.waiting);
    std::fs::write(new.join("tax.sh"), "1").unwrap();
    desk.app.restart(true);
    assert_eq!(desk.app.query.scope.as_ref(), Some(&new));
    desk.until(|app| !app.waiting && !app.results.snapshot.scanning && app.results.total == 1);
    // Moved to another drive, which a copy stands for, while it is searched.
    let copy = desk.folder.join("Else");
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("tax.sh"), "1").unwrap();
    std::fs::remove_dir_all(&new).unwrap();
    desk.until(|app| app.scope_gone() == Some(scope::Gone::Missing) && app.results.total == 0);
    // Back again, it is searched again.
    std::fs::rename(&copy, &new).unwrap();
    desk.until(|app| app.scope_gone().is_none() && app.results.total == 1);
    // As a drive that goes, and comes back.
    let away = desk.folder.with_extension("away");
    std::fs::rename(&desk.folder, &away).unwrap();
    desk.until(|app| app.scope_gone() == Some(scope::Gone::Away) && app.results.total == 0);
    // Read afresh without it, nothing of it is set aside.
    desk.app.restart(true);
    desk.until(|app| !app.loading && !app.results.snapshot.scanning);
    assert!(!desk.app.results.snapshot.set_aside(&new));
    assert_eq!(desk.app.scope_gone(), Some(scope::Gone::Away));
    std::fs::rename(&away, &desk.folder).unwrap();
    desk.until(|app| app.scope_gone().is_none() && app.results.total == 1);
    // A location taken off takes the place with it.
    desk.app.config.roots = vec![home.join("nothing")];
    desk.app.restart(false);
    assert_eq!(desk.app.query.scope, None);
    desk.app.worker.finish();

    // Removed one by one, the last in the file is the one with words alone.
    for i in [3, 2, 1] {
        desk.app.query = desk.app.prefs.saved[i].query();
        desk.app.bookmark();
        assert_eq!(desk.app.prefs.saved.len(), i);
    }
    assert!(!file.with_file_name("searches.json").exists());
}

#[cfg(target_os = "linux")]
fn recent(desk: &Desk) -> Vec<&str> {
    let all = desk.app.recent.all.iter();
    all.map(|s| &*s.text).collect()
}

// Type these words in place of what is there, and leave them for a while.
#[cfg(target_os = "linux")]
fn rest_on(desk: &mut Desk, text: &str) {
    desk.app.query.text = text.into();
    desk.frame(vec![]);
    desk.until(|app| !app.waiting);
    let long_ago = Instant::now().checked_sub(Duration::from_secs(60));
    desk.app.recent.since = long_ago;
}

// The recent searches as the next start finds them.
#[cfg(target_os = "linux")]
fn next_start(desk: &mut Desk) {
    desk.app.finish_recent();
    desk.app.recent = Default::default();
    desk.app.query = Query::default();
    desk.app.asked = Query::default();
    desk.app.load_recent();
    desk.app.focus = true;
    desk.until(|app| !app.waiting);
}

#[cfg(target_os = "linux")]
#[test]
fn searches_that_were_used_are_kept_and_no_part_of_one() {
    let name = "searches_that_were_used_are_kept_and_no_part_of_one";
    let Some(home) = at_home(name) else { return };
    let mut desk = Desk::new("recent", &["invoice.sh", "tax 2025.sh", "tax 2026.sh"]);
    desk.app.prefs.recent_searches = true;
    let file = preferences::local("recent.json").unwrap();
    assert!(file.starts_with(&home));
    // Letters on the way to a word, and one that is gone at once.
    for letter in ["i", "n", "v"] {
        type_in(&mut desk, letter);
    }
    desk.press(Key::Escape);
    assert_eq!(recent(&desk), [""; 0]);
    // A pause before more is typed, and words nothing has.
    rest_on(&mut desk, "tax");
    rest_on(&mut desk, "tax 2025");
    assert_eq!(recent(&desk), [""; 0]);
    // Taken away letter by letter they stay to be told of, until others come.
    for text in ["tax 202", "tax 20", "tax 2"] {
        desk.app.query.text = text.into();
        desk.frame(vec![]);
        assert_eq!(recent(&desk), [""; 0]);
    }
    rest_on(&mut desk, "tax 2026");
    assert_eq!(recent(&desk), ["tax 2025"]);
    desk.press(Key::Escape);
    assert_eq!(recent(&desk), ["tax 2026", "tax 2025"]);
    rest_on(&mut desk, "zebra");
    desk.press(Key::Escape);
    assert_eq!(recent(&desk), ["tax 2026", "tax 2025"]);
    // Something is done with a result, so there is nothing to wait for.
    type_in(&mut desk, "invoice");
    desk.until(|app| app.results.total == 1);
    desk.press(Key::F3);
    desk.app.dialog = None;
    assert_eq!(recent(&desk), ["invoice", "tax 2026", "tax 2025"]);
    // What is still on screen when the app ends is not lost.
    rest_on(&mut desk, "tax");
    next_start(&mut desk);
    let kept = ["tax", "invoice", "tax 2026", "tax 2025"];
    assert_eq!(recent(&desk), kept);
    // Not with the disk usage view, whose files nobody searched for.
    let ctx = desk.ctx.clone();
    desk.app.query.text = "2025".into();
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.app.show_usage(&ctx, None);
    let path = desk.folder.join("tax 2025.sh");
    desk.app.act(&ctx, Action::Copy, vec![path]);
    assert_eq!(recent(&desk), kept);
    desk.app.disk = None;

    // What cannot be written is told, and written with the next.
    desk.app.recent = Default::default();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    desk.app.searched();
    let why = "Could not save recent searches.";
    desk.until(|app| app.messages.all().iter().any(|m| m.0.starts_with(why)));
    std::fs::remove_dir_all(&file).unwrap();
    // The other files stay as they are when it is turned off, and it goes.
    desk.app.query.text = "tax".into();
    desk.until(|app| !app.waiting);
    desk.app.searched();
    next_start(&mut desk);
    assert_eq!(recent(&desk), ["tax", "2025"]);
    assert!(file.exists());
    desk.app.settings(&ctx);
    desk.app.options.recent_searches = false;
    desk.app.save_options(&ctx).unwrap();
    desk.app.dialog = None;
    rest_on(&mut desk, "invoice");
    desk.app.searched();
    assert_eq!(recent(&desk), [""; 0]);
    desk.app.finish_recent();
    assert!(!file.exists() && file.with_file_name("preferences.json").exists());
}

// Until the results are there and the search box has the keys.
#[cfg(target_os = "linux")]
fn settled(desk: &mut Desk) {
    desk.frame(vec![]);
    // The frame that giving it the keys asks for.
    desk.frame(vec![]);
    desk.until(|app| !app.waiting);
}

#[cfg(target_os = "linux")]
#[test]
fn a_recent_search_is_had_back_by_keys_and_by_pointer() {
    if at_home("a_recent_search_is_had_back_by_keys_and_by_pointer").is_none() {
        return;
    }
    let mut desk = Desk::new("back", &["a.sh", "b.sh"]);
    shelves(&mut desk, &[("Reports", &["tax.sh"]), ("Old", &["tax.sh"])]);
    desk.app.prefs.recent_searches = true;
    let tax = saved::Saved {
        text: "tax".into(),
        kind: Some(Kind::Code),
        place: Some(desk.folder.join("Reports")),
        sort: Sort::Size,
        descending: true,
    };
    let all = vec![saved::Saved::from("old".to_owned()), tax.clone()];
    let ctx = desk.ctx.clone();
    let title = "Recent searches";
    for (quick, size) in [
        (false, vec2(1080., 720.)),
        (false, place::SMALLEST),
        (true, vec2(500., 310.)),
    ] {
        desk.size = size;
        desk.app.switch_mode(&ctx, quick);
        desk.app.query = Query::default();
        desk.app.set_recent(all.clone());
        settled(&mut desk);
        // It does not stand in front of the files on its own.
        assert!(desk.painted(title).is_none());
        desk.press(Key::ArrowDown);
        assert!(desk.painted(title).is_some());
        let row = desk.told("tax").unwrap();
        assert_eq!(row.role(), accesskit::Role::Button);
        let about = row.description().unwrap();
        assert!(about.contains("Code") && about.contains("Largest first"));
        assert!(row.bounds().unwrap().y1 <= f64::from(size.y));
        assert!(
            desk.painted("Code  ·  in Reports  ·  Largest first")
                .is_some()
        );
        desk.press(Key::ArrowDown);
        desk.press(Key::Enter);
        assert!(desk.app.query == tax.query() && desk.app.dialog.is_none());
        assert!(desk.painted(title).is_none());
        settled(&mut desk);
        // Escape puts the list away and nothing else, and Down is for the
        // files then.
        desk.app.query = Query::default();
        settled(&mut desk);
        desk.press(Key::ArrowDown);
        desk.press(Key::Escape);
        assert!(desk.painted(title).is_none() && !desk.app.row_focus);
        assert!(desk.asked.is_empty());
        desk.press(Key::ArrowDown);
        assert!(desk.painted(title).is_none() && desk.app.row_focus);
        // A click in the box brings it, and typing takes it away.
        desk.click(pos2(if quick { 200. } else { 400. }, 34.));
        assert!(desk.painted(title).is_some());
        desk.press(Key::ArrowDown);
        type_in(&mut desk, "o");
        assert_eq!(desk.app.query.text, "o");
        assert!(desk.painted(title).is_none());
        desk.press(Key::Backspace);
        assert!(desk.painted(title).is_some());
        let row = desk.find("tax").unwrap();
        desk.click(row);
        assert!(desk.app.query == tax.query());
    }
    // Past the last row the files come, from the first of them.
    desk.size = vec2(1080., 720.);
    desk.app.switch_mode(&ctx, false);
    desk.app.query = Query::default();
    settled(&mut desk);
    for _ in 0..3 {
        desk.press(Key::ArrowDown);
    }
    assert!(desk.painted(title).is_none());
    assert!(desk.app.row_focus && desk.app.selected == 0);
    // Where a kind is chosen, they are what is looked at.
    desk.app.query.kind = Some(Kind::Folder);
    desk.app.focus = true;
    settled(&mut desk);
    desk.press(Key::ArrowDown);
    assert!(desk.painted(title).is_none() && desk.app.row_focus);

    // Off one by one, and all at once.
    desk.app.query = Query::default();
    desk.app.focus = true;
    settled(&mut desk);
    desk.press(Key::ArrowDown);
    desk.press(Key::Delete);
    assert_eq!(recent(&desk), ["tax"]);
    desk.press(Key::Delete);
    assert!(recent(&desk).is_empty() && desk.painted(title).is_none());
    desk.app.set_recent(all.clone());
    desk.press(Key::ArrowDown);
    let cross = desk.told("Remove from recent searches").unwrap();
    let (off, r) = (cross.description().unwrap(), cross.bounds().unwrap());
    desk.click(pos2(r.x0 as f32 + 9., r.y0 as f32 + 9.));
    let left = if off == "tax" { "old" } else { "tax" };
    assert_eq!(recent(&desk), [left]);
    assert_eq!(desk.app.query.text, "");
    let clear = desk.find("Clear all recent searches").unwrap();
    desk.click(clear);
    assert!(recent(&desk).is_empty() && desk.painted(title).is_none());
    // The keys are the search box's again.
    type_in(&mut desk, "tax");
    assert_eq!(desk.app.query.text, "tax");
}

#[cfg(target_os = "linux")]
#[test]
fn the_search_box_has_the_keys_once_it_is_gone_to() {
    if at_home("the_search_box_has_the_keys_once_it_is_gone_to").is_none() {
        return;
    }
    let mut desk = Desk::new("box", &["a.sh", "b.sh"]);
    desk.app.prefs.recent_searches = true;
    desk.app.set_recent(vec!["tax".to_owned().into()]);
    let title = "Recent searches";
    let find = Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    for escape in [false, true] {
        // Another each time, as twice on one opens it.
        desk.click(desk.row(usize::from(escape)));
        assert!(desk.app.row_focus && desk.painted(title).is_none());
        if escape {
            desk.press(Key::Escape);
        } else {
            desk.frame(vec![find.clone()]);
            assert!(desk.painted(title).is_some());
            desk.press(Key::Escape);
        }
        settled(&mut desk);
        assert!(!desk.app.row_focus);
        // Neither key is for the row clicked before.
        desk.press(Key::Delete);
        assert!(desk.app.dialog.is_none(), "{:?}", desk.app.dialog);
        desk.frame(vec![stroke(Key::Space), Event::Text(" ".into())]);
        assert!(desk.app.dialog.is_none(), "{:?}", desk.app.dialog);
        assert_eq!(desk.app.query.text, " ");
        desk.app.query = Query::default();
        settled(&mut desk);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn down_brings_recent_searches_again_the_next_time_quick_search_is_called() {
    let name = "down_brings_recent_searches_again_the_next_time_quick_search_is_called";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("again", &["a.sh", "b.sh"]);
    let called = Arc::new(AtomicBool::new(false));
    desk.app.called = Some(called.clone());
    desk.app.prefs.recent_searches = true;
    desk.app.set_recent(vec!["tax".to_owned().into()]);
    desk.size = vec2(500., 310.);
    let title = "Recent searches";
    // Put away by Escape, and by going past its last row.
    for keys in [&[Key::Escape][..], &[Key::ArrowDown]] {
        called.store(true, Ordering::Release);
        settled(&mut desk);
        desk.press(Key::ArrowDown);
        assert!(desk.painted(title).is_some());
        for key in keys {
            desk.press(*key);
        }
        assert!(desk.painted(title).is_none());
        desk.press(Key::Escape);
        desk.minimized = true;
        desk.frame(vec![]);
        desk.minimized = false;
    }
    called.store(true, Ordering::Release);
    settled(&mut desk);
    desk.press(Key::ArrowDown);
    assert!(desk.painted(title).is_some());
}

#[cfg(target_os = "linux")]
#[test]
fn a_search_is_listed_once_when_its_folder_takes_the_name_of_another() {
    let name = "a_search_is_listed_once_when_its_folder_takes_the_name_of_another";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("twice", &["a.sh"]);
    desk.app.prefs.recent_searches = true;
    let [site, new] = ["Site", "Site new"].map(|n| desk.folder.join(n));
    let tax = |place: &Path| saved::Saved {
        place: Some(place.to_owned()),
        ..saved::Saved::from("tax".to_owned())
    };
    let other = saved::Saved::from("tax".to_owned());
    let all = vec![tax(&new), other.clone(), tax(&site)];
    desk.app.set_recent(all.clone());
    desk.app.save_searches(all).unwrap();
    desk.app.follow_name(&new, &site);
    let once = [tax(&site), other];
    assert!(desk.app.recent.all == once && desk.app.prefs.saved == once);
    desk.app.finish_recent();
}

#[cfg(target_os = "linux")]
#[test]
fn recent_searches_that_cannot_be_deleted_are_not_said_to_be_off() {
    let name = "recent_searches_that_cannot_be_deleted_are_not_said_to_be_off";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("held", &["a.sh"]);
    let ctx = desk.ctx.clone();
    desk.app.prefs.recent_searches = true;
    desk.app.prefs.save().unwrap();
    // A folder in its place cannot be deleted, as a file that is held.
    let file = preferences::local("recent.json").unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    desk.app.settings(&ctx);
    desk.app.options.recent_searches = false;
    let why = desk.app.save_options(&ctx).unwrap_err();
    assert!(
        why.starts_with("Could not delete recent searches."),
        "{why}"
    );
    let on = |desk: &Desk| {
        let saved = file.with_file_name("preferences.json");
        let saved = std::fs::read_to_string(saved).unwrap();
        assert_eq!(
            saved.contains("\"recent_searches\": true"),
            desk.app.prefs.recent_searches
        );
        desk.app.prefs.recent_searches
    };
    assert!(on(&desk));
    // It can be once nothing is in the way, and what is said is so.
    std::fs::remove_dir_all(&file).unwrap();
    desk.app.set_recent(vec!["tax".to_owned().into()]);
    desk.app.save_options(&ctx).unwrap();
    assert!(!on(&desk) && !file.exists());
    desk.app.finish_recent();
    // Where the preferences cannot be saved after that, the searches stay.
    desk.app.prefs.recent_searches = true;
    desk.app.set_recent(vec!["tax".to_owned().into()]);
    desk.until(|_| file.exists());
    let saved = file.with_file_name("preferences.json");
    std::fs::remove_file(&saved).unwrap();
    std::fs::create_dir_all(saved.join("in the way")).unwrap();
    desk.app.options.recent_searches = false;
    assert!(desk.app.save_options(&ctx).is_err());
    desk.until(|_| file.exists());
    assert_eq!(recent(&desk), ["tax"]);
    desk.app.finish_recent();
}

#[test]
fn quick_search_names_the_kind_it_is_limited_to() {
    let mut desk = Desk::new("kind", &[]);
    shelves(&mut desk, &[("Reports", &["tax.sh", "tax.png"])]);
    let ctx = desk.ctx.clone();
    desk.app.query.kind = Some(Kind::Image);
    desk.app.query.scope = Some(desk.folder.join("Reports"));
    type_in(&mut desk, "tax");
    for size in [vec2(660., 422.), vec2(500., 310.)] {
        desk.app.query.kind = Some(Kind::Image);
        desk.size = size;
        desk.app.switch_mode(&ctx, true);
        desk.until(|app| !app.waiting && app.results.total == 1);
        assert!(desk.painted("Only").is_some());
        assert!(desk.painted("Images").is_some() && desk.painted("Reports").is_some());
        let (one, two) = (
            desk.told("Remove Images filter").unwrap(),
            desk.told("Remove Reports filter").unwrap(),
        );
        let (one, two) = (one.bounds().unwrap(), two.bounds().unwrap());
        assert!(one.x1 <= two.x0 && two.x1 <= f64::from(size.x));
        // The list begins below them.
        let first = desk.painted("tax.png").unwrap();
        assert!(f64::from(first.top()) >= one.y1);
        // By the keyboard, from the search box on.
        desk.app.focus = true;
        desk.frame(vec![]);
        for _ in 0..2 {
            desk.press(Key::Tab);
        }
        desk.press(Key::Enter);
        assert_eq!(desk.app.query.kind, None);
        desk.until(|app| !app.waiting && app.results.total == 2);
        assert_eq!(desk.app.dialog, None);
        type_in(&mut desk, "tax");
        assert_eq!(desk.app.query.text, "tax");
    }
    // Called from another app it looks for everything.
    desk.app.query = Query::default();
    desk.until(|app| !app.waiting);
    assert!(desk.painted("Only").is_none());
}

// A slow frame can have the words and the key after them at once.
#[cfg(target_os = "linux")]
#[test]
fn keys_after_words_in_one_frame_are_for_the_files_and_not_the_list() {
    if at_home("keys_after_words_in_one_frame_are_for_the_files_and_not_the_list").is_none() {
        return;
    }
    let mut desk = Desk::new("hasty", &["tax 1.sh", "tax 2.sh"]);
    desk.app.prefs.recent_searches = true;
    let ctx = desk.ctx.clone();
    for quick in [false, true] {
        for open in [true, false] {
            desk.app.switch_mode(&ctx, quick);
            desk.app.query = Query::default();
            desk.app.set_recent(vec!["old".to_owned().into()]);
            settled(&mut desk);
            if open {
                desk.app.open_recent();
                desk.frame(vec![]);
                assert!(desk.painted("Recent searches").is_some());
            }
            desk.frame(vec![Event::Text("tax".into()), stroke(Key::ArrowDown)]);
            desk.frame(vec![lift(Key::ArrowDown)]);
            settled(&mut desk);
            assert!(desk.painted("Recent searches").is_none());
            assert_eq!(desk.app.query.text, "tax", "{quick} {open}");
            desk.app.query = Query::default();
            desk.app.focus = true;
            settled(&mut desk);
            if open {
                desk.app.open_recent();
                desk.frame(vec![]);
                assert!(desk.painted("Recent searches").is_some());
            }
            desk.frame(vec![Event::Text("tax".into()), stroke(Key::Enter)]);
            desk.until(|app| !app.waiting && app.held_back.is_none());
            assert!(desk.asked().is_some(), "{quick} {open}");
            desk.app.dialog = None;
            desk.frame(vec![lift(Key::Enter)]);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_search_left_on_screen_is_there_after_a_crash() {
    let name = "a_search_left_on_screen_is_there_after_a_crash";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("crash", &["tax 2025.sh", "invoice.sh"]);
    desk.app.prefs.recent_searches = true;
    let file = preferences::local("recent.json").unwrap();
    let kept = |file: &Path| std::fs::read_to_string(file).unwrap_or_default();
    rest_on(&mut desk, "tax");
    desk.until(|_| kept(&file).contains("\"tax\""));
    // The list has it only once it is known to be whole.
    assert_eq!(recent(&desk), [""; 0]);
    // Words that were only a part of others leave the file again.
    desk.app.query.text = "tax 2025".into();
    desk.until(|_| !file.exists());
    rest_on(&mut desk, "tax 2025");
    desk.until(|_| kept(&file).contains("\"tax 2025\""));
    // Some taken away again, it is still the one looked for.
    desk.app.query.text = "tax 20".into();
    desk.frame(vec![]);
    std::thread::sleep(Duration::from_millis(100));
    assert!(kept(&file).contains("\"tax 2025\""));
    // Off, nothing is written.
    desk.app.prefs.recent_searches = false;
    desk.app.settle_recent(false);
    desk.until(|_| !file.exists());
    rest_on(&mut desk, "invoice");
    desk.frame(vec![]);
    desk.app.finish_recent();
    assert!(!file.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_search_is_kept_as_the_window_is_put_away_and_not_for_the_time_it_is() {
    let name = "a_search_is_kept_as_the_window_is_put_away_and_not_for_the_time_it_is";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = Desk::new("away", &["tax.sh", "invoice.sh"]);
    desk.app.prefs.recent_searches = true;
    rest_on(&mut desk, "tax");
    desk.minimized = true;
    desk.frame(vec![]);
    assert_eq!(recent(&desk), ["tax"]);
    desk.minimized = false;
    // Looked at for no time at all, and then put away for long.
    desk.app.query.text = "inv".into();
    settled(&mut desk);
    desk.minimized = true;
    desk.frame(vec![]);
    desk.frame(vec![]);
    assert!(desk.app.recent.since.is_none());
    desk.minimized = false;
    desk.press(Key::Escape);
    assert_eq!(recent(&desk), ["tax"]);
}

#[cfg(target_os = "linux")]
#[test]
fn recent_searches_follow_their_folders_and_leave_no_mark_behind() {
    let name = "recent_searches_follow_their_folders_and_leave_no_mark_behind";
    let Some(home) = at_home(name) else { return };
    let mut desk = Desk::new("trail", &[]);
    let [old, new, last] = ["Reports", "Papers", "Archive"].map(|n| desk.folder.join(n));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("tax.sh"), "1").unwrap();
    if biteverything::moves::mark(&old).is_none() {
        println!("trail: folders cannot be told apart here");
        return;
    }
    let ctx = desk.ctx.clone();
    let file = preferences::local("places.json").unwrap();
    assert!(file.starts_with(&home));
    let kept = |path: &Path| {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        text.contains(&format!("{:?}", path.display().to_string()))
    };
    let ready = |app: &App| !app.waiting && !app.loading && !app.results.snapshot.scanning;
    let tax = |place: &Path| Query {
        text: "tax".into(),
        scope: Some(place.to_owned()),
        ..Query::default()
    };
    let place = |app: &App| app.recent.all.first().and_then(|s| s.place.clone());
    desk.app.prefs.recent_searches = true;
    desk.app.restart(true);
    desk.until(ready);
    // One that was of use, and nothing on screen any more.
    desk.app.query = tax(&old);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.app.searched();
    desk.app.query = Query::default();
    desk.until(|_| kept(&old));
    std::fs::rename(&old, &new).unwrap();
    desk.until(|app| place(app).as_ref() == Some(&new));
    desk.until(|_| kept(&new) && !kept(&old));
    // Another name while the app does not run.
    desk.app.finish_recent();
    desk.app.follow.finish();
    desk.app.worker.finish();
    std::fs::rename(&new, &last).unwrap();
    desk.app.follow = Default::default();
    next_start(&mut desk);
    assert_eq!(place(&desk.app).as_ref(), Some(&new));
    desk.app.restart(false);
    desk.until(|app| place(app).as_ref() == Some(&last));

    // The one on screen is one search still, and only in the new place.
    desk.app.query = tax(&last);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.app.recent.since = Instant::now().checked_sub(Duration::from_secs(60));
    desk.frame(vec![]);
    std::fs::rename(&last, &old).unwrap();
    desk.until(|app| app.query.scope.as_ref() == Some(&old) && app.results.total == 1);
    desk.app.query = Query::default();
    desk.frame(vec![]);
    let all: Vec<_> = desk
        .app
        .recent
        .all
        .iter()
        .map(|s| s.place.clone())
        .collect();
    assert_eq!(all, [Some(old.clone())]);
    desk.until(|_| kept(&old) && !kept(&last));
    // Also when the name is given in the app, before the index has it.
    desk.app.query = tax(&old);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.app.recent.since = Instant::now().checked_sub(Duration::from_secs(60));
    std::fs::rename(&old, &new).unwrap();
    desk.app.follow_name(&old, &new);
    desk.frame(vec![]);
    desk.app.query = Query::default();
    desk.frame(vec![]);
    let all: Vec<_> = desk
        .app
        .recent
        .all
        .iter()
        .map(|s| s.place.clone())
        .collect();
    assert_eq!(all, [Some(new.clone())]);
    std::fs::rename(&new, &old).unwrap();
    desk.app.follow_name(&new, &old);
    desk.until(|_| kept(&old) && !kept(&new));

    // Cleared, nothing is left of the folder, also behind Disk usage, where
    // no folder is looked for.
    desk.app.show_usage(&ctx, None);
    desk.app.set_recent(vec![]);
    desk.until(|_| !file.exists());
    desk.app.disk = None;
    desk.app.query = tax(&old);
    desk.until(|app| !app.waiting && app.results.total == 1);
    desk.app.searched();
    desk.until(|_| kept(&old));
    // Nor once they are turned off, as the app ends right after.
    desk.app.settings(&ctx);
    desk.app.options.recent_searches = false;
    desk.app.save_options(&ctx).unwrap();
    desk.app.finish_recent();
    desk.app.follow.finish();
    assert!(!file.exists() && !file.with_file_name("recent.json").exists());
    desk.app.worker.finish();
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_found_elsewhere_does_not_close_disk_usage() {
    if at_home("a_folder_found_elsewhere_does_not_close_disk_usage").is_none() {
        return;
    }
    let mut desk = Desk::new("behind", &[]);
    shelves(
        &mut desk,
        &[("Reports", &["tax.sh"]), ("Papers", &["tax.sh"])],
    );
    let [from, to, on] = ["Reports", "Papers", "Third"].map(|n| desk.folder.join(n));
    std::fs::create_dir_all(&to).unwrap();
    let Some(mark) = biteverything::moves::mark(&to) else {
        println!("behind: folders cannot be told apart here");
        return;
    };
    let ctx = desk.ctx.clone();
    desk.app.query.scope = Some(from.clone());
    desk.app.bookmark();
    desk.until(|app| !app.waiting && app.results.total == 1);
    // What a look from before finds comes in now.
    desk.app.show_usage(&ctx, None);
    desk.app.followed(follow::Found {
        moved: vec![(from.clone(), to.clone(), mark)],
        ..Default::default()
    });
    desk.frame(vec![]);
    desk.frame(vec![]);
    assert!(desk.app.disk.is_some());
    assert_eq!(desk.app.query.scope.as_ref(), Some(&from));
    assert_eq!(desk.app.prefs.saved[0].place.as_ref(), Some(&to));
    // One more name, and the search has the last once it is seen again.
    desk.app.follow_name(&to, &on);
    desk.frame(vec![]);
    assert!(desk.app.disk.is_some());
    desk.app.follow_name(&on, &to);
    desk.app.disk = None;
    desk.until(|app| !app.waiting && app.query.scope.as_ref() == Some(&to));
    // Another folder chosen meanwhile stays.
    desk.app.show_usage(&ctx, None);
    desk.app.follow_name(&to, &on);
    desk.app.search_in(&ctx, from.clone());
    desk.frame(vec![]);
    assert_eq!(desk.app.query.scope.as_ref(), Some(&from));
}

#[cfg(target_os = "linux")]
#[test]
fn a_drive_that_does_not_answer_holds_up_only_its_own_folders() {
    if at_home("a_drive_that_does_not_answer_holds_up_only_its_own_folders").is_none() {
        return;
    }
    let mut desk = Desk::new("stuck", &[]);
    let other = PathBuf::from(format!("/dev/shm/bit-stuck-{}", std::process::id()));
    let (here, there) = (desk.folder.join("Reports"), other.join("Reports"));
    let _ = std::fs::remove_dir_all(&other);
    let made = std::fs::create_dir_all(&there).and(std::fs::create_dir_all(&here));
    let marked = |path: &Path| biteverything::moves::mark(path).is_some();
    if made.is_err()
        || biteverything::drive(&here) == biteverything::drive(&there)
        || !marked(&here)
        || !marked(&there)
    {
        let _ = std::fs::remove_dir_all(&other);
        println!("stuck: there is no second drive here");
        return;
    }
    for path in [&here, &there] {
        std::fs::write(path.join("tax.sh"), "1").unwrap();
    }
    desk.app.config.roots.push(other.clone());
    let place = |path: &Path| saved::Saved {
        place: Some(path.to_owned()),
        ..Default::default()
    };
    desk.app.prefs.saved = vec![place(&here), place(&there)];
    let file = preferences::local("places.json").unwrap();
    let kept = |path: &Path| {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        text.contains(&format!("{:?}", path.display().to_string()))
    };
    desk.app.restart(true);
    desk.until(|_| kept(&here) && kept(&there));
    let moved =
        |desk: &Desk, i: usize, to: &Path| desk.app.prefs.saved[i].place.as_deref() == Some(to);
    // As a look that waits for the first drive has it.
    let turn = desk.app.follow.turns.take(&here).unwrap();
    let (new, far) = (here.with_file_name("New"), there.with_file_name("New"));
    std::fs::rename(&here, &new).unwrap();
    std::fs::rename(&there, &far).unwrap();
    desk.until(|app| app.prefs.saved[1].place.as_ref() == Some(&far));
    std::thread::sleep(Duration::from_millis(300));
    desk.frame(vec![]);
    assert!(moved(&desk, 0, &here));
    // It answers after all.
    drop(turn);
    desk.app.learn(News::Followed(Default::default()));
    desk.until(|app| app.prefs.saved[0].place.as_ref() == Some(&new));
    desk.app.worker.finish();
    std::fs::remove_dir_all(&other).unwrap();
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_drive_that_does_not_answer_gathers_no_previews() {
    let mut desk = Desk::new("queue", &["a.sh", "b.sh", "c.sh"]);
    let ctx = desk.ctx.clone();
    let shown = |desk: &Desk| match &desk.app.dialog {
        Some(Dialog::Preview(path, seen)) => (path.clone(), seen.clone()),
        other => panic!("{other:?}"),
    };
    // Two of before still wait for it.
    let turns: Vec<_> = (0..2)
        .map(|_| desk.app.preview_turns.take(&desk.folder).unwrap())
        .collect();
    desk.app.action(&ctx, Action::Preview);
    for row in 1..3 {
        desk.press(Key::ArrowRight);
        assert_eq!(desk.app.selected, row);
        // Nothing was begun, and what is shown says that it is not read yet.
        assert!(desk.app.previewing.is_none());
        assert_ne!(shown(&desk).1, "1".into());
    }
    let last = desk.app.results.path(2);
    assert_eq!(desk.app.preview_next.as_ref(), Some(&last));
    // The one shown by then is read once there is a turn.
    drop(turns);
    desk.until(|app| app.preview_next.is_none() && app.previewing.is_none());
    assert_eq!(shown(&desk), (last, "1".into()));
    // Closed before that, none is.
    let turns: Vec<_> = (0..2)
        .map(|_| desk.app.preview_turns.take(&desk.folder).unwrap())
        .collect();
    desk.press(Key::ArrowLeft);
    desk.press(Key::Escape);
    drop(turns);
    desk.frame(vec![]);
    assert!(desk.app.preview_next.is_none() && desk.app.dialog.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn a_preview_counts_as_using_a_search_and_once_for_all_its_files() {
    if at_home("a_preview_counts_as_using_a_search_and_once_for_all_its_files").is_none() {
        return;
    }
    let mut desk = Desk::new("glance", &["tax 1.sh", "tax 2.sh", "tax 3.sh"]);
    desk.app.prefs.recent_searches = true;
    for (quick, text) in [(false, "tax"), (true, "sh")] {
        let ctx = desk.ctx.clone();
        desk.app.switch_mode(&ctx, quick);
        settled(&mut desk);
        type_in(&mut desk, text);
        desk.until(|app| !app.waiting && app.results.total == 3);
        desk.press(Key::F3);
        assert!(matches!(desk.app.dialog, Some(Dialog::Preview(..))));
        assert_eq!(recent(&desk)[0], text);
        let before = recent(&desk).len();
        for _ in 0..2 {
            desk.press(Key::ArrowRight);
        }
        assert_eq!(desk.app.selected, 2);
        assert_eq!((recent(&desk)[0], recent(&desk).len()), (text, before));
        desk.press(Key::Escape);
        desk.app.query = Query::default();
        desk.app.focus = true;
        settled(&mut desk);
    }
    assert_eq!(recent(&desk), ["sh", "tax"]);
}

// The folder of the test with others in it, each with one file, given with
// when it last changed.
fn disk(desk: &mut Desk, files: &[(&str, &str, i64)]) {
    let mut top = Directory::new(Arc::from(&*desk.folder));
    let mut all = vec![];
    for (place, name, time) in files {
        top.push(place, true, 0, 1);
        let mut dir = Directory::new(Arc::from(&*desk.folder.join(place)));
        dir.push(name, false, 10, *time);
        all.push(dir);
    }
    all.insert(0, top);
    let there = files.iter().map(|f| desk.folder.join(f.0).join(f.1));
    let there: Vec<_> = there.collect();
    desk.app.worker.index(Arc::new(Snapshot::from_dirs(all)));
    desk.until(|app| !app.waiting && there.iter().all(|p| app.results.snapshot.lists(p)));
}

const MIXED: [(&str, &str, i64); 3] = [
    (".cache", "tab.png", 900),
    ("node_modules", "index.js", 800),
    ("Letters", "rent.txt", 100),
];

// As the app itself begins, where these tests have no indexer.
fn begin(tag: &str) -> Desk {
    let mut desk = Desk::new(tag, &[]);
    disk(&mut desk, &MIXED);
    desk.app.waiting = true;
    desk.app.worker.submit(desk.app.asking());
    desk
}

// What the first row is, and whether files of programs are said to be left out.
fn first(desk: &mut Desk) -> (String, bool) {
    desk.until(|app| !app.waiting);
    let said = texts(desk).contains(footer::LEFT_OUT);
    assert_eq!(said, desk.app.results.left_out);
    (actions::name(&desk.app.results.path(0)), said)
}

// The query changed as by a click or a letter, in the frame that follows.
fn change(desk: &mut Desk, how: impl Fn(&mut Query)) -> (String, bool) {
    how(&mut desk.app.query);
    desk.frame(vec![]);
    first(desk)
}

#[test]
fn files_of_programs_are_left_out_until_something_is_typed() {
    let mut desk = begin("start");
    let own = ("rent.txt".to_owned(), true);
    let cache = desk.folder.join(".cache");
    let nothing = |desk: &mut Desk| change(desk, |q| *q = Query::default());
    for quick in [false, true] {
        desk.app.switch_mode(&desk.ctx.clone(), quick);
        desk.frame(vec![]);
        assert_eq!(first(&mut desk), own, "quick: {quick}");
        // The file and its folder.
        assert_eq!(desk.app.results.total, 2);
        // A screen reader is told as well.
        let status = desk.node(|n| n.role() == accesskit::Role::Status);
        assert!(status.unwrap().label().unwrap().contains(footer::LEFT_OUT));
        // The first letter finds what was left out, and nothing says it is.
        let typed = change(&mut desk, |q| q.text = "t".into());
        // Those of the person come first, as before.
        assert_eq!(typed, ("rent.txt".into(), false));
        assert_eq!(rows(&desk), ["Letters", "rent.txt", "tab.png"]);
        assert_eq!(change(&mut desk, |q| q.text.clear()), own);
        // Another order, and a folder chosen, list all there is.
        let named = change(&mut desk, |q| q.sort = Sort::Name);
        assert_eq!(named, (".cache".into(), false));
        assert_eq!(desk.app.results.total, 6);
        assert_eq!(nothing(&mut desk), own);
        let inside = change(&mut desk, |q| q.scope = Some(cache.clone()));
        assert_eq!(inside, ("tab.png".into(), false));
        assert_eq!(nothing(&mut desk), own);
        // The same with a kind, unless there are only such files of it.
        assert_eq!(change(&mut desk, |q| q.kind = Some(Kind::Document)), own);
        let images = change(&mut desk, |q| q.kind = Some(Kind::Image));
        assert_eq!(images, ("tab.png".into(), false));
        assert_eq!(nothing(&mut desk), own);
    }
}

#[test]
fn a_row_keeps_its_place_while_programs_write() {
    let mut desk = begin("still");
    assert_eq!(first(&mut desk).0, "rent.txt");
    desk.click(desk.row(1));
    assert_eq!(desk.targets(), ["Letters"]);
    let mut now = MIXED;
    for (name, time) in [("a.png", 901), ("b.png", 902)] {
        (now[0].1, now[0].2) = (name, time);
        disk(&mut desk, &now);
        assert_eq!(rows(&desk), ["Letters", "rent.txt"]);
        assert_eq!(desk.targets(), ["Letters"]);
        assert_eq!(desk.app.selected, 1);
    }
    // Exported and selected is what is listed.
    let file = desk.folder.join("list.txt");
    let (asked, shown) = (desk.app.asking(), &desk.app.results);
    let written = export::export(&file, asked, shown.snapshot.clone(), shown);
    assert_eq!(written.unwrap(), 2);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("rent.txt") && !text.contains("b.png"));
    desk.app.pick_all();
    assert_eq!(desk.app.selection.len(), 2);
}

#[cfg(target_os = "linux")]
#[test]
fn a_switch_in_settings_lists_the_files_of_programs_again() {
    let name = "a_switch_in_settings_lists_the_files_of_programs_again";
    if at_home(name).is_none() {
        return;
    }
    let mut desk = begin("switch");
    // Tall enough to have the switch in view.
    desk.size.y = 1600.;
    assert!(first(&mut desk).1);
    let ctx = desk.ctx.clone();
    for on in [false, true] {
        desk.app.settings(&ctx);
        desk.still(footer::LEAVE_OUT);
        // At the end of the row that has the same words.
        let switch = desk
            .node(|n| n.label() == Some(footer::LEAVE_OUT) && n.role() != accesskit::Role::Label);
        let at = switch.unwrap().bounds().unwrap();
        desk.click(pos2(
            (at.x0 + at.x1) as f32 / 2.,
            (at.y0 + at.y1) as f32 / 2.,
        ));
        assert_eq!(desk.app.options.calm_start, on);
        let save = desk.still("Save");
        desk.click(save);
        assert!(desk.app.dialog.is_none(), "{}", desk.app.error);
        let top = if on { "rent.txt" } else { "tab.png" };
        desk.until(|app| app.results.path(0).ends_with(top));
        assert_eq!(first(&mut desk), (top.into(), on));
        assert_eq!(preferences::Preferences::load().0.calm_start, on);
    }
}
