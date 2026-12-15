//! The capsule layout of a tablet or computer screen (Goodnotes 6 with Apple's glass):
//!
//! * Bar 1, the slim navigation capsule: sidebar toggle, `Notebook / Section`, the Pen | Type switch, the
//!   recorder (the microphone grows into a red pill with the time while it records), search, assistant, study
//!   and settings. A recording playing back is the small pill over the page, as on a phone.
//! * Bar 2, the one contextual tool capsule. Pen mode: undo and redo, the ink tools and Insert, then three
//!   colours and three widths right in the bar, so nothing has to float over the paper to change them. Type
//!   mode: the same place holds heading, bold, italic, list and checkbox, then maths, table and PDF / picture.
//!   It sits under Bar 1 (palm-safe) or at the bottom of the window (Settings › Appearance).
//!
//! Every target is 48 dp. Deeper settings (pen kind, every colour, pressure) open from a second tap on the
//! tool in hand, the way Goodnotes does it.

use super::{cap_btn, cap_div, cap_pill, cap_swatch, cap_thick, capsule, pal, CAP_H};
use crate::canvas::ink_style;
use crate::*;
use eframe::egui::{Align, Align2, FontId, Layout, Rect, Sense};

/// The three inline pen colours: ink, the accent teal and rust (shown lighter on a dark page).
pub(crate) const BAR_COLORS: [([u8; 4], &str); 3] = [([30, 41, 59, 255], "Ink"), ([15, 118, 110, 255], "Teal"), ([234, 88, 12, 255], "Rust")];
/// The three inline highlighter colours.
pub(crate) const BAR_HL: [([u8; 4], &str); 3] = [([253, 224, 71, 120], "Yellow"), ([134, 239, 172, 120], "Green"), ([249, 168, 212, 120], "Pink")];
/// Fine, medium and bold, per tool: (pen, highlighter, eraser) widths.
pub(crate) const WIDTHS: [(f32, f32, f32, &str); 3] = [(1.5, 10.0, 8.0, "Fine"), (2.5, 16.0, 16.0, "Medium"), (4.5, 26.0, 30.0, "Thick")];
/// The dot each width shows in the bar.
const DOTS: [f32; 3] = [5.0, 9.0, 13.0];
/// The widest a docked-at-the-bottom bar grows (it is centred, Apple Notes style).
const BOTTOM_MAX_W: f32 = 860.0;
/// Room between the last pane and the bottom edge (above Android's gesture bar).
pub(crate) const BOTTOM_CLEAR: f32 = 22.0;
/// Outer padding and the gutter between panes.
pub(crate) const GUTTER: f32 = 12.0;

/// Which of the three widths `w` is, if any.
pub(crate) fn width_slot(w: f32, pick: impl Fn(&(f32, f32, f32, &str)) -> f32) -> Option<usize> {
    WIDTHS.iter().position(|x| (pick(x) - w).abs() < 0.05)
}

impl NotesApp {
    /// Both bars (as panels, so the panes and the page lay out under them) and the search overlay.
    pub(crate) fn capsules(&mut self, ui: &mut egui::Ui) {
        // Ctrl+F (or the hardware keyboard's search key) asks for search: the overlay opens
        if self.st.nav.focus_id == Some(egui::Id::unique("search")) {
            self.st.nav.focus_id = None;
            self.open_spotlight();
        }
        let top = if self.st.bars[0] > 0.0 { 4 } else { 6 };
        let bottom = self.st.p.toolbar_bottom;
        // short of room (a tablet in portrait): 44 dp buttons, still a finger's width
        super::set_cap_tight(ui.ctx(), ui.available_width() < 900.0);
        egui::Panel::top("bar1")
            .show_separator_line(false)
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top, bottom: if bottom { 12 } else { 8 } }))
            .show(ui, |ui| self.nav_capsule(ui));
        let tools = |me: &mut Self, ui: &mut egui::Ui| {
            let p = pal(ui);
            capsule(ui, p.bar, 24).inner_margin(egui::Margin::symmetric(6, -1)).show(ui, |ui| {
                ui.set_height(CAP_H);
                ui.set_width(ui.available_width());
                me.tool_capsule(ui);
            });
        };
        if bottom {
            egui::Panel::bottom("bar2")
                .show_separator_line(false)
                .resizable(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: BOTTOM_CLEAR as i8 }))
                .show(ui, |ui| {
                    let w = ui.available_width().min(BOTTOM_MAX_W);
                    ui.vertical_centered(|ui| {
                        ui.set_max_width(w);
                        tools(self, ui);
                    });
                });
        } else {
            egui::Panel::top("bar2")
                .show_separator_line(false)
                .resizable(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 12 }))
                .show(ui, |ui| tools(self, ui));
        }
        if self.st.nav.spotlight {
            self.spotlight(ui.ctx());
        }
    }

    /// Bar 1.
    fn nav_capsule(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        capsule(ui, p.bar, 24).inner_margin(egui::Margin::symmetric(4, -1)).show(ui, |ui| {
            ui.set_height(CAP_H);
            ui.set_width(ui.available_width());
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let full = ui.ctx().content_rect().width();
                let shown = self.st.p.show_nav;
                if cap_btn(ui, icons::SIDEBAR, if shown { "Hide the notebooks (focus on the page)" } else { "Show the notebooks" }, false).clicked() {
                    self.st.p.show_nav = !shown;
                    if self.st.p.show_nav && full < 760.0 {
                        self.st.p.show_ai = false;
                    }
                    self.st.dirty = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if cap_btn(ui, icons::SETTINGS, "Settings", self.st.modals.has_settings()).clicked() {
                        self.st.modals.toggle_settings(0);
                    }
                    self.study_button(ui);
                    if cap_btn(ui, icons::SPARKLE, "Show or hide the AI assistant", self.st.p.show_ai).clicked() {
                        self.toggle_assistant(full);
                    }
                    if cap_btn(ui, icons::SEARCH, "Search all notes (Ctrl+F)", self.st.nav.spotlight).clicked() {
                        self.open_spotlight();
                    }
                    let split = self.st.p.split_with.is_some();
                    if cap_btn(
                        ui,
                        icons::COLUMNS,
                        if split { "Close split view (Ctrl+\\)" } else { "Split view: a second page beside this one (Ctrl+\\)" },
                        split,
                    )
                    .clicked()
                    {
                        self.toggle_split();
                    }
                    if let Some((_, url, notes)) = self.st.jobs.update.clone() {
                        let tip = if notes.is_empty() { tr("Download it").to_string() } else { format!("{notes}\n\n{}", tr("Click to download it.")) };
                        if cap_btn(ui, icons::UPDATE, &tip, false).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                    cap_div(ui);
                    self.recorder(ui);
                    ui.add_space(4.0);
                    self.mode_pill(ui);
                    ui.add_space(6.0);
                    self.attention_dot(ui);
                    self.crumb(ui);
                });
            });
        });
    }

    /// `Notebook / Section`, only when it fits whole (never cut off with an ellipsis).
    fn crumb(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let nb = self.store.notebooks[self.nb].name.clone();
        let sec = self.store.notebooks[self.nb].sections[self.sec].name.clone();
        let font = FontId::proportional(14.0);
        let g_nb = ui.painter().layout_no_wrap(nb.clone(), font.clone(), p.text2);
        let g_sl = ui.painter().layout_no_wrap("/".into(), font, p.text2);
        let g_sec = ui.painter().layout_no_wrap(sec.clone(), super::bold(14.0), p.text);
        let need = g_nb.size().x + g_sl.size().x + g_sec.size().x + 12.0 + 12.0;
        let room = ui.available_width();
        let (rect, r) = ui.allocate_exact_size(Vec2::new(room, CAP_H), Sense::hover());
        let full = need <= room;
        // a narrow bar keeps the section alone when that fits, else nothing
        let left = rect.left() + 8.0;
        let y = rect.center().y;
        if full {
            let mut x = left;
            for g in [g_nb, g_sl] {
                let w = g.size().x;
                ui.painter().galley(Pos2::new(x, y - g.size().y / 2.0), g, p.text2);
                x += w + 6.0;
            }
            ui.painter().galley(Pos2::new(x, y - g_sec.size().y / 2.0), g_sec, p.text);
        } else if g_sec.size().x + 16.0 <= room {
            ui.painter().galley(Pos2::new(left, y - g_sec.size().y / 2.0), g_sec, p.text);
        }
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{nb} / {sec}")));
    }

    /// The Pen | Type switch: a segmented pill, the chosen half in the accent colour.
    fn mode_pill(&mut self, ui: &mut egui::Ui) {
        let p = pal(ui);
        let typing = self.st.canvas.tool == Tool::Type;
        let font = super::bold(13.5);
        let opts = [(icons::TEXT_T, "Type", true), (icons::PENCIL, "Pen", false)];
        let widths: Vec<f32> = opts
            .iter()
            .map(|(_, l, _)| (ui.painter().layout_no_wrap(tr(l).to_string(), font.clone(), p.text).size().x + 16.0 + 6.0 + 28.0).max(72.0))
            .collect();
        let track_w = widths.iter().sum::<f32>() + 6.0;
        let (hit, _) = ui.allocate_exact_size(Vec2::new(track_w, CAP_H), Sense::hover());
        let track = Rect::from_center_size(hit.center(), Vec2::new(track_w, 36.0));
        ui.painter().rect_filled(track, 18.0, p.hover);
        // laid out right to left: Type is drawn first at the right end
        let mut x = track.right() - 2.0;
        let mut pick = None;
        for ((icon, label, is_type), w) in opts.iter().zip(widths) {
            let seg = Rect::from_min_max(Pos2::new(x - w, track.top() + 2.0), Pos2::new(x, track.bottom() - 2.0));
            x -= w + 2.0;
            let tap = Rect::from_min_max(Pos2::new(seg.left(), hit.top()), Pos2::new(seg.right(), hit.bottom()));
            let r = ui.interact(tap, ui.scope_id().with(("mode", *label)), Sense::click());
            let on = typing == *is_type;
            let col = if on {
                Color32::WHITE
            } else if r.hovered() {
                p.text
            } else {
                p.text2
            };
            if on {
                ui.painter().rect_filled(seg, 16.0, accent_base());
            }
            let text = tr(label);
            let g = ui.painter().layout_no_wrap(text.to_string(), font.clone(), col);
            let content = 16.0 + 6.0 + g.size().x;
            let x0 = seg.center().x - content / 2.0;
            ui.painter().text(Pos2::new(x0 + 8.0, seg.center().y), Align2::CENTER_CENTER, *icon, FontId::proportional(16.0), col);
            ui.painter().galley(Pos2::new(x0 + 22.0, seg.center().y - g.size().y / 2.0), g, col);
            super::focus_ring(ui, &r, seg, 16.0);
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, text));
            let r = r.tip(if *is_type { "Type: notes, headings and lists (T)" } else { "Pen: write and draw (P)" });
            if r.clicked() && !on {
                pick = Some(*is_type);
            }
        }
        match pick {
            Some(true) => self.enter_type_mode(),
            Some(false) => self.enter_pen_mode(),
            None => {}
        }
    }

    /// Type mode: the keyboard tools; the ink tool in hand is remembered for the way back.
    pub(crate) fn enter_type_mode(&mut self) {
        if self.st.canvas.tool != Tool::Type {
            self.st.nav.last_ink = Some(self.st.canvas.tool);
            self.st.canvas.tool = Tool::Type;
        }
    }

    /// Pen mode: the ink tool used last (the pen at first).
    pub(crate) fn enter_pen_mode(&mut self) {
        if self.st.canvas.tool == Tool::Type {
            self.st.canvas.tool = self.st.nav.last_ink.filter(|t| *t != Tool::Type).unwrap_or(Tool::Pen);
        }
    }

    /// The microphone; while recording it grows into a red pill with the time (tap to stop) and a flag to mark the moment.
    fn recorder(&mut self, ui: &mut egui::Ui) {
        let tip = "Record audio while you take notes; later, tap any note to hear what was said then";
        let Some((_, _, _, start)) = &self.st.audio.recorder else {
            if cap_btn(ui, icons::MIC, tip, false).clicked() {
                self.st.audio.rec_toggle = true;
            }
            return;
        };
        let secs = (now_f() - start) as u64;
        // right to left: the flag first, then the pill
        if cap_btn(ui, icons::FLAG, "Mark this moment (a note linked to it)", false).clicked() {
            self.mark_moment();
        }
        let red = Color32::from_rgb(200, 40, 38);
        let text = format!("{:02}:{:02}", secs / 60, secs % 60);
        let g = ui.painter().layout_no_wrap(text.clone(), super::bold(13.5), Color32::WHITE);
        let w = 16.0 + 14.0 + 8.0 + g.size().x + 8.0 + 14.0 + 14.0;
        let (hit, r) = ui.allocate_exact_size(Vec2::new(w, CAP_H), Sense::click());
        let pill = Rect::from_center_size(hit.center(), Vec2::new(w, 36.0));
        ui.painter().rect_filled(pill, 18.0, if r.hovered() { red.gamma_multiply(0.9) } else { red });
        let pulse = (ui.input(|i| i.time) * 2.0).sin() > 0.0;
        let mut x = pill.left() + 16.0;
        ui.painter().circle_filled(Pos2::new(x + 5.0, pill.center().y), 5.0, if pulse { Color32::WHITE } else { Color32::from_white_alpha(120) });
        x += 18.0;
        ui.painter().galley(Pos2::new(x, pill.center().y - g.size().y / 2.0), g.clone(), Color32::WHITE);
        x += g.size().x + 10.0;
        ui.painter().rect_filled(Rect::from_center_size(Pos2::new(x + 6.0, pill.center().y), Vec2::splat(11.0)), 2.0, Color32::WHITE);
        super::focus_ring(ui, &r, pill, 18.0);
        let label = tf!("Stop recording ({t})", t = text);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if r.tip("Stop recording").clicked() {
            self.st.audio.rec_toggle = true;
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
    }

    /// Only when something needs a look (not saved, a sync problem, syncing): a dot to tap for the words.
    fn attention_dot(&mut self, ui: &mut egui::Ui) {
        let sync_on = self.st.persist && self.st.sync_st.settings.on();
        let sync_err = sync_on && !self.st.sync_st.err.is_empty();
        let syncing = sync_on && self.st.sync_st.rx.is_some();
        if self.st.persist && !sync_err && !syncing {
            return;
        }
        let (words, col) = if !self.st.persist {
            (ti(icons::WARNING, "Not saved"), super::danger_color(ui))
        } else if sync_err {
            (ti(icons::WARNING, "Not synced"), super::danger_color(ui))
        } else {
            (ti(icons::SYNC, "Syncing…"), super::warn_color(ui))
        };
        let (rect, r) = ui.allocate_exact_size(Vec2::splat(CAP_H), Sense::click());
        // an icon, not a dot: a red dot next to the microphone would read as "recording"
        let icon = if sync_err || !self.st.persist { icons::WARNING } else { icons::SYNC };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(17.0), col);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &words));
        if r.on_hover_text(&words).clicked() {
            if sync_err {
                self.st.modals.open_settings(5);
            }
            self.st.say(words);
        }
    }

    /// Study: flashcards due today, decks, and decks made from the page.
    fn study_button(&mut self, ui: &mut egui::Ui) {
        let due = self.st.cache.due_now;
        let r = cap_btn(ui, icons::CARDS, "Study: review flashcards and make decks", self.st.modals.has_study());
        if due > 0 {
            let p = pal(ui);
            let n = if due > 99 { "99+".to_string() } else { due.to_string() };
            let g = ui.painter().layout_no_wrap(n, super::bold(10.0), Color32::WHITE);
            let badge = Rect::from_center_size(r.rect.center() + Vec2::new(10.0, -10.0), Vec2::new((g.size().x + 8.0).max(16.0), 16.0));
            ui.painter().rect_filled(badge, 8.0, accent_base());
            ui.painter().rect_stroke(badge, 8.0, EStroke::new(1.5, p.bar), egui::StrokeKind::Outside);
            ui.painter().galley(badge.center() - g.size() / 2.0, g, Color32::WHITE);
        }
        let page = &self.store.notebooks[self.nb].sections[self.sec].pages[self.pg];
        let (is_deck, n_cards) = (page.kind == PageKind::Deck, page.deck().len());
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(240.0);
            ui.spacing_mut().interact_size.y = crate::touch::tap(32.0);
            if ui.add_enabled(due > 0, egui::Button::new(tfi!(icons::ALARM, "Review due ({due_all})", due_all = due))).clicked() {
                self.start_review();
                ui.close();
            }
            if ui.add_enabled(is_deck && n_cards > 0, egui::Button::new(tfi!(icons::PLAY, "Study deck ({n_cards})", n_cards = n_cards))).clicked() {
                self.start_deck();
                ui.close();
            }
            ui.separator();
            if ui.button(ti(icons::PLUS, "New deck")).clicked() {
                self.new_deck("New deck", vec![]);
                ui.close();
            }
            if ui.add_enabled(!is_deck, egui::Button::new(ti(icons::CARDS, "Suggest cards"))).clicked() {
                self.deck_from_notes();
                ui.close();
            }
            if ui
                .add_enabled(!is_deck, egui::Button::new(ti(icons::STACK, "Study pack…")))
                .tip("Flashcards from this page's star flags and notes, as a deck or for Anki")
                .clicked()
            {
                self.open_study_pack();
                ui.close();
            }
            if ui.add_enabled(!is_deck, egui::Button::new(ti(icons::SPARKLE, "Cards with AI"))).clicked() {
                self.ai_cards();
                ui.close();
            }
        });
    }

    /// Bar 2: the tools of the mode in hand.
    fn tool_capsule(&mut self, ui: &mut egui::Ui) {
        let typing = self.st.canvas.tool == Tool::Type;
        let avail = ui.available_width();
        // what the mode needs side by side (as last drawn); a narrower window scrolls the bar sideways (no scroll bar, a finger drags)
        let need_key = egui::Id::unique(("bar2-need", format!("{:?}", self.st.canvas.tool), super::cap_w(ui) as i32));
        let need = ui.ctx().data(|d| d.get_temp::<f32>(need_key)).unwrap_or(0.0);
        let draw = |me: &mut Self, ui: &mut egui::Ui, room: f32| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let x0 = ui.cursor().left();
                if ui.add_enabled_ui(!me.st.undo.is_empty(), |ui| cap_btn(ui, icons::UNDO, "Undo (Ctrl+Z)", false)).inner.clicked() {
                    me.undo(false);
                }
                if ui.add_enabled_ui(!me.st.redo.is_empty(), |ui| cap_btn(ui, icons::REDO, "Redo (Ctrl+Y)", false)).inner.clicked() {
                    me.undo(true);
                }
                cap_div(ui);
                let gap = if typing { me.type_tools(ui, x0, room) } else { me.pen_tools(ui, x0, room) };
                let natural = ui.min_rect().right() - x0 - gap + 8.0;
                ui.ctx().data_mut(|d| d.insert_temp(need_key, natural));
            });
        };
        if avail >= need {
            draw(self, ui, avail);
        } else {
            egui::ScrollArea::horizontal()
                .id_salt("bar2-scroll")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true])
                .show(ui, |ui| draw(self, ui, need));
        }
    }

    /// Pen mode: the ink tools, Insert, then colour and width right in the bar.
    fn pen_tools(&mut self, ui: &mut egui::Ui, x0: f32, room: f32) -> f32 {
        let tool = self.st.canvas.tool;
        let dark = ui.visuals().dark_mode;
        // a second tap on the tool in hand opens its settings (every colour, pen kind, pressure)
        let mut opened: Option<egui::Response> = None;
        let pen_icon = match self.st.pen().kind {
            PenKind::Fountain | PenKind::Calligraphy => icons::PEN,
            _ => icons::PENCIL,
        };
        for (t, icon, tip) in [
            (Tool::Pen, pen_icon, "Pen (P). Tap again for every colour, the pen kind and pressure"),
            (Tool::Highlighter, icons::HIGHLIGHTER, "Highlighter (H). Tap again for more colours and the size"),
            (Tool::Eraser, icons::ERASER, "Eraser (E). Tap again for its size and what it erases"),
        ] {
            let r = cap_btn(ui, icon, tip, tool == t);
            if r.clicked() {
                if tool == t {
                    opened = Some(r.clone());
                } else {
                    self.st.canvas.tool = t;
                }
            }
            if tool == t && self.st.canvas.dock.flyout {
                opened = Some(r);
            }
        }
        let shape_on = matches!(tool, Tool::Shape(_));
        let r = cap_btn(ui, icons::SHAPES, "Shapes: line, arrow, box, circle", shape_on);
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(190.0);
            ui.spacing_mut().interact_size.y = crate::touch::tap(32.0);
            for (s, icon, label) in [
                (Shape::Line, icons::LINE, "Line"),
                (Shape::Arrow, icons::ARROW_UP_RIGHT, "Arrow"),
                (Shape::Rect, icons::RECTANGLE, "Box"),
                (Shape::Ellipse, icons::CIRCLE, "Circle"),
            ] {
                if ui.selectable_label(tool == Tool::Shape(s), ti(icon, label)).clicked() {
                    self.st.canvas.tool = Tool::Shape(s);
                    ui.close();
                }
            }
        });
        let r = cap_btn(ui, icons::LASSO, "Select ink (L): draw a loop around it, then drag, recolour or copy it", tool == Tool::Lasso);
        if r.clicked() {
            if tool == Tool::Lasso {
                opened = Some(r.clone());
            } else {
                self.st.canvas.tool = Tool::Lasso;
            }
        }
        if tool == Tool::Lasso && self.st.canvas.dock.flyout {
            opened = Some(r);
        }
        let ruler = self.st.canvas.ruler.on;
        if cap_btn(ui, icons::RULER, "Ruler: draw along its edge; drag to move, knob to turn", ruler).clicked() {
            self.st.canvas.ruler.on = !ruler;
        }
        let r = cap_btn(ui, icons::PLUS, "Insert: notes, maths, pictures, PDFs, pages", false);
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(230.0);
            ui.spacing_mut().interact_size.y = crate::touch::tap(32.0);
            self.insert_menu(ui);
        });
        // the right-hand group: colours and widths, or what to do with the selected ink; pushed to the bar's right
        // end by its width as last drawn (the first time, an estimate and a discarded frame)
        let sel = !self.st.canvas.selected.is_empty();
        let bw = super::cap_w(ui);
        let key = egui::Id::unique(("bar2-right", format!("{tool:?}"), bw as i32));
        let right = match ui.ctx().data(|d| d.get_temp::<f32>(key)) {
            Some(w) => w,
            None => {
                ui.ctx().request_discard("the tool bar measures its right-hand group");
                6.0 * bw + 17.0
            }
        };
        let used = ui.cursor().left() - x0;
        let gap = (room - used - right - 8.0).max(8.0);
        ui.add_space(gap);
        let start = ui.cursor().left();
        match tool {
            Tool::Eraser => {
                let opts =
                    [("Part of a stroke", "Erases only where you rub, like a real eraser"), ("Whole stroke", "Erases every stroke it touches, in one go")];
                for (i, (label, tip)) in opts.iter().enumerate() {
                    let on = self.st.p.erase_partial == (i == 0);
                    if cap_pill(ui, None, label, on).tip(*tip).clicked() {
                        self.st.p.erase_partial = i == 0;
                        self.st.dirty = true;
                    }
                }
                cap_div(ui);
                self.width_dots(ui, |w| w.2, |me| &mut me.st.p.eraser_size);
            }
            Tool::Lasso => {
                for (c, name) in BAR_COLORS {
                    let shown = c4(ink_style::display_color(c, dark));
                    if ui.add_enabled_ui(sel, |ui| cap_swatch(ui, shown, false, name)).inner.clicked() {
                        self.recolor_selected(c);
                    }
                }
                cap_div(ui);
                ui.add_enabled_ui(sel, |ui| {
                    if cap_btn(ui, icons::COPY, "Copy the selected ink (Ctrl+C)", false).clicked() {
                        self.copy_ink(ui.ctx(), false);
                    }
                    if cap_btn(ui, icons::SELECTION, "Duplicate", false).clicked() {
                        self.duplicate_selected_ink();
                    }
                    if cap_btn(ui, icons::TEXT_AA, "Turn the selected handwriting into typed text", false).clicked() {
                        self.ink_convert(false);
                    }
                });
                if sel {
                    if cap_btn(ui, icons::TRASH, "Delete the selected ink", false).clicked() {
                        self.delete_selected_ink();
                    }
                } else if ui
                    .add_enabled_ui(!self.st.canvas.ink_clip.is_empty(), |ui| cap_btn(ui, icons::PASTE, "Paste the copied ink (Ctrl+V)", false))
                    .inner
                    .clicked()
                {
                    self.paste_ink();
                }
            }
            Tool::Highlighter => {
                for (c, name) in BAR_HL {
                    let on = self.st.p.hl_color == c;
                    if cap_swatch(ui, c4([c[0], c[1], c[2], 255]), on, name).clicked() {
                        self.st.p.hl_color = c;
                        self.st.dirty = true;
                    }
                }
                cap_div(ui);
                self.width_dots(ui, |w| w.1, |me| &mut me.st.p.hl_width);
            }
            _ => {
                // the five favourite pens, then the inline colours and widths
                self.pen_slot_row(ui);
                cap_div(ui);
                let cur = self.st.pen().color;
                for (c, name) in BAR_COLORS {
                    let shown = c4(ink_style::display_color(c, dark));
                    let on = [cur[0], cur[1], cur[2]] == [c[0], c[1], c[2]];
                    if cap_swatch(ui, shown, on, name).clicked() {
                        self.st.pen().color = c;
                        if !matches!(self.st.canvas.tool, Tool::Pen | Tool::Shape(_)) {
                            self.st.canvas.tool = Tool::Pen;
                        }
                        self.st.dirty = true;
                    }
                }
                cap_div(ui);
                self.width_dots(ui, |w| w.0, |me| &mut me.st.pen().width);
            }
        }
        let w = ui.min_rect().right() - start;
        ui.ctx().data_mut(|d| d.insert_temp(key, w));
        if let Some(r) = opened {
            self.tool_options(ui, &r);
        }
        gap
    }

    /// Fine, medium, bold for the tool in hand.
    fn width_dots(&mut self, ui: &mut egui::Ui, pick: impl Fn(&(f32, f32, f32, &str)) -> f32, value: impl Fn(&mut Self) -> &mut f32) {
        let now = *value(self);
        let at = width_slot(now, &pick);
        for (i, w) in WIDTHS.iter().enumerate() {
            if cap_thick(ui, DOTS[i], at == Some(i), w.3).clicked() {
                *value(self) = pick(w);
                self.st.dirty = true;
            }
        }
    }

    /// The settings of the tool in hand, under its button (a second tap opened it; a tap elsewhere puts it away).
    fn tool_options(&mut self, ui: &mut egui::Ui, button: &egui::Response) {
        self.st.canvas.dock.flyout = true;
        let ctx = ui.ctx().clone();
        let below = !self.st.p.toolbar_bottom;
        let (pos, pivot) = if below {
            (button.rect.center_bottom() + Vec2::new(0.0, 6.0), Align2::CENTER_TOP)
        } else {
            (button.rect.center_top() - Vec2::new(0.0, 6.0), Align2::CENTER_BOTTOM)
        };
        let tool = self.st.canvas.tool;
        let area =
            egui::Area::new(egui::Id::unique("bar2-options")).order(egui::Order::Foreground).pivot(pivot).fixed_pos(pos).constrain(true).show(&ctx, |ui| {
                super::ink_dock::sheet_glass(ui).show(ui, |ui| {
                    ui.set_width(268.0);
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 10.0);
                    if tool == Tool::Pen {
                        self.my_pens(ui);
                    }
                    super::ink_dock::flyout_body(ui, &mut self.st, tool, 268.0, false);
                });
            });
        let rect = area.response.rect;
        let pressed_elsewhere =
            ctx.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| !rect.contains(p) && !button.rect.contains(p)));
        // a menu of the sheet (the pen kind) is a popup of its own: a tap in it is not \"elsewhere\"
        if pressed_elsewhere && !egui::Popup::is_any_open(&ctx) {
            self.st.canvas.dock.flyout = false;
        }
    }

    /// My pens: each kept pen (kind, colour, width) a tap away, the kind of the chosen one, and room for one more.
    fn my_pens(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(tr("My pens")).size(11.5).color(pal(ui).text2));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let n = self.st.p.pens.len();
            for i in 0..n {
                let pen = self.st.p.pens[i];
                let col = c4(ink_style::display_color(pen.color, ui.visuals().dark_mode));
                let r = super::pen_icon(ui, col, self.st.p.pen == i, Some(pen.kind)).tip(tf!(
                    "{name} · size {width}",
                    name = tr(pen.kind.name()),
                    width = format!("{:.1}", pen.width)
                ));
                if r.clicked() {
                    self.st.p.pen = i;
                    self.st.dirty = true;
                }
            }
            if ui
                .add(crate::touch::button(egui::RichText::new(icons::PLUS).size(16.0)).min_tap(Vec2::new(30.0, 54.0)).frame_when_inactive(false))
                .tip("Add a pen (starts as a copy of the chosen one)")
                .clicked()
            {
                let p = *self.st.pen();
                self.st.p.pens.push(p);
                self.st.p.pen = self.st.p.pens.len() - 1;
                self.st.dirty = true;
            }
        });
        ui.horizontal(|ui| {
            let kind = self.st.pen().kind;
            egui::ComboBox::from_id_salt("bar2-pen-kind").width(150.0).selected_text(tr(kind.name())).show_ui(ui, |ui| {
                for k in PenKind::ALL {
                    if ui.selectable_label(kind == k, tr(k.name())).clicked() {
                        self.st.pen().kind = k;
                        self.st.dirty = true;
                    }
                }
            });
            if self.st.p.pens.len() > 1 && ui.add(crate::touch::button(icons::TRASH).frame_when_inactive(false)).tip("Remove this pen from My pens").clicked() {
                let i = self.st.p.pen;
                self.st.p.pens.remove(i);
                self.st.p.pen = i.min(self.st.p.pens.len() - 1);
                self.st.dirty = true;
            }
        });
        ui.separator();
    }

    /// Type mode: text styles, then things to put on the page, then everything else in a menu.
    fn type_tools(&mut self, ui: &mut egui::Ui, x0: f32, room: f32) -> f32 {
        let target = self.st.canvas.editing.or(self.st.canvas.last_text);
        let text_kind = target.and_then(|id| self.page().blocks.iter().find(|b| b.id == id)).and_then(|b| {
            if let Kind::Text { heading, .. } = b.kind {
                Some(heading)
            } else {
                None
            }
        });
        let is_text = text_kind.is_some();
        let heading = text_kind.unwrap_or(0);
        if cap_pill(ui, None, "Heading", heading > 0).tip("Heading: makes the line a heading (again: normal text)").clicked() {
            if is_text {
                self.st.canvas.fmt = Some(Fmt::Heading(if heading > 0 { 0 } else { 1 }));
            } else {
                self.insert(Kind::Text { text: String::new(), heading: 1 });
            }
        }
        ui.add_enabled_ui(is_text, |ui| {
            if cap_pill(ui, None, "Bold", false).tip("Bold (Ctrl+B)").clicked() {
                self.st.canvas.fmt = Some(Fmt::Wrap("**"));
            }
            if cap_pill(ui, None, "Italic", false).tip("Italic (Ctrl+I)").clicked() {
                self.st.canvas.fmt = Some(Fmt::Wrap("*"));
            }
        });
        if cap_pill(ui, None, "List", false).tip("Bulleted list").clicked() {
            if is_text {
                self.st.canvas.fmt = Some(Fmt::Prefix("- "));
            } else {
                self.insert(Kind::Text { text: "- ".into(), heading: 0 });
            }
        }
        if cap_pill(ui, None, "Checkbox", false).tip("Checkbox list").clicked() {
            if is_text {
                self.st.canvas.fmt = Some(Fmt::Prefix("[ ] "));
            } else {
                self.insert(Kind::Checklist { items: vec![(false, String::new())] });
            }
        }
        cap_div(ui);
        if cap_pill(ui, None, "Math", false).tip("An equation (LaTeX), drawn as maths").clicked() {
            self.insert(Kind::Math { src: String::new() });
        }
        if cap_pill(ui, None, "Table", false).clicked() {
            self.insert(Kind::Table { rows: vec![vec![String::new(); 3]; 3] });
        }
        let r = cap_pill(ui, None, "PDF / Image", false).tip("Put a PDF's pages or a picture on the page");
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(220.0);
            ui.spacing_mut().interact_size.y = crate::touch::tap(32.0);
            if ui.button(ti(icons::FILE_PDF, "PDF or printout")).clicked() {
                self.pick_file(Ins::Printout);
                ui.close();
            }
            if ui.button(ti(icons::IMAGE, "Picture")).clicked() {
                self.pick_file(Ins::Picture);
                ui.close();
            }
            #[cfg(target_os = "android")]
            if ui.button(ti(icons::CAMERA, "Photo")).clicked() {
                self.st.picking_since = now_f();
                if let Err(e) = crate::droid::take_photo() {
                    self.st.warn(tf!("{e}", e = e));
                }
                ui.close();
            }
            if ui.button(ti(icons::PAPERCLIP, "Attach file")).clicked() {
                self.pick_file(Ins::Attach);
                ui.close();
            }
        });
        let used = ui.cursor().left() - x0;
        let gap = (room - used - super::cap_w(ui) - 8.0).max(8.0);
        ui.add_space(gap);
        let r = cap_btn(ui, icons::MORE, "More: other styles, tags, code, links and handwriting", false);
        egui::Popup::menu(&r).show(|ui| self.type_more(ui, target, is_text, heading));
        gap
    }

    /// The rest of the old Home and Insert tabs, for Type mode.
    fn type_more(&mut self, ui: &mut egui::Ui, target: Option<u64>, is_text: bool, heading: u8) {
        ui.set_min_width(250.0);
        ui.spacing_mut().interact_size.y = crate::touch::tap(30.0);
        ui.add_enabled_ui(is_text, |ui| {
            for (icon, label, f) in [
                (icons::PARAGRAPH, "Normal text", Fmt::Heading(0)),
                (icons::TEXT_H, "Heading 2", Fmt::Heading(2)),
                (icons::TEXT_B, "Strikethrough", Fmt::Wrap("~~")),
                (icons::HIGHLIGHTER, "Highlight (Ctrl+Shift+H)", Fmt::Wrap("==")),
                (icons::CODE, "Code (Ctrl+`)", Fmt::Wrap("`")),
                (icons::SIGMA, "Inline math (Ctrl+M)", Fmt::Wrap("$")),
                (icons::LIST_NUMBERS, "Numbered list", Fmt::Prefix("1. ")),
                (icons::QUOTE, "Quote", Fmt::Prefix("> ")),
            ] {
                let on = matches!(f, Fmt::Heading(h) if is_text && heading == h);
                if ui.selectable_label(on, ti(icon, label)).clicked() {
                    self.st.canvas.fmt = Some(f);
                    ui.close();
                }
            }
        });
        ui.separator();
        let tag = target.and_then(|id| self.page().blocks.iter().find(|b| b.id == id)).map(|b| b.tag);
        ui.add_enabled_ui(tag.is_some(), |ui| {
            for (t, icon, label) in
                [(Tag::Todo, icons::SQUARE, "To Do"), (Tag::Important, icons::STAR_FILL, "Important"), (Tag::Question, icons::QUESTION, "Question")]
            {
                let on = tag == Some(t) || (t == Tag::Todo && tag == Some(Tag::Done));
                if ui.selectable_label(on, ti(icon, label)).clicked() {
                    let page = self.page();
                    let snap = page.clone();
                    if let Some(b) = page.blocks.iter_mut().find(|b| Some(b.id) == target) {
                        b.tag = if on { Tag::None } else { t };
                    }
                    self.st.snap(&snap);
                    ui.close();
                }
            }
        });
        if ui.button(ti(icons::TAG, "Find tags")).tip("See every tagged note in all notebooks").clicked() {
            self.st.nav.tag_filter = Some(Tag::None);
            self.open_spotlight();
            ui.close();
        }
        ui.separator();
        for (icon, label, kind) in [
            (icons::PARAGRAPH, "Text", Kind::Text { text: String::new(), heading: 0 }),
            (icons::CODE, "Code", Kind::Code { lang: "text".into(), code: String::new() }),
            (icons::LINK, "Link", Kind::Link { url: "https://".into(), title: String::new() }),
            (icons::CLOCK, "Date & time", Kind::Text { text: super::format_date(now_secs(), true), heading: 0 }),
        ] {
            if ui.button(ti(icon, label)).clicked() {
                self.insert(kind);
                ui.close();
            }
        }
        ui.separator();
        if ui.button(ti(icons::TEXT_AA, "Ink to text")).tip("Turn handwriting (selected, or all on the page) into typed text — works offline").clicked() {
            self.ink_convert(false);
            ui.close();
        }
        if ui.button(ti(icons::SIGMA, "Ink to math")).tip("Turn handwritten math into a LaTeX equation — works offline").clicked() {
            self.ink_convert(true);
            ui.close();
        }
    }

    /// Give the selected ink one colour (a highlighter keeps its see-through-ness).
    pub(crate) fn recolor_selected(&mut self, c: [u8; 4]) {
        let sel = self.st.canvas.selected.clone();
        let page = self.page();
        let snap = page.clone();
        for s in page.strokes.iter_mut().filter(|s| sel.contains(&s.id)) {
            s.color = if s.highlighter { [c[0], c[1], c[2], s.color[3]] } else { c };
        }
        self.st.snap(&snap);
    }

    /// A copy of the selected ink, a little down and to the right, selected in its place.
    pub(crate) fn duplicate_selected_ink(&mut self) {
        let sel = self.st.canvas.selected.clone();
        let page = self.page();
        let snap = page.clone();
        let copies: Vec<Stroke> = page
            .strokes
            .iter()
            .filter(|s| sel.contains(&s.id))
            .map(|s| Stroke { id: new_id(), points: s.points.iter().map(|p| [p[0] + 24.0, p[1] + 24.0, p[2]]).collect(), ..s.clone() })
            .collect();
        let ids = copies.iter().map(|s| s.id).collect();
        page.strokes.extend(copies);
        self.st.snap(&snap);
        self.st.canvas.selected = ids;
    }

    pub(crate) fn open_spotlight(&mut self) {
        self.st.nav.spotlight = true;
        self.st.nav.search_open = true;
        self.st.nav.tasks = false;
        self.st.nav.focus_id = Some(egui::Id::unique("search-panel-input"));
    }

    fn close_spotlight(&mut self) {
        self.st.nav.spotlight = false;
        self.st.nav.search_open = false;
        self.st.nav.search.clear();
        self.st.nav.tag_filter = None;
    }

    /// Search over the middle of the window (Spotlight): type, see the pages with the words in context, tap one.
    fn spotlight(&mut self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let w = (screen.width() - 32.0).min(600.0);
        let h = (screen.height() * 0.62).clamp(220.0, 560.0);
        let v = ctx.global_style().visuals.clone();
        let paper = super::palette(v.dark_mode).paper;
        let modal = egui::Modal::new(egui::Id::unique("spotlight"))
            .backdrop_color(Color32::from_black_alpha(if v.dark_mode { 130 } else { 70 }))
            .frame(super::capsule_for(v.dark_mode, v.widgets.noninteractive.bg_stroke.color, paper, 22).inner_margin(14))
            .area(egui::Modal::default_area(egui::Id::unique("spotlight-area")).anchor(Align2::CENTER_TOP, Vec2::new(0.0, (screen.height() * 0.12).min(96.0))))
            .show(ctx, |ui| {
                ui.set_width(w - 28.0);
                ui.set_max_height(h);
                self.search_panel(ui);
            });
        let picked = !self.st.nav.search_open && self.st.nav.tag_filter.is_none();
        if modal.should_close() || picked || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.close_spotlight();
        }
    }
}

#[cfg(test)]
pub(crate) fn indirect_texts() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = BAR_COLORS.iter().chain(BAR_HL.iter()).map(|c| c.1).collect();
    v.extend(WIDTHS.iter().map(|w| w.3));
    v.extend([
        "Type",
        "Pen",
        "Hide the notebooks (focus on the page)",
        "Show the notebooks",
        "Type: notes, headings and lists (T)",
        "Pen: write and draw (P)",
        "Pen (P). Tap again for every colour, the pen kind and pressure",
        "Highlighter (H). Tap again for more colours and the size",
        "Eraser (E). Tap again for its size and what it erases",
        "Part of a stroke",
        "Whole stroke",
        "Erases only where you rub, like a real eraser",
        "Erases every stroke it touches, in one go",
        "Line",
        "Arrow",
        "Box",
        "Circle",
        "Normal text",
        "Heading 2",
        "Strikethrough",
        "Highlight (Ctrl+Shift+H)",
        "Code (Ctrl+`)",
        "Inline math (Ctrl+M)",
        "Numbered list",
        "Quote",
        "To Do",
        "Important",
        "Question",
        "Text",
        "Code",
        "Link",
        "Date & time",
        "Heading",
        "Bold",
        "Italic",
        "List",
        "Checkbox",
        "Math",
        "Table",
        "PDF / Image",
        "Undo (Ctrl+Z)",
        "Redo (Ctrl+Y)",
        "Shapes: line, arrow, box, circle",
        "Select ink (L): draw a loop around it, then drag, recolour or copy it",
        "Ruler: draw along its edge; drag to move, knob to turn",
        "Insert: notes, maths, pictures, PDFs, pages",
        "Copy the selected ink (Ctrl+C)",
        "Duplicate",
        "Turn the selected handwriting into typed text",
        "Delete the selected ink",
        "Paste the copied ink (Ctrl+V)",
        "More: other styles, tags, code, links and handwriting",
        "Study: review flashcards and make decks",
        "Show or hide the AI assistant",
        "Search all notes (Ctrl+F)",
        "Settings",
        "Record audio while you take notes; later, tap any note to hear what was said then",
        "Mark this moment (a note linked to it)",
        "Close",
        "Pause",
        "Play",
        "Linked from",
        "Page actions",
        "Outline — jump to a heading",
        "Add to favourites",
        "Remove from favourites",
        "Notebooks",
        "New notebook",
        "New page (Ctrl+N)",
        "Close split view (Ctrl+\\)",
        "Split view: a second page beside this one (Ctrl+\\)",
        "Close split view",
        "Swap: bring this page to the front to write on it",
        "Show another page here",
        "Divide the width like this",
    ]);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inline_widths_are_found_again_and_the_default_pen_is_medium() {
        assert_eq!(width_slot(2.5, |w| w.0), Some(1), "the first pen starts at the middle width");
        assert_eq!(width_slot(4.5, |w| w.0), Some(2));
        assert_eq!(width_slot(3.3, |w| w.0), None, "a width set with the slider is none of the three");
        assert_eq!(width_slot(16.0, |w| w.1), Some(1), "the highlighter's default width is its middle one");
    }

    #[test]
    fn the_first_inline_colour_is_the_first_pen() {
        assert_eq!(BAR_COLORS[0].0, default_pens()[0].color, "the ink dot is the colour a new notebook writes in");
    }

    #[test]
    fn every_inline_colour_shows_at_least_3_to_1_on_the_bar_and_the_paper_in_both_themes() {
        let rgba = |c: Color32| [c.r(), c.g(), c.b(), 255];
        for dark in [false, true] {
            let p = super::super::palette(dark);
            assert_eq!(dark.then(|| rgba(p.paper)), dark.then_some(ink_style::DARK_PAPER), "ink is measured against the real dark paper");
            for (c, name) in BAR_COLORS {
                let shown = ink_style::display_color(c, dark);
                for (surface, what) in [(p.bar, "bar"), (p.paper, "paper")] {
                    let k = ink_style::contrast(shown, rgba(surface));
                    assert!(k >= 3.0, "{name} {shown:?} on the {} {what}: {k:.2}:1", if dark { "dark" } else { "light" });
                }
            }
        }
        // dark mode shows the teal as a bright aqua, not the light theme's deep teal
        assert_ne!(ink_style::display_color(BAR_COLORS[1].0, true), BAR_COLORS[1].0);
    }
}
