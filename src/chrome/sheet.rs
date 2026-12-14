//! One frame for every dialog, so none of them can be taller or wider than the room that is really left.
//!
//! On Android the window is drawn edge to edge, so egui's screen is the whole display: under the status bar, under
//! the navigation bar and under the soft keyboard. What a dialog may use is that screen minus `St::bars` (which
//! already holds the taller of the navigation bar and the keyboard), minus a 16 dp gap. This module turns that
//! into three things the dialogs share:
//!
//! * the **room** (`Fit`): where a dialog is centred, or where a phone's bottom sheet sits (right on top of the
//!   keyboard) and how tall it may get;
//! * a **scrolling frame** (`modal`): the body scrolls when the room runs out, on phones it is a full-width bottom
//!   sheet with 48 dp controls;
//! * `Reveal`: a text field that gains focus, or whose room shrinks because the keyboard came up, is scrolled
//!   into the middle of its scroll area when it isn't fully in view.
//!
//! The arithmetic is plain numbers (`Fit`) so it is tested on every platform, with and without a keyboard.
use eframe::egui::{self, Align, Align2, CornerRadius, Id, Rect, Response, Vec2};

/// What the rest of the app may not cover, in dp, on every side of a dialog.
pub(crate) const GAP: f32 = 16.0;
/// A phone's touch targets inside a dialog.
pub(crate) const PHONE_ACTION: f32 = 48.0;
/// The line egui draws around a window frame, on each side.
const STROKE: f32 = 1.0;

/// How a dialog wants to look.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    /// The content width it would like on a large screen.
    pub width: f32,
    /// Space between the frame and the content.
    pub margin: i8,
    pub radius: u8,
    /// Keep this far below the top of the room instead of centring (menus and search-like dialogs).
    pub top: Option<f32>,
    /// Wrap the body in a vertical scroll area (a dialog that scrolls inside itself says `false`).
    pub scroll: bool,
}

impl Spec {
    pub(crate) fn new(width: f32) -> Spec {
        Spec {
            width,
            margin: 22,
            radius: 18,
            top: None,
            scroll: true,
        }
    }
    pub(crate) fn margin(mut self, m: i8) -> Spec {
        self.margin = m;
        self
    }
    pub(crate) fn radius(mut self, r: u8) -> Spec {
        self.radius = r;
        self
    }
    pub(crate) fn top(mut self, gap: f32) -> Spec {
        self.top = Some(gap);
        self
    }
    pub(crate) fn no_scroll(mut self) -> Spec {
        self.scroll = false;
        self
    }
}

/// The screen, the room left in it, and whether this is a phone (which gets bottom sheets).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fit {
    pub screen: Rect,
    /// The screen without the status bar, the navigation bar or keyboard, and the display cutout.
    pub room: Rect,
    pub phone: bool,
}

impl Fit {
    /// `bars` is `[top, bottom, left, right]` as in `St::bars`.
    pub(crate) fn new(screen: Rect, bars: [f32; 4], phone: bool) -> Fit {
        let b = bars.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
        let min = screen.min + Vec2::new(b[2], b[0]);
        let max = screen.max - Vec2::new(b[3], b[1]);
        // never an upside-down rectangle, even when the keyboard is taller than the window
        let room = Rect::from_min_max(
            min,
            egui::pos2(max.x.max(min.x + 1.0), max.y.max(min.y + 1.0)),
        );
        Fit {
            screen,
            room,
            phone,
        }
    }

    pub(crate) fn of(ctx: &egui::Context, st: &crate::state::St) -> Fit {
        Fit::new(ctx.content_rect(), st.bars, st.nav.phone)
    }

    /// Width of the content inside the frame.
    pub(crate) fn width(&self, spec: &Spec) -> f32 {
        let chrome = 2.0 * (spec.margin as f32 + STROKE);
        if self.phone {
            (self.room.width() - chrome).max(120.0)
        } else {
            spec.width
                .min(self.room.width() - 2.0 * GAP - chrome)
                .max(120.0)
        }
    }

    /// Height of the content inside the frame (what a scroll area in it may take).
    pub(crate) fn max_h(&self, spec: &Spec) -> f32 {
        let top = if self.phone {
            0.0
        } else {
            spec.top.unwrap_or(0.0)
        };
        (self.room.height() - top - GAP - 2.0 * (spec.margin as f32 + STROKE)).max(60.0)
    }

    /// Where the area goes, as egui wants it: an anchor on the screen and an offset from there.
    fn anchor(&self, spec: &Spec) -> (Align2, Vec2) {
        let dx = self.room.center().x - self.screen.center().x;
        if self.phone {
            (
                Align2::CENTER_BOTTOM,
                Vec2::new(dx, self.room.bottom() - self.screen.bottom()),
            )
        } else if let Some(gap) = spec.top {
            (
                Align2::CENTER_TOP,
                Vec2::new(dx, self.room.top() + gap - self.screen.top()),
            )
        } else {
            (
                Align2::CENTER_CENTER,
                Vec2::new(dx, self.room.center().y - self.screen.center().y),
            )
        }
    }

    /// A phone's sheet is rounded at the top only.
    fn corners(&self, spec: &Spec) -> CornerRadius {
        if self.phone {
            CornerRadius {
                nw: spec.radius,
                ne: spec.radius,
                sw: 0,
                se: 0,
            }
        } else {
            CornerRadius::same(spec.radius)
        }
    }
}

fn resized_id() -> Id {
    Id::unique("sheet-resized")
}
fn height_id() -> Id {
    Id::unique("sheet-room-height")
}

/// A dialog: `body` gets the content ui and the height it may use. The frame fits in the room (centred, or on a
/// phone a bottom sheet standing on the keyboard) and, with `Spec::scroll`, scrolls when the body is taller.
pub(crate) fn modal<R>(
    ctx: &egui::Context,
    fit: Fit,
    id: Id,
    spec: Spec,
    body: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> egui::ModalResponse<R> {
    // did the room change since the last frame (keyboard up or down, rotation)? `Reveal` wants to know, this pass only
    let now = fit.room.height();
    let resized = ctx
        .data(|d| d.get_temp::<f32>(height_id()))
        .is_some_and(|before| (before - now).abs() > 0.5);
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        d.insert_temp(height_id(), now);
        d.insert_temp(resized_id(), (pass, resized));
    });

    let (align, offset) = fit.anchor(&spec);
    let area = egui::Modal::default_area(id).anchor(align, offset);
    let frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(egui::Margin::same(spec.margin))
        .corner_radius(fit.corners(&spec));
    let (width, max_h) = (fit.width(&spec), fit.max_h(&spec));
    egui::Modal::new(id)
        .area(area)
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            // An egui area lays out in the size it had last frame (400 dp tall the first time), so a scroll area in it
            // would never be given more room than that. Say what room there is.
            ui.set_max_height(max_h);
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ui.spacing_mut().scroll.bar_width = 5.0;
            if fit.phone {
                ui.spacing_mut().interact_size.y = PHONE_ACTION;
            }
            if spec.scroll {
                let out = egui::ScrollArea::vertical()
                    .id_salt((id, "sheet"))
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| body(ui, max_h));
                // how much of the body does not fit (a desktop-size room should never need this): tests read it
                let overflow = (out.content_size.y - out.inner_rect.height()).max(0.0);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(overflow_id(id), overflow));
                out.inner
            } else {
                body(ui, max_h)
            }
        })
}

/// How far the body of the dialog `id` runs over what its scroll area shows, in dp (0: it all fits). For tests.
#[cfg(test)]
pub(crate) fn overflow(ctx: &egui::Context, id: Id) -> Option<f32> {
    ctx.data(|d| d.get_temp::<f32>(overflow_id(id)))
}

fn overflow_id(id: Id) -> Id {
    Id::unique(("sheet-overflow", id))
}

/// A small action button (a row's Restore / Delete): the 48 dp one on a phone.
pub(crate) fn action(ui: &mut egui::Ui, fit: &Fit, label: impl Into<egui::WidgetText>) -> Response {
    ui.add(if fit.phone {
        crate::touch::button(label)
    } else {
        crate::touch::small_button(label)
    })
}

/// Scroll a text field into the middle of the scroll area it sits in when it gains focus, or when the room
/// shrinks under it (the keyboard came up after the tap), unless it is fully in view already.
pub(crate) trait Reveal {
    fn reveal(self) -> Self;
}

impl Reveal for Response {
    fn reveal(self) -> Self {
        let pass = self.ctx.cumulative_pass_nr();
        let resized = self
            .ctx
            .data(|d| d.get_temp::<(u64, bool)>(resized_id()))
            .is_some_and(|(at, r)| at == pass && r);
        let in_view = self.interact_rect.is_positive()
            && self.interact_rect.height() >= self.rect.height() - 0.5;
        if (self.gained_focus() || (self.has_focus() && resized)) && !in_view {
            self.scroll_to_me(Some(Align::Center));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(w: f32, h: f32) -> Rect {
        Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))
    }

    #[test]
    fn the_room_is_the_screen_without_bars_and_keyboard() {
        // bars: [top, bottom (taller of nav bar and keyboard), left, right]
        let f = Fit::new(screen(411.0, 891.0), [24.0, 300.0, 0.0, 0.0], true);
        assert_eq!(
            (f.room.top(), f.room.bottom(), f.room.left(), f.room.right()),
            (24.0, 591.0, 0.0, 411.0)
        );
    }

    #[test]
    fn a_keyboard_taller_than_the_window_never_makes_an_upside_down_room() {
        let f = Fit::new(screen(411.0, 300.0), [24.0, 900.0, 0.0, 0.0], true);
        assert!(f.room.is_positive());
        assert!(f.max_h(&Spec::new(400.0)) >= 60.0);
        let nan = Fit::new(screen(411.0, 300.0), [f32::NAN, -5.0, 0.0, 0.0], false);
        assert_eq!(nan.room, screen(411.0, 300.0));
    }

    #[test]
    fn a_dialog_never_outgrows_the_room_it_is_in() {
        for (w, h, bars, phone) in [
            (411.0, 891.0, [24.0, 0.0, 0.0, 0.0], true),
            (411.0, 891.0, [24.0, 330.0, 0.0, 0.0], true),
            (891.0, 411.0, [0.0, 210.0, 0.0, 0.0], true),
            (800.0, 1280.0, [24.0, 420.0, 0.0, 0.0], false),
            (1280.0, 800.0, [24.0, 330.0, 0.0, 0.0], false),
            (1280.0, 800.0, [0.0; 4], false),
        ] {
            let f = Fit::new(screen(w, h), bars, phone);
            for spec in [
                Spec::new(780.0),
                Spec::new(440.0).margin(12).radius(16),
                Spec::new(520.0).top(40.0),
            ] {
                let (cw, ch) = (f.width(&spec), f.max_h(&spec));
                let chrome = 2.0 * (spec.margin as f32 + STROKE);
                assert!(
                    cw + chrome <= f.room.width() - if phone { 0.0 } else { 2.0 * GAP } + 0.01,
                    "{w}x{h} {bars:?}: {cw} wide in {}",
                    f.room.width()
                );
                // 60 dp is the least a dialog is given (below that nothing is usable anyway)
                assert!(
                    ch + chrome + GAP <= f.room.height() + 0.01 || ch == 60.0,
                    "{w}x{h} {bars:?}: {ch} tall in {}",
                    f.room.height()
                );
            }
        }
    }

    #[test]
    fn a_phone_gets_a_full_width_sheet_on_the_keyboard_and_a_tablet_a_centred_card() {
        let spec = Spec::new(440.0);
        let phone = Fit::new(screen(411.0, 891.0), [24.0, 300.0, 0.0, 0.0], true);
        let (a, off) = phone.anchor(&spec);
        assert_eq!(a, Align2::CENTER_BOTTOM);
        assert_eq!(
            off,
            Vec2::new(0.0, -300.0),
            "its bottom edge is the keyboard's top edge"
        );
        assert_eq!(
            phone.width(&spec),
            411.0 - 2.0 * 23.0,
            "all the width there is"
        );
        let tab = Fit::new(screen(800.0, 1280.0), [24.0, 400.0, 0.0, 0.0], false);
        let (a, off) = tab.anchor(&spec);
        assert_eq!(a, Align2::CENTER_CENTER);
        assert_eq!(
            off.y,
            (24.0 + 880.0) / 2.0 - 640.0,
            "centred in what the keyboard leaves"
        );
        assert_eq!(
            tab.width(&spec),
            440.0,
            "a card keeps its size where it fits"
        );
    }

    #[test]
    fn a_dialog_pinned_near_the_top_follows_the_room() {
        let f = Fit::new(screen(1280.0, 800.0), [24.0, 330.0, 0.0, 0.0], false);
        let (a, off) = f.anchor(&Spec::new(520.0).top(40.0));
        assert_eq!((a, off), (Align2::CENTER_TOP, Vec2::new(0.0, 64.0)));
        assert!(f.max_h(&Spec::new(520.0).top(40.0)) < f.max_h(&Spec::new(520.0)));
    }

    #[test]
    fn a_cutout_or_side_bar_moves_the_sheet_sideways() {
        let f = Fit::new(screen(891.0, 411.0), [0.0, 0.0, 66.0, 0.0], true);
        assert_eq!(f.anchor(&Spec::new(400.0)).1.x, 33.0);
    }
}
