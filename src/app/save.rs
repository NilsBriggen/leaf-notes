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
        if let Some(id) = self
            .store
            .notebooks
            .get(self.nb)
            .and_then(|n| n.sections.get(self.sec))
            .and_then(|s| s.pages.get(self.pg))
            .map(|p| p.id)
        {
            self.st.p.last_id = id;
        }
        let keep: Vec<u64> = std::iter::once(self.st.p.last_id)
            .chain(self.st.p.recent.iter().copied())
            .take(20)
            .collect();
        self.st.p.views = keep
            .iter()
            .filter_map(|id| {
                let v = self.st.canvas.views.get(id)?;
                Some((
                    *id,
                    [
                        v.min.x,
                        v.min.y,
                        v.width(),
                        v.height(),
                        self.st.canvas.scales.get(id).copied().unwrap_or(1.0),
                    ],
                ))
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
        let backup_name = (self.st.p.auto_backup
            && now_secs().saturating_sub(self.st.p.last_backup) > 86_400)
            .then(|| chrome::day_name(now_secs()));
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
        if self.st.sync_st.rx.is_some() || !self.st.persist || !self.st.sync_st.settings.on() {
            return;
        }
        let sent = self.sealed().unwrap_or_else(|| self.store.clone());
        self.st.sync_st.sync_saves = self.st.sync_st.saves;
        let (cfg, local, home) = (self.st.sync_st.settings.clone(), sent.clone(), data_dir());
        let job = bg_handle(jobs::Lane::Io, jobs::Priority::Normal, move |cancel| {
            sync::run_cancellable(&cfg, &home, &local, first, false, cancel)
        });
        self.st.sync_st.at = now_f();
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
    pub(crate) fn cancel_sync(&mut self) {
        if let Some((_, job)) = &self.st.sync_st.rx {
            job.cancel();
        }
    }

    pub(crate) fn poll_sync(&mut self) {
        let Some((_, job)) = &self.st.sync_st.rx else {
            return;
        };
        let r = match job.poll() {
            jobs::JobPoll::Pending => return,
            jobs::JobPoll::Done(r) => r,
            jobs::JobPoll::Failed(jobs::JobError::Cancelled) => Err(sync::CANCELLED.to_string()),
            jobs::JobPoll::Failed(_) => {
                Err(tr("Sync stopped unexpectedly — trying again shortly.").into())
            }
        };
        let Some((sent, _)) = self.st.sync_st.rx.take() else {
            return;
        };
        if matches!(&r, Err(e) if sync::is_cancelled(e)) {
            // stopped on purpose: no error to show, and the notes still count as unsynced
            self.st.sync_st.pending = true;
            return;
        }
        match r {
            Ok(sync::Outcome::AskFirst { pages }) => {
                self.st.modals.push(ActiveModal::SyncAsk { pages })
            }
            Ok(sync::Outcome::Synced {
                store,
                down,
                base,
                problem,
                changed,
                ..
            }) => {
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
                            let open = self
                                .store
                                .notebooks
                                .get(self.nb)
                                .and_then(|n| n.sections.get(self.sec))
                                .and_then(|s| s.pages.get(self.pg))
                                .map(|p| p.id);
                            let before = storage::all_page_ids(&self.store);
                            let old_secs: HashMap<u64, bool> = self
                                .store
                                .notebooks
                                .iter()
                                .flat_map(|n| &n.sections)
                                .map(|s| (s.id, s.lock.is_some()))
                                .collect();
                            self.store = self.reopen(m);
                            let gone: Vec<u64> = before
                                .difference(&storage::all_page_ids(&self.store))
                                .copied()
                                .collect();
                            if !gone.is_empty() {
                                if self.st.persist {
                                    for p in &gone {
                                        let _ = std::fs::remove_file(
                                            data_dir().join("history").join(format!("{p}.jsonl")),
                                        );
                                    }
                                }
                                self.st.index.forget(&gone, self.st.persist);
                            }
                            let secs: Vec<&Section> = self
                                .store
                                .notebooks
                                .iter()
                                .flat_map(|n| &n.sections)
                                .collect();
                            if self.st.persist {
                                for s in secs
                                    .iter()
                                    .filter(|s| s.sealed() && old_secs.get(&s.id) == Some(&false))
                                {
                                    locks::lock_in_backups(&data_dir(), s);
                                }
                            }
                            let rescued: Vec<String> = secs
                                .iter()
                                .filter(|s| {
                                    s.lock.is_none()
                                        && !old_secs.contains_key(&s.id)
                                        && s.name.ends_with("(other device)")
                                })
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
                                tf!(
                                    "Synced changes from your other devices ({down} file(s)).",
                                    down = down
                                )
                            } else {
                                "Synced changes from your other devices.".into()
                            });
                            if let Some(name) = rescued.first() {
                                self.st.say(tf!("A section was locked on another device while you wrote in it here. Those pages are in “{name}”: unlock the section and move them back in.", name = name));
                            }
                        }
                        self.st.sync_st.pending = meanwhile;
                        self.st.sync_st.ok = now_secs();
                        self.st.sync_st.err.clear();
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
                            self.st.say(format!("⚠ {p}"));
                        }
                    }
                    Err(e) => {
                        self.st.sync_st.err = e;
                        self.st.sync_st.pending = true;
                    }
                }
            }
            Err(e) => {
                self.st.sync_st.err = e;
                self.st.sync_st.pending = true;
                self.st.sync_st.at = now_f() + 40.0;
            }
        }
    }
}
