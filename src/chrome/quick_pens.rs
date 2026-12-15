//! The favourite pen slots in Bar 2 and the S Pen's radial quick palette (see `pen_slots` for the rules).

use super::pen_slots::{self, Press, RadialHit, SlotPress, SLOTS};
use super::{cap_w, pal, CAP_DISC, CAP_H};
use crate::canvas::ink_style;
use crate::*;
use eframe::egui::{Align2, FontId, Rect, Sense};

/// The icon a pen kind shows on its slot.
fn kind_icon(k: PenKind) -> &'static str {
    match k {
        PenKind::Fountain | PenKind::Calligraphy => icons::PEN,
        PenKind::Ballpoint | PenKind::Pencil => icons::PENCIL,
        PenKind::Marker => icons::HIGHLIGHTER,
    }
}

/// A slot's pen: a disc of its colour with its kind on it and a bar as thick as its line under it; an empty
/// slot is a dashed ring with a plus. `r` is the disc's radius.
pub(crate) fn paint_slot(ui: &egui::Ui, center: Pos2, slot: Option<&Pen>, on: bool, r: f32) {
    let p = pal(ui);
    let painter = ui.painter();
    match slot {
        Some(pen) => {
            let col = c4(ink_style::display_color(pen.color, ui.visuals().dark_mode));
            let col = Color32::from_rgb(col.r(), col.g(), col.b());
            painter.circle_filled(center, r, col);
            let lum = 0.2126 * col.r() as f32 + 0.7152 * col.g() as f32 + 0.0722 * col.b() as f32;
            if ui.visuals().dark_mode && lum < 80.0 {
                painter.circle_stroke(center, r, EStroke::new(1.0, Color32::from_white_alpha(120)));
            }
            let glyph = if lum > 150.0 { Color32::from_rgb(20, 28, 24) } else { Color32::WHITE };
            painter.text(center - Vec2::new(0.0, r * 0.12), Align2::CENTER_CENTER, kind_icon(pen.kind), FontId::proportional(r * 0.95), glyph);
            // the width: a short bar along the bottom of the disc
            let t = (pen.width * 0.55).clamp(1.0, 3.5);
            let y = center.y + r * 0.55;
            painter.line_segment([Pos2::new(center.x - r * 0.4, y), Pos2::new(center.x + r * 0.4, y)], EStroke::new(t, glyph));
            if on {
                painter.circle_stroke(center, r + 2.0, EStroke::new(2.0, p.bar));
                painter.circle_stroke(center, r + 4.0, EStroke::new(2.0, p.text));
            }
        }
        None => {
            let n = 20;
            for k in 0..n {
                if k % 2 == 0 {
                    let a0 = k as f32 / n as f32 * std::f32::consts::TAU;
                    let a1 = (k + 1) as f32 / n as f32 * std::f32::consts::TAU;
                    let q = |a: f32| center + Vec2::new(a.cos(), a.sin()) * (r - 1.0);
                    painter.line_segment([q(a0), q(a1)], EStroke::new(1.5, p.text2));
                }
            }
            painter.text(center, Align2::CENTER_CENTER, icons::PLUS, FontId::proportional(r * 0.9), p.text2);
        }
    }
}

/// What a slot says to a screen reader and in its tooltip.
fn slot_label(i: usize, slot: Option<&Pen>) -> String {
    match slot {
        Some(pen) => tf!(
            "Favourite pen {n}: {name}, size {width}. Tap to write with it, hold to keep the pen in hand here, drag to reorder",
            n = i + 1,
            name = tr(pen.kind.name()),
            width = format!("{:.1}", pen.width)
        ),
        None => tf!("Favourite pen {n}: empty. Tap to keep the pen in hand here", n = i + 1),
    }
}

impl NotesApp {
    /// Write with the pen of slot `i` (an empty slot keeps the pen in hand instead).
    pub(crate) fn use_slot(&mut self, i: usize) {
        let Some(pen) = self.st.p.pen_slots.get(i).copied().flatten() else {
            self.keep_in_slot(i);
            return;
        };
        match self.st.p.pens.iter().position(|p| pen_slots::same(p, &pen)) {
            Some(k) => self.st.p.pen = k,
            None => *self.st.pen() = pen,
        }
        if !matches!(self.st.canvas.tool, Tool::Pen | Tool::Shape(_)) {
            self.st.canvas.tool = Tool::Pen;
        }
        self.st.dirty = true;
    }

    /// Keep the pen in hand in slot `i`.
    pub(crate) fn keep_in_slot(&mut self, i: usize) {
        if i >= SLOTS {
            return;
        }
        let pen = *self.st.pen();
        self.st.p.pen_slots[i] = Some(pen);
        self.st.dirty = true;
        self.st.say(tf!("Kept this pen as favourite {n}.", n = i + 1));
    }

    /// Bar 2: the five favourite pens (tap, hold, drag; right-click for a menu).
    pub(crate) fn pen_slot_row(&mut self, ui: &mut egui::Ui) {
        let w = cap_w(ui);
        let x0 = ui.cursor().left();
        let now = ui.input(|i| i.time);
        let pen_now = *self.st.pen();
        let on = matches!(self.st.canvas.tool, Tool::Pen | Tool::Shape(_)).then(|| pen_slots::active(&self.st.p.pen_slots, &pen_now)).flatten();
        let dragging = self.st.canvas.slot_press.filter(|p| p.dragging).map(|p| p.slot);
        let mut rects = [Rect::NOTHING; SLOTS];
        let mut menu: Option<(usize, bool)> = None;
        for (i, rect_out) in rects.iter_mut().enumerate() {
            let slot = self.st.p.pen_slots[i];
            let (rect, r) = ui.allocate_exact_size(Vec2::new(w, CAP_H), Sense::click_and_drag());
            *rect_out = rect;
            if dragging != Some(i) {
                if r.hovered() && on != Some(i) {
                    ui.painter().circle_filled(rect.center(), CAP_DISC, pal(ui).hover);
                }
                paint_slot(ui, rect.center(), slot.as_ref(), on == Some(i), 14.0);
            }
            super::focus_ring(ui, &r, rect.shrink(2.0), rect.width() / 2.0);
            let label = slot_label(i, slot.as_ref());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on == Some(i), &label));
            let r = r.on_hover_text(&label);
            let pressed_here = ui.input(|inp| inp.pointer.primary_pressed() && inp.pointer.press_origin().is_some_and(|p| rect.contains(p)));
            if pressed_here && self.st.canvas.slot_press.is_none() {
                let origin = ui.input(|inp| inp.pointer.press_origin()).unwrap_or(rect.center());
                self.st.canvas.slot_press = Some(SlotPress::new(i, now, origin));
            }
            // the keyboard: Enter or Space on a focused slot is a tap
            if r.has_focus() && ui.input(|inp| inp.key_pressed(Key::Enter) || inp.key_pressed(Key::Space)) {
                self.use_slot(i);
            }
            r.context_menu(|ui| {
                ui.set_min_width(220.0);
                if ui.button(ti(icons::PLUS, "Keep the pen in hand here")).clicked() {
                    menu = Some((i, true));
                    ui.close();
                }
                if slot.is_some() && ui.button(ti(icons::TRASH, "Empty this slot")).clicked() {
                    menu = Some((i, false));
                    ui.close();
                }
            });
        }
        match menu {
            Some((i, true)) => self.keep_in_slot(i),
            Some((i, false)) => {
                self.st.p.pen_slots[i] = None;
                self.st.dirty = true;
            }
            None => {}
        }
        let Some(mut press) = self.st.canvas.slot_press else {
            return;
        };
        if egui::Popup::is_any_open(ui.ctx()) {
            // a right-click menu took the press
            self.st.canvas.slot_press = None;
            return;
        }
        let (pos, down) = ui.input(|inp| (inp.pointer.latest_pos().unwrap_or(press.origin), inp.pointer.primary_down()));
        match press.step(now, pos, down) {
            Press::Tap => self.use_slot(press.slot),
            Press::Hold => self.keep_in_slot(press.slot),
            Press::Drag => {
                let to = pen_slots::drop_index(x0, w, pos.x);
                if down {
                    // the slot follows the finger; a line shows where it lands
                    let p = pal(ui);
                    let x = rects[to].center().x + if to > press.slot { w / 2.0 } else { -w / 2.0 };
                    if to != press.slot {
                        let y = rects[to].center().y;
                        ui.painter().line_segment([Pos2::new(x, y - 14.0), Pos2::new(x, y + 14.0)], EStroke::new(2.0, accent(ui)));
                    }
                    let c = Pos2::new(pos.x.clamp(rects[0].left(), rects[SLOTS - 1].right()), rects[0].center().y);
                    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("slot-drag"));
                    let painter = ui.ctx().layer_painter(layer);
                    painter.circle_filled(c + Vec2::new(0.0, 3.0), 19.0, Color32::from_black_alpha(40));
                    painter.circle_filled(c, 19.0, p.bar);
                    let slot = self.st.p.pen_slots[press.slot];
                    let ghost = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(Rect::from_center_size(c, Vec2::splat(40.0))));
                    paint_slot(&ghost, c, slot.as_ref(), false, 14.0);
                } else if to != press.slot {
                    pen_slots::move_slot(&mut self.st.p.pen_slots, press.slot, to);
                    self.st.dirty = true;
                }
            }
            Press::Pending => {}
        }
        if down {
            self.st.canvas.slot_press = Some(press);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        } else {
            self.st.canvas.slot_press = None;
        }
    }

    /// Open the radial quick palette around `at` (screen position).
    pub(crate) fn open_radial(&mut self, ctx: &egui::Context, at: Pos2) {
        self.st.canvas.radial = Some((pen_slots::clamp_center(at, ctx.content_rect()), ctx.input(|i| i.time)));
    }

    /// The radial quick palette: the five favourite pens round a close button, where the S Pen's barrel tap
    /// (or a middle click, or Q) asked for it.
    pub(crate) fn radial_palette(&mut self, ctx: &egui::Context) {
        let Some((c, opened)) = self.st.canvas.radial else {
            return;
        };
        let c = pen_slots::clamp_center(c, ctx.content_rect());
        let now = ctx.input(|i| i.time);
        let pen_now = *self.st.pen();
        let on = pen_slots::active(&self.st.p.pen_slots, &pen_now);
        let mut pick: Option<usize> = None;
        let mut close = false;
        let size = Vec2::splat(pen_slots::RADIAL_R * 2.0);
        let area = egui::Area::new(egui::Id::unique("radial-palette")).order(egui::Order::Foreground).fixed_pos(c - size / 2.0).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let p = pal(ui);
            let painter = ui.painter();
            let dark = ui.visuals().dark_mode;
            // a round glass sheet: shadow, body, bright rim
            painter.add(
                egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if dark { 140 } else { 46 }) }
                    .as_shape(Rect::from_center_size(c, size), pen_slots::RADIAL_R as u8),
            );
            painter.circle_filled(c, pen_slots::RADIAL_R, p.bar);
            painter.circle_stroke(c, pen_slots::RADIAL_R - 0.5, EStroke::new(1.0, p.rim));
            painter.circle_stroke(c, pen_slots::RADIAL_RING, EStroke::new(1.0, p.div));
            for (i, spot) in pen_slots::radial_spots(c, pen_slots::RADIAL_RING).into_iter().enumerate() {
                let slot = self.st.p.pen_slots[i];
                let hit = Rect::from_center_size(spot, Vec2::splat(pen_slots::RADIAL_BTN));
                let r = ui.interact(hit, ui.scope_id().with(("radial", i)), Sense::click());
                if r.hovered() || r.has_focus() {
                    ui.painter().circle_filled(spot, pen_slots::RADIAL_BTN / 2.0, p.hover);
                }
                paint_slot(ui, spot, slot.as_ref(), on == Some(i), 15.0);
                super::focus_ring(ui, &r, hit.shrink(2.0), pen_slots::RADIAL_BTN / 2.0);
                let label = slot_label(i, slot.as_ref());
                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on == Some(i), &label));
                if r.on_hover_text(&label).clicked() {
                    pick = Some(i);
                }
            }
            let hub = Rect::from_center_size(c, Vec2::splat(pen_slots::RADIAL_HUB * 2.0));
            let r = ui.interact(hub, ui.scope_id().with("radial-hub"), Sense::click());
            ui.painter().circle_filled(c, pen_slots::RADIAL_HUB, if r.hovered() { p.hover } else { p.pane });
            ui.painter().circle_stroke(c, pen_slots::RADIAL_HUB, EStroke::new(1.0, p.div));
            ui.painter().text(c, Align2::CENTER_CENTER, icons::CLOSE, FontId::proportional(18.0), p.text);
            super::focus_ring(ui, &r, hub, pen_slots::RADIAL_HUB);
            let label = tr("Close the quick palette");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            if r.on_hover_text(label).clicked() {
                close = true;
            }
            rect
        });
        // a press anywhere else puts it away (not the press that opened it)
        let outside = ctx
            .input(|i| i.pointer.any_pressed() && now > opened && i.pointer.press_origin().is_some_and(|q| pen_slots::radial_hit(c, q) == RadialHit::Outside));
        if let Some(i) = pick {
            self.use_slot(i);
            close = true;
        }
        if close || outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.st.canvas.radial = None;
        }
        let _ = area;
    }
}
