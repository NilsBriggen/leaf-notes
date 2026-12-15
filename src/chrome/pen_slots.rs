//! Five favourite pens, a tap away in Bar 2 and in the S Pen's radial quick palette (both read the same slots).
//!
//! * Tap a slot: write with that pen (kind, colour, width).
//! * Hold a slot ([`HOLD_SECS`]): keep the pen in hand there. An empty slot takes it on a tap.
//! * Drag a slot sideways: move it; the others close up.
//! * Right-click (or the context menu of a long press with a mouse): save here, or empty the slot.
//!
//! The slots live in the settings (`Prefs::pen_slots`), saved with every other setting.

use crate::model::{default_pens, Pen};
use eframe::egui::{Pos2, Rect, Vec2};

/// How many favourite pens there are.
pub(crate) const SLOTS: usize = 5;
/// The slots, left to right (`None`: empty).
pub(crate) type Slots = [Option<Pen>; SLOTS];
/// Holding a slot this long keeps the pen in hand there.
pub(crate) const HOLD_SECS: f64 = 0.5;
/// A press that moves this far is a drag (reorder), not a tap or a hold.
pub(crate) const DRAG_PX: f32 = 8.0;

/// A new install's slots: the ink pen, blue and red ballpoints, the pencil and the green marker.
pub(crate) fn default_slots() -> Slots {
    let d = default_pens();
    [Some(d[0]), Some(d[1]), Some(d[2]), Some(d[3]), Some(d[5])]
}

/// Two pens write the same (kind, colour, width).
pub(crate) fn same(a: &Pen, b: &Pen) -> bool {
    a.kind == b.kind && a.color == b.color && (a.width - b.width).abs() < 0.05
}

/// The slot that holds the pen in hand, if one does.
pub(crate) fn active(slots: &Slots, pen: &Pen) -> Option<usize> {
    slots.iter().position(|s| s.as_ref().is_some_and(|s| same(s, pen)))
}

/// Move the slot at `from` to `to`; the slots between close up.
pub(crate) fn move_slot(slots: &mut Slots, from: usize, to: usize) {
    if from >= SLOTS || to >= SLOTS || from == to {
        return;
    }
    let s = slots[from];
    if from < to {
        slots.copy_within(from + 1..=to, from);
    } else {
        slots.copy_within(to..from, to + 1);
    }
    slots[to] = s;
}

/// The slot a drag over the row lands on: the row starts at `x0`, each slot is `w` wide.
pub(crate) fn drop_index(x0: f32, w: f32, x: f32) -> usize {
    (((x - x0) / w.max(1.0)).floor().max(0.0) as usize).min(SLOTS - 1)
}

/// What a press on a slot turned out to be.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Press {
    /// Still down, nothing decided yet.
    Pending,
    /// Short and still: use the pen (or fill an empty slot).
    Tap,
    /// Held still: keep the pen in hand here (fires once, while still down).
    Hold,
    /// Moved: reordering.
    Drag,
}

/// A press on a slot, followed from the moment it lands until it lifts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct SlotPress {
    pub slot: usize,
    pub start: f64,
    pub origin: Pos2,
    /// The hold already saved the pen (the lift does nothing more).
    pub held: bool,
    pub dragging: bool,
}

impl SlotPress {
    pub(crate) fn new(slot: usize, start: f64, origin: Pos2) -> Self {
        SlotPress { slot, start, origin, held: false, dragging: false }
    }

    /// The pointer is at `pos` at time `now` (`down`: still pressed). Returns what happened this frame.
    pub(crate) fn step(&mut self, now: f64, pos: Pos2, down: bool) -> Press {
        if !self.dragging && !self.held && (pos - self.origin).length() > DRAG_PX {
            self.dragging = true;
        }
        if down {
            if self.dragging {
                return Press::Drag;
            }
            if !self.held && now - self.start >= HOLD_SECS {
                self.held = true;
                return Press::Hold;
            }
            return Press::Pending;
        }
        if self.dragging {
            Press::Drag
        } else if self.held {
            Press::Pending
        } else {
            Press::Tap
        }
    }
}

/// The radial quick palette: where the five slots sit around `center` (the first at the top, then clockwise).
pub(crate) fn radial_spots(center: Pos2, r: f32) -> [Pos2; SLOTS] {
    std::array::from_fn(|i| {
        let a = (-90.0 + 72.0 * i as f32).to_radians();
        center + Vec2::new(a.cos(), a.sin()) * r
    })
}

/// Outer radius of the radial palette, the ring the slots sit on, and the size of one slot button.
pub(crate) const RADIAL_R: f32 = 108.0;
pub(crate) const RADIAL_RING: f32 = 70.0;
pub(crate) const RADIAL_BTN: f32 = 48.0;
/// The close button in the middle.
pub(crate) const RADIAL_HUB: f32 = 24.0;

/// What a tap at `p` hits on the radial palette around `center`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum RadialHit {
    Slot(usize),
    Hub,
    /// Inside the palette, between the buttons: nothing.
    Ring,
    Outside,
}

pub(crate) fn radial_hit(center: Pos2, p: Pos2) -> RadialHit {
    let d = (p - center).length();
    if d <= RADIAL_HUB {
        return RadialHit::Hub;
    }
    if let Some(i) = radial_spots(center, RADIAL_RING).iter().position(|s| (p - *s).length() <= RADIAL_BTN / 2.0) {
        return RadialHit::Slot(i);
    }
    if d <= RADIAL_R {
        RadialHit::Ring
    } else {
        RadialHit::Outside
    }
}

/// Keep the whole palette on screen: its centre at least its radius (and a margin) from every edge.
pub(crate) fn clamp_center(c: Pos2, screen: Rect) -> Pos2 {
    let m = RADIAL_R + 8.0;
    if screen.width() < 2.0 * m || screen.height() < 2.0 * m {
        return screen.center();
    }
    Pos2::new(c.x.clamp(screen.left() + m, screen.right() - m), c.y.clamp(screen.top() + m, screen.bottom() - m))
}

/// A barrel-button tap of the S Pen (press with the side button held and lift again, quickly and still) opens
/// the radial palette where it touched; a barrel press that moves stays the temporary eraser.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct BarrelTap {
    down: Option<(f64, Pos2)>,
}

/// A barrel tap is shorter than this …
pub(crate) const BARREL_TAP_SECS: f64 = 0.35;
/// … and moves less than this (the eraser only starts rubbing past egui's 6 px drag threshold, so a tap erases nothing).
pub(crate) const BARREL_TAP_PX: f32 = 6.0;

impl BarrelTap {
    pub(crate) fn press(&mut self, now: f64, pos: Pos2) {
        self.down = Some((now, pos));
    }
    /// The pen moved: too far, and it is no tap.
    pub(crate) fn moved(&mut self, pos: Pos2) {
        if self.down.is_some_and(|(_, o)| (pos - o).length() > BARREL_TAP_PX) {
            self.down = None;
        }
    }
    /// The pen lifted: where to open the palette, if this was a tap.
    pub(crate) fn lift(&mut self, now: f64, pos: Pos2) -> Option<Pos2> {
        let (t, o) = self.down.take()?;
        (now - t <= BARREL_TAP_SECS && (pos - o).length() <= BARREL_TAP_PX).then_some(o)
    }
    pub(crate) fn cancel(&mut self) {
        self.down = None;
    }
    /// A barrel press is under way and may still be a tap.
    #[cfg(test)]
    pub(crate) fn pending(&self) -> bool {
        self.down.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PenKind;
    use eframe::egui::pos2;

    #[test]
    fn five_slots_start_filled_with_distinct_pens() {
        let s = default_slots();
        assert!(s.iter().all(|p| p.is_some()));
        for i in 0..SLOTS {
            for j in 0..i {
                assert!(!same(s[i].as_ref().unwrap(), s[j].as_ref().unwrap()), "slots {i} and {j} hold the same pen");
            }
        }
        assert_eq!(active(&s, &default_pens()[0]), Some(0), "the first pen of a new install is in slot 1");
        assert_eq!(active(&s, &default_pens()[4]), None, "the calligraphy pen is in none");
    }

    #[test]
    fn a_slot_moves_and_the_others_close_up() {
        let mk = |w: f32| Some(Pen { kind: PenKind::Ballpoint, color: [0, 0, 0, 255], width: w });
        let mut s: Slots = [mk(1.0), mk(2.0), mk(3.0), None, mk(5.0)];
        move_slot(&mut s, 0, 3);
        let widths: Vec<f32> = s.iter().map(|p| p.map_or(0.0, |p| p.width)).collect();
        assert_eq!(widths, [2.0, 3.0, 0.0, 1.0, 5.0]);
        move_slot(&mut s, 4, 0);
        let widths: Vec<f32> = s.iter().map(|p| p.map_or(0.0, |p| p.width)).collect();
        assert_eq!(widths, [5.0, 2.0, 3.0, 0.0, 1.0]);
        let before = s;
        move_slot(&mut s, 2, 2);
        move_slot(&mut s, 9, 0);
        assert_eq!(s, before, "nothing to move");
    }

    #[test]
    fn a_drag_lands_on_the_slot_under_the_pointer() {
        assert_eq!(drop_index(100.0, 48.0, 90.0), 0);
        assert_eq!(drop_index(100.0, 48.0, 100.0 + 48.0 * 2.5), 2);
        assert_eq!(drop_index(100.0, 48.0, 2000.0), SLOTS - 1);
    }

    #[test]
    fn a_press_is_a_tap_a_hold_or_a_drag() {
        let o = pos2(10.0, 10.0);
        let mut p = SlotPress::new(1, 0.0, o);
        assert_eq!(p.step(0.1, o, true), Press::Pending);
        assert_eq!(p.step(0.2, o, false), Press::Tap, "short and still");

        let mut p = SlotPress::new(1, 0.0, o);
        assert_eq!(p.step(0.3, o, true), Press::Pending);
        assert_eq!(p.step(HOLD_SECS + 0.01, o, true), Press::Hold, "held: saves once, while still down");
        assert_eq!(p.step(0.9, o, true), Press::Pending);
        assert_eq!(p.step(1.0, o, false), Press::Pending, "the lift after a hold does nothing more");

        let mut p = SlotPress::new(1, 0.0, o);
        assert_eq!(p.step(0.1, pos2(30.0, 10.0), true), Press::Drag);
        assert_eq!(p.step(HOLD_SECS + 1.0, pos2(60.0, 10.0), true), Press::Drag, "a drag never turns into a hold");
        assert_eq!(p.step(2.0, pos2(60.0, 10.0), false), Press::Drag);
    }

    #[test]
    fn the_radial_palette_puts_five_slots_round_a_hub() {
        let c = pos2(300.0, 300.0);
        let spots = radial_spots(c, RADIAL_RING);
        assert!((spots[0] - pos2(300.0, 300.0 - RADIAL_RING)).length() < 0.01, "the first slot is at the top");
        assert!(spots[1].x > c.x && spots[4].x < c.x, "then clockwise");
        for (i, s) in spots.iter().enumerate() {
            assert_eq!(radial_hit(c, *s), RadialHit::Slot(i));
            // every slot is a full finger target apart from the next
            let next = spots[(i + 1) % SLOTS];
            assert!((next - *s).length() >= RADIAL_BTN, "slots {i} and the next overlap");
        }
        assert_eq!(radial_hit(c, c), RadialHit::Hub);
        assert_eq!(radial_hit(c, pos2(300.0, 300.0 + RADIAL_R + 5.0)), RadialHit::Outside);
        assert_eq!(radial_hit(c, pos2(300.0 + 40.0, 300.0 + 2.0)), RadialHit::Ring);
    }

    #[test]
    fn the_palette_stays_on_screen() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
        let c = clamp_center(pos2(5.0, 790.0), screen);
        assert_eq!(c, pos2(RADIAL_R + 8.0, 800.0 - RADIAL_R - 8.0));
        assert_eq!(clamp_center(pos2(600.0, 400.0), screen), pos2(600.0, 400.0));
    }

    #[test]
    fn a_quick_still_barrel_press_is_a_tap_and_a_stroke_is_not() {
        let mut b = BarrelTap::default();
        b.press(1.0, pos2(50.0, 50.0));
        assert!(b.pending());
        assert_eq!(b.lift(1.2, pos2(52.0, 51.0)), Some(pos2(50.0, 50.0)));
        assert!(!b.pending());

        b.press(2.0, pos2(50.0, 50.0));
        b.moved(pos2(80.0, 50.0));
        assert_eq!(b.lift(2.1, pos2(80.0, 50.0)), None, "the eraser rubbed");

        b.press(3.0, pos2(50.0, 50.0));
        assert_eq!(b.lift(3.0 + BARREL_TAP_SECS + 0.1, pos2(50.0, 50.0)), None, "held too long");
    }
}
