//! Writing mode: every bar is hidden and the page fills the screen.
//!
//!   * hidden: the title bar, the toolbar, the status bar, the notebook and assistant panes, the page's breadcrumb row
//!     and the audio bar. On Android the system bars go too (the edge-to-edge window then simply grows);
//!   * kept: the page, its title, messages that need attention (⚠), and the lecture audio as a pill. While a
//!     recording runs the pill is red and has the time, ⚑ and ■, because the title bar's timer is gone;
//!   * back: a translucent 40 dp handle hangs at the top of the page; tap it, or swipe down from it or from the top
//!     edge of the page, to bring everything back. Esc, Android's Back, F11 and the ⛶ button do the same;
//!   * optionally it starts by itself after a stretch of writing (Settings ▸ General), and it is remembered.

use crate::*;
use eframe::egui::{Align2, Id, Order, Rect, Sense};

/// Height of the handle's finger target, in dp.
const HANDLE: f32 = 40.0;
/// Width of the handle's finger target, in dp.
const HANDLE_W: f32 = 96.0;
/// Room kept above the page for the handle where the page has its own title row (the handle hangs in it).
const GAP: f32 = 36.0;
/// How far down a swipe has to go to count, in dp.
const SWIPE: f32 = 24.0;
/// Writing that pauses for longer than this (seconds) starts a new stretch for "start by itself".
const PAUSE: f64 = 20.0;

impl NotesApp {
    /// Hides every bar (or brings them back). The side panels are remembered and restored.
    pub(crate) fn set_writing_mode(&mut self, on: bool) {
        if on == self.st.p.writing_mode {
            return;
        }
        self.st.p.writing_mode = on;
        self.st.dirty = true;
        self.st.nav.write_since = None;
        self.st.nav.ribbon_sheet = false;
        if on {
            self.st.nav.wm_saved = Some((self.st.p.show_nav, self.st.p.show_ai));
            (self.st.p.show_nav, self.st.p.show_ai) = (false, false);
            self.st.nav.search_open = false;
        } else if let Some((nav, ai)) = self.st.nav.wm_saved.take() {
            (self.st.p.show_nav, self.st.p.show_ai) = (nav, ai);
        } else if !self.st.p.show_nav && !self.st.p.show_ai {
            // started in writing mode (the saved settings have the panes hidden and `wm_saved` is not saved): what the width gives
            (self.st.p.show_nav, self.st.p.show_ai) = (!self.st.nav.narrow, false);
        }
    }

    /// Leaving through the handle (or a swipe): the toolbar comes back with the rest where the layout has one to unfold.
    fn leave_writing_mode(&mut self) {
        self.set_writing_mode(false);
        if self.st.nav.compact {
            self.st.p.ribbon_open = true;
        }
    }

    /// Room kept above the page for the handle, in dp (a phone's title lives in the title bar, so its page starts at the top).
    pub(crate) fn writing_gap(&self) -> f32 {
        if self.st.nav.phone {
            0.0
        } else {
            GAP
        }
    }

    /// Once a frame, before anything is drawn: something that asks for a side panel (search, the notebook shortcut, a
    /// rotation to a wide screen) ends writing mode, which would otherwise hide what was asked for.
    pub(crate) fn writing_step(&mut self) {
        if !self.st.p.writing_mode {
            return;
        }
        self.st.nav.ribbon_sheet = false;
        if self.st.p.show_nav || self.st.p.show_ai {
            self.st.nav.wm_saved = None;
            self.set_writing_mode(false);
        }
    }

    /// The handle, and a swipe down from the top edge of the page: both bring the bars back. `page` is the free part of
    /// the window (what the page occupies).
    pub(crate) fn writing_handle(&mut self, ctx: &egui::Context, page: Rect) {
        // not while a stroke is under way, under a dialog, or in a PDF export's photograph
        if !self.st.p.writing_mode
            || self.st.canvas.current.is_some()
            || !self.st.modals.is_empty()
            || self.st.canvas.capture.is_some()
            || !page.is_positive()
        {
            return;
        }
        let gap = self.writing_gap();
        let mut leave = false;
        // the swipe strip: the gap above a tablet's page (nothing is written there, so it costs the page nothing)
        if gap > 0.0 {
            let strip = Rect::from_min_size(page.min, egui::vec2(page.width(), gap));
            egui::Area::new(Id::unique("writing-edge"))
                .order(Order::Foreground)
                .fixed_pos(strip.min)
                .show(ctx, |ui| {
                    let r = ui.allocate_rect(strip, Sense::drag());
                    r.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Button,
                            true,
                            tr("Swipe down to show the bars"),
                        )
                    });
                    leave |= swiped(ui, &r);
                });
        }
        // the handle itself: a pill centred on the page column, 40 dp tall as a target, much smaller to look at
        let pill_h = if gap > 0.0 { gap - 6.0 } else { 20.0 };
        egui::Area::new(Id::unique("writing-handle"))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(Pos2::new(page.center().x, page.top()))
            .show(ctx, |ui| {
                let v = ui.visuals();
                let (fill, line, ink) = (
                    v.extreme_bg_color,
                    v.widgets.noninteractive.bg_stroke.color,
                    v.weak_text_color(),
                );
                let (rect, r) =
                    ui.allocate_exact_size(Vec2::new(HANDLE_W, HANDLE), Sense::click_and_drag());
                let pill = Rect::from_min_size(
                    rect.min + Vec2::new(16.0, 0.0),
                    Vec2::new(HANDLE_W - 32.0, pill_h),
                );
                // translucent: the page shows through, and a hover or a press makes it clearer
                let a = if r.is_pointer_button_down_on() {
                    235
                } else if r.hovered() {
                    200
                } else {
                    120
                };
                let faint = |c: Color32| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
                ui.painter().rect(
                    pill,
                    egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 12,
                        se: 12,
                    },
                    faint(fill),
                    egui::Stroke::new(1.0, faint(line)),
                    egui::StrokeKind::Inside,
                );
                let c = pill.center();
                let chevron = vec![
                    c + Vec2::new(-6.0, -2.5),
                    c + Vec2::new(0.0, 3.0),
                    c + Vec2::new(6.0, -2.5),
                ];
                ui.painter().add(egui::Shape::line(
                    chevron,
                    egui::Stroke::new(2.0, faint(ink)),
                ));
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Show the bars"))
                });
                leave |= r.clicked() || swiped(ui, &r);
            });
        if leave {
            self.leave_writing_mode();
        }
    }

    /// Writing mode by itself: after `writing_auto_secs` of writing (strokes or typing, pauses under 20 s are part of
    /// it) the bars go away. Never in the middle of a stroke, under a dialog or with a menu open. Leaving by hand
    /// starts the count again.
    pub(crate) fn writing_auto(&mut self, ctx: &egui::Context) {
        let secs = self.st.p.writing_auto_secs as f64;
        if secs <= 0.0 || self.st.p.writing_mode {
            self.st.nav.write_since = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        // `typed` is only looked at here: the toolbar's auto-fold takes it afterwards
        let active = self.st.canvas.current.is_some() || self.st.canvas.typed;
        if active {
            if self.st.nav.write_since.is_none() || now - self.st.nav.write_last > PAUSE {
                self.st.nav.write_since = Some(now);
            }
            self.st.nav.write_last = now;
        }
        let Some(since) = self.st.nav.write_since else {
            return;
        };
        if now - self.st.nav.write_last > PAUSE {
            self.st.nav.write_since = None;
        } else if now - since >= secs {
            if self.st.canvas.current.is_none()
                && self.st.modals.is_empty()
                && !egui::Popup::is_any_open(ctx)
                && self.st.canvas.capture.is_none()
            {
                self.set_writing_mode(true);
            }
        } else {
            // look again when the stretch could be long enough (the app sleeps between inputs)
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (since + secs - now).clamp(0.2, 5.0),
            ));
        }
    }
}

/// A drag that has gone down by more than [`SWIPE`] dp from where it began.
fn swiped(ui: &egui::Ui, r: &egui::Response) -> bool {
    r.dragged()
        && matches!((ui.input(|i| i.pointer.press_origin()), r.interact_pointer_pos()), (Some(a), Some(b)) if b.y - a.y > SWIPE)
}
