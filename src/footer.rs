use super::*;

// A few files the system keeps to itself are normal, not a fault. A whole
// location left out, or more than one name in a thousand, is worth a look.
fn passed_over(s: &biteverything::index::Snapshot) -> Color32 {
    let few = !s.missing && s.skipped <= s.count / 1000;
    rgb(if few { 0x21b371 } else { 0xc77512 })
}

/// Told beside the count while files of programs are left out of the list.
pub(super) const LEFT_OUT: &str = "programs' files left out until you type";
/// The switch for that in Settings, and what is said of it there.
pub(super) const LEAVE_OUT: &str = "Leave out programs' files until you type";
/// One of the folders they are in.
const SUCH: &str = if cfg!(windows) {
    "AppData"
} else if MAC {
    "Library"
} else {
    ".config"
};

pub(super) fn leave_out() -> String {
    format!(
        "With nothing typed, the newest files are listed without those that programs keep in folders such as {SUCH}. A search still finds them. Off lists all files."
    )
}

impl App {
    pub(super) fn footer(&mut self, ui: &mut Ui, w: f32, h: f32) {
        let p = ui.painter().clone();
        // First from the right, so nothing beside them moves them.
        let free = if self.disk.is_none() {
            self.foot_switches(ui, w - 16., h - 20.) - 16.
        } else {
            w - 24.
        };
        let side = self.sidebar_width();
        let y = h - 20.;
        p.hline(side..=w, h - 41., Stroke::new(1_f32, line()));
        let s = &self.results.snapshot;
        // The count of the search before says nothing of this one.
        let stale = self.waiting && self.query.reads_contents();
        let unread = if self.waiting { 0 } else { self.unread() };
        let cut = !self.waiting && !self.results.partial && unread == 0 && self.results.cut_short();
        // Each took more work than any should, so what is in the rest of it is
        // not known.
        let short = if stale { 0 } else { self.results.unfinished() };
        let left_out = self.results.left_out && !self.waiting && self.disk.is_none();
        let indexed = format!("{} indexed", number(s.count));
        let (color, status) = if self.loading || s.scanning {
            (blue(), format!("Indexing  ·  {}", number(s.count)))
        } else if self.results.partial || stale {
            (blue(), "Reading files…".into())
        } else if unread > 0 {
            (blue(), still_to_read(unread))
        } else if cut {
            (rgb(0xc77512), "Stopped early, not all read".into())
        } else if short > 0 {
            let documents = if short == 1 { "document" } else { "documents" };
            let text = format!("{} {documents} not read to the end", number(short));
            (rgb(0xc77512), text)
        } else if s.watch_failed {
            (
                rgb(0xc77512),
                "Live updates limited · Refresh to sync".into(),
            )
        } else if !s.checking.is_empty() {
            let named = |path: &PathBuf| {
                let place = self.locations.iter().find(|l| l.2 == *path);
                place.map_or_else(|| path.display().to_string(), |l| l.0.clone())
            };
            let which = still_checked(&s.checking.iter().map(named).collect::<Vec<_>>());
            (blue(), format!("{indexed}  ·  {which}"))
        } else if s.unwatched > 0 {
            (
                rgb(0xc77512),
                format!(
                    "{indexed}  ·  {} {} checked each minute",
                    number(s.unwatched),
                    if s.unwatched == 1 {
                        "folder"
                    } else {
                        "folders"
                    }
                ),
            )
        } else if s.skipped > 0 {
            (
                passed_over(s),
                format!("{indexed}  ·  {} skipped", number(s.skipped)),
            )
        } else {
            (rgb(0x21b371), indexed)
        };
        // Behind what else there is to tell, as that comes first where there
        // is no room for both.
        let settled = !self.loading && !s.scanning && !self.results.partial && !stale;
        let status = match left_out && settled {
            true => format!("{status}  ·  {LEFT_OUT}"),
            false => status,
        };
        let status = if !self.prefs.sidebar_expanded
            && !self.loading
            && !stale
            && (!self.query.text.is_empty()
                || self.query.scope.is_some()
                || self.query.kind.is_some())
        {
            format!(
                "{} {}  ·  {status}",
                number(self.results.total),
                match (self.results.loose, self.results.total) {
                    (true, 1) => "close match",
                    (true, _) => "close matches",
                    (_, 1) => "result",
                    _ => "results",
                }
            )
        } else {
            status
        };
        let settled = !self.loading && !s.scanning && !s.watch_failed && !cut && unread == 0;
        // The results of a search that was not finished are told of instead.
        let checking =
            settled && !self.results.partial && !stale && short == 0 && !s.checking.is_empty();
        let unwatched = (settled && !checking).then_some(s.unwatched);
        // What the app itself takes, as Task Manager counts it. Processor
        // use is measured over the last two seconds or so, never less than
        // one, so that a moment's work does not read as all of it.
        let at = self.usage.0.elapsed();
        if (at >= USAGE || self.usage.2.is_empty())
            && let Some((memory, cpu)) = biteverything::usage()
        {
            let memory = format!("Memory {}", platform::bytes(memory));
            if at >= Duration::from_secs(1) {
                let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
                let busy = cpu.saturating_sub(self.usage.1).as_secs_f64()
                    / (at.as_secs_f64() * cores as f64);
                let busy = (busy * 100.).clamp(0., 100.);
                let shown = format!("{memory}  ·  CPU {busy:.0}%");
                // An idle app is not woken again and again to paint the
                // same words. Anything that keeps it busy paints anyway.
                let pause = if shown == self.usage.2 {
                    (self.usage.3 * 2).min(USAGE * 16)
                } else {
                    USAGE
                };
                self.usage = (Instant::now(), cpu, shown, pause);
            } else {
                self.usage.2 = memory;
            }
        }
        // Only while someone can see it change.
        if ui.ctx().input(|i| i.focused) && !minimized(ui.ctx()) {
            ui.ctx().request_repaint_after(self.usage.3);
        }
        // Keys drawn as keys, those left out first at the end.
        let copy = format!("{MOD} Shift C");
        let view = self.disk.as_ref().and_then(|d| d.duplicates.as_ref());
        let keys = if let Some(view) = view {
            [
                ("Space", "Select"),
                (OPEN_KEY, "Open"),
                ("Esc", view.escape()),
            ]
        } else if self.disk.is_some() {
            [(OPEN_KEY, "Open"), ("Backspace", "Up"), ("Esc", "Close")]
        } else {
            [
                (OPEN_KEY, "Open"),
                (REVEAL_KEY, REVEAL),
                (&copy, "Copy path"),
            ]
        };
        let nowhere = p.with_clip_rect(Rect::NOTHING);
        let widths = keys.map(|(key, does)| keycap(&nowhere, 0., y, key, does));
        let font = || FontId::proportional(12.);
        let whole = p.layout_no_wrap(self.usage.2.clone(), font(), muted());
        let brief = self.usage.2.replace("Memory ", "").replace("CPU ", "");
        let brief = p.layout_no_wrap(brief, font(), muted());
        let left = side + 36.;
        // Room is kept for a usual count, so that a longer or shorter one
        // does not move the rest with every letter.
        let usual = if self.disk.is_some() {
            0.
        } else if self.prefs.sidebar_expanded {
            170.
        } else {
            270.
        };
        let status = p.layout_no_wrap(status, font(), muted());
        let (shown, short) = fit(
            free - left,
            status.size().x.max(usual),
            [whole.size().x, brief.size().x],
            &widths,
            self.disk.is_some(),
        );
        let mut right = free;
        for ((key, does), width) in keys.iter().zip(widths).take(shown).rev() {
            keycap(&p, right, y, key, does);
            right -= width + GAP;
        }
        let usage = if short { brief } else { whole };
        let at = pos2(right - usage.size().x, y - usage.size().y / 2.);
        let place = Rect::from_min_size(at, usage.size());
        p.galley(at, usage, muted());
        ui.interact(place, Id::new("usage"), Sense::hover())
            .on_hover_text("Memory the app holds of its own, and its share of the processor, as Task Manager counts them");
        p.circle_filled(pos2(side + 24., y), 4., color);
        // What still does not fit ends in dots and is told when pointed at.
        let room = (at.x - GAP - left).max(1.);
        let text = status.text().to_owned();
        clipped(&p, pos2(left, y), room, &text, font(), muted());
        let size = vec2(status.size().x.min(room), status.size().y);
        let shown = Rect::from_min_size(pos2(left, y - size.y / 2.), size);
        let resp = ui.interact(shown, Id::new("count"), Sense::hover());
        if cut {
            resp.on_hover_text(
                "Looking inside files ended after 10 seconds or 200,000 files. Your own files come first, the newest of them at the front. To reach the rest, choose a location, add a filter such as ext:pdf, or use content:, which goes on to the last file.",
            );
        } else if unread > 0 && !self.loading && !s.scanning {
            resp.on_hover_text(
                "Files that came or changed since you searched, not looked into yet. More may match once they are read. After reading many it rests for up to a minute, so that the disk and processor stay free.",
            );
        } else if checking {
            resp.on_hover_text(format!(
                "{text}\n\nAfter being away, what changed there may not show yet. The folders of your results and those that changed last are looked at first. A drive that comes and goes often is checked again after a pause of up to ten minutes. Refresh checks everything now.",
            ));
        } else if left_out && s.unwatched == 0 && !self.loading && !s.scanning {
            resp.on_hover_text(format!(
                "{text}\n\nPrograms change files in folders such as {SUCH} all day, which would bury your own. Type to search those too. Settings has a switch for this.",
            ));
        } else if status.size().x > room {
            resp.on_hover_text(text);
        }
        // Linux lets each user watch only so many folders for changes, and
        // the app keeps to half of that. Say how to raise the limit, without
        // changing any system setting here.
        if let Some(n) = unwatched.filter(|&n| n > 0) {
            let resp = ui.interact(shown, Id::new("unwatched"), Sense::click());
            if resp.hovered() || resp.clicked() {
                // At least 524288, and never less than twice the limit now,
                // so the command only ever raises it.
                let now = std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
                    .ok()
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(0);
                let raise = format!(
                    "echo fs.inotify.max_user_watches={} | sudo tee /etc/sysctl.d/90-biteverything.conf && sudo sysctl --system",
                    (now * 2).max(524_288)
                );
                if resp.clicked() {
                    ui.ctx().copy_text(raise.clone());
                }
                resp.on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "Linux limits how many folders one user can watch for changes, and \
                         BitEverything takes no more than half, leaving the rest for other \
                         programs. {} folders have no watch and are checked about once a \
                         minute, so new, renamed and deleted files there show up within a \
                         minute instead of at once.\n\n\
                         To watch every folder live, raise the limit by running this in a \
                         terminal. BitEverything picks up the new limit within a minute.\n\n\
                         {raise}\n\nClick to copy the command.",
                        number(n)
                    ));
            }
        }
    }
}

// The locations that were away and are not compared with the disk since.
fn still_checked(names: &[String]) -> String {
    match names {
        [one] => format!("checking {one}"),
        all => format!("checking {} locations", all.len()),
    }
}

#[test]
fn a_drive_that_is_back_is_named() {
    assert_eq!(still_checked(&["Backup".into()]), "checking Backup");
    assert_eq!(
        still_checked(&["a".into(), "b".into()]),
        "checking 2 locations"
    );
}

fn still_to_read(files: usize) -> String {
    let what = if files == 1 { "file" } else { "files" };
    format!("{} {what} still to read", number(files))
}

#[test]
fn files_that_are_owed_are_counted() {
    assert_eq!(still_to_read(1), "1 file still to read");
    assert_eq!(still_to_read(5_984), "5,984 files still to read");
}

/// Room between one thing in the footer and the next.
const GAP: f32 = 16.;

/// What of the footer goes in `room` beside a count `status` wide: how many of
/// the keys, and whether the use of memory and processor is told in short.
/// The keys give way first, from the last, then the words beside the figures.
/// In Disk usage, where the keys are the way out, it is the other way round.
/// The count ends in dots where even that is not enough.
fn fit(room: f32, status: f32, usage: [f32; 2], keys: &[f32], keys_first: bool) -> (usize, bool) {
    let fits = |&(n, short): &(usize, bool)| {
        let keys: f32 = keys[..n].iter().map(|k| k + GAP).sum();
        status + GAP + usage[usize::from(short)] + keys <= room
    };
    let least = if keys_first { keys.len() } else { 0 };
    let long = (least..=keys.len()).rev().map(|n| (n, false));
    let short = (0..=least).rev().map(|n| (n, true));
    long.chain(short).find(fits).unwrap_or((0, true))
}

#[test]
fn the_footer_gives_way_in_order() {
    let fit = |room, keys_first| fit(room, 270., [165., 85.], &[70., 150., 140.], keys_first);
    let all = 270. + 16. + 165. + 86. + 166. + 156.;
    assert_eq!(fit(all, false), (3, false));
    assert_eq!(fit(all - 1., false), (2, false));
    assert_eq!(fit(600., false), (1, false));
    assert_eq!(fit(460., false), (0, false));
    assert_eq!(fit(440., false), (0, true));
    assert_eq!(fit(100., false), (0, true));
    // The way out of Disk usage stays longest.
    assert_eq!(fit(all - 1., true), (3, true));
    assert_eq!(fit(600., true), (1, true));
}

#[test]
fn a_few_names_passed_over_leave_the_light_green() {
    let light = |count, skipped, missing| {
        let mut s = biteverything::index::Snapshot::default();
        (s.count, s.skipped, s.missing) = (count, skipped, missing);
        passed_over(&s)
    };
    let (green, yellow) = (rgb(0x21b371), rgb(0xc77512));
    assert_eq!(light(1_229_563, 12, false), green);
    assert_eq!(light(1_229_563, 12, true), yellow);
    assert_eq!(light(1_229_563, 5_000, false), yellow);
    assert_eq!(light(40, 1, false), yellow);
}
