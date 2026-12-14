//! Pages: moving around, renaming, deleting, restoring, duplicating, new pages.
use crate::*;

impl NotesApp {
    pub(crate) fn clamp(&mut self) {
        let s = &mut self.store;
        if s.notebooks.is_empty() {
            s.notebooks.push(Notebook {
                id: new_id(),
                name: "My Notebook".into(),
                color: PALETTE[0],
                sections: vec![],
            });
        }
        self.nb = self.nb.min(s.notebooks.len() - 1);
        let nb = &mut s.notebooks[self.nb];
        if nb.sections.is_empty() {
            nb.sections.push(Section {
                id: new_id(),
                name: "Quick Notes".into(),
                color: PALETTE[1],
                pages: vec![],
                lock: None,
                locked_files: vec![],
            });
        }
        self.sec = self.sec.min(nb.sections.len() - 1);
        let sec = &mut nb.sections[self.sec];
        if sec.pages.is_empty() {
            sec.pages.push(Page::new("Untitled page"));
        }
        self.pg = self.pg.min(sec.pages.len() - 1);
    }

    pub(crate) fn page(&mut self) -> &mut Page {
        self.clamp();
        &mut self.store.notebooks[self.nb].sections[self.sec].pages[self.pg]
    }

    pub(crate) fn section(&mut self) -> &mut Section {
        self.clamp();
        &mut self.store.notebooks[self.nb].sections[self.sec]
    }

    pub(crate) fn find_page(&mut self, id: u64) -> Option<&mut Page> {
        self.store
            .notebooks
            .iter_mut()
            .flat_map(|n| n.sections.iter_mut())
            .flat_map(|s| s.pages.iter_mut())
            .find(|p| p.id == id)
    }

    pub(crate) fn go_to(&mut self, nb: usize, sec: usize, pg: usize) {
        if self.st.dirty {
            self.st.full_save = true;
        }
        let id_at = |s: &Self, a: usize, b: usize, c: usize| {
            s.store
                .notebooks
                .get(a)
                .and_then(|n| n.sections.get(b))
                .and_then(|x| x.pages.get(c))
                .map(|p| p.id)
        };
        if let (Some(from), Some(to)) = (
            id_at(self, self.nb, self.sec, self.pg),
            id_at(self, nb, sec, pg),
        ) {
            if from != to && !self.st.nav.navigating {
                self.st.nav.nav_back.push(from);
                if self.st.nav.nav_back.len() > 50 {
                    self.st.nav.nav_back.remove(0);
                }
                self.st.nav.nav_fwd.clear();
            }
        }
        if self.st.nav.narrow {
            self.st.p.show_nav = false;
        }
        (self.nb, self.sec, self.pg) = (nb, sec, pg);
        self.clamp();
        self.st.nav.reveal = true;
        if let Some((sid, id)) = self
            .store
            .notebooks
            .get(nb)
            .and_then(|n| n.sections.get(sec))
            .and_then(|s| s.pages.get(pg).map(|p| (s.id, p.id)))
        {
            self.st.p.last_page.insert(sid, id);
            self.st.p.recent.retain(|r| *r != id);
            self.st.p.recent.insert(0, id);
            self.st.p.recent.truncate(15);
        }
        self.st.canvas.popup = None;
        if self
            .st
            .jobs
            .ai_log
            .last()
            .is_some_and(|(_, t)| !t.starts_with("———"))
        {
            let title = self
                .store
                .notebooks
                .get(nb)
                .and_then(|n| n.sections.get(sec))
                .and_then(|s| s.pages.get(pg))
                .map(|p| p.title.clone())
                .unwrap_or_default();
            self.st.jobs.ai_log.push((
                true,
                format!(
                    "——— {} ———",
                    if title.trim().is_empty() {
                        tr("Untitled page").to_string()
                    } else {
                        title
                    }
                ),
            ));
        }
        // Keep audio player playing across page switches (controlled via the global mini-player bar).
        self.st.audio.fade_after = None;
        self.st.clear_selection();
        self.st.canvas.editing = None;
        self.st.canvas.last_text = None;
        self.st.cache.derived_dirty = true;
        self.st.dirty = true;
    }

    pub(crate) fn go_back(&mut self, back: bool) {
        let here = self.page().id;
        loop {
            let popped = if back {
                self.st.nav.nav_back.pop()
            } else {
                self.st.nav.nav_fwd.pop()
            };
            let Some(id) = popped else { return };
            let Some((a, b, c)) = self.locate(id) else {
                continue;
            };
            if back {
                self.st.nav.nav_fwd.push(here)
            } else {
                self.st.nav.nav_back.push(here)
            }
            self.st.nav.navigating = true;
            self.go_to(a, b, c);
            self.st.nav.navigating = false;
            return;
        }
    }

    pub(crate) fn open_section(&mut self, nb: usize, sec: usize) {
        let pg = self
            .store
            .notebooks
            .get(nb)
            .and_then(|n| n.sections.get(sec))
            .and_then(|s| {
                let id = self.st.p.last_page.get(&s.id)?;
                s.pages.iter().position(|p| p.id == *id)
            })
            .unwrap_or(0);
        self.go_to(nb, sec, pg);
    }

    pub(crate) fn locate(&self, id: u64) -> Option<(usize, usize, usize)> {
        self.store.notebooks.iter().enumerate().find_map(|(a, n)| {
            n.sections
                .iter()
                .enumerate()
                .find_map(|(b, s)| s.pages.iter().position(|p| p.id == id).map(|c| (a, b, c)))
        })
    }

    pub(crate) fn open_title(&mut self, title: &str) {
        if title.trim().is_empty() {
            return;
        }
        let t = title.trim().to_lowercase();
        let hit = self
            .store
            .notebooks
            .iter()
            .flat_map(|n| n.sections.iter())
            .flat_map(|s| s.pages.iter())
            .find(|p| p.title.trim().to_lowercase() == t)
            .map(|p| p.id);
        match hit.and_then(|id| self.locate(id)) {
            Some((a, b, c)) => self.go_to(a, b, c),
            None if !self.section_open_for_writing() => {}
            None => {
                let p = Page {
                    paper: self.st.p.new_paper,
                    ..Page::new(title.trim())
                };
                let sec = self.section();
                sec.pages.push(p);
                let at = sec.pages.len() - 1;
                let (nb, s) = (self.nb, self.sec);
                self.go_to(nb, s, at);
                self.st
                    .say(tf!("Created the page “{trim}”.", trim = title.trim()));
            }
        }
    }

    pub(crate) fn rename(&mut self, id: u64, name: String) {
        let old = self
            .store
            .notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
            .find(|p| p.id == id)
            .map(|p| p.title.clone());
        if let Some(old) = old.filter(|o| !o.trim().is_empty() && o.trim() != name.trim()) {
            let mut n = 0;
            for p in self
                .store
                .notebooks
                .iter_mut()
                .flat_map(|n| n.sections.iter_mut())
                .flat_map(|s| s.pages.iter_mut())
            {
                for b in &mut p.blocks {
                    match &mut b.kind {
                        Kind::Text { text, .. } => n += relink(text, &old, name.trim()),
                        Kind::Checklist { items } => {
                            for (_, t) in items {
                                n += relink(t, &old, name.trim());
                            }
                        }
                        _ => {}
                    }
                }
            }
            if n > 0 {
                self.st.say(tf!("Updated {n} link(s) to this page.", n = n));
            }
        }
        for n in &mut self.store.notebooks {
            if n.id == id {
                n.name = name;
                self.st.cache.derived_dirty = true;
                return;
            }
            for s in &mut n.sections {
                if s.id == id {
                    s.name = name;
                    self.st.cache.derived_dirty = true;
                    return;
                }
                for p in &mut s.pages {
                    if p.id == id {
                        p.title = name.clone();
                        if let Some((pid, t)) = &mut self.st.audio.player_page {
                            if *pid == id {
                                *t = name;
                            }
                        }
                        self.st.cache.derived_dirty = true;
                        return;
                    }
                }
            }
        }
    }

    pub(crate) fn delete(&mut self, id: u64) {
        let now = now_secs();
        let mut binned = vec![];
        if let Some(i) = self.store.notebooks.iter().position(|n| n.id == id) {
            let mut n = self.store.notebooks.remove(i);
            for s in &mut n.sections {
                self.close_for_bin(s);
            }
            binned.push(Trashed {
                label: tf!("Notebook “{name}”", name = n.name),
                deleted: now,
                item: TrashItem::Notebook(n),
                at: Some(i),
            });
        }
        let mut found = None;
        for (a, n) in self.store.notebooks.iter().enumerate() {
            if let Some(i) = n.sections.iter().position(|s| s.id == id) {
                found = Some((a, i, None));
            }
            for (b, s) in n.sections.iter().enumerate() {
                if let Some(i) = s
                    .pages
                    .iter()
                    .position(|p| p.id == id && p.kind != PageKind::Locked)
                {
                    found = Some((a, b, Some(i)));
                }
            }
        }
        match found {
            Some((a, i, None)) => {
                let mut s = self.store.notebooks[a].sections.remove(i);
                self.close_for_bin(&mut s);
                let n = &self.store.notebooks[a];
                binned.push(Trashed {
                    label: tf!("Section “{name}” from {nb}", name = s.name, nb = n.name),
                    deleted: now,
                    item: TrashItem::Section {
                        notebook: n.id,
                        section: s,
                    },
                    at: Some(i),
                });
            }
            Some((a, b, Some(i))) => {
                let p = self.store.notebooks[a].sections[b].pages.remove(i);
                let (n, s) = (
                    &self.store.notebooks[a],
                    &self.store.notebooks[a].sections[b],
                );
                let (nid, nname) = (n.id, n.name.clone());
                if s.lock.is_none() {
                    binned.push(Trashed {
                        label: tf!(
                            "Page “{title}” from {nb} › {sec}",
                            title = p.title,
                            nb = nname,
                            sec = s.name
                        ),
                        deleted: now,
                        item: TrashItem::Page {
                            notebook: nid,
                            section: s.id,
                            page: p,
                        },
                        at: Some(i),
                    });
                } else {
                    let from = s.clone_meta();
                    match self.sealed_page_for_bin(&from, p) {
                        Ok(section) => binned.push(Trashed {
                            label: tf!(
                                "A page from {nb} › {name} (locked)",
                                nb = nname,
                                name = from.name
                            ),
                            deleted: now,
                            item: TrashItem::Section {
                                notebook: nid,
                                section,
                            },
                            at: None,
                        }),
                        Err(p) => {
                            self.store.notebooks[a].sections[b].pages.insert(i, p);
                            self.st.say("Couldn't delete this page.");
                            return;
                        }
                    }
                }
            }
            None => {}
        }
        if !binned.is_empty() {
            self.st.nav.undo_delete = Some(now_f());
        }
        self.store.trash.extend(binned);
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        self.st.canvas.selected.clear();
        self.st
            .say("Moved to Recently deleted — restore it from the notebook menu.");
        self.clamp();
    }

    pub(crate) fn restore(&mut self, i: usize) {
        let t = self.store.trash.remove(i);
        let (nb, sec) = (self.nb, self.sec);
        fn put<T>(v: &mut Vec<T>, at: Option<usize>, x: T) {
            let i = at.unwrap_or(usize::MAX).min(v.len());
            v.insert(i, x);
        }
        match t.item {
            TrashItem::Notebook(n) => put(&mut self.store.notebooks, t.at, n),
            TrashItem::Section { notebook, section } => {
                match self.store.notebooks.iter_mut().find(|n| n.id == notebook) {
                    Some(n) => put(&mut n.sections, t.at, section),
                    None => self.store.notebooks[nb].sections.push(section),
                }
            }
            TrashItem::Page {
                notebook,
                section,
                page,
            } => {
                let here_ok = !self.store.notebooks[nb].sections[sec].sealed();
                let s = self
                    .store
                    .notebooks
                    .iter_mut()
                    .filter(|n| n.id == notebook)
                    .flat_map(|n| n.sections.iter_mut())
                    .find(|s| s.id == section && !s.sealed());
                match s {
                    Some(s) => put(&mut s.pages, t.at, page),
                    None if here_ok => self.store.notebooks[nb].sections[sec].pages.push(page),
                    None => {
                        self.store.trash.insert(
                            i,
                            Trashed {
                                label: t.label,
                                deleted: t.deleted,
                                item: TrashItem::Page {
                                    notebook,
                                    section,
                                    page,
                                },
                                at: t.at,
                            },
                        );
                        self.st.say("Unlock this section first.");
                        return;
                    }
                }
            }
        }
        sync::dedupe(&mut self.store);
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
        self.st.say(tf!("Restored {label}", label = t.label));
    }

    pub(crate) fn purge(&mut self, gone: Vec<Trashed>) {
        if self.st.persist {
            let pages = gone.iter().flat_map(|t| match &t.item {
                TrashItem::Page { page, .. } => vec![page.id],
                TrashItem::Section { section, .. } => section.pages.iter().map(|p| p.id).collect(),
                TrashItem::Notebook(n) => n
                    .sections
                    .iter()
                    .flat_map(|s| &s.pages)
                    .map(|p| p.id)
                    .collect(),
            });
            for id in pages {
                let _ =
                    std::fs::remove_file(data_dir().join("history").join(format!("{id}.jsonl")));
            }
            let rec_file = self.st.audio.recorder.as_ref().and_then(|(r, ..)| {
                r.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(String::from)
            });
            let store_snap = self.sealed().unwrap_or_else(|| self.store.clone());
            let dir = data_dir();
            bg(jobs::Lane::Compute, jobs::Priority::Low, move |cancel| {
                if !cancel.is_cancelled() {
                    storage::gc_local_files(&store_snap, &dir, rec_file.as_deref(), 60);
                }
            });
        }
        self.st.dirty = true;
        self.st.cache.derived_dirty = true;
    }

    pub(crate) fn duplicate_page(&mut self, nb: usize, sec: usize, pg: usize) {
        if self.store.notebooks[nb].sections[sec].sealed()
            || self.store.notebooks[nb].sections[sec].pages[pg].kind == PageKind::Locked
        {
            return;
        }
        let mut p = self.store.notebooks[nb].sections[sec].pages[pg].clone();
        p.id = new_id();
        p.title = tf!("{name} (copy)", name = p.title);
        for b in &mut p.blocks {
            b.id = new_id();
        }
        for s in &mut p.strokes {
            s.id = new_id();
        }
        for c in &mut p.cards {
            c.id = new_id();
        }
        for r in &mut p.recordings {
            r.id = new_id();
        }
        self.store.notebooks[nb].sections[sec]
            .pages
            .insert(pg + 1, p);
        self.go_to(nb, sec, pg + 1);
    }

    pub(crate) fn new_page(&mut self, paper: Option<Paper>) -> bool {
        if !self.section_open_for_writing() {
            return false;
        }
        let mut p = Page {
            paper: paper.unwrap_or(self.st.p.new_paper),
            ..Page::new("")
        };
        let pg = self.pg;
        let sec = self.section();
        let at = if pg < sec.pages.len() {
            p.level = sec.pages[pg].level;
            pg + 1
        } else {
            sec.pages.len()
        };
        sec.pages.insert(at, p);
        let (nb, s) = (self.nb, self.sec);
        self.go_to(nb, s, at);
        self.st.nav.focus_id = Some(egui::Id::unique("page-title"));
        self.st.canvas.tool = Tool::Type;
        true
    }

    pub(crate) fn new_page_template(&mut self, which: usize) {
        let (title, paper, md) = TEMPLATES[which];
        if !self.new_page(Some(paper)) {
            return;
        }
        let p = page_from_markdown(tr(title), md, self.st.p.note_width);
        let page = self.page();
        page.blocks = p.blocks;
        page.title = format!("{} · {}", tr(title), chrome::short_date(now_secs()));
        self.st.nav.focus_id = None;
    }
}
