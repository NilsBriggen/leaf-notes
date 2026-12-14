//! Page backgrounds: blank, ruled, dot grid, square grid, Cornell notes and music staff. Where the rules and
//! dots fall, and which colour they have, are plain functions of the paper, the page area and the theme, so
//! they are tested without a screen. The colours are blended from the page surface itself, so they follow
//! light, dark and high contrast without a colour table of their own.

use crate::*;
use eframe::egui::Rect;

/// Distance between ruled lines (page units).
pub(crate) const LINE_GAP: f32 = 28.0;
/// Where the first ruled line sits below the top of the page.
pub(crate) const FIRST_LINE: f32 = 36.0;
/// Squares of the grid and dots of the dot grid.
pub(crate) const CELL: f32 = 24.0;
/// The Cornell cue column is this wide.
pub(crate) const CUE_WIDTH: f32 = 210.0;
/// Distance of the margin rule on ruled paper from the left edge.
pub(crate) const MARGIN_X: f32 = 14.0;
/// A staff is five lines this far apart; staves repeat at `STAFF_EVERY`.
const STAFF_GAP: f32 = 9.0;
const STAFF_EVERY: f32 = 100.0;

/// The colours of a page background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Palette {
    /// Rules, grid lines and dots.
    pub line: Color32,
    /// The dots of the dot grid.
    pub dot: Color32,
    /// The margin and cue-column rules.
    pub margin: Color32,
    /// Staff lines.
    pub staff: Color32,
}

fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    let k = k.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

impl Palette {
    /// Colours for a page whose surface is `surface`. `dark` picks the cool tint that reads on a dark
    /// surface; `high_contrast` draws everything markedly stronger.
    pub(crate) fn new(surface: Color32, dark: bool, high_contrast: bool) -> Self {
        let (cool, warm, staff) = if dark {
            (
                Color32::from_rgb(200, 215, 225),
                Color32::from_rgb(220, 80, 70),
                Color32::from_rgb(210, 220, 228),
            )
        } else {
            (
                Color32::from_rgb(90, 140, 170),
                Color32::from_rgb(220, 80, 70),
                Color32::from_rgb(90, 130, 160),
            )
        };
        let (kl, km, ks) = match (dark, high_contrast) {
            (false, false) => (0.21, 0.27, 0.40),
            (true, false) => (0.15, 0.30, 0.26),
            (false, true) => (0.50, 0.75, 0.65),
            (true, true) => (0.45, 0.65, 0.55),
        };
        Palette {
            line: mix(surface, cool, kl),
            dot: mix(surface, cool, kl * 1.7),
            margin: mix(surface, warm, km),
            staff: mix(surface, staff, ks),
        }
    }

    /// The palette for the page being drawn in `ui`.
    pub(crate) fn of(ui: &egui::Ui) -> Self {
        let v = ui.visuals();
        let hc = crate::HIGH_CONTRAST.load(std::sync::atomic::Ordering::Relaxed);
        Palette::new(v.extreme_bg_color, v.dark_mode, hc)
    }
}

/// One thing a background puts on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mark {
    Line {
        a: Pos2,
        b: Pos2,
        width: f32,
        color: Color32,
    },
    Dot {
        at: Pos2,
        radius: f32,
        color: Color32,
    },
}

/// The first multiple of `step` (counted from `origin`) at or after `from`.
fn first(origin: f32, step: f32, from: f32) -> f32 {
    origin + ((from - origin).max(0.0) / step).floor() * step
}

/// What `paper` puts on the page area `rect` (whose top-left is the page origin `o`), as far as `clip` shows.
pub(crate) fn marks(paper: Paper, rect: Rect, clip: Rect, pal: &Palette) -> Vec<Mark> {
    let o = rect.min;
    let (top, bottom) = (clip.top().max(rect.top()), clip.bottom().min(rect.bottom()));
    let mut out = vec![];
    let across = |y: f32, width: f32, color: Color32, out: &mut Vec<Mark>| {
        out.push(Mark::Line {
            a: Pos2::new(rect.left(), y),
            b: Pos2::new(rect.right(), y),
            width,
            color,
        });
    };
    let down = |x: f32, width: f32, color: Color32, out: &mut Vec<Mark>| {
        out.push(Mark::Line {
            a: Pos2::new(x, rect.top()),
            b: Pos2::new(x, rect.bottom()),
            width,
            color,
        });
    };
    let ruled = |out: &mut Vec<Mark>| {
        let mut y = first(o.y + FIRST_LINE, LINE_GAP, top);
        while y < bottom + LINE_GAP {
            across(y, 1.0, pal.line, out);
            y += LINE_GAP;
        }
    };
    match paper {
        Paper::Plain => {}
        Paper::Ruled => {
            ruled(&mut out);
            down(o.x + MARGIN_X, 1.0, pal.margin, &mut out);
        }
        Paper::Cornell => {
            ruled(&mut out);
            down(o.x + CUE_WIDTH, 1.5, pal.margin, &mut out);
        }
        Paper::Grid => {
            let mut y = first(o.y, CELL, top);
            while y < bottom + CELL {
                across(y, 1.0, pal.line, &mut out);
                y += CELL;
            }
            let mut x = first(o.x, CELL, clip.left().max(rect.left()));
            while x < clip.right().min(rect.right()) + CELL {
                down(x, 1.0, pal.line, &mut out);
                x += CELL;
            }
        }
        Paper::Dots => {
            let mut y = o.y + 12.0 + ((top - o.y - 12.0).max(0.0) / CELL).floor() * CELL;
            while y < bottom + CELL {
                let mut x =
                    o.x + 12.0 + ((clip.left() - o.x - 12.0).max(0.0) / CELL).floor() * CELL;
                while x < clip.right().min(rect.right()) + CELL {
                    out.push(Mark::Dot {
                        at: Pos2::new(x, y),
                        radius: 1.3,
                        color: pal.dot,
                    });
                    x += CELL;
                }
                y += CELL;
            }
        }
        Paper::Music => {
            let mut y = o.y + 48.0;
            while y < rect.bottom() {
                if y > clip.top() - 100.0 && y < clip.bottom() + 100.0 {
                    for k in 0..5 {
                        across(y + k as f32 * STAFF_GAP, 1.0, pal.staff, &mut out);
                    }
                }
                y += STAFF_EVERY;
            }
        }
    }
    out
}

/// Put marks on the page.
pub(crate) fn paint(painter: &egui::Painter, marks: &[Mark]) {
    for m in marks {
        match *m {
            Mark::Line { a, b, width, color } => {
                painter.line_segment([a, b], EStroke::new(width, color));
            }
            Mark::Dot { at, radius, color } => {
                painter.circle_filled(at, radius, color);
            }
        }
    }
}

/// A small sample of the background inside `tile`, for the picker: a page of 240 × 160 units scaled to fit.
pub(crate) fn paint_preview(painter: &egui::Painter, tile: Rect, paper: Paper, pal: &Palette) {
    const SAMPLE: Vec2 = Vec2::new(240.0, 160.0);
    let k = tile.width() / SAMPLE.x;
    let page = Rect::from_min_size(Pos2::ZERO, SAMPLE);
    let painter = painter.with_clip_rect(tile);
    for m in marks(paper, page, page, pal) {
        let map = |p: Pos2| tile.min + p.to_vec2() * k;
        match m {
            Mark::Line { a, b, width, color } => {
                painter.line_segment([map(a), map(b)], EStroke::new((width * k).max(0.8), color));
            }
            Mark::Dot { at, radius, color } => {
                painter.circle_filled(map(at), (radius * k * 1.4).max(0.9), color);
            }
        }
    }
}

/// The name of a background in the picker.
pub(crate) fn name(p: Paper) -> &'static str {
    match p {
        Paper::Plain => "Blank",
        Paper::Ruled => "Ruled",
        Paper::Grid => "Square grid",
        Paper::Dots => "Dot grid",
        Paper::Cornell => "Cornell notes",
        Paper::Music => "Music staff",
    }
}

/// What a background is for, as a tip.
pub(crate) fn tip(p: Paper) -> &'static str {
    match p {
        Paper::Plain => "An empty page",
        Paper::Ruled => "Lines to write on, with a margin",
        Paper::Grid => "Squares for graphs, tables and diagrams",
        Paper::Dots => "Dots to line up sketches and handwriting",
        Paper::Cornell => "A cue column on the left and ruled notes beside it",
        Paper::Music => "Staves for writing music",
    }
}

/// Every text the picker shows through a variable, for the translation check.
#[cfg(test)]
pub(crate) fn indirect_texts() -> Vec<&'static str> {
    PAPERS
        .iter()
        .flat_map(|(p, ..)| [name(*p), tip(*p)])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIGHT: Color32 = Color32::WHITE;
    const DARK: Color32 = Color32::from_rgb(26, 30, 31);

    fn page() -> Rect {
        Rect::from_min_size(Pos2::new(40.0, 20.0), Vec2::new(900.0, 700.0))
    }

    fn lines(m: &[Mark]) -> Vec<(Pos2, Pos2)> {
        m.iter()
            .filter_map(|m| match m {
                Mark::Line { a, b, .. } => Some((*a, *b)),
                _ => None,
            })
            .collect()
    }

    fn luma(c: Color32) -> f32 {
        0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32
    }

    #[test]
    fn blank_paper_has_nothing_on_it() {
        let pal = Palette::new(LIGHT, false, false);
        assert!(marks(Paper::Plain, page(), page(), &pal).is_empty());
    }

    #[test]
    fn ruled_paper_has_evenly_spaced_lines_and_a_margin() {
        let pal = Palette::new(LIGHT, false, false);
        let m = marks(Paper::Ruled, page(), page(), &pal);
        let l = lines(&m);
        let horizontal: Vec<f32> = l
            .iter()
            .filter(|(a, b)| a.y == b.y)
            .map(|(a, _)| a.y)
            .collect();
        assert!(horizontal.len() > 20);
        assert_eq!(horizontal[0], page().top() + FIRST_LINE);
        assert!(horizontal.windows(2).all(|w| w[1] - w[0] == LINE_GAP));
        let vertical: Vec<_> = l.iter().filter(|(a, b)| a.x == b.x).collect();
        assert_eq!(vertical.len(), 1, "one margin rule");
        assert_eq!(vertical[0].0.x, page().left() + MARGIN_X);
        assert!(m
            .iter()
            .any(|m| matches!(m, Mark::Line { color, .. } if *color == pal.margin)));
    }

    #[test]
    fn square_grid_has_lines_both_ways_on_the_same_step() {
        let pal = Palette::new(LIGHT, false, false);
        let l = lines(&marks(Paper::Grid, page(), page(), &pal));
        let ys: Vec<f32> = l
            .iter()
            .filter(|(a, b)| a.y == b.y)
            .map(|(a, _)| a.y)
            .collect();
        let xs: Vec<f32> = l
            .iter()
            .filter(|(a, b)| a.x == b.x)
            .map(|(a, _)| a.x)
            .collect();
        assert!(ys.len() > 20 && xs.len() > 20);
        assert!(ys.windows(2).all(|w| w[1] - w[0] == CELL));
        assert!(xs.windows(2).all(|w| w[1] - w[0] == CELL));
        assert_eq!(xs[0], page().left(), "the grid starts on the page edge");
    }

    #[test]
    fn dot_grid_is_dots_only_in_rows_and_columns() {
        let pal = Palette::new(LIGHT, false, false);
        let m = marks(Paper::Dots, page(), page(), &pal);
        assert!(m.iter().all(|m| matches!(m, Mark::Dot { .. })));
        let at: Vec<Pos2> = m
            .iter()
            .filter_map(|m| match m {
                Mark::Dot { at, .. } => Some(*at),
                _ => None,
            })
            .collect();
        let cols = (page().width() / CELL).ceil() as usize;
        assert!(at.len() > 20 * cols / 2);
        assert!(at
            .iter()
            .all(|p| (p.x - page().left() - 12.0) % CELL == 0.0));
        assert!(at.iter().all(|p| (p.y - page().top() - 12.0) % CELL == 0.0));
    }

    #[test]
    fn cornell_paper_has_a_cue_column_and_ruled_notes() {
        let pal = Palette::new(LIGHT, false, false);
        let l = lines(&marks(Paper::Cornell, page(), page(), &pal));
        let cue: Vec<_> = l.iter().filter(|(a, b)| a.x == b.x).collect();
        assert_eq!(cue.len(), 1);
        assert_eq!(cue[0].0.x, page().left() + CUE_WIDTH);
        assert!(l.iter().filter(|(a, b)| a.y == b.y).count() > 20);
    }

    #[test]
    fn music_paper_has_staves_of_five_lines() {
        let pal = Palette::new(LIGHT, false, false);
        let l = lines(&marks(Paper::Music, page(), page(), &pal));
        assert!(!l.is_empty() && l.len().is_multiple_of(5));
        assert_eq!(l[1].0.y - l[0].0.y, STAFF_GAP);
    }

    #[test]
    fn only_what_is_in_view_is_made() {
        let pal = Palette::new(LIGHT, false, false);
        let all = marks(Paper::Grid, page(), page(), &pal).len();
        let view = Rect::from_min_size(Pos2::new(40.0, 300.0), Vec2::new(300.0, 200.0));
        let few = marks(Paper::Grid, page(), view, &pal);
        assert!(few.len() < all / 2, "{} of {all}", few.len());
        // and everything it made reaches into the view
        for (a, b) in lines(&few) {
            let r = Rect::from_two_pos(a, b);
            assert!(r.expand(CELL + 1.0).intersects(view), "{r:?}");
        }
    }

    #[test]
    fn rules_are_faint_but_visible_on_light_and_dark_pages() {
        for (surface, dark) in [(LIGHT, false), (DARK, true)] {
            let p = Palette::new(surface, dark, false);
            for c in [p.line, p.dot, p.margin, p.staff] {
                let d = (luma(c) - luma(surface)).abs();
                assert!(
                    d > 12.0,
                    "{c:?} can be told from {surface:?} (dark {dark}): {d}"
                );
                assert!(
                    d < 140.0,
                    "{c:?} stays a rule, not a stripe (dark {dark}): {d}"
                );
            }
        }
    }

    #[test]
    fn dark_pages_get_lighter_rules_and_light_pages_darker_ones() {
        let l = Palette::new(LIGHT, false, false);
        let d = Palette::new(DARK, true, false);
        assert!(luma(l.line) < luma(LIGHT));
        assert!(luma(d.line) > luma(DARK));
    }

    #[test]
    fn rules_follow_the_surface_they_are_drawn_on() {
        // a tinted surface gives tinted rules: nothing is a fixed grey
        let warm = Color32::from_rgb(250, 240, 220);
        assert_ne!(
            Palette::new(warm, false, false).line,
            Palette::new(LIGHT, false, false).line
        );
    }

    #[test]
    fn high_contrast_draws_stronger_rules_in_both_themes() {
        for (surface, dark) in [(LIGHT, false), (DARK, true)] {
            let n = Palette::new(surface, dark, false);
            let h = Palette::new(surface, dark, true);
            let gap = |c: Color32| (luma(c) - luma(surface)).abs();
            assert!(gap(h.line) > gap(n.line) + 20.0);
            assert!(gap(h.margin) > gap(n.margin));
            assert!(gap(h.staff) > gap(n.staff));
        }
    }

    #[test]
    fn a_page_remembers_its_background_when_saved() {
        for (p, ..) in PAPERS {
            let mut page = Page::new("Signals");
            page.paper = p;
            let json = serde_json::to_string(&page).unwrap();
            let back: Page = serde_json::from_str(&json).unwrap();
            assert!(back.paper == p);
            assert!(same_page(&page, &back));
        }
    }

    #[test]
    fn background_names_in_the_saved_file_stay_put() {
        // notes already on disk, and notes synced from other devices, name their paper like this
        for (p, name) in [
            (Paper::Plain, "Plain"),
            (Paper::Ruled, "Ruled"),
            (Paper::Grid, "Grid"),
            (Paper::Dots, "Dots"),
            (Paper::Cornell, "Cornell"),
            (Paper::Music, "Music"),
        ] {
            assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{name}\""));
            let back: Paper = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert!(back == p);
        }
    }

    #[test]
    fn a_page_saved_before_backgrounds_existed_is_blank() {
        let mut page = Page::new("Old");
        page.paper = Paper::Grid;
        let mut v: serde_json::Value = serde_json::to_value(&page).unwrap();
        v.as_object_mut().unwrap().remove("paper");
        let back: Page = serde_json::from_value(v).unwrap();
        assert!(back.paper == Paper::Plain);
    }

    #[test]
    fn every_background_has_a_picker_name_and_a_tip() {
        let names: Vec<_> = PAPERS.iter().map(|(p, ..)| name(*p)).collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), PAPERS.len(), "{names:?}");
        assert!(PAPERS.iter().all(|(p, ..)| !tip(*p).is_empty()));
    }
}
