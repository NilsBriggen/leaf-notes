//! What the tile cache does when the device runs short of memory.
//!
//! Android tells an app to give memory back (`onTrimMemory`), desktops run out of RAM beside a
//! browser. A cache that is merely byte-capped answers by dropping its least recently used tiles,
//! which are not always the least useful ones: the page you scrolled past a second ago is "recent"
//! but far away, while the tile just outside the screen is "old" but about to be needed.
//!
//! [`SharedTiles::apply_pressure`] instead scores every tile by **distance × age** (how far it is
//! from the view, in tiles, times how long ago it was used) and evicts the highest scores first.
//! Two things are never evicted, however bad the pressure, so that scrolling never stalls:
//! - the **protected set**: tiles that are in the view or within [`PressurePolicy::ring`] tiles of
//!   it. Dropping those would only make the next frame render them again;
//! - the **floor**: the budget never goes below [`PressurePolicy::floor_bytes`].
//!
//! Tiles that belong to no page of the current layout (another document's, or ink from a revision
//! that has since been replaced) are infinitely far away and go first.
use crate::scroll::Layout;
use crate::tiles::{SharedTiles, TileKey, TILE};

/// How tight memory is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Pressure {
    #[default]
    Normal,
    /// Give back about half.
    Moderate,
    /// Keep only what scrolling needs right now.
    Critical,
}

impl Pressure {
    /// From Android's `ComponentCallbacks2.onTrimMemory` level: the *running* levels 5 (moderate), 10
    /// (low) and 15 (critical), and 20 and up (the UI is hidden, or the process is in the
    /// background and on the kill list), where nobody is scrolling.
    pub fn from_android_trim_level(level: i32) -> Pressure {
        match level {
            i32::MIN..=4 => Pressure::Normal,
            5..=10 => Pressure::Moderate,
            _ => Pressure::Critical,
        }
    }

    /// From how much memory is free: under a fifth is moderate, under a tenth critical.
    pub fn from_free_ratio(free_bytes: u64, total_bytes: u64) -> Pressure {
        if total_bytes == 0 {
            return Pressure::Normal;
        }
        let r = free_bytes as f64 / total_bytes as f64;
        if r < 0.10 {
            Pressure::Critical
        } else if r < 0.20 {
            Pressure::Moderate
        } else {
            Pressure::Normal
        }
    }
}

/// The knobs of the policy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressurePolicy {
    /// The budget never drops below this (or the app's budget, if that is smaller).
    pub floor_bytes: usize,
    /// Tiles this close to the view (in tiles; 0 = overlapping it) are protected.
    pub ring: f64,
    /// Share of the budget kept under [`Pressure::Moderate`].
    pub moderate_share: f32,
    /// Share of the budget kept under [`Pressure::Critical`].
    pub critical_share: f32,
}

impl Default for PressurePolicy {
    fn default() -> Self {
        Self { floor_bytes: 8 << 20, ring: 1.0, moderate_share: 0.5, critical_share: 0.2 }
    }
}

/// Where the reader is looking: the layout and the visible rectangle in it (page units).
#[derive(Clone, Copy)]
pub struct Focus<'a> {
    pub layout: &'a Layout,
    /// `[x0, y0, x1, y1]` in document coordinates.
    pub view: [f32; 4],
}

/// Distance of a tile from the view in tiles (0: it overlaps the view). Far away (a million) if
/// it belongs to no page of the layout.
pub const FAR: f64 = 1.0e6;

pub fn tile_distance(focus: &Focus, key: &TileKey) -> f64 {
    let Some(c) = focus.layout.tile_center(key) else { return FAR };
    let side = (TILE as f32 / key.zoom().max(0.001)) as f64;
    let half = side / 2.0;
    // how far the tile (its middle ± half a tile) is from the interval [lo, hi]; 0 where they overlap
    let out = |lo: f32, hi: f32, v: f32| (lo as f64 - (v as f64 + half)).max(v as f64 - half - hi as f64).max(0.0);
    let (dx, dy) = (out(focus.view[0], focus.view[2], c[0]), out(focus.view[1], focus.view[3], c[1]));
    dx.hypot(dy) / side
}

/// What [`SharedTiles::apply_pressure`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trim {
    pub level: Pressure,
    pub evicted: usize,
    /// The capacity the cache has now.
    pub budget: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
    /// Bytes that could not be given back because scrolling needs them.
    pub protected_bytes: usize,
}

impl SharedTiles {
    /// Shrink (or, at [`Pressure::Normal`], restore) the cache for `level`, evicting by distance ×
    /// age and never touching the protected set. Call it when the system reports pressure and
    /// again whenever the view moves while pressure lasts.
    pub fn apply_pressure(&self, level: Pressure, focus: &Focus, policy: &PressurePolicy) -> Trim {
        let base = self.base_capacity();
        let share = match level {
            Pressure::Normal => 1.0,
            Pressure::Moderate => policy.moderate_share,
            Pressure::Critical => policy.critical_share,
        };
        let wanted = ((base as f64 * share.clamp(0.0, 1.0) as f64) as usize).max(policy.floor_bytes.min(base));
        self.with_cache(|c| {
            let before = c.bytes();
            let protected = c.bytes_where(|k, _| tile_distance(focus, k) <= policy.ring);
            // never below what scrolling needs, so the capacity change itself can't evict it
            let budget = wanted.max(protected).min(base.max(protected));
            let evicted = c.trim_scored(budget, |k, _, age| {
                let d = tile_distance(focus, k);
                (d > policy.ring).then_some((1.0 + d) * (1.0 + age as f64))
            });
            c.set_capacity(budget);
            Trim { level, evicted, budget: c.capacity(), bytes_before: before, bytes_after: c.bytes(), protected_bytes: protected }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scroll::PageSlot;
    use crate::tiles::{Layer, Tile};
    use std::sync::Arc;

    const KB: usize = 1024;

    fn tile(bytes: usize) -> Tile {
        Tile { width: 16, height: 16, rgba: Arc::from(vec![0u8; bytes]) }
    }

    fn deck() -> Layout {
        // 30 pages of 768 x 1024 units: 3 x 4 tiles each at zoom 1
        Layout::new((0..30).map(|i| PageSlot { id: i, width: 768.0, height: 1024.0, pdf: Some((1, i as u32)) }).collect(), 0.0)
    }

    fn key(page: u32, tx: i32, ty: i32) -> TileKey {
        TileKey { layer: Layer::Pdf { doc: 1 }, page, zoom_milli: 1000, tx, ty }
    }

    /// Every tile of the first `pages` pages, 10 KiB each, inserted page by page.
    fn filled(pages: u32, base: usize) -> SharedTiles {
        let t = SharedTiles::new(base);
        for p in 0..pages {
            for ty in 0..4 {
                for tx in 0..3 {
                    assert!(t.insert(key(p, tx, ty), tile(10 * KB)));
                }
            }
        }
        t
    }

    #[test]
    fn android_levels_map_to_pressure() {
        assert_eq!(Pressure::from_android_trim_level(0), Pressure::Normal);
        assert_eq!(Pressure::from_android_trim_level(5), Pressure::Moderate);
        assert_eq!(Pressure::from_android_trim_level(10), Pressure::Moderate);
        assert_eq!(Pressure::from_android_trim_level(15), Pressure::Critical);
        assert_eq!(Pressure::from_android_trim_level(80), Pressure::Critical);
        assert_eq!(Pressure::from_android_trim_level(-3), Pressure::Normal);
        assert_eq!(Pressure::from_free_ratio(50, 100), Pressure::Normal);
        assert_eq!(Pressure::from_free_ratio(15, 100), Pressure::Moderate);
        assert_eq!(Pressure::from_free_ratio(5, 100), Pressure::Critical);
        assert_eq!(Pressure::from_free_ratio(0, 0), Pressure::Normal);
        assert!(Pressure::Critical > Pressure::Moderate);
    }

    #[test]
    fn distance_is_zero_inside_the_view_and_counts_tiles_outside() {
        let l = deck();
        let f = Focus { layout: &l, view: [0.0, 1024.0 * 5.0, 768.0, 1024.0 * 6.0] }; // all of page 5
        assert_eq!(tile_distance(&f, &key(5, 1, 2)), 0.0);
        assert_eq!(tile_distance(&f, &key(5, 0, 0)), 0.0);
        // page 7's first row is one page + 0 rows below the view's end: a tile row (256) per step
        let d = tile_distance(&f, &key(7, 0, 0));
        assert!((d - (1024.0 / 256.0)).abs() < 1e-6, "{d}");
        assert!(tile_distance(&f, &key(7, 0, 0)) > tile_distance(&f, &key(6, 0, 0)));
        // a tile of a document that isn't in the layout is as far as it gets
        assert_eq!(tile_distance(&f, &TileKey { layer: Layer::Pdf { doc: 99 }, ..key(5, 0, 0) }), FAR);
    }

    #[test]
    fn moderate_pressure_gives_back_the_far_tiles_first() {
        let l = deck();
        let t = filled(30, 4 << 20); // 360 tiles * 10 KiB = 3.5 MiB under a 4 MiB budget
        let policy = PressurePolicy { floor_bytes: 100 * KB, ..Default::default() };
        let f = Focus { layout: &l, view: [0.0, 1024.0 * 10.0, 768.0, 1024.0 * 11.0] }; // page 10
        let r = t.apply_pressure(Pressure::Moderate, &f, &policy);
        assert_eq!(r.budget, 2 << 20);
        assert!(r.bytes_after <= 2 << 20 && r.evicted > 0, "{r:?}");
        // page 10 and its neighbours (inside the ring) all survive
        for ty in 0..4 {
            for tx in 0..3 {
                assert!(t.contains(&key(10, tx, ty)), "visible tile ({tx},{ty}) was evicted");
            }
        }
        // what went is far from page 10: the last page lost tiles before the next page did
        let kept = |p: u32| (0..4).flat_map(|ty| (0..3).map(move |tx| (tx, ty))).filter(|&(tx, ty)| t.contains(&key(p, tx, ty))).count();
        assert!(kept(11) >= kept(29), "near pages keep at least as much as far ones: {} vs {}", kept(11), kept(29));
        assert!(kept(29) < 12 || kept(0) < 12, "the far ends gave memory back");
    }

    #[test]
    fn critical_pressure_keeps_the_screen_and_the_floor() {
        let l = deck();
        let t = filled(30, 4 << 20);
        let policy = PressurePolicy { floor_bytes: 600 * KB, ..Default::default() };
        // the view covers page 10 whole and the first two rows of page 11
        let f = Focus { layout: &l, view: [0.0, 1024.0 * 10.0, 768.0, 1024.0 * 11.0 + 512.0] };
        let r = t.apply_pressure(Pressure::Critical, &f, &policy);
        assert!(r.bytes_after >= r.protected_bytes);
        assert!(r.budget >= 600 * KB, "the floor holds: {r:?}");
        for ty in 0..4 {
            for tx in 0..3 {
                assert!(t.get(&key(10, tx, ty)).is_some(), "page 10 tile ({tx},{ty}) must survive");
            }
        }
        for ty in 0..2 {
            assert!(t.contains(&key(11, 0, ty)));
        }
        assert!(!t.contains(&key(25, 0, 0)), "the far tiles went");
        assert_eq!(t.base_capacity(), 4 << 20, "the app's budget is remembered");
    }

    #[test]
    fn when_the_screen_alone_is_bigger_than_the_budget_the_screen_wins() {
        let l = deck();
        let t = filled(30, 4 << 20);
        let policy = PressurePolicy { floor_bytes: 0, critical_share: 0.0, ..Default::default() };
        let f = Focus { layout: &l, view: [0.0, 0.0, 768.0, 4096.0] }; // pages 0..4: 4 pages = 480 KiB protected + ring
        let r = t.apply_pressure(Pressure::Critical, &f, &policy);
        assert!(r.protected_bytes >= 4 * 12 * 10 * KB);
        assert_eq!(r.budget, r.protected_bytes, "the budget is exactly what scrolling needs");
        for p in 0..4 {
            for ty in 0..4 {
                for tx in 0..3 {
                    assert!(t.contains(&key(p, tx, ty)));
                }
            }
        }
        // and the cache still accepts the tile the next frame renders (it may evict something old)
        assert!(t.insert(key(4, 0, 0), tile(10 * KB)));
    }

    #[test]
    fn pressure_passing_restores_the_budget() {
        let l = deck();
        let t = filled(10, 2 << 20);
        let f = Focus { layout: &l, view: [0.0, 0.0, 768.0, 1024.0] };
        let policy = PressurePolicy { floor_bytes: 0, ..Default::default() };
        let r = t.apply_pressure(Pressure::Critical, &f, &policy);
        assert!(r.budget < 2 << 20);
        assert_eq!(t.capacity(), r.budget);
        let r = t.apply_pressure(Pressure::Normal, &f, &policy);
        assert_eq!((r.budget, r.evicted), (2 << 20, 0));
        assert_eq!(t.capacity(), 2 << 20);
        // an explicit new budget from the app is the new base
        t.set_capacity(1 << 20);
        assert_eq!(t.base_capacity(), 1 << 20);
    }

    #[test]
    fn distance_times_age_decides_between_two_far_tiles() {
        let l = deck();
        let t = SharedTiles::new(1 << 20);
        let (older, newer, near) = (key(20, 0, 0), key(20, 1, 0), key(0, 0, 0));
        // two tiles at the same distance from the view; `newer` is used again after `older`
        for k in [older, newer, near] {
            assert!(t.insert(k, tile(10 * KB)));
        }
        assert!(t.get(&newer).is_some());
        let f = Focus { layout: &l, view: [0.0, 0.0, 768.0, 1024.0] };
        // room for the tile on screen and exactly one far one
        let policy = PressurePolicy { floor_bytes: 20 * KB, critical_share: 0.0, ..Default::default() };
        let r = t.apply_pressure(Pressure::Critical, &f, &policy);
        assert_eq!((r.evicted, r.budget, r.protected_bytes), (1, 20 * KB, 10 * KB));
        assert!(t.contains(&near));
        assert!(t.contains(&newer), "the tile used more recently stays");
        assert!(!t.contains(&older), "the older of two equally distant tiles goes first");
    }

    #[test]
    fn an_empty_or_unknown_cache_is_fine() {
        let l = Layout::new(vec![], 0.0);
        let t = SharedTiles::new(1 << 20);
        let f = Focus { layout: &l, view: [0.0; 4] };
        let r = t.apply_pressure(Pressure::Critical, &f, &PressurePolicy::default());
        assert_eq!((r.evicted, r.bytes_after), (0, 0));
    }
}
