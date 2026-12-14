//! Putting things into a page: blocks, markdown, pictures, files, printouts, PDFs.
use crate::*;

/// Copy a picture into the app, upright and at most 2400 px on its long side.
fn store_picture(src: &std::path::Path, dest: &std::path::Path) -> std::io::Result<u64> {
    use image::ImageDecoder;
    let fixed = (|| -> Option<image::DynamicImage> {
        let mut dec = image::ImageReader::open(src)
            .ok()?
            .with_guessed_format()
            .ok()?
            .into_decoder()
            .ok()?;
        let turn = dec
            .orientation()
            .unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut img = image::DynamicImage::from_decoder(dec).ok()?;
        let big = img.width().max(img.height()) > 2400;
        if !big && turn == image::metadata::Orientation::NoTransforms {
            return None;
        }
        img.apply_orientation(turn);
        if big {
            img = img.resize(2400, 2400, image::imageops::FilterType::Triangle);
        }
        Some(img)
    })();
    match fixed {
        Some(img)
            if matches!(
                dest.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase())
                    .as_deref(),
                Some("jpg" | "jpeg")
            ) =>
        {
            image::DynamicImage::ImageRgb8(img.to_rgb8())
                .save(dest)
                .map_err(std::io::Error::other)?
        }
        Some(img) => img.save(dest).map_err(std::io::Error::other)?,
        None => {
            std::fs::copy(src, dest)?;
        }
    }
    std::fs::metadata(dest).map(|m| m.len())
}

impl NotesApp {
    // ---------- inserting ----------
    pub(crate) fn next_free_y(&mut self) -> f32 {
        let heights = std::mem::take(&mut self.st.canvas.heights);
        let y = self
            .page()
            .blocks
            .iter()
            .map(|b| b.pos[1] + heights.get(&b.id).copied().unwrap_or(40.0) + 18.0)
            .fold(8.0, f32::max);
        self.st.canvas.heights = heights;
        y
    }

    pub(crate) fn insert(&mut self, kind: Kind) {
        if self.page().kind == PageKind::Locked {
            return;
        }
        let y = self.next_free_y();
        let w = match kind {
            Kind::Table { .. } | Kind::Checklist { .. } | Kind::Link { .. } | Kind::File { .. } => {
                380.0
            }
            _ => self.st.p.note_width,
        };
        let pid = self.page().id;
        let w = self
            .st
            .canvas
            .views
            .get(&pid)
            .map_or(w, |v| w.min(v.right() - 24.0 - 12.0).max(160.0));
        let b = block(24.0, y, w, kind);
        let id = b.id;
        let page = self.page();
        let snap = page.clone();
        page.blocks.push(b);
        self.st.snap(&snap);
        self.st.nav.focus_id = Some(egui::Id::unique(("ed", id)));
        self.st.canvas.editing = Some(id);
        self.st.canvas.tool = Tool::Type;
        if let Some(v) = self.st.canvas.views.get_mut(&pid) {
            if y < v.top() || y + 60.0 > v.bottom() || v.left() > 24.0 {
                *v = v.translate(Vec2::new(-v.left(), (y - 80.0).max(-40.0) - v.top()));
            }
        }
    }

    pub(crate) fn insert_markdown(&mut self, md: &str) {
        let snap = self.page().clone();
        self.st.snap(&snap);
        let near = std::mem::take(&mut self.st.jobs.insert_near)
            .then_some(self.st.canvas.last_text)
            .flatten()
            .and_then(|id| {
                let h = self.st.canvas.heights.get(&id).copied().unwrap_or(40.0);
                self.page()
                    .blocks
                    .iter()
                    .find(|b| b.id == id)
                    .map(|b| b.pos[1] + h + 16.0)
            });
        let mut y_at = near;
        for k in blocks_from_markdown(md) {
            let y = match y_at {
                Some(y) => y,
                None => self.next_free_y(),
            };
            let lines = k.summary().len() as f32 / 60.0 + md.lines().count().min(12) as f32;
            let w = if matches!(k, Kind::Checklist { .. } | Kind::Table { .. }) {
                380.0
            } else {
                self.st.p.note_width
            };
            let b = block(24.0, y, w, k);
            self.st.canvas.heights.insert(b.id, 24.0 * lines.max(1.0));
            if let Some(y) = &mut y_at {
                *y += 24.0 * lines.max(1.0) + 16.0;
            }
            self.page().blocks.push(b);
        }
        self.st.canvas.tool = Tool::Type;
        self.st.say("Inserted into the page.");
    }

    pub(crate) fn insert_file(&mut self, path: &std::path::Path, how: Ins) {
        self.insert_file_named(path, None, how);
    }

    pub(crate) fn insert_file_named(
        &mut self,
        path: &std::path::Path,
        display_name: Option<&str>,
        how: Ins,
    ) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let ext = if (1..=8).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
        {
            ext
        } else {
            "bin".into()
        };
        if how == Ins::Printout && matches!(ext.as_str(), "md" | "markdown" | "txt") {
            match std::fs::read_to_string(path) {
                Ok(t) => {
                    self.insert_markdown(&t);
                    self.st.say("Printed the text onto the page.");
                }
                Err(e) => self.st.say(tf!(
                    "⚠ Could not read {path}: {e}",
                    path = path.display(),
                    e = e
                )),
            }
            return;
        }
        let is_image = how == Ins::Picture || matches!(ext.as_str(), "png" | "jpg" | "jpeg");
        let stored = format!("{}.{ext}", new_id());
        let dir = data_dir().join("files");
        let part = dir.join(format!(".{stored}"));
        let copied = std::fs::create_dir_all(&dir)
            .and_then(|_| {
                if is_image {
                    store_picture(path, &part)
                } else {
                    std::fs::copy(path, &part)
                }
            })
            .and_then(|n| {
                storage::set_private_perms(&part);
                std::fs::rename(&part, dir.join(&stored)).map(|_| n)
            });
        if copied.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        match copied {
            Err(e) => self.st.say(tf!(
                "⚠ Could not add {path}: {e}",
                path = path.display(),
                e = e
            )),
            Ok(size) => {
                let name = display_name
                    .filter(|s| !s.trim().is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| {
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    });
                self.insert(if is_image {
                    Kind::Image {
                        file: stored.clone(),
                    }
                } else {
                    Kind::File {
                        file: stored.clone(),
                        name,
                        size,
                    }
                });
                self.st.canvas.editing = None;
                if how == Ins::Printout && ext == "pdf" {
                    self.start_printout(dir.join(&stored));
                }
            }
        }
    }

    pub(crate) fn start_printout(&mut self, pdf: PathBuf) {
        const MAX_PAGES: usize = 60;
        let pid = self.page().id;
        let (tx, rx) = channel();
        bg(jobs::Lane::Compute, jobs::Priority::Normal, move |_| {
            let r = print_pdf(&pdf, MAX_PAGES);
            let _ = tx.send(r);
        });
        self.st.jobs.bg_jobs.push(BgJob {
            kind: BgJobKind::Printout { page: pid },
            rx,
        });
        self.st.say("Printing the PDF onto the page…");
    }

    pub(crate) fn pick_file(&mut self, how: Ins) {
        #[cfg(not(target_os = "android"))]
        {
            let mut d = rfd::FileDialog::new();
            match how {
                Ins::Picture => d = d.add_filter(tr("Pictures"), &["png", "jpg", "jpeg"]),
                Ins::Printout => {
                    d = d.add_filter(
                        tr("Printable files"),
                        &["pdf", "png", "jpg", "jpeg", "md", "txt"],
                    )
                }
                Ins::Attach => {}
            }
            if let Some(p) = d.pick_file() {
                self.insert_file(&p, how);
            }
        }
        #[cfg(target_os = "android")]
        {
            let (kind, mime) = match how {
                Ins::Picture => (1, "image/*"),
                Ins::Printout => (
                    2,
                    "application/pdf,image/*,text/*,text/markdown,application/octet-stream",
                ),
                Ins::Attach => (3, "*/*"),
            };
            if let Err(e) = droid::pick(kind, mime, false) {
                self.st.say(tf!("⚠ {e}", e = e));
            }
            self.st.picking_since = now_f();
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn take_incoming(&mut self) {
        if !droid::has_incoming() {
            return;
        }
        for (kind, name, path) in droid::incoming() {
            self.st.picking_since = -1e9;
            // What other apps shared (a file; text with the page title) is not put anywhere yet: the person
            // picks the page first. The temporary copies belong to the dialog from here on.
            if !(1..=5).contains(&kind) {
                self.offer_share(share::from_incoming(
                    if matches!(kind, 9 | 10) { kind } else { 0 },
                    &name,
                    &path,
                ));
                continue;
            }
            match kind {
                1 => self.insert_file_named(&path, Some(&name), Ins::Picture),
                2 => self.insert_file_named(&path, Some(&name), Ins::Printout),
                3 => self.insert_file_named(&path, Some(&name), Ins::Attach),
                4 => self.restore_backup(&path),
                _ => self.import_markdown(vec![path.clone()]),
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    pub(crate) fn import_pdfs(&mut self, files: Vec<PathBuf>) {
        let mut n = 0;
        for f in files {
            if !self.new_page(None) {
                return;
            }
            self.page().title = f
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            self.insert_file(&f, Ins::Printout);
            n += 1;
        }
        self.st.nav.focus_id = None;
        self.st.say(tf!(
            "Imported {n} PDF(s), one page each. Their pages appear in a moment.",
            n = n
        ));
    }
}

#[cfg(test)]
mod picture_tests {
    #[test]
    fn big_pictures_are_stored_smaller() {
        let dir = std::env::temp_dir().join(format!("ln-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (big, small) = (dir.join("big.png"), dir.join("small.png"));
        image::RgbaImage::new(3000, 100).save(&big).unwrap();
        image::RgbaImage::new(300, 100).save(&small).unwrap();
        super::store_picture(&big, &dir.join("a.png")).unwrap();
        super::store_picture(&small, &dir.join("b.png")).unwrap();
        assert_eq!(
            image::image_dimensions(dir.join("a.png")).unwrap(),
            (2400, 80)
        );
        assert_eq!(
            std::fs::read(dir.join("b.png")).unwrap(),
            std::fs::read(&small).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
