//! The panes of the capsule layout, under the two bars: the notebooks sidebar (232 dp) and the page list (276 dp),
//! both glass, with the paper to their right. One top edge, 12 dp gutters, 22 dp clear of the bottom edge.
//!
//! Names are never cut off with an ellipsis: a long one wraps onto a second line and the row grows. Counts of
//! zero are not shown. The open page has a 3 px accent bar down its left edge.

use super::capsules::{BOTTOM_CLEAR, GUTTER};
use super::rail::{section_dnd, section_menu, SecActs};
use super::{bold, capsule, danger_color, focus_ring, pal, Pal, CAP_H};
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align2, FontId, Rect, Sense};

/// Width of the notebooks sidebar.
pub(crate) const SIDEBAR_W: f32 = 232.0;
/// Width of the page list.
pub(crate) const PAGES_W: f32 = 276.0;
/// Inner padding of a pane's list.
const LIST_PAD: f32 = 6.0;

/// "Today · 09:14", "Yesterday · 18:02", or the date: when a page was made, for the page list.
pub(crate) fn when(secs: u64, now: u64) -> String {
    let off = |t: u64| super::local_offset(t);
    let day = |t: u64| (t as i64 + off(t)).div_euclid(86_400);
    let local = (secs as i64 + off(secs)).max(0) as u64;
    let time = format!("{:02}:{:02}", (local / 3600) % 24, (local / 60) % 60);
    match day(now) - day(secs) {
        0 => tf!("Today · {t}", t = time),
        1 => tf!("Yesterday · {t}", t = time),
        _ => super::short_date(secs),
    }
}

impl NotesApp {
    /// The sidebar and the page list, as left panels (the page takes what is left).
    /// Narrower than a tablet in landscape (portrait, a small window) the sidebar folds into the page list's title.
    pub(crate) fn panes(&mut self, ui: &mut egui::Ui) {
        let bottom = if self.st.p.toolbar_bottom { 0 } else { BOTTOM_CLEAR as i8 };
        let p = pal(ui);
        let narrow = ui.available_width() < SIDEBAR_W + PAGES_W + 620.0;
        if !narrow {
            egui::Panel::left("v2-sidebar").show_separator_line(false).resizable(false).exact_size(SIDEBAR_W + GUTTER).frame(egui::Frame::NONE).show(
                ui,
                |ui| {
                    capsule(ui, p.pane, 14).outer_margin(egui::Margin { left: GUTTER as i8, right: 0, top: 0, bottom }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        self.sidebar(ui);
                    });
                },
            );
            self.take_pending_delete();
            self.clamp();
        }
        egui::Panel::left("v2-pages").show_separator_line(false).resizable(false).exact_size(PAGES_W + GUTTER).frame(egui::Frame::NONE).show(ui, |ui| {
            capsule(ui, p.pane, 14).outer_margin(egui::Margin { left: GUTTER as i8, right: 0, top: 0, bottom }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(ui.available_height());
                if self.st.nav.tasks {
                    egui::Frame::new().inner_margin(10).show(ui, |ui| self.tasks_panel(ui));
                    return;
                }
                self.pages_pane(ui, narrow);
            });
        });
        self.take_pending_delete();
    }

    /// The pane's title row: 52 dp, a bold title and a + on the right.
    fn pane_head(ui: &mut egui::Ui, title: &str, tip: &str) -> egui::Response {
        let p = pal(ui);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
        let plus = Rect::from_center_size(Pos2::new(rect.right() - 4.0 - CAP_H / 2.0, rect.center().y), Vec2::splat(CAP_H));
        let g = ui.painter().layout(title.to_string(), bold(19.0), p.text, (plus.left() - rect.left() - 18.0).max(40.0));
        ui.painter().galley(Pos2::new(rect.left() + 18.0, rect.center().y - g.size().y / 2.0), g, p.text);
        let r = ui.interact(plus, ui.scope_id().with(("pane-plus", title)), Sense::click());
        if r.hovered() {
            ui.painter().circle_filled(plus.center(), CAP_H / 2.0 - 4.0, p.hover);
        }
        ui.painter().text(plus.center(), Align2::CENTER_CENTER, icons::PLUS, FontId::proportional(18.0), p.text);
        focus_ring(ui, &r, plus.shrink(4.0), CAP_H / 2.0);
        let label = tr(tip);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        r.tip(tip)
    }

    /// Notebooks with their sections, favourites, then All tasks and Recently deleted at the foot.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        if Self::pane_head(ui, tr("Notebooks"), "New notebook").clicked() {
            let c = PALETTE[self.store.notebooks.len() % PALETTE.len()];
            let n = Notebook { id: new_id(), name: tr("New notebook").into(), color: c, sections: vec![] };
            self.st.nav.rename = Some((0, n.id, n.name.clone()));
            self.store.notebooks.push(n);
            self.go_to(self.store.notebooks.len() - 1, 0, 0);
        }
        let foot_rows = 2.0;
        let foot_h = 1.0 + 2.0 * LIST_PAD + foot_rows * CAP_H + 2.0;
        let list_h = (ui.available_height() - foot_h).max(CAP_H);
        egui::ScrollArea::vertical().id_salt("v2-sidebar-scroll").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: LIST_PAD as i8, right: LIST_PAD as i8, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                self.notebook_tree(ui);
                self.sidebar_extras(ui);
            });
        });
        let gap = ui.available_height() - foot_h;
        if gap > 0.0 {
            ui.add_space(gap);
        }
        let p = pal(ui);
        let r = ui.cursor();
        ui.painter().hline(r.x_range(), r.top(), EStroke::new(1.0, p.hair));
        ui.add_space(1.0);
        egui::Frame::new().inner_margin(LIST_PAD as i8).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let open_tasks = self.st.cache.open_tasks_n;
            let r = side_row(ui, Row { icon: icons::CHECK_SQUARE, name: tr("All tasks"), count: open_tasks, selected: self.st.nav.tasks, ..Row::default() });
            if r.tip("Every open to-do from every notebook").clicked() {
                self.st.nav.tasks ^= true;
            }
            let r = side_row(ui, Row { icon: icons::TRASH, name: tr("Recently deleted"), selected: self.st.modals.has_trash(), ..Row::default() });
            if r.clicked() {
                self.st.modals.toggle(ActiveModal::Trash);
            }
        });
    }

    /// Every notebook, the open ones with their sections under them.
    fn notebook_tree(&mut self, ui: &mut egui::Ui) {
        let names: Vec<(u64, String)> = self.store.notebooks.iter().map(|n| (n.id, n.name.clone())).collect();
        let mut open: Option<(usize, usize)> = None;
        let mut fold: Option<u64> = None;
        let mut nb_act: Option<(usize, u8)> = None;
        let mut acts = SecActs::default();
        let mut add_section = false;
        let here = (self.nb, self.sec);
        for (ni, n) in self.store.notebooks.iter().enumerate() {
            let folded = self.st.nav.folded.contains(&n.id);
            if self.st.nav.rename.as_ref().is_some_and(|r| r.0 == 0 && r.1 == n.id) {
                super::nav_item(ui, &mut self.st, 0, n.id, &n.name, None, true, 0, None);
            } else {
                let r = side_row(
                    ui,
                    Row {
                        icon: icons::BOOK_CLOSED,
                        name: &n.name,
                        strong: true,
                        trailing: Some(if folded { icons::CARET_RIGHT } else { icons::CARET_DOWN }),
                        ..Row::default()
                    },
                );
                if r.clicked() {
                    fold = Some(n.id);
                }
                if r.double_clicked() {
                    self.st.nav.rename = Some((0, n.id, n.name.clone()));
                }
                r.context_menu(|ui| {
                    for (k, icon, label) in [(1u8, icons::PLUS, "New section"), (2, icons::PENCIL, "Rename this notebook")] {
                        if ui.button(ti(icon, label)).clicked() {
                            nb_act = Some((ni, k));
                            ui.close();
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (ci, c) in PALETTE.iter().enumerate() {
                            let (rect, cr) = ui.allocate_exact_size(Vec2::splat(crate::touch::tap(18.0)), Sense::click());
                            ui.painter().rect_filled(rect.shrink((rect.width() - 16.0) / 2.0), 4.0, c3(*c));
                            if n.color == *c {
                                ui.painter().rect_stroke(
                                    rect.shrink((rect.width() - 18.0) / 2.0),
                                    5.0,
                                    EStroke::new(2.0, ui.visuals().strong_text_color()),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            if cr.clicked() {
                                nb_act = Some((ni, 10 + ci as u8));
                                ui.close();
                            }
                        }
                    });
                    if ni > 0 && ui.button(tr("Move up")).clicked() {
                        nb_act = Some((ni, 5));
                        ui.close();
                    }
                    if ni + 1 < names.len() && ui.button(tr("Move down")).clicked() {
                        nb_act = Some((ni, 6));
                        ui.close();
                    }
                    if names.len() > 1 && ui.button(egui::RichText::new(tr("Delete this notebook")).color(danger_color(ui))).clicked() {
                        nb_act = Some((ni, 4));
                        ui.close();
                    }
                });
            }
            if folded {
                continue;
            }
            for (si, s) in n.sections.iter().enumerate() {
                if self.st.nav.rename.as_ref().is_some_and(|r| r.0 == 0 && r.1 == s.id) {
                    super::nav_item(ui, &mut self.st, 0, s.id, &s.name, None, true, 2, None);
                    continue;
                }
                let sealed = s.sealed();
                let r = side_row(
                    ui,
                    Row {
                        icon: if s.lock.is_some() { icons::LOCK } else { icons::PAGE },
                        icon_col: Some(c3(s.color)),
                        name: &s.name,
                        count: if sealed { 0 } else { s.pages.len() },
                        indent: true,
                        selected: (ni, si) == here,
                        ..Row::default()
                    },
                );
                if r.clicked() {
                    open = Some((ni, si));
                }
                if (ni, si) == here && self.st.nav.reveal {
                    r.scroll_to_me(None);
                }
                if r.double_clicked() {
                    self.st.nav.rename = Some((0, s.id, s.name.clone()));
                }
                // the menu and dropping a page in act on the open notebook's sections
                if ni == here.0 {
                    section_dnd(ui, &r, s, &mut acts);
                    section_menu(&mut self.st, n, &names, si, s, &r, &mut acts);
                }
            }
            if ni == here.0 {
                let r = side_row(ui, Row { icon: icons::PLUS, name: tr("New section"), indent: true, quiet: true, ..Row::default() });
                if r.clicked() {
                    add_section = true;
                }
            }
        }
        if let Some(id) = fold {
            if let Some(i) = self.st.nav.folded.iter().position(|f| *f == id) {
                self.st.nav.folded.remove(i);
            } else {
                self.st.nav.folded.push(id);
            }
        }
        if let Some((ni, si)) = open {
            // picking a section keeps the page list in view, even where picking a page puts it away
            let shown = self.st.p.show_nav;
            self.open_section(ni, si);
            self.st.p.show_nav = shown;
            self.st.nav.search.clear();
            self.st.nav.tag_filter = None;
        }
        if add_section {
            self.add_section();
        }
        self.apply_section_acts(acts);
        if let Some((ni, k)) = nb_act {
            self.notebook_action(ni, k);
        }
    }

    fn notebook_action(&mut self, ni: usize, k: u8) {
        let Some(id) = self.store.notebooks.get(ni).map(|n| n.id) else { return };
        match k {
            1 => {
                if ni != self.nb {
                    self.open_section(ni, 0);
                }
                self.add_section();
            }
            2 => self.st.nav.rename = Some((0, id, self.store.notebooks[ni].name.clone())),
            4 => self.delete(id),
            5 | 6 => {
                let to = if k == 5 { ni - 1 } else { ni + 1 };
                self.store.notebooks.swap(ni, to);
                if self.nb == ni {
                    self.nb = to;
                } else if self.nb == to {
                    self.nb = ni;
                }
                self.st.dirty = true;
            }
            c if c >= 10 => {
                self.store.notebooks[ni].color = PALETTE[(c as usize - 10).min(PALETTE.len() - 1)];
                self.st.dirty = true;
            }
            _ => {}
        }
    }

    /// Favourites and sync conflicts, under the notebooks (only when there are any).
    fn sidebar_extras(&mut self, ui: &mut egui::Ui) {
        let favs: Vec<(u64, String, (usize, usize, usize))> = self
            .st
            .p
            .favorites
            .iter()
            .filter_map(|id| {
                let at = self.locate(*id)?;
                let p = &self.store.notebooks[at.0].sections[at.1].pages[at.2];
                Some((p.id, if p.title.trim().is_empty() { tr("Untitled page").to_string() } else { p.title.clone() }, at))
            })
            .collect();
        if !favs.is_empty() {
            ui.add_space(10.0);
            let p = pal(ui);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(egui::RichText::new(tr("Favourites")).font(bold(12.5)).color(p.text2));
            });
            for (id, title, at) in favs {
                let cur = at == (self.nb, self.sec, self.pg);
                let r =
                    side_row(ui, Row { icon: icons::STAR_FILL, icon_col: Some(Color32::from_rgb(202, 138, 4)), name: &title, selected: cur, ..Row::default() });
                if r.clicked() {
                    self.go_to(at.0, at.1, at.2);
                }
                r.context_menu(|ui| {
                    if ui.button(tr("Remove from favourites")).clicked() {
                        self.st.p.favorites.retain(|f| *f != id);
                        self.st.dirty = true;
                        ui.close();
                    }
                });
            }
        }
        let conflict = self
            .store
            .notebooks
            .iter()
            .enumerate()
            .find_map(|(a, n)| n.sections.iter().enumerate().find_map(|(b, s)| s.pages.iter().position(|p| p.other_of.is_some()).map(|c| (a, b, c))));
        if let Some((a, b, c)) = conflict {
            ui.add_space(6.0);
            let r = side_row(ui, Row { icon: icons::WARNING, icon_col: Some(super::warn_color(ui)), name: tr("Sync conflicts"), ..Row::default() });
            if r.tip("Pages changed on two devices at once: open one to compare and keep a version").clicked() {
                self.go_to(a, b, c);
            }
        }
    }

    /// The pages of the open section; when the sidebar is folded away its title opens the notebooks.
    fn pages_pane(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let name = self.store.notebooks[self.nb].sections[self.sec].name.clone();
        let r = if narrow { self.section_switch(ui, &name) } else { Self::pane_head(ui, &name, "New page (Ctrl+N)") };
        if r.clicked() {
            self.new_page(None);
        }
        r.context_menu(|ui| {
            ui.set_min_width(220.0);
            self.insert_menu(ui);
        });
        egui::Frame::new().inner_margin(egui::Margin { left: LIST_PAD as i8, right: LIST_PAD as i8, top: 0, bottom: LIST_PAD as i8 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            self.page_list(ui);
        });
    }

    /// The page list's title when the sidebar is folded away: the section's name with a caret opens the notebooks
    /// (and All tasks, Recently deleted); the + on the right still makes a page. Returns the +.
    fn section_switch(&mut self, ui: &mut egui::Ui, name: &str) -> egui::Response {
        let p = pal(ui);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
        let plus = Rect::from_center_size(Pos2::new(rect.right() - 4.0 - CAP_H / 2.0, rect.center().y), Vec2::splat(CAP_H));
        let room = plus.left() - rect.left() - 18.0 - 26.0;
        let g = ui.painter().layout(name.to_string(), bold(19.0), p.text, room.max(40.0));
        let title = Rect::from_min_size(Pos2::new(rect.left() + 6.0, rect.top() + 2.0), Vec2::new(g.size().x + 12.0 + 26.0 + 12.0, 48.0));
        let r = ui.interact(title, ui.scope_id().with("section-switch"), Sense::click());
        if r.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r)) {
            ui.painter().rect_filled(title, 10.0, p.hover);
        }
        ui.painter().galley(Pos2::new(rect.left() + 18.0, rect.center().y - g.size().y / 2.0), g.clone(), p.text);
        ui.painter().text(
            Pos2::new(rect.left() + 18.0 + g.size().x + 14.0, rect.center().y),
            Align2::CENTER_CENTER,
            icons::CARET_DOWN,
            FontId::proportional(14.0),
            p.text2,
        );
        focus_ring(ui, &r, title, 10.0);
        let label = tf!("{name}: other notebooks and sections", name = name);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        egui::Popup::menu(&r).width(SIDEBAR_W + 20.0).show(|ui| {
            ui.set_min_width(SIDEBAR_W);
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.6).show(ui, |ui| {
                self.notebook_tree(ui);
            });
            ui.separator();
            let r = side_row(
                ui,
                Row { icon: icons::CHECK_SQUARE, name: tr("All tasks"), count: self.st.cache.open_tasks_n, selected: self.st.nav.tasks, ..Row::default() },
            );
            if r.clicked() {
                self.st.nav.tasks ^= true;
                ui.close();
            }
            if side_row(ui, Row { icon: icons::TRASH, name: tr("Recently deleted"), ..Row::default() }).clicked() {
                self.st.modals.toggle(ActiveModal::Trash);
                ui.close();
            }
        });
        let pr = ui.interact(plus, ui.scope_id().with("pane-plus-narrow"), Sense::click());
        if pr.hovered() {
            ui.painter().circle_filled(plus.center(), CAP_H / 2.0 - 4.0, p.hover);
        }
        ui.painter().text(plus.center(), Align2::CENTER_CENTER, icons::PLUS, FontId::proportional(18.0), p.text);
        focus_ring(ui, &pr, plus.shrink(4.0), CAP_H / 2.0);
        let l = tr("New page (Ctrl+N)");
        pr.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, l));
        pr.tip("New page (Ctrl+N)")
    }
}

/// What one sidebar row shows.
#[derive(Default)]
pub(super) struct Row<'a> {
    pub icon: &'a str,
    /// The icon's own colour (a section's colour); secondary text colour when none.
    pub icon_col: Option<Color32>,
    pub name: &'a str,
    /// A number on the right; nothing when it is 0.
    pub count: usize,
    /// A section under its notebook.
    pub indent: bool,
    /// A notebook: the name in bold.
    pub strong: bool,
    pub selected: bool,
    pub trailing: Option<&'a str>,
    /// An action row (New section): secondary text.
    pub quiet: bool,
}

/// A sidebar row: at least 48 dp high; a long name wraps onto more lines instead of being cut off.
pub(super) fn side_row(ui: &mut egui::Ui, row: Row) -> egui::Response {
    let p: Pal = pal(ui);
    let w = ui.available_width();
    let left = if row.indent { 44.0 } else { 12.0 };
    let count = (row.count > 0).then(|| row.count.to_string());
    let count_g = count.map(|c| ui.painter().layout_no_wrap(c, FontId::proportional(13.0), p.text2));
    let right_w = count_g.as_ref().map_or(0.0, |g| g.size().x + 10.0) + if row.trailing.is_some() { 26.0 } else { 0.0 };
    let text_x = left + 20.0 + 12.0;
    let room = (w - text_x - 12.0 - right_w).max(40.0);
    let font = if row.strong || row.selected { bold(15.0) } else { FontId::proportional(15.0) };
    let col = if row.quiet { p.text2 } else { p.text };
    let g = ui.painter().layout(row.name.to_string(), font, col, room);
    let h = (g.size().y + 22.0).max(CAP_H);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if row.selected {
        ui.painter().rect_filled(rect, 8.0, p.sel);
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 8.0, p.hover);
    }
    let icon_col = if row.selected { p.ink } else { row.icon_col.unwrap_or(p.text2) };
    let first_line = rect.top() + 11.0 + g.rows.first().map_or(g.size().y, |r| r.rect().height()) / 2.0;
    let cy = if g.rows.len() > 1 { first_line } else { rect.center().y };
    ui.painter().text(Pos2::new(rect.left() + left + 10.0, cy), Align2::CENTER_CENTER, row.icon, FontId::proportional(19.0), icon_col);
    ui.painter().galley(Pos2::new(rect.left() + text_x, rect.center().y - g.size().y / 2.0), g, col);
    let mut x = rect.right() - 12.0;
    if let Some(t) = row.trailing {
        ui.painter().text(Pos2::new(x - 7.0, cy), Align2::CENTER_CENTER, t, FontId::proportional(14.0), p.text2);
        x -= 26.0;
    }
    if let Some(cg) = count_g {
        let c = if row.selected { p.ink } else { p.text2 };
        ui.painter().galley(Pos2::new(x - cg.size().x, cy - cg.size().y / 2.0), cg, c);
    }
    focus_ring(ui, &r, rect, 8.0);
    let label = row.name.to_string();
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, row.selected, &label));
    r
}

/// A page in the page list: its title (up to two lines, never cut off mid-word) over when it was made.
pub(crate) fn page_row(ui: &mut egui::Ui, title: &str, sub: &str, selected: bool, level: u8) -> egui::Response {
    let p = pal(ui);
    let w = ui.available_width();
    let left = 12.0 + level as f32 * 14.0;
    let room = (w - left - 12.0).max(40.0);
    let tf = if selected { bold(15.0) } else { FontId::proportional(15.0) };
    let mut job = egui::text::LayoutJob::simple(title.to_string(), tf, p.text, room);
    job.wrap.max_rows = 3;
    let g = ui.painter().layout_job(job);
    let sub_col = if selected { mix(p.text, p.text2, 0.45) } else { p.text2 };
    let sg = super::one_line(ui.painter(), sub, FontId::proportional(13.0), sub_col, room);
    let h = (g.size().y + 3.0 + sg.size().y + 18.0).max(60.0);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 8.0, p.sel);
        let bar = Rect::from_min_max(Pos2::new(rect.left() + 4.0, rect.top() + 14.0), Pos2::new(rect.left() + 7.0, rect.bottom() - 14.0));
        ui.painter().rect_filled(bar, 1.5, accent_base());
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 8.0, p.hover);
    }
    let top = rect.center().y - (g.size().y + 3.0 + sg.size().y) / 2.0;
    let gh = g.size().y;
    ui.painter().galley(Pos2::new(rect.left() + left, top), g, p.text);
    ui.painter().galley(Pos2::new(rect.left() + left, top + gh + 3.0), sg, sub_col);
    focus_ring(ui, &r, rect, 8.0);
    let label = title.to_string();
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &label));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_list_says_today_and_yesterday_then_the_date() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::i18n::set("en");
        let now = 1_797_350_000;
        assert!(when(now - 60, now).starts_with("Today · "), "{}", when(now - 60, now));
        assert!(when(now - 86_400, now).starts_with("Yesterday · "));
        let old = when(now - 5 * 86_400, now);
        assert!(!old.contains("Today") && !old.contains(':'), "an older page shows its date: {old}");
    }

    #[test]
    fn the_three_panes_and_the_reading_measure_fit_a_galaxy_tab_landscape() {
        // 12 + 232 + 12 + 276 + 12 + paper + 12 = 1280
        let paper = 1280.0 - (GUTTER * 4.0 + SIDEBAR_W + PAGES_W);
        assert_eq!(paper, 724.0);
        assert!(paper >= 620.0 + 2.0 * 44.0 - 1.0, "the 620 dp reading measure fits inside the paper's 44 dp insets");
    }
}
