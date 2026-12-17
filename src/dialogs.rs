use super::*;

impl App {
    pub(super) fn settings(&mut self, ctx: &Context) {
        self.draft = self.config.clone();
        // A dead network mount can take long to answer, so drives are
        // listed away from the window.
        let (drives, ctx) = (self.drives.clone(), ctx.clone());
        std::thread::spawn(move || {
            *drives.lock().unwrap() = platform::drives();
            ctx.request_repaint();
        });
        self.options = self.prefs.clone();
        self.error.clear();
        self.input.clear();
        self.dialog = Some(Dialog::Settings);
    }

    fn add(&mut self, path: PathBuf, exclude: bool) {
        if !path.is_absolute()
            || !path.is_dir()
            || path
                .components()
                .any(|p| p == std::path::Component::ParentDir)
        {
            self.error = "Enter an absolute path to an accessible folder.".into();
            return;
        }
        let path = biteverything::index::real(&path);
        if !exclude && self.draft.excluded.iter().any(|p| path.starts_with(p)) {
            self.error = "Remove the matching exclusion before adding this location.".into();
            return;
        }
        if exclude
            && !self
                .draft
                .roots
                .iter()
                .any(|p| path.starts_with(p) && &path != p)
        {
            self.error = "Choose a subfolder of a search location.".into();
            return;
        }
        let list = if exclude {
            &mut self.draft.excluded
        } else {
            &mut self.draft.roots
        };
        if list.iter().any(|p| path.starts_with(p)) {
            self.error = "This folder is already covered by a parent location.".into();
            return;
        }
        list.retain(|p| !p.starts_with(&path));
        list.push(path);
        self.input.clear();
        self.error.clear();
    }

    pub(super) fn dialogs(&mut self, ctx: &Context) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut close = false;
        let modal = Modal::new(Id::new("dialog"))
            .frame(Frame::window(&ctx.style()).inner_margin(24))
            .show(ctx, |ui| {
                ui.set_width(450.);
                ui.spacing_mut().item_spacing.y = 10.;
                let head = match dialog {
                    Dialog::Preview(..) => "Preview",
                    Dialog::Settings => "Settings",
                    Dialog::Help => "Search tips",
                    Dialog::Open(_) => "Open this item?",
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(head).font(bold(22.)).color(ink()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let r = ui.allocate_space(vec2(28., 28.)).1;
                        close = icon_button(ui, r, Icon::Close, "Close").clicked();
                    });
                });
                match &dialog {
                    Dialog::Preview(path, text) => {
                        ui.label(path.display().to_string());
                        ui.separator();
                        ScrollArea::vertical()
                            .max_height((ctx.screen_rect().height() - 185.).max(80.))
                            .show(ui, |ui| {
                                ui.add(Label::new(RichText::new(text).monospace()).wrap());
                            });
                    }
                    Dialog::Open(path) => {
                        ui.label(
                            "This file may run a program. Only open it if you trust its source.",
                        );
                        ui.label(path.display().to_string());
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                close = true;
                            }
                            if ui.button("Open").clicked() {
                                self.launch(path, false);
                                close = true;
                            }
                        });
                    }
                    Dialog::Help => {
                        ScrollArea::vertical()
                            .max_height(ctx.screen_rect().height() - 135.)
                            .show(ui, Self::help);
                    }
                    Dialog::Settings => {
                        close |= self.settings_panel(ctx, ui);
                    }
                }
            });
        if !close && !modal.should_close() {
            self.dialog = Some(dialog);
        }
    }

    fn help(ui: &mut Ui) {
        ui.label("Combine words in any order. Searches ignore case.");
        for (query, desc) in [
            ("annual report", "Both words in a name"),
            ("\"annual report\"", "An exact phrase"),
            ("report -draft", "Exclude a word"),
            ("ext:pdf,docx", "Match file types"),
            ("path:Downloads", "Match a parent path"),
            ("*.png size:>1mb", "Images larger than 1 MiB"),
            ("date:7d", "Modified in the last 7 days"),
            ("date:today", "Modified today"),
            ("regex:^img_\\d+\\.jpg$", "A pattern in the name"),
            ("content:budget ext:txt", "Text inside files (slower)"),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [160., 24.],
                    Label::new(RichText::new(query).monospace().color(blue())),
                );
                ui.label(desc);
            });
        }
        ui.separator();
        ui.label(RichText::new("Keyboard shortcuts").font(bold(16.)));
        for (key, desc) in [
            (format!("{MOD} B"), "Toggle sidebar labels"),
            (format!("{MOD} J"), "Toggle quick search"),
            (format!("{MOD} D"), "Save or remove a query"),
            ("Space or F3".into(), "Preview after selecting a row"),
            (format!("{MOD} K"), "Focus search"),
            ("↑   ↓".into(), "Select a result"),
            ("Enter".into(), "Open selected item"),
            ("Shift Enter".into(), "Show in folder"),
            (format!("{MOD} Shift C"), "Copy path"),
            (format!("{MOD} R"), "Rebuild index"),
            ("Esc".into(), "Clear search, then filters"),
        ] {
            ui.horizontal(|ui| {
                ui.add_sized([160., 18.], Label::new(RichText::new(key).font(bold(13.))));
                ui.label(desc);
            });
        }
    }
    fn settings_panel(&mut self, ctx: &Context, ui: &mut Ui) -> bool {
        let mut close = false;
        ui.label("Only names and metadata are indexed. Saved searches stay on this device.");
        let panel_height = (ctx.screen_rect().height() - 305.).max(130.);
        ScrollArea::vertical()
            .id_salt("settings")
            .max_height(panel_height)
            .show(ui, |ui| {
                ui.label(RichText::new("Appearance").font(bold(15.)));
                ui.horizontal(|ui|{for mode in ["System","Light","Dark"]{ui.selectable_value(&mut self.options.theme,mode.to_string(),mode);}});
                if platform::packaged() {
                    ui.label("Launch at sign-in: turn on BitEverything in Windows Settings › Apps › Startup.");
                } else {
                    ui.checkbox(&mut self.options.startup, "Launch at sign-in");
                }
                ui.checkbox(&mut self.options.keep_index,"Keep the index between launches");
                ui.small("Shows saved results at once, then brings them up to date. Turn off to delete the saved index.");
                ui.checkbox(&mut self.options.low_memory, "Use less memory");
                ui.small("Keeps a large index in a file the system can page out when other apps need memory. Searches after that read from disk, which is slower on a hard drive.");
                ui.horizontal(|ui|{ui.label("Global shortcut");ui.add(TextEdit::singleline(&mut self.options.hotkey).desired_width(167.).hint_text("Disabled"));if ui.button("Disable").clicked(){self.options.hotkey.clear();}});
                ui.separator();
                self.folder_lists(ui);
                ui.checkbox(&mut self.draft.hidden, "Include hidden files and folders");
                #[cfg(windows)]
                if tray::active() {
                    ui.label("Close to keep searching in the tray. Right-click the icon to quit.");
                }
            });
        ui.horizontal(|ui| {
            Frame::new()
                .stroke(Stroke::new(1_f32, line()))
                .corner_radius(6)
                .inner_margin(6)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.input)
                            .frame(false)
                            .hint_text("Or enter a folder path")
                            .desired_width(260.),
                    );
                });
            if ui.button("Add").clicked() {
                self.add(PathBuf::from(&self.input), false)
            }
            if ui.button("Exclude").clicked() {
                self.add(PathBuf::from(&self.input), true)
            }
        });
        if !self.error.is_empty() {
            ui.colored_label(rgb(0xbf3737), &self.error);
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(concat!("BitEverything  ", env!("CARGO_PKG_VERSION")))
                    .size(12.)
                    .color(muted()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(Button::new(RichText::new("Save changes").color(surface())).fill(blue()))
                    .clicked()
                {
                    match self.save_options(ctx) {
                        Ok(()) => close = true,
                        Err(e) => self.error = e,
                    }
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });

        close
    }

    fn folder_lists(&mut self, ui: &mut Ui) {
        for exclude in [false, true] {
            let list = if exclude {
                &mut self.draft.excluded
            } else {
                &mut self.draft.roots
            };
            let mut add = false;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if exclude {
                        "Excluded folders"
                    } else {
                        "Search locations"
                    })
                    .font(bold(15.)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    add = ui
                        .button(if exclude {
                            "Exclude…"
                        } else {
                            "Add folder…"
                        })
                        .clicked();
                });
            });
            let mut remove = None;
            for (i, path) in list.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [345., 24.],
                        Label::new(path.display().to_string()).truncate(),
                    )
                    .on_hover_text(path.display().to_string());
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            // Whole drives not yet covered by a location, one click each.
            let drives = self.drives.lock().unwrap().clone();
            let open = |d: &&PathBuf| !list.iter().any(|root| d.starts_with(root));
            let mut drive = None;
            if !exclude && drives.iter().any(|d| open(&d)) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Add a drive").size(13.).color(muted()));
                    for d in drives.iter().filter(open) {
                        if ui.small_button(d.display().to_string()).clicked() {
                            drive = Some(d.clone());
                        }
                    }
                });
            }
            if let Some(i) = remove {
                let removed = list.remove(i);
                if !exclude {
                    self.draft.excluded.retain(|p| !p.starts_with(&removed));
                }
            }
            if let Some(path) = drive {
                self.add(path, false);
            }
            if add && let Some(path) = rfd::FileDialog::new().pick_folder() {
                self.add(path, exclude);
            }
            ui.separator();
        }
    }
}
impl App {
    pub fn bookmark(&mut self) {
        if self.query.text.trim().is_empty() {
            self.notify("Type a search to save it");
            return;
        }
        let mut prefs = self.prefs.clone();
        if let Some(i) = prefs.saved.iter().position(|s| s == &self.query.text) {
            prefs.saved.remove(i);
        } else {
            prefs.saved.push(self.query.text.clone());
        }
        if prefs.save().is_ok() {
            self.prefs = prefs
        } else {
            self.notify("Could not save searches")
        }
    }
    pub fn preview(&mut self, path: PathBuf) {
        #[cfg(target_os = "macos")]
        if let Ok(mut child) = std::process::Command::new("qlmanage")
            .arg("-p")
            .arg(&path)
            .spawn()
        {
            std::thread::spawn(move || child.wait());
            return;
        }
        let mut body = "No text preview available".to_string();
        if let Ok(m) = path.symlink_metadata()
            && m.is_file()
        {
            use std::io::Read;
            body = format!("{}   ·   {}", platform::bytes(m.len()), body);
            let mut data = Vec::new();
            if let Ok(file) = std::fs::File::open(&path)
                && file.take(16385).read_to_end(&mut data).is_ok()
                && !data.contains(&0)
            {
                let more = data.len() > 16384;
                data.truncate(16384);
                body = String::from_utf8_lossy(&data).into_owned();
                if more {
                    body.push_str("\n…")
                }
            }
        }
        self.dialog = Some(Dialog::Preview(path, body))
    }
    fn save_options(&mut self, ctx: &Context) -> Result<(), String> {
        if self.options.hotkey != self.prefs.hotkey {
            self.shortcut.set(&self.options.hotkey)?
        }
        if self.options.startup != self.prefs.startup {
            preferences::startup(self.options.startup).map_err(|e| e.to_string())?
        }
        self.options.save().map_err(|e| e.to_string())?;
        platform::save(&self.draft).map_err(|e| e.to_string())?;
        let rebuild = self.config != self.draft
            || self.options.keep_index != self.prefs.keep_index
            || self.options.low_memory != self.prefs.low_memory;
        self.prefs = self.options.clone();
        self.prefs.apply_theme(ctx);
        if rebuild {
            self.config = self.draft.clone();
            self.restart(ctx, false);
        }
        Ok(())
    }
}
