use super::*;

/// What a folder dialog on another thread found: a folder, nothing when
/// the person cancelled, or a message when no dialog could be shown.
#[cfg(target_os = "linux")]
pub(super) type Picked = Arc<Mutex<Option<Result<Option<PathBuf>, String>>>>;

/// Ask for a folder with the desktop's dialog. rfd tries the portal and
/// then zenity. When neither shows anything it returns at once, so try
/// zenity and kdialog directly before giving up.
#[cfg(target_os = "linux")]
fn pick_folder() -> Result<Option<PathBuf>, String> {
    use std::{os::unix::ffi::OsStrExt, process::Command};
    let start = Instant::now();
    if let Some(path) = rfd::FileDialog::new().pick_folder() {
        return Ok(Some(platform::lent(path)));
    }
    // A dialog that was shown and then cancelled.
    if start.elapsed() > Duration::from_millis(700) {
        return Ok(None);
    }
    for (program, args) in [
        ("zenity", &["--file-selection", "--directory"][..]),
        ("kdialog", &["--getexistingdirectory"][..]),
    ] {
        let Ok(out) = Command::new(program)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        // Both programs exit with 1 when the person cancels. Any other
        // failure, such as no display, moves on to the next program.
        if out.status.code() == Some(1) {
            return Ok(None);
        }
        let name = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
        if !out.status.success() || name.is_empty() {
            continue;
        }
        return Ok(Some(std::ffi::OsStr::from_bytes(name).into()));
    }
    Err(
        "No folder dialog is available on this system. Type the folder path in the box instead."
            .into(),
    )
}

/// The lists of folders in Settings.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum List {
    Locations,
    Excluded,
    Pictures,
}

/// Whom the keyboard is for once a dialog has closed.
#[derive(Debug, PartialEq)]
enum Keys {
    Search,
    Rows,
    Usage,
}

/// Rows picked keep it after a dialog about them. Disk usage has keys of its
/// own and no search to type into. After anything else it is the search box.
fn keys_after(dialog: &Dialog, picked: bool, usage: bool) -> Keys {
    match dialog {
        _ if usage => Keys::Usage,
        Dialog::Preview(..) | Dialog::Open(_) | Dialog::Trash(..) | Dialog::Thin(..) if picked => {
            Keys::Rows
        }
        _ => Keys::Search,
    }
}

/// Scroll what is only there to be read with the keys that do so elsewhere.
fn scroll_keys(ui: &Ui) {
    // A little of what was read stays in view.
    let page = ui.clip_rect().height() * 0.9;
    let all = 1e6;
    let keys = [
        (Key::ArrowDown, 40.),
        (Key::ArrowUp, -40.),
        (Key::PageDown, page),
        (Key::PageUp, -page),
        (Key::End, all),
        (Key::Home, -all),
    ];
    let down: f32 = ui.input_mut(|i| {
        let far = |(key, by)| i.count_and_consume_key(Modifiers::NONE, key) as f32 * by;
        keys.map(far).iter().sum()
    });
    if down != 0. {
        ui.scroll_with_delta_animation(vec2(0., -down), style::ScrollAnimation::none());
    }
}

impl App {
    pub(super) fn settings(&mut self, ctx: &Context) {
        self.draft = self.config.clone();
        // A dead network mount can take long to answer, so drives are
        // listed away from the window.
        let (drives, shown) = (self.drives.clone(), ctx.clone());
        std::thread::spawn(move || {
            *drives.lock().unwrap() = platform::drives();
            shown.request_repaint();
        });
        self.options = self.prefs.clone();
        self.error.clear();
        self.input.clear();
        self.excluding.clear();
        self.naming.clear();
        // A folder still being chosen was for the Settings closed before.
        #[cfg(target_os = "linux")]
        {
            self.picking = None;
        }
        self.settings_opened(ctx);
        self.show_locations = 0;
        self.dialog = Some(Dialog::Settings);
    }

    /// Settings with the search locations in view.
    pub(super) fn settings_at_locations(&mut self, ctx: &Context) {
        self.settings(ctx);
        // In the first frame the panel is only measured.
        self.show_locations = 3;
    }

    fn add(&mut self, path: PathBuf, to: List) -> bool {
        let exclude = to == List::Excluded;
        if !path.is_absolute()
            || !path.is_dir()
            || path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            self.error = "Enter an absolute path to an accessible folder.".into();
            return false;
        }
        let path = biteverything::index::real(&path);
        if let Some(problem) = platform::sandbox_only(&path) {
            self.error = problem;
            return false;
        }
        if to == List::Pictures {
            return self.add_pictures(path);
        }
        // In Flatpak, "/" is the sandbox's, so it adds the computer's
        // folders that the sandbox shows.
        if !exclude && let Some(all) = platform::whole_computer(&path) {
            let mut added = false;
            for folder in all {
                added |= self.add(folder, List::Locations);
            }
            if added {
                self.error.clear();
            }
            return added;
        }
        if !exclude && self.draft.excluded.iter().any(|p| path.starts_with(p)) {
            self.error = "Remove the matching exclusion before adding this location.".into();
            return false;
        }
        if exclude
            && !self
                .draft
                .roots
                .iter()
                .any(|p| path.starts_with(p) && &path != p)
        {
            self.error = "Choose a subfolder of a search location.".into();
            return false;
        }
        let list = if exclude {
            &mut self.draft.excluded
        } else {
            &mut self.draft.roots
        };
        if list.iter().any(|p| path.starts_with(p)) {
            self.error = if exclude || self.draft.allows(&path) {
                "This folder is already covered by a parent location."
            } else {
                "An excluded name leaves this folder out. Remove that name to search it."
            }
            .into();
            return false;
        }
        list.retain(|p| !p.starts_with(&path));
        list.push(path);
        self.error.clear();
        true
    }

    // Pictures are found through the index, so only folders in it will do.
    fn add_pictures(&mut self, path: PathBuf) -> bool {
        let list = &mut self.options.picture_folders;
        if !self.draft.allows(&path) {
            self.error = "Choose a folder inside a search location.".into();
            return false;
        }
        if list.iter().any(|p| path.starts_with(p)) {
            self.error = "This folder is already covered by a parent location.".into();
            return false;
        }
        list.retain(|p| !p.starts_with(&path));
        list.push(path);
        self.error.clear();
        true
    }

    fn typed(&mut self, list: List) -> &mut String {
        match list {
            List::Locations => &mut self.input,
            List::Excluded => &mut self.excluding,
            List::Pictures => &mut self.picturing,
        }
    }

    // Take in the folder typed in one of the boxes. Whether there was nothing
    // wrong with it.
    pub(super) fn folder_typed(&mut self, list: List) -> bool {
        let exclude = list == List::Excluded;
        let input = self.typed(list);
        let text = input.trim().to_owned();
        // A name alone is meant wherever it is.
        let done = text.is_empty()
            || if exclude && !text.contains(['/', '\\', ':']) {
                self.exclude_name(&text)
            } else {
                self.add(text.into(), list)
            };
        // What went in leaves its box empty for the next.
        if done {
            self.typed(list).clear();
        }
        done
    }

    pub(super) fn dialogs(&mut self, ctx: &Context) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut close = false;
        // Each kind keeps its own size, so a small one before it does not
        // squeeze the next.
        let kind = std::mem::discriminant(&dialog);
        let modal = Modal::new(Id::new("dialog").with(kind))
            .frame(Frame::window(&ctx.style()).inner_margin(24))
            .show(ctx, |ui| {
                let wide: f32 = if matches!(dialog, Dialog::Settings) {
                    600.
                } else {
                    450.
                };
                // With large text the narrowest window is narrower than that.
                ui.set_width(wide.min(ctx.screen_rect().width() - 80.));
                ui.spacing_mut().item_spacing.y = 10.;
                let head = match &dialog {
                    Dialog::Preview(..) => "Preview".into(),
                    Dialog::Settings => "Settings".into(),
                    Dialog::Help => "Search tips".into(),
                    Dialog::Open(paths) => actions::question("Open", paths, ""),
                    Dialog::Trash(paths, _) | Dialog::Thin(paths, _) => {
                        actions::question("Move", paths, &format!(" to the {}", trash::TRASH))
                    }
                };
                ui.horizontal(|ui| {
                    // A long name goes on a second line and not under Close.
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width() - 40.);
                        ui.add(Label::new(RichText::new(head).font(bold(20.)).color(ink())).wrap());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let r = ui.allocate_space(vec2(28., 28.)).1;
                        close = icon_button(ui, r, Icon::Close, "Close").clicked();
                    });
                });
                match &dialog {
                    Dialog::Preview(path, text) => {
                        ui.label(path.display().to_string());
                        ui.separator();
                        let height = (ctx.screen_rect().height() - 185.).max(80.);
                        ScrollArea::vertical()
                            .max_height(height)
                            .min_scrolled_height(height)
                            .show(ui, |ui| {
                                scroll_keys(ui);
                                ui.add(Label::new(RichText::new(text).monospace()).wrap());
                            });
                    }
                    Dialog::Open(paths) => close |= self.open_dialog(ctx, ui, paths),
                    Dialog::Trash(paths, folders) => {
                        close |= self.trash_dialog(ctx, ui, paths, *folders, None)
                    }
                    Dialog::Thin(paths, going) => {
                        close |= self.trash_dialog(ctx, ui, paths, false, Some(going))
                    }
                    Dialog::Help => {
                        let height = ctx.screen_rect().height() - 135.;
                        ScrollArea::vertical()
                            .auto_shrink([false, true])
                            .max_height(height)
                            .min_scrolled_height(height)
                            .show(ui, |ui| {
                                scroll_keys(ui);
                                // Room for the scroll bar.
                                ui.set_width(ui.available_width() - 18.);
                                Self::help(ui);
                            });
                    }
                    Dialog::Settings => {
                        close |= self.settings_panel(ctx, ui);
                    }
                }
            });
        if !close && !modal.should_close() {
            self.dialog = Some(dialog);
            return;
        }
        let keys = keys_after(&dialog, !self.selection.is_empty(), self.disk.is_some());
        self.row_focus = keys == Keys::Rows;
        ctx.memory_mut(|m| match keys {
            // Its text and the place in it stay as they were.
            Keys::Search => m.request_focus(Id::new(if self.quick { "quick" } else { "search" })),
            _ => {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            }
        });
    }

    fn help(ui: &mut Ui) {
        ui.label(
            "Combine words in any order. Searches ignore case and accents: resume finds résumé.",
        );
        ui.label("regex: and content: ignore case but keep accents.");
        for (query, desc) in [
            ("annual report", "Both words in a name"),
            ("\"annual report\"", "An exact phrase"),
            ("report !draft", "Leave out a word, also -draft"),
            ("jpg|png", "Either word"),
            ("<annual report>|budget", "Group words, also with ( )"),
            ("inv*2026.pdf", "A whole name: * is any text, ? one letter"),
            ("ext:pdf,docx", "Match file types"),
            ("file:  folder:", "Only files or only folders"),
            ("path:Downloads", "Match a parent path"),
            ("docs/brief.txt", "A path, all or part of it"),
            ("size:>1mb", "Larger than 1 MB, also size:1mb..5mb"),
            ("date:7d", "Modified in the last 7 days"),
            ("date:lastweek", "Also today, yesterday, thismonth"),
            ("date:2026-01", "A year, month or day, also with .. or >="),
            ("regex:^img_\\d+\\.jpg$", "A pattern in the name"),
            ("content:budget", "Text inside files (slower)"),
            ("content:budget ext:pdf", "The same in one type of file"),
            (
                "content:invoice ext:png",
                "Words in pictures, if turned on in Settings",
            ),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [160., 24.],
                    Label::new(RichText::new(query).monospace().color(blue())),
                );
                ui.add(Label::new(desc).wrap());
            });
        }
        ui.label("Quotes make anything literal: \"wow!\" or \"a|b\".");
        ui.label(
            "When nothing matches, close matches are shown: some words can be in the folder's path, \
             and a word with a typing mistake is changed to the nearest one. Filters still count.",
        );
        ui.label("With folder:, a size is that of all a folder holds.");
        ui.label("To search in one folder only, right-click it and choose Search in this folder.");
        ui.label(
            "content: reads text, PDF, Office and mail files under 64 MB. Scanned pages in a PDF \
             have no text to find.",
        );
        ui.label(
            "Inside files in the footer looks for plain words of 3 letters or more in documents, \
             text and code too, and Pictures in the words read in pictures. What they find comes \
             after the names.",
        );
        ui.separator();
        ui.label(RichText::new("Keyboard shortcuts").font(bold(16.)));
        for (key, desc) in [
            (format!("{MOD} B"), "Toggle sidebar labels"),
            (format!("{MOD} J"), "Toggle quick search"),
            (format!("{MOD} U"), "Disk usage and duplicates"),
            (format!("{MOD} D"), "Save or remove a query"),
            ("Space or F3".into(), "Preview after selecting a row"),
            (format!("{MOD} K"), "Focus search"),
            ("↑   ↓".into(), "Select a result"),
            ("↓".into(), "Recent searches, in the empty search box"),
            (OPEN_KEY.into(), "Open selected item"),
            #[cfg(target_os = "macos")]
            ("Cmd O".into(), "Open selected item"),
            (REVEAL_KEY.into(), REVEAL),
            (format!("{MOD} Shift C"), "Copy path"),
            (
                format!("{MOD} or Shift click"),
                "Select several, also Shift ↑ ↓",
            ),
            (format!("{MOD} A"), "Select all, after selecting a row"),
            if paste::can_cut() {
                ("Ctrl C or X".into(), "Copy or cut the selected files")
            } else {
                (format!("{MOD} C"), "Copy the selected files")
            },
            ("F2".into(), "Rename the selected item"),
            (
                if MAC { "Cmd Delete" } else { "Delete" }.into(),
                trash::MOVE_TO_TRASH,
            ),
            #[cfg(not(target_os = "macos"))]
            ("Alt Enter".into(), "Properties"),
            (format!("{MOD} I"), "Inside files on or off"),
            (format!("{MOD} P"), "Pictures on or off"),
            (format!("{MOD} E"), "Export all results"),
            (format!("{MOD} R"), "Rebuild index"),
            ("Esc".into(), "Clear the selection, search and filters"),
            #[cfg(not(target_os = "macos"))]
            ("Ctrl Q".into(), "Quit"),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized([160., 18.], Label::new(RichText::new(key).font(bold(13.))));
                ui.add(Label::new(desc).wrap());
            });
        }
    }
    fn settings_panel(&mut self, ctx: &Context, ui: &mut Ui) -> bool {
        let mut close = false;
        ui.label(
            RichText::new(
                "Names and metadata are indexed, and words in pictures if you turn that on. Everything stays on this device.",
            )
            .size(12.)
            .color(muted()),
        );
        let body = (ctx.screen_rect().height() - 250.).max(160.);
        ScrollArea::vertical()
            .id_salt("settings")
            .auto_shrink([false, true])
            .max_height(body)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                // Room for the scroll bar beside the cards.
                ui.set_width(ui.available_width() - 18.);
                group_heading(ui, "General", "", true);
                group(ui, |ui| {
                    setting(ui, "Appearance", "Follow the system, or always light or dark.", CONTROL, |ui| {
                        choice(ui, &mut self.options.theme, &["System", "Light", "Dark"], "Appearance");
                    });
                    divider(ui);
                    if platform::packaged() {
                        setting(
                            ui,
                            "Launch at sign-in",
                            "Turn on BitEverything in Windows Settings › Apps › Startup.",
                            96.,
                            |ui| {
                                if action_sized(ui, "Open", false, 96.).clicked()
                                    && let Err(e) = platform::startup_apps()
                                {
                                    self.error = e.to_string();
                                }
                            },
                        );
                    } else {
                        let (name, about) = if cfg!(target_os = "macos") {
                            (
                                "Open at login",
                                "Starts minimized in the Dock when you log in and keeps the index up to date. Click the Dock icon to show it.",
                            )
                        } else if cfg!(target_os = "linux") {
                            (
                                "Launch at sign-in",
                                "Starts with the window out of sight when you sign in and keeps the index up to date. Press the global shortcut or open BitEverything to show it.",
                            )
                        } else {
                            ("Launch at sign-in", "Start in the background when you sign in.")
                        };
                        setting(ui, name, about, toggle_width(), |ui| {
                            toggle(ui, &mut self.options.startup, name);
                        });
                    }
                    divider(ui);
                    let typed = self.options.hotkey == self.prefs.hotkey;
                    let about = shortcut_about(self.hotkey_problem.as_deref().filter(|_| typed && !wayland()));
                    setting(ui, "Global shortcut", &about, CONTROL, |ui| {
                        field(ui, &mut self.options.hotkey, "None", CONTROL);
                    });
                    #[cfg(target_os = "linux")]
                    {
                        divider(ui);
                        // Closing hides the window only while a shortcut is registered,
                        // so the text follows that and not just what is typed.
                        let typed = self.options.hotkey.trim();
                        let about = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                            "On Wayland closing the window quits. Bind biteverything --quick in your compositor to open it.".to_owned()
                        } else if typed.is_empty() {
                            "Needs a global shortcut, the way back to the window. Without one, closing the window quits.".to_owned()
                        } else if !self.hotkey_live && typed == self.prefs.hotkey.trim() {
                            "The global shortcut is not registered, so closing the window quits.".to_owned()
                        } else {
                            format!(
                                "Closing the window hides it and the index stays up to date. Press {} or open BitEverything to show it, and Ctrl Q to quit. Off quits on close.",
                                self.options.hotkey.trim()
                            )
                        };
                        setting(ui, "Keep running after closing", &about, toggle_width(), |ui| {
                            toggle(ui, &mut self.options.keep_running, "Keep running after closing");
                        });
                    }
                    #[cfg(target_os = "macos")]
                    {
                        divider(ui);
                        setting(
                            ui,
                            "Closing the window",
                            "Quits BitEverything. The global shortcut works only while it is open.",
                            0.,
                            |_| {},
                        );
                    }
                    #[cfg(windows)]
                    if tray::active() {
                        divider(ui);
                        let about = "Closing the window hides it and the index stays up to date. Click the tray icon to show it, and press Ctrl Q to quit. Off quits on close.";
                        setting(ui, "Keep running after closing", about, toggle_width(), |ui| {
                            toggle(ui, &mut self.options.keep_running, "Keep running after closing");
                        });
                    }
                });
                group_heading(ui, "Index", "", false);
                group(ui, |ui| {
                    setting(
                        ui,
                        "Keep the index between launches",
                        "Shows saved results at once, then brings them up to date. Off deletes the saved index.",
                        toggle_width(),
                        |ui| {
                            toggle(ui, &mut self.options.keep_index, "Keep the index between launches");
                        },
                    );
                    divider(ui);
                    setting(
                        ui,
                        "Use less memory",
                        "Keeps a large index in a file the system can page out when other apps need memory. Searches may then read from disk, and folder sizes are added up when first needed.",
                        toggle_width(),
                        |ui| {
                            toggle(ui, &mut self.options.low_memory, "Use less memory");
                        },
                    );
                    divider(ui);
                    setting(
                        ui,
                        "Include hidden files and folders",
                        "Also lists what the system hides, such as names starting with a dot.",
                        toggle_width(),
                        |ui| {
                            toggle(ui, &mut self.draft.hidden, "Include hidden files and folders");
                        },
                    );
                });
                group_heading(ui, "Search", "", false);
                group(ui, |ui| {
                    setting(
                        ui,
                        "Recent searches",
                        "Keeps your last 5 searches. Click the empty search box or press ↓ in it to see them. Off deletes them.",
                        toggle_width(),
                        |ui| {
                            toggle(ui, &mut self.options.recent_searches, "Recent searches");
                        },
                    );
                    divider(ui);
                    setting(
                        ui,
                        "List what you open first",
                        "Remembers files and folders you open from here. Kept only on this computer. Off forgets them.",
                        toggle_width(),
                        |ui| {
                            toggle(ui, &mut self.options.remember_opened, "List what you open first");
                        },
                    );
                    if !self.opened.is_empty() {
                        divider(ui);
                        let about = match self.opened.len() {
                            1 => "1 file or folder.".to_owned(),
                            n => format!("{n} files and folders."),
                        };
                        setting(ui, "Remembered", &about, 96., |ui| {
                            if action_sized(ui, "Forget", false, 96.).clicked() {
                                self.forget_opened();
                            }
                        });
                    }
                });
                #[cfg(target_os = "linux")]
                self.picked();
                // Its box for a folder is another than that of the locations.
                ui.push_id("pictures", |ui| self.picture_settings(ui));
                self.folder_lists(ui);
                self.excluded_names(ui);
                group_heading(ui, "About", "", false);
                group(ui, |ui| {
                    setting(
                        ui,
                        "BitEverything",
                        concat!("Version ", env!("CARGO_PKG_VERSION")),
                        160.,
                        |ui| {
                            let label = "Check for updates";
                            let page = match platform::packaged() {
                                true => "Opens its page in the Microsoft Store.",
                                false => "Opens the download page in your browser.",
                            };
                            if action_sized(ui, label, false, 160.)
                                .on_hover_text(page)
                                .clicked()
                                && let Err(e) = platform::updates(ui.ctx())
                            {
                                self.error = e.to_string();
                            }
                        },
                    );
                });
                ui.add_space(8.);
            });
        if !self.error.is_empty() {
            ui.add_space(6.);
            ui.colored_label(rgb(0xbf3737), &self.error);
        }
        // The buttons on a strip across the foot of the dialog, the first
        // the one that does it, as Windows lays them out.
        let band = ui.painter().add(Shape::Noop);
        ui.add_space(16.);
        let row = ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let mut save = false;
                if fluent() {
                    close |= action_sized(ui, "Cancel", false, 120.).clicked();
                    save = action_sized(ui, "Save", true, 120.).clicked();
                } else {
                    save |= action_sized(ui, "Save", true, 96.).clicked();
                    close |= action_sized(ui, "Cancel", false, 96.).clicked();
                }
                // What is typed and not yet added is meant as well.
                if save
                    && self.folder_typed(List::Locations)
                    && self.folder_typed(List::Excluded)
                    && self.name_typed()
                    && (self.options.read_pictures != Some(true)
                        || self.folder_typed(List::Pictures))
                    && self.pictures_have_folder()
                {
                    match self.save_options(ctx) {
                        Ok(()) => close = true,
                        Err(e) => self.error = e,
                    }
                }
            });
        });
        let r = row.response.rect;
        let strip = Rect::from_min_max(
            pos2(ui.min_rect().left() - 23., r.top() - 24.),
            pos2(ui.min_rect().right() + 23., r.bottom() + 23.),
        );
        let fill = if ctx.theme() == Theme::Dark {
            rgb(0xf6f8fb)
        } else {
            rgb(0xf2f5fa)
        };
        ui.painter().set(
            band,
            Shape::Vec(vec![
                Shape::rect_filled(
                    strip,
                    CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: if fluent() { 8 } else { 14 },
                        se: if fluent() { 8 } else { 14 },
                    },
                    fill,
                ),
                Shape::hline(strip.x_range(), strip.top(), Stroke::new(1_f32, line())),
            ]),
        );

        close
    }

    /// Take in the folder a dialog on another thread returned.
    #[cfg(target_os = "linux")]
    fn picked(&mut self) {
        let Some((list, slot)) = &self.picking else {
            return;
        };
        let Some(result) = slot.lock().unwrap().take() else {
            return;
        };
        let list = *list;
        self.picking = None;
        match result {
            Ok(Some(path)) => {
                self.add(path, list);
            }
            Ok(None) => {}
            Err(message) => self.error = message,
        }
    }

    fn folder_lists(&mut self, ui: &mut Ui) {
        for exclude in [false, true] {
            let top = ui.cursor().top();
            if exclude {
                group_heading(
                    ui,
                    "Excluded folders",
                    "Folders inside a location to leave out.",
                    false,
                );
            } else {
                group_heading(
                    ui,
                    "Search locations",
                    "Folders and drives to index.",
                    false,
                );
            }
            // The names to leave out have a list of their own.
            let (list, folders): (&Vec<PathBuf>, fn(&PathBuf) -> bool) = if exclude {
                (&self.draft.excluded, |p| {
                    !biteverything::rules::is_pattern(p)
                })
            } else {
                (&self.draft.roots, |_| true)
            };
            let mut remove = None;
            let mut drive = None;
            let mut add = false;
            let mut browse = false;
            // Whole drives not yet covered by a location, one click each.
            let drives = self.drives.lock().unwrap().clone();
            let open = |d: &&PathBuf| !list.iter().any(|root| d.starts_with(root));
            let free: Vec<&PathBuf> = drives.iter().filter(open).collect();
            group(ui, |ui| {
                for (i, path) in list.iter().enumerate().filter(|(_, p)| folders(p)) {
                    let verb = if exclude { "excluding" } else { "indexing" };
                    let tip = format!("Stop {verb} {}", path.display());
                    if folder_row(ui, path, &tip, None) {
                        remove = Some(i);
                    }
                    divider(ui);
                }
                if !list.iter().any(folders) {
                    let none = if exclude {
                        "Nothing is excluded."
                    } else {
                        "No locations yet."
                    };
                    empty_row(ui, none);
                    divider(ui);
                }
                if !exclude && !free.is_empty() {
                    // As many drives to a line as fit, on as many lines as need.
                    let (lead, each) = (110., 58.);
                    let width = ui.available_width();
                    let per = (((width - lead + 6.) / each).floor() as usize).max(1);
                    let lines = free.len().div_ceil(per);
                    let height = LIST_ROW + (lines - 1) as f32 * 40.;
                    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    label(
                        ui.painter(),
                        pos2(r.left(), r.top() + LIST_ROW / 2.),
                        "Add a drive",
                        FontId::proportional(14.),
                        ink(),
                    );
                    for (line, drives) in free.chunks(per).enumerate() {
                        let top = r.top() + 10. + line as f32 * 40.;
                        let place = Rect::from_min_size(
                            pos2(r.left() + lead, top),
                            vec2(width - lead, 32.),
                        );
                        let mut row = ui.new_child(
                            UiBuilder::new()
                                .max_rect(place)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        row.spacing_mut().item_spacing.x = 6.;
                        for d in drives {
                            let name = d.display().to_string();
                            let short = name.trim_end_matches(['\\', '/']);
                            if action_sized(&mut row, short, false, 52.)
                                .on_hover_text(format!("Index all of {name}"))
                                .clicked()
                            {
                                drive = Some((*d).clone());
                            }
                        }
                    }
                    divider(ui);
                }
                // A path typed in, or a folder picked from the system's dialog.
                let input = if exclude {
                    &mut self.excluding
                } else {
                    &mut self.input
                };
                let (verb, hint) = if exclude {
                    ("Exclude", "Type a folder path to leave out")
                } else {
                    ("Add", "Type a folder path")
                };
                (add, browse) = folder_entry(ui, input, hint, verb);
            });
            if !exclude && self.show_locations > 0 {
                self.show_locations -= 1;
                let from = pos2(ui.min_rect().left(), top);
                let area = Rect::from_min_max(from, ui.min_rect().max);
                ui.scroll_to_rect(area, Some(Align::TOP));
                ui.ctx().request_repaint();
            }
            if let Some(i) = remove {
                let list = if exclude {
                    &mut self.draft.excluded
                } else {
                    &mut self.draft.roots
                };
                let removed = list.remove(i);
                if !exclude {
                    self.draft.excluded.retain(|p| !p.starts_with(&removed));
                }
            }
            if let Some(path) = drive {
                self.add(path, List::Locations);
            }
            let list = if exclude {
                List::Excluded
            } else {
                List::Locations
            };
            if add {
                self.folder_typed(list);
            }
            if browse {
                self.browse(ui.ctx(), list);
            }
        }
    }

    /// Have a folder picked from the system's dialog.
    pub(super) fn browse(&mut self, ctx: &Context, list: List) {
        // The portal can take a while to answer and blocks while its
        // dialog is open, so on Linux it is asked from another thread.
        #[cfg(target_os = "linux")]
        if self.picking.is_none() {
            let slot = Picked::default();
            let (out, ctx) = (slot.clone(), ctx.clone());
            std::thread::spawn(move || {
                *out.lock().unwrap() = Some(pick_folder());
                ctx.request_repaint();
            });
            self.picking = Some((list, slot));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = ctx;
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                self.add(path, list);
            }
        }
    }
}

/// A folder in a list, with something wrong about it if there is. Returns
/// whether it is to be taken off.
pub(super) fn folder_row(ui: &mut Ui, path: &Path, tip: &str, note: Option<&str>) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::hover());
    let icon = if path.parent().is_none() {
        Icon::Drive
    } else {
        Icon::Folder
    };
    let y = r.center().y;
    symbol(ui.painter(), pos2(r.left() + 10., y), 18., muted(), icon);
    let up = if note.is_some() { 9. } else { 0. };
    let width = r.width() - 30. - 112.;
    clipped(
        ui.painter(),
        pos2(r.left() + 30., y - up),
        width,
        &path.display().to_string(),
        FontId::proportional(14.),
        ink(),
    );
    if let Some(note) = note {
        let font = FontId::proportional(12.);
        let at = pos2(r.left() + 30., y + up);
        clipped(ui.painter(), at, width, note, font, warning());
    }
    let place = Rect::from_min_max(pos2(r.right() - 96., r.top()), r.max);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(place)
            .layout(Layout::right_to_left(Align::Center)),
    );
    action(&mut row, "Remove", false)
        .on_hover_text(tip)
        .clicked()
}

/// What a list says while it is empty.
pub(super) fn empty_row(ui: &mut Ui, text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::hover());
    label(
        ui.painter(),
        r.left_center() + vec2(30., 0.),
        text,
        FontId::proportional(14.),
        muted(),
    );
}

/// The last row of a list, to add a folder by its path or from the system's
/// dialog. Returns whether the one or the other is asked for.
pub(super) fn folder_entry(
    ui: &mut Ui,
    input: &mut String,
    hint: &str,
    verb: &str,
) -> (bool, bool) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::hover());
    let buttons = 96. * 2. + 8.;
    let place = Rect::from_min_size(
        pos2(r.left(), r.center().y - 16.),
        vec2(r.width() - buttons - 10., 32.),
    );
    let mut entry = ui.new_child(
        UiBuilder::new()
            .max_rect(place)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let typed = field(&mut entry, input, hint, place.width() - 2.);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(r.right() - buttons, r.top()),
                r.max,
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.;
    let pressed = action(&mut row, verb, false).clicked();
    let browse = action(&mut row, "Browse…", false).clicked();
    let entered = typed.lost_focus() && entry.input(|i| i.key_pressed(Key::Enter));
    if entered {
        typed.request_focus();
    }
    (pressed || entered, browse)
}

impl App {
    /// Show how a file begins. It is read away from the window, as a disk that
    /// sleeps or has gone can take long to answer.
    pub fn preview(&mut self, ctx: &Context, path: PathBuf) {
        let (send, text) = mpsc::channel();
        let (file, ctx) = (path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(previewed(&file, biteverything::online_only));
            ctx.request_repaint();
        });
        // Most files are read before the window is drawn.
        let early = text.recv_timeout(WAIT);
        self.previewing = early.is_err().then_some(text);
        if let Some(text) = early.unwrap_or_else(|_| Some("Reading…".into())) {
            self.dialog = Some(Dialog::Preview(path, text));
        }
    }

    /// Take in the text of the file being previewed, if someone still waits
    /// for it.
    pub(super) fn hear_preview(&mut self) {
        let Some(Dialog::Preview(_, shown)) = &mut self.dialog else {
            self.previewing = None;
            return;
        };
        let Some(text) = self.previewing.as_ref().and_then(|p| p.try_recv().ok()) else {
            return;
        };
        self.previewing = None;
        match text {
            Some(text) => *shown = text,
            None => self.dialog = None,
        }
    }

    // Put the shortcut, sign-in and both files to what is chosen. What went
    // through before something failed is put back, so that what is in force is
    // what the files say.
    fn store_options(&mut self) -> Result<(), String> {
        let shortcut = self.options.hotkey != self.prefs.hotkey;
        let startup = self.options.startup != self.prefs.startup;
        // Files can be opened while Settings is. Who chose here is not asked.
        self.options.openings = self.prefs.openings;
        self.options.offers = self.prefs.offers;
        if self.options.remember_opened != self.prefs.remember_opened {
            self.options.settle_offer();
        }
        if shortcut {
            self.shortcut.set(&self.options.hotkey)?;
            self.hotkey_live = !self.options.hotkey.is_empty();
            self.hotkey_problem = None;
        }
        let mut stored = Ok(());
        if startup {
            stored = preferences::startup(self.options.startup)
                .map_err(|e| failure("Could not change launch at sign-in.", &e));
        }
        if stored.is_ok() {
            self.settle_pictures();
            stored = (self.options.save())
                .map_err(|e| failure("Could not save preferences.", &e))
                .and_then(|()| {
                    platform::save(&self.draft).map_err(|e| {
                        let _ = self.prefs.save();
                        failure("Could not save settings.", &e)
                    })
                });
            if stored.is_err() && startup {
                let _ = preferences::startup(self.prefs.startup);
            }
        }
        if stored.is_err() && shortcut {
            self.register_saved();
        }
        stored
    }

    // Register the shortcut of the saved preferences, and keep why not.
    pub fn register_saved(&mut self) {
        self.hotkey_problem = self.shortcut.set(&self.prefs.hotkey).err();
        self.hotkey_live = self.hotkey_problem.is_none() && !self.prefs.hotkey.is_empty();
    }

    pub(super) fn save_options(&mut self, ctx: &Context) -> Result<(), String> {
        self.store_options()?;
        let rebuild = self.config != self.draft
            || self.options.keep_index != self.prefs.keep_index
            || self.options.low_memory != self.prefs.low_memory;
        if self.options.remember_opened != self.prefs.remember_opened {
            // Also where it is being asked just now.
            self.offer = offer::Offer::Over;
        }
        self.prefs = self.options.clone();
        // The app that had the keys may be gone by now. If not, all else is
        // saved all the same.
        if self.hotkey_problem.is_some() && !wayland() {
            self.register_saved();
            if let Some(problem) = &self.hotkey_problem {
                self.warn(shortcut_note(problem));
            }
        }
        #[cfg(windows)]
        tray::keep(self.prefs.keep_running);
        if !self.prefs.remember_opened {
            self.forget_opened();
        }
        self.settle_recent();
        self.prefs.apply_theme(ctx);
        if rebuild {
            self.config = self.draft.clone();
            self.restart(false);
        }
        // All else is saved and done by now.
        if let Err(e) = self.read_pictures(false) {
            self.warn(e);
        }
        Ok(())
    }
}

// Whether the compositor alone gives shortcuts, so that Settings cannot help.
fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

// A message of what is wrong with the shortcut.
pub fn shortcut_note(problem: &str) -> String {
    if wayland() {
        return problem.to_owned();
    }
    format!("{problem} You can change the shortcut in Settings.")
}

// What Settings says of the shortcut, given what is wrong with it.
fn shortcut_about(problem: Option<&str>) -> String {
    match problem {
        None => "Opens quick search from any app. Leave empty for none.".to_owned(),
        Some(problem) => format!("Not working. {problem} Choose other keys, or Save to try again."),
    }
}

/// How the file at `path` begins, or why that is not shown. None where the
/// system shows it in a window of its own.
fn previewed(path: &Path, online_only: impl Fn(&std::fs::Metadata) -> bool) -> Option<String> {
    use std::io::Read;
    let none = "No text preview available";
    // Kept until it is read, as an eject of its drive waits for that.
    let Some(_pass) = biteverything::eject::pass(path) else {
        return Some(none.into());
    };
    let meta = path.symlink_metadata();
    if let Ok(m) = &meta
        && online_only(m)
    {
        // Reading it would download it.
        let size = platform::bytes(m.len());
        let why = "This file is only online. Open it to download it.";
        return Some(format!("{size}   ·   {why}"));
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
    let Some(m) = meta.ok().filter(std::fs::Metadata::is_file) else {
        return Some(none.into());
    };
    let mut data = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(16385).read_to_end(&mut data));
    if read.is_err() || data.contains(&0) {
        return Some(format!("{}   ·   {none}", platform::bytes(m.len())));
    }
    let more = data.len() > 16384;
    data.truncate(16384);
    let mut text = String::from_utf8_lossy(&data).into_owned();
    if more {
        text.push_str("\n…")
    }
    Some(text)
}

#[test]
fn a_file_that_is_only_online_is_not_read_for_a_preview() {
    let file = std::env::temp_dir().join(format!("bit-preview-{}.txt", std::process::id()));
    std::fs::write(&file, "secret").unwrap();
    let told = previewed(&file, |_| true).unwrap();
    assert!(told.contains("only online") && !told.contains("secret"));
    #[cfg(not(target_os = "macos"))]
    assert_eq!(previewed(&file, |_| false).unwrap(), "secret");
    // As Windows marks a file that is kept elsewhere.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::*;
        let name: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
        // The name is NUL terminated and outlives the call.
        assert!(unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_OFFLINE) } != 0);
        let told = previewed(&file, biteverything::online_only).unwrap();
        assert!(told.contains("only online"), "{told}");
    }
    std::fs::remove_file(&file).unwrap();
}

// What could not be done, and why. A message of the app's own says both.
fn failure(what: &str, e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(_) => format!("{what} {e}"),
        None => e.to_string(),
    }
}

#[test]
fn the_keyboard_goes_where_it_is_of_use_after_a_dialog() {
    let paths = || vec![PathBuf::from("/a")];
    let of_rows = [
        Dialog::Preview("/a".into(), String::new()),
        Dialog::Open(paths()),
        Dialog::Trash(paths(), false),
    ];
    for dialog in &of_rows {
        assert_eq!(keys_after(dialog, true, false), Keys::Rows);
        assert_eq!(keys_after(dialog, false, false), Keys::Search);
        assert_eq!(keys_after(dialog, true, true), Keys::Usage);
    }
    for dialog in [Dialog::Settings, Dialog::Help] {
        assert_eq!(keys_after(&dialog, true, false), Keys::Search);
        assert_eq!(keys_after(&dialog, false, false), Keys::Search);
    }
}
