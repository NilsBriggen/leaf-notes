//! Android window insets and the soft keyboard, as the system reports them.
//!
//! `LeafActivity` (android/java) draws edge to edge and listens for window insets. Every time they change it
//! pushes the new numbers here (`push`, called from JNI on the UI thread) and wakes the app, so the very next
//! frame lays out with them. Nothing is polled and nothing is guessed from the size of an inset: whether a
//! keyboard is up is what the system says (`WindowInsets.isVisible(ime())`, or on Android 8 to 10 the part of
//! the bottom inset that the stable insets don't have), and a floating keyboard, which takes no room, takes no
//! room here either. The data is plain numbers so it is tested on every platform.
use std::sync::Mutex;

/// What the system reports, in pixels.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Insets {
    /// Status bar, navigation bar and display cutout (not the keyboard).
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
    /// How far the keyboard reaches up from the bottom edge (0 for a floating or hidden keyboard).
    pub ime: i32,
    /// The system says a keyboard is showing (it may be floating, which makes `ime` 0).
    pub ime_visible: bool,
}

/// What the layout works with: points.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Layout {
    /// Room the app must stay out of: top, bottom (the taller of the navigation bar and the keyboard), left, right.
    pub bars: [f32; 4],
    /// Height of the keyboard that covers the bottom of the window (0: none, or one that floats).
    pub kb: f32,
}

impl Insets {
    pub fn layout(self, pixels_per_point: f32) -> Layout {
        let ppp = pixels_per_point.max(0.1);
        let p = |v: i32| v.max(0) as f32 / ppp;
        Layout {
            bars: [
                p(self.top),
                p(self.bottom.max(self.ime)),
                p(self.left),
                p(self.right),
            ],
            kb: p(self.ime),
        }
    }
}

/// The latest insets (None until the system has said anything).
static CURRENT: Mutex<Option<Insets>> = Mutex::new(None);

/// Store what the system reported. Returns true when it differs from what was known.
pub fn push(i: Insets) -> bool {
    let Ok(mut c) = CURRENT.lock() else {
        return false;
    };
    let changed = *c != Some(i);
    *c = Some(i);
    changed
}

pub fn current() -> Option<Insets> {
    CURRENT.lock().ok().and_then(|c| *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_stays_clear_of_the_taller_of_navigation_bar_and_keyboard() {
        let nav = Insets {
            top: 96,
            bottom: 63,
            ..Default::default()
        };
        let l = nav.layout(3.0);
        assert_eq!(l.bars, [32.0, 21.0, 0.0, 0.0]);
        assert_eq!(l.kb, 0.0);
        let open = Insets {
            ime: 900,
            ime_visible: true,
            ..nav
        };
        let l = open.layout(3.0);
        assert_eq!(
            l.bars[1], 300.0,
            "the keyboard is taller than the navigation bar, it sets the bottom"
        );
        assert_eq!(l.kb, 300.0);
        assert_eq!(l.bars[0], 32.0, "the top is untouched by the keyboard");
    }

    #[test]
    fn a_short_keyboard_counts_as_a_keyboard() {
        // the old code only believed a bottom inset above 150 dp; a one-row or split keyboard is lower than that
        let l = Insets {
            ime: 240,
            ime_visible: true,
            ..Default::default()
        }
        .layout(3.0);
        assert_eq!(l.kb, 80.0);
    }

    #[test]
    fn a_floating_keyboard_takes_no_room() {
        let l = Insets {
            bottom: 63,
            ime: 0,
            ime_visible: true,
            ..Default::default()
        }
        .layout(3.0);
        assert_eq!(l.kb, 0.0);
        assert_eq!(l.bars[1], 21.0);
    }

    #[test]
    fn the_sides_and_a_cutout_come_through() {
        let l = Insets {
            left: 132,
            right: 63,
            top: 24,
            ..Default::default()
        }
        .layout(2.0);
        assert_eq!(l.bars, [12.0, 0.0, 66.0, 31.5]);
    }

    #[test]
    fn a_nonsense_density_or_negative_inset_never_gives_nan_or_a_negative_panel() {
        let l = Insets {
            top: -5,
            ime: -9,
            ..Default::default()
        }
        .layout(0.0);
        assert!(l.bars.iter().all(|b| b.is_finite() && *b >= 0.0) && l.kb == 0.0);
    }

    #[test]
    fn push_reports_whether_anything_changed() {
        // one test owns the shared static, so it can't race another
        let a = Insets {
            top: 1,
            bottom: 2,
            left: 3,
            right: 4,
            ime: 5,
            ime_visible: true,
        };
        push(Insets::default());
        assert!(push(a));
        assert!(!push(a), "the same numbers again change nothing");
        assert_eq!(current(), Some(a));
        assert!(push(Insets {
            ime: 0,
            ime_visible: false,
            ..a
        }));
    }
}
