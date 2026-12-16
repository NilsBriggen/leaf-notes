//! How ink looks, apart from where it is: the colour it shows on the current page theme (the stored colour
//! never changes), how hard a press has to be for a thick line, and how a tilted highlighter widens.
//! All plain numbers in, numbers out, so it can be tested without a screen.

use crate::model::{PenKind, Stroke};

/// Ink at or below this brightness (0..=255) all but vanishes on a dark page.
const DARK_PAGE_MIN_LUMA: f32 = 60.0;
/// Ink at or above this brightness vanishes on a light page.
const LIGHT_PAGE_MAX_LUMA: f32 = 215.0;
/// The brightness dark-but-coloured ink is lifted to on a dark page.
const LIFTED_LUMA: f32 = 150.0;
/// Colours whose strongest and weakest channel are closer than this are "black, grey or white".
const NEUTRAL_SPREAD: u8 = 40;
/// What black and dark-grey ink shows as on a dark page (a soft white, not the glare of pure white).
const PAPER_WHITE_INK: [u8; 3] = [226, 230, 228];
/// What white and light-grey ink shows as on a light page.
const PAPER_BLACK_INK: [u8; 3] = [38, 42, 40];

/// Perceived brightness of a colour, 0..=255.
pub(crate) fn luma(c: [u8; 4]) -> f32 {
    0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32
}

fn is_neutral(c: [u8; 4]) -> bool {
    let hi = c[0].max(c[1]).max(c[2]);
    let lo = c[0].min(c[1]).min(c[2]);
    hi - lo < NEUTRAL_SPREAD
}

/// The colour to *paint* ink of stored colour `color` with on a dark or a light page. Black and dark grey
/// show soft white on a dark page (white and light grey show near-black on a light one), dark colours keep
/// their hue but are lifted until they can be read, and everything else is left alone. The transparency
/// always stays. The stored colour is never touched: the notes read the same after a theme change.
pub(crate) fn display_color(color: [u8; 4], dark_page: bool) -> [u8; 4] {
    let a = color[3];
    let l = luma(color);
    if dark_page && l < DARK_PAGE_MIN_LUMA {
        if is_neutral(color) {
            let [r, g, b] = PAPER_WHITE_INK;
            return [r, g, b, a];
        }
        // the smallest step towards white that reaches the target brightness
        let t = ((LIFTED_LUMA - l) / (255.0 - l)).clamp(0.0, 1.0);
        let lift = |v: u8| (v as f32 + (255.0 - v as f32) * t).round() as u8;
        return [lift(color[0]), lift(color[1]), lift(color[2]), a];
    }
    if !dark_page && l > LIGHT_PAGE_MAX_LUMA && is_neutral(color) {
        let [r, g, b] = PAPER_BLACK_INK;
        return [r, g, b, a];
    }
    if dark_page {
        if let Some((_, twin)) = DARK_TWINS.iter().find(|(c, _)| c[..] == color[..3]) {
            return [twin[0], twin[1], twin[2], a];
        }
        // Mid-tone ink, coloured or grey (the slate pencil), gets lighter until it reads as well as text:
        // a pencil turns light graphite, never vanishes into the dark page.
        if contrast(color, DARK_PAPER) < DARK_INK_CONTRAST {
            return if is_neutral(color) { lighten(color) } else { brighten(color) };
        }
    }
    color
}

/// A grey (or the slate of the pencil) mixed towards white by the smallest step that reads on a dark page:
/// it stays a grey with its faint tint, where an HSL lift would turn slate into a saturated blue.
fn lighten(c: [u8; 4]) -> [u8; 4] {
    let mix = |t: f32| {
        let up = |v: u8| (v as f32 + (255.0 - v as f32) * t).round() as u8;
        [up(c[0]), up(c[1]), up(c[2]), c[3]]
    };
    (0..=100).map(|i| mix(i as f32 / 100.0)).find(|&out| contrast(out, DARK_PAPER) >= DARK_INK_CONTRAST).unwrap_or(mix(1.0))
}

/// The dark-theme paper ink is measured against (the brightest of the dark surfaces, so the hardest case).
pub(crate) const DARK_PAPER: [u8; 4] = [39, 49, 44, 255];
/// Mid-tone coloured ink (blue, red) is brightened on a dark page until it reads as well as text (WCAG AA).
const DARK_INK_CONTRAST: f32 = 4.5;
/// Designed dark-page twins of the app's own colours: the accent teal shows as the bright aqua of the dark
/// mockup (Tailwind teal-300) rather than the nearest colour that merely passes.
const DARK_TWINS: [([u8; 3], [u8; 3]); 1] = [([15, 118, 110], [94, 234, 212])];

/// WCAG relative luminance of an sRGB colour, 0..=1.
pub(crate) fn rel_luminance(c: [u8; 4]) -> f32 {
    let ch = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

/// WCAG contrast ratio of two colours (1..=21).
pub(crate) fn contrast(a: [u8; 4], b: [u8; 4]) -> f32 {
    let (x, y) = (rel_luminance(a), rel_luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The same hue and saturation, lighter: the smallest step in HSL lightness that makes the ink read on a
/// dark page (blue 37,99,235 becomes a soft cornflower, not a washed-out grey).
fn brighten(c: [u8; 4]) -> [u8; 4] {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let l0 = (hi + lo) / 2.0;
    let d = hi - lo;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l0 - 1.0).abs()) };
    let h = if d == 0.0 {
        0.0
    } else if hi == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if hi == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let from_hsl = |l: f32| {
        let ch = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = ch * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
        let m = l - ch / 2.0;
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (ch, x, 0.0),
            1 => (x, ch, 0.0),
            2 => (0.0, ch, x),
            3 => (0.0, x, ch),
            4 => (x, 0.0, ch),
            _ => (ch, 0.0, x),
        };
        [r, g, b].map(|v| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8)
    };
    let mut l = l0;
    loop {
        let [r, g, b] = from_hsl(l);
        let out = [r, g, b, c[3]];
        if contrast(out, DARK_PAPER) >= DARK_INK_CONTRAST || l >= 0.95 {
            return out;
        }
        l += 0.01;
    }
}

/// Highlighter ink keeps its colour but is a little more see-through on a dark page (full strength glares).
pub(crate) fn display_highlight(color: [u8; 4], dark_page: bool) -> [u8; 4] {
    if dark_page {
        [color[0], color[1], color[2], (color[3] as f32 * 0.6) as u8]
    } else {
        color
    }
}

/// The colour a stroke is painted with on this page. Highlighters keep their hue; pens follow `display_color`.
/// `over_picture`: ink lying on a picture stays as it was drawn (the picture does not turn dark with the page).
pub(crate) fn stroke_color(s: &Stroke, dark_page: bool, over_picture: bool) -> [u8; 4] {
    if s.highlighter {
        display_highlight(s.color, dark_page)
    } else if over_picture {
        s.color
    } else {
        display_color(s.color, dark_page)
    }
}

/// How hard the pen must be pressed: left to right, a light touch already writes bold, an even response,
/// a firm hand is needed for thick lines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Feel {
    Soft,
    Medium,
    Firm,
}

impl Feel {
    pub(crate) const ALL: [Feel; 3] = [Feel::Soft, Feel::Medium, Feel::Firm];

    /// The exponent applied to the pressure (below 1 lifts light touches, above 1 asks for more force).
    pub(crate) fn gamma(self) -> f32 {
        match self {
            Feel::Soft => 0.6,
            Feel::Medium => 1.0,
            Feel::Firm => 1.7,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Feel::Soft => "Soft",
            Feel::Medium => "Medium",
            Feel::Firm => "Firm",
        }
    }

    /// What this feel means, for the tooltip.
    pub(crate) fn tip(self) -> &'static str {
        match self {
            Feel::Soft => "A light touch already writes bold",
            Feel::Medium => "Thickness follows the pressure evenly",
            Feel::Firm => "You need a firm hand for thick lines",
        }
    }

    /// The nearest feel for a stored exponent (the slider in the ribbon can set any value in between).
    pub(crate) fn nearest(gamma: f32) -> Feel {
        let mut best = Feel::Medium;
        for f in Feel::ALL {
            if (f.gamma() - gamma).abs() < (best.gamma() - gamma).abs() {
                best = f;
            }
        }
        best
    }
}

/// A raw pen pressure (0..=1) shaped by the chosen curve (0..=1 again; 0 stays 0 and 1 stays 1).
pub(crate) fn shape_pressure(raw: f32, gamma: f32) -> f32 {
    raw.clamp(0.0, 1.0).powf(gamma.clamp(0.2, 4.0))
}

/// The width of a pen's line (before the thickness setting is applied) at a shaped pressure: the part of the
/// full width that a light touch and a hard press give.
pub(crate) fn width_share(pen: PenKind, p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    match pen {
        PenKind::Fountain => 0.35 + 0.65 * p,
        PenKind::Ballpoint => 0.8 + 0.2 * p,
        PenKind::Pencil => 0.55 + 0.45 * p,
        PenKind::Calligraphy | PenKind::Marker => 1.0,
    }
}

/// How flat the pen is held, 0 (upright) to 1 (lying down), from the angle between the pen and the line
/// standing straight out of the screen (`angle` in radians; Android reports it as the tilt axis).
pub(crate) fn tilt_from_angle(angle: f32) -> f32 {
    (angle / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0)
}

/// The highlighter's width for a pen held at `tilt` (0 upright .. 1 flat): the chisel tip lays a thin line
/// when held upright and a broad band when tipped over, like a real marker. With no tilt reported (mouse,
/// finger, pens that do not say) the chosen width is used as it is.
pub(crate) fn highlighter_width(base: f32, tilt: Option<f32>) -> f32 {
    match tilt {
        Some(t) => base * (0.6 + 0.9 * t.clamp(0.0, 1.0)),
        None => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    fn stroke(color: [u8; 4], highlighter: bool) -> Stroke {
        Stroke { id: 1, points: vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0]], color, width: 3.0, highlighter, pen: PenKind::Ballpoint, t: 0.0, audio: None }
    }

    #[test]
    fn black_ink_shows_light_on_a_dark_page_and_stays_black_on_a_light_one() {
        let on_dark = display_color(BLACK, true);
        assert!(luma(on_dark) > 200.0, "readable on a dark page: {on_dark:?}");
        assert_eq!(display_color(BLACK, false), BLACK);
        let slate = [30, 41, 59, 255];
        assert!(luma(display_color(slate, true)) > 200.0, "the default fountain pen");
        assert_eq!(display_color(slate, false), slate);
    }

    #[test]
    fn the_stored_colour_is_never_touched() {
        let mut s = stroke([30, 41, 59, 255], false);
        let before = s.color;
        for dark in [true, false, true] {
            let shown = stroke_color(&s, dark, false);
            assert_eq!(s.color, before, "painting with {shown:?} changed the stroke");
        }
        // and turning the theme back gives back exactly what was drawn
        assert_eq!(stroke_color(&s, false, false), before);
        s.color = [0, 0, 0, 90];
        assert_eq!(stroke_color(&s, false, false), [0, 0, 0, 90]);
    }

    #[test]
    fn transparency_is_kept() {
        for a in [0u8, 40, 128, 255] {
            assert_eq!(display_color([0, 0, 0, a], true)[3], a);
            assert_eq!(display_color([250, 250, 250, a], false)[3], a);
            assert_eq!(display_color([10, 10, 120, a], true)[3], a);
        }
    }

    #[test]
    fn coloured_ink_that_reads_fine_is_left_alone_in_both_themes() {
        for c in [[37, 99, 235, 255], [220, 38, 38, 255], [22, 163, 74, 255], [15, 118, 110, 255], [255, 200, 0, 255]] {
            assert_eq!(display_color(c, false), c, "{c:?} on light");
        }
        for c in [[255, 200, 0, 255], [94, 234, 212, 255], [147, 197, 253, 255]] {
            assert_eq!(display_color(c, true), c, "{c:?} on dark");
        }
    }

    #[test]
    fn mid_tone_ink_is_brightened_on_a_dark_page_and_keeps_its_hue() {
        for c in [[15, 118, 110, 255], [37, 99, 235, 255], [220, 38, 38, 255], [234, 88, 12, 255], [22, 163, 74, 255], [124, 58, 237, 128]] {
            let shown = display_color(c, true);
            assert!(contrast(shown, DARK_PAPER) >= DARK_INK_CONTRAST, "{c:?} -> {shown:?}");
            assert_eq!(shown[3], c[3], "transparency kept");
            let top = |x: [u8; 4]| (0..3).max_by_key(|&i| x[i]).unwrap();
            assert_eq!(top(shown), top(c), "{c:?} -> {shown:?} keeps its strongest channel");
        }
        // the accent teal turns the bright aqua of the dark mockup (about 94,234,212), not a washed-out grey
        let teal = display_color([15, 118, 110, 255], true);
        assert_eq!(teal, [94, 234, 212, 255]);
    }

    #[test]
    fn every_default_pen_reads_on_the_page_in_both_themes() {
        let rgba = |c: egui::Color32| [c.r(), c.g(), c.b(), 255];
        // the old default pencil (75,85,99) still lives in existing installs. On a dark page the app picks
        // the shown colour, so it must read like text (4.5:1); on a light page the user's own colour is kept
        // and must still read as a drawn line (3:1, WCAG non-text contrast; the green marker is 3.3:1).
        let colours = crate::model::default_pens().into_iter().map(|p| p.color).chain([[75, 85, 99, 255]]);
        for c in colours {
            for dark in [false, true] {
                let paper = rgba(crate::chrome::palette(dark).paper);
                let shown = display_color(c, dark);
                let k = contrast(shown, paper);
                let need = if dark { DARK_INK_CONTRAST } else { 3.0 };
                assert!(k >= need, "{c:?} shows as {shown:?} on the {} page: {k:.2}:1", if dark { "dark" } else { "light" });
                assert_eq!(shown[3], 255, "pens stay opaque");
            }
        }
    }

    #[test]
    fn a_slate_pencil_turns_light_graphite_on_a_dark_page() {
        for c in [[51, 65, 85, 255], [75, 85, 99, 255], [100, 100, 100, 255]] {
            let shown = display_color(c, true);
            assert!(contrast(shown, DARK_PAPER) >= DARK_INK_CONTRAST, "{c:?} -> {shown:?}");
            let spread = shown[..3].iter().max().unwrap() - shown[..3].iter().min().unwrap();
            assert!(spread < NEUTRAL_SPREAD, "{c:?} -> {shown:?} is still a grey");
            assert!(shown[2] >= shown[0], "{c:?} -> {shown:?} keeps the cool slate tint");
            assert_eq!(display_color(c, false), c, "untouched on a light page");
        }
    }

    #[test]
    fn dark_colours_keep_their_hue_but_become_readable() {
        let navy = [10, 10, 120, 255];
        let lifted = display_color(navy, true);
        assert!(luma(lifted) >= LIFTED_LUMA - 2.0, "{lifted:?}");
        assert!(lifted[2] > lifted[0] && lifted[2] > lifted[1], "still blue");
        assert_ne!(lifted, display_color(BLACK, true), "not flattened to white");
        let maroon = [90, 0, 0, 255];
        let m = display_color(maroon, true);
        assert!(m[0] > m[1] && m[0] > m[2], "still red: {m:?}");
        assert!(luma(m) >= LIFTED_LUMA - 2.0);
    }

    #[test]
    fn white_ink_from_a_dark_session_shows_dark_on_a_light_page() {
        let white = [255, 255, 255, 255];
        assert_eq!(display_color(white, true), white);
        assert!(luma(display_color(white, false)) < 60.0);
        assert!(luma(display_color([226, 230, 228, 255], false)) < 60.0);
    }

    #[test]
    fn the_inversion_is_a_pure_function_of_the_colour_and_the_theme() {
        // Everything the page can store, shown twice, is shown the same; and light-on-dark + dark-on-light
        // is always readable against its own page.
        for r in (0..=255u8).step_by(51) {
            for g in (0..=255u8).step_by(51) {
                for b in (0..=255u8).step_by(51) {
                    let c = [r, g, b, 255];
                    for dark in [true, false] {
                        let shown = display_color(c, dark);
                        assert_eq!(shown, display_color(c, dark));
                        if dark {
                            assert!(luma(shown) >= DARK_PAGE_MIN_LUMA - 1.0, "{c:?} -> {shown:?}");
                        } else {
                            assert!(luma(shown) <= 255.0 && (!is_neutral(c) || luma(shown) <= LIGHT_PAGE_MAX_LUMA + 1.0));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn highlighters_keep_their_hue_and_get_softer_on_dark() {
        let yellow = [253, 224, 71, 120];
        assert_eq!(display_highlight(yellow, false), yellow);
        let d = display_highlight(yellow, true);
        assert_eq!(&d[..3], &yellow[..3]);
        assert!(d[3] < yellow[3]);
        let s = stroke(yellow, true);
        assert_eq!(stroke_color(&s, true, false), d);
    }

    #[test]
    fn ink_on_a_picture_stays_as_drawn() {
        let s = stroke(BLACK, false);
        assert_eq!(stroke_color(&s, true, true), BLACK);
        assert_ne!(stroke_color(&s, true, false), BLACK);
    }

    #[test]
    fn pressure_curves_are_monotonic_and_pin_both_ends() {
        for f in Feel::ALL {
            assert_eq!(shape_pressure(0.0, f.gamma()), 0.0);
            assert!((shape_pressure(1.0, f.gamma()) - 1.0).abs() < 1e-6);
            let mut last = -1.0;
            for i in 0..=100 {
                let v = shape_pressure(i as f32 / 100.0, f.gamma());
                assert!(v >= last, "{f:?} dips at {i}");
                last = v;
            }
        }
        assert!(shape_pressure(0.3, Feel::Soft.gamma()) > shape_pressure(0.3, Feel::Medium.gamma()));
        assert!(shape_pressure(0.3, Feel::Medium.gamma()) > shape_pressure(0.3, Feel::Firm.gamma()));
        assert_eq!(shape_pressure(7.0, 1.0), 1.0, "out of range is clamped");
        assert_eq!(shape_pressure(-1.0, 1.0), 0.0);
    }

    #[test]
    fn a_harder_press_never_writes_a_thinner_line() {
        for pen in PenKind::ALL {
            for f in Feel::ALL {
                let mut last = 0.0;
                for i in 0..=50 {
                    let w = width_share(pen, shape_pressure(i as f32 / 50.0, f.gamma()));
                    assert!(w >= last - 1e-6 && w > 0.0 && w <= 1.0 + 1e-6, "{pen:?}/{f:?}");
                    last = w;
                }
            }
        }
        // the soft curve is bolder than the firm one on a light touch
        let soft = width_share(PenKind::Fountain, shape_pressure(0.25, Feel::Soft.gamma()));
        let firm = width_share(PenKind::Fountain, shape_pressure(0.25, Feel::Firm.gamma()));
        assert!(soft > firm);
        assert_eq!(width_share(PenKind::Marker, 0.1), width_share(PenKind::Marker, 1.0));
    }

    #[test]
    fn the_slider_value_maps_to_the_nearest_feel() {
        assert_eq!(Feel::nearest(1.0), Feel::Medium);
        assert_eq!(Feel::nearest(0.4), Feel::Soft);
        assert_eq!(Feel::nearest(2.5), Feel::Firm);
        for f in Feel::ALL {
            assert_eq!(Feel::nearest(f.gamma()), f);
        }
    }

    #[test]
    fn a_tipped_highlighter_lays_a_broader_band() {
        assert_eq!(highlighter_width(16.0, None), 16.0, "no tilt reported: as chosen");
        let upright = highlighter_width(16.0, Some(0.0));
        let flat = highlighter_width(16.0, Some(1.0));
        assert!(upright < 16.0 && flat > 16.0 && flat > upright * 2.0);
        let mut last = 0.0;
        for i in 0..=10 {
            let w = highlighter_width(16.0, Some(i as f32 / 10.0));
            assert!(w > last);
            last = w;
        }
        assert_eq!(highlighter_width(16.0, Some(9.0)), flat, "tilt is clamped");
    }

    #[test]
    fn tilt_comes_from_the_pen_angle() {
        let q = std::f32::consts::FRAC_PI_2;
        assert_eq!(tilt_from_angle(0.0), 0.0, "upright");
        assert_eq!(tilt_from_angle(q), 1.0, "lying flat");
        assert!((tilt_from_angle(q / 2.0) - 0.5).abs() < 1e-6);
        assert_eq!(tilt_from_angle(-1.0), 0.0);
        assert_eq!(tilt_from_angle(9.0), 1.0);
    }
}
