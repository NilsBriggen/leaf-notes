//! The left rail and the section tabs: Notebook → Section tabs → Page list.
//!
//! The rail holds the notebook and the shortcuts (jump, tasks, favourites, recent); it folds down to a
//! 64 px strip of icons. The sections are tabs above the pages. On a phone everything folds into one
//! drawer: the rail then lists the sections itself, since there is no room for a tab row.

use super::{danger_color, focus_ring, glass, icon_btn, nav_item, one_line, warn_color, DragPage};
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align, Align2, FontId, Layout, RichText, Sense};

/// Width of the rail panel when folded down to icons: a 44 px button, its padding and the margins.
pub(crate) const RAIL_ICONS_W: f32 = 84.0;

/// How wide the pages column is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum PagesW {
    /// Takes the rest of the drawer (phone).
    Fill(f32),
    /// Starts at `default`, resizable between `min` and `max`.
    Flex { default: f32, min: f32, max: f32 },
}

/// Which parts the navigation shows at this window width.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct NavPlan {
    /// One drawer: the rail lists the sections and the pages fill the rest.
    pub phone: bool,
    /// The rail shows icons only.
    pub collapsed: bool,
    pub rail_w: f32,
    /// A row of section tabs above the pages.
    pub tabs: bool,
    pub pages: PagesW,
}

/// The layout for a window `full` points wide. `narrow` is the tablet-portrait / small-window breakpoint.
pub(crate) fn plan(full: f32, narrow: bool, collapsed: bool) -> NavPlan {
    if full < crate::DRAWER_COVER_W {
        return NavPlan {
            phone: true,
            collapsed: false,
            rail_w: 170.0,
            tabs: false,
            pages: PagesW::Fill((full - 170.0 - 6.0).max(140.0)),
        };
    }
    let rail_w = if collapsed {
        RAIL_ICONS_W
    } else if narrow {
        192.0
    } else {
        224.0
    };
    let pages = if narrow {
        PagesW::Flex {
            default: 204.0,
            min: 160.0,
            max: 320.0,
        }
    } else {
        PagesW::Flex {
            default: 236.0,
            min: 170.0,
            max: 400.0,
        }
    };
    NavPlan {
        phone: false,
        collapsed,
        rail_w,
        tabs: true,
        pages,
    }
}

/// What the section tabs (or the phone's section list) asked for, applied after drawing.
#[derive(Default)]
struct SecActs {
    clicked: Option<usize>,
    recolor: Option<(usize, [u8; 3])>,
    swap: Option<(usize, usize)>,
    move_to: Option<(usize, u64)>,
    lock: Option<(u64, u8)>,
    dup: Option<usize>,
    drop_in: Option<(u64, usize, u64)>,
}

impl NotesApp {
    /// The whole navigation: rail, section tabs, pages.
    pub(crate) fn nav(&mut self, ui: &mut egui::Ui) {
        let full = ui.ctx().content_rect().width();
        let plan = plan(full, self.st.nav.narrow, self.st.p.rail_collapsed);
        let margin = egui::Margin {
            left: 14,
            right: 6,
            top: 0,
            bottom: 12,
        };
        egui::Panel::left("rail")
            .show_separator_line(false)
            .resizable(false)
            .exact_size(plan.rail_w)
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                glass(ui)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 10,
                        bottom: 10,
                    })
                    .outer_margin(margin)
                    .show(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        if plan.collapsed {
                            self.rail_icons(ui)
                        } else {
                            self.rail(ui, plan.phone)
                        }
                    });
            });
        self.take_pending_delete();
        self.clamp();
        if plan.tabs {
            self.section_tabs(ui);
        }
        let sec_color = c3(self.store.notebooks[self.nb].sections[self.sec].color);
        let pages = egui::Panel::left("pages").show_separator_line(false);
        let pages = match plan.pages {
            PagesW::Fill(w) => pages.resizable(false).exact_size(w),
            PagesW::Flex { default, min, max } => pages
                .resizable(true)
                .default_size(default)
                .size_range(min..=max),
        };
        pages
            .frame(
                glass(ui)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 12,
                        bottom: 10,
                    })
                    .outer_margin(egui::Margin {
                        left: 0,
                        right: 6,
                        top: 0,
                        bottom: 12,
                    }),
            )
            .show(ui, |ui| {
                if self.st.nav.tasks {
                    self.tasks_panel(ui);
                    return;
                }
                if self.st.nav.search_open
                    || !self.st.nav.search.trim().is_empty()
                    || self.st.nav.tag_filter.is_some()
                {
                    self.search_panel(ui);
                    return;
                }
                let name = if plan.phone {
                    self.store.notebooks[self.nb].sections[self.sec]
                        .name
                        .clone()
                } else {
                    tr("Pages").to_string()
                };
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, sec_color);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let t = ui
                            .add(
                                egui::Button::new(RichText::new(icons::CARET_DOWN).size(13.0))
                                    .frame_when_inactive(false),
                            )
                            .tip("New page on a background, or a flashcard deck");
                        egui::Popup::menu(&t).show(|ui| {
                            for (p, icon, name) in PAPERS {
                                if ui
                                    .button(tf!("{icon}  {name}", icon = icon, name = tr(name)))
                                    .clicked()
                                {
                                    self.new_page(Some(p));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            for (i, (name, ..)) in crate::TEMPLATES.iter().enumerate() {
                                if ui.button(ti(icons::TABLE, name)).clicked() {
                                    self.new_page_template(i);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button(ti(icons::CARDS, "Flashcard deck")).clicked() {
                                self.new_deck("New deck", vec![]);
                                ui.close();
                            }
                        });
                        let short_head = plan.phone || self.st.nav.narrow;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(if short_head {
                                        icons::PLUS.to_string()
                                    } else {
                                        ti(icons::PLUS, "Page")
                                    })
                                    .color(accent(ui)),
                                )
                                .frame_when_inactive(false),
                            )
                            .tip("New page (Ctrl+N)")
                            .clicked()
                        {
                            self.new_page(None);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(name)
                                        .font(rich::serif(if short_head { 16.0 } else { 18.0 }))
                                        .color(ui.visuals().strong_text_color()),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                ui.add_space(2.0);
                let r = ui.cursor();
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 2.0, r.top()),
                        Pos2::new(r.left() + 40.0, r.top()),
                    ],
                    EStroke::new(3.0, sec_color),
                );
                ui.painter().hline(
                    r.left() + 44.0..=r.right(),
                    r.top(),
                    EStroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                );
                ui.add_space(6.0);
                self.page_list(ui);
            });
        self.take_pending_delete();
    }

    /// The folded rail: the notebook and the shortcuts as icons.
    fn rail_icons(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if icon_btn(ui, icons::SIDEBAR, "Show the sidebar", false).clicked() {
                self.st.p.rail_collapsed = false;
                self.st.dirty = true;
            }
            ui.add_space(4.0);
            self.notebook_switcher(ui, true);
            if icon_btn(ui, icons::SEARCH, "Quick switcher (Ctrl+K)", false).clicked() {
                self.st.modals.push(ActiveModal::Switcher {
                    query: String::new(),
                    sel: 0,
                });
            }
            if icon_btn(
                ui,
                icons::CHECK_SQUARE,
                "Every open to-do from every notebook",
                self.st.nav.tasks,
            )
            .clicked()
            {
                self.st.nav.tasks ^= true;
            }
            if !self.st.p.favorites.is_empty()
                && icon_btn(ui, icons::STAR, "Favourites", false).clicked()
            {
                self.st.modals.push(ActiveModal::Switcher {
                    query: String::new(),
                    sel: 0,
                });
            }
        });
    }

    /// The full rail: notebook, jump, tasks, favourites, recent (and the section list on a phone).
    fn rail(&mut self, ui: &mut egui::Ui, phone: bool) {
        ui.horizontal(|ui| {
            let w = ui.available_width() - if phone { 0.0 } else { 40.0 };
            ui.allocate_ui(Vec2::new(w.max(60.0), 40.0), |ui| {
                self.notebook_switcher(ui, false)
            });
            if !phone && icon_btn(ui, icons::SIDEBAR, "Fold the sidebar to icons", false).clicked()
            {
                self.st.p.rail_collapsed = true;
                self.st.dirty = true;
            }
        });
        ui.add_space(6.0);
        let jump = ui
            .add(
                egui::Button::new(
                    RichText::new(ti(icons::SEARCH, "Jump to a page…"))
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                )
                .truncate()
                .frame_when_inactive(false)
                .min_size(Vec2::new(ui.available_width(), 30.0)),
            )
            .tip("Quick switcher (Ctrl+K)");
        if jump.clicked() {
            self.st.modals.push(ActiveModal::Switcher {
                query: String::new(),
                sel: 0,
            });
        }
        let open_tasks = self.st.cache.open_tasks_n;
        let (t_rect, t) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
        let tv = ui.visuals();
        if self.st.nav.tasks {
            ui.painter().rect_filled(t_rect, 8.0, tv.selection.bg_fill);
        } else if t.hovered() {
            ui.painter()
                .rect_filled(t_rect, 8.0, tv.widgets.hovered.weak_bg_fill);
        }
        let tcol = if self.st.nav.tasks {
            accent(ui)
        } else {
            tv.weak_text_color()
        };
        let count_str = if open_tasks > 0 {
            format!("· {open_tasks}")
        } else {
            String::new()
        };
        let count_g = if !count_str.is_empty() {
            Some(
                ui.painter()
                    .layout_no_wrap(count_str, FontId::proportional(12.0), tcol),
            )
        } else {
            None
        };
        let count_w = count_g.as_ref().map_or(0.0, |g| g.size().x + 8.0);
        let label_w = (t_rect.width() - 16.0 - count_w).max(20.0);
        let label_g = one_line(
            ui.painter(),
            &ti(icons::CHECK_SQUARE, "All tasks"),
            FontId::proportional(13.0),
            tcol,
            label_w,
        );
        ui.painter().galley(
            Pos2::new(
                t_rect.left() + 8.0,
                t_rect.center().y - label_g.size().y / 2.0,
            ),
            label_g,
            tcol,
        );
        if let Some(cg) = count_g {
            ui.painter().galley(
                Pos2::new(
                    t_rect.right() - 8.0 - cg.size().x,
                    t_rect.center().y - cg.size().y / 2.0,
                ),
                cg,
                tcol,
            );
        }
        focus_ring(ui, &t, t_rect, 8.0);
        let t = t.tip("Every open to-do from every notebook");
        if t.clicked() {
            self.st.nav.tasks ^= true;
        }
        let title_of = |s: &Self, at: (usize, usize, usize)| {
            let p = &s.store.notebooks[at.0].sections[at.1].pages[at.2];
            (
                p.id,
                if p.title.trim().is_empty() {
                    tr("Untitled page").to_string()
                } else {
                    p.title.clone()
                },
                at,
            )
        };
        let favs: Vec<(u64, String, (usize, usize, usize))> = self
            .st
            .p
            .favorites
            .iter()
            .filter_map(|id| self.locate(*id).map(|at| title_of(self, at)))
            .collect();
        if !favs.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(tr("FAVOURITES")).size(10.5).weak());
            for (id, title, at) in favs {
                let cur = at == (self.nb, self.sec, self.pg);
                let r = nav_item(
                    ui,
                    &mut self.st,
                    1,
                    id,
                    &format!("{}  {title}", icons::STAR_FILL),
                    None,
                    cur,
                    0,
                    None,
                );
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
        let conflicts: Vec<(usize, usize, usize)> = self
            .store
            .notebooks
            .iter()
            .enumerate()
            .flat_map(|(a, n)| {
                n.sections.iter().enumerate().flat_map(move |(b, s)| {
                    s.pages
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.other_of.is_some())
                        .map(move |(c, _)| (a, b, c))
                })
            })
            .collect();
        if let Some(&(a, b, c)) = conflicts.first() {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new(tfi!(
                            icons::WARNING,
                            "Sync conflicts · {n}",
                            n = conflicts.len()
                        ))
                        .size(13.0)
                        .color(warn_color(ui)),
                    )
                    .truncate()
                    .frame_when_inactive(false)
                    .min_size(Vec2::new(ui.available_width(), 30.0)),
                )
                .tip("Pages changed on two devices at once: open one to compare and keep a version")
                .clicked()
            {
                self.go_to(a, b, c);
            }
        }
        let here = self.store.notebooks[self.nb].sections[self.sec]
            .pages
            .get(self.pg)
            .map(|p| p.id);
        let recent: Vec<(u64, String, (usize, usize, usize))> = self
            .st
            .p
            .recent
            .iter()
            .filter(|id| Some(**id) != here && !self.st.p.favorites.contains(id))
            .filter_map(|id| self.locate(*id).map(|at| title_of(self, at)))
            .take(4)
            .collect();
        if !recent.is_empty() && !self.st.nav.narrow {
            ui.add_space(6.0);
            ui.label(RichText::new(tr("RECENT")).size(10.5).weak());
            for (id, title, at) in recent {
                if nav_item(
                    ui,
                    &mut self.st,
                    1,
                    id,
                    &format!("{}  {title}", icons::CLOCK),
                    None,
                    false,
                    0,
                    None,
                )
                .clicked()
                {
                    self.go_to(at.0, at.1, at.2);
                }
            }
        }
        if phone {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("SECTIONS")).size(10.5).weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(icons::PLUS).size(15.0).color(accent(ui)),
                            )
                            .frame_when_inactive(false),
                        )
                        .tip("New section")
                        .clicked()
                    {
                        self.add_section();
                    }
                });
            });
            self.sections_list(ui);
        }
    }

    /// Sections as a vertical list (the phone drawer).
    fn sections_list(&mut self, ui: &mut egui::Ui) {
        let mut acts = SecActs::default();
        let names: Vec<(u64, String)> = self
            .store
            .notebooks
            .iter()
            .map(|n| (n.id, n.name.clone()))
            .collect();
        let nb = &self.store.notebooks[self.nb];
        egui::ScrollArea::vertical()
            .id_salt("sections-scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, s) in nb.sections.iter().enumerate() {
                    let r = nav_item(
                        ui,
                        &mut self.st,
                        0,
                        s.id,
                        &s.name,
                        Some(c3(s.color)),
                        i == self.sec,
                        0,
                        None,
                    );
                    if r.clicked() {
                        acts.clicked = Some(i);
                    }
                    section_dnd(ui, &r, s, &mut acts);
                    section_menu(&mut self.st, nb, &names, i, s, &r, &mut acts);
                }
            });
        self.apply_section_acts(acts);
    }

    /// The row of section tabs above the pages.
    fn section_tabs(&mut self, ui: &mut egui::Ui) {
        let mut acts = SecActs::default();
        let names: Vec<(u64, String)> = self
            .store
            .notebooks
            .iter()
            .map(|n| (n.id, n.name.clone()))
            .collect();
        let (touch, reveal) = (self.st.nav.touch_ui, self.st.nav.reveal);
        let mut add = false;
        let h = if touch { 44.0 } else { 36.0 };
        egui::Panel::top("section-tabs")
            .show_separator_line(false)
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: 0,
                right: 14,
                top: 0,
                bottom: 8,
            }))
            .show(ui, |ui| {
                ui.set_height(h);
                let nb = &self.store.notebooks[self.nb];
                egui::ScrollArea::horizontal()
                    .id_salt("section-tabs-scroll")
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for (i, s) in nb.sections.iter().enumerate() {
                                if let Some((p, id, buf)) = &mut self.st.nav.rename {
                                    if *p == 0 && *id == s.id {
                                        let r = ui.add(
                                            egui::TextEdit::singleline(buf)
                                                .desired_width(140.0)
                                                .id(egui::Id::unique(("rename", 0u8, s.id))),
                                        );
                                        if !r.has_focus() && !r.lost_focus() {
                                            r.request_focus();
                                        }
                                        if r.lost_focus() {
                                            self.st.nav.commit_rename = true;
                                        }
                                        continue;
                                    }
                                }
                                let r = section_tab(ui, s, i == self.sec, h);
                                if r.clicked() {
                                    acts.clicked = Some(i);
                                }
                                if i == self.sec && reveal {
                                    r.scroll_to_me(None);
                                }
                                if r.double_clicked() {
                                    self.st.nav.rename = Some((0, s.id, s.name.clone()));
                                }
                                section_dnd(ui, &r, s, &mut acts);
                                section_menu(&mut self.st, nb, &names, i, s, &r, &mut acts);
                            }
                            if icon_btn_small(ui, icons::PLUS, "New section").clicked() {
                                add = true;
                            }
                        });
                    });
            });
        if add {
            self.add_section();
        }
        self.apply_section_acts(acts);
    }

    /// Carry out what a section's tab or menu asked for.
    fn apply_section_acts(&mut self, acts: SecActs) {
        if let Some((i, c)) = acts.recolor {
            self.store.notebooks[self.nb].sections[i].color = c;
            self.st.dirty = true;
        }
        if let Some((from_sec, i, to_sec)) = acts.drop_in {
            let page = self
                .store
                .notebooks
                .iter_mut()
                .flat_map(|n| n.sections.iter_mut())
                .find(|s| s.id == from_sec)
                .filter(|s| i < s.pages.len())
                .map(|s| s.pages.remove(i));
            if let Some(p) = page {
                let title = p.title.clone();
                let pid = p.id;
                if let Some(s) = self
                    .store
                    .notebooks
                    .iter_mut()
                    .flat_map(|n| n.sections.iter_mut())
                    .find(|s| s.id == to_sec)
                {
                    if s.lock.is_some() {
                        let _ = std::fs::remove_file(
                            data_dir().join("history").join(format!("{pid}.jsonl")),
                        );
                        let _ = std::fs::remove_file(
                            data_dir().join("pages").join(format!("{pid}.json")),
                        );
                        self.st.index.forget(&[pid], self.st.persist);
                    }
                    s.pages.push(p);
                }
                self.clamp();
                self.st.dirty = true;
                self.st.cache.derived_dirty = true;
                self.st.say(tf!("Moved “{title}”.", title = title));
            }
        }
        if let Some(i) = acts.dup {
            let nb = &mut self.store.notebooks[self.nb];
            let mut s = nb.sections[i].clone();
            s.id = new_id();
            s.name = tf!("{name} (copy)", name = s.name);
            for p in &mut s.pages {
                p.id = new_id();
                for b in &mut p.blocks {
                    b.id = new_id();
                }
                for k in &mut p.strokes {
                    k.id = new_id();
                }
                for c in &mut p.cards {
                    c.id = new_id();
                }
                for r in &mut p.recordings {
                    r.id = new_id();
                }
            }
            nb.sections.insert(i + 1, s);
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
        }
        match acts.lock {
            Some((id, 0)) => self
                .st
                .modals
                .push(ActiveModal::LockPrompt(locks::LockPrompt::for_section(id))),
            Some((id, 1)) => {
                self.relock(id);
                self.st.say("Section locked.");
            }
            Some((id, _)) => {
                self.remove_lock(id);
                self.st
                    .say("The lock was removed; these pages are ordinary pages again.");
            }
            None => {}
        }
        if let Some((a, b)) = acts.swap {
            let nb = &mut self.store.notebooks[self.nb];
            nb.sections.swap(a, b);
            if self.sec == a {
                self.sec = b
            } else if self.sec == b {
                self.sec = a
            }
            self.st.dirty = true;
        }
        if let Some((i, to)) = acts.move_to {
            let nb = &mut self.store.notebooks[self.nb];
            let s = nb.sections.remove(i);
            if let Some(n) = self.store.notebooks.iter_mut().find(|n| n.id == to) {
                n.sections.push(s);
            }
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
            self.st.say("Section moved.");
        }
        self.take_pending_delete();
        if let Some(i) = acts.clicked {
            let nb = self.nb;
            self.open_section(nb, i);
            self.st.nav.search.clear();
            self.st.nav.tag_filter = None;
        }
    }
}

/// A page dragged onto a section's tab (or list row) moves there.
fn section_dnd(ui: &egui::Ui, r: &egui::Response, s: &Section, acts: &mut SecActs) {
    if s.sealed() {
        return;
    }
    if r.dnd_hover_payload::<DragPage>()
        .is_some_and(|x| x.0 != s.id)
    {
        ui.painter().rect_stroke(
            r.rect,
            10.0,
            EStroke::new(2.0, accent(ui)),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(x) = r.dnd_release_payload::<DragPage>() {
        if x.0 != s.id {
            acts.drop_in = Some((x.0, x.1, s.id));
        }
    }
}

/// The right-click menu of a section.
fn section_menu(
    st: &mut St,
    nb: &Notebook,
    names: &[(u64, String)],
    i: usize,
    s: &Section,
    r: &egui::Response,
    acts: &mut SecActs,
) {
    let (count, nb_count) = (nb.sections.len(), names.len());
    r.context_menu(|ui| {
        if ui.button(tr("Rename")).clicked() {
            st.nav.rename = Some((0, s.id, s.name.clone()));
            ui.close();
        }
        ui.horizontal(|ui| {
            for c in PALETTE {
                let (rect, cr) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                ui.painter().rect_filled(rect.shrink(1.0), 4.0, c3(c));
                if s.color == c {
                    ui.painter().rect_stroke(
                        rect,
                        5.0,
                        EStroke::new(2.0, ui.visuals().strong_text_color()),
                        egui::StrokeKind::Outside,
                    );
                }
                if cr.clicked() {
                    acts.recolor = Some((i, c));
                    ui.close();
                }
            }
        });
        if i > 0 && ui.button(tr("Move up")).clicked() {
            acts.swap = Some((i, i - 1));
            ui.close();
        }
        if i + 1 < count && ui.button(tr("Move down")).clicked() {
            acts.swap = Some((i, i + 1));
            ui.close();
        }
        if s.lock.is_none() && ui.button(tr("Duplicate section")).clicked() {
            acts.dup = Some(i);
            ui.close();
        }
        if nb_count > 1 {
            ui.menu_button(tr("Move to notebook"), |ui| {
                for (id, name) in names {
                    if *id != nb.id && ui.button(name).clicked() {
                        acts.move_to = Some((i, *id));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        match (&s.lock, st.locks.keys.contains_key(&s.id)) {
            (None, _) => {
                if ui
                    .button(ti(icons::LOCK, "Lock with a password…"))
                    .clicked()
                {
                    acts.lock = Some((s.id, 0));
                    ui.close();
                }
            }
            (Some(_), true) => {
                if ui.button(ti(icons::LOCK, "Lock now")).clicked() {
                    acts.lock = Some((s.id, 1));
                    ui.close();
                }
                if ui.button(tr("Remove lock")).clicked() {
                    acts.lock = Some((s.id, 2));
                    ui.close();
                }
            }
            (Some(_), false) => {}
        }
        if ui
            .button(RichText::new(tr("Delete section")).color(danger_color(ui)))
            .clicked()
        {
            st.nav.rename = None;
            *acts = SecActs::default();
            st.nav.pending_delete = Some(s.id);
            ui.close();
        }
    });
}

/// One section tab: a pill with the section's colour dot and name; the open one lifts to paper white.
fn section_tab(ui: &mut egui::Ui, s: &Section, selected: bool, h: f32) -> egui::Response {
    let label = if s.sealed() {
        format!("{}  {}", icons::LOCK, s.name)
    } else {
        s.name.clone()
    };
    let font = FontId::proportional(13.5);
    let v = ui.visuals();
    let col = if selected {
        v.strong_text_color()
    } else {
        v.weak_text_color()
    };
    let probe = ui
        .painter()
        .layout_no_wrap(label.clone(), font.clone(), col);
    let w = (probe.size().x + 42.0).clamp(72.0, 200.0);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let v = ui.visuals();
    let color = c3(s.color);
    if selected {
        ui.painter().rect_filled(
            rect.translate(Vec2::new(0.0, 1.5)),
            12.0,
            Color32::from_black_alpha(if v.dark_mode { 60 } else { 14 }),
        );
        ui.painter().rect_filled(rect, 12.0, v.extreme_bg_color);
        ui.painter().rect_stroke(
            rect,
            12.0,
            EStroke::new(1.0, v.widgets.noninteractive.bg_stroke.color),
            egui::StrokeKind::Inside,
        );
        ui.painter().hline(
            (rect.left() + 14.0)..=(rect.right() - 14.0),
            rect.bottom() - 2.0,
            EStroke::new(2.5, color),
        );
    } else if r.hovered() {
        ui.painter()
            .rect_filled(rect, 12.0, v.widgets.hovered.weak_bg_fill);
    }
    ui.painter()
        .circle_filled(Pos2::new(rect.left() + 15.0, rect.center().y), 4.5, color);
    let g = one_line(ui.painter(), &label, font, col, w - 36.0);
    ui.painter().galley(
        Pos2::new(rect.left() + 26.0, rect.center().y - g.size().y / 2.0),
        g,
        col,
    );
    focus_ring(ui, &r, rect, 12.0);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, &s.name));
    r
}

/// A small round "+" at the end of the tabs.
fn icon_btn_small(ui: &mut egui::Ui, icon: &str, tip: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let v = ui.visuals();
    if r.hovered() {
        ui.painter()
            .circle_filled(rect.center(), 16.0, v.widgets.hovered.weak_bg_fill);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.0),
        accent(ui),
    );
    focus_ring(ui, &r, rect, 16.0);
    let label = tr(tip);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    r.tip(tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> NotesApp {
        NotesApp::new(
            &eframe::CreationContext::_new_kittest(egui::Context::default()),
            Some(std::env::temp_dir().join("ln-nav.png")),
        )
    }

    #[test]
    fn a_phone_gets_one_drawer_with_the_sections_inside() {
        let p = plan(412.0, true, true);
        assert!(p.phone && !p.tabs, "no tab row on a phone");
        assert!(!p.collapsed, "the drawer never folds to icons");
        assert_eq!(p.rail_w, 170.0);
        assert_eq!(p.pages, PagesW::Fill(412.0 - 170.0 - 6.0));
        assert!(
            matches!(plan(100.0, true, false).pages, PagesW::Fill(w) if w >= 140.0),
            "never a sliver"
        );
    }

    #[test]
    fn tablet_landscape_has_rail_tabs_and_pages() {
        // Galaxy Tab S11 landscape is about 1280 x 800 points
        let p = plan(1280.0, false, false);
        assert!(!p.phone && p.tabs && !p.collapsed);
        assert_eq!(p.rail_w, 224.0);
        assert!(matches!(p.pages, PagesW::Flex { default, .. } if default == 236.0));
        let nav = p.rail_w + 236.0;
        assert!(
            nav / 1280.0 < 0.4,
            "the navigation leaves the page 60 percent of the width, got {nav}"
        );
    }

    #[test]
    fn the_folded_rail_is_a_strip_that_fits_a_finger() {
        for full in [640.0, 900.0, 1280.0, 1920.0] {
            let p = plan(full, full < 1000.0, true);
            assert!(p.collapsed && p.tabs);
            assert_eq!(p.rail_w, RAIL_ICONS_W);
            assert!(
                p.rail_w >= 44.0 + 40.0,
                "a 44 px button with the card's padding and margins"
            );
            assert!(
                p.rail_w < plan(full, full < 1000.0, false).rail_w,
                "folded is narrower than open"
            );
        }
    }

    #[test]
    fn narrow_windows_get_a_tighter_rail_and_pages_column() {
        let (n, w) = (plan(900.0, true, false), plan(1400.0, false, false));
        assert!(n.rail_w < w.rail_w);
        let (PagesW::Flex { max: nmax, .. }, PagesW::Flex { max: wmax, .. }) = (n.pages, w.pages)
        else {
            panic!("flex")
        };
        assert!(nmax < wmax);
        for full in [600.0, 760.0, 1000.0, 1600.0] {
            // below 1000 points the app folds the rail to icons by itself
            let p = plan(full, full < 1000.0, full < 1000.0);
            let PagesW::Flex { default, min, max } = p.pages else {
                panic!("flex at {full}")
            };
            assert!(min <= default && default <= max);
            assert!(
                p.rail_w + max < full * 0.7,
                "even a wide pages column leaves room for the page at {full}"
            );
        }
    }

    #[test]
    fn the_fold_is_remembered_between_sessions() {
        let mut p = Prefs::default();
        assert!(!p.rail_collapsed, "open at first");
        p.rail_collapsed = true;
        let back: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert!(back.rail_collapsed);
        let old: Prefs = serde_json::from_str(r#"{"dark":true}"#).unwrap();
        assert!(
            old.dark && !old.rail_collapsed,
            "settings from an older version still load"
        );
    }

    #[test]
    fn opening_a_section_goes_back_to_the_page_you_left_in_it() {
        let mut a = app();
        assert!(
            a.store.notebooks[0].sections.len() >= 2
                && a.store.notebooks[0].sections[0].pages.len() >= 3
        );
        a.go_to(0, 0, 2);
        a.open_section(0, 1);
        assert_eq!((a.nb, a.sec), (0, 1));
        a.open_section(0, 0);
        assert_eq!(
            (a.nb, a.sec, a.pg),
            (0, 0, 2),
            "page 3 of the first section, where we left it"
        );
    }

    #[test]
    fn a_narrow_window_folds_the_navigation_away_after_picking_a_page() {
        let mut a = app();
        a.st.nav.narrow = true;
        a.st.p.show_nav = true;
        a.go_to(0, 0, 1);
        assert!(
            !a.st.p.show_nav,
            "the drawer closes so the page is in front"
        );
        a.st.nav.narrow = false;
        a.st.p.show_nav = true;
        a.go_to(0, 0, 0);
        assert!(a.st.p.show_nav, "a wide window keeps its sidebar");
    }

    #[test]
    fn back_and_forward_walk_the_pages_visited() {
        let mut a = app();
        a.go_to(0, 0, 0);
        let first = a.page().id;
        a.go_to(0, 0, 1);
        let second = a.page().id;
        a.go_to(0, 1, 0);
        a.go_back(true);
        assert_eq!(a.page().id, second);
        a.go_back(true);
        assert_eq!(a.page().id, first);
        a.go_back(false);
        assert_eq!(a.page().id, second, "forward again");
    }

    #[test]
    fn the_navigation_draws_at_every_size_and_fold() {
        for (w, h, collapsed) in [
            (1280.0, 800.0, false),
            (1280.0, 800.0, true),
            (900.0, 700.0, false),
            (412.0, 880.0, false),
        ] {
            let mut a = app();
            a.st.p.rail_collapsed = collapsed;
            let ctx = egui::Context::default();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| a.nav(ui));
            out.textures_delta.clear();
            assert!(!out.shapes.is_empty(), "the rail and pages drew at {w}x{h}");
        }
    }
}
