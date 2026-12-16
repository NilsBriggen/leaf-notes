//! Keeping notes safe: restoring a backup, importing Markdown, and choosing between
//! the two versions of a page that was changed on two devices at once.
use crate::chrome::warn_color;
use crate::*;
use eframe::egui::{Align, Layout, RichText, ScrollArea};
use std::path::PathBuf;

impl NotesApp {
    /// What's in the backup the person picked, and whether to add it or replace everything with it.
    pub(crate) fn restore_window(&mut self, ctx: &egui::Context, path: PathBuf, mut parsed: Option<Store>) -> Option<(PathBuf, Option<Store>)> {
        if parsed.is_none() {
            match std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Store>(&b).ok()) {
                Some(b) => parsed = Some(b),
                None => {
                    self.restore_backup(&path);
                    return None;
                }
            }
        }
        let backup = parsed.as_ref().unwrap();
        let (notebooks, pages): (usize, usize) = (backup.notebooks.len(), backup.notebooks.iter().flat_map(|n| &n.sections).map(|s| s.pages.len()).sum());
        let mut choice = None;
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let m = crate::chrome::sheet::modal(ctx, fit, egui::Id::unique("restore-ask"), crate::chrome::sheet::Spec::new(440.0), |ui, _| {
            ui.label(RichText::new(tr("Restore a backup")).font(rich::serif(20.0)));
            ui.label(tf!("This backup has {n} notebook(s) with {p} page(s).", n = notebooks, p = pages));
            if self.st.sync_st.settings.on() {
                ui.label(RichText::new(tr("Sync is on: replacing everything also replaces the notes on your other devices.")).color(warn_color(ui)));
            }
            ui.add_space(8.0);
            if ui.button(tr("Add them as extra notebooks")).clicked() {
                choice = Some(1);
            }
            if ui.button(tr("Replace everything with the backup")).tip("What's here now is saved to a file in the notes folder first").clicked() {
                choice = Some(2);
            }
            if ui.button(tr("Cancel")).clicked() {
                choice = Some(0);
            }
        });
        if m.should_close() {
            choice = Some(0);
        }
        match choice {
            Some(1) => {
                self.restore_backup(&path);
                None
            }
            Some(2) => {
                let backup = parsed.take()?;
                let keep = data_dir().join(format!("before-restore-{}.json", now_secs()));
                match self.replace_with_backup(backup, &keep) {
                    Err(e) => self.st.warn(tf!("Couldn't save the current notes first ({e}), so nothing was replaced.", e = e)),
                    Ok(()) => self.st.say(tf!("Restored the backup. The notes from before are in {path}", path = keep.display())),
                }
                None
            }
            Some(_) => None,
            None => Some((path, parsed)),
        }
    }

    /// Settings › Save a backup: every notebook as one JSON file. Opened locked sections are sealed again
    /// first, so a backup never holds them in plain text. Attachments are not in it (they stay in `files/`).
    pub(crate) fn write_backup(&mut self, path: &std::path::Path) -> Result<(), String> {
        let notes = self.sealed().unwrap_or_else(|| self.store.clone());
        let bytes = serde_json::to_vec_pretty(&notes).map_err(|e| e.to_string())?;
        crate::storage::write_atomic(path, &bytes).map_err(|e| e.to_string())
    }

    /// "Replace everything with the backup": the current notes (sealed) go to `keep` first; if that
    /// fails nothing is replaced. Keys of opened sections are forgotten, so restored locks start closed.
    pub(crate) fn replace_with_backup(&mut self, backup: Store, keep: &std::path::Path) -> Result<(), String> {
        let now = self.sealed().unwrap_or_else(|| self.store.clone());
        let bytes = serde_json::to_vec(&now).map_err(|e| e.to_string())?;
        crate::storage::write_atomic(keep, &bytes).map_err(|e| e.to_string())?;
        self.store = backup;
        self.st.locks.keys.clear();
        self.st.undo.clear();
        self.st.redo.clear();
        crate::sync::dedupe(&mut self.store);
        crate::model::rekey_study(&mut self.store);
        if self.store.notebooks.is_empty() {
            self.store = sample();
        }
        self.clamp();
        self.st.full_save = true;
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        Ok(())
    }

    /// Add the notebooks of a backup file as extra notebooks; nothing that's there now is replaced.
    pub(crate) fn restore_backup(&mut self, path: &std::path::Path) {
        let parsed = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Store>(&b).map_err(|e| e.to_string()));
        let backup = match parsed {
            Ok(s) => s,
            Err(e) => {
                self.st.warn(tf!("That file isn't a Leaf Notes backup ({e}).", e = e));
                return;
            }
        };
        let names: Vec<String> = self.store.notebooks.iter().map(|n| n.name.clone()).collect();
        let mut added = 0;
        for mut n in backup.notebooks {
            if names.contains(&n.name) {
                n.name = tf!("{name} (restored)", name = n.name);
            }
            self.store.notebooks.push(n);
            added += 1;
        }
        crate::sync::dedupe(&mut self.store);
        self.store.trash.extend(backup.trash);
        for (k, v) in backup.study {
            self.store.study.entry(k).or_insert(v);
        }
        crate::model::rekey_study(&mut self.store);
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        self.st.say(tf!("Restored {n} notebook(s) from the backup.", n = added));
    }

    /// Markdown files become pages in this section; a folder becomes a new section of its .md files.
    pub(crate) fn import_markdown(&mut self, paths: Vec<std::path::PathBuf>) {
        let width = self.st.p.note_width;
        let read = |p: &std::path::Path| -> Option<Page> {
            if std::fs::metadata(p).ok()?.len() > 5_000_000 {
                return None;
            }
            let md = std::fs::read_to_string(p).ok()?;
            let title = p.file_stem()?.to_string_lossy().to_string();
            Some(page_from_markdown(&title, &md, width))
        };
        let is_md = |p: &std::path::Path| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown") || e.eq_ignore_ascii_case("txt"))
        };
        let (mut pages, mut sections) = (0, 0);
        let mut target_at: Option<(usize, usize, usize)> = None;
        for path in paths {
            if path.is_dir() {
                let mut files: Vec<_> = std::fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_md(p)).collect();
                files.sort();
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let new: Vec<Page> = files.iter().filter_map(|f| read(f)).collect();
                if new.is_empty() {
                    continue;
                }
                pages += new.len();
                sections += 1;
                let color = PALETTE[(self.store.notebooks[self.nb].sections.len()) % PALETTE.len()];
                let sec_idx = self.store.notebooks[self.nb].sections.len();
                self.store.notebooks[self.nb].sections.push(Section { id: new_id(), name, color, pages: new, lock: None, locked_files: vec![] });
                if target_at.is_none() {
                    target_at = Some((self.nb, sec_idx, 0));
                }
            } else if let Some(p) = read(&path).filter(|_| !self.section().sealed()) {
                let pg_idx = self.section().pages.len();
                self.section().pages.push(p);
                target_at = Some((self.nb, self.sec, pg_idx));
                pages += 1;
            }
        }
        if let Some((a, b, c)) = target_at {
            self.go_to(a, b, c);
        }
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        self.st.say(if pages == 0 {
            tr("No Markdown files found there.").to_string()
        } else {
            tf!("Imported {pages} page(s) ({sections} new section(s)).", pages = pages, sections = sections)
        });
    }

    /// For the page on screen: (this device's page, the other device's copy) if it has a sync conflict.
    pub(crate) fn conflict_pair(&self) -> Option<(u64, u64)> {
        let all = || self.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages);
        let page = &self.store.notebooks.get(self.nb)?.sections.get(self.sec)?.pages.get(self.pg)?;
        if let Some(orig) = page.other_of.filter(|o| all().any(|p| p.id == *o)) {
            return Some((orig, page.id));
        }
        all().find(|p| p.other_of == Some(page.id)).map(|c| (page.id, c.id))
    }

    /// A note above the page; true when "Compare" was pressed.
    pub(crate) fn conflict_banner(ui: &mut egui::Ui) -> bool {
        let mut go = false;
        let dark = ui.visuals().dark_mode;
        let bg = if dark { Color32::from_rgb(72, 52, 18) } else { Color32::from_rgb(254, 243, 199) };
        let fg = if dark { Color32::from_rgb(254, 226, 150) } else { Color32::from_rgb(120, 70, 0) };
        egui::Frame::new().fill(bg).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(ti(icons::WARNING, "This page was changed on two devices at the same time, so both versions were kept.")).color(fg));
                go = ui.button(tr("Compare side by side")).clicked();
            });
        });
        ui.add_space(6.0);
        go
    }

    pub(crate) fn compare_window(&mut self, ctx: &egui::Context, orig: u64, copy: u64) -> bool {
        let get = |id: u64| self.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).find(|p| p.id == id).cloned();
        let (Some(a), Some(b)) = (get(orig), get(copy)) else {
            return false;
        };
        let (mut close, mut choice) = (false, None);
        let narrow = ctx.content_rect().width() < 620.0;
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let modal = crate::chrome::sheet::modal(
            ctx,
            fit,
            egui::Id::unique("compare"),
            crate::chrome::sheet::Spec::new(900.0).margin(if narrow { 14 } else { 20 }).no_scroll(),
            |ui, max_modal_h| {
                let max_h = (max_modal_h - 140.0).clamp(90.0, 380.0);
                ScrollArea::vertical().id_salt("compare-outer").max_height(max_modal_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Two versions of this page")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    let mut render_col = |ui: &mut egui::Ui, k: usize, p: &Page, label: &str, h: f32| {
                        ui.label(RichText::new(label).size(12.0).weak());
                        ui.label(RichText::new(&p.title).size(16.0).strong());
                        ui.label(
                            RichText::new(tf!(
                                "{words} words · {strokes} ink strokes",
                                words = p.plain_text().split_whitespace().count(),
                                strokes = p.strokes.len()
                            ))
                            .size(11.5)
                            .weak(),
                        );
                        ScrollArea::vertical().id_salt(("compare", k)).max_height(h).show(ui, |ui| {
                            ui.label(p.plain_text());
                        });
                        if ui.button(tr("Keep only this version")).clicked() {
                            choice = Some(k);
                        }
                    };
                    if narrow {
                        render_col(ui, 0, &a, tr("This device"), (max_h * 0.45).max(80.0));
                        ui.separator();
                        render_col(ui, 1, &b, tr("The other device"), (max_h * 0.45).max(80.0));
                    } else {
                        ui.columns(2, |cols| {
                            render_col(&mut cols[0], 0, &a, tr("This device"), max_h);
                            render_col(&mut cols[1], 1, &b, tr("The other device"), max_h);
                        });
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Keep both as separate pages")).clicked() {
                            choice = Some(2);
                        }
                        ui.label(RichText::new(tr("The version you don't keep goes to Recently deleted.")).size(11.5).weak());
                    });
                });
            },
        );
        match choice {
            Some(0) => {
                self.delete(copy);
                false
            }
            Some(1) => {
                if let Some(cur) = self.find_page(orig).cloned() {
                    self.st.snap(&cur);
                    // Preserve remote version's title (stripping conflict suffix) and outline level.
                    let clean_title =
                        b.title.trim_end_matches(" (other device)").trim_end_matches(" (anderes Gerät)").trim_end_matches(" (autre appareil)").to_string();
                    if let Some(p) = self.find_page(orig) {
                        *p = Page { id: orig, title: clean_title, level: b.level, other_of: None, ..b.clone() };
                    }
                }
                self.delete(copy);
                if let Some((x, y, z)) = self.locate(orig) {
                    self.go_to(x, y, z);
                }
                false
            }
            Some(_) => {
                if let Some(p) = self.find_page(copy) {
                    p.other_of = None;
                }
                self.st.dirty = true;
                self.st.cache.derived_dirty = true;
                false
            }
            None => !(close || modal.should_close()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The real app, without a window and without touching saved notes.
    pub(crate) fn app() -> NotesApp {
        let ctx = egui::Context::default();
        NotesApp::new(&eframe::CreationContext::_new_kittest(ctx), Some(std::env::temp_dir().join("ln-test.png")))
    }

    #[test]
    fn restores_backups_and_imports_markdown() {
        let dir = std::env::temp_dir().join(format!("ln-safety-{}", new_id()));
        std::fs::create_dir_all(dir.join("lectures")).unwrap();
        let mut app = app();
        let before = app.store.notebooks.len();
        std::fs::write(dir.join("backup.json"), serde_json::to_vec(&app.store).unwrap()).unwrap();
        app.restore_backup(&dir.join("backup.json"));
        assert_eq!(app.store.notebooks.len(), before * 2);
        let ids: Vec<u64> = app.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| p.id).collect();
        assert_eq!(ids.len(), ids.iter().collect::<std::collections::HashSet<_>>().len(), "no duplicate page ids");
        assert!(app.store.notebooks[before].name.contains("restored"));
        std::fs::write(dir.join("junk.json"), b"[1,2]").unwrap();
        app.restore_backup(&dir.join("junk.json"));
        assert_eq!(app.store.notebooks.len(), before * 2);
        std::fs::write(dir.join("lectures/01 Intro.md"), "# Intro\n\nSome **notes**.\n\n- [ ] read").unwrap();
        std::fs::write(dir.join("lectures/02 Next.md"), "More").unwrap();
        std::fs::write(dir.join("single.md"), "Hello").unwrap();
        let sections = app.store.notebooks[app.nb].sections.len();
        app.import_markdown(vec![dir.join("lectures"), dir.join("single.md")]);
        let nb = &app.store.notebooks[app.nb];
        assert_eq!(nb.sections.len(), sections + 1);
        let new = nb.sections.last().unwrap();
        assert_eq!((new.name.as_str(), new.pages.len(), new.pages[0].title.as_str()), ("lectures", 2, "01 Intro"));
        assert!(new.pages[0].plain_text().contains("read"));
        assert!(nb.sections[app.sec].pages.iter().any(|p| p.title == "single"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
