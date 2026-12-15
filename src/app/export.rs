//! Taking things out of the app: page and PDF export.
use crate::*;

impl NotesApp {
    /// Save the sync diagnostics report (redacted: see diag.rs) where the person chooses.
    pub(crate) fn export_sync_report(&mut self) {
        let Some(path) = self.ask_save_path("leafnotes-sync-report.txt", "txt") else { return };
        let text = diag::report(&data_dir(), &self.st.sync_st.settings);
        match storage::write_atomic(&path, text.as_bytes()) {
            Ok(()) => {
                shared(&path);
                self.st.say(tf!("Sync report saved to {path}", path = where_saved(&path)));
            }
            Err(e) => self.st.say(tf!("⚠ Couldn't save the sync report: {e}", e = e)),
        }
    }

    pub(crate) fn export_page(&mut self) {
        let page = self.page().clone();
        let name = format!(
            "{}.md",
            if page.title.trim().is_empty() { "Untitled page" } else { page.title.as_str() }.replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "-")
        );
        #[cfg(not(target_os = "android"))]
        if let Some(p) = rfd::FileDialog::new().set_file_name(&name).add_filter("Markdown", &["md"]).save_file() {
            let files = data_dir().join("files");
            let (tx, rx) = channel();
            bg(jobs::Lane::Compute, jobs::Priority::Normal, move |_| {
                let r = export::markdown_with_files(&page, &files, &p)
                    .map(|_| tf!("Exported to {p}", p = p.display()))
                    .map_err(|e| tf!("Export failed: {e}", e = e));
                let _ = tx.send(r);
            });
            self.st.jobs.bg_jobs.push(BgJob { kind: BgJobKind::Note, rx });
            self.st.say("Exporting…");
        }
        #[cfg(target_os = "android")]
        {
            let md = page.plain_text();
            let dir = data_dir().join("exports");
            let r = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(&name), md));
            match r {
                Ok(_) => droid::share(&dir.join(&name)),
                Err(e) => self.st.say(tf!("⚠ Export failed: {e}", e = e)),
            }
        }
    }

    pub(crate) fn ask_save_path(&mut self, name: &str, ext: &str) -> Option<PathBuf> {
        #[cfg(not(target_os = "android"))]
        {
            rfd::FileDialog::new().set_file_name(name).add_filter(ext.to_uppercase(), &[ext]).save_file()
        }
        #[cfg(target_os = "android")]
        {
            let dir = data_dir().join("exports");
            let _ = std::fs::create_dir_all(&dir);
            let _ = ext;
            Some(dir.join(name))
        }
    }

    pub(crate) fn export_pdf(&mut self, whole: bool) {
        let heights = self.st.canvas.heights.clone();
        let hf = move |id: u64| heights.get(&id).copied();
        let page = self.page().clone();
        let title = if page.title.trim().is_empty() { "Untitled page".to_string() } else { page.title.clone() };
        let file = format!("{}.pdf", title.replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "-"));
        let printout = export::printout_source(&page, &hf).is_some();
        if page.blocks.is_empty() && page.strokes.is_empty() {
            self.st.say("This page is empty — nothing to export.");
            return;
        }
        let Some(out) = self.ask_save_path(&file, "pdf") else { return };
        let files = data_dir().join("files");
        let note_size = self.st.p.note_size;
        let (tx, rx) = channel();
        bg(jobs::Lane::Compute, jobs::Priority::Normal, move |_| {
            let lost = export::unprintable(&page);
            let note = if lost > 0 {
                tf!(" ⚠ {k} character(s) (Greek, maths symbols…) can't be written as PDF text and show as ?. “Export as picture (PDF)” keeps them.", k = lost)
            } else {
                String::new()
            };
            let r = if !whole && printout {
                export::export_printout(&page, &files, &hf, note_size, &out).map(|n| {
                    shared(&out);
                    tf!("Exported the printout with your notes on {n} page(s) to {out}", n = n, out = where_saved(&out)) + &note
                })
            } else {
                // vector: ink as paths, typed notes as text, imported PDF pages with their own text layer
                vector_pdf::export_vector(&page, &files, &hf, note_size, &out).map(|n| {
                    shared(&out);
                    tf!("Exported the page as a vector PDF ({n} page(s)) to {out}", n = n, out = where_saved(&out)) + &note
                })
            };
            let _ = tx.send(r.map_err(|e| tf!("Export failed: {e}", e = e)));
        });
        self.st.jobs.bg_jobs.push(BgJob { kind: BgJobKind::Note, rx });
        self.st.say("Exporting the page as PDF…");
    }

    /// The page as a picture on A4 pages (a screen capture of the canvas): for notes the vector
    /// export can't write as PDF text (Greek, rendered maths).
    pub(crate) fn export_pdf_picture(&mut self) {
        let heights = self.st.canvas.heights.clone();
        let hf = move |id: u64| heights.get(&id).copied();
        let page = self.page().clone();
        let title = if page.title.trim().is_empty() { "Untitled page".to_string() } else { page.title.clone() };
        let file = format!("{}.pdf", title.replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "-"));
        let mut r: Option<egui::Rect> = None;
        for b in &page.blocks {
            let br = egui::Rect::from_min_size(Pos2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, hf(b.id).unwrap_or(40.0) + 12.0));
            r = Some(r.map_or(br, |r| r.union(br)));
        }
        for s in &page.strokes {
            for p in &s.points {
                let pr = egui::Rect::from_center_size(Pos2::new(p[0], p[1]), Vec2::splat(s.width + 4.0));
                r = Some(r.map_or(pr, |r| r.union(pr)));
            }
        }
        let Some(content) = r else {
            self.st.say("This page is empty — nothing to export.");
            return;
        };
        let Some(path) = self.ask_save_path(&file, "pdf") else {
            return;
        };
        let keep = (self.st.p.show_nav, self.st.p.show_ai, self.st.p.ribbon_open);
        (self.st.p.show_nav, self.st.p.show_ai, self.st.p.ribbon_open) = (false, false, false);
        self.st.canvas.editing = None;
        self.st.canvas.selected.clear();
        self.st.canvas.capture = Some(canvas::Capture {
            page: page.id,
            content: content.expand(16.0),
            k: 0,
            tiles: vec![],
            wait: 0,
            rx: None,
            path,
            title,
            keep,
            view: self.st.canvas.views.get(&page.id).copied(),
            scale: self.st.canvas.scales.get(&page.id).copied(),
        });
        self.st.say("Exporting the page as PDF…");
    }
}
