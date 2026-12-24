//! The words in pictures as the window has them: when they are read, the part
//! of Settings about them, and the two switches in the footer.
use super::*;
use biteverything::{
    ocr::Refused,
    pictures::{Pictures, Standing, State, Stop, words},
};
use dialogs::List;

/// What Settings shows of reading pictures.
#[derive(Default)]
pub struct Reading {
    // Whether this computer can. Filled in from another thread each time
    // Settings opens, as it takes starting a program.
    able: Arc<Mutex<Option<Result<(), Refused>>>>,
    // The words an earlier run left while nothing is read, in bytes.
    left: u64,
    // The switch was pressed, and what that means is to be read first.
    asking: bool,
    // Settings was opened to set this up for the switch in the footer.
    wanted: bool,
    // The keys go back to the switch, as what was pressed is gone.
    answered: bool,
    // Frames in which to bring this part of Settings into view.
    show: u8,
}

const TITLE: &str = "Read words in pictures";
const TAKEN: &str = "Another copy of the app has the saved words, so they were not deleted. Close it, then press Forget in Settings.";

/// Where the words are kept, beside the index.
fn file() -> Option<PathBuf> {
    Some(platform::cache()?.with_file_name("pictures.bin"))
}

/// Why this computer cannot read pictures, for whoever wants to change that.
fn unable(why: Refused) -> String {
    if cfg!(target_os = "linux") {
        if biteverything::share::flatpak().is_some() {
            "Not available in the Flathub version, which cannot run tesseract.".into()
        } else if why == Refused::NoLanguage {
            "The program tesseract has no language to read. Install one from your distribution's packages, then open Settings again.".into()
        } else {
            "Needs the program tesseract. Install it from your distribution's packages, then open Settings again.".into()
        }
    } else if cfg!(windows) && why == Refused::NoLanguage {
        "Windows has no language that can read pictures. Add one in Windows Settings › Time & language.".into()
    } else {
        why.to_string()
    }
}

impl App {
    /// Reads pictures as the preferences say, or stops and deletes the words.
    /// With neither chosen, as when the preferences could not be read, nothing
    /// is read and nothing deleted.
    pub(super) fn read_pictures(&mut self, launch: bool) -> Result<(), String> {
        let Some(file) = file() else { return Ok(()) };
        if launch && !self.unsure() {
            let config = &self.config;
            self.prefs.picture_folders.retain(|p| config.allows(p));
        }
        // The sandbox has no program to read them with.
        let sandbox = biteverything::share::flatpak().is_some();
        let folders = self.prefs.reading().filter(|_| !sandbox);
        if let Some(folders) = folders.map(<[_]>::to_vec) {
            if self.album.ask(|p| p.change(folders.clone())).is_none() {
                let pictures = Pictures::start(&file, folders)
                    .map_err(|e| format!("Could not start reading pictures. {e}"))?;
                self.album.set(Some(pictures));
            }
            return Ok(());
        }
        let before = self.album.set(None);
        // Nobody asked for the words to go where only the folders are missing.
        let on = self.prefs.read_pictures == Some(true);
        if self.prefs.read_pictures.is_none() || on && self.unsure() {
            return Ok(());
        }
        let gone = before.map_or_else(|| words::forget(&file), |p| p.forget());
        gone.map_err(|e| match e.kind() {
            std::io::ErrorKind::WouldBlock => TAKEN.into(),
            _ => format!("Could not delete the saved words. {e}"),
        })
    }

    // Whether it is not known which locations there were, as when they could
    // not be read, or were never saved. What lies in none may then be in one
    // that got lost.
    fn unsure(&self) -> bool {
        let saved = platform::config().is_ok_and(|p| p.exists());
        self.config.roots.is_empty() || !saved
    }

    /// Turn reading off and delete the words, at once.
    fn forget_pictures(&mut self) {
        for prefs in [&mut self.prefs, &mut self.options] {
            prefs.read_pictures = Some(false);
            prefs.search_pictures = false;
        }
        // Saved first: cut short after that, the next launch goes on with it.
        let saved = self
            .prefs
            .save()
            .map_err(|e| format!("Could not save that this is off. {e}"));
        self.error = saved
            .and(self.read_pictures(false))
            .err()
            .unwrap_or_default();
        self.reading.asking = false;
        self.reading.left = left();
    }

    /// What Settings needs to know each time it opens.
    pub(super) fn settings_opened(&mut self, ctx: &Context) {
        self.picturing.clear();
        self.reading = Reading {
            left: left(),
            ..Reading::default()
        };
        if biteverything::share::flatpak().is_some() {
            *self.reading.able.lock().unwrap() = Some(Err(Refused::Engine("")));
            return;
        }
        let (able, ctx) = (self.reading.able.clone(), ctx.clone());
        std::thread::spawn(move || {
            let ready = biteverything::pictures::ready();
            *able.lock().unwrap() = Some(ready);
            ctx.request_repaint();
        });
    }

    /// Whether reading pictures, where that is chosen in Settings, has a folder
    /// to read. Says so if not. One that had none before is let be.
    pub(super) fn pictures_have_folder(&mut self) -> bool {
        let on = self.options.read_pictures == Some(true);
        let new = self.reading.wanted
            || self.prefs.read_pictures != Some(true)
            || !self.prefs.picture_folders.is_empty();
        let folders = &self.options.picture_folders;
        let within = |p: &PathBuf| self.draft.allows(p);
        let bare = self.draft.roots.is_empty();
        // Not dropped without a word where its location may have got lost.
        let astray = (folders.iter())
            .find(|p| !within(p) && self.prefs.picture_folders.contains(p))
            .filter(|_| on && !bare && self.unsure());
        self.error = if let Some(folder) = astray {
            format!(
                "Words are read from pictures in {}, which is in no search location. Add its location, or remove it under Words in pictures.",
                folder.display()
            )
        } else if !on || !new || folders.iter().any(within) || bare && !folders.is_empty() {
            return true;
        } else {
            "Words in pictures needs a folder. Add one inside a search location, or turn it off."
                .into()
        };
        self.reading.show = 3;
        false
    }

    /// Before the preferences are saved: only folders that are searched can
    /// have their pictures read, and only read ones can be searched. All stay
    /// while there are no locations, or none to go by.
    pub(super) fn settle_pictures(&mut self) {
        let (draft, unsure) = (&self.draft, self.unsure());
        let kept = |p: &PathBuf| unsure && self.prefs.picture_folders.contains(p);
        if !draft.roots.is_empty() {
            let folders = &mut self.options.picture_folders;
            folders.retain(|p| draft.allows(p) || kept(p));
        }
        let on = self.options.reading().is_some();
        self.options.search_pictures = on && (self.options.search_pictures || self.reading.wanted);
    }

    pub(super) fn picture_settings(&mut self, ui: &mut Ui) {
        group_heading(ui, "Words in pictures", "", false);
        let top = ui.cursor().top();
        let on = self.options.read_pictures == Some(true);
        let unable = match *self.reading.able.lock().unwrap() {
            Some(Err(why)) => Some(unable(why)),
            _ => None,
        };
        group(ui, |ui| {
            let about = unable.as_deref().unwrap_or(
                "Lets content: and Pictures in the footer find pictures by the words in them. Each is read once, on this computer, while it is plugged in and not busy. The words are saved here, and can include passwords or card numbers from screenshots. Off deletes them.",
            );
            let mut next = on;
            setting(ui, TITLE, about, toggle_width(), |ui| {
                // What is on can be turned off whatever else is missing.
                if unable.is_some() && !on {
                    ui.disable();
                }
                let switch = toggle(ui, &mut next, TITLE);
                if self.reading.show > 0 || std::mem::take(&mut self.reading.answered) {
                    switch.request_focus();
                }
            });
            if next != on && on {
                self.options.read_pictures = Some(false);
            } else if next != on {
                self.reading.asking ^= true;
            }
            if self.reading.asking {
                divider(ui);
                self.ask_about_pictures(ui);
            }
            if on {
                self.picture_folders(ui);
            }
            self.saved_words(ui);
        });
        // The first frame may not know yet how much there is to scroll.
        if self.reading.show > 0 {
            self.reading.show -= 1;
            let from = pos2(ui.min_rect().left(), top - 40.);
            let area = Rect::from_min_max(from, ui.min_rect().max);
            ui.scroll_to_rect(area, Some(Align::TOP));
            ui.ctx().request_repaint();
        }
    }

    // What is kept, before anything is.
    fn ask_about_pictures(&mut self, ui: &mut Ui) {
        ui.add_space(14.);
        let text = "Screenshots can show passwords, card numbers and private messages. Their words will be saved in a file on this computer. The file is not encrypted, so programs you run can read it. Nothing is sent anywhere, and Forget or turning this off deletes the file.";
        ui.add(Label::new(RichText::new(text).size(13.).color(text_color())).wrap());
        ui.add_space(12.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if action(ui, "Turn on", true).clicked() {
                self.options.read_pictures = Some(true);
                (self.reading.asking, self.reading.answered) = (false, true);
            }
            if action(ui, "Not now", false).clicked() {
                (self.reading.asking, self.reading.answered) = (false, true);
            }
        });
        ui.add_space(16.);
    }

    fn picture_folders(&mut self, ui: &mut Ui) {
        divider(ui);
        setting(
            ui,
            "Folders",
            "Pictures in and below these folders are read. Each has to be inside a search location.",
            0.,
            |_| {},
        );
        divider(ui);
        let mut remove = None;
        for (i, path) in self.options.picture_folders.iter().enumerate() {
            let tip = format!(
                "Stop reading pictures in {} and delete their words",
                path.display()
            );
            // Its location was taken off the list meanwhile.
            let note = (!self.draft.allows(path)).then_some("Not in a search location");
            if dialogs::folder_row(ui, path, &tip, note) {
                remove = Some(i);
            }
            divider(ui);
        }
        if self.options.picture_folders.is_empty() {
            dialogs::empty_row(ui, "No folders yet. Add one to begin.");
            divider(ui);
        }
        let hint = "Type a folder path";
        let (add, browse) = dialogs::folder_entry(ui, &mut self.picturing, hint, "Add");
        divider(ui);
        if let Some(i) = remove {
            self.options.picture_folders.remove(i);
        }
        if add {
            self.folder_typed(List::Pictures);
        }
        if browse {
            self.browse(ui.ctx(), List::Pictures);
        }
        let standing = self.album.ask(Pictures::progress);
        let about = match standing {
            Some(standing) => standing.to_string(),
            None => "Begins once you save.".into(),
        };
        setting(ui, "Progress", &about, 0., |_| {});
        // Only while it goes on and someone may be looking at it.
        let goes_on = standing.is_some_and(|s| {
            s.waiting || !matches!(s.state, State::Idle | State::Held | State::Stopped(_))
        });
        if goes_on && ui.input(|i| i.focused) {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    // Also while it is off, for what is still there then.
    fn saved_words(&mut self, ui: &mut Ui) {
        let bytes = match self.album.ask(Pictures::progress) {
            // Not open here, but there all the same.
            Some(standing) if standing.state == State::Stopped(Stop::Taken) => left(),
            Some(standing) => standing.bytes,
            None if self.reading.left > 0 => self.reading.left,
            None => return,
        };
        divider(ui);
        let about = format!("{} on this computer.", platform::bytes(bytes));
        setting(ui, "Saved words", &about, 96., |ui| {
            if action_sized(ui, "Forget", false, 96.)
                .on_hover_text("Delete the saved words and stop reading pictures")
                .clicked()
            {
                self.forget_pictures();
            }
        });
    }

    /// Hand what the two switches are set to on to the query. With nothing
    /// typed they change nothing, so nothing is searched anew for them.
    pub(super) fn switches(&mut self) {
        let typed = !self.query.text.trim().is_empty();
        self.query.inside = typed && self.prefs.search_inside;
        self.query.pictures = typed && self.pictures_on();
        let words = self.album.ask(Pictures::words).flatten();
        self.query.words =
            words.filter(|_| self.query.pictures || typed && self.query.reads_contents());
    }

    fn pictures_on(&self) -> bool {
        self.prefs.search_pictures && self.album.ask(|_| ()).is_some()
    }

    pub(super) fn switch_inside(&mut self) {
        self.prefs.search_inside ^= true;
        self.switched();
    }

    pub(super) fn switch_pictures(&mut self, ctx: &Context) {
        if self.album.ask(|_| ()).is_none() {
            self.settings(ctx);
            // In the first frame the panel is only measured.
            (self.reading.show, self.reading.wanted) = (3, true);
            return;
        }
        self.prefs.search_pictures ^= true;
        self.switched();
    }

    fn switched(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.warn(format!("Could not save the switch. {e}"));
        }
    }

    /// How far reading pictures has come, for a search that asks for their
    /// words and may find more once all are read.
    pub(super) fn pictures_left(&self) -> Option<Standing> {
        let asks = self.query.pictures || self.query.words.is_some();
        let standing = self.album.ask(Pictures::progress).filter(|_| asks);
        standing.filter(Standing::unfinished)
    }

    /// The two switches, up to `right`. Returns where they begin.
    pub(super) fn foot_switches(&mut self, ui: &mut Ui, right: f32, y: f32) -> f32 {
        let ctx = ui.ctx().clone();
        let standing = self.album.ask(Pictures::progress);
        let read;
        let pictures = if standing.is_none() {
            "Finds pictures by the words in them, such as screenshots and scans. Choose the folders to read in Settings first: a click opens it."
        } else if standing.is_some_and(|s| s.state == State::Stopped(Stop::Taken)) {
            "Another copy of the app has the saved words, so they cannot be searched here."
        } else {
            let about = "Also looks for your words in the pictures read so far. Quick, as it searches the saved words and opens no picture. Reading them is set in Settings.";
            read = match standing.filter(Standing::unfinished) {
                Some(standing) => format!("{about}\n\n{standing}"),
                None => about.into(),
            };
            &read
        };
        let inside = "Also looks for your words inside documents, text and code. Names show at once, what is found inside follows below them. Reads your files while you search, so it uses more of the disk and processor. Off searches names only.";
        let (on, keys) = (self.prefs.search_inside, format!("{MOD} I"));
        let inside = ("Inside files", on, inside, &*keys);
        let (on, keys) = (self.pictures_on(), format!("{MOD} P"));
        let pictures = ("Pictures", on, pictures, &*keys);
        let (left, [inside, pictures]) = foot_switches(ui, right, y, [inside, pictures]);
        if inside.clicked() {
            self.switch_inside();
        }
        if pictures.clicked() {
            self.switch_pictures(&ctx);
        }
        left
    }
}

// How much of saved words is there, whoever left them.
fn left() -> u64 {
    file()
        .and_then(|f| f.symlink_metadata().ok())
        .map_or(0, |m| m.len())
}
