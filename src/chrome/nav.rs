//! Navigation sidebars: notebook switcher, sections list, and pages list.

use super::{danger_color, focus_ring, format_date, nav_item, one_line, DragPage};
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align2, FontId, Rect, RichText, Sense};

impl NotesApp {
    pub(super) fn take_pending_delete(&mut self) {
        if let Some(id) = self.st.nav.pending_delete.take() {
            self.delete(id);
        }
    }

    pub(super) fn notebook_switcher(&mut self, ui: &mut egui::Ui, compact: bool) {
        let n = &self.store.notebooks[self.nb];
        let (id, name, color) = (n.id, n.name.clone(), c3(n.color));
        if self
            .st
            .nav
            .rename
            .as_ref()
            .is_some_and(|r| r.0 == 0 && r.1 == id)
        {
            nav_item(ui, &mut self.st, 0, id, &name, None, true, 0, None);
            return;
        }
        let (rect, r) = ui.allocate_exact_size(
            Vec2::new(
                if compact { 44.0 } else { ui.available_width() },
                if compact { 44.0 } else { 40.0 },
            ),
            Sense::click(),
        );
        let v = ui.visuals();
        ui.painter().rect_filled(
            rect,
            if compact { 12.0 } else { 10.0 },
            if r.hovered() {
                v.widgets.hovered.weak_bg_fill
            } else if compact {
                Color32::TRANSPARENT
            } else {
                v.extreme_bg_color
            },
        );
        if !compact {
            ui.painter().rect_stroke(
                rect,
                10.0,
                v.widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        let badge = if compact {
            Rect::from_center_size(rect.center(), Vec2::splat(30.0))
        } else {
            Rect::from_min_size(rect.min + Vec2::new(8.0, 8.0), Vec2::splat(24.0))
        };
        ui.painter().rect_filled(badge, 7.0, color);
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            name.chars()
                .next()
                .unwrap_or('N')
                .to_uppercase()
                .to_string(),
            FontId::proportional(if compact { 16.0 } else { 14.0 }),
            Color32::WHITE,
        );
        if !compact {
            let p = ui.painter_at(rect.shrink(2.0));
            // Ellipsize notebook title cleanly so it never overlaps the right-aligned chevron.
            let text_left = badge.right() + 8.0;
            let text_w = (rect.right() - 24.0 - text_left).max(16.0);
            let g = one_line(
                &p,
                &name,
                FontId::proportional(14.5),
                v.strong_text_color(),
                text_w,
            );
            p.galley(
                Pos2::new(text_left, rect.center().y - g.size().y / 2.0),
                g,
                v.strong_text_color(),
            );
            p.text(
                Pos2::new(rect.right() - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                icons::CARET_DOWN,
                FontId::proportional(12.0),
                v.weak_text_color(),
            );
        }
        focus_ring(ui, &r, rect, 10.0);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &name));
        if r.double_clicked() {
            self.st.nav.rename = Some((0, id, name.clone()));
        }
        let r = r.tip("Switch notebook");
        let mut pick = None;
        let mut action = 0;
        let cur_color = self.store.notebooks[self.nb].color;
        egui::Popup::menu(&r).show(|ui| {
            // Fix exact width so nav_item's available_width() never stretches the dropdown to ~600 px.
            ui.set_width(236.0);
            ui.label(RichText::new(tr("NOTEBOOKS")).size(10.5).weak());
            for (i, n) in self.store.notebooks.iter().enumerate() {
                let r = nav_item(
                    ui,
                    &mut self.st,
                    3,
                    n.id,
                    &n.name,
                    Some(c3(n.color)),
                    i == self.nb,
                    0,
                    None,
                );
                if r.clicked() {
                    pick = Some(i);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr("+  New notebook")).clicked() {
                action = 1;
                ui.close();
            }
            if ui
                .button(ti(icons::PENCIL, "Rename this notebook"))
                .clicked()
            {
                action = 2;
                ui.close();
            }
            if ui.button(ti(icons::TRASH, "Recently deleted")).clicked() {
                action = 3;
                ui.close();
            }
            ui.horizontal(|ui| {
                for c in PALETTE {
                    let (rect, cr) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                    ui.painter().rect_filled(rect.shrink(1.0), 4.0, c3(c));
                    if cur_color == c {
                        ui.painter().rect_stroke(
                            rect,
                            5.0,
                            EStroke::new(2.0, ui.visuals().strong_text_color()),
                            egui::StrokeKind::Outside,
                        );
                    }
                    if cr.clicked() {
                        action = 10 + PALETTE.iter().position(|x| *x == c).unwrap_or(0);
                        ui.close();
                    }
                }
            });
            if self.nb > 0 && ui.button(tr("Move up")).clicked() {
                action = 5;
                ui.close();
            }
            if self.nb + 1 < self.store.notebooks.len() && ui.button(tr("Move down")).clicked() {
                action = 6;
                ui.close();
            }
            if self.store.notebooks.len() > 1
                && ui
                    .button(RichText::new(tr("Delete this notebook")).color(danger_color(ui)))
                    .clicked()
            {
                action = 4;
                ui.close();
            }
        });
        if let Some(i) = pick {
            self.open_section(i, 0);
        }
        match action {
            1 => {
                let c = PALETTE[self.store.notebooks.len() % PALETTE.len()];
                let n = Notebook {
                    id: new_id(),
                    name: tr("New notebook").into(),
                    color: c,
                    sections: vec![],
                };
                self.st.nav.rename = Some((0, n.id, n.name.clone()));
                self.store.notebooks.push(n);
                self.go_to(self.store.notebooks.len() - 1, 0, 0);
            }
            2 => self.st.nav.rename = Some((0, id, name)),
            3 => self.st.modals.push(ActiveModal::Trash),
            4 => self.delete(id),
            5 | 6 => {
                let (a, b) = if action == 5 {
                    (self.nb, self.nb - 1)
                } else {
                    (self.nb, self.nb + 1)
                };
                self.store.notebooks.swap(a, b);
                self.nb = b;
                self.st.dirty = true;
            }
            c if c >= 10 => {
                self.store.notebooks[self.nb].color = PALETTE[(c - 10).min(PALETTE.len() - 1)];
                self.st.dirty = true;
            }
            _ => {}
        }
    }

    pub(super) fn add_section(&mut self) {
        let nb = &mut self.store.notebooks[self.nb];
        let c = PALETTE[(nb.sections.len() + 1) % PALETTE.len()];
        let s = Section {
            id: new_id(),
            name: tr("New section").into(),
            color: c,
            pages: vec![],
            lock: None,
            locked_files: vec![],
        };
        self.st.nav.rename = Some((0, s.id, s.name.clone()));
        nb.sections.push(s);
        let (n, i) = (self.nb, nb.sections.len() - 1);
        self.go_to(n, i, 0);
    }

    pub(super) fn page_list(&mut self, ui: &mut egui::Ui) {
        let targets: Vec<(u64, String)> = self
            .store
            .notebooks
            .iter()
            .flat_map(|n| {
                n.sections
                    .iter()
                    .filter(|s| !s.sealed())
                    .map(move |s| (s.id, format!("{} › {}", n.name, s.name)))
            })
            .collect();
        let (nb, sec) = (self.nb, self.sec);
        let sec_id = self.store.notebooks[nb].sections[sec].id;
        let mut drop_to: Option<(usize, usize)> = None;
        let mut clicked = None;
        let mut act: Option<(usize, u8)> = None;
        let mut move_to = None;
        egui::ScrollArea::vertical()
            .id_salt("pages-scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let section = &self.store.notebooks[nb].sections[sec];
                let n = section.pages.len();
                for (i, p) in section.pages.iter().enumerate() {
                    let title = if p.title.trim().is_empty() {
                        tr("Untitled page")
                    } else {
                        &p.title
                    };
                    let first = p
                        .blocks
                        .iter()
                        .filter(|b| {
                            matches!(
                                &b.kind,
                                Kind::Text { heading: 0, .. } | Kind::Checklist { .. }
                            )
                        })
                        .min_by(|a, b| a.pos[1].total_cmp(&b.pos[1]));
                    let preview = first
                        .map(|b| b.kind.summary().replace(['*', '=', '$', '`'], ""))
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| format_date(p.created, false));
                    let preview = if p.kind == PageKind::Deck {
                        let now = now_secs();
                        let (due, new) = p.deck().iter().fold((0, 0), |(d, n), c| {
                            match self.store.study.get(&c.key) {
                                None => (d, n + 1),
                                Some(s) if s.due <= now => (d + 1, n),
                                _ => (d, n),
                            }
                        });
                        if due + new > 0 {
                            tfi!(
                                icons::CARDS,
                                "{due} due · {new} new · {n} cards",
                                due = due,
                                new = new,
                                n = p.cards.len()
                            )
                        } else {
                            tfi!(icons::CARDS, "Flashcards · {n} cards", n = p.cards.len())
                        }
                    } else if p.kind == PageKind::Locked {
                        tr("Encrypted").to_string()
                    } else {
                        preview
                    };
                    let sub = Some(if preview.chars().count() > 48 {
                        format!("{}…", preview.chars().take(48).collect::<String>())
                    } else {
                        preview
                    });
                    let r = nav_item(
                        ui,
                        &mut self.st,
                        2,
                        p.id,
                        title,
                        None,
                        i == self.pg,
                        p.level,
                        sub,
                    );
                    if r.clicked() {
                        clicked = Some(i);
                    }
                    if i == self.pg && self.st.nav.reveal {
                        r.scroll_to_me(None);
                        self.st.nav.reveal = false;
                    }
                    if self.st.canvas.input == Input::Mouse
                        && p.kind != PageKind::Locked
                        && self.st.nav.rename.is_none()
                    {
                        let d = r.interact(Sense::drag());
                        d.dnd_set_drag_payload(DragPage(sec_id, i));
                        let last = |from: usize| i + 1 == n && from < i;
                        if let Some(x) = d
                            .dnd_hover_payload::<DragPage>()
                            .filter(|x| x.0 == sec_id && x.1 != i)
                        {
                            ui.painter().hline(
                                r.rect.x_range(),
                                if last(x.1) {
                                    r.rect.bottom()
                                } else {
                                    r.rect.top()
                                },
                                EStroke::new(2.0, accent(ui)),
                            );
                        }
                        if let Some(x) = d.dnd_release_payload::<DragPage>() {
                            if x.0 == sec_id && x.1 != i {
                                drop_to = Some((x.1, if last(x.1) { n } else { i }));
                            }
                        }
                    }
                    if p.kind == PageKind::Locked {
                        continue;
                    }
                    r.context_menu(|ui| {
                        if ui.button(tr("Rename")).clicked() {
                            self.st.nav.rename = Some((2, p.id, title.to_string()));
                            ui.close();
                        }
                        if ui.button(tr("Duplicate")).clicked() {
                            act = Some((i, 4));
                            ui.close();
                        }
                        if ui
                            .button(tr(if p.level == 0 {
                                "Make subpage"
                            } else {
                                "Promote to page"
                            }))
                            .clicked()
                        {
                            act = Some((i, 1));
                            ui.close();
                        }
                        if i > 0 && ui.button(tr("Move up")).clicked() {
                            act = Some((i, 2));
                            ui.close();
                        }
                        if i + 1 < n && ui.button(tr("Move down")).clicked() {
                            act = Some((i, 3));
                            ui.close();
                        }
                        ui.menu_button(tr("Move to section"), |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(300.0)
                                .show(ui, |ui| {
                                    for (id, label) in &targets {
                                        if *id != section.id && ui.button(label).clicked() {
                                            move_to = Some((i, *id));
                                            ui.close();
                                        }
                                    }
                                });
                        });
                        if ui.button(tr("Copy as Markdown")).clicked() {
                            act = Some((i, 5));
                            ui.close();
                        }
                        if ui
                            .button(tr("Copy link"))
                            .tip("Copies [[the page's name]], to paste into another page")
                            .clicked()
                        {
                            ui.ctx().copy_text(format!("[[{title}]]"));
                            ui.close();
                        }
                        let fav = self.st.p.favorites.contains(&p.id);
                        if ui
                            .button(tr(if fav {
                                "Remove from favourites"
                            } else {
                                "Add to favourites"
                            }))
                            .clicked()
                        {
                            act = Some((i, 6));
                            ui.close();
                        }
                        if ui.button(tr("Page history…")).clicked() {
                            act = Some((i, 7));
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button(RichText::new(tr("Delete page")).color(danger_color(ui)))
                            .clicked()
                        {
                            self.st.nav.pending_delete = Some(p.id);
                            ui.close();
                        }
                    });
                }
            });
        let pages = &mut self.store.notebooks[nb].sections[sec].pages;
        match act {
            Some((i, 1)) => {
                pages[i].level = if pages[i].level == 0 { 1 } else { 0 };
                self.st.dirty = true;
            }
            Some((i, 2)) => {
                pages.swap(i, i - 1);
                if self.pg == i {
                    self.pg -= 1
                } else if self.pg == i - 1 {
                    self.pg += 1
                }
                self.st.dirty = true;
            }
            Some((i, 3)) => {
                pages.swap(i, i + 1);
                if self.pg == i {
                    self.pg += 1
                } else if self.pg == i + 1 {
                    self.pg -= 1
                }
                self.st.dirty = true;
            }
            Some((i, 4)) => self.duplicate_page(nb, sec, i),
            Some((i, 5)) => {
                let md = pages[i].plain_text();
                ui.ctx().copy_text(md);
                self.st.say("Copied as Markdown.");
            }
            Some((i, 6)) => {
                let id = pages[i].id;
                if self.st.p.favorites.contains(&id) {
                    self.st.p.favorites.retain(|f| *f != id);
                } else {
                    self.st.p.favorites.push(id);
                }
                self.st.dirty = true;
            }
            Some((i, 7)) => {
                self.go_to(nb, sec, i);
                self.show_history();
            }
            _ => {}
        }
        if let Some((from, to)) =
            drop_to.filter(|(f, _)| *f < self.store.notebooks[nb].sections[sec].pages.len())
        {
            let pages = &mut self.store.notebooks[nb].sections[sec].pages;
            let open = pages.get(self.pg).map(|p| p.id);
            crate::model::move_pages(pages, from, to);
            if let Some(id) = open {
                if let Some(k) = pages.iter().position(|p| p.id == id) {
                    self.pg = k;
                }
            }
            self.st.dirty = true;
        }
        if let Some((i, to)) = move_to {
            let p = self.store.notebooks[nb].sections[sec].pages.remove(i);
            let title = p.title.clone();
            let pid = p.id;
            if let Some(s) = self
                .store
                .notebooks
                .iter_mut()
                .flat_map(|n| n.sections.iter_mut())
                .find(|s| s.id == to)
            {
                if s.lock.is_some() {
                    let _ = std::fs::remove_file(
                        data_dir().join("history").join(format!("{pid}.jsonl")),
                    );
                    let _ =
                        std::fs::remove_file(data_dir().join("pages").join(format!("{pid}.json")));
                    self.st.index.forget(&[pid], self.st.persist);
                }
                s.pages.push(p);
            }
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
            self.st.say(tf!("Moved “{title}”.", title = title));
            self.clamp();
        }
        if let Some(i) = clicked {
            self.go_to(nb, sec, i);
        }
    }
}
