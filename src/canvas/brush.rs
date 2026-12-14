//! The ring that follows a pen held just above the screen (S Pen hover, or a mouse): it shows the width the
//! line will have where the pen will touch down, before it touches. Sizes are in page units; the painting
//! keeps the ring's outline a hairline and its size at least a few points however far the page is zoomed.

use super::ink_style;
use crate::*;

/// A ring is never smaller than this on the screen (points), so a fine pen can still be seen.
const MIN_RADIUS: f32 = 3.0;

/// What the ring shows: the radius of the line at a hard press, and, for pens that vary with pressure, at the
/// lightest touch (a second, fainter ring inside).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ring {
    pub outer: f32,
    pub inner: Option<f32>,
}

/// The ring for a pen of `width` and `kind`. `pressure` is whether pressure changes the line at all.
pub(crate) fn ring(kind: PenKind, width: f32, pressure: bool) -> Ring {
    let widest = match kind {
        PenKind::Marker => width * 1.6,
        PenKind::Calligraphy => width * 1.8,
        _ => width * ink_style::width_share(kind, 1.0),
    };
    let lightest = width * ink_style::width_share(kind, 0.0);
    let varies = pressure
        && matches!(
            kind,
            PenKind::Fountain | PenKind::Pencil | PenKind::Ballpoint
        );
    Ring {
        outer: widest * 0.5,
        inner: (varies && lightest < widest * 0.75).then_some(lightest * 0.5),
    }
}

/// Paint the ring for a pen of `color` centred on `at` (page position). `zoom` is screen points per page unit;
/// `dark` is a dark page.
pub(crate) fn paint(
    painter: &egui::Painter,
    at: Pos2,
    r: Ring,
    color: Color32,
    dark: bool,
    zoom: f32,
) {
    let px = |v: f32| v / zoom.max(0.1);
    let outer = r.outer.max(px(MIN_RADIUS));
    let line = if dark {
        Color32::from_white_alpha(230)
    } else {
        Color32::from_black_alpha(200)
    };
    let halo = if dark {
        Color32::from_black_alpha(150)
    } else {
        Color32::from_white_alpha(190)
    };
    let [cr, cg, cb, _] = color.to_srgba_unmultiplied();
    painter.circle_filled(at, outer, Color32::from_rgba_unmultiplied(cr, cg, cb, 46));
    painter.circle_stroke(at, outer, EStroke::new(px(3.0), halo));
    painter.circle_stroke(at, outer, EStroke::new(px(1.2), line));
    if let Some(inner) = r
        .inner
        .map(|i| i.max(px(MIN_RADIUS * 0.5)))
        .filter(|i| *i < outer - px(1.0))
    {
        painter.circle_stroke(at, inner, EStroke::new(px(1.0), line.gamma_multiply(0.55)));
    }
    painter.circle_filled(at, px(1.4), line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_is_the_radius_of_the_line_the_pen_will_lay() {
        // a ballpoint always lays its full width at a hard press
        let r = ring(PenKind::Ballpoint, 4.0, true);
        assert!((r.outer - 2.0).abs() < 1e-6);
        // a fountain pen at full pressure also lays the full width
        assert!((ring(PenKind::Fountain, 6.0, true).outer - 3.0).abs() < 1e-6);
    }

    #[test]
    fn a_thicker_pen_gets_a_bigger_ring() {
        for kind in PenKind::ALL {
            let (a, b) = (ring(kind, 2.0, true), ring(kind, 8.0, true));
            assert!(b.outer > a.outer * 3.9, "{kind:?}");
        }
    }

    #[test]
    fn pressure_pens_show_the_light_touch_inside_the_hard_press() {
        let r = ring(PenKind::Fountain, 8.0, true);
        let inner = r
            .inner
            .expect("a fountain pen's width changes with pressure");
        assert!((inner - 8.0 * 0.35 * 0.5).abs() < 1e-6);
        assert!(inner < r.outer);
        // pressure off: even lines, one ring
        assert_eq!(ring(PenKind::Fountain, 8.0, false).inner, None);
        // pens that do not change with pressure show one ring
        assert_eq!(ring(PenKind::Marker, 8.0, true).inner, None);
        assert_eq!(ring(PenKind::Calligraphy, 8.0, true).inner, None);
    }

    #[test]
    fn a_ballpoint_barely_varies_so_it_keeps_one_ring() {
        // 0.8 to 1.0 of the width is within a fifth: a second ring would only be clutter
        assert_eq!(ring(PenKind::Ballpoint, 4.0, true).inner, None);
    }

    #[test]
    fn the_marker_and_the_nib_are_broader_than_their_setting() {
        assert!(ring(PenKind::Marker, 4.0, true).outer > ring(PenKind::Ballpoint, 4.0, true).outer);
        assert!(
            ring(PenKind::Calligraphy, 4.0, true).outer > ring(PenKind::Marker, 4.0, true).outer
        );
    }
}
