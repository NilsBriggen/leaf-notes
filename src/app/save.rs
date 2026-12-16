//! Saving the notes, and the background sync round.
use crate::*;

impl NotesApp {
    pub(crate) fn save_now(&mut self) {
        self.st.sync_st.saves += 1;
        self.st.dirty = false;
        self.st.since_save = 0.0;
        if !self.st.persist {
            return;
        }
        self.st.p.last = (self.nb, self.sec, self.pg);
        if let Some(id) = self.store.notebooks.get(self.nb).and_then(|n| n.sections.get(self.sec)).and_then(|s| s.pages.get(self.pg)).map(|p| p.id) {
            self.st.p.last_id = id;
        }
        let keep: Vec<u64> = std::iter::once(self.st.p.last_id).chain(self.st.p.recent.iter().copied()).take(20).collect();
        self.st.p.views = keep
            .iter()
            .filter_map(|id| {
                let v = self.st.canvas.views.get(id)?;
                Some((*id, [v.min.x, v.min.y, v.width(), v.height(), self.st.canvas.scales.get(id).copied().unwrap_or(1.0)]))
            })
            .collect();
        let sealed = self.sealed();
        let mut prefs = self.st.p.clone();
        if let Some(c) = &self.st.canvas.capture {
            (prefs.show_nav, prefs.show_ai, prefs.ribbon_open) = c.keep;
        }
        // compact chrome folds the toolbar for the session only: the desktop layout keeps the choice made there
        if self.st.nav.compact {
            prefs.ribbon_open = self.st.nav.desktop_ribbon;
        }
        let full = std::mem::take(&mut self.st.full_save) || now_f() - self.st.full_at > 20.0;
        if full {
            self.st.full_at = now_f();
        }
        let front = (!full).then(|| self.page().id);
        let backup_name = (self.st.p.auto_backup && now_secs().saturating_sub(self.st.p.last_backup) > 86_400).then(|| chrome::day_name(now_secs()));
        let store_snap = sealed.unwrap_or_else(|| self.store.clone());
        let job = saveworker::SaveJob {
            dir: data_dir(),
            store: store_snap,
            front,
            ai: self.st.ai.clone(),
            prefs,
            sync: self.st.sync_st.settings.clone(),
            backup_name,
        };
        if let Some(worker) = &self.st.save_worker {
            worker.submit(job);
        }
        self.st.sync_st.pending = true;
    }

    pub(crate) fn start_sync(&mut self, first: Option<sync::First>) {
        if self.st.sync_st.rx.is_some()
            || self.st.sync_st.maint_rx.is_some()
            || self.st.sync_st.shared_trash.busy()
            || !self.st.persist
            || !self.st.sync_st.settings.on()
        {
            return;
        }
        let sent = self.sealed().unwrap_or_else(|| self.store.clone());
        self.st.sync_st.sync_saves = self.st.sync_st.saves;
        let (cfg, local, home) = (self.st.sync_st.settings.clone(), sent.clone(), data_dir());
        let job = bg_handle(jobs::Lane::Io, jobs::Priority::Normal, move |cancel| sync::run_cancellable(&cfg, &home, &local, first, false, cancel));
        self.st.sync_st.at = now_f();
        self.st.sync_st.retry_at = None;
        self.st.sync_st.pending = false;
        self.st.sync_st.now = false;
        let Some(job) = job else {
            // the runner is full: try again in a while rather than block or lose the round
            self.st.sync_st.at = now_f() + 40.0;
            self.st.sync_st.pending = true;
            return;
        };
        self.st.sync_st.rx = Some((sent, job));
        self.st.sync_st.pending = false;
    }

    /// Stop the running sync round (it stops before its next file or page; nothing is committed).
    #[cfg(not(target_os = "android"))]
    pub(crate) fn cancel_sync(&mut self) {
        if let Some((_, job)) = &self.st.sync_st.rx {
            job.cancel();
        }
    }

    /// A round failed: keep the message, and wait longer after each failure in a row (one that
    /// needs the person, like a refused password or a full server, waits 15 min).
    fn sync_failed(&mut self, e: sync::SyncError) {
        self.st.sync_st.fails = self.st.sync_st.fails.saturating_add(1);
        self.st.sync_st.retry_at = Some(now_f() + sync::next_try_secs(self.st.sync_st.fails, e.kind));
        self.st.sync_st.kind = Some(e.kind);
        self.st.sync_st.err = e.msg;
        self.st.sync_st.pending = true;
        self.st.sync_st.health = None;
    }

    pub(crate) fn poll_sync(&mut self) {
        self.poll_maint();
        let Some((_, job)) = &self.st.sync_st.rx else {
            return;
        };
        let r = match job.poll() {
            jobs::JobPoll::Pending => return,
            jobs::JobPoll::Done(r) => r,
            jobs::JobPoll::Failed(jobs::JobError::Cancelled) => Err(sync::SyncError::from(sync::CANCELLED)),
            jobs::JobPoll::Failed(_) => Err(sync::SyncError::new(sync::ErrKind::Other, tr("Sync stopped unexpectedly — trying again shortly."))),
        };
        let Some((sent, _)) = self.st.sync_st.rx.take() else {
            return;
        };
        if matches!(&r, Err(e) if sync::is_cancelled(&e.msg)) {
            // stopped on purpose: no error to show, and the notes still count as unsynced
            self.st.sync_st.pending = true;
            return;
        }
        match r {
            Ok(sync::Outcome::AskFirst { pages }) => self.st.modals.push(ActiveModal::SyncAsk { pages }),
            Ok(sync::Outcome::Synced { store, down, base, problem, changed, conflicts, .. }) => {
                let touched = self.st.dirty || self.st.sync_st.saves != self.st.sync_st.sync_saves;
                let current = touched.then(|| self.sealed().unwrap_or_else(|| self.store.clone()));
                let meanwhile = current.as_ref().is_some_and(|c| !sync::same(&sent, c));
                let merged = match &current {
                    Some(c) if meanwhile => sync::merge(&sent, c, &store),
                    _ => Ok(store),
                };
                match merged {
                    Ok(m) => {
                        let differs = match &current {
                            Some(c) if meanwhile => !sync::same(&m, c),
                            _ => changed,
                        };
                        if differs {
                            let open =
                                self.store.notebooks.get(self.nb).and_then(|n| n.sections.get(self.sec)).and_then(|s| s.pages.get(self.pg)).map(|p| p.id);
                            let before = storage::all_page_ids(&self.store);
                            let old_secs: HashMap<u64, bool> =
                                self.store.notebooks.iter().flat_map(|n| &n.sections).map(|s| (s.id, s.lock.is_some())).collect();
                            self.store = self.reopen(m);
                            let gone: Vec<u64> = before.difference(&storage::all_page_ids(&self.store)).copied().collect();
                            if !gone.is_empty() {
                                if self.st.persist {
                                    for p in &gone {
                                        let _ = std::fs::remove_file(data_dir().join("history").join(format!("{p}.jsonl")));
                                    }
                                }
                                self.st.index.forget(&gone, self.st.persist);
                            }
                            let secs: Vec<&Section> = self.store.notebooks.iter().flat_map(|n| &n.sections).collect();
                            if self.st.persist {
                                for s in secs.iter().filter(|s| s.sealed() && old_secs.get(&s.id) == Some(&false)) {
                                    locks::lock_in_backups(&data_dir(), s);
                                }
                            }
                            let rescued: Vec<String> = secs
                                .iter()
                                .filter(|s| s.lock.is_none() && !old_secs.contains_key(&s.id) && s.name.ends_with("(other device)"))
                                .map(|s| s.name.clone())
                                .collect();
                            self.st.full_save = true;
                            self.st.undo.clear();
                            self.st.redo.clear();
                            self.st.cache.derived_dirty = true;
                            match open.and_then(|id| self.locate(id)) {
                                Some((a, b, c)) => (self.nb, self.sec, self.pg) = (a, b, c),
                                None => self.clamp(),
                            }
                            self.save_now();
                            self.st.say(if down > 0 {
                                tf!("Synced changes from your other devices ({down} file(s)).", down = down)
                            } else {
                                "Synced changes from your other devices.".into()
                            });
                            if let Some(name) = rescued.first() {
                                self.st.say(tf!("A section was locked on another device while you wrote in it here. Those pages are in “{name}”: unlock the section and move them back in.", name = name));
                            }
                        }
                        if conflicts > 0 {
                            self.st.warn(tf!(
                                "{n} change(s) were made on two devices at once. Both versions are kept: a page as “… (other device)” (open Sync conflicts in the sidebar to compare them and keep one), a paragraph, stroke or page title twice on its page (the other title as a heading at the bottom, on a flashcard deck as a card at the end).",
                                n = conflicts
                            ));
                        }
                        self.st.sync_st.pending = meanwhile;
                        self.st.sync_st.ok = now_secs();
                        self.st.sync_st.err.clear();
                        self.st.sync_st.kind = None;
                        self.st.sync_st.fails = 0;
                        self.st.sync_st.retry_at = None;
                        self.st.sync_st.health = None;
                        if self.st.dirty {
                            self.save_now();
                            self.st.sync_st.pending = meanwhile;
                        }
                        if !self.st.dirty && self.st.persist {
                            if let Err(e) = base.commit(&data_dir()) {
                                self.st.sync_st.err = e;
                            }
                        }
                        if let Some(p) = problem {
                            self.st.warn(p.to_string());
                        }
                    }
                    Err(e) => {
                        self.st.sync_st.err = e;
                        self.st.sync_st.pending = true;
                    }
                }
            }
            Err(e) => self.sync_failed(e),
        }
    }
}
