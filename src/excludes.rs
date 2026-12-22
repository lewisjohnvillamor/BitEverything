//! The names left out wherever they are, in Settings.
use super::*;
use biteverything::rules::{CLUTTER, is_pattern, pattern};

impl App {
    pub(super) fn excluded_names(&mut self, ui: &mut Ui) {
        group_heading(
            ui,
            "Excluded names",
            "Files and folders to leave out wherever they are, such as *.tmp or target/debug.",
            false,
        );
        let excluded = &mut self.draft.excluded;
        let mut enter = false;
        group(ui, |ui| {
            let has = |all: &[PathBuf], name: &str| all.iter().any(|p| p.as_os_str() == name);
            let was = CLUTTER.iter().all(|c| has(excluded, c));
            let mut on = was;
            setting(
                ui,
                "Developer clutter",
                "Leaves out node_modules, .git, caches and build output.",
                toggle_width(),
                |ui| {
                    toggle(ui, &mut on, "Leave out developer clutter");
                },
            );
            if on && !was {
                for name in CLUTTER {
                    if !has(excluded, name) {
                        excluded.push(name.into());
                    }
                }
            } else if was && !on {
                excluded.retain(|p| !CLUTTER.iter().any(|c| p.as_os_str() == *c));
            }
            divider(ui);
            if excluded.iter().any(|p| is_pattern(p)) {
                ui.add_space(12.);
                let mut remove = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6., 6.);
                    for (i, path) in excluded.iter().enumerate().filter(|(_, p)| is_pattern(p)) {
                        if name_chip(ui, &path.to_string_lossy()) {
                            remove = Some(i);
                        }
                    }
                });
                ui.add_space(12.);
                divider(ui);
                if let Some(i) = remove {
                    excluded.remove(i);
                }
            }
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::hover());
            let mut row = ui.new_child(
                UiBuilder::new()
                    .max_rect(r)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            row.spacing_mut().item_spacing.x = 10.;
            let pressed = action(&mut row, "Exclude", false).clicked();
            let width = row.available_width();
            let typed = field(
                &mut row,
                &mut self.naming,
                "Type a name to leave out",
                width,
            );
            let entered = typed.lost_focus() && row.input(|i| i.key_pressed(Key::Enter));
            enter = pressed || entered;
        });
        if enter {
            self.name_typed();
        }
    }

    // Take in the name in the box. Whether there was nothing wrong with it.
    pub(super) fn name_typed(&mut self) -> bool {
        let text = self.naming.clone();
        let done = text.trim().is_empty() || self.exclude_name(&text);
        if done {
            self.naming.clear();
        }
        done
    }

    // Leave out this name wherever it is, or say what is wrong with it.
    pub(super) fn exclude_name(&mut self, text: &str) -> bool {
        match pattern(text) {
            Ok(name) => {
                if !self.draft.excluded.contains(&name) {
                    self.draft.excluded.push(name);
                }
                self.error.clear();
                true
            }
            Err(problem) => {
                self.error = problem;
                false
            }
        }
    }
}

// An excluded name, which a click takes away again.
fn name_chip(ui: &mut Ui, name: &str) -> bool {
    let font = FontId::proportional(13.);
    let mut job = text::LayoutJob::simple_singleline(name.to_owned(), font, ink());
    job.wrap = text::TextWrapping::truncate_at_width(240.);
    let galley = ui.painter().layout_job(job);
    let size = vec2(galley.size().x + 36., 28.);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let radius = if fluent() { 4 } else { 7 };
    p.rect_filled(r, radius, if resp.hovered() { select() } else { hover() });
    if resp.has_focus() {
        p.rect_stroke(r, radius, Stroke::new(2_f32, blue()), StrokeKind::Inside);
    }
    p.galley(
        pos2(r.left() + 10., r.center().y - galley.size().y / 2.),
        galley,
        ink(),
    );
    symbol(
        p,
        pos2(r.right() - 14., r.center().y),
        12.,
        muted(),
        Icon::Close,
    );
    accessible(ui, &resp, &format!("Stop excluding {name}"), None);
    resp.on_hover_text(format!("Stop excluding {name}"))
        .clicked()
}
