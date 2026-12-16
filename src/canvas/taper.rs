//! Smooth, tapered ink: a centripetal Catmull-Rom curve through the pen samples, drawn as one ribbon
//! whose width follows pressure and tapers at both ends.
//!
//! The curve is *local*: a point only shapes the two segments before it and the one after it, so the
//! stroke that is drawn while the pen moves is already the stroke that is saved when it lifts. Nothing
//! is re-smoothed at pen-up, so nothing jumps.

use super::ink::seg_width;
use crate::{PenKind, Stroke};
use eframe::egui::{epaint::Vertex, Color32, Mesh, Pos2, Vec2};

/// Spacing of the points the curve is drawn with, in page pixels.
pub(crate) const STEP: f32 = 2.5;
/// Most pieces one pen segment is cut into (a long jump between two samples).
const MAX_SUB: usize = 16;
/// Pieces in a round cap.
const CAP_N: usize = 4;

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Point on the centripetal Catmull-Rom spline between `p1` and `p2` (Barry–Goldman), `u` in 0..=1.
fn cr_point(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], u: f32) -> [f32; 3] {
    let knot = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]).max(1e-3).sqrt();
    let t0 = 0.0;
    let t1 = t0 + knot(p0, p1);
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let t = t1 + (t2 - t1) * u;
    let mix = |a: [f32; 3], b: [f32; 3], ta: f32, tb: f32| lerp3(a, b, if tb > ta { (t - ta) / (tb - ta) } else { 0.0 });
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    let mut c = mix(b1, b2, t1, t2);
    // pressure is not part of the curve's shape: it follows the segment evenly
    c[2] = p1[2] + (p2[2] - p1[2]) * u;
    c
}

/// The curve through `points` (x, y, pressure), as points about `step` apart. It passes through every
/// sample. Fewer than three samples stay as they are.
pub(crate) fn subdivide(points: &[[f32; 3]], step: f32) -> Vec<[f32; 3]> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(n * 2);
    out.push(points[0]);
    for i in 0..n - 1 {
        let (p1, p2) = (points[i], points[i + 1]);
        let p0 = if i == 0 { lerp3(p2, p1, 2.0) } else { points[i - 1] };
        let p3 = if i + 2 < n { points[i + 2] } else { lerp3(p1, p2, 2.0) };
        let d = (p2[0] - p1[0]).hypot(p2[1] - p1[1]);
        let k = ((d / step.max(0.5)).ceil() as usize).clamp(1, MAX_SUB);
        for j in 1..k {
            out.push(cr_point(p0, p1, p2, p3, j as f32 / k as f32));
        }
        out.push(p2);
    }
    out
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of the full width the line keeps at `s` pixels along a stroke `total` long: thin where the
/// pen touches down and lifts, full in between. Short strokes still keep a visible line.
pub(crate) fn taper(s: f32, total: f32, width: f32) -> f32 {
    if total < 1.0 {
        return 1.0;
    }
    let lead = ((3.0 * width + 4.0).min(total * 0.45)).max(1.0);
    let tail = ((4.0 * width + 6.0).min(total * 0.45)).max(1.0);
    let f_in = 0.35 + 0.65 * smoothstep(s / lead);
    let f_out = 0.3 + 0.7 * smoothstep((total - s) / tail);
    f_in.min(f_out)
}

/// Strokes drawn at one even width (no pressure, no taper): highlighter, marker, and a ballpoint
/// that was drawn without pressure, which is also what shapes are.
pub(crate) fn is_even(s: &Stroke) -> bool {
    s.highlighter || s.pen == PenKind::Marker || (s.pen == PenKind::Ballpoint && s.points.iter().all(|p| (p[2] - s.points[0][2]).abs() < 0.05))
}

/// Distance along the curve at each point.
fn arc(pts: &[[f32; 3]]) -> Vec<f32> {
    let mut at = vec![0.0; pts.len()];
    for i in 1..pts.len() {
        at[i] = at[i - 1] + (pts[i][0] - pts[i - 1][0]).hypot(pts[i][1] - pts[i - 1][1]);
    }
    at
}

/// The full line width at each point of `pts` (the curve of `s`): pressure, evened out so a jittery
/// pressure reading doesn't make the line bumpy, and tapered at both ends.
pub(crate) fn widths(s: &Stroke, pts: &[[f32; 3]]) -> Vec<f32> {
    let n = pts.len();
    if n == 0 {
        return vec![];
    }
    if is_even(s) {
        return vec![seg_width(s, pts[0][2], 1.0, 0.0); n];
    }
    let mut w: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]);
            seg_width(s, pts[i][2], b[0] - a[0], b[1] - a[1])
        })
        .collect();
    for _ in 0..2 {
        let src = w.clone();
        for i in 1..n.saturating_sub(1) {
            w[i] = (src[i - 1] + 2.0 * src[i] + src[i + 1]) / 4.0;
        }
    }
    if s.pen == PenKind::Calligraphy {
        return w; // the nib shape is the taper
    }
    let at = arc(pts);
    let total = at[n - 1];
    for i in 0..n {
        w[i] *= taper(at[i], total, s.width);
    }
    w
}

/// A smooth 0.55..1 grain along the line for pencil, from the distance travelled.
fn grain(s: f32) -> f32 {
    let h = |k: i32| ((k as u32).wrapping_mul(2_654_435_761) >> 13 & 255) as f32 / 255.0;
    let (k, f) = ((s / 3.0).floor(), (s / 3.0).fract());
    let (a, b) = (h(k as i32), h(k as i32 + 1));
    0.55 + 0.45 * (a + (b - a) * smoothstep(f))
}

/// How far a pencil's graphite sheen moves the ink towards mid grey at the lightest grain.
const GRAPHITE_SHEEN: f32 = 0.22;

/// Pencil ink at grain `g` (0.55..1): the same opacity as the ink, its tone a touch towards mid grey where
/// the grain is light, the sheen of graphite. Never see-through: translucent pencil looked like watercolour.
pub(crate) fn graphite(col: Color32, g: f32) -> Color32 {
    let k = (1.0 - g.clamp(0.0, 1.0)) / 0.45 * GRAPHITE_SHEEN;
    let [r, gr, b, a] = col.to_srgba_unmultiplied();
    let mix = |v: u8| (v as f32 + (128.0 - v as f32) * k).round() as u8;
    Color32::from_rgba_unmultiplied(mix(r), mix(gr), mix(b), a)
}

/// The tapered ribbon of `s` (page → screen by `o`) as one anti-aliased mesh with round ends. `px` is
/// the size of one device pixel in the units the mesh is drawn in (page units on a zoomed page): the
/// soft edge is one device pixel wide at every zoom, so the ink stays solid and crisp. `None` when
/// there is nothing to draw as a ribbon.
pub(crate) fn ribbon(s: &Stroke, pts: &[[f32; 3]], o: Pos2, col: Color32, px: f32) -> Option<Mesh> {
    if pts.len() < 2 {
        return None;
    }
    let w = widths(s, pts);
    let at = arc(pts);
    let spine: Vec<Pos2> = pts.iter().map(|p| Pos2::new(o.x + p[0], o.y + p[1])).collect();
    let half: Vec<f32> = w.iter().map(|w| (w * 0.5).max(0.15)).collect();
    let color = |i: usize| if s.pen == PenKind::Pencil { graphite(col, grain(at[i])) } else { col };
    Some(strip(&spine, &half, &color, px))
}

/// Unit direction of the curve at each point.
fn tangents(spine: &[Pos2]) -> Vec<Vec2> {
    let n = spine.len();
    let mut t: Vec<Vec2> = (0..n).map(|i| (spine[(i + 1).min(n - 1)] - spine[i.saturating_sub(1)]).normalized()).collect();
    // repeated points have no direction: borrow the nearest one that has
    for i in 1..n {
        if !t[i].is_finite() || t[i] == Vec2::ZERO {
            t[i] = t[i - 1];
        }
    }
    for i in (0..n.saturating_sub(1)).rev() {
        if !t[i].is_finite() || t[i] == Vec2::ZERO {
            t[i] = t[i + 1];
        }
    }
    if !t[0].is_finite() || t[0] == Vec2::ZERO {
        t.iter_mut().for_each(|v| *v = Vec2::X);
    }
    t
}

/// Triangle strip along `spine` with half-width `half[i]`, a soft edge one device pixel (`px`) wide on
/// both sides and round caps. `color(i)` is the ink at point `i`.
fn strip(spine: &[Pos2], half: &[f32], color: &dyn Fn(usize) -> Color32, px: f32) -> Mesh {
    let px = px.clamp(0.01, 1.0);
    let feather = px * 0.5;
    let dir = tangents(spine);
    let n = spine.len();
    // (centre, direction, half-width, colour): the points plus the cap points beyond each end
    let mut rings: Vec<(Pos2, Vec2, f32, Color32)> = Vec::with_capacity(n + 2 * CAP_N);
    for k in (1..=CAP_N).rev() {
        let a = k as f32 / CAP_N as f32 * std::f32::consts::FRAC_PI_2;
        rings.push((spine[0] - dir[0] * (half[0] * a.sin()), dir[0], half[0] * a.cos(), color(0)));
    }
    rings.extend((0..n).map(|i| (spine[i], dir[i], half[i], color(i))));
    for k in 1..=CAP_N {
        let a = k as f32 / CAP_N as f32 * std::f32::consts::FRAC_PI_2;
        rings.push((spine[n - 1] + dir[n - 1] * (half[n - 1] * a.sin()), dir[n - 1], half[n - 1] * a.cos(), color(n - 1)));
    }
    let mut mesh = Mesh::default();
    for (c, d, h, col) in &rings {
        let nrm = Vec2::new(-d.y, d.x);
        let (inner, outer) = ((h - feather).max(0.0), h + feather);
        // lines thinner than a device pixel fade instead of widening
        let col = if *h < feather { col.gamma_multiply((h / feather).max(0.2)) } else { *col };
        for (off, vc) in [(-outer, Color32::TRANSPARENT), (-inner, col), (inner, col), (outer, Color32::TRANSPARENT)] {
            mesh.vertices.push(Vertex { pos: *c + nrm * off, uv: eframe::egui::epaint::WHITE_UV, color: vc });
        }
    }
    for i in 0..rings.len() as u32 - 1 {
        let (a, b) = (4 * i, 4 * i + 4);
        for band in 0..3 {
            mesh.add_triangle(a + band, a + band + 1, b + band);
            mesh.add_triangle(a + band + 1, b + band + 1, b + band);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::paint_stroke;

    fn stroke(pen: PenKind, width: f32, points: Vec<[f32; 3]>) -> Stroke {
        Stroke { id: 1, points, color: [0, 0, 0, 255], width, highlighter: false, pen, t: 0.0, audio: None }
    }

    /// A hand-drawn looking line: wobbling, with uneven spacing.
    fn scribble(n: usize) -> Vec<[f32; 3]> {
        (0..n)
            .map(|i| {
                let t = i as f32;
                [t * 7.0 + (t * 1.7).sin() * 3.0, 40.0 + (t * 0.45).sin() * 25.0 + (t * 2.9).cos() * 2.0, 0.3 + 0.6 * (t * 0.2).sin().abs()]
            })
            .collect()
    }

    #[test]
    fn the_curve_passes_through_every_sample() {
        let pts = scribble(12);
        let curve = subdivide(&pts, STEP);
        assert!(curve.len() > pts.len(), "curved between the samples");
        for p in &pts {
            assert!(curve.iter().any(|c| (c[0] - p[0]).abs() < 1e-3 && (c[1] - p[1]).abs() < 1e-3), "{p:?} is on the curve");
        }
        assert_eq!(curve.first(), pts.first());
        assert_eq!(curve.last(), pts.last());
    }

    #[test]
    fn no_overshoot_at_a_sharp_turn() {
        // an L: centripetal Catmull-Rom must not loop or swing past the corner
        let pts = [[0.0, 0.0, 1.0], [30.0, 0.0, 1.0], [60.0, 0.0, 1.0], [60.0, 30.0, 1.0], [60.0, 60.0, 1.0]];
        for c in subdivide(&pts, STEP) {
            assert!(c[0] <= 60.0 + 3.0 && c[1] >= -3.0, "{c:?} stays near the corner");
        }
    }

    #[test]
    fn spacing_is_even_enough_to_look_round() {
        let curve = subdivide(&scribble(10), STEP);
        for w in curve.windows(2) {
            assert!((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) < 8.0, "no long straight pieces between curve points");
        }
    }

    /// The reason the pen-up jump is gone: the drawn curve of the first part does not change when more
    /// samples arrive (only the last pen segment still moves). What you see while writing is what stays.
    #[test]
    fn the_curve_does_not_change_behind_the_pen() {
        let pts = scribble(30);
        let live = subdivide(&pts[..20], STEP);
        let later = subdivide(&pts, STEP);
        // everything up to the segment starting at the third-last live sample is final
        let cut = pts[17];
        let settled = live.iter().position(|c| (c[0] - cut[0]).abs() < 1e-4 && (c[1] - cut[1]).abs() < 1e-4).unwrap();
        for (a, b) in live[..=settled].iter().zip(&later) {
            assert!((a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4 && (a[2] - b[2]).abs() < 1e-4);
        }
    }

    /// Draws sample strokes in every pen, light and dark, to look at (`LEAFNOTES_SHOTS=dir cargo test ink_sheet -- --ignored`).
    #[test]
    #[ignore]
    fn ink_sheet() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        // a hand-written looking line: loops and wobble, sampled sparsely like a fast pen
        let hand = |seed: f32| -> Vec<[f32; 3]> {
            (0..46)
                .map(|i| {
                    let t = i as f32;
                    let x = t * 9.0 + (t * 0.9 + seed).sin() * 7.0;
                    let y = 40.0 + (t * 0.55 + seed).sin() * 22.0 + (t * 1.9).cos() * 3.0;
                    [x, y, 0.25 + 0.7 * ((t * 0.17 + seed).sin() * 0.5 + 0.5)]
                })
                .collect()
        };
        for dark in [false, true] {
            let path = dir.join(format!("ink-{}.png", if dark { "dark" } else { "light" }));
            crate::headless::paint_ui(&path, eframe::egui::vec2(900.0, 520.0), 2.0, dark, |ui| {
                let ink = if dark { [235, 238, 236, 255] } else { [30, 30, 30, 255] };
                let o = ui.min_rect().min;
                let rows: [(PenKind, f32, bool, &str); 6] = [
                    (PenKind::Fountain, 4.0, false, "fountain"),
                    (PenKind::Ballpoint, 2.5, false, "ballpoint (pressure)"),
                    (PenKind::Pencil, 3.0, false, "pencil"),
                    (PenKind::Calligraphy, 3.0, false, "calligraphy"),
                    (PenKind::Marker, 5.0, false, "marker"),
                    (PenKind::Fountain, 12.0, true, "highlighter"),
                ];
                for (n, (pen, width, hl, name)) in rows.iter().enumerate() {
                    let y = 20.0 + n as f32 * 80.0;
                    let mut s = stroke(*pen, *width, hand(n as f32));
                    s.color = if *hl { [255, 214, 10, 120] } else { ink };
                    s.highlighter = *hl;
                    paint_stroke(&ui.painter().clone(), &s, o + eframe::egui::vec2(20.0, y));
                    ui.painter().text(
                        o + eframe::egui::vec2(470.0, y + 40.0),
                        eframe::egui::Align2::LEFT_CENTER,
                        *name,
                        eframe::egui::FontId::proportional(12.0),
                        ui.visuals().weak_text_color(),
                    );
                }
                // a dot, a tick and a short stroke: tiny strokes keep a visible line
                let mut dot = stroke(PenKind::Fountain, 4.0, vec![[0.0, 0.0, 0.8]]);
                dot.color = ink;
                paint_stroke(&ui.painter().clone(), &dot, o + eframe::egui::vec2(700.0, 60.0));
                let mut tick = stroke(PenKind::Fountain, 4.0, vec![[0.0, 0.0, 0.8], [3.0, 2.0, 0.8], [6.0, 5.0, 0.8], [9.0, 9.0, 0.8]]);
                tick.color = ink;
                paint_stroke(&ui.painter().clone(), &tick, o + eframe::egui::vec2(740.0, 52.0));
            });
        }
    }

    #[test]
    fn two_samples_are_a_straight_line_and_one_a_dot() {
        let two = [[0.0, 0.0, 0.5], [10.0, 0.0, 0.5]];
        assert_eq!(subdivide(&two, STEP), two.to_vec());
        assert_eq!(subdivide(&two[..1], STEP).len(), 1);
        assert!(subdivide(&[], STEP).is_empty());
    }

    #[test]
    fn the_line_is_thin_at_both_ends_and_full_between() {
        let (width, total) = (4.0, 200.0);
        let (start, mid, end) = (taper(0.0, total, width), taper(100.0, total, width), taper(total, total, width));
        assert!(start < 0.5 && end < 0.5, "tapered ends: {start} {end}");
        assert!((mid - 1.0).abs() < 1e-6, "full width in the middle");
        assert!(start > 0.0 && end > 0.0, "never a hairline that vanishes");
        assert!(taper(10.0, total, width) < taper(30.0, total, width), "widens steadily");
        assert!(taper(total - 10.0, total, width) < taper(total - 30.0, total, width), "narrows steadily");
    }

    #[test]
    fn a_tiny_stroke_keeps_its_width() {
        assert_eq!(taper(0.2, 0.5, 3.0), 1.0, "a dot is not tapered away");
        let f = taper(2.0, 4.0, 3.0);
        assert!(f > 0.25, "a 4 px tick is still a visible tick, got {f}");
    }

    #[test]
    fn widths_follow_pressure_and_taper() {
        let pts: Vec<[f32; 3]> = (0..40).map(|i| [i as f32 * 5.0, 0.0, if i < 20 { 0.2 } else { 1.0 }]).collect();
        let s = stroke(PenKind::Fountain, 4.0, pts.clone());
        let w = widths(&s, &subdivide(&pts, STEP));
        let (light, hard) = (w[w.len() / 4], w[w.len() * 3 / 4]);
        assert!(hard > light * 1.5, "pressing harder draws wider: {light} -> {hard}");
        assert!(w[0] < light && *w.last().unwrap() < hard, "ends are tapered");
        assert!(w.iter().all(|w| *w > 0.0 && w.is_finite()));
    }

    #[test]
    fn jittery_pressure_does_not_make_the_line_bumpy() {
        let pts: Vec<[f32; 3]> = (0..60).map(|i| [i as f32 * 4.0, 0.0, if i % 2 == 0 { 0.4 } else { 0.9 }]).collect();
        let s = stroke(PenKind::Fountain, 4.0, pts.clone());
        let raw = (0..pts.len()).map(|i| seg_width(&s, pts[i][2], 1.0, 0.0)).collect::<Vec<_>>();
        let w = widths(&s, &pts);
        let jump = |v: &[f32]| v[10..50].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump(&w) < jump(&raw) * 0.6, "evened out: {} vs {}", jump(&w), jump(&raw));
    }

    #[test]
    fn even_strokes_stay_even() {
        let pts: Vec<[f32; 3]> = (0..10).map(|i| [i as f32 * 6.0, 0.0, 0.85]).collect();
        let mut s = stroke(PenKind::Ballpoint, 3.0, pts.clone());
        assert!(is_even(&s));
        let w = widths(&s, &pts);
        assert!(w.iter().all(|x| (*x - w[0]).abs() < 1e-6), "shapes and plain ballpoint lines are not tapered");
        s.points[3][2] = 0.2;
        assert!(!is_even(&s), "a ballpoint with pressure is");
        s.pen = PenKind::Marker;
        assert!(is_even(&s));
        s.pen = PenKind::Fountain;
        s.highlighter = true;
        assert!(is_even(&s));
    }

    #[test]
    fn the_ribbon_is_a_valid_mesh_that_covers_the_line() {
        let s = stroke(PenKind::Fountain, 4.0, scribble(15));
        let curve = subdivide(&s.points, STEP);
        let mesh = ribbon(&s, &curve, Pos2::new(100.0, 50.0), Color32::BLACK, 1.0).unwrap();
        assert!(mesh.indices.iter().all(|i| (*i as usize) < mesh.vertices.len()), "indices in range");
        assert_eq!(mesh.indices.len() % 3, 0);
        assert!(mesh.vertices.iter().all(|v| v.pos.x.is_finite() && v.pos.y.is_finite()));
        // the line's own points lie inside the ribbon's bounds
        let r = eframe::egui::Rect::from_points(&mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>());
        for p in &s.points {
            assert!(r.contains(Pos2::new(100.0 + p[0], 50.0 + p[1])));
        }
        // soft edges: the outermost vertices of every ring are transparent, the middle ones are ink
        assert!(mesh
            .vertices
            .chunks(4)
            .all(|q| q[0].color == Color32::TRANSPARENT && q[3].color == Color32::TRANSPARENT && q[1].color != Color32::TRANSPARENT));
        assert!(ribbon(&s, &curve[..1], Pos2::ZERO, Color32::BLACK, 1.0).is_none());
    }

    #[test]
    fn repeated_points_do_not_break_the_ribbon() {
        let pts = vec![[5.0, 5.0, 0.5], [5.0, 5.0, 0.5], [5.0, 5.0, 0.5], [20.0, 5.0, 0.5], [20.0, 5.0, 0.5]];
        let s = stroke(PenKind::Fountain, 3.0, pts.clone());
        let mesh = ribbon(&s, &subdivide(&pts, STEP), Pos2::ZERO, Color32::BLACK, 1.0).unwrap();
        assert!(mesh.vertices.iter().all(|v| v.pos.x.is_finite() && v.pos.y.is_finite()));
    }

    #[test]
    fn pencil_grain_is_smooth_not_beaded() {
        let g: Vec<f32> = (0..400).map(|i| grain(i as f32 * 0.25)).collect();
        assert!(g.iter().all(|g| (0.55..=1.0).contains(g)));
        assert!(g.windows(2).all(|w| (w[1] - w[0]).abs() < 0.12), "changes gradually from point to point");
        assert!(g.iter().cloned().fold(0.0, f32::max) - g.iter().cloned().fold(1.0, f32::min) > 0.1, "but there is grain");
    }

    /// Real-device feedback (Tab S11, 0.8.0): "all pens feel like writing with watercolour". The soft edge
    /// was one page unit, which the page zoom and the screen density blew up to several device pixels of
    /// half-transparent fringe. It is now one device pixel at every zoom, and the line's body is solid.
    #[test]
    fn the_soft_edge_is_one_device_pixel_at_every_zoom() {
        let s = stroke(PenKind::Fountain, 3.0, scribble(15));
        let curve = subdivide(&s.points, STEP);
        for px in [1.0, 0.5, 0.2, 0.1] {
            let mesh = ribbon(&s, &curve, Pos2::ZERO, Color32::BLACK, px).unwrap();
            for q in mesh.vertices.chunks(4) {
                let fringe = (q[0].pos - q[1].pos).length();
                assert!((fringe - px).abs() < 1e-3 || q[1].color != Color32::BLACK, "fringe {fringe} at px {px}");
            }
            // mid-stroke, the solid body is wider than the fringe as soon as a page unit spans 2+ device pixels
            let mid = &mesh.vertices[mesh.vertices.len() / 8 * 4..][..4];
            assert!((mid[1].pos - mid[2].pos).length() > px || px >= 1.0, "solid body at px {px}");
        }
    }

    #[test]
    fn pens_are_fully_opaque_and_only_the_highlighter_shows_through() {
        for pen in [PenKind::Fountain, PenKind::Ballpoint, PenKind::Pencil] {
            let s = stroke(pen, 3.0, scribble(20));
            let mesh = ribbon(&s, &subdivide(&s.points, STEP), Pos2::ZERO, Color32::from_rgb(30, 41, 59), 0.25).unwrap();
            // every ring wider than a device pixel (the cap's last sliver fades, as anti-aliasing should)
            let body: Vec<_> = mesh.vertices.chunks(4).filter(|q| (q[1].pos - q[2].pos).length() > 1e-3).map(|q| q[1].color).collect();
            assert!(body.len() > 20 && body.iter().all(|c| c.a() == 255), "{pen:?}: the ink itself is solid");
        }
        // the pencil keeps its grain as a tone, not as transparency
        let a = graphite(Color32::from_rgb(20, 20, 20), 0.55);
        let b = graphite(Color32::from_rgb(20, 20, 20), 1.0);
        assert_eq!((a.a(), b.a()), (255, 255));
        assert!(a.r() > b.r() && a.r() < 70, "lighter graphite at the light grain, still dark: {a:?}");
        assert_eq!(b, Color32::from_rgb(20, 20, 20));
        // a faded stroke (replay) keeps its own transparency
        assert_eq!(graphite(Color32::from_rgba_unmultiplied(20, 20, 20, 30), 0.7).a(), 30);
    }
}
