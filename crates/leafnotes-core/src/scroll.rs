//! The continuous multi-page scroll engine: every page of a note or PDF stacked into one tall
//! scrollable canvas, of which only what is on screen (and just ahead of it) ever exists as pixels.
//!
//! Three problems are solved here, none of which needs a window:
//! - **Where is everything?** [`Layout`] stacks pages (with a gap between them) and answers "which
//!   page is at this document height" in `O(log n)`, so a 2000-page deck costs a binary search
//!   per frame, not a walk over the pages.
//! - **Stable coordinates across seams.** A pen stroke is stored in the coordinates of one page.
//!   A stroke that runs over the seam to the next page is cut there ([`split_stroke_at_seams`]):
//!   each piece is in its own page's coordinates and they share the exact point where the seam
//!   was crossed, so nothing jumps and nothing is lost. The seam is the middle of the gap, so ink
//!   drawn in the gap lands on the nearer page. When a page's height is learned late (a PDF page
//!   that has only now been measured) [`Layout::anchor_at`] / [`Layout::doc_y`] keep the line
//!   the reader is looking at where it is.
//! - **What to render next.** [`ScrollTracker`] measures how fast the person scrolls;
//!   [`plan_tiles`] turns the view and that speed into an ordered list of tiles: the visible ones
//!   first (middle outwards), then a window that reaches further ahead the faster you scroll, then
//!   a thin margin behind. [`stale`] says which earlier requests no longer matter.
use crate::model::Stroke;
use crate::tiles::{tiles_in_view, Layer, TileKey, TILE};

/// One page of the stack. Sizes are in page units (1 unit = 1 pixel at zoom 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSlot {
    /// What the page is called elsewhere (a note page id, or a PDF page number for decks).
    pub id: u64,
    pub width: f32,
    pub height: f32,
    /// The PDF this page shows (`tiles::doc_id`) and its 0-based page number there, if it is one.
    pub pdf: Option<(u64, u32)>,
}

impl PageSlot {
    pub fn note(id: u64, width: f32, height: f32) -> Self {
        Self { id, width, height, pdf: None }
    }
}

/// A position kept across a re-layout: "this far down this page".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub local_y: f32,
}

/// The pages stacked top to bottom.
#[derive(Clone, Debug)]
pub struct Layout {
    slots: Vec<PageSlot>,
    /// `tops[i]`: document height of the top of page `i`.
    tops: Vec<f32>,
    gap: f32,
}

impl Layout {
    /// Stack `slots` with `gap` between them. Sizes that aren't positive numbers count as 1.
    pub fn new(slots: Vec<PageSlot>, gap: f32) -> Self {
        let mut l = Layout { slots, tops: vec![], gap: if gap.is_finite() { gap.max(0.0) } else { 0.0 } };
        for s in &mut l.slots {
            s.width = sane(s.width);
            s.height = sane(s.height);
        }
        l.retop(0);
        l
    }

    fn retop(&mut self, from: usize) {
        self.tops.truncate(from);
        let mut y = match from.checked_sub(1) {
            Some(p) => self.tops[p] + self.slots[p].height + self.gap,
            None => 0.0,
        };
        for s in &self.slots[from..] {
            self.tops.push(y);
            y += s.height + self.gap;
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn slot(&self, i: usize) -> Option<&PageSlot> {
        self.slots.get(i)
    }

    pub fn gap(&self) -> f32 {
        self.gap
    }

    /// Document height of the top of page `i` (the end of the stack if there is no such page).
    pub fn top(&self, i: usize) -> f32 {
        self.tops.get(i).copied().unwrap_or_else(|| self.total_height())
    }

    pub fn bottom(&self, i: usize) -> f32 {
        self.top(i) + self.slots.get(i).map_or(0.0, |s| s.height)
    }

    /// Height of the whole stack (no gap after the last page).
    pub fn total_height(&self) -> f32 {
        match (self.tops.last(), self.slots.last()) {
            (Some(t), Some(s)) => t + s.height,
            _ => 0.0,
        }
    }

    /// The widest page.
    pub fn max_width(&self) -> f32 {
        self.slots.iter().map(|s| s.width).fold(0.0, f32::max)
    }

    /// The page that owns document height `y`: the one whose region contains it, where a region
    /// is the page plus half of the gap on either side. Before the first page: the first; after the
    /// last: the last. `None` only for an empty stack.
    pub fn page_at(&self, y: f32) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        let half = self.gap / 2.0;
        // the first page whose region starts after y is one past the owner
        let after = self.tops.partition_point(|t| t - half <= y);
        Some(after.saturating_sub(1))
    }

    /// Page-local coordinates of a document point (the point may lie outside the page by up to half
    /// the gap, or arbitrarily far above the first / below the last page).
    pub fn to_local(&self, doc: [f32; 2]) -> Option<(usize, [f32; 2])> {
        let i = self.page_at(doc[1])?;
        Some((i, [doc[0], doc[1] - self.top(i)]))
    }

    /// Document coordinates of a page-local point.
    pub fn to_doc(&self, page: usize, local: [f32; 2]) -> [f32; 2] {
        [local[0], local[1] + self.top(page)]
    }

    /// The pages that touch the document rows `[y0, y1]`: an index range (empty if none), so only
    /// these need pixels.
    pub fn visible(&self, y0: f32, y1: f32) -> std::ops::Range<usize> {
        if self.slots.is_empty() || y1 < y0 {
            return 0..0;
        }
        // first page whose bottom reaches y0 (bottoms rise with the index: binary search)
        let (mut lo, mut hi) = (0, self.slots.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.bottom(mid) < y0 {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        // one past the last page whose top is at or above y1
        let end = self.tops.partition_point(|t| *t <= y1);
        lo.min(end)..end
    }

    /// The line the reader looks at, as a page and an offset in it.
    pub fn anchor_at(&self, doc_y: f32) -> Option<Anchor> {
        let page = self.page_at(doc_y)?;
        Some(Anchor { page, local_y: doc_y - self.top(page) })
    }

    /// Where an anchor is now (after pages above it changed height, say).
    pub fn doc_y(&self, a: Anchor) -> f32 {
        self.top(a.page.min(self.slots.len().saturating_sub(1))) + a.local_y
    }

    /// Learn the real height of page `i`; everything below moves. Returns `false` if there is no
    /// such page. Pair with [`anchor_at`](Self::anchor_at) so the view doesn't jump.
    pub fn set_height(&mut self, i: usize, height: f32) -> bool {
        let Some(s) = self.slots.get_mut(i) else { return false };
        s.height = sane(height);
        self.retop(i);
        true
    }

    /// Where the tile `key` of the page it belongs to is, in document coordinates (its middle, in
    /// page units), or `None` if no page of this layout shows that layer.
    pub fn tile_center(&self, key: &TileKey) -> Option<[f32; 2]> {
        let i = self.slots.iter().position(|s| match key.layer {
            Layer::Pdf { doc } => s.pdf == Some((doc, key.page)),
            Layer::Ink { page, .. } => s.id == page,
        })?;
        let (z, t) = (key.zoom().max(0.001), TILE as f32);
        Some(self.to_doc(i, [(key.tx as f32 + 0.5) * t / z, (key.ty as f32 + 0.5) * t / z]))
    }
}

fn sane(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        1.0
    }
}

/// A piece of a stroke that fell on one page, in that page's coordinates.
#[derive(Clone, Debug)]
pub struct Placed {
    pub page: usize,
    pub stroke: Stroke,
}

/// Cut a stroke drawn in document coordinates at the seams between pages, so each piece is in
/// its own page's coordinates. Neighbouring pieces share the point where the seam was crossed (its
/// pressure interpolated), so the line is unbroken wherever the pages are put side by side. The
/// first piece keeps the stroke's id, later ones get new ids; colour, pen, width and the audio
/// moment are the stroke's. Returns nothing for an empty stroke or an empty layout.
pub fn split_stroke_at_seams(layout: &Layout, doc_stroke: &Stroke) -> Vec<Placed> {
    let mut out: Vec<Placed> = vec![];
    let half = layout.gap() / 2.0;
    let mut last: Option<[f32; 3]> = None;
    let mut cur: Option<(usize, Vec<[f32; 3]>)> = None;
    let flush = |cur: &mut Option<(usize, Vec<[f32; 3]>)>, out: &mut Vec<Placed>| {
        if let Some((page, points)) = cur.take() {
            let id = if out.is_empty() { doc_stroke.id } else { crate::model::new_id() };
            out.push(Placed { page, stroke: Stroke { id, points, ..doc_stroke.clone() } });
        }
    };
    for &p in &doc_stroke.points {
        let Some(page) = layout.page_at(p[1]) else { return vec![] };
        if let (Some(q), Some(cp)) = (last, cur.as_ref().map(|c| c.0)) {
            if cp != page {
                // the line from q to p crosses the middle of every gap between the two pages
                let (from, to) = (cp, page);
                let mut prev = q;
                let order: Vec<usize> = if to > from { (from..to).collect() } else { (to..from).rev().collect() };
                let mut at_page = from;
                for gap_below in order {
                    // seam between gap_below and gap_below + 1 sits at the bottom of the lower page + half the gap
                    let seam = layout.bottom(gap_below) + half;
                    let denom = p[1] - prev[1];
                    let t = if denom.abs() < f32::EPSILON { 0.0 } else { ((seam - prev[1]) / denom).clamp(0.0, 1.0) };
                    let cross = [prev[0] + (p[0] - prev[0]) * t, seam, prev[2] + (p[2] - prev[2]) * t];
                    let next_page = if to > from { gap_below + 1 } else { gap_below };
                    if let Some((_, pts)) = cur.as_mut() {
                        pts.push(local(layout, at_page, cross));
                    }
                    flush(&mut cur, &mut out);
                    cur = Some((next_page, vec![local(layout, next_page, cross)]));
                    at_page = next_page;
                    prev = cross;
                }
            }
        }
        match cur.as_mut() {
            Some((_, pts)) => pts.push(local(layout, page, p)),
            None => cur = Some((page, vec![local(layout, page, p)])),
        }
        last = Some(p);
    }
    flush(&mut cur, &mut out);
    out
}

fn local(layout: &Layout, page: usize, p: [f32; 3]) -> [f32; 3] {
    [p[0], p[1] - layout.top(page), p[2]]
}

/// How fast the view is scrolling, smoothed so one jittery frame doesn't flip the prefetch
/// direction.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollTracker {
    last: Option<(f32, f64)>,
    velocity: f32,
}

impl ScrollTracker {
    /// Smoothing: how much of the newest speed counts.
    const BLEND: f32 = 0.5;

    /// Report the scroll position (`y`, document units) at `t` seconds (any monotonic clock).
    /// Returns the smoothed velocity in units per second (positive: moving down the document).
    pub fn update(&mut self, y: f32, t: f64) -> f32 {
        if let Some((y0, t0)) = self.last {
            let dt = (t - t0) as f32;
            if dt > 1e-4 {
                let v = (y - y0) / dt;
                self.velocity = if v.is_finite() { self.velocity + (v - self.velocity) * Self::BLEND } else { self.velocity };
            } else {
                return self.velocity; // the same instant twice: no new information
            }
        }
        self.last = Some((y, t));
        self.velocity
    }

    pub fn velocity(&self) -> f32 {
        self.velocity
    }

    /// Stop dead (a tap on the canvas, a jump to another page).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// How far to look around the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrefetchConfig {
    /// Seconds of travel to cover ahead of the view at the current speed.
    pub horizon_secs: f32,
    /// Always keep at least this much (document units) around the view, either side.
    pub margin: f32,
    /// Never look further than this ahead, however fast the flick.
    pub max_ahead: f32,
    /// At most this many tiles beyond the visible ones are requested at once.
    pub max_extra_tiles: usize,
}

impl Default for PrefetchConfig {
    fn default() -> Self {
        Self { horizon_secs: 0.6, margin: 256.0, max_ahead: 4096.0, max_extra_tiles: 48 }
    }
}

/// How urgent a tile is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// On screen now.
    Visible,
    /// Beyond the view in the direction of travel.
    Ahead,
    /// The thin margin on the other side.
    Behind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileRequest {
    pub key: TileKey,
    pub need: Need,
}

/// The document rows to have ready for a view `[y0, y1]` scrolling at `velocity` (units/s): the
/// view widened by `margin`, and in the direction of travel by what the speed covers in
/// `horizon_secs`, capped at `max_ahead`. Returned as `(top, bottom, ahead_is_down)`.
pub fn prefetch_window(view_y: [f32; 2], velocity: f32, cfg: &PrefetchConfig) -> (f32, f32, bool) {
    let v = if velocity.is_finite() { velocity } else { 0.0 };
    let reach = (v.abs() * cfg.horizon_secs).clamp(cfg.margin, cfg.max_ahead.max(cfg.margin));
    let (up, down) = if v >= 0.0 { (cfg.margin, reach) } else { (reach, cfg.margin) };
    (view_y[0] - up, view_y[1] + down, v >= 0.0)
}

/// The tiles to have at `zoom` for the document rectangle `view` (`[x0, y0, x1, y1]`, page units)
/// scrolling at `velocity`, most urgent first: the visible ones from the middle out, then those
/// ahead (nearest to the view first), then those behind. `ink_rev` gives the current revision of a
/// page's ink so ink tiles are keyed like [`TileKey`] wants; pages without PDF get only ink tiles
/// (and only if `ink` is set).
pub fn plan_tiles(layout: &Layout, view: [f32; 4], zoom: f32, velocity: f32, cfg: &PrefetchConfig, ink: Option<&dyn Fn(u64) -> u64>) -> Vec<TileRequest> {
    let zoom_m = crate::tiles::zoom_milli(zoom);
    let z = zoom_m as f32 / 1000.0;
    let (top, bottom, down) = prefetch_window([view[1], view[3]], velocity, cfg);
    let center_y = (view[1] + view[3]) / 2.0;
    let mut vis: Vec<(f32, TileKey)> = vec![];
    let mut ahead: Vec<(f32, TileKey)> = vec![];
    let mut behind: Vec<(f32, TileKey)> = vec![];
    for i in layout.visible(top, bottom) {
        let Some(slot) = layout.slot(i) else { continue };
        let pt = layout.top(i);
        let size = [(slot.width * z).ceil() as u32, (slot.height * z).ceil() as u32];
        // rows of this page that are in the wide window, in page pixels
        let wide = [view[0] * z, (top - pt).max(0.0) * z, view[2] * z, (bottom - pt).min(slot.height) * z];
        let layers = |tx: i32, ty: i32| -> Vec<TileKey> {
            let mut v = vec![];
            if let Some((doc, page)) = slot.pdf {
                v.push(TileKey { layer: Layer::Pdf { doc }, page, zoom_milli: zoom_m, tx, ty });
            }
            if let Some(rev) = ink {
                v.push(TileKey { layer: Layer::Ink { page: slot.id, rev: rev(slot.id) }, page: 0, zoom_milli: zoom_m, tx, ty });
            }
            v
        };
        for (tx, ty) in tiles_in_view(wide, Some(size)) {
            let mid_y = pt + (ty as f32 + 0.5) * TILE as f32 / z;
            let (t0, t1) = (mid_y - TILE as f32 / z / 2.0, mid_y + TILE as f32 / z / 2.0);
            let on_screen = t1 > view[1] && t0 < view[3];
            for k in layers(tx, ty) {
                let dist = (mid_y - center_y).abs();
                if on_screen {
                    // from the middle outwards, like `tiles_in_view`
                    let dx = ((tx as f32 + 0.5) * TILE as f32 / z - (view[0] + view[2]) / 2.0).abs();
                    vis.push((dist * dist + dx * dx, k));
                } else if (mid_y > center_y) == down {
                    ahead.push((dist, k));
                } else {
                    behind.push((dist, k));
                }
            }
        }
    }
    let by_dist = |a: &(f32, TileKey), b: &(f32, TileKey)| a.0.total_cmp(&b.0);
    vis.sort_by(by_dist);
    ahead.sort_by(by_dist);
    behind.sort_by(by_dist);
    let mut out: Vec<TileRequest> = vis.into_iter().map(|(_, key)| TileRequest { key, need: Need::Visible }).collect();
    let mut extra = cfg.max_extra_tiles;
    for (set, need) in [(ahead, Need::Ahead), (behind, Need::Behind)] {
        for (_, key) in set.into_iter().take(extra) {
            out.push(TileRequest { key, need });
            extra = extra.saturating_sub(1);
        }
    }
    out
}

/// Earlier requests that the new plan no longer wants: cancel them so a fast flick through a long
/// deck doesn't keep rendering pages it has already left behind.
pub fn stale(earlier: &[TileKey], plan: &[TileRequest]) -> Vec<TileKey> {
    let wanted: std::collections::HashSet<&TileKey> = plan.iter().map(|r| &r.key).collect();
    earlier.iter().filter(|k| !wanted.contains(k)).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PenKind;

    fn deck(n: usize, h: f32, gap: f32) -> Layout {
        Layout::new((0..n).map(|i| PageSlot { id: 100 + i as u64, width: 600.0, height: h, pdf: Some((9, i as u32)) }).collect(), gap)
    }

    fn line(pts: &[[f32; 3]]) -> Stroke {
        Stroke {
            id: 5,
            points: pts.to_vec(),
            color: [1, 2, 3, 255],
            width: 2.0,
            highlighter: false,
            pen: PenKind::Fountain,
            t: 7.0,
            audio: Some(crate::audio_sync::AudioStamp { rec: 1, ms: 250 }),
        }
    }

    #[test]
    fn pages_stack_with_gaps_and_are_found_by_height() {
        let l = deck(4, 800.0, 20.0);
        assert_eq!(l.len(), 4);
        assert_eq!((l.top(0), l.top(1), l.top(3)), (0.0, 820.0, 2460.0));
        assert_eq!(l.total_height(), 3260.0);
        assert_eq!(l.page_at(0.0), Some(0));
        assert_eq!(l.page_at(809.0), Some(0), "the first half of the gap belongs to the page above");
        assert_eq!(l.page_at(811.0), Some(1), "the second half to the page below");
        assert_eq!(l.page_at(-500.0), Some(0));
        assert_eq!(l.page_at(1e9), Some(3));
        assert_eq!(Layout::new(vec![], 10.0).page_at(0.0), None);
        let (i, p) = l.to_local([30.0, 1700.0]).unwrap();
        assert_eq!((i, p), (2, [30.0, 60.0]));
        assert_eq!(l.to_doc(i, p), [30.0, 1700.0]);
    }

    #[test]
    fn nonsense_sizes_cannot_break_the_layout() {
        let l = Layout::new(vec![PageSlot::note(1, f32::NAN, -5.0), PageSlot::note(2, 10.0, f32::INFINITY)], f32::NAN);
        assert_eq!(l.total_height(), 2.0);
        assert!(l.page_at(0.5).is_some());
    }

    #[test]
    fn visible_pages_are_a_range_and_a_binary_search_handles_thousands() {
        let l = deck(3, 100.0, 10.0);
        assert_eq!(l.visible(0.0, 50.0), 0..1);
        assert_eq!(l.visible(105.0, 115.0), 1..2, "page 0 ends at 100, page 1 starts at 110");
        assert_eq!(l.visible(105.0, 109.0), 1..1, "only gap on screen: no page");
        assert_eq!(l.visible(95.0, 115.0), 0..2);
        assert_eq!(l.visible(115.0, 130.0), 1..2);
        assert_eq!(l.visible(-100.0, -1.0), 0..0);
        assert_eq!(l.visible(1e6, 2e6), 3..3);
        assert_eq!(l.visible(0.0, 1e6), 0..3);
        assert_eq!(l.visible(10.0, 5.0), 0..0);
        let big = deck(5000, 1000.0, 16.0);
        let r = big.visible(2_000_000.0, 2_001_500.0);
        assert!(r.len() <= 3, "only a handful of pages out of 5000: {r:?}");
        for i in r {
            assert!(big.bottom(i) >= 2_000_000.0 && big.top(i) <= 2_001_500.0);
        }
    }

    #[test]
    fn learning_a_page_height_late_does_not_move_what_you_read() {
        let mut l = deck(5, 800.0, 20.0);
        let scroll = l.top(3) + 100.0;
        let a = l.anchor_at(scroll).unwrap();
        assert_eq!(a, Anchor { page: 3, local_y: 100.0 });
        // page 1 turns out to be 300 units taller
        assert!(l.set_height(1, 1100.0));
        let moved = l.doc_y(a);
        assert_eq!(moved, scroll + 300.0, "the reader's line moved down with the page above it");
        assert_eq!(l.anchor_at(moved), Some(a));
        // a page below the view changes nothing for it
        assert!(l.set_height(4, 50.0));
        assert_eq!(l.doc_y(a), moved);
        assert!(!l.set_height(99, 10.0));
        assert!(l.set_height(2, f32::NAN));
        assert_eq!(l.slot(2).unwrap().height, 1.0);
    }

    #[test]
    fn a_stroke_over_the_seam_is_cut_in_the_middle_of_the_gap_and_joined_there() {
        let l = deck(2, 100.0, 20.0); // page 0: 0..100, gap 100..120, page 1: 120..220; seam at 110
        let s = line(&[[10.0, 90.0, 0.5], [30.0, 130.0, 1.0]]);
        let parts = split_stroke_at_seams(&l, &s);
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].page, parts[1].page), (0, 1));
        assert_eq!(parts[0].stroke.id, 5);
        assert_ne!(parts[1].stroke.id, 5);
        // the crossing: halfway between y=90 and y=130 is y=110, x=20, pressure .75
        let end0 = *parts[0].stroke.points.last().unwrap();
        let start1 = parts[1].stroke.points[0];
        assert_eq!(end0, [20.0, 110.0, 0.75]); // page 0 local y == doc y
        assert_eq!(start1, [20.0, -10.0, 0.75]); // 110 - 120 in page 1's own coordinates
                                                 // seen in the document both pieces meet at the same point
        assert_eq!(l.to_doc(0, [end0[0], end0[1]]), l.to_doc(1, [start1[0], start1[1]]));
        // everything else about the stroke is kept, including its audio moment
        for p in &parts {
            assert_eq!((p.stroke.color, p.stroke.width, p.stroke.pen, p.stroke.audio), (s.color, s.width, s.pen, s.audio));
        }
        // total points: original 2 + the crossing counted once per side
        assert_eq!(parts.iter().map(|p| p.stroke.points.len()).sum::<usize>(), 4);
    }

    #[test]
    fn a_stroke_inside_one_page_comes_back_whole_in_local_coordinates() {
        let l = deck(3, 100.0, 20.0);
        let s = line(&[[1.0, 250.0, 1.0], [2.0, 260.0, 1.0], [3.0, 270.0, 1.0]]);
        let parts = split_stroke_at_seams(&l, &s);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].page, 2);
        assert_eq!(parts[0].stroke.id, 5);
        assert_eq!(parts[0].stroke.points, vec![[1.0, 10.0, 1.0], [2.0, 20.0, 1.0], [3.0, 30.0, 1.0]]);
        assert!(split_stroke_at_seams(&l, &line(&[])).is_empty());
        assert!(split_stroke_at_seams(&Layout::new(vec![], 0.0), &s).is_empty());
    }

    #[test]
    fn a_long_swipe_down_through_three_pages_and_back_up() {
        let l = deck(3, 100.0, 20.0);
        for pts in [[[0.0, 10.0, 1.0], [0.0, 250.0, 1.0]], [[0.0, 250.0, 1.0], [0.0, 10.0, 1.0]]] {
            let parts = split_stroke_at_seams(&l, &line(&pts));
            let pages: Vec<usize> = parts.iter().map(|p| p.page).collect();
            assert_eq!(parts.len(), 3, "{pages:?}");
            let mut sorted = pages.clone();
            sorted.sort();
            assert_eq!(sorted, vec![0, 1, 2]);
            // stitched back in document coordinates the pieces cover the whole swipe without gaps
            let mut docs: Vec<[f32; 2]> = vec![];
            for p in &parts {
                let (a, b) = (p.stroke.points[0], *p.stroke.points.last().unwrap());
                docs.push(l.to_doc(p.page, [a[0], a[1]]));
                docs.push(l.to_doc(p.page, [b[0], b[1]]));
            }
            let ys: Vec<f32> = docs.iter().map(|d| d[1]).collect();
            let (lo, hi) = (ys.iter().cloned().fold(f32::MAX, f32::min), ys.iter().cloned().fold(f32::MIN, f32::max));
            assert_eq!((lo, hi), (10.0, 250.0));
        }
        // a stroke that pauses exactly on a seam doesn't make a zero-length piece vanish ink
        let parts = split_stroke_at_seams(&l, &line(&[[0.0, 110.0, 1.0], [0.0, 110.0, 1.0]]));
        assert!(parts.iter().all(|p| !p.stroke.points.is_empty()));
    }

    #[test]
    fn velocity_is_smoothed_and_signed() {
        let mut t = ScrollTracker::default();
        assert_eq!(t.update(0.0, 0.0), 0.0);
        let v1 = t.update(100.0, 0.1); // 1000/s
        assert!((v1 - 500.0).abs() < 1.0, "half blended: {v1}");
        let v2 = t.update(200.0, 0.2);
        assert!(v2 > v1 && v2 < 1000.0);
        // the same instant again changes nothing, and so does a NaN
        assert_eq!(t.update(300.0, 0.2), v2);
        let mut up = ScrollTracker::default();
        up.update(1000.0, 0.0);
        assert!(up.update(900.0, 0.1) < 0.0);
        t.reset();
        assert_eq!(t.velocity(), 0.0);
    }

    #[test]
    fn the_prefetch_window_reaches_further_the_faster_you_scroll() {
        let cfg = PrefetchConfig::default();
        let (t0, b0, down0) = prefetch_window([1000.0, 1800.0], 0.0, &cfg);
        assert_eq!((t0, b0, down0), (1000.0 - 256.0, 1800.0 + 256.0, true));
        let (t1, b1, _) = prefetch_window([1000.0, 1800.0], 2000.0, &cfg);
        assert_eq!((t1, b1), (1000.0 - 256.0, 1800.0 + 1200.0));
        let (t2, b2, down2) = prefetch_window([1000.0, 1800.0], -2000.0, &cfg);
        assert!(!down2);
        assert_eq!((t2, b2), (1000.0 - 1200.0, 1800.0 + 256.0));
        let (_, b3, _) = prefetch_window([1000.0, 1800.0], 1e9, &cfg);
        assert_eq!(b3, 1800.0 + cfg.max_ahead);
        let (_, b4, _) = prefetch_window([1000.0, 1800.0], f32::NAN, &cfg);
        assert_eq!(b4, 1800.0 + 256.0);
    }

    fn keys(plan: &[TileRequest], need: Need) -> Vec<TileKey> {
        plan.iter().filter(|r| r.need == need).map(|r| r.key).collect()
    }

    #[test]
    fn visible_tiles_come_first_then_the_ones_in_the_direction_of_travel() {
        let l = deck(10, 1000.0, 0.0);
        let cfg = PrefetchConfig::default();
        let view = [0.0, 2500.0, 512.0, 3000.0];
        let down = plan_tiles(&l, view, 1.0, 1500.0, &cfg, None);
        let up = plan_tiles(&l, view, 1.0, -1500.0, &cfg, None);
        // the needs are sorted: all visible, then ahead, then behind
        let order: Vec<Need> = down.iter().map(|r| r.need).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
        let vis_down = keys(&down, Need::Visible);
        assert_eq!(vis_down, keys(&up, Need::Visible), "what is on screen doesn't depend on the direction");
        assert!(!vis_down.is_empty());
        for k in &vis_down {
            let c = l.tile_center(k).unwrap();
            assert!(c[1] > 2500.0 - 128.0 && c[1] < 3000.0 + 128.0, "{c:?}");
        }
        // scrolling down: the "ahead" tiles are below the view, scrolling up they are above it
        let max_y = |v: Vec<TileKey>| v.iter().filter_map(|k| l.tile_center(k)).map(|c| c[1]).fold(f32::MIN, f32::max);
        let min_y = |v: Vec<TileKey>| v.iter().filter_map(|k| l.tile_center(k)).map(|c| c[1]).fold(f32::MAX, f32::min);
        assert!(max_y(keys(&down, Need::Ahead)) > 3000.0 + 300.0);
        assert!(min_y(keys(&up, Need::Ahead)) < 2500.0 - 300.0);
        // ahead tiles nearest the view first
        let a: Vec<f32> = keys(&down, Need::Ahead).iter().map(|k| l.tile_center(k).unwrap()[1]).collect();
        assert!(a.windows(2).all(|w| w[0] <= w[1] + 1e-3), "{a:?}");
        // no duplicates
        let set: std::collections::HashSet<_> = down.iter().map(|r| r.key).collect();
        assert_eq!(set.len(), down.len());
        // the budget for extras is respected
        let tight = PrefetchConfig { max_extra_tiles: 3, ..cfg };
        let p = plan_tiles(&l, view, 1.0, 1500.0, &tight, None);
        assert!(p.iter().filter(|r| r.need != Need::Visible).count() <= 3);
    }

    #[test]
    fn a_faster_flick_plans_more_tiles_ahead_but_never_beyond_the_deck() {
        let l = deck(3, 1000.0, 0.0);
        let cfg = PrefetchConfig { max_extra_tiles: 10_000, ..Default::default() };
        let view = [0.0, 0.0, 256.0, 256.0];
        let slow = plan_tiles(&l, view, 1.0, 100.0, &cfg, None).len();
        let fast = plan_tiles(&l, view, 1.0, 4000.0, &cfg, None).len();
        assert!(fast > slow, "{fast} vs {slow}");
        // near the end of the last page there is nothing ahead, and no key points outside the page
        let end = plan_tiles(&l, [0.0, 2900.0, 256.0, 3000.0], 1.0, 4000.0, &cfg, None);
        for r in &end {
            assert!(r.key.ty >= 0 && r.key.ty < 4, "{:?}", r.key);
        }
        assert!(keys(&end, Need::Ahead).is_empty());
    }

    #[test]
    fn ink_tiles_use_the_revision_of_their_page() {
        let l = Layout::new(vec![PageSlot::note(42, 512.0, 512.0)], 0.0);
        let rev = |p: u64| p + 1000;
        let plan = plan_tiles(&l, [0.0, 0.0, 512.0, 512.0], 1.0, 0.0, &PrefetchConfig::default(), Some(&rev));
        assert_eq!(plan.len(), 4);
        assert!(plan.iter().all(|r| r.key.layer == Layer::Ink { page: 42, rev: 1042 }));
        assert!(
            plan_tiles(&l, [0.0, 0.0, 512.0, 512.0], 1.0, 0.0, &PrefetchConfig::default(), None).is_empty(),
            "a note page with no PDF and no ink has nothing to draw"
        );
    }

    #[test]
    fn leaving_pages_behind_cancels_their_tiles() {
        let l = deck(10, 1000.0, 0.0);
        let cfg = PrefetchConfig::default();
        let before = plan_tiles(&l, [0.0, 0.0, 512.0, 800.0], 1.0, 0.0, &cfg, None);
        let after = plan_tiles(&l, [0.0, 6000.0, 512.0, 6800.0], 1.0, 0.0, &cfg, None);
        let earlier: Vec<TileKey> = before.iter().map(|r| r.key).collect();
        let gone = stale(&earlier, &after);
        assert_eq!(gone.len(), earlier.len(), "nothing of the first view is still wanted");
        assert!(stale(&earlier, &before).is_empty());
    }

    #[test]
    fn tile_centres_follow_the_layout() {
        let l = deck(2, 512.0, 100.0);
        let k = TileKey { layer: Layer::Pdf { doc: 9 }, page: 1, zoom_milli: 2000, tx: 0, ty: 0 };
        // zoom 2: a 256 px tile is 128 units, its middle 64 units into page 1, which starts at 612
        assert_eq!(l.tile_center(&k), Some([64.0, 612.0 + 64.0]));
        assert_eq!(l.tile_center(&TileKey { layer: Layer::Pdf { doc: 1 }, ..k }), None);
    }
}
