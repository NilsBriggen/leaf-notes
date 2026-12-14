//! Lasso selection: which strokes a freehand loop picks up, and moving them.
//! Plain geometry in page coordinates, so it can be tested without a screen.

use crate::model::Stroke;
use eframe::egui::{Pos2, Rect, Vec2};

/// A stroke is picked up when more than half of its length is inside the loop.
const INSIDE_SHARE: f32 = 0.5;
/// Ink is looked at every this many points along its path (page units): a ruler line drawn as two
/// points counts by its length, not as two samples.
const SAMPLE_STEP: f32 = 4.0;
/// A loop smaller than this (page units) is a tap, not a selection.
const MIN_LOOP: f32 = 6.0;

/// Whether `p` lies inside the polygon `poly` (even-odd rule). Fewer than three corners enclose nothing.
pub(crate) fn point_in_poly(p: Pos2, poly: &[Pos2]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Points along the stroke at most `SAMPLE_STEP` apart (its own points included).
fn along(points: &[[f32; 3]]) -> Vec<Pos2> {
    let mut out = Vec::with_capacity(points.len());
    let mut prev: Option<Pos2> = None;
    for q in points {
        let q = Pos2::new(q[0], q[1]);
        if let Some(p) = prev {
            let n = ((q - p).length() / SAMPLE_STEP).ceil().max(1.0) as usize;
            for k in 1..n {
                out.push(p + (q - p) * (k as f32 / n as f32));
            }
        }
        out.push(q);
        prev = Some(q);
    }
    out
}

/// The ids of the strokes the loop `poly` selects: those with more than half of their path inside it.
/// A stroke that is a single dot is selected when the dot is inside. Strokes are returned in page order.
pub(crate) fn select(strokes: &[Stroke], poly: &[Pos2]) -> Vec<u64> {
    if poly.len() < 3 || Rect::from_points(poly).size().max_elem() < MIN_LOOP {
        return vec![];
    }
    let bounds = Rect::from_points(poly);
    strokes
        .iter()
        .filter(|s| {
            if s.points.is_empty() {
                return false;
            }
            // cheap reject: nothing of the stroke is anywhere near the loop
            let mut hull = Rect::NOTHING;
            for q in &s.points {
                hull.extend_with(Pos2::new(q[0], q[1]));
            }
            if !hull.intersects(bounds) {
                return false;
            }
            let path = along(&s.points);
            let inside = path.iter().filter(|q| point_in_poly(**q, poly)).count();
            inside as f32 > path.len() as f32 * INSIDE_SHARE
        })
        .map(|s| s.id)
        .collect()
}

/// Move the strokes in `ids` by `d`. Only the places change: colour, width and pressure stay as drawn.
pub(crate) fn translate(strokes: &mut [Stroke], ids: &[u64], d: Vec2) {
    for s in strokes.iter_mut().filter(|s| ids.contains(&s.id)) {
        for q in &mut s.points {
            q[0] += d.x;
            q[1] += d.y;
        }
    }
}

/// Remove the strokes in `ids`; returns how many went.
pub(crate) fn remove(strokes: &mut Vec<Stroke>, ids: &[u64]) -> usize {
    let before = strokes.len();
    strokes.retain(|s| !ids.contains(&s.id));
    before - strokes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PenKind;

    fn line(id: u64, pts: &[(f32, f32)]) -> Stroke {
        Stroke {
            id,
            points: pts.iter().map(|p| [p.0, p.1, 0.7]).collect(),
            color: [10, 20, 30, 255],
            width: 2.5,
            highlighter: false,
            pen: PenKind::Fountain,
            t: 3.0,
        }
    }

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Pos2> {
        vec![
            Pos2::new(x0, y0),
            Pos2::new(x1, y0),
            Pos2::new(x1, y1),
            Pos2::new(x0, y1),
        ]
    }

    #[test]
    fn a_point_is_in_or_out_of_the_loop() {
        let sq = square(0.0, 0.0, 100.0, 100.0);
        assert!(point_in_poly(Pos2::new(50.0, 50.0), &sq));
        assert!(!point_in_poly(Pos2::new(150.0, 50.0), &sq));
        assert!(!point_in_poly(Pos2::new(50.0, -1.0), &sq));
        // a concave loop (an L) does not swallow its notch
        let l = vec![
            Pos2::new(0.0, 0.0),
            Pos2::new(100.0, 0.0),
            Pos2::new(100.0, 40.0),
            Pos2::new(40.0, 40.0),
            Pos2::new(40.0, 100.0),
            Pos2::new(0.0, 100.0),
        ];
        assert!(point_in_poly(Pos2::new(20.0, 80.0), &l));
        assert!(!point_in_poly(Pos2::new(80.0, 80.0), &l));
    }

    #[test]
    fn nothing_is_inside_less_than_a_triangle() {
        assert!(!point_in_poly(Pos2::new(1.0, 1.0), &[]));
        assert!(!point_in_poly(
            Pos2::new(1.0, 1.0),
            &[Pos2::new(0.0, 0.0), Pos2::new(5.0, 5.0)]
        ));
    }

    #[test]
    fn strokes_inside_the_loop_are_picked_and_strokes_outside_are_not() {
        let strokes = vec![
            line(1, &[(20.0, 20.0), (40.0, 30.0), (60.0, 25.0)]),
            line(2, &[(300.0, 300.0), (320.0, 310.0)]),
            line(3, &[(70.0, 70.0), (80.0, 90.0)]),
        ];
        let got = select(&strokes, &square(0.0, 0.0, 100.0, 100.0));
        assert_eq!(got, vec![1, 3]);
    }

    #[test]
    fn a_stroke_mostly_outside_is_left_and_one_mostly_inside_is_taken() {
        let loop_ = square(0.0, 0.0, 100.0, 100.0);
        // a line from x=60 to x=200: 40 of 140 inside
        let mostly_out = line(1, &[(60.0, 50.0), (200.0, 50.0)]);
        // a line from x=-20 to x=80: 80 of 100 inside
        let mostly_in = line(2, &[(-20.0, 50.0), (80.0, 50.0)]);
        assert_eq!(select(&[mostly_out, mostly_in], &loop_), vec![2]);
    }

    #[test]
    fn a_long_line_drawn_with_two_points_counts_by_its_length() {
        // Two points only: one inside, one far outside. By points that is 50%; by length it is a sliver.
        let ruler = line(1, &[(10.0, 50.0), (900.0, 50.0)]);
        assert!(select(&[ruler], &square(0.0, 0.0, 100.0, 100.0)).is_empty());
        // and the other way round: two points, both inside but the span crosses the loop edge? no, a convex
        // loop keeps the whole span: it is taken
        let short = line(2, &[(10.0, 50.0), (90.0, 50.0)]);
        assert_eq!(select(&[short], &square(0.0, 0.0, 100.0, 100.0)), vec![2]);
    }

    #[test]
    fn dots_and_empty_strokes() {
        let dot = line(1, &[(50.0, 50.0)]);
        let outside_dot = line(2, &[(500.0, 50.0)]);
        let empty = line(3, &[]);
        assert_eq!(
            select(&[dot, outside_dot, empty], &square(0.0, 0.0, 100.0, 100.0)),
            vec![1]
        );
    }

    #[test]
    fn a_tap_or_a_scribble_too_small_selects_nothing() {
        let dot = line(1, &[(50.0, 50.0), (52.0, 52.0)]);
        assert!(select(std::slice::from_ref(&dot), &[]).is_empty());
        assert!(select(
            std::slice::from_ref(&dot),
            &[Pos2::new(49.0, 49.0), Pos2::new(53.0, 49.0)]
        )
        .is_empty());
        assert!(
            select(&[dot], &square(49.0, 49.0, 53.0, 53.0)).is_empty(),
            "too small to be a loop"
        );
    }

    #[test]
    fn highlighters_are_picked_up_like_any_other_ink() {
        let mut h = line(1, &[(10.0, 10.0), (90.0, 10.0)]);
        h.highlighter = true;
        assert_eq!(select(&[h], &square(0.0, 0.0, 100.0, 100.0)), vec![1]);
    }

    #[test]
    fn moving_changes_the_places_and_nothing_else() {
        let mut strokes = vec![
            line(1, &[(10.0, 10.0), (20.0, 20.0)]),
            line(2, &[(30.0, 30.0)]),
        ];
        let before = strokes.clone();
        translate(&mut strokes, &[1], Vec2::new(5.0, -3.0));
        assert_eq!(strokes[0].points[0], [15.0, 7.0, 0.7]);
        assert_eq!(strokes[0].points[1], [25.0, 17.0, 0.7]);
        assert_eq!(strokes[1].points, before[1].points, "unselected ink stays");
        assert_eq!(strokes[0].color, before[0].color);
        assert_eq!(strokes[0].width, before[0].width);
        assert_eq!(strokes[0].t, before[0].t);
        translate(&mut strokes, &[1], Vec2::new(-5.0, 3.0));
        assert_eq!(strokes[0].points, before[0].points, "and back again");
    }

    #[test]
    fn a_moved_selection_is_still_selected_by_the_same_loop_moved_along() {
        let mut strokes = vec![line(1, &[(10.0, 10.0), (60.0, 40.0)])];
        let d = Vec2::new(200.0, 100.0);
        translate(&mut strokes, &[1], d);
        assert!(select(&strokes, &square(0.0, 0.0, 100.0, 100.0)).is_empty());
        let moved: Vec<Pos2> = square(0.0, 0.0, 100.0, 100.0)
            .iter()
            .map(|p| *p + d)
            .collect();
        assert_eq!(select(&strokes, &moved), vec![1]);
    }

    #[test]
    fn deleting_takes_only_the_selection() {
        let mut strokes = vec![
            line(1, &[(1.0, 1.0)]),
            line(2, &[(2.0, 2.0)]),
            line(3, &[(3.0, 3.0)]),
        ];
        assert_eq!(remove(&mut strokes, &[1, 3, 99]), 2);
        assert_eq!(strokes.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(remove(&mut strokes, &[]), 0);
    }
}
