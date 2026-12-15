use super::*;

impl App {
    pub(super) fn settings(&mut self, ctx: &Context) {
        self.draft = self.config.clone();
        let (drives, ctx) = (self.drives.clone(), ctx.clone());
        std::thread::spawn(move || {
            *drives.lock().unwrap() = platform::drives();
            ctx.request_repaint();
        });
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
        #[cfg(not(windows))]
        let path = path.canonicalize().unwrap_or(path);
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
                    Dialog::Settings => "Settings",
                    Dialog::Help => "Search tips",
                    Dialog::Open(_) => "Open this item?",
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(head).font(bold(22.)).color(INK));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let r = ui.allocate_space(vec2(28., 28.)).1;
                        close = icon_button(ui, r, Icon::Close, "Close").clicked();
                    });
                });
                match &dialog {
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
                        Self::help(ui);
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
        ] {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [160., 24.],
                    Label::new(RichText::new(query).monospace().color(BLUE)),
                );
                ui.label(desc);
            });
        }
        ui.separator();
        ui.label(RichText::new("Keyboard shortcuts").font(bold(16.)));
        for (key, desc) in [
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
        ui.label("Only names, sizes and dates are indexed. Nothing leaves this computer.");
        let panel_height = (ctx.screen_rect().height() - 305.).max(130.);
        ScrollArea::vertical()
            .id_salt("settings")
            .max_height(panel_height)
            .show(ui, |ui| {
                self.folder_lists(ui);
                ui.checkbox(&mut self.draft.hidden, "Include hidden files and folders");
                ui.checkbox(&mut self.draft.persist, "Keep the index between launches")
                    .on_hover_text(
                        "Start from the saved index and read only what changed. \
                         Turn this off to keep the index in memory only.",
                    );
                #[cfg(windows)]
                if tray::active() {
                    ui.label("Close to keep searching in the tray. Right-click the icon to quit.");
                }
            });
        ui.horizontal(|ui| {
            Frame::new()
                .stroke(Stroke::new(1_f32, LINE))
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
                    .color(MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(Button::new(RichText::new("Save changes").color(WHITE)).fill(BLUE))
                    .clicked()
                {
                    match platform::save(&self.draft) {
                        Ok(()) => {
                            if self.config != self.draft {
                                self.config = self.draft.clone();
                                self.restart(ctx, false);
                            }
                            close = true;
                        }
                        Err(e) => self.error = format!("Could not save settings. {e}"),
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
                    // A path as short as a drive's starts at the left like the rest.
                    let row = Layout::left_to_right(Align::Center);
                    ui.allocate_ui_with_layout(vec2(345., 24.), row, |ui| {
                        ui.add(Label::new(path.display().to_string()).truncate())
                            .on_hover_text(path.display().to_string());
                        ui.allocate_space(ui.available_size());
                    });
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                let removed = list.remove(i);
                if !exclude {
                    self.draft.excluded.retain(|p| !p.starts_with(&removed));
                }
            }
            // Whole drives not yet covered by a location, one click each.
            let mut drive = None;
            let drives = self.drives.lock().unwrap().clone();
            let open = |d: &&PathBuf| !self.draft.roots.iter().any(|root| d.starts_with(root));
            if !exclude && drives.iter().any(|d| open(&d)) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Add a drive").size(13.).color(MUTED));
                    for d in drives.iter().filter(open) {
                        if ui.small_button(d.display().to_string()).clicked() {
                            drive = Some(d.clone());
                        }
                    }
                });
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
