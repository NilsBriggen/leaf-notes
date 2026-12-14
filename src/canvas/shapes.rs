//! Ink-to-shape: hold the pen still at the end of a stroke and a hand-drawn line, arrow, box, circle or
//! triangle becomes the crisp one. Recognition is plain geometry on the stroke's points, tested without a
//! screen.

use crate::model::{level, shape_points, Shape};
use eframe::egui::Pos2;

/// How far the pen may drift (page units, at 100% zoom) and still count as held still.
pub(crate) const HOLD_RADIUS: f32 = 3.0;

/// Seconds the pen has been held still. `still` is where it came to rest and since when; it restarts when
/// the pen moves more than `radius` from there.
pub(crate) fn held(still: &mut (Pos2, f64), at: Pos2, now: f64, radius: f32) -> f64 {
    if (at - still.0).length() > radius {
        *still = (at, now);
    }
    now - still.1
}

/// A stroke is worth trying to snap once it has some body, the pen has rested for `delay` seconds and it has
/// not snapped already.
pub(crate) fn ready_to_snap(held_for: f64, delay: f32, points: usize, snapped: bool) -> bool {
    !snapped && points > 8 && held_for > delay as f64
}

fn dist(p: [f32; 3], q: [f32; 3]) -> f32 {
    (p[0] - q[0]).hypot(p[1] - q[1])
}

/// A shaft with a head: one stroke that runs straight to a tip, then folds back along both sides of the shaft
/// (tip, wing, tip, wing, or tip, wing, wing). Returns the arrow, drawn from the start to the tip.
fn arrow(pts: &[[f32; 3]]) -> Option<Vec<[f32; 3]>> {
    let a = pts[0];
    let (ti, tip) = pts
        .iter()
        .enumerate()
        .max_by(|x, y| dist(a, *x.1).total_cmp(&dist(a, *y.1)))?;
    let shaft = dist(a, *tip);
    if shaft < 40.0 || ti + 2 >= pts.len() {
        return None;
    }
    let u = [(tip[0] - a[0]) / shaft, (tip[1] - a[1]) / shaft];
    let (mut across, mut back) = (0f32, 0f32);
    // the way to the tip is straight
    let dev = pts[..=ti]
        .iter()
        .map(|q| ((q[0] - a[0]) * u[1] - (q[1] - a[1]) * u[0]).abs())
        .fold(0.0, f32::max);
    if dev > 0.08 * shaft {
        return None;
    }
    // the head: stays near the tip, leans back along the shaft and spreads to the sides
    let head = &pts[ti..];
    let tail: f32 = head.windows(2).map(|w| dist(w[0], w[1])).sum();
    if tail < 0.2 * shaft || tail > 1.4 * shaft {
        return None;
    }
    for q in head {
        let (dx, dy) = (q[0] - tip[0], q[1] - tip[1]);
        let len = dx.hypot(dy);
        if len > 0.5 * shaft {
            return None;
        }
        if len > 0.1 * shaft {
            let along = dx * u[0] + dy * u[1];
            if along > -0.2 * len {
                return None;
            }
            back = back.max(-along);
        }
        across = across.max((dx * u[1] - dy * u[0]).abs());
    }
    if back < 0.1 * shaft || across < 0.05 * shaft {
        return None;
    }
    let end = level([a[0], a[1]], [tip[0], tip[1]]);
    Some(shape_points(Shape::Arrow, [a[0], a[1]], end))
}

/// Recognise a hand-drawn shape and return a perfect version: a straight line, a circle/ellipse,
/// a box, or a polygon (triangle, etc). None if it doesn't look like any of these.
pub(crate) fn snap_shape(pts: &[[f32; 3]]) -> Option<(Vec<[f32; 3]>, &'static str)> {
    if pts.len() < 6 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let diag = w.hypot(h);
    if diag < 14.0 {
        return None;
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let flat = |p: (f32, f32)| [p.0, p.1, 0.85];
    if let Some(v) = arrow(pts) {
        return Some((v, "arrow"));
    }
    if dist(a, b) > 0.25 * diag {
        // open: a straight line if nothing strays far from the chord
        let len = dist(a, b);
        let dev = pts
            .iter()
            .map(|q| {
                ((b[1] - a[1]) * q[0] - (b[0] - a[0]) * q[1] + b[0] * a[1] - b[1] * a[0]).abs()
                    / len
            })
            .fold(0.0, f32::max);
        let e = level([a[0], a[1]], [b[0], b[1]]);
        return (dev < 0.08 * len).then(|| (vec![flat((a[0], a[1])), flat((e[0], e[1]))], "line"));
    }
    // closed: how round is it? (0 = perfect ellipse through the bounding box)
    let (cx, cy, rx, ry) = (
        (x0 + x1) / 2.0,
        (y0 + y1) / 2.0,
        (w / 2.0).max(1.0),
        (h / 2.0).max(1.0),
    );
    let err = pts
        .iter()
        .map(|p| ((((p[0] - cx) / rx).powi(2) + ((p[1] - cy) / ry).powi(2)).sqrt() - 1.0).abs())
        .sum::<f32>()
        / pts.len() as f32;
    let ellipse = || {
        let (rx, ry) = if (rx - ry).abs() < 0.15 * rx.max(ry) {
            let r = (rx + ry) / 2.0;
            (r, r)
        } else {
            (rx, ry)
        };
        let kind = if rx == ry { "circle" } else { "ellipse" };
        (
            (0..=64)
                .map(|i| {
                    let t = i as f32 / 64.0 * std::f32::consts::TAU;
                    flat((cx + rx * t.cos(), cy + ry * t.sin()))
                })
                .collect(),
            kind,
        )
    };
    if err < 0.09 {
        return Some(ellipse());
    }
    // corners: simplify the outline, then drop points where it barely turns
    let mut poly = rdp(
        &pts.iter().map(|p| (p[0], p[1])).collect::<Vec<_>>(),
        0.07 * diag,
    );
    if poly.len() > 1
        && (poly[0].0 - poly[poly.len() - 1].0).hypot(poly[0].1 - poly[poly.len() - 1].1)
            < 0.25 * diag
    {
        poly.pop();
    }
    loop {
        let n = poly.len();
        if n < 3 {
            break;
        }
        let turn = |i: usize| {
            let (p, q, r) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
            let (a1, a2) = ((q.1 - p.1).atan2(q.0 - p.0), (r.1 - q.1).atan2(r.0 - q.0));
            let mut d = (a2 - a1).abs();
            if d > std::f32::consts::PI {
                d = std::f32::consts::TAU - d;
            }
            d
        };
        match (0..n).find(|&i| turn(i) < 0.45) {
            Some(i) => {
                poly.remove(i);
            }
            None => break,
        }
    }
    match poly.len() {
        4 => {
            // nearly square-on boxes become exact boxes
            let axis = (0..4).all(|i| {
                let (p, q) = (poly[i], poly[(i + 1) % 4]);
                let ang = (q.1 - p.1).atan2(q.0 - p.0).abs() % std::f32::consts::FRAC_PI_2;
                ang < 0.26 || ang > std::f32::consts::FRAC_PI_2 - 0.26
            });
            if axis {
                return Some((
                    vec![
                        flat((x0, y0)),
                        flat((x1, y0)),
                        flat((x1, y1)),
                        flat((x0, y1)),
                        flat((x0, y0)),
                    ],
                    "box",
                ));
            }
            let mut v: Vec<[f32; 3]> = poly.iter().map(|&p| flat(p)).collect();
            v.push(v[0]);
            Some((v, "four-sided shape"))
        }
        3 | 5 | 6 => {
            let name = match poly.len() {
                3 => "triangle",
                5 => "pentagon",
                _ => "hexagon",
            };
            let mut v: Vec<[f32; 3]> = poly.iter().map(|&p| flat(p)).collect();
            v.push(v[0]);
            Some((v, name))
        }
        _ if err < 0.16 => Some(ellipse()),
        _ => None,
    }
}

/// Ramer–Douglas–Peucker line simplification.
fn rdp(p: &[(f32, f32)], eps: f32) -> Vec<(f32, f32)> {
    if p.len() < 3 {
        return p.to_vec();
    }
    let (a, b) = (p[0], p[p.len() - 1]);
    let len = (b.0 - a.0).hypot(b.1 - a.1).max(1e-3);
    let d = |q: (f32, f32)| {
        if len < 1e-2 {
            (q.0 - a.0).hypot(q.1 - a.1)
        } else {
            ((b.1 - a.1) * q.0 - (b.0 - a.0) * q.1 + b.0 * a.1 - b.1 * a.0).abs() / len
        }
    };
    let (i, dmax) = p
        .iter()
        .enumerate()
        .skip(1)
        .take(p.len() - 2)
        .map(|(i, &q)| (i, d(q)))
        .fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
    if dmax > eps {
        let mut left = rdp(&p[..=i], eps);
        left.pop();
        left.extend(rdp(&p[i..], eps));
        left
    } else {
        vec![a, b]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wobble(i: usize) -> f32 {
        (i as f32 * 1.7).sin() * 1.5
    }

    /// A hand-drawn polyline through `corners`: 20 points per side, slightly shaky.
    fn drawn(corners: &[(f32, f32)]) -> Vec<[f32; 3]> {
        let mut out = vec![];
        for w in corners.windows(2) {
            for i in 0..20 {
                let t = i as f32 / 20.0;
                out.push([
                    w[0].0 + (w[1].0 - w[0].0) * t + wobble(i),
                    w[0].1 + (w[1].1 - w[0].1) * t + wobble(i + 7),
                    0.8,
                ]);
            }
        }
        let l = corners[corners.len() - 1];
        out.push([l.0, l.1, 0.8]);
        out
    }

    fn kind(pts: &[[f32; 3]]) -> Option<&'static str> {
        snap_shape(pts).map(|s| s.1)
    }

    #[test]
    fn a_wobbly_circle_snaps_to_a_round_one() {
        let circle: Vec<[f32; 3]> = (0..=60)
            .map(|i| {
                let t = i as f32 / 60.0 * std::f32::consts::TAU;
                let r = 50.0 + wobble(i);
                [100.0 + r * t.cos(), 100.0 + r * t.sin(), 1.0]
            })
            .collect();
        let (pts, k) = snap_shape(&circle).unwrap();
        assert_eq!(k, "circle");
        // every snapped point lies on one circle around the middle
        let n = (pts.len() - 1) as f32;
        let cx = pts[..pts.len() - 1].iter().map(|p| p[0]).sum::<f32>() / n;
        let cy = pts[..pts.len() - 1].iter().map(|p| p[1]).sum::<f32>() / n;
        assert!((cx - 100.0).abs() < 3.0 && (cy - 100.0).abs() < 3.0);
        let r0 = (pts[0][0] - cx).hypot(pts[0][1] - cy);
        assert!(pts
            .iter()
            .all(|p| ((p[0] - cx).hypot(p[1] - cy) - r0).abs() < 0.05));
        assert!((r0 - 50.0).abs() < 3.0);
    }

    #[test]
    fn a_stretched_loop_is_an_ellipse() {
        let loop_: Vec<[f32; 3]> = (0..=60)
            .map(|i| {
                let t = i as f32 / 60.0 * std::f32::consts::TAU;
                [200.0 + 120.0 * t.cos(), 100.0 + 40.0 * t.sin(), 1.0]
            })
            .collect();
        assert_eq!(kind(&loop_), Some("ellipse"));
    }

    #[test]
    fn a_rough_rectangle_snaps_to_an_exact_one() {
        let sq = drawn(&[
            (0.0, 0.0),
            (160.0, 0.0),
            (160.0, 100.0),
            (0.0, 100.0),
            (0.0, 2.0),
        ]);
        let (pts, k) = snap_shape(&sq).unwrap();
        assert_eq!(k, "box");
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0][..2], pts[4][..2], "closed");
        // axis-aligned: every side is exactly level or upright
        for w in pts.windows(2) {
            assert!(w[0][0] == w[1][0] || w[0][1] == w[1][1], "{w:?}");
        }
    }

    #[test]
    fn a_rough_triangle_snaps_to_three_corners() {
        let tri = drawn(&[(0.0, 100.0), (50.0, 0.0), (100.0, 100.0), (2.0, 99.0)]);
        let (pts, k) = snap_shape(&tri).unwrap();
        assert_eq!(k, "triangle");
        assert_eq!(pts.len(), 4, "three corners and back to the first");
    }

    #[test]
    fn a_slightly_slanted_line_snaps_level() {
        let line: Vec<[f32; 3]> = (0..30)
            .map(|i| [i as f32 * 5.0, 10.0 + i as f32 * 0.12 + wobble(i), 1.0])
            .collect();
        let (pts, k) = snap_shape(&line).unwrap();
        assert_eq!((k, pts.len()), ("line", 2));
        assert_eq!(pts[0][1], pts[1][1], "within 4 degrees of level is level");
    }

    #[test]
    fn a_diagonal_line_keeps_its_angle() {
        let line: Vec<[f32; 3]> = (0..30)
            .map(|i| [i as f32 * 5.0, i as f32 * 3.0 + wobble(i), 1.0])
            .collect();
        let (pts, k) = snap_shape(&line).unwrap();
        assert_eq!(k, "line");
        let slope = (pts[1][1] - pts[0][1]) / (pts[1][0] - pts[0][0]);
        assert!((slope - 0.6).abs() < 0.05, "{slope}");
    }

    #[test]
    fn a_shaft_with_a_head_becomes_an_arrow() {
        // along, back over both wings of the head, to the tip, and out the other side
        let arrow_ = drawn(&[
            (0.0, 0.0),
            (200.0, 0.0),
            (180.0, 14.0),
            (200.0, 0.0),
            (180.0, -14.0),
        ]);
        let (pts, k) = snap_shape(&arrow_).unwrap();
        assert_eq!(k, "arrow");
        assert_eq!(pts.len(), 5, "shaft, tip, two wings");
        assert!(
            (pts[1][0] - 200.0).abs() < 3.0,
            "the tip is where the pen turned"
        );
        // the head leans back along the shaft
        assert!(pts[2][0] < pts[1][0] && pts[4][0] < pts[1][0]);
    }

    #[test]
    fn a_diagonal_arrow_points_the_same_way() {
        let (dx, dy) = (0.8f32, 0.6f32);
        let tip = (200.0 * dx, 200.0 * dy);
        let wing = |s: f32| {
            (
                tip.0 - 20.0 * dx + s * 12.0 * dy,
                tip.1 - 20.0 * dy - s * 12.0 * dx,
            )
        };
        let a = drawn(&[(0.0, 0.0), tip, wing(1.0), tip, wing(-1.0)]);
        let (pts, k) = snap_shape(&a).unwrap();
        assert_eq!(k, "arrow");
        assert!((pts[1][0] - tip.0).abs() < 3.0 && (pts[1][1] - tip.1).abs() < 3.0);
    }

    #[test]
    fn a_check_mark_a_scribble_and_a_dot_do_not_snap() {
        let check = drawn(&[(0.0, 40.0), (30.0, 80.0), (120.0, 0.0)]);
        assert_eq!(kind(&check), None);
        let scribble: Vec<[f32; 3]> = (0..40)
            .map(|i| [i as f32 * 3.0, (i as f32 * 0.9).sin() * 30.0, 1.0])
            .collect();
        assert_eq!(kind(&scribble), None);
        let dot: Vec<[f32; 3]> = (0..10)
            .map(|i| [10.0 + i as f32 * 0.2, 10.0, 1.0])
            .collect();
        assert_eq!(kind(&dot), None, "too small to be a shape");
        assert_eq!(kind(&scribble[..4]), None, "too short");
    }

    #[test]
    fn a_line_that_doubles_back_on_itself_is_not_an_arrow() {
        let retrace = drawn(&[(0.0, 0.0), (200.0, 0.0), (120.0, 0.0)]);
        assert_ne!(kind(&retrace), Some("arrow"));
    }

    #[test]
    fn holding_still_counts_up_and_moving_starts_over() {
        let mut still = (Pos2::new(10.0, 10.0), 1.0);
        let t = held(&mut still, Pos2::new(11.0, 10.0), 1.4, HOLD_RADIUS);
        assert!((t - 0.4).abs() < 1e-9);
        // a drift past the radius is movement: the clock restarts
        let t = held(&mut still, Pos2::new(30.0, 10.0), 1.6, HOLD_RADIUS);
        assert_eq!(t, 0.0);
        assert!((held(&mut still, Pos2::new(30.5, 10.5), 2.2, HOLD_RADIUS) - 0.6).abs() < 1e-9);
    }

    #[test]
    fn a_stroke_snaps_once_held_long_enough_and_only_once() {
        assert!(!ready_to_snap(0.3, 0.55, 40, false), "not held long enough");
        assert!(ready_to_snap(0.7, 0.55, 40, false));
        assert!(!ready_to_snap(0.7, 0.55, 40, true), "already snapped");
        assert!(!ready_to_snap(0.7, 0.55, 5, false), "a tap is not a shape");
    }
}
