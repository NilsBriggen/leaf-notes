//! Settings › Your data › Encrypted backup: the whole notes folder as one `.leafbak` file under a
//! password of its own (format and crypto in `leafnotes_core::leafbak`), and restoring one.
//!
//! Saving flushes the notes to disk first (opened locked sections sealed, their new attachments
//! encrypted), then the background job reads the folder and writes only ciphertext. Restoring checks
//! the whole file before anything is written, unpacks it next to the notes (`restored/<time>`, in the
//! same on-disk form as the notes folder, so locked sections stay encrypted), moves the attachments
//! and page history over, replaces the notes the way "Replace everything with the backup" does (the
//! notes from before are kept in `before-restore-<time>.json`), and removes what is left of the
//! unpacked copy.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable))]
use crate::chrome::danger_color;
use crate::chrome::sheet::Reveal;
use crate::*;
use eframe::egui::RichText;
use leafnotes_core::leafbak;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

/// Shortest password a backup accepts (it guards everything, and may sit on a cloud drive for years).
pub(crate) const MIN_PW: usize = 10;

pub(crate) enum BakMode {
    /// Save a backup to this file.
    Export(PathBuf),
    /// Restore this backup file (`temp`: a copy that arrived from the Android file picker, removed when done).
    Restore { src: PathBuf, temp: bool },
}

pub(crate) enum BakDone {
    Exported(PathBuf, leafbak::Summary),
    Restored(Box<Store>, PathBuf),
}

/// The password dialog of an encrypted backup, and its job while it runs.
pub(crate) struct BackupPrompt {
    pub mode: BakMode,
    pub pw: String,
    pub again: String,
    pub error: String,
    pub rx: Option<Receiver<Result<BakDone, String>>>,
}

impl BackupPrompt {
    pub(crate) fn new(mode: BakMode) -> Self {
        Self { mode, pw: String::new(), again: String::new(), error: String::new(), rx: None }
    }

    /// The job is running (the dialog can't be closed, and its password is already gone from it).
    pub(crate) fn busy(&self) -> bool {
        self.rx.is_some()
    }
}

impl Drop for BackupPrompt {
    fn drop(&mut self) {
        self.pw.zeroize();
        self.again.zeroize();
        if let BakMode::Restore { src, temp: true } = &self.mode {
            let _ = std::fs::remove_file(src);
        }
    }
}

fn pw_id() -> egui::Id {
    egui::Id::unique("leafbak-pw")
}

fn again_id() -> egui::Id {
    egui::Id::unique("leafbak-again")
}

/// A file name for today's backup (UTC date: `leaf-notes-2026-12-15.leafbak`).
pub(crate) fn default_name() -> String {
    // days since 1970 to a civil date (Howard Hinnant's algorithm)
    let z = (now_secs() / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("leaf-notes-{y:04}-{m:02}-{d:02}.{}", leafbak::EXTENSION)
}

/// A backup error in the person's language (the fixed messages; ones naming a file stay as they are).
fn said(e: leafbak::BackupError) -> String {
    tr(&e.to_string()).to_string()
}

/// Restore `src` into the notes folder `home`: unpacked to `home/restored/<id>` (nothing is written
/// unless the whole file checks out), attachments and page history moved into `home` (never over a
/// file that is already there), the unpacked copy removed. Returns the notes to replace the current
/// ones with.
pub(crate) fn restore_into(src: &Path, password: &str, home: &Path) -> Result<Store, String> {
    let staging = home.join("restored").join(new_id().to_string());
    let res = (|| -> Result<Store, String> {
        leafbak::restore(src, password, &staging).map_err(said)?;
        let store = match crate::storage::load(&staging).map_err(|e| e.to_string())? {
            crate::storage::Loaded::Store(s, _) => s,
            crate::storage::Loaded::Fresh => return Err(tr("This backup holds no notes.").to_string()),
        };
        for sub in ["files", "history"] {
            let Ok(rd) = std::fs::read_dir(staging.join(sub)) else { continue };
            std::fs::create_dir_all(home.join(sub)).map_err(|e| e.to_string())?;
            for e in rd.flatten() {
                let to = home.join(sub).join(e.file_name());
                if e.path().is_file() && !to.exists() {
                    std::fs::rename(e.path(), &to).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(store)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir(home.join("restored"));
    res
}

impl NotesApp {
    /// Start the backup job: the notes are flushed to disk first, so the file holds what's on screen.
    fn start_leafbak_export(&mut self, dst: PathBuf, pw: Zeroizing<String>) -> Receiver<Result<BakDone, String>> {
        let (tx, rx) = channel();
        if self.st.persist {
            self.st.full_save = true;
            self.save_now();
            if let Some(w) = &self.st.save_worker {
                w.flush();
            }
        }
        let home = data_dir();
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let r = leafbak::export(&home, &dst, &pw, &leafbak::BACKUP_KDF).map(|s| BakDone::Exported(dst, s)).map_err(said);
            let _ = tx.send(r);
        });
        rx
    }

    fn start_leafbak_restore(&mut self, src: PathBuf, pw: Zeroizing<String>) -> Receiver<Result<BakDone, String>> {
        let (tx, rx) = channel();
        let home = data_dir();
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let keep = home.join(format!("before-restore-{}.json", now_secs()));
            let _ = tx.send(restore_into(&src, &pw, &home).map(|s| BakDone::Restored(Box::new(s), keep)));
        });
        rx
    }

    fn leafbak_done(&mut self, done: BakDone) {
        match done {
            BakDone::Exported(path, s) => {
                crate::shared(&path);
                self.st.say(tf!("Encrypted backup of {n} files saved to {path}", n = s.files, path = crate::where_saved(&path)));
            }
            BakDone::Restored(store, keep) => match self.replace_with_backup(*store, &keep) {
                Err(e) => self.st.warn(tf!("Couldn't save the current notes first ({e}), so nothing was replaced.", e = e)),
                Ok(()) => self.st.say(tf!("Restored the backup. The notes from before are in {path}", path = keep.display())),
            },
        }
    }

    pub(crate) fn leafbak_window(&mut self, ctx: &egui::Context, mut bp: BackupPrompt) -> Option<BackupPrompt> {
        if let Some(rx) = &bp.rx {
            match rx.try_recv() {
                Ok(Ok(done)) => {
                    self.leafbak_done(done);
                    return None;
                }
                Ok(Err(e)) => {
                    bp.error = e;
                    bp.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(_) => {
                    bp.error = tr("That stopped unexpectedly — please try again.").to_string();
                    bp.rx = None;
                }
            }
        }
        let busy = bp.busy();
        let export = matches!(bp.mode, BakMode::Export(_));
        let (mut go, mut cancel) = (false, false);
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let modal = crate::chrome::sheet::modal(ctx, fit, egui::Id::unique("leafbak"), crate::chrome::sheet::Spec::new(440.0).no_scroll(), |ui, max_h| {
            egui::ScrollArea::vertical().id_salt("leafbak-outer").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                let title = if export { "Encrypted backup" } else { "Restore an encrypted backup" };
                ui.label(RichText::new(tr(title)).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                ui.add_space(6.0);
                if export {
                    ui.label(tr("Every notebook, page, page history, picture, PDF and recording in one file, encrypted with this password. Settings and sign-ins are not in it."));
                    ui.label(RichText::new(tr("If you forget this password, the backup can't be opened. Nobody can reset it.")).color(danger_color(ui)));
                } else {
                    ui.label(tr("The backup is checked completely before anything changes. Then it replaces your notes; the notes from before are kept in a file next to them."));
                }
                ui.add_space(8.0);
                ui.add_enabled_ui(!busy, |ui| {
                    let r1 = ui
                        .add(egui::TextEdit::singleline(&mut bp.pw).id(pw_id()).password(true).hint_text(tr("Backup password")).desired_width(f32::INFINITY))
                        .reveal();
                    crate::fields::scrub_undo(ctx, pw_id());
                    let mut focus = r1.has_focus() || r1.lost_focus();
                    if export {
                        let r2 = ui
                            .add(egui::TextEdit::singleline(&mut bp.again).id(again_id()).password(true).hint_text(tr("The same password again")).desired_width(f32::INFINITY))
                            .reveal();
                        crate::fields::scrub_undo(ctx, again_id());
                        focus |= r2.has_focus() || r2.lost_focus();
                    }
                    if ui.memory(|m| m.focused().is_none()) {
                        r1.request_focus();
                    }
                    if focus && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = true;
                    }
                });
                if !bp.error.is_empty() {
                    ui.label(RichText::new(&bp.error).color(danger_color(ui)));
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if busy {
                        ui.spinner();
                        ui.label(tr(if export { "Encrypting…" } else { "Checking and restoring…" }));
                    } else {
                        let label = if export { ti(icons::LOCK, "Save backup") } else { tr("Restore").to_string() };
                        if ui.add(crate::touch::button(RichText::new(label).color(Color32::WHITE)).fill(accent_base())).clicked() {
                            go = true;
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            cancel = true;
                        }
                    }
                });
            });
        });
        if !busy && (cancel || modal.should_close()) {
            crate::fields::forget_edit(ctx, pw_id());
            crate::fields::forget_edit(ctx, again_id());
            return None;
        }
        if !busy && go {
            bp.error = if export && bp.pw.chars().count() < MIN_PW {
                tf!("Use at least {n} characters.", n = MIN_PW)
            } else if export && bp.pw != bp.again {
                tr("The two passwords don't match.").into()
            } else if bp.pw.is_empty() {
                tr("Enter the backup's password.").into()
            } else {
                String::new()
            };
            if bp.error.is_empty() {
                let pw = Zeroizing::new(std::mem::take(&mut bp.pw));
                bp.again.zeroize();
                crate::fields::forget_edit(ctx, pw_id());
                crate::fields::forget_edit(ctx, again_id());
                bp.rx = Some(match &bp.mode {
                    BakMode::Export(dst) => self.start_leafbak_export(dst.clone(), pw),
                    BakMode::Restore { src, .. } => self.start_leafbak_restore(src.clone(), pw),
                });
            }
        }
        Some(bp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_prompt_wipes_its_passwords_and_its_picked_copy() {
        let dir = std::env::temp_dir().join(format!("ln-bakprompt-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picked = dir.join("picked.leafbak");
        std::fs::write(&picked, b"x").unwrap();
        let mut bp = BackupPrompt::new(BakMode::Restore { src: picked.clone(), temp: true });
        bp.pw.push_str("hunter2hunter2");
        assert!(!bp.busy());
        drop(bp);
        assert!(!picked.exists(), "the copy from the file picker goes with the dialog");
        let kept = dir.join("mine.leafbak");
        std::fs::write(&kept, b"x").unwrap();
        drop(BackupPrompt::new(BakMode::Restore { src: kept.clone(), temp: false }));
        assert!(kept.exists(), "a file the person picked on the desktop is theirs");
        assert!(default_name().ends_with(".leafbak"));
        let n = default_name();
        assert!(n.len() == "leaf-notes-2026-12-15.leafbak".len() && n.starts_with("leaf-notes-20"), "{n}");
    }
}
