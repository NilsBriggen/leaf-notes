//! Finger targets. On a touch layout every control has a hit rect of at least [`TOUCH_MIN`] dp each way, however
//! small its glyph is drawn, and neighbours keep [`TOUCH_GAP`] dp between them. egui only floors the *height* of a
//! button (`interact_size.y`), so the width is raised here, at the one place buttons are built.
//!
//! The layout is a property of the frame being drawn, set once per frame by [`set`]; it lives in a thread-local so
//! it needs no `ui` at hand and so parallel tests with different layouts never see each other's.
use eframe::egui::{self, Vec2};
use std::cell::Cell;

/// The smallest a finger target may be, in dp.
pub(crate) const TOUCH_MIN: f32 = 44.0;
/// The least air between two neighbouring finger targets, in dp.
pub(crate) const TOUCH_GAP: f32 = 6.0;

thread_local! { static TOUCH: Cell<bool> = const { Cell::new(false) }; }

/// Called every frame with whether the finger layout is on.
pub(crate) fn set(on: bool) {
    TOUCH.with(|t| t.set(on));
}

/// Whether the frame being drawn is a finger layout.
pub(crate) fn on() -> bool {
    TOUCH.with(Cell::get)
}

/// One length (a row height, a button side): `desktop`, or on a touch layout at least [`TOUCH_MIN`].
pub(crate) fn tap(desktop: f32) -> f32 {
    if on() {
        desktop.max(TOUCH_MIN)
    } else {
        desktop
    }
}

/// A control's size: `desktop`, or on a touch layout at least [`TOUCH_MIN`] each way.
pub(crate) fn tap_size(desktop: Vec2) -> Vec2 {
    if on() {
        desktop.max(Vec2::splat(TOUCH_MIN))
    } else {
        desktop
    }
}

/// The hit rect of a control drawn as `drawn`: the same, grown around its centre to [`TOUCH_MIN`] each way on a
/// touch layout (for `ui.interact` on something painted by hand).
pub(crate) fn hit(drawn: egui::Rect) -> egui::Rect {
    if on() {
        egui::Rect::from_center_size(drawn.center(), drawn.size().max(Vec2::splat(TOUCH_MIN)))
    } else {
        drawn
    }
}

/// The air between two neighbouring controls: `desktop`, or on a touch layout at least [`TOUCH_GAP`].
pub(crate) fn gap(desktop: f32) -> f32 {
    if on() {
        desktop.max(TOUCH_GAP)
    } else {
        desktop
    }
}

/// A button that is at least [`TOUCH_MIN`] wide and high on a touch layout (and as egui makes it elsewhere).
pub(crate) fn button<'a>(content: impl egui::IntoAtoms<'a>) -> egui::Button<'a> {
    egui::Button::new(content).min_size(tap_size(Vec2::ZERO))
}

/// `Button::min_tap`: a minimum size that never drops under [`TOUCH_MIN`] on a touch layout.
pub(crate) trait TapExt {
    fn min_tap(self, desktop: Vec2) -> Self;
}

/// A link to `url`: egui's own on a mouse layout; on a finger layout an underlined button, so it has a 44 dp target.
pub(crate) fn link_to(
    ui: &mut egui::Ui,
    text: impl Into<egui::RichText>,
    url: &str,
) -> egui::Response {
    if !on() {
        return ui.hyperlink_to(text.into(), url);
    }
    let colour = ui.visuals().hyperlink_color;
    let r = ui
        .add(button(text.into().color(colour).underline()).frame(false))
        .on_hover_text(url);
    if r.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    r
}

/// `ui.small_button` on a mouse layout; a full-size button on a finger layout.
pub(crate) fn small_button<'a>(content: impl egui::IntoAtoms<'a>) -> egui::Button<'a> {
    if on() {
        button(content)
    } else {
        egui::Button::new(content).small()
    }
}

impl TapExt for egui::Button<'_> {
    fn min_tap(self, desktop: Vec2) -> Self {
        self.min_size(tap_size(desktop))
    }
}

impl TapExt for egui::TextEdit<'_> {
    fn min_tap(self, desktop: Vec2) -> Self {
        self.min_size(tap_size(desktop))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_grow_only_on_a_touch_layout() {
        set(false);
        assert_eq!(tap(28.0), 28.0);
        assert_eq!(tap_size(Vec2::new(24.0, 60.0)), Vec2::new(24.0, 60.0));
        set(true);
        assert_eq!(tap(28.0), TOUCH_MIN);
        assert_eq!(tap(60.0), 60.0);
        assert_eq!(tap_size(Vec2::new(24.0, 60.0)), Vec2::new(TOUCH_MIN, 60.0));
        set(false);
    }
}
