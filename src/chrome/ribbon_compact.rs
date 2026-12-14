//! The toolbar on touch screens (compact chrome): folded away by default, folded again after the first stroke or
//! keystroke, and on a phone just one row of the tools used most.
//!
//!   * open or folded, the toolbar takes no room from the page: open, it floats over the top of the page (so folding
//!     it never moves the page under the pen); folded, a small ▾ handle floats there. Tap the handle, or swipe
//!     down from it, to bring the toolbar back (the tab chip in the title bar does the same);
//!   * phone: a one-row strip (type, pen, eraser, undo, insert, more) instead of the scrolling ribbon; "More" slides
//!     up a sheet with every tab, and the tab chip's tabs open that sheet too;
//!   * tablet: the ribbon as on the desktop, but with a faded edge instead of chevrons and a scroll bar;
//!   * once the writing pauses (about 1.5 s after the last stroke ended or the last key was typed; never in the middle of
//!     a stroke, and not under a dialog, a menu or the keyboard), the toolbar folds away again.

use super::compact::TABS;
use super::fold_timer::FoldInput;
use super::ribbon::paint_edge_fade;
use crate::*;
use eframe::egui::{Align2, FontId, Id, Order, Rect, RichText, Sense};

/// Height of a finger target in the strip, in dp.
const BTN: f32 = 44.0;

/// Height kept above a tablet's page for the folded toolbar's handle, in dp.
const HANDLE_GAP: f32 = 36.0;

/// An icon over a one-word caption in a cell of `w` x 44 dp, like the ribbon's buttons.
fn strip_btn(ui: &mut egui::Ui, w: f32, icon: &str, label: &str, selected: bool) -> egui::Response {
    let label = tr(label);
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, BTN), Sense::click());
    let v = ui.visuals();
    let on = ui.is_enabled();
    let pill = rect.shrink2(Vec2::new(2.0, 1.0));
    if selected {
        ui.painter().rect_filled(pill, 8.0, v.selection.bg_fill);
    } else if r.hovered() && on {
        ui.painter()
            .rect_filled(pill, 8.0, v.widgets.hovered.weak_bg_fill);
    }
    let col = if !on {
        v.weak_text_color()
    } else if selected {
        accent(ui)
    } else {
        v.text_color()
    };
    ui.painter().text(
        rect.center_top() + Vec2::new(0.0, 15.0),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(19.0),
        col,
    );
    ui.painter().text(
        rect.center_bottom() - Vec2::new(0.0, 8.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.5),
        if on {
            v.text_color()
        } else {
            v.weak_text_color()
        },
    );
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, on, selected, label));
    r
}

impl NotesApp {
    /// Whether the toolbar is folded away on a touch layout, so the handle has its place at the top of the page.
    pub(crate) fn ribbon_folded(&self) -> bool {
        self.st.nav.compact && !self.st.p.ribbon_open && !self.st.canvas.typing_kb
    }

    /// Whether the handle is drawn: not while a stroke is under way and not under a dialog.
    pub(crate) fn ribbon_handle_shown(&self) -> bool {
        self.ribbon_folded()
            && !self.st.p.writing_mode
            && self.st.canvas.current.is_none()
            && self.st.modals.is_empty()
    }

    /// Room kept above the page for the handle where the page has its own title row (tablet): the handle hangs in
    /// that gap, so it never covers the title or takes its taps. A phone's title lives in the title bar instead.
    /// The gap is the same whether the toolbar is open, folded or hidden by the keyboard, and in writing mode (which
    /// has the same gap for its own handle): the page starts at one place, so it never slides under a stroke.
    pub(crate) fn ribbon_handle_gap(&self) -> f32 {
        if self.st.p.writing_mode {
            return self.writing_gap();
        }
        if self.st.nav.compact && !self.st.nav.phone {
            HANDLE_GAP
        } else {
            0.0
        }
    }

    /// The folded toolbar's handle: a small pill centred on the page column (not the screen: the notebook panes may
    /// sit beside it), hanging from the top of the page.
    pub(crate) fn ribbon_handle(&mut self, ctx: &egui::Context, page: Rect) {
        if !self.ribbon_handle_shown() {
            return;
        }
        // the pill hangs in the gap above the page; the finger target is the gap plus a little of the page's top margin,
        // which is as far down as it can go without reaching the title (a tablet's page has its own title row)
        let pill_h = if self.st.nav.phone {
            22.0
        } else {
            HANDLE_GAP - 6.0
        };
        let mut show = false;
        egui::Area::new(Id::unique("ribbon-handle"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(Pos2::new(page.center().x, page.top()))
            .show(ctx, |ui| {
                let (fill, line, ink) = (ui.visuals().extreme_bg_color, ui.visuals().widgets.noninteractive.bg_stroke, ui.visuals().weak_text_color());
                let (rect, r) = ui.allocate_exact_size(Vec2::new(72.0, BTN), Sense::click_and_drag());
                let pill = Rect::from_min_size(rect.min + Vec2::new(8.0, 0.0), Vec2::new(56.0, pill_h));
                let (bg, glyph) = if r.is_pointer_button_down_on() { (ui.visuals().widgets.active.weak_bg_fill, ui.visuals().strong_text_color()) } else { (fill, ink) };
                ui.painter().rect(pill, egui::CornerRadius { nw: 0, ne: 0, sw: 11, se: 11 }, bg, line, egui::StrokeKind::Inside);
                ui.painter().text(pill.center(), Align2::CENTER_CENTER, "▾", FontId::proportional(15.0), glyph);
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Show the toolbar")));
                // a tap, or a swipe down from the handle
                let swiped = r.dragged() && matches!((ui.input(|i| i.pointer.press_origin()), r.interact_pointer_pos()), (Some(a), Some(b)) if b.y - a.y > 12.0);
                show = r.clicked() || swiped;
            });
        if show {
            self.st.p.ribbon_open = true;
            self.st.dirty = true;
        }
    }

    /// Folds the toolbar away once the person has been writing and then pauses: [`crate::RIBBON_FOLD_IDLE_SECS`] after
    /// the last stroke (or eraser / lasso drag) ended or the last key was typed. Never at the moment a stroke ends (the
    /// toolbar would vanish under the pen mid-sentence), never during a stroke, and not while a dialog, a menu or
    /// the keyboard is up or a finger is on the toolbar. The rules are in [`super::fold_timer`].
    pub(crate) fn ribbon_autohide(&mut self, ctx: &egui::Context) {
        let inking = self.st.canvas.current.is_some();
        let (down, origin, now) =
            ctx.input(|i| (i.pointer.any_down(), i.pointer.press_origin(), i.time));
        let toolbar = self.toolbar_rect(ctx);
        let on_toolbar = origin.is_some_and(|p| toolbar.is_some_and(|r| r.contains(p)));
        // a press on the floating toolbar itself is the toolbar's, not a drag on the page
        let dragging = matches!(self.st.canvas.tool, Tool::Eraser | Tool::Lasso)
            && down
            && origin.is_some_and(|p| self.st.canvas.sheet.contains(p) && !on_toolbar);
        let busy = inking || dragging;
        let ended = std::mem::replace(&mut self.st.nav.was_inking, busy) && !busy;
        let typed = std::mem::take(&mut self.st.canvas.typed);
        if !(self.st.nav.compact && self.st.p.ribbon_autohide && self.st.p.ribbon_open) {
            self.st.nav.fold.cancel();
            return;
        }
        let held = !self.st.modals.is_empty()
            || egui::Popup::is_any_open(ctx)
            || self.st.canvas.typing_kb
            || self.st.nav.ribbon_sheet
            || self.st.canvas.capture.is_some()
            || (down && on_toolbar);
        if self.st.nav.fold.step(
            now,
            FoldInput {
                busy,
                ended,
                typed,
                held,
            },
        ) {
            self.st.p.ribbon_open = false;
        } else if let Some(left) = self.st.nav.fold.remaining(now) {
            // the app sleeps between inputs: wake up when the pause is over
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.05)));
        }
    }

    /// Where the floating toolbar is drawn over the page right now (none when it is folded away or hidden).
    pub(crate) fn toolbar_rect(&self, ctx: &egui::Context) -> Option<Rect> {
        let shown = self.st.nav.compact
            && self.st.p.ribbon_open
            && !self.st.p.writing_mode
            && !self.st.canvas.typing_kb;
        shown
            .then(|| ctx.memory(|m| m.area_rect(Id::unique("ribbon-float"))))
            .flatten()
    }

    /// The toolbar of a touch layout: it floats over the top of the page and takes no room from it, so folding or
    /// unfolding it (a pause in the writing, a tap on the handle) never moves the page under the pen. `page` is
    /// the free part of the window (what the page occupies). What it covers is the top of the page while it is open;
    /// the page's own first lines are still reachable by scrolling, and the toolbar folds away by itself once the
    /// person writes.
    pub(crate) fn ribbon_float(&mut self, ctx: &egui::Context, page: Rect) {
        if !self.st.nav.compact || self.st.p.writing_mode || !page.is_positive() {
            return;
        }
        if !self.st.p.ribbon_open || self.st.canvas.typing_kb {
            self.st.nav.ribbon_sheet = false;
            return;
        }
        let phone = self.st.nav.phone;
        let (desk, dark) = (
            ctx.global_style().visuals.panel_fill,
            ctx.global_style().visuals.dark_mode,
        );
        let margin = if phone {
            egui::Margin {
                left: 6,
                right: 6,
                top: 0,
                bottom: 6,
            }
        } else {
            egui::Margin {
                left: 14,
                right: 14,
                top: 0,
                bottom: 6,
            }
        };
        let frame = egui::Frame::new()
            .fill(desk)
            .inner_margin(margin)
            .corner_radius(egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: 14,
                se: 14,
            })
            .shadow(egui::Shadow {
                offset: [0, 2],
                blur: 10,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 110 } else { 36 }),
            });
        egui::Area::new(Id::unique("ribbon-float"))
            .order(Order::Foreground)
            .fixed_pos(page.min)
            .constrain(false)
            .show(ctx, |ui| {
                ui.set_width(page.width());
                frame.show(ui, |ui| {
                    if phone {
                        self.strip_row(ui)
                    } else {
                        self.ribbon_row(ui)
                    }
                });
            });
        if phone && self.st.nav.ribbon_sheet {
            self.ribbon_sheet(ctx);
        }
    }

    /// The phone's toolbar: the tools used most, one tap each.
    fn strip_row(&mut self, ui: &mut egui::Ui) {
        card(ui)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let fold_w = BTN - 4.0;
                    // evenly spread on a phone, but not in 200 dp-wide cells when it lies on its side
                    let cell = ((ui.available_width() - fold_w) / 6.0).floor().min(104.0);
                    let tool = self.st.canvas.tool;
                    for (t, icon, label, tip) in [
                        (Tool::Type, "Aa", "Type", "Type and select (T)"),
                        (
                            Tool::Pen,
                            "✏",
                            "Pen",
                            "Pen (P). Pen colours and sizes are under More",
                        ),
                        (Tool::Eraser, "⌫", "Eraser", "Eraser (E)"),
                    ] {
                        let on = tool == t || (t == Tool::Pen && tool == Tool::Highlighter);
                        if strip_btn(ui, cell, icon, label, on).tip(tip).clicked() {
                            self.st.canvas.tool = t;
                        }
                    }
                    let can_undo = !self.st.undo.is_empty();
                    if ui
                        .add_enabled_ui(can_undo, |ui| strip_btn(ui, cell, "↶", "Undo", false))
                        .inner
                        .tip("Undo (Ctrl+Z)")
                        .clicked()
                    {
                        self.undo(false);
                    }
                    let insert = strip_btn(ui, cell, "+", "Insert", false)
                        .tip("Put something on the page: a note, a table, a picture, an equation");
                    egui::Popup::menu(&insert).show(|ui| {
                        ui.spacing_mut().interact_size.y = BTN;
                        ui.set_min_width(220.0);
                        let max_h = (ui.ctx().content_rect().height() * 0.7).max(200.0);
                        egui::ScrollArea::vertical()
                            .max_height(max_h)
                            .show(ui, |ui| self.insert_menu(ui));
                    });
                    let more = strip_btn(ui, cell, "⋯", "More", self.st.nav.ribbon_sheet).tip(
                        "Every tab of the toolbar: pens, colours, shapes, text, AI, study, view",
                    );
                    if more.clicked() {
                        self.st.nav.ribbon_sheet = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let fold = ui.add(
                            crate::touch::button(
                                RichText::new("⌃")
                                    .size(16.0)
                                    .color(ui.visuals().weak_text_color()),
                            )
                            .frame_when_inactive(false)
                            .min_tap(Vec2::new(fold_w, BTN)),
                        );
                        if fold.tip("Fold the toolbar away").clicked() {
                            self.st.p.ribbon_open = false;
                        }
                    });
                });
            });
    }

    /// What the Insert button offers: the same things as the Insert tab, as a list a finger can hit.
    fn insert_menu(&mut self, ui: &mut egui::Ui) {
        use crate::model::Kind;
        let item = |ui: &mut egui::Ui, icon: &str, label: &str| {
            ui.button(format!("{icon}  {}", tr(label))).clicked()
        };
        if item(ui, "¶", "Text") {
            self.insert(Kind::Text {
                text: String::new(),
                heading: 0,
            });
            ui.close();
        }
        if item(ui, "☑", "Checklist") {
            self.insert(Kind::Checklist {
                items: vec![(false, String::new())],
            });
            ui.close();
        }
        if item(ui, "▦", "Table") {
            self.insert(Kind::Table {
                rows: vec![vec![String::new(); 3]; 3],
            });
            ui.close();
        }
        if item(ui, "{ }", "Code") {
            self.insert(Kind::Code {
                lang: "text".into(),
                code: String::new(),
            });
            ui.close();
        }
        if item(ui, "∑", "Equation") {
            self.insert(Kind::Math { src: String::new() });
            ui.close();
        }
        ui.separator();
        if item(ui, "🖼", "Picture") {
            self.pick_file(Ins::Picture);
            ui.close();
        }
        #[cfg(target_os = "android")]
        if item(ui, "📷", "Photo") {
            self.st.picking_since = now_f();
            if let Err(e) = crate::droid::take_photo() {
                self.st.say(tf!("⚠ {e}", e = e));
            }
            ui.close();
        }
        if item(ui, "📄", "Printout") {
            self.pick_file(Ins::Printout);
            ui.close();
        }
        if item(ui, "📎", "Attach file") {
            self.pick_file(Ins::Attach);
            ui.close();
        }
        if item(ui, "🔗", "Link") {
            self.insert(Kind::Link {
                url: "https://".into(),
                title: String::new(),
            });
            ui.close();
        }
        ui.separator();
        if item(ui, "🕓", "Date & time") {
            self.insert(Kind::Text {
                text: super::format_date(now_secs(), true),
                heading: 0,
            });
            ui.close();
        }
        if item(ui, "+", "Blank page") {
            self.new_page(None);
            ui.close();
        }
    }

    /// "More": every tab of the toolbar in a sheet that slides up from the bottom. Tapping outside closes it, and so
    /// does picking another tool or starting a note (the person wants to write now).
    pub(super) fn ribbon_sheet(&mut self, ctx: &egui::Context) {
        let mut before = (self.st.canvas.tool, self.st.canvas.editing);
        let screen = ctx.content_rect();
        let v = ctx.global_style().visuals.clone();
        let frame = egui::Frame::new()
            .fill(v.extreme_bg_color)
            .stroke(v.widgets.noninteractive.bg_stroke)
            .corner_radius(egui::CornerRadius {
                nw: 18,
                ne: 18,
                sw: 0,
                se: 0,
            })
            .inner_margin(egui::Margin {
                left: 12,
                right: 12,
                top: 8,
                bottom: 10,
            });
        let id = Id::unique("ribbon-sheet");
        let area = egui::Modal::default_area(id)
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -self.st.bars[1]));
        let modal = egui::Modal::new(id)
            .area(area)
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(70))
            .show(ctx, |ui| {
                ui.set_width((screen.width() - 24.0).max(200.0));
                // touch rows, as in the toolbar on a tablet
                ui.spacing_mut().interact_size.y = 30.0;
                ui.spacing_mut().button_padding.y = 5.0;
                // a grab bar, so it looks like a sheet
                let (bar, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_center_size(bar.center(), Vec2::new(36.0, 4.0)),
                    2.0,
                    ui.visuals().widgets.noninteractive.bg_stroke.color,
                );
                ui.horizontal_wrapped(|ui| {
                    // six chips on one line on a phone; they wrap rather than run off the screen in a longer language
                    ui.spacing_mut().interact_size.y = BTN;
                    ui.spacing_mut().button_padding.x = 7.0;
                    ui.spacing_mut().item_spacing.x = crate::touch::gap(3.0);
                    let names = self.tab_names();
                    for (t, name) in TABS.iter().zip(&names) {
                        if ui.selectable_label(*t == self.st.tab, name).clicked() {
                            self.choose_sheet_tab(*t);
                            // arming the pen for Draw is not "picking another tool"
                            before = (self.st.canvas.tool, self.st.canvas.editing);
                        }
                    }
                });
                ui.add_space(4.0);
                let tab_key = self.st.tab as u8;
                let out = egui::ScrollArea::horizontal()
                    .id_salt(("ribbon-sheet-scroll", tab_key))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = crate::touch::gap(2.0);
                            self.ribbon_tab(ui);
                        });
                    });
                let max_x = (out.content_size.x - out.inner_rect.width()).max(0.0);
                let off = out.state.clamped_offset().x;
                let bg = ui.visuals().extreme_bg_color;
                if max_x > 4.0 && off > 2.0 {
                    paint_edge_fade(ui.painter(), out.inner_rect, true, bg);
                }
                if max_x > 4.0 && off < max_x - 2.0 {
                    paint_edge_fade(ui.painter(), out.inner_rect, false, bg);
                }
            });
        if modal.should_close() || (self.st.canvas.tool, self.st.canvas.editing) != before {
            self.st.nav.ribbon_sheet = false;
        }
    }

    /// A tab picked in the sheet (Draw from Type arms the pen, as the tab row does).
    fn choose_sheet_tab(&mut self, t: Tab) {
        self.st.tab = t;
        if t == Tab::Draw && self.st.canvas.tool == Tool::Type {
            self.st.canvas.tool = Tool::Pen;
        }
    }
}
