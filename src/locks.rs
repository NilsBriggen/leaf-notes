//! Password-locked sections (encryption in vault.rs). An opened section's key lives only in
//! memory for this session; everything written to disk, synced or backed up is the sealed form.
// A failed lock or unlock must show a message, never abort the app: no panicking calls outside tests.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable))]
use crate::chrome::danger_color;
use crate::chrome::sheet::Reveal;
use crate::*;
use eframe::egui::RichText;
use zeroize::{Zeroize, Zeroizing};

/// A section being locked: its id and the password typed twice.
#[derive(Clone, Default)]
pub(crate) struct LockPrompt {
    pub section: u64,
    pub pw: String,
    pub again: String,
    pub error: String,
}

impl LockPrompt {
    pub(crate) fn for_section(section: u64) -> Self {
        Self { section, pw: String::new(), again: String::new(), error: String::new() }
    }
}

impl Drop for LockPrompt {
    fn drop(&mut self) {
        self.pw.zeroize();
        self.again.zeroize();
    }
}

/// The ids of the two password boxes of the lock prompt, and of the unlock box on a locked section's page.
pub(crate) fn lock_pw_id(section: u64) -> egui::Id {
    egui::Id::unique(("lock-pw", section))
}

pub(crate) fn lock_again_id(section: u64) -> egui::Id {
    egui::Id::unique(("lock-again", section))
}

pub(crate) fn unlock_pw_id() -> egui::Id {
    egui::Id::unique("unlock-pw")
}

fn pages_hash(pages: &[Page]) -> u64 {
    serde_json::to_vec(pages).unwrap_or_default().iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
}

/// Older backups, sync bases, and safety copies may still hold a newly locked section in plain text:
/// replace every unsealed occurrence (including inside `TrashItem::Notebook`) with the sealed form
/// and drop its deleted pages from their bins. Unreadable files stay untouched.
pub(crate) fn lock_in_backups(dir: &std::path::Path, sec: &Section) {
    const FIXED: &[&str] = &["sync-base.json", "library.json.backup", "notebooks.json.before-split", "notes.prev.json"];
    let named = |p: &std::path::Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| FIXED.contains(&n) || (n.ends_with(".json") && (n.starts_with("before-restore-") || n.starts_with("before-sync-"))))
    };
    let files = std::fs::read_dir(dir.join("backups"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .chain(std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| named(p)));
    for f in files {
        let Ok(mut s) = std::fs::read(&f).map_err(|_| ()).and_then(|b| serde_json::from_slice::<Store>(&b).map_err(|_| ())) else {
            continue;
        };
        let mut changed = false;
        for x in s.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()) {
            if x.id == sec.id && !x.sealed() {
                *x = sec.clone();
                changed = true;
            }
        }
        for t in &mut s.trash {
            match &mut t.item {
                TrashItem::Section { section, .. } => {
                    if section.id == sec.id && !section.sealed() {
                        *section = sec.clone();
                        changed = true;
                    }
                }
                TrashItem::Notebook(nb) => {
                    for x in &mut nb.sections {
                        if x.id == sec.id && !x.sealed() {
                            *x = sec.clone();
                            changed = true;
                        }
                    }
                }
                TrashItem::Page { .. } => {}
            }
        }
        let n = s.trash.len();
        s.trash.retain(|t| !matches!(&t.item, TrashItem::Page { section, .. } if *section == sec.id));
        if changed || s.trash.len() != n {
            if let Ok(b) = serde_json::to_vec(&s) {
                let _ = crate::storage::write_atomic(&f, &b);
            }
        }
    }
}

impl NotesApp {
    fn section_mut(&mut self, id: u64) -> Option<&mut Section> {
        self.store.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).find(|s| s.id == id)
    }

    /// The attachments folder that locking and unlocking work on (none for an in-memory app).
    pub(crate) fn attach_dir(&self) -> Option<std::path::PathBuf> {
        self.st.locks.files_dir.clone().or_else(|| self.st.persist.then(|| data_dir().join("files")))
    }

    /// The recording being written right now (never touched until it's finished).
    fn busy_file(&self) -> Option<String> {
        self.st.audio.recorder.as_ref().and_then(|(r, ..)| r.path.file_name().and_then(|n| n.to_str()).map(String::from))
    }

    /// Keep the attachment key ring in step with the locked sections open right now, so pictures,
    /// recordings and PDFs of exactly those sections can be read.
    pub(crate) fn sync_attachment_keys(&mut self) {
        let keys: Vec<vault::Key> = self.st.locks.keys.values().map(|(salt, k)| attach::file_key(k, salt)).collect();
        if keys.is_empty() && self.st.persist {
            // the copies made for other apps go once nothing is open any more
            attach::clear_opened();
        }
        attach::set_keys(self.st.locks.ring, keys);
    }

    /// Encrypt the attachments of opened locked sections that are still plain: ones added since the
    /// last save, and (the first time a section locked by an older version is opened) the ones it had.
    /// The pages, and undo, point at the encrypted copies; the plain ones go once that's saved.
    fn seal_open_attachments(&mut self) {
        if self.st.locks.keys.is_empty() {
            return;
        }
        let Some(dir) = self.attach_dir() else { return };
        let busy = self.busy_file();
        let mut renamed = HashMap::new();
        let keys = &self.st.locks.keys;
        for s in self.store.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()).filter(|s| s.lock.is_some()) {
            let Some((salt, key)) = keys.get(&s.id) else { continue };
            renamed.extend(attach::seal_page_files(&mut s.pages, &dir, &attach::file_key(key, salt), busy.as_deref()));
        }
        if !renamed.is_empty() {
            attach::rename_refs(self.st.undo.iter_mut().chain(self.st.redo.iter_mut()).map(|(_, p)| p), &renamed);
            self.st.cache.derived_dirty = true;
        }
    }

    /// The notes as they may leave memory: opened locked sections sealed again (re-encrypted only
    /// when their pages changed). None when nothing is locked, so the live notes can be used as is.
    /// Pictures, PDFs and recordings added to opened locked sections are encrypted first.
    pub(crate) fn sealed(&mut self) -> Option<Store> {
        if !self.store.notebooks.iter().flat_map(|n| &n.sections).any(|s| s.lock.is_some()) {
            return None;
        }
        self.seal_open_attachments();
        let mut out = self.store.clone();
        for s in out.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()) {
            let Some(lock) = &s.lock else { continue };
            if let Some((salt, key)) = self.st.locks.keys.get(&s.id) {
                s.locked_files = collect_page_files(&s.pages);
                let h = pages_hash(&s.pages);
                let sealed = match self.st.locks.seal_cache.get(&s.id) {
                    Some((ch, l)) if *ch == h && l.salt == *salt && l.v == vault::V_ARGON2 => l.clone(),
                    _ => match vault::seal(key, s.id, salt, &s.pages) {
                        Ok(l) => {
                            self.st.locks.seal_cache.insert(s.id, (h, l.clone()));
                            l
                        }
                        Err(_) => {
                            self.st.warn("A locked section couldn't be encrypted, so its latest changes aren't saved yet.");
                            self.st.dirty = true;
                            lock.clone()
                        }
                    },
                };
                s.lock = Some(sealed);
            }
            s.pages = vec![s.placeholder()];
        }
        Some(out)
    }

    /// After sync: open again the locked sections that are open in this session.
    pub(crate) fn reopen(&mut self, mut store: Store) -> Store {
        for s in store.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()) {
            let (Some(lock), Some((salt, key))) = (&s.lock, self.st.locks.keys.get(&s.id)) else {
                continue;
            };
            if *salt != lock.salt {
                // Salt changed (e.g. re-keyed on another device): require password again.
                self.st.locks.keys.remove(&s.id);
                self.st.locks.seal_cache.remove(&s.id);
                continue;
            }
            match vault::open(key, s.id, lock) {
                Ok(pages) => {
                    s.locked_files = collect_page_files(&pages);
                    self.st.locks.seal_cache.insert(s.id, (pages_hash(&pages), lock.clone()));
                    s.pages = pages;
                }
                Err(_) => {
                    self.st.locks.keys.remove(&s.id);
                    self.st.locks.seal_cache.remove(&s.id);
                }
            }
        }
        self.sync_attachment_keys();
        store
    }

    /// Finish locking a section once the key and sealed blob have been derived. `files`: its
    /// attachments under their encrypted names (None: as the pages name them).
    fn finish_lock_section(&mut self, id: u64, salt: String, key: vault::Key, lock: Lock, files: Option<Vec<String>>) -> Result<(), String> {
        let dir = self.attach_dir();
        let s = self.section_mut(id).ok_or("no such section")?;
        let mut ids: Vec<u64> = s.pages.iter().map(|p| p.id).collect();
        s.locked_files = files.unwrap_or_else(|| collect_page_files(&s.pages));
        s.lock = Some(lock);
        s.pages = vec![s.placeholder()];
        let (name, color, locked) = (s.name.clone(), s.color, s.clone());
        let nb_name = self.store.notebooks.iter().find(|n| n.sections.iter().any(|s| s.id == id)).map(|n| n.name.clone()).unwrap_or_default();
        let fkey = attach::file_key(&key, &salt);
        for t in self.store.trash.iter_mut() {
            let TrashItem::Page { notebook, section, page } = &t.item else {
                continue;
            };
            if *section != id {
                continue;
            }
            let bin_id = new_id();
            let mut page = page.clone();
            if let Some(dir) = &dir {
                attach::seal_page_files(std::slice::from_mut(&mut page), dir, &fkey, None);
            }
            let Ok(l) = vault::seal(&key, bin_id, &salt, std::slice::from_ref(&page)) else { continue };
            ids.push(page.id);
            let mut sec = Section {
                id: bin_id,
                name: tf!("{name} (deleted page)", name = name),
                color,
                pages: vec![],
                lock: Some(l),
                locked_files: collect_page_files(std::slice::from_ref(&page)),
            };
            sec.pages = vec![sec.placeholder()];
            let notebook = *notebook;
            t.item = TrashItem::Section { notebook, section: sec };
            t.label = tf!("A page from {nb} › {name} (locked)", nb = nb_name, name = name);
            t.at = None;
        }
        if self.st.persist {
            // Flush any queued background save before scrubbing disk copies so a stale write can't resurrect plaintext.
            if let Some(w) = &self.st.save_worker {
                w.flush();
            }
            let dir = data_dir();
            for p in &ids {
                let _ = std::fs::remove_file(dir.join("pages").join(format!("{p}.json")));
                let _ = std::fs::remove_file(dir.join("history").join(format!("{p}.jsonl")));
            }
            lock_in_backups(&dir, &locked);
        }
        self.st.index.forget(&ids, self.st.persist);
        self.st.locks.keys.remove(&id);
        self.st.locks.seal_cache.remove(&id);
        // a new password: a key kept for fingerprint unlock (if the section had a lock before) is stale
        self.bio_forget(id);
        self.after_lock_change();
        Ok(())
    }

    /// Encrypt a section with a new password and close it (synchronous — used in tests).
    #[cfg(test)]
    pub(crate) fn lock_section(&mut self, id: u64, password: &str) -> Result<(), String> {
        let mut pages = self.section_mut(id).ok_or("no such section")?.pages.clone();
        let salt = vault::new_salt()?;
        let key = vault::key(password, &salt)?;
        let files = self.attach_dir().map(|dir| {
            attach::seal_page_files(&mut pages, &dir, &attach::file_key(&key, &salt), None);
            collect_page_files(&pages)
        });
        let lock = vault::seal(&key, id, &salt, &pages)?;
        self.finish_lock_section(id, salt, key, lock, files)
    }

    /// Start encrypting a section on a background thread so Argon2id never stalls the UI. Its
    /// pictures, PDFs and recordings are encrypted there too (the plain copies go after the next save).
    pub(crate) fn start_lock_section(&mut self, id: u64, password: String) {
        if self.st.locks.pending.is_some() {
            return;
        }
        let Some(mut pages) = self.section_mut(id).map(|s| s.pages.clone()) else { return };
        let (dir, busy) = (self.attach_dir(), self.busy_file());
        let pw = Zeroizing::new(password);
        let (tx, rx) = channel();
        bg(jobs::Lane::Compute, jobs::Priority::High, move |_| {
            let res = (|| {
                let salt = vault::new_salt()?;
                let key = vault::key(&pw, &salt)?;
                let fkey = attach::file_key(&key, &salt);
                if let Some(dir) = &dir {
                    attach::seal_page_files(&mut pages, dir, &fkey, busy.as_deref());
                }
                let lock = vault::seal(&key, id, &salt, &pages)?;
                Ok((salt, key, lock, collect_page_files(&pages)))
            })();
            let _ = tx.send(res);
        });
        self.st.locks.pending = Some(PendingLockOp::Lock { section: id, rx });
    }

    pub(crate) fn finish_unlock_section(&mut self, id: u64, salt: String, key: vault::Key, pages: Vec<Page>, upgraded: Option<Lock>) {
        let locked_files = collect_page_files(&pages);
        let pages_nonempty = if pages.is_empty() { vec![Page::new("")] } else { pages };
        let h = pages_hash(&pages_nonempty);
        let cached_lock = if let Some(s) = self.section_mut(id) {
            let lock_for_cache = if let Some(new_lock) = upgraded {
                s.lock = Some(new_lock.clone());
                Some(new_lock)
            } else {
                s.lock.clone()
            };
            s.locked_files = locked_files;
            s.pages = pages_nonempty;
            lock_for_cache
        } else {
            None
        };
        if let Some(l) = cached_lock {
            self.st.locks.seal_cache.insert(id, (h, l));
        }
        self.seal_binned_attachments(&salt, &key);
        self.st.locks.keys.insert(id, (salt, key));
        self.st.locks.unlock_err.clear();
        self.after_lock_change();
    }

    /// Pages deleted from a locked section go to the bin as their own one-page locked sections under
    /// the same password and salt (so the same key). Up to 0.4.1 their pictures, PDFs and recordings
    /// stayed plain files, and a closed section in the bin is never opened again, so nothing would
    /// ever encrypt them. Opening the section they came from is the first time the key is at hand:
    /// encrypt them now (the plain copies go with the next save, see `storage::remove_stale_plaintexts`).
    fn seal_binned_attachments(&mut self, salt: &str, key: &vault::Key) {
        let Some(dir) = self.attach_dir() else { return };
        let fkey = attach::file_key(key, salt);
        let mut changed = false;
        for t in self.store.trash.iter_mut() {
            let TrashItem::Section { section: s, .. } = &mut t.item else { continue };
            let Some(lock) = s.lock.as_ref().filter(|l| l.salt == salt && l.v == vault::V_ARGON2) else { continue };
            // the manifest says whether there's anything to do; a section without one (or with a
            // plain name in it) is opened to find out
            if !s.locked_files.is_empty() && s.locked_files.iter().all(|f| attach::is_sealed_name(f)) {
                continue;
            }
            let Ok(mut pages) = vault::open(key, s.id, lock) else { continue };
            if attach::seal_page_files(&mut pages, &dir, &fkey, None).is_empty() {
                continue;
            }
            let Ok(l) = vault::seal(key, s.id, salt, &pages) else { continue };
            s.lock = Some(l);
            s.locked_files = collect_page_files(&pages);
            changed = true;
        }
        if changed {
            self.st.full_save = true;
            self.st.dirty = true;
        }
    }

    /// Decrypt and open a locked section synchronously (used in tests; UI uses `start_unlock_section`).
    #[cfg(test)]
    pub(crate) fn unlock_section(&mut self, id: u64, password: &str) -> Result<(), String> {
        let lock = self.section_mut(id).and_then(|s| s.lock.clone()).ok_or("not locked")?;
        let (salt, key, pages, upgraded) = unlock_worker(id, &lock, password)?;
        self.finish_unlock_section(id, salt, key, pages, upgraded);
        Ok(())
    }

    /// Start decrypting a locked section on a background thread so Argon2id never stalls the UI.
    pub(crate) fn start_unlock_section(&mut self, id: u64, password: String) {
        if self.st.locks.pending.is_some() {
            return;
        }
        let Some(lock) = self.section_mut(id).and_then(|s| s.lock.clone()) else {
            return;
        };
        let pw = Zeroizing::new(password);
        let (tx, rx) = channel();
        bg(jobs::Lane::Compute, jobs::Priority::High, move |_| {
            let _ = tx.send(unlock_worker(id, &lock, &pw));
        });
        self.st.locks.unlock_err.clear();
        self.st.locks.pending = Some(PendingLockOp::Unlock { section: id, rx });
    }

    /// Poll background lock/unlock worker.
    pub(crate) fn poll_locks(&mut self, ctx: &egui::Context) {
        let Some(op) = self.st.locks.pending.take() else {
            return;
        };
        match op {
            PendingLockOp::Unlock { section, rx } => match rx.try_recv() {
                Ok(Ok((salt, key, pages, upgraded))) => {
                    self.finish_unlock_section(section, salt, key, pages, upgraded);
                    crate::fields::forget_edit(ctx, unlock_pw_id());
                    self.st.say("Section unlocked until you lock it again or close Leaf Notes.");
                }
                Ok(Err(e)) => {
                    self.st.locks.unlock_err = e;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.st.locks.pending = Some(PendingLockOp::Unlock { section, rx });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                Err(_) => {
                    self.st.locks.unlock_err = tr("That stopped unexpectedly — please try again.").to_string();
                }
            },
            PendingLockOp::Lock { section, rx } => match rx.try_recv() {
                Ok(Ok((salt, key, lock, files))) => match self.finish_lock_section(section, salt, key, lock, Some(files)) {
                    Ok(()) => {
                        if matches!(self.st.modals.top(), Some(ActiveModal::LockPrompt(_))) {
                            self.st.modals.pop();
                        }
                        crate::fields::forget_edit(ctx, lock_pw_id(section));
                        crate::fields::forget_edit(ctx, lock_again_id(section));
                        self.st.say("Section locked. Its pages are encrypted.");
                    }
                    Err(e) => {
                        self.st.warn(e.to_string());
                    }
                },
                Ok(Err(e)) => {
                    self.st.warn(e.to_string());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.st.locks.pending = Some(PendingLockOp::Lock { section, rx });
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
                Err(_) => {
                    self.st.say("That stopped unexpectedly — please try again.");
                }
            },
        }
    }

    /// A locked section on its way to Recently deleted: sealed now, so the bin never holds its pages in plain text.
    pub(crate) fn close_for_bin(&mut self, s: &mut Section) {
        if s.lock.is_none() {
            return;
        }
        if let Some((salt, key)) = self.st.locks.keys.remove(&s.id) {
            if let Some(dir) = self.attach_dir() {
                attach::seal_page_files(&mut s.pages, &dir, &attach::file_key(&key, &salt), self.busy_file().as_deref());
            }
            s.locked_files = collect_page_files(&s.pages);
            if let Ok(l) = vault::seal(&key, s.id, &salt, &s.pages) {
                s.lock = Some(l);
            }
            self.st.locks.seal_cache.remove(&s.id);
            self.sync_attachment_keys();
        }
        s.pages = vec![s.placeholder()];
    }

    /// A page deleted from an opened locked section, as a one-page locked section with the same password.
    #[allow(clippy::result_large_err)]
    pub(crate) fn sealed_page_for_bin(&mut self, from: &Section, mut page: Page) -> Result<Section, Page> {
        let (Some(_), Some((salt, key))) = (&from.lock, self.st.locks.keys.get(&from.id)) else { return Err(page) };
        if let Some(dir) = self.attach_dir() {
            attach::seal_page_files(std::slice::from_mut(&mut page), &dir, &attach::file_key(key, salt), self.busy_file().as_deref());
        }
        let bin_id = new_id();
        let Ok(l) = vault::seal(key, bin_id, salt, std::slice::from_ref(&page)) else {
            return Err(page);
        };
        let mut s = Section {
            id: bin_id,
            name: tf!("{name} (deleted page)", name = from.name),
            color: from.color,
            pages: vec![],
            lock: Some(l),
            locked_files: collect_page_files(std::slice::from_ref(&page)),
        };
        s.pages = vec![s.placeholder()];
        Ok(s)
    }

    /// Close an opened locked section again.
    pub(crate) fn relock(&mut self, id: u64) {
        if let Some(sealed) = self.sealed() {
            let found = sealed.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == id).map(|s| (s.lock.clone(), s.locked_files.clone()));
            if let (Some((Some(lock), lf)), Some(s)) = (found, self.section_mut(id)) {
                s.lock = Some(lock);
                s.locked_files = lf;
                s.pages = vec![s.placeholder()];
            }
        }
        self.st.locks.keys.remove(&id);
        self.st.locks.seal_cache.remove(&id);
        self.after_lock_change();
    }

    /// Take the lock off an opened section (its pages become ordinary pages again, and so do their
    /// pictures, PDFs and recordings: plain copies under the plain names).
    pub(crate) fn remove_lock(&mut self, id: u64) {
        if !self.st.locks.keys.contains_key(&id) {
            return;
        }
        let dir = self.attach_dir();
        if let Some(s) = self.section_mut(id) {
            if let Some(dir) = &dir {
                attach::unseal_page_files(&mut s.pages, dir);
            }
            s.lock = None;
            s.locked_files.clear();
        }
        self.st.locks.keys.remove(&id);
        self.st.locks.seal_cache.remove(&id);
        // a key kept for fingerprint unlock belongs to the lock that's gone
        self.bio_forget(id);
        self.after_lock_change();
    }

    /// Close every opened locked section (the idle timeout, the app going to the background). The
    /// keys are dropped, and so scrubbed (`vault::Key`); so are the decoded pictures of their files.
    /// Returns how many were open.
    pub(crate) fn relock_all(&mut self) -> usize {
        let ids: Vec<u64> = self.st.locks.keys.keys().copied().collect();
        for &id in &ids {
            self.relock(id);
        }
        ids.len()
    }

    /// The app is going to the background (Android `onPause`, from where the system may stop or kill
    /// it, and where the task switcher shows its last picture): nothing secret stays in memory that
    /// doesn't have to. Opened locked sections are closed, an unlock still deriving its key is dropped
    /// (its key is scrubbed when the worker's message is), and typed passwords are wiped, together with
    /// the dialogs that hold them. The one exception, as with the idle timeout: while a recording runs,
    /// its section stays open so the recording can still be saved into it.
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) fn lock_for_background(&mut self) -> usize {
        self.st.locks.unlock_pw.zeroize();
        if matches!(self.st.locks.pending, Some(PendingLockOp::Unlock { .. })) {
            self.st.locks.pending = None;
        }
        // a lock dialog that is already encrypting keeps going (its password is gone from it already)
        let locking = matches!(self.st.locks.pending, Some(PendingLockOp::Lock { .. }));
        self.st.modals.retain(|m| match m {
            ActiveModal::LockPrompt(_) => locking,
            ActiveModal::Leafbak(p) => p.busy(),
            _ => true,
        });
        if self.st.audio.recorder.is_some() {
            return 0;
        }
        self.relock_all()
    }

    fn after_lock_change(&mut self) {
        crate::sync::dedupe(&mut self.store);
        self.sync_attachment_keys();
        // decoded pictures of encrypted files: their pixels are the plain picture
        self.st.cache.textures.retain(|file, _| !attach::is_sealed_name(file));
        self.st.cache.image_loader = None;
        self.st.canvas.selected.clear();
        self.st.canvas.editing = None;
        self.st.undo.clear();
        self.st.redo.clear();
        // Scrub all in-memory plaintext caches so locked section snippets/titles never linger.
        self.st.cache.search_cache = None;
        self.st.cache.switch_cache = None;
        self.st.cache.backlinks.clear();
        self.st.cache.page_titles.clear();
        self.st.locks.unlock_pw.zeroize();
        self.st.cache.derived_dirty = true;
        self.clamp();
        self.st.dirty = true;
    }

    /// New pages can't go into a closed locked section.
    pub(crate) fn section_open_for_writing(&mut self) -> bool {
        if self.section().sealed() {
            self.st.say("Unlock this section first.");
            false
        } else {
            true
        }
    }

    pub(crate) fn lock_window(&mut self, ctx: &egui::Context, mut lp: LockPrompt) -> Option<LockPrompt> {
        let busy = matches!(self.st.locks.pending, Some(PendingLockOp::Lock { .. }));
        let (mut go, mut cancel) = (false, false);
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let modal =
            crate::chrome::sheet::modal(ctx, fit, egui::Id::unique("lock-section"), crate::chrome::sheet::Spec::new(420.0).no_scroll(), |ui, max_modal_h| {
                egui::ScrollArea::vertical().id_salt("lock-outer").max_height(max_modal_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.label(RichText::new(tr("Lock this section")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                    ui.add_space(6.0);
                    ui.label(tr("Its pages are encrypted with this password. You'll need it to open them, also on your other devices."));
                    ui.label(RichText::new(tr("If you forget the password, these pages can't be recovered. Nobody can reset it.")).color(danger_color(ui)));
                    ui.label(RichText::new(tr("Pictures, PDFs and recordings on these pages are encrypted with it too.")).weak());
                    ui.add_space(8.0);
                    let (pw_id, again_id) = (lock_pw_id(lp.section), lock_again_id(lp.section));
                    ui.add_enabled_ui(!busy, |ui| {
                        let r1 = ui
                            .add(egui::TextEdit::singleline(&mut lp.pw).id(pw_id).password(true).hint_text(tr("Password")).desired_width(f32::INFINITY))
                            .reveal();
                        let r2 = ui
                            .add(
                                egui::TextEdit::singleline(&mut lp.again)
                                    .id(again_id)
                                    .password(true)
                                    .hint_text(tr("The same password again"))
                                    .desired_width(f32::INFINITY),
                            )
                            .reveal();
                        // egui keeps clones of what is typed in an undo history: drop them every frame
                        crate::fields::scrub_undo(ctx, pw_id);
                        crate::fields::scrub_undo(ctx, again_id);
                        if ui.memory(|m| m.focused().is_none()) {
                            r1.request_focus();
                        }
                        if (r1.has_focus() || r2.has_focus() || r1.lost_focus() || r2.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = true;
                        }
                    });
                    if !lp.error.is_empty() {
                        ui.label(RichText::new(&lp.error).color(danger_color(ui)));
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        if busy {
                            ui.spinner();
                            ui.label(tr("Encrypting…"));
                        } else {
                            if ui.add(crate::touch::button(RichText::new(ti(icons::LOCK, "Lock")).color(Color32::WHITE)).fill(accent_base())).clicked() {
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
            crate::fields::forget_edit(ctx, lock_pw_id(lp.section));
            crate::fields::forget_edit(ctx, lock_again_id(lp.section));
            return None;
        }
        if !busy && go {
            lp.error = if lp.pw.chars().count() < 6 {
                tr("Use at least 6 characters.").into()
            } else if lp.pw != lp.again {
                tr("The two passwords don't match.").into()
            } else {
                String::new()
            };
            if lp.error.is_empty() {
                let pw = std::mem::take(&mut lp.pw);
                lp.again.zeroize();
                self.start_lock_section(lp.section, pw);
            }
        }
        Some(lp)
    }
}

fn unlock_worker(section_id: u64, lock: &Lock, password: &str) -> Result<(String, vault::Key, Vec<Page>, Option<Lock>), String> {
    let key = vault::unlock_key(password, lock)?;
    let pages = vault::open(&key, section_id, lock).map_err(|_| tr("Wrong password.").to_string())?;
    // Older locks (PBKDF2, no `kdf` header, weaker Argon2id settings) are brought up to date on unlock.
    Ok(match vault::upgrade_after_unlock(password, section_id, lock, &key, &pages)? {
        Some((salt, key, new_lock)) => (salt, key, pages, Some(new_lock)),
        None => (lock.salt.clone(), key, pages, None),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{block, Kind, Recording};

    /// Pictures, PDFs and recordings of a locked section are encrypted on disk with the section's key,
    /// readable only while it's open, and plain again once the lock comes off.
    #[test]
    fn locked_section_attachments_are_encrypted_on_disk() {
        let dir = std::env::temp_dir().join(format!("ln-lockfiles-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::safety::tests::app();
        app.st.locks.files_dir = Some(dir.clone());
        let pic = b"\x89PNG secret picture".to_vec();
        std::fs::write(dir.join("11.png"), &pic).unwrap();
        std::fs::write(dir.join("12.pdf"), b"%PDF secret handout").unwrap();
        std::fs::write(dir.join("13.wav"), b"RIFF secret lecture").unwrap();
        let sec = app.store.notebooks[0].sections[0].id;
        {
            let p = &mut app.store.notebooks[0].sections[0].pages[0];
            p.blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "11.png".into() }));
            p.blocks.push(block(0.0, 0.0, 100.0, Kind::File { file: "12.pdf".into(), name: "Handout.pdf".into(), size: 19 }));
            p.recordings.push(Recording { id: 77, file: "13.wav".into(), start: 0.0, secs: 1.0 });
        }
        app.lock_section(sec, "hunter22").unwrap();
        let s = app.store.notebooks[0].sections[0].clone();
        assert_eq!(s.locked_files.len(), 3);
        for f in &s.locked_files {
            assert!(crate::attach::is_sealed_name(f), "{f}");
            let raw = std::fs::read(dir.join(f)).unwrap();
            assert!(!String::from_utf8_lossy(&raw).contains("secret"), "{f} is encrypted on disk");
            assert!(crate::attach::read(&dir.join(f)).is_err(), "nothing opens {f} while the section is locked");
        }
        // what the save cleans up once the notes naming the encrypted copies are on disk
        assert_eq!(crate::storage::remove_stale_plaintexts(dir.parent().unwrap(), &app.store), 0, "another folder: nothing");
        let home = dir.join("home");
        std::fs::create_dir_all(home.join("files")).unwrap();
        for f in ["11.png", "12.pdf", "13.wav"] {
            std::fs::copy(dir.join(f), home.join("files").join(f)).unwrap();
        }
        assert_eq!(crate::storage::gc_local_files(&app.store, &home, None, 0), 0, "the clean-up keeps them until the save");
        assert_eq!(crate::storage::remove_stale_plaintexts(&home, &app.store), 3, "the plain copies go");

        // opened: readable through the key ring, and new attachments get encrypted on save
        app.unlock_section(sec, "hunter22").unwrap();
        let open = &app.store.notebooks[0].sections[0].pages[0];
        let png = open.blocks.iter().find_map(|b| if let Kind::Image { file } = &b.kind { Some(file.clone()) } else { None }).unwrap();
        assert_eq!(*crate::attach::read(&dir.join(&png)).unwrap(), pic);
        std::fs::write(dir.join("14.png"), b"new secret").unwrap();
        app.store.notebooks[0].sections[0].pages[0].blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "14.png".into() }));
        let sealed = app.sealed().unwrap();
        let files = &sealed.notebooks[0].sections[0].locked_files;
        assert_eq!(files.len(), 4);
        assert!(files.iter().all(|f| crate::attach::is_sealed_name(f)), "{files:?}");
        assert!(!serde_json::to_string(&sealed).unwrap().contains("\"14.png\""), "the plain name is gone");
        // a page deleted from it takes its encrypted files along, still readable with the same password
        let Ok(bin) = app.sealed_page_for_bin(&app.store.notebooks[0].sections[0].clone(), app.store.notebooks[0].sections[0].pages[0].clone()) else {
            panic!("kept locked")
        };
        assert!(bin.locked_files.iter().all(|f| crate::attach::is_sealed_name(f)));

        // relocked: unreadable again
        app.relock(sec);
        assert!(crate::attach::read(&dir.join(&png)).is_err());

        // the lock comes off: plain files under plain names
        app.unlock_section(sec, "hunter22").unwrap();
        app.remove_lock(sec);
        let mut names = crate::model::collect_page_files(&app.store.notebooks[0].sections[0].pages);
        names.sort();
        assert_eq!(names, ["11.png", "12.pdf", "13.wav", "14.png"]);
        assert_eq!(std::fs::read(dir.join("11.png")).unwrap(), pic);
        assert_eq!(std::fs::read(dir.join("14.png")).unwrap(), b"new secret");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opening_a_section_encrypts_files_of_its_pages_in_the_bin() {
        // Up to 0.4.1 a page deleted from a locked section went to the bin sealed, but its files stayed
        // plain; that bin entry is never opened again. An app without a files folder writes exactly that.
        let dir = std::env::temp_dir().join(format!("ln-binfiles-{}", crate::new_id()));
        std::fs::create_dir_all(dir.join("files")).unwrap();
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].id;
        std::fs::write(dir.join("files").join("21.png"), b"\x89PNG binned secret").unwrap();
        let mut p = crate::Page::new("goes to the bin");
        p.blocks.push(block(0.0, 0.0, 100.0, Kind::Image { file: "21.png".into() }));
        let pid = p.id;
        app.store.notebooks[0].sections[0].pages.push(p);
        app.lock_section(sec, "hunter22").unwrap();
        app.unlock_section(sec, "hunter22").unwrap();
        app.delete(pid);
        app.relock(sec);
        let bin = |app: &crate::NotesApp| {
            app.store
                .trash
                .iter()
                .find_map(|t| match &t.item {
                    crate::TrashItem::Section { section, .. } => Some(section.clone()),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(bin(&app).locked_files, ["21.png"], "the 0.4.1 state: sealed in the bin, file plain");

        // this release, with its files folder: opening the section it came from encrypts the file
        app.st.locks.files_dir = Some(dir.join("files"));
        app.unlock_section(sec, "hunter22").unwrap();
        let b = bin(&app);
        assert!(b.sealed() && b.locked_files.len() == 1 && crate::attach::is_sealed_name(&b.locked_files[0]), "{:?}", b.locked_files);
        let enc = dir.join("files").join(&b.locked_files[0]);
        assert!(!String::from_utf8_lossy(&std::fs::read(&enc).unwrap()).contains("binned secret"));
        assert_eq!(&crate::attach::read(&enc).unwrap()[..], b"\x89PNG binned secret");
        let k = crate::vault::derive_key("hunter22", &b.lock.as_ref().unwrap().salt, crate::vault::V_ARGON2).unwrap();
        let pages = crate::vault::open(&k, b.id, b.lock.as_ref().unwrap()).unwrap();
        assert_eq!(crate::model::collect_page_files(&pages), b.locked_files, "the sealed page points at the encrypted file");
        // the save then removes the plain copy
        let sealed = app.sealed().unwrap();
        assert_eq!(crate::storage::remove_stale_plaintexts(&dir, &sealed), 1);
        assert!(!dir.join("files").join("21.png").exists());
        // and a second opening has nothing left to do
        app.relock(sec);
        let before = bin(&app).lock;
        app.unlock_section(sec, "hunter22").unwrap();
        assert_eq!(bin(&app).lock, before, "already encrypted: the bin entry is left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locked_sections_never_leave_memory_in_plain_text() {
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].clone();
        let secret = sec.pages[0].title.clone();
        app.lock_section(sec.id, "hunter22").unwrap();
        let s = &app.store.notebooks[0].sections[0];
        assert!(s.sealed() && s.pages.len() == 1);
        assert_eq!(s.lock.as_ref().unwrap().v, crate::vault::V_ARGON2);
        assert!(!serde_json::to_string(&app.store).unwrap().contains(&secret), "nothing readable while locked");
        assert!(app.unlock_section(sec.id, "wrong").is_err());
        app.unlock_section(sec.id, "hunter22").unwrap();
        assert_eq!(app.store.notebooks[0].sections[0].pages[0].title, secret);
        let a = app.sealed().unwrap();
        assert!(!serde_json::to_string(&a).unwrap().contains(&secret));
        let b = app.sealed().unwrap();
        assert_eq!(a.notebooks[0].sections[0].lock, b.notebooks[0].sections[0].lock);
        app.store.notebooks[0].sections[0].pages[0].title = "Changed".into();
        let c = app.sealed().unwrap();
        assert_ne!(c.notebooks[0].sections[0].lock, a.notebooks[0].sections[0].lock);
        let back = app.reopen(c);
        assert_eq!(back.notebooks[0].sections[0].pages[0].title, "Changed");
        app.relock(sec.id);
        assert!(app.store.notebooks[0].sections[0].sealed());
        app.unlock_section(sec.id, "hunter22").unwrap();
        assert_eq!(app.store.notebooks[0].sections[0].pages[0].title, "Changed");
        app.remove_lock(sec.id);
        assert!(app.store.notebooks[0].sections[0].lock.is_none() && app.sealed().is_none());
    }

    #[test]
    fn legacy_v0_pbkdf2_section_upgrades_to_v1_argon2_on_unlock() {
        let mut app = crate::safety::tests::app();
        let sec = &mut app.store.notebooks[0].sections[0];
        let sec_id = sec.id;
        let secret = sec.pages[0].title.clone();
        let salt = crate::vault::new_salt().unwrap();
        let old_key = crate::vault::derive_key("legacy99", &salt, crate::vault::V_PBKDF2).unwrap();
        let v0_lock = crate::vault::seal_v0_for_test(&old_key, &salt, &sec.pages).unwrap();
        sec.lock = Some(v0_lock);
        sec.pages = vec![sec.placeholder()];

        app.unlock_section(sec_id, "legacy99").unwrap();
        let s = &app.store.notebooks[0].sections[0];
        assert_eq!(s.pages[0].title, secret);
        assert_eq!(s.lock.as_ref().unwrap().v, crate::vault::V_ARGON2, "upgraded to Argon2id v1");
        app.relock(sec_id);
        app.unlock_section(sec_id, "legacy99").unwrap();
        assert_eq!(app.store.notebooks[0].sections[0].pages[0].title, secret);
    }

    #[test]
    fn deleting_from_an_opened_locked_section_keeps_it_encrypted() {
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].clone();
        let (page, secret) = (sec.pages[0].id, sec.pages[0].title.clone());
        app.lock_section(sec.id, "hunter22").unwrap();
        app.unlock_section(sec.id, "hunter22").unwrap();
        app.delete(page);
        assert!(!serde_json::to_string(&app.store.trash).unwrap().contains(&secret), "the bin holds it encrypted");
        let crate::TrashItem::Section { section, .. } = &app.store.trash.last().unwrap().item else { panic!("kept as a locked section") };
        assert!(section.sealed());
        let (bin_id, lock) = (section.id, section.lock.clone().unwrap());
        let k = crate::vault::derive_key("hunter22", &lock.salt, lock.v).unwrap();
        assert_eq!(crate::vault::open(&k, bin_id, &lock).unwrap()[0].id, page, "same password opens it");
        let i = app.store.trash.len() - 1;
        app.restore(i);
        app.unlock_section(bin_id, "hunter22").unwrap();
        let other = app.store.notebooks[0].sections[0].pages.iter().map(|p| p.title.clone()).find(|t| !t.is_empty()).unwrap_or_default();
        app.delete(sec.id);
        let bin = serde_json::to_string(&app.store.trash).unwrap();
        assert!(other.is_empty() || !bin.contains(&other));
        let crate::TrashItem::Section { section, .. } = &app.store.trash.last().unwrap().item else { panic!() };
        assert!(section.sealed());
    }

    #[test]
    fn locking_also_locks_older_backups_and_sync_base() {
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].clone();
        let secret = sec.pages[0].title.clone();
        let dir = std::env::temp_dir().join(format!("ln-lockbk-{}", crate::new_id()));
        std::fs::create_dir_all(dir.join("backups")).unwrap();
        let mut old = app.store.clone();
        old.trash.push(crate::Trashed {
            label: "x".into(),
            deleted: 1,
            item: crate::TrashItem::Page { notebook: 0, section: sec.id, page: sec.pages[0].clone() },
            at: None,
        });
        old.trash.push(crate::Trashed { label: "nb".into(), deleted: 2, item: crate::TrashItem::Notebook(app.store.notebooks[0].clone()), at: None });
        let bytes = serde_json::to_vec(&old).unwrap();
        let targets = [
            "backups/2026-01-01.json",
            "before-sync-1.json",
            "before-restore-1.json",
            "sync-base.json",
            "library.json.backup",
            "notebooks.json.before-split",
            "notes.prev.json",
        ];
        for f in targets {
            std::fs::write(dir.join(f), &bytes).unwrap();
        }
        std::fs::write(dir.join("backups/broken.json"), b"{").unwrap();
        app.lock_section(sec.id, "hunter22").unwrap();
        super::lock_in_backups(&dir, &app.store.notebooks[0].sections[0]);
        for f in targets {
            let t = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(!t.contains(&secret), "{f} still readable");
            let s: crate::Store = serde_json::from_str(&t).unwrap();
            assert!(s.notebooks[0].sections[0].sealed());
            assert_eq!(s.trash.len(), 1);
            let crate::TrashItem::Notebook(nb) = &s.trash[0].item else { panic!() };
            assert!(nb.sections[0].sealed());
        }
        assert_eq!(std::fs::read(dir.join("backups/broken.json")).unwrap(), b"{");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locking_seals_pages_deleted_from_it_earlier() {
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].clone();
        let (page, secret) = (sec.pages[0].id, sec.pages[0].title.clone());
        assert!(!secret.is_empty());
        app.delete(page);
        assert!(serde_json::to_string(&app.store.trash).unwrap().contains(&secret));
        app.lock_section(sec.id, "hunter22").unwrap();
        assert!(!serde_json::to_string(&app.store.trash).unwrap().contains(&secret), "the bin holds it encrypted too");
        let crate::TrashItem::Section { section, .. } = &app.store.trash.last().unwrap().item else { panic!("kept as a locked section") };
        assert!(section.sealed());
    }

    #[test]
    fn closed_locked_sections_take_no_pages() {
        let mut app = crate::safety::tests::app();
        let target = app.store.notebooks[0].sections[0].id;
        let page = app.store.notebooks[0].sections[1].pages[0].id;
        app.delete(page);
        app.lock_section(target, "hunter22").unwrap();
        (app.nb, app.sec, app.pg) = (0, 0, 0);
        let n = app.store.trash.len();
        if let crate::TrashItem::Page { section, .. } = &mut app.store.trash[n - 1].item {
            *section = target;
        }
        app.restore(n - 1);
        assert_eq!(app.store.trash.len(), n, "stays in the bin");
        assert!(app.store.notebooks[0].sections[0].sealed() && app.store.notebooks[0].sections[0].pages.len() == 1);
        assert!(!app.new_page(None));
    }

    /// Only one lock/unlock runs at a time, and the order they finish in leaves the section in a known state:
    /// closed after locking (no key kept), open after the right password, still closed after a wrong one.
    #[test]
    fn lock_operations_run_one_at_a_time_and_finish_in_order() {
        use crate::state::PendingLockOp;
        let mut app = crate::safety::tests::app();
        let ctx = eframe::egui::Context::default();
        let id = app.store.notebooks[0].sections[0].id;
        let wait = |app: &mut crate::NotesApp| {
            let start = std::time::Instant::now();
            while app.st.locks.pending.is_some() {
                assert!(start.elapsed().as_secs() < 60, "the background worker never answered");
                app.poll_locks(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        app.start_lock_section(id, "hunter22".into());
        assert!(matches!(app.st.locks.pending, Some(PendingLockOp::Lock { section, .. }) if section == id));
        // a second request while the first runs is dropped, not queued behind it
        app.start_unlock_section(id, "hunter22".into());
        app.start_lock_section(id, "other".into());
        assert!(matches!(app.st.locks.pending, Some(PendingLockOp::Lock { section, .. }) if section == id), "still the first lock");
        wait(&mut app);
        assert!(app.store.notebooks[0].sections[0].sealed(), "locked");
        assert!(!app.st.locks.keys.contains_key(&id), "a closed section keeps no key");
        // the dropped requests did nothing: "hunter22" is the password, "other" is not
        app.start_unlock_section(id, "other".into());
        wait(&mut app);
        assert!(app.store.notebooks[0].sections[0].sealed() && !app.st.locks.unlock_err.is_empty(), "wrong password: closed, with a message");
        app.start_unlock_section(id, "hunter22".into());
        assert!(matches!(app.st.locks.pending, Some(PendingLockOp::Unlock { section, .. }) if section == id));
        wait(&mut app);
        assert!(!app.store.notebooks[0].sections[0].sealed() && app.st.locks.keys.contains_key(&id), "open, with its key");
        assert!(app.st.locks.unlock_err.is_empty());
    }

    /// Locks from before 0.5.0 open as before, and the unlock brings them up to date (header, or a new
    /// Argon2id key for a PBKDF2 lock) so they are saved in today's format.
    #[test]
    fn unlocking_old_locks_brings_them_up_to_date() {
        use leafnotes_core::model::KdfParams;
        let pages = vec![Page::new("Old")];
        let salt = vault::new_salt().unwrap();
        let key = vault::key("pw-0.4.1", &salt).unwrap();
        // a 0.4.1 lock: Argon2id, no header
        let mut old = vault::seal(&key, 9, &salt, &pages).unwrap();
        old.kdf = None;
        let (new_salt, new_key, got, upgraded) = super::unlock_worker(9, &old, "pw-0.4.1").unwrap();
        assert_eq!((got[0].title.as_str(), new_salt.as_str()), ("Old", salt.as_str()), "same salt, same key");
        let new_lock = upgraded.expect("gets a header");
        assert_eq!(new_lock.kdf, Some(KdfParams::CURRENT));
        assert_eq!(vault::open(&new_key, 9, &new_lock).unwrap()[0].title, "Old");
        // the saved form opens again, and now needs no further upgrade
        let (_, _, _, again) = super::unlock_worker(9, &new_lock, "pw-0.4.1").unwrap();
        assert!(again.is_none());
        assert!(super::unlock_worker(9, &new_lock, "wrong").is_err());
        // a lock that asks for settings this app won't run is refused with a message, not a crash
        let mut hostile = new_lock.clone();
        hostile.kdf = Some(KdfParams { m_kib: u32::MAX, ..KdfParams::CURRENT });
        assert!(super::unlock_worker(9, &hostile, "pw-0.4.1").is_err());
        // a 0.4.1 PBKDF2 lock moves to Argon2id with a header
        let k0 = vault::derive_key("pw-legacy", &salt, vault::V_PBKDF2).unwrap();
        let v0 = vault::seal_v0_for_test(&k0, &salt, &pages).unwrap();
        let (s0, _, _, up0) = super::unlock_worker(9, &v0, "pw-legacy").unwrap();
        let up0 = up0.expect("PBKDF2 is upgraded");
        assert_ne!(s0, salt);
        assert_eq!((up0.v, up0.kdf), (vault::V_ARGON2, Some(KdfParams::CURRENT)));
    }

    /// End to end in the app: the upgraded lock replaces the old one in the notes that get saved.
    #[test]
    fn the_app_saves_the_upgraded_lock_after_unlocking() {
        let mut app = crate::safety::tests::app();
        let id = app.store.notebooks[0].sections[0].id;
        app.lock_section(id, "hunter22").unwrap();
        assert!(app.store.notebooks[0].sections[0].lock.as_ref().unwrap().kdf.is_some());
        app.store.notebooks[0].sections[0].lock.as_mut().unwrap().kdf = None; // as 0.4.1 wrote it
        app.st.dirty = false;
        app.unlock_section(id, "hunter22").unwrap();
        assert!(app.store.notebooks[0].sections[0].lock.as_ref().unwrap().kdf.is_some(), "header added on unlock");
        assert!(app.st.dirty, "…and queued for saving");
    }

    #[test]
    fn forged_or_damaged_locks_stay_sealed_on_unlock() {
        // the full unlock path (key derived from the lock's own `v`, legacy auto-upgrade) must not open, upgrade
        // or rewrite a lock that was relabelled to v0 (downgrade), cut short or flipped; the section stays as it was
        let mut app = crate::safety::tests::app();
        let sec = app.store.notebooks[0].sections[0].clone();
        let secret = sec.pages[0].title.clone();
        app.lock_section(sec.id, "hunter22").unwrap();
        let good = app.store.notebooks[0].sections[0].lock.clone().unwrap();
        let mut flipped = good.clone();
        let first = flipped.data.remove(0);
        let other = ['A', 'B'][usize::from(first == 'A')];
        flipped.data.insert(0, other);
        let mut downgraded = good.clone();
        downgraded.v = crate::vault::V_PBKDF2;
        let mut cut = good.clone();
        cut.data.truncate(good.data.len() / 2);
        let mut emptied = good.clone();
        emptied.data.clear();
        for lock in [downgraded, cut, emptied, flipped] {
            app.store.notebooks[0].sections[0].lock = Some(lock.clone());
            let r = app.unlock_section(sec.id, "hunter22");
            assert!(r.is_err(), "opened a forged lock: {lock:?}");
            let s = &app.store.notebooks[0].sections[0];
            assert!(s.sealed(), "section no longer sealed");
            assert_eq!(s.lock.as_ref(), Some(&lock), "lock rewritten");
            let json = serde_json::to_string(&app.store).unwrap();
            assert!(!json.contains(&secret), "plaintext appeared");
        }
        app.store.notebooks[0].sections[0].lock = Some(good);
        app.unlock_section(sec.id, "hunter22").unwrap();
        let title = &app.store.notebooks[0].sections[0].pages[0].title;
        assert_eq!(*title, secret, "control: the genuine lock opens");
    }

    fn tex() -> crate::state::TexEntry {
        crate::state::TexEntry { tex: None, bytes: 4, used: 0.0 }
    }

    /// Android onPause: opened locked sections close (with their latest edits sealed in), typed
    /// passwords and the dialogs holding them go, an unlock in flight is dropped, and decoded pictures
    /// of encrypted files leave the cache. Closed and plain things are left alone.
    #[test]
    fn going_to_the_background_locks_everything_and_wipes_typed_passwords() {
        let mut app = crate::safety::tests::app();
        let (a, b) = (app.store.notebooks[0].sections[0].id, app.store.notebooks[0].sections[1].id);
        app.lock_section(a, "hunter22").unwrap();
        app.lock_section(b, "other-pw").unwrap();
        app.unlock_section(a, "hunter22").unwrap();
        app.store.notebooks[0].sections[0].pages[0].title = "edited while open".into();
        app.st.locks.unlock_pw = "half-typed".into();
        let mut lp = LockPrompt::for_section(b);
        lp.pw = "new secret".into();
        app.st.modals.push(ActiveModal::LockPrompt(lp));
        let mut bp = crate::vaultbak::BackupPrompt::new(crate::vaultbak::BakMode::Export(std::env::temp_dir().join("x.leafbak")));
        bp.pw = "backup secret".into();
        app.st.modals.push(ActiveModal::Leafbak(bp));
        app.st.modals.push(ActiveModal::Help);
        app.st.cache.textures.insert_unbounded("123_e0011223344556677.png".into(), tex());
        app.st.cache.textures.insert_unbounded("5.png".into(), tex());

        assert_eq!(app.lock_for_background(), 1, "one section was open");
        assert!(app.st.locks.keys.is_empty());
        assert!(app.store.notebooks[0].sections[0].sealed() && app.store.notebooks[0].sections[1].sealed());
        assert!(app.st.locks.unlock_pw.is_empty());
        assert!(matches!(app.st.modals.top(), Some(ActiveModal::Help)), "dialogs without secrets stay");
        assert!(!app.st.modals.has_settings());
        app.st.modals.pop();
        assert!(app.st.modals.top().is_none(), "the lock and backup password dialogs are gone");
        assert!(!app.st.cache.textures.contains(&"123_e0011223344556677.png".to_string()), "decoded encrypted picture dropped");
        assert!(app.st.cache.textures.contains(&"5.png".to_string()), "a plain picture stays cached");
        assert!(!serde_json::to_string(&app.store).unwrap().contains("edited while open"), "no plain text left in the notes");
        // nothing was lost: the edit is in the sealed form
        app.unlock_section(a, "hunter22").unwrap();
        assert_eq!(app.store.notebooks[0].sections[0].pages[0].title, "edited while open");
    }

    #[test]
    fn an_unlock_in_flight_is_dropped_when_the_app_goes_to_the_background() {
        let mut app = crate::safety::tests::app();
        let a = app.store.notebooks[0].sections[0].id;
        app.lock_section(a, "hunter22").unwrap();
        app.start_unlock_section(a, "hunter22".into());
        assert!(app.st.locks.pending.is_some());
        app.lock_for_background();
        assert!(app.st.locks.pending.is_none(), "the result (and its key) is thrown away");
        // whenever the worker finishes, there's no one left to open the section with its key
        assert!(app.st.locks.keys.is_empty() && app.store.notebooks[0].sections[0].sealed());
    }

    #[test]
    fn a_running_recording_keeps_its_section_open_in_the_background() {
        let mut app = crate::safety::tests::app();
        let a = app.store.notebooks[0].sections[0].id;
        app.lock_section(a, "hunter22").unwrap();
        app.unlock_section(a, "hunter22").unwrap();
        app.st.locks.unlock_pw = "typed".into();
        let path = std::env::temp_dir().join(format!("ln-bgrec-{}.wav", crate::new_id()));
        app.st.audio.recorder = Some((crate::audio::Recorder::silent(&path), 1, 2, 0.0));
        assert_eq!(app.lock_for_background(), 0, "the recording goes on into its open section");
        assert!(app.st.locks.keys.contains_key(&a));
        assert!(app.st.locks.unlock_pw.is_empty(), "typed passwords go anyway");
        if let Some((r, ..)) = app.st.audio.recorder.take() {
            let _ = r.stop();
        }
        assert_eq!(app.lock_for_background(), 1, "once it stops, the next pause locks");
    }
}
