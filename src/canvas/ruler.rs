//! The ruler: a straight edge laid on the page. Move it with a finger or the mouse, turn it with the knob at
//! its end, and a pen that starts against either long edge draws a straight line along it. Where it is and how
//! it constrains ink are plain geometry, tested without a screen; the painting and the pointer handling sit
//! below.

use crate::*;
use eframe::egui::{Align2, FontId, Rect};

/// Length and thickness of the ruler (page units: 96 to the inch).
pub(crate) const LENGTH: f32 = 560.0;
pub(crate) const THICK: f32 = 72.0;
/// A pen this close outside an edge, or this far inside it, draws along that edge (page units).
const REACH: f32 = 16.0;
const INSIDE: f32 = 22.0;
/// Page units to a centimetre and to an inch.
const CM: f32 = 96.0 / 2.54;
const INCH: f32 = 96.0;
/// The knob turns in steps of 15 degrees when the ruler is within 2.5 degrees of one.
const STEP: f32 = 15.0;
const TOLERANCE: f32 = 2.5;
/// How far past the ends the knob and the close button sit, and how big they are on the screen (points).
const END_GAP: f32 = 34.0;
const BUTTON: f32 = 34.0;

/// The two long edges: `Top` is on the side the ruler's normal points away from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Side {
    Top,
    Bottom,
}

/// What a press on the ruler took hold of.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Grab {
    /// The body: the ruler follows the pointer, keeping this distance from it.
    Body(Vec2),
    /// The knob: the ruler turns to follow the pointer.
    Knob,
    /// The close button was pressed; nothing more happens until the pointer lifts.
    Closed,
}

/// Which part of the ruler a point is on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Part {
    Knob,
    Close,
    /// Within reach of a long edge, where a pen draws.
    Edge(Side),
    Body,
}

#[derive(Clone, Debug)]
pub(crate) struct Ruler {
    pub on: bool,
    /// Middle of the ruler on the page; put in the middle of the view when it first appears.
    pub center: Option<Pos2>,
    /// Radians, of the ruler's long axis from the page's x axis.
    pub angle: f32,
    pub grab: Option<Grab>,
    /// The edge the stroke being drawn follows.
    pub along: Option<Side>,
}

impl Default for Ruler {
    fn default() -> Self {
        Ruler {
            on: false,
            center: None,
            angle: 0.0,
            grab: None,
            along: None,
        }
    }
}

/// The angle (radians) turned to the nearest multiple of 15 degrees when it is within 2.5 of one.
pub(crate) fn snap_angle(a: f32) -> f32 {
    let deg = a.to_degrees();
    let near = (deg / STEP).round() * STEP;
    if (deg - near).abs() <= TOLERANCE {
        near.to_radians()
    } else {
        a
    }
}

impl Ruler {
    pub(crate) fn axis(&self) -> Vec2 {
        Vec2::new(self.angle.cos(), self.angle.sin())
    }

    pub(crate) fn normal(&self) -> Vec2 {
        let a = self.axis();
        Vec2::new(-a.y, a.x)
    }

    fn middle(&self) -> Pos2 {
        self.center.unwrap_or(Pos2::ZERO)
    }

    /// (along the ruler, across it) of a page point, measured from the middle.
    pub(crate) fn local(&self, p: Pos2) -> Vec2 {
        let d = p - self.middle();
        Vec2::new(d.dot(self.axis()), d.dot(self.normal()))
    }

    pub(crate) fn at(&self, along: f32, across: f32) -> Pos2 {
        self.middle() + self.axis() * along + self.normal() * across
    }

    pub(crate) fn contains(&self, p: Pos2) -> bool {
        let l = self.local(p);
        l.x.abs() <= LENGTH / 2.0 && l.y.abs() <= THICK / 2.0
    }

    /// The corners, clockwise from the top left.
    pub(crate) fn corners(&self) -> [Pos2; 4] {
        let (h, w) = (LENGTH / 2.0, THICK / 2.0);
        [
            self.at(-h, -w),
            self.at(h, -w),
            self.at(h, w),
            self.at(-h, w),
        ]
    }

    /// The point where the knob sits and where the close button sits.
    pub(crate) fn knob(&self) -> Pos2 {
        self.at(LENGTH / 2.0 + END_GAP, 0.0)
    }

    pub(crate) fn close(&self) -> Pos2 {
        self.at(-LENGTH / 2.0 - END_GAP, 0.0)
    }

    /// The long edge a pen at `p` is against, if it is.
    pub(crate) fn edge_side(&self, p: Pos2) -> Option<Side> {
        let l = self.local(p);
        let reach = LENGTH / 2.0 + REACH;
        if l.x.abs() > reach {
            return None;
        }
        let w = THICK / 2.0;
        if l.y >= -w - REACH && l.y <= -w + INSIDE {
            Some(Side::Top)
        } else if l.y <= w + REACH && l.y >= w - INSIDE {
            Some(Side::Bottom)
        } else {
            None
        }
    }

    /// The long edge a pen at `p` would draw along: the ruler is out and `p` is against one of its edges.
    pub(crate) fn side_at(&self, p: Pos2) -> Option<Side> {
        if self.on && self.center.is_some() {
            self.edge_side(p)
        } else {
            None
        }
    }

    /// What a press at `p` is on. `zoom` is screen points per page unit: the buttons stay finger-sized.
    pub(crate) fn part(&self, p: Pos2, zoom: f32) -> Option<Part> {
        let r = BUTTON / 2.0 / zoom.max(0.1);
        if p.distance(self.knob()) <= r {
            Some(Part::Knob)
        } else if p.distance(self.close()) <= r {
            Some(Part::Close)
        } else if let Some(side) = self.edge_side(p) {
            Some(Part::Edge(side))
        } else if self.contains(p) {
            Some(Part::Body)
        } else {
            None
        }
    }

    /// `p` moved onto the edge `side`, no further along than the ruler reaches.
    pub(crate) fn project(&self, side: Side, p: Pos2) -> Pos2 {
        let l = self.local(p);
        let across = match side {
            Side::Top => -THICK / 2.0,
            Side::Bottom => THICK / 2.0,
        };
        self.at(l.x.clamp(-LENGTH / 2.0, LENGTH / 2.0), across)
    }

    /// The angle shown to the person: 0 to 179 degrees (a ruler has no front end).
    pub(crate) fn degrees(&self) -> i32 {
        (self.angle.to_degrees().rem_euclid(180.0).round() as i32) % 180
    }

    /// Turn the ruler so its knob is on the line from the middle to `p`.
    pub(crate) fn turn_to(&mut self, p: Pos2) {
        let d = p - self.middle();
        if d.length() > 4.0 {
            self.angle = snap_angle(d.y.atan2(d.x));
        }
    }

    /// Ticks along the edge `side`: (along, length, label), in centimetres on the top edge and inches on the
    /// bottom one. Each centimetre is long and numbered, each half a short one, each millimetre the shortest;
    /// on the inch edge every inch is numbered, every eighth ticks.
    pub(crate) fn ticks(&self, side: Side) -> Vec<(f32, f32, Option<u32>)> {
        let (unit, parts) = match side {
            Side::Top => (CM, 10),
            Side::Bottom => (INCH, 8),
        };
        let half = LENGTH / 2.0;
        let n = (LENGTH / unit * parts as f32).floor() as u32;
        (0..=n)
            .map(|i| {
                let along = -half + i as f32 * unit / parts as f32;
                let (len, label) = if i % parts == 0 {
                    (16.0, Some(i / parts))
                } else if i % (parts / 2) == 0 {
                    // the half: half a centimetre, half an inch
                    (11.0, None)
                } else if parts == 8 && i % 2 == 0 {
                    (8.0, None)
                } else {
                    (6.0, None)
                };
                (along, len, label)
            })
            .collect()
    }

    /// Whether the pointer is busy with the ruler (so the pen must not draw under it).
    pub(crate) fn grabbing(&self) -> bool {
        self.grab.is_some()
    }
}

/// Handle the pointer on the ruler for this frame. `o` is where the page starts on screen, `view` the part of
/// the page in view (the ruler first appears in its middle).
pub(crate) fn input(ui: &egui::Ui, o: Pos2, view: Rect, st: &mut St) {
    let r = &mut st.canvas.ruler;
    if !r.on || st.canvas.tool == Tool::Type {
        r.grab = None;
        r.along = None;
        return;
    }
    if r.center.is_none() {
        r.center = Some(view.center());
        r.angle = 0.0;
    }
    let from_global = ui
        .ctx()
        .layer_transform_from_global(ui.layer_id())
        .unwrap_or_default();
    let page = |q: Pos2| from_global * q - o.to_vec2();
    let (pressed, down, pos, origin) = ui.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.pointer.latest_pos(),
            i.pointer.press_origin(),
        )
    });
    let zoom = st.canvas.zoom_now.max(0.1);
    let draws = matches!(st.canvas.tool, Tool::Pen | Tool::Highlighter) && !st.canvas.ink_pass;
    let r = &mut st.canvas.ruler;
    // a press on the toolbar or a sheet above the page is not a press on the ruler
    let covered = origin.is_some_and(|q| {
        ui.ctx()
            .layer_id_at(q)
            .is_some_and(|l| l.order != egui::Order::Middle && l.order != egui::Order::Background)
    });
    if pressed && !covered {
        r.grab = origin.map(page).and_then(|p| match r.part(p, zoom) {
            Some(Part::Knob) => Some(Grab::Knob),
            Some(Part::Close) => {
                r.on = false;
                Some(Grab::Closed)
            }
            Some(Part::Edge(_)) if draws => None,
            Some(Part::Edge(_) | Part::Body) => Some(Grab::Body(p - r.middle())),
            None => None,
        });
    }
    if !down {
        r.grab = None;
        return;
    }
    let Some(p) = pos.map(page) else {
        return;
    };
    match r.grab {
        Some(Grab::Body(offset)) => r.center = Some(p - offset),
        Some(Grab::Knob) => r.turn_to(p),
        Some(Grab::Closed) | None => {}
    }
    if r.grab.is_some() {
        ui.ctx().request_repaint();
    }
}

/// Paint the ruler over the page.
pub(crate) fn paint(ui: &egui::Ui, painter: &egui::Painter, o: Pos2, st: &St) {
    let r = &st.canvas.ruler;
    if !r.on || st.canvas.tool == Tool::Type || r.center.is_none() || st.canvas.capture.is_some() {
        return;
    }
    let zoom = st.canvas.zoom_now.max(0.1);
    let px = |v: f32| v / zoom;
    let v = ui.visuals();
    let dark = v.dark_mode;
    let acc = accent(ui);
    let shift = o.to_vec2();
    let at = |p: Pos2| p + shift;
    let (fill, rim, ink) = if dark {
        (
            Color32::from_rgba_unmultiplied(70, 86, 88, 150),
            Color32::from_white_alpha(70),
            Color32::from_rgb(214, 224, 224),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 150),
            Color32::from_black_alpha(50),
            Color32::from_rgb(52, 66, 70),
        )
    };
    let corners = r.corners().map(at);
    painter.add(egui::Shape::convex_polygon(
        corners.to_vec(),
        fill,
        EStroke::new(px(1.0), rim),
    ));
    for side in [Side::Top, Side::Bottom] {
        let (across, dir) = match side {
            Side::Top => (-THICK / 2.0, 1.0),
            Side::Bottom => (THICK / 2.0, -1.0),
        };
        painter.line_segment(
            [
                at(r.at(-LENGTH / 2.0, across)),
                at(r.at(LENGTH / 2.0, across)),
            ],
            EStroke::new(px(1.6), acc),
        );
        for (along, len, label) in r.ticks(side) {
            painter.line_segment(
                [at(r.at(along, across)), at(r.at(along, across + dir * len))],
                EStroke::new(px(1.0), ink),
            );
            if let Some(n) = label {
                label_at(
                    painter,
                    at(r.at(along, across + dir * (len + 8.0))),
                    r.angle,
                    n.to_string(),
                    ink,
                );
            }
        }
    }
    // the angle, in the middle
    label_at(
        painter,
        at(r.middle()),
        r.angle,
        format!("{}°", r.degrees()),
        acc,
    );
    // the knob and the close button, finger-sized on the screen
    let radius = px(BUTTON) / 2.0;
    for (p, glyph, on) in [
        (r.knob(), icons::ROTATE, r.grab == Some(Grab::Knob)),
        (r.close(), icons::CLOSE, false),
    ] {
        let c = at(p);
        painter.circle(
            c,
            radius,
            if on { acc } else { v.extreme_bg_color },
            EStroke::new(px(1.2), if on { acc } else { rim }),
        );
        painter.text(
            c,
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(px(17.0)),
            if on { Color32::WHITE } else { v.text_color() },
        );
    }
}

/// Text centred on `at`, turned with the ruler (kept the right way up).
fn label_at(painter: &egui::Painter, at: Pos2, angle: f32, text: String, color: Color32) {
    let galley = painter.layout_no_wrap(text, FontId::proportional(10.0), color);
    let turn = if angle.cos() < 0.0 {
        angle + std::f32::consts::PI
    } else {
        angle
    };
    let rot = egui::emath::Rot2::from_angle(turn);
    let pos = at - rot * (galley.size() / 2.0);
    painter.add(egui::epaint::TextShape::new(pos, galley, color).with_angle(turn));
}

/// Text the ruler's buttons show through a variable, for the translation check.
#[cfg(test)]
pub(crate) fn indirect_texts() -> Vec<&'static str> {
    vec![
        "Ruler",
        "Draw straight lines along a ruler you can move and turn",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, deg: f32) -> Ruler {
        Ruler {
            on: true,
            center: Some(Pos2::new(x, y)),
            angle: deg.to_radians(),
            grab: None,
            along: None,
        }
    }

    fn near(a: Pos2, b: Pos2) -> bool {
        a.distance(b) < 0.01
    }

    #[test]
    fn a_level_ruler_is_a_box_around_its_middle() {
        let r = at(300.0, 200.0, 0.0);
        let c = r.corners();
        assert!(near(
            c[0],
            Pos2::new(300.0 - LENGTH / 2.0, 200.0 - THICK / 2.0)
        ));
        assert!(near(
            c[2],
            Pos2::new(300.0 + LENGTH / 2.0, 200.0 + THICK / 2.0)
        ));
        assert!(r.contains(Pos2::new(300.0, 200.0)));
        assert!(!r.contains(Pos2::new(300.0, 200.0 + THICK)));
    }

    #[test]
    fn a_turned_ruler_covers_what_the_turn_brings_under_it() {
        let r = at(0.0, 0.0, 90.0);
        // turned upright: long in y, narrow in x
        assert!(r.contains(Pos2::new(0.0, LENGTH / 2.0 - 5.0)));
        assert!(!r.contains(Pos2::new(LENGTH / 2.0 - 5.0, 0.0)));
        let l = r.local(Pos2::new(0.0, 100.0));
        assert!((l.x - 100.0).abs() < 0.01 && l.y.abs() < 0.01);
    }

    #[test]
    fn a_pen_against_either_long_edge_is_on_that_edge() {
        let r = at(300.0, 200.0, 0.0);
        let top = 200.0 - THICK / 2.0;
        let bottom = 200.0 + THICK / 2.0;
        assert_eq!(r.edge_side(Pos2::new(300.0, top - 6.0)), Some(Side::Top));
        assert_eq!(r.edge_side(Pos2::new(300.0, top + 10.0)), Some(Side::Top));
        assert_eq!(
            r.edge_side(Pos2::new(300.0, bottom + 6.0)),
            Some(Side::Bottom)
        );
        assert_eq!(
            r.edge_side(Pos2::new(300.0, 200.0)),
            None,
            "the middle is not an edge"
        );
        assert_eq!(
            r.edge_side(Pos2::new(300.0, top - 60.0)),
            None,
            "too far away"
        );
        assert_eq!(
            r.edge_side(Pos2::new(300.0 + LENGTH, top - 4.0)),
            None,
            "past the end"
        );
    }

    #[test]
    fn a_stroke_along_the_edge_comes_out_dead_straight() {
        for deg in [0.0, 30.0, 90.0, 137.0] {
            let r = at(250.0, 250.0, deg);
            for side in [Side::Top, Side::Bottom] {
                // a shaky hand: points scatter around the edge
                let pts: Vec<Pos2> = (0..20)
                    .map(|i| {
                        let along = -200.0 + i as f32 * 20.0;
                        let wobble = if i % 2 == 0 { 7.0 } else { -6.0 };
                        let across = if side == Side::Top {
                            -THICK / 2.0
                        } else {
                            THICK / 2.0
                        };
                        r.at(along, across + wobble)
                    })
                    .collect();
                let out: Vec<Pos2> = pts.iter().map(|p| r.project(side, *p)).collect();
                let want = if side == Side::Top {
                    -THICK / 2.0
                } else {
                    THICK / 2.0
                };
                for p in &out {
                    assert!((r.local(*p).y - want).abs() < 0.01, "{deg} {side:?}");
                }
                // order along the edge is kept
                let along: Vec<f32> = out.iter().map(|p| r.local(*p).x).collect();
                assert!(along.windows(2).all(|w| w[1] > w[0]));
            }
        }
    }

    #[test]
    fn a_line_cannot_run_past_the_end_of_the_ruler() {
        let r = at(0.0, 0.0, 0.0);
        let p = r.project(Side::Top, Pos2::new(LENGTH, -THICK / 2.0 - 3.0));
        assert!((p.x - LENGTH / 2.0).abs() < 0.01);
        let p = r.project(Side::Top, Pos2::new(-LENGTH, 0.0));
        assert!((p.x + LENGTH / 2.0).abs() < 0.01);
    }

    #[test]
    fn the_knob_turns_the_ruler_and_clicks_into_place() {
        let mut r = at(100.0, 100.0, 0.0);
        // a pointer straight below the middle turns it upright
        r.turn_to(Pos2::new(100.0, 400.0));
        assert!((r.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert_eq!(r.degrees(), 90);
        // 44 degrees is within 2.5 of 45: it clicks to 45
        let a = 44.0f32.to_radians();
        r.turn_to(Pos2::new(100.0 + 300.0 * a.cos(), 100.0 + 300.0 * a.sin()));
        assert_eq!(r.degrees(), 45);
        // 40 degrees is in between: it stays where it is
        let a = 40.0f32.to_radians();
        r.turn_to(Pos2::new(100.0 + 300.0 * a.cos(), 100.0 + 300.0 * a.sin()));
        assert_eq!(r.degrees(), 40);
        // a pointer on the middle does not spin it
        let before = r.angle;
        r.turn_to(Pos2::new(101.0, 100.0));
        assert_eq!(r.angle, before);
    }

    #[test]
    fn angles_snap_only_when_close() {
        assert!((snap_angle(14.0f32.to_radians()).to_degrees() - 15.0).abs() < 1e-3);
        assert!((snap_angle(8.0f32.to_radians()).to_degrees() - 8.0).abs() < 1e-3);
        assert!(snap_angle(-0.5f32.to_radians()).abs() < 1e-6);
        assert!((snap_angle(91.0f32.to_radians()).to_degrees() - 90.0).abs() < 1e-3);
    }

    #[test]
    fn the_angle_shown_has_no_front_end() {
        assert_eq!(at(0.0, 0.0, 0.0).degrees(), 0);
        assert_eq!(at(0.0, 0.0, 180.0).degrees(), 0);
        assert_eq!(at(0.0, 0.0, -45.0).degrees(), 135);
        assert_eq!(at(0.0, 0.0, 270.0).degrees(), 90);
    }

    #[test]
    fn the_buttons_sit_past_the_ends_and_stay_finger_sized() {
        let r = at(300.0, 300.0, 0.0);
        assert!(near(
            r.knob(),
            Pos2::new(300.0 + LENGTH / 2.0 + END_GAP, 300.0)
        ));
        assert!(near(
            r.close(),
            Pos2::new(300.0 - LENGTH / 2.0 - END_GAP, 300.0)
        ));
        assert_eq!(r.part(r.knob(), 1.0), Some(Part::Knob));
        assert_eq!(r.part(r.close(), 1.0), Some(Part::Close));
        // zoomed far out the page unit is small: the hit area grows to stay 34 points across
        let off = r.knob() + Vec2::new(30.0, 0.0);
        assert_eq!(r.part(off, 1.0), None);
        assert_eq!(r.part(off, 0.5), Some(Part::Knob));
    }

    #[test]
    fn parts_are_told_apart() {
        let r = at(300.0, 300.0, 0.0);
        assert_eq!(r.part(Pos2::new(300.0, 300.0), 1.0), Some(Part::Body));
        assert_eq!(
            r.part(Pos2::new(300.0, 300.0 - THICK / 2.0 - 4.0), 1.0),
            Some(Part::Edge(Side::Top))
        );
        assert_eq!(r.part(Pos2::new(0.0, 0.0), 1.0), None);
    }

    #[test]
    fn the_top_edge_counts_centimetres_and_the_bottom_edge_inches() {
        let r = at(0.0, 0.0, 0.0);
        let cm = r.ticks(Side::Top);
        let labels: Vec<u32> = cm.iter().filter_map(|t| t.2).collect();
        assert_eq!(labels, (0..=14).collect::<Vec<_>>(), "560 units is 14.8 cm");
        // a centimetre is 96 / 2.54 units, ten ticks to it
        assert!((cm[10].0 - cm[0].0 - 96.0 / 2.54).abs() < 0.01);
        assert!(cm[0].1 > cm[5].1 && cm[5].1 > cm[1].1, "cm, half cm, mm");
        let inch = r.ticks(Side::Bottom);
        let labels: Vec<u32> = inch.iter().filter_map(|t| t.2).collect();
        assert_eq!(
            labels,
            (0..=5).collect::<Vec<_>>(),
            "560 units is 5.8 inches"
        );
        assert!((inch[8].0 - inch[0].0 - 96.0).abs() < 0.01);
        // every tick stays on the ruler
        for (along, ..) in cm.iter().chain(&inch) {
            assert!(along.abs() <= LENGTH / 2.0 + 0.01);
        }
    }
}
