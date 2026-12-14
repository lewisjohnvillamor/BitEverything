use super::*;

impl App {
    pub(super) fn settings(&mut self) {
        self.draft = self.config.clone();
        self.error.clear();
        self.input.clear();
        self.dialog = Some(Dialog::Settings);
    }

    fn add(&mut self, path: PathBuf, exclude: bool) {
        if !path.is_absolute() || !path.is_dir() {
            self.error = "Enter an absolute path to an accessible folder.".into();
            return;
        }
        #[cfg(not(windows))]
        let path = path.canonicalize().unwrap_or(path);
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
        let modal=Modal::new(Id::new("dialog")).frame(Frame::window(&ctx.style()).inner_margin(24)).show(ctx,|ui|{
            ui.set_width(450.);
            ui.spacing_mut().item_spacing.y=10.;
            let head=match dialog{Dialog::Settings=>"Settings",Dialog::Help=>"Search tips",Dialog::Open(_)=>"Open this item?"};
            ui.horizontal(|ui|{
                ui.label(RichText::new(head).font(bold(22.)).color(INK));
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    let r=ui.allocate_space(vec2(28.,28.)).1;
                    close=icon_button(ui,r,Icon::Close,"Close").clicked();
                });
            });
            match &dialog{
                Dialog::Open(path)=>{
                    ui.label("This file may run a program. Only open it if you trust its source.");
                    ui.label(path.display().to_string());
                    ui.horizontal(|ui|{
                        if ui.button("Cancel").clicked(){close=true;}
                        if ui.button("Open").clicked(){self.launch(path,false);close=true;}
                    });
                }
                Dialog::Help=>{
                    ui.label("Combine words in any order. Searches ignore case.");
                    for (query,desc) in [("annual report","Both words in a name"),("\"annual report\"","An exact phrase"),("report -draft","Exclude a word"),("ext:pdf,docx","Match file types"),("path:Downloads","Match a parent path")]{
                        ui.horizontal(|ui|{
                            ui.add_sized([160.,24.],Label::new(RichText::new(query).monospace().color(BLUE)));
                            ui.label(desc);
                        });
                    }
                    ui.separator();
                    ui.label(RichText::new("Keyboard shortcuts").font(bold(16.)));
                    for (key,desc) in [(format!("{MOD} K"),"Focus search"),("↑   ↓".into(),"Select a result"),("Enter".into(),"Open selected item"),("Shift Enter".into(),"Show in folder"),(format!("{MOD} Shift C"),"Copy path"),(format!("{MOD} R"),"Rebuild index"),("Esc".into(),"Clear search, then filters")]{
                        ui.horizontal(|ui|{ui.add_sized([160.,18.],Label::new(RichText::new(key).font(bold(13.))));ui.label(desc);});
                    }
                }
                Dialog::Settings=>{
                    ui.label("Only names and metadata are indexed. The index stays in memory and is cleared when you quit.");
                    ScrollArea::vertical().id_salt("settings").max_height((ctx.screen_rect().height()-305.).max(130.)).show(ui,|ui|{
                        for exclude in [false,true]{
                            let list=if exclude{&mut self.draft.excluded}else{&mut self.draft.roots};
                            let mut add=false;
                            ui.horizontal(|ui|{
                                ui.label(RichText::new(if exclude{"Excluded folders"}else{"Search locations"}).font(bold(15.)));
                                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                                    add=ui.button(if exclude{"Exclude…"}else{"Add folder…"}).clicked();
                                });
                            });
                            let mut remove=None;
                            for (i,path) in list.iter().enumerate(){
                                ui.horizontal(|ui|{
                                    ui.add_sized([345.,24.],Label::new(path.display().to_string()).truncate()).on_hover_text(path.display().to_string());
                                    if ui.small_button("Remove").clicked(){remove=Some(i);}
                                });
                            }
                            if let Some(i)=remove{list.remove(i);}
                            if add && let Some(path)=rfd::FileDialog::new().pick_folder(){self.add(path,exclude);}
                            ui.separator();
                        }
                        ui.checkbox(&mut self.draft.hidden,"Include hidden files and folders");
                        #[cfg(windows)]
                        if tray::active(){ui.label("Closing this window keeps search in the tray. Right-click the tray icon to quit.");}
                    });
                    ui.horizontal(|ui|{
                        ui.add(TextEdit::singleline(&mut self.input).hint_text("Or enter a folder path").desired_width(280.));
                        if ui.button("Add").clicked(){self.add(PathBuf::from(&self.input),false)}
                        if ui.button("Exclude").clicked(){self.add(PathBuf::from(&self.input),true)}
                    });
                    if !self.error.is_empty(){ui.colored_label(rgb(0xbf3737),&self.error);}
                    ui.horizontal(|ui|{
                        ui.label(RichText::new(concat!("BitEverything  ",env!("CARGO_PKG_VERSION"))).size(12.).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                            if ui.add(Button::new(RichText::new("Save changes").color(WHITE)).fill(BLUE)).clicked(){
                                match platform::save(&self.draft){
                                    Ok(())=>{if self.config!=self.draft{self.config=self.draft.clone();self.restart(ctx);}close=true;}
                                    Err(e)=>self.error=format!("Could not save settings. {e}")
                                }
                            }
                            if ui.button("Cancel").clicked(){close=true;}
                        });
                    });
                }
            }
        });
        if !close && !modal.should_close() {
            self.dialog = Some(dialog);
        }
    }
}
