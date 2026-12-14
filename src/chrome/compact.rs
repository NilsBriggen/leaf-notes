//! Compact chrome: the title bar and toasts of the touch layout (phones and the Galaxy Tab S11, both ways round).
//!
//! The page gets the room: one slim title row (no tab row, no status bar), and what the desktop layout shows
//! in several places moves to where a finger can reach it:
//!   * phone (< 600 dp wide): ☰, the page title (editable), a tab chip, a save/sync dot, record, and a ⋯ menu
//!     holding search, assistant, undo/redo, the page actions, help and settings;
//!   * tablet (≥ 600 dp): the same row with the tab pill (or chip when it does not fit), search, record,
//!     undo/redo, assistant, help and settings in plain sight; the page title keeps a slim row on the page.
//!
//! Messages ("Saved to…", Undo delete, a running timer) show as a pill floating over the bottom of the page, so
//! the page never jumps when one appears.

use super::{ago, danger_color, warn_color};
use crate::canvas::{outline, outline_items, page_menu, PageAction};
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align, Align2, Layout, RichText, Sense};

/// Height of the title row, in dp: one finger target with 4 dp of air above and below, so the targets of the row
/// under it (the tool strip, the notebook list) stay 6 dp or more away.
pub(crate) const ROW: f32 = 52.0;
/// The smallest a finger target may be, in dp.
const TARGET: f32 = 44.0;
pub(super) const TABS: [Tab; 6] = [
    Tab::Home,
    Tab::Insert,
    Tab::Draw,
    Tab::Ai,
    Tab::Study,
    Tab::View,
];

fn icon_btn(ui: &mut egui::Ui, glyph: &str, size: f32, color: Color32) -> egui::Response {
    ui.add(
        crate::touch::button(RichText::new(glyph).size(size).color(color))
            .frame_when_inactive(false)
            .min_tap(Vec2::splat(TARGET)),
    )
}

impl NotesApp {
    pub(crate) fn compact_title_bar(&mut self, ui: &mut egui::Ui) {
        let desk = ui.visuals().panel_fill;
        let phone = self.st.nav.phone;
        egui::Panel::top("title")
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(desk).inner_margin(egui::Margin {
                left: 6,
                right: 6,
                top: 0,
                bottom: 0,
            }))
            .show(ui, |ui| {
                let full = ui.available_width();
                // Ctrl+F (or a hardware keyboard) asks for search: the compact bar has no pill, the search panel opens
                if self.st.nav.focus_id == Some(egui::Id::unique("search")) {
                    self.st.nav.focus_id = None;
                    self.open_search_panel(full);
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(ROW);
                    ui.spacing_mut().item_spacing.x = crate::touch::gap(2.0);
                    ui.spacing_mut().button_padding.x = 8.0;
                    let v = ui.visuals().clone();
                    if icon_btn(ui, "☰", 18.0, v.weak_text_color())
                        .tip("Show or hide notebooks")
                        .clicked()
                    {
                        self.st.p.show_nav ^= true;
                        if self.st.p.show_nav && full < 760.0 {
                            self.st.p.show_ai = false;
                        }
                        self.st.dirty = true;
                    }
                    if !phone && full >= 1000.0 {
                        self.tabs(ui);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if phone {
                            self.phone_row(ui, full);
                        } else {
                            self.tablet_row(ui, full);
                        }
                    });
                });
            });
    }

    /// Right side of the phone title row (built right to left, so the title takes what is left): ⋯, record, dot, chip, title.
    fn phone_row(&mut self, ui: &mut egui::Ui, full: f32) {
        let recording = self.st.audio.recorder.is_some();
        self.overflow_menu(ui, full);
        self.record_button(ui, false);
        if !recording {
            self.save_dot(ui);
        }
        if !(recording && full < 420.0) {
            self.tab_chip(ui);
        }
        self.page_title_field(ui);
    }

    /// Right side of the tablet title row, right to left: settings, help, assistant, search, redo, undo, record, dot.
    fn tablet_row(&mut self, ui: &mut egui::Ui, full: f32) {
        let v = ui.visuals().clone();
        let acc = accent(ui);
        if icon_btn(ui, "⚙", 17.0, v.weak_text_color())
            .tip("Settings")
            .clicked()
        {
            self.st.modals.toggle_settings(0);
        }
        if icon_btn(ui, "?", 17.0, v.weak_text_color())
            .tip("Help")
            .clicked()
        {
            self.st.modals.toggle(ActiveModal::Help);
        }
        if icon_btn(ui, "⛶", 17.0, v.weak_text_color()).tip("Writing mode: hide every bar and write on the full screen (Esc or the handle at the top brings them back)").clicked() { self.set_writing_mode(true); }
        let ai_on = self.st.p.show_ai;
        let b = crate::touch::button(RichText::new(tr("✦")).size(16.0).color(if ai_on {
            Color32::WHITE
        } else {
            acc
        }))
        .fill(if ai_on {
            accent_base()
        } else {
            v.extreme_bg_color
        })
        .stroke(EStroke::new(
            1.0,
            if ai_on {
                accent_base()
            } else {
                v.widgets.noninteractive.bg_stroke.color
            },
        ))
        .corner_radius(22)
        .min_tap(Vec2::splat(TARGET));
        if ui.add(b).tip("Show or hide the AI assistant").clicked() {
            self.toggle_assistant(full);
        }
        let search_col = if self.st.nav.search_open {
            acc
        } else {
            v.weak_text_color()
        };
        if icon_btn(ui, "🔍", 16.0, search_col)
            .tip("Search all notes (Ctrl+F)")
            .clicked()
        {
            self.open_search_panel(full);
        }
        let (redo, undo) = (!self.st.redo.is_empty(), !self.st.undo.is_empty());
        if ui
            .add_enabled(
                redo,
                crate::touch::button(RichText::new("↷").size(20.0))
                    .frame_when_inactive(false)
                    .min_tap(Vec2::splat(TARGET)),
            )
            .tip("Redo (Ctrl+Y)")
            .clicked()
        {
            self.undo(true);
        }
        if ui
            .add_enabled(
                undo,
                crate::touch::button(RichText::new("↶").size(20.0))
                    .frame_when_inactive(false)
                    .min_tap(Vec2::splat(TARGET)),
            )
            .tip("Undo (Ctrl+Z)")
            .clicked()
        {
            self.undo(false);
        }
        if let Some((_, url, notes)) = self.st.jobs.update.clone() {
            let tip = if notes.is_empty() {
                tr("Download it").to_string()
            } else {
                format!(
                    "{notes}\n\n{}",
                    tr("Click to download it. Right-click: not this version.")
                )
            };
            if icon_btn(ui, "⬆", 16.0, acc).tip(tip).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
        self.record_button(ui, true);
        // a gap before the dot: a red dot right next to Record would read as "recording"
        ui.add_space(16.0);
        self.save_dot(ui);
        if full < 1000.0 {
            self.tab_chip(ui);
        }
    }

    pub(crate) fn toggle_assistant(&mut self, full: f32) {
        self.st.p.show_ai ^= true;
        if self.st.p.show_ai && full < 760.0 {
            self.st.p.show_nav = false;
        }
        self.st.dirty = true;
    }

    /// Open the search panel in the notebook list (the compact bar has an icon, not the pill).
    pub(crate) fn open_search_panel(&mut self, full: f32) {
        self.st.p.show_nav = true;
        if full < 760.0 {
            self.st.p.show_ai = false;
        }
        self.st.nav.tasks = false;
        self.st.nav.search_open = true;
        self.st.nav.focus_id = Some(egui::Id::unique("search-panel-input"));
        self.st.dirty = true;
    }

    /// The record button: a red "● Rec" pill on a tablet, a mic on a phone; while recording the running time (tap to stop) and ⚑.
    fn record_button(&mut self, ui: &mut egui::Ui, text: bool) {
        let red = Color32::from_rgb(220, 50, 47);
        let tip =
            "Record audio while you take notes; later, tap any note to hear what was said then";
        if let Some((_, _, _, start)) = &self.st.audio.recorder {
            let secs = (now_f() - start) as u64;
            let pulse = (ui.input(|i| i.time) * 2.0).sin() > 0.0;
            if ui
                .add(
                    crate::touch::button(
                        RichText::new(format!(
                            "{}  {:02}:{:02}  ■",
                            if pulse { "●" } else { "○" },
                            secs / 60,
                            secs % 60
                        ))
                        .color(Color32::WHITE),
                    )
                    .fill(red)
                    .corner_radius(22)
                    .min_tap(Vec2::new(0.0, TARGET)),
                )
                .tip(tip)
                .clicked()
            {
                self.st.audio.rec_toggle = true;
            }
            if ui
                .add(
                    crate::touch::button(RichText::new("⚑").size(17.0))
                        .frame_when_inactive(false)
                        .min_tap(Vec2::splat(TARGET)),
                )
                .tip("Mark this moment (a note linked to it)")
                .clicked()
            {
                self.mark_moment();
            }
        } else {
            let dark = ui.visuals().dark_mode;
            let b = if text {
                crate::touch::button(RichText::new(tr("● Rec")).size(13.0).color(red))
                    .fill(Color32::from_rgba_unmultiplied(
                        220,
                        50,
                        47,
                        if dark { 36 } else { 20 },
                    ))
                    .stroke(EStroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(220, 50, 47, 85),
                    ))
                    .corner_radius(22)
                    .min_tap(Vec2::new(0.0, TARGET))
            } else {
                crate::touch::button(RichText::new("🎙").size(19.0).color(red))
                    .frame_when_inactive(false)
                    .min_tap(Vec2::splat(TARGET))
            };
            if ui.add(b).tip(tip).clicked() {
                self.st.audio.rec_toggle = true;
            }
        }
    }

    /// A dot for "is my work safe?": saved, saving or syncing, or a problem. Tap for the words (and to sync or fix).
    fn save_dot(&mut self, ui: &mut egui::Ui) {
        let sync_on = self.st.persist && self.st.sync_st.settings.on();
        let sync_err = sync_on && !self.st.sync_st.err.is_empty();
        let syncing = sync_on && self.st.sync_st.rx.is_some();
        let (save, saved) = if !self.st.persist {
            (tr("⚠ Not saved"), false)
        } else if self.st.dirty {
            (tr("Saving…"), false)
        } else {
            (tr("✓ Saved"), true)
        };
        let sync = if !sync_on {
            None
        } else if syncing {
            Some(tr("🔄 Syncing…").to_string())
        } else if sync_err {
            Some(tr("⚠ Not synced").to_string())
        } else if self.st.sync_st.pending && self.st.sync_st.ok > 0 {
            Some(tr("🔄 Changes waiting").to_string())
        } else if self.st.sync_st.ok > 0 {
            Some(tf!("🔄 Synced {x}", x = ago(self.st.sync_st.ok)))
        } else {
            Some(tr("🔄 Sync").to_string())
        };
        let col = if !self.st.persist || sync_err {
            danger_color(ui)
        } else if !saved || syncing || self.st.sync_st.pending {
            warn_color(ui)
        } else {
            accent(ui)
        };
        let words = match &sync {
            Some(s) => format!("{save}  ·  {s}"),
            None => save.to_string(),
        };
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(TARGET), Sense::click());
        ui.painter().circle_filled(rect.center(), 5.0, col);
        if saved && !sync_err && !syncing {
            ui.painter().circle_stroke(
                rect.center(),
                8.0,
                EStroke::new(1.0, col.gamma_multiply(0.35)),
            );
        }
        let label = words.clone();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if resp.on_hover_text(&words).clicked() {
            if sync_err {
                self.st.modals.open_settings(5);
            } else if sync_on {
                self.st.sync_st.now = true;
            }
            self.st.say(words);
        }
        if !saved || syncing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// The ribbon tab as a chip: tap for the six tabs and to show or fold the toolbar.
    fn tab_chip(&mut self, ui: &mut egui::Ui) {
        let names = self.tab_names();
        let at = TABS.iter().position(|t| *t == self.st.tab).unwrap_or(0);
        let open = self.st.p.ribbon_open;
        let acc = accent(ui);
        let chip = ui
            .add(
                crate::touch::button(
                    RichText::new(format!("{} ▾", names[at]))
                        .size(14.0)
                        .color(if open { acc } else { ui.visuals().text_color() }),
                )
                .fill(if open {
                    ui.visuals().selection.bg_fill
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(22)
                .min_tap(Vec2::new(0.0, TARGET)),
            )
            .tip("The toolbar: pick a tab, or fold it away");
        egui::Popup::menu(&chip).show(|ui| {
            ui.spacing_mut().interact_size.y = TARGET;
            ui.set_min_width(180.0);
            for (t, name) in TABS.iter().zip(&names) {
                if ui
                    .selectable_label(*t == self.st.tab && open, name)
                    .clicked()
                {
                    if *t == self.st.tab && !open {
                        self.st.p.ribbon_open = true;
                        self.st.dirty = true;
                    } else {
                        self.pick_tab(*t);
                    }
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .button(tr(if open {
                    "⌃  Hide the toolbar"
                } else {
                    "⌄  Show the toolbar"
                }))
                .clicked()
            {
                self.st.p.ribbon_open = !open;
                self.st.dirty = true;
                ui.close();
            }
        });
    }

    /// The page title in the title bar (phone): the same field the page header has on a bigger screen.
    fn page_title_field(&mut self, ui: &mut egui::Ui) {
        let (nb, sec, pg) = (
            self.nb.min(self.store.notebooks.len().saturating_sub(1)),
            self.sec,
            self.pg,
        );
        let Some(page) = self
            .store
            .notebooks
            .get_mut(nb)
            .and_then(|n| n.sections.get_mut(sec))
            .and_then(|s| s.pages.get_mut(pg))
        else {
            return;
        };
        let font = rich::serif(19.0);
        if page.kind == PageKind::Locked {
            ui.add(
                egui::Label::new(RichText::new(format!("🔒  {}", page.title)).font(font))
                    .truncate(),
            );
            return;
        }
        let w = ui.available_width().max(60.0);
        let r = ui.add(
            egui::TextEdit::singleline(&mut page.title)
                .id(egui::Id::unique("page-title"))
                .font(font.clone())
                .text_color(ui.visuals().strong_text_color())
                .frame(egui::Frame::NONE)
                .hint_text(RichText::new(tr("Untitled page")).font(font))
                .desired_width(w)
                .margin(egui::Margin::symmetric(6, 14))
                .min_tap(Vec2::new(0.0, TARGET)),
        );
        if self.st.nav.focus_id == Some(r.id) {
            r.request_focus();
            self.st.nav.focus_id = None;
        }
        if r.changed() {
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
        }
        if r.gained_focus() {
            self.st.nav.title_was = Some(page.title.clone());
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if r.lost_focus() {
            if let Some(old) = self
                .st
                .nav
                .title_was
                .take()
                .filter(|o| o.trim() != page.title.trim())
            {
                self.st.nav.page_action = Some(PageAction::Retitled(old));
            }
        }
        if enter && page.blocks.is_empty() {
            let b = block(
                24.0,
                8.0,
                self.st.p.note_width,
                Kind::Text {
                    text: String::new(),
                    heading: 0,
                },
            );
            self.st.nav.focus_id = Some(egui::Id::unique(("ed", b.id)));
            self.st.canvas.editing = Some(b.id);
            page.blocks.push(b);
        }
    }

    /// ⋯ on a phone: everything the desktop title bar and page header carry that has no room on a small screen.
    fn overflow_menu(&mut self, ui: &mut egui::Ui, full: f32) {
        let more = icon_btn(ui, "⋯", 22.0, ui.visuals().text_color())
            .tip("More: search, assistant, undo, page actions, settings");
        egui::Popup::menu(&more).show(|ui| {
            ui.spacing_mut().interact_size.y = TARGET;
            ui.set_min_width(250.0);
            let max_h = (ui.ctx().content_rect().height() * 0.75).max(200.0);
            ui.set_max_height(max_h);
            egui::ScrollArea::vertical().max_height(max_h).show(ui, |ui| {
                if ui.button(tr("🔍  Search all notes")).clicked() { self.open_search_panel(full); ui.close(); }
                if ui.selectable_label(self.st.p.show_ai, tr("✦  Assistant")).clicked() { self.toggle_assistant(full); ui.close(); }
                if ui.add_enabled(!self.st.undo.is_empty(), crate::touch::button(tr("↶  Undo"))).clicked() { self.undo(false); ui.close(); }
                if ui.add_enabled(!self.st.redo.is_empty(), crate::touch::button(tr("↷  Redo"))).clicked() { self.undo(true); ui.close(); }
                ui.separator();
                let (nb, sec, pg) = (self.nb, self.sec, self.pg);
                let page = &self.store.notebooks[nb].sections[sec].pages[pg];
                let fav = self.st.p.favorites.contains(&page.id);
                if ui.button(tr(if fav { "★  Remove from favourites" } else { "☆  Add to favourites" })).clicked() {
                    self.st.nav.page_action = Some(PageAction::ToggleFav);
                    ui.close();
                }
                let heads = outline(page);
                if heads.len() >= 2 {
                    ui.menu_button(tr("☰  On this page"), |ui| outline_items(ui, page.id, &heads, &mut self.st));
                }
                let links = self.st.cache.backlinks.clone();
                let mut picked = None;
                ui.menu_button(tr("⋯  Page actions"), |ui| picked = page_menu(ui, page, &mut self.st, &links));
                if picked.is_some() { self.st.nav.page_action = picked; ui.close(); }
                ui.separator();
                if ui.button(tr("⛶  Writing mode")).tip("Hide every bar and write on the full screen (Esc or the handle at the top brings them back)").clicked() { self.set_writing_mode(true); ui.close(); }
                if self.st.focus.is_some() {
                    if ui.button(tr("⏱  Stop the timer")).clicked() { self.st.focus = None; ui.close(); }
                } else if ui.button(tr("⏱  Focus timer: 25 min")).clicked() {
                    self.st.focus = Some((now_f() + 25.0 * 60.0, false));
                    self.st.say("Focus time: 25 minutes. You've got this.");
                    ui.close();
                }
                if let Some((v, url, _)) = self.st.jobs.update.clone() {
                    if ui.button(RichText::new(tf!("⬆ Leaf Notes {v} is available", v = v.trim_start_matches('v'))).color(accent(ui))).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        ui.close();
                    }
                }
                if ui.button(tr("?  Help")).clicked() { self.st.modals.toggle(ActiveModal::Help); ui.close(); }
                if ui.button(tr("⚙  Settings")).clicked() { self.st.modals.toggle_settings(0); ui.close(); }
            });
        });
    }

    /// Whether the status message shows as a toast: always, except that writing mode lets only warnings through.
    pub(crate) fn status_toast(&self) -> bool {
        !self.st.status.is_empty()
            && self.st.status_age < 10.0
            && (!self.st.p.writing_mode || self.st.status.starts_with('⚠'))
    }

    /// Messages and running jobs as a pill floating over the bottom of the page (there is no status bar to put them in).
    pub(crate) fn toasts(&mut self, ui: &mut egui::Ui) {
        let now = now_f();
        let msg = self.status_toast();
        let tap = self
            .st
            .canvas
            .tap_undone
            .is_some_and(|(at, _)| now - at < 10.0);
        let del =
            self.st.nav.undo_delete.is_some_and(|t| now - t < 10.0) && !self.store.trash.is_empty();
        let busy =
            self.st.jobs.ai_busy() || self.st.jobs.transcribe.is_some() || self.st.jobs.bg_busy();
        if !(msg || tap || del || busy || self.st.focus.is_some()) {
            if self.st.canvas.tap_undone.is_some() {
                self.st.canvas.tap_undone = None;
            }
            return;
        }
        let r = ui.available_rect_before_wrap();
        let (fill, line) = (
            ui.visuals().extreme_bg_color,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
        let dark = ui.visuals().dark_mode;
        egui::Area::new(egui::Id::unique("toasts"))
            .order(egui::Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(Pos2::new(
                r.center().x,
                r.bottom() - 12.0 - self.st.audio.pill_lift,
            ))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(line)
                    .corner_radius(22)
                    .shadow(egui::Shadow {
                        offset: [0, 2],
                        blur: 14,
                        spread: 0,
                        color: Color32::from_black_alpha(if dark { 90 } else { 30 }),
                    })
                    .inner_margin(egui::Margin::symmetric(14, 0))
                    .show(ui, |ui| {
                        ui.set_max_width((r.width() - 32.0).max(120.0));
                        ui.spacing_mut().interact_size.y = TARGET;
                        ui.horizontal(|ui| {
                            ui.set_min_height(TARGET);
                            if msg {
                                let col = if self.st.status.starts_with('⚠') {
                                    danger_color(ui)
                                } else {
                                    accent(ui)
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&self.st.status).size(13.0).color(col),
                                    )
                                    .wrap(),
                                );
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(500));
                            }
                            self.undo_chips(ui);
                            self.busy_chips(ui);
                            if self.st.focus.is_some() {
                                self.focus_timer(ui);
                            }
                        });
                    });
            });
    }
}
