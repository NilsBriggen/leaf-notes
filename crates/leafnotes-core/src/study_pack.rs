//! Lecture-to-flashcards: a study pack made from one page of lecture notes.
//!
//! Two sources, both offline:
//! * the page's star flags (notes tagged Important, including the "Mark this moment" notes dropped while
//!   recording): each becomes a card whose front is a picture of the ink written around that moment and whose
//!   back is the flag's text with the stretch of the recording around it;
//! * the card-like notes the page already holds (`term :: meaning`, `Q:`/`A:`, highlights, headings, tables),
//!   see [`crate::model::flashcards`].
//!
//! Everything here is plain data in, cards out; the app writes the ink pictures and the Anki export.

use crate::model::{flashcards, Block, Clip, Kind, Page, Recording, Stroke, Tag};

/// Ink written this long before a flag still belongs to it (the explanation usually comes first) …
pub const INK_BEFORE: f64 = 45.0;
/// … and this long after it.
pub const INK_AFTER: f64 = 15.0;
/// A flag's audio starts this long before the moment it marks …
pub const CLIP_BEFORE: f32 = 10.0;
/// … and ends this long after it.
pub const CLIP_AFTER: f32 = 20.0;
/// Without timestamps, ink this far above or below a flag note (page units) belongs to it.
const NEAR_Y: f32 = 160.0;

/// A proposed card of the study pack.
#[derive(Clone, Debug, PartialEq)]
pub struct PackCard {
    pub front: String,
    pub back: String,
    /// The strokes whose picture goes on the front (empty: a text card).
    pub ink: Vec<u64>,
    /// The stretch of the recording that plays with the answer.
    pub clip: Option<Clip>,
    /// The flag it was made from (none: a card found in the notes).
    pub flag: Option<u64>,
    /// Where in the recording the flag is, in seconds.
    pub at: Option<f32>,
}

/// The progress key of the card made from star flag `flag` on page `page`: the same on every export and every
/// device, and its own even when another flag's card reads the same ("Explain what you wrote here."). It has the
/// shape of [`crate::model::card_key`], so the study progress keeps it.
pub fn flag_key(page: u64, flag: u64) -> String {
    // a card's question is trimmed text, so it never starts with a control character
    crate::model::card_key(&format!("\u{1f}flag {page} {flag}"))
}

impl PackCard {
    /// Its stable key: by the flag it came from, or by its question for a card found in the notes.
    pub fn key(&self, page: u64) -> String {
        match self.flag {
            Some(f) => flag_key(page, f),
            None => crate::model::card_key(&self.front),
        }
    }
}

/// The page's star flags (notes tagged Important), in the order they were written.
pub fn flags(page: &Page) -> Vec<&Block> {
    let mut v: Vec<&Block> = page.blocks.iter().filter(|b| b.tag == Tag::Important).collect();
    v.sort_by(|a, b| a.t.total_cmp(&b.t).then(a.pos[1].total_cmp(&b.pos[1])));
    v
}

/// The recording that was running at `t` (Unix s), if any.
pub fn recording_at(page: &Page, t: f64) -> Option<&Recording> {
    page.recordings.iter().find(|r| t >= r.start - 1.0 && t <= r.start + r.secs as f64 + 2.0)
}

/// The stretch of the recording around the moment `t`: from [`CLIP_BEFORE`] before to [`CLIP_AFTER`] after,
/// kept inside the recording.
pub fn clip_at(page: &Page, t: f64) -> Option<Clip> {
    let r = recording_at(page, t)?;
    let at = (t - r.start) as f32;
    let from = (at - CLIP_BEFORE).clamp(0.0, r.secs.max(0.0));
    let to = (at + CLIP_AFTER).clamp(from, r.secs.max(0.0));
    (to - from >= 0.5).then(|| Clip { file: r.file.clone(), from, to })
}

/// The ink that goes with a flag: what was written from [`INK_BEFORE`] before it to [`INK_AFTER`] after it,
/// or, for ink without times (older pages), what lies just above and below the flag note.
pub fn ink_around(page: &Page, flag: &Block) -> Vec<u64> {
    let pens = || page.strokes.iter().filter(|s| !s.highlighter && !s.points.is_empty());
    if flag.t > 0.0 {
        let timed: Vec<u64> = pens().filter(|s| s.t > 0.0 && s.t >= flag.t - INK_BEFORE && s.t <= flag.t + INK_AFTER).map(|s| s.id).collect();
        if !timed.is_empty() {
            return timed;
        }
    }
    let mid = |s: &Stroke| {
        let (lo, hi) = s.points.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
        (lo + hi) / 2.0
    };
    pens().filter(|s| s.t <= 0.0 && (mid(s) - flag.pos[1]).abs() <= NEAR_Y).map(|s| s.id).collect()
}

/// `mm:ss`.
pub fn mmss(secs: f32) -> String {
    let s = secs.max(0.0) as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// A flag note's own words: the "Mark this moment" notes say only when they were made, so they have none.
fn flag_words(b: &Block) -> String {
    let text = b.kind.summary();
    if text.starts_with(crate::icons::FLAG) {
        return String::new();
    }
    match &b.kind {
        Kind::Image { .. } | Kind::File { .. } => String::new(),
        // an equation reads as maths on the card (and in Anki as its LaTeX)
        Kind::Math { src } => format!("${}$", src.trim()),
        _ => text.trim().to_string(),
    }
}

/// The study pack of a page: a card per star flag (ink picture, words, recording), then the card-like notes.
pub fn study_pack(page: &Page) -> Vec<PackCard> {
    let mut out: Vec<PackCard> = vec![];
    for f in flags(page) {
        let ink = ink_around(page, f);
        let words = flag_words(f);
        let at = recording_at(page, f.t).map(|r| (f.t - r.start) as f32);
        let clip = clip_at(page, f.t);
        if ink.is_empty() && words.is_empty() && clip.is_none() {
            continue;
        }
        let when = at.map(mmss);
        let front = if !ink.is_empty() {
            match &when {
                Some(t) => crate::tf!("Explain what you wrote here (lecture at {t}).", t = t),
                None => crate::tr("Explain what you wrote here.").to_string(),
            }
        } else if !words.is_empty() {
            words.clone()
        } else {
            crate::tf!("What was explained at {t}?", t = when.clone().unwrap_or_default())
        };
        let back = if !ink.is_empty() && !words.is_empty() {
            words
        } else {
            match &when {
                Some(t) => crate::tf!("Listen to the lecture at {t}.", t = t),
                None => crate::tr("Your flagged note.").to_string(),
            }
        };
        out.push(PackCard { front, back, ink, clip, flag: Some(f.id), at });
    }
    for c in flashcards(page) {
        if !out.iter().any(|o| o.front == c.front) {
            out.push(PackCard { front: c.front, back: c.back, ink: vec![], clip: None, flag: None, at: None });
        }
    }
    out
}

/// A picture of some ink, in its own colours on white, at most `max` pixels on its long side (PNG bytes).
pub fn ink_png(strokes: &[&Stroke], max: u32) -> Option<Vec<u8>> {
    let pens: Vec<&Stroke> = strokes.iter().copied().filter(|s| !s.points.is_empty()).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pens.iter().flat_map(|s| s.points.iter()) {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    if x0 > x1 {
        return None;
    }
    let m = 16.0;
    let scale = (max as f32 / (x1 - x0 + 2.0 * m).max(y1 - y0 + 2.0 * m)).min(2.0);
    let (w, h) = (((x1 - x0 + 2.0 * m) * scale) as u32 + 1, ((y1 - y0 + 2.0 * m) * scale) as u32 + 1);
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    // highlighters first, under the ink, as on the page
    let mut order = pens.clone();
    order.sort_by_key(|s| !s.highlighter);
    for s in order {
        let r = (s.width * scale * if s.highlighter { 0.5 } else { 0.45 }).max(1.0);
        let [cr, cg, cb, ca] = s.color;
        let a = if s.highlighter { (ca as f32 / 255.0).min(0.45) } else { ca as f32 / 255.0 };
        let map = |p: &[f32; 3]| ((p[0] - x0 + m) * scale, (p[1] - y0 + m) * scale);
        let mut stamp = |cx: f32, cy: f32| {
            let ri = r.ceil() as i32;
            for dy in -ri..=ri {
                for dx in -ri..=ri {
                    if (dx * dx + dy * dy) as f32 <= r * r {
                        let (px, py) = (cx as i32 + dx, cy as i32 + dy);
                        if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                            let q = img.get_pixel_mut(px as u32, py as u32);
                            // highlighters multiply (never darker than their colour), ink covers
                            for (k, c) in [cr, cg, cb].into_iter().enumerate() {
                                let under = q.0[k] as f32;
                                let top = if s.highlighter { under * c as f32 / 255.0 } else { c as f32 };
                                q.0[k] = (under + (top - under) * a).round() as u8;
                            }
                        }
                    }
                }
            }
        };
        let first = map(&s.points[0]);
        stamp(first.0, first.1);
        for seg in s.points.windows(2) {
            let (a, b) = (map(&seg[0]), map(&seg[1]));
            let steps = ((b.0 - a.0).hypot(b.1 - a.1) / 0.8).ceil().max(1.0) as i32;
            for i in 1..=steps {
                let t = i as f32 / steps as f32;
                stamp(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            }
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{block, PenKind};

    fn english() -> std::sync::MutexGuard<'static, ()> {
        let g = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::i18n::set("en");
        g
    }

    fn stroke(id: u64, y: f32, t: f64) -> Stroke {
        Stroke {
            id,
            points: vec![[40.0, y, 0.5], [120.0, y + 4.0, 0.5]],
            color: [30, 41, 59, 255],
            width: 2.5,
            highlighter: false,
            pen: PenKind::Ballpoint,
            t,
            audio: None,
        }
    }

    fn lecture() -> Page {
        let mut p = Page::new("Signals");
        p.recordings.push(Recording { id: 1, file: "lec.wav".into(), start: 1000.0, secs: 600.0 });
        // ink at 1100 s and 1300 s, a flag at 1120 s
        p.strokes = vec![stroke(1, 100.0, 1100.0), stroke(2, 130.0, 1110.0), stroke(3, 400.0, 1300.0)];
        let mut f = block(24.0, 160.0, 260.0, Kind::Text { text: "Nyquist: sample at twice the bandwidth".into(), heading: 0 });
        f.t = 1120.0;
        f.tag = Tag::Important;
        p.blocks.push(f);
        p.blocks.push(block(24.0, 500.0, 300.0, Kind::Text { text: "aliasing :: frequencies folding over".into(), heading: 0 }));
        p
    }

    #[test]
    fn a_flag_takes_the_ink_written_around_it_and_the_recording_around_it() {
        let _turn = english();
        let p = lecture();
        let pack = study_pack(&p);
        assert_eq!(pack.len(), 2, "{pack:?}");
        let c = &pack[0];
        assert_eq!(c.ink, vec![1, 2], "the strokes of the 45 s before the flag, not the one written 3 min later");
        assert_eq!(c.back, "Nyquist: sample at twice the bandwidth");
        assert_eq!(c.at, Some(120.0));
        assert_eq!(c.clip, Some(Clip { file: "lec.wav".into(), from: 110.0, to: 140.0 }));
        assert!(c.front.contains("02:00"), "{}", c.front);
        assert_eq!(pack[1].front, "aliasing", "the notes' own cards follow");
        assert!(pack[1].ink.is_empty() && pack[1].clip.is_none());
    }

    #[test]
    fn a_clip_stays_inside_its_recording() {
        let mut p = lecture();
        p.blocks[0].t = 1003.0;
        assert_eq!(clip_at(&p, 1003.0), Some(Clip { file: "lec.wav".into(), from: 0.0, to: 23.0 }));
        assert_eq!(clip_at(&p, 1598.0).map(|c| c.to), Some(600.0));
        assert_eq!(clip_at(&p, 5000.0), None, "no recording then");
    }

    #[test]
    fn a_marked_moment_without_ink_asks_what_was_said() {
        let _turn = english();
        let mut p = Page::new("x");
        p.recordings.push(Recording { id: 1, file: "a.wav".into(), start: 0.0, secs: 300.0 });
        let mut f = block(0.0, 0.0, 100.0, Kind::Text { text: format!("{}  Marked at 01:05", crate::icons::FLAG), heading: 0 });
        f.t = 65.0;
        f.tag = Tag::Important;
        p.blocks.push(f);
        let pack = study_pack(&p);
        assert_eq!(pack.len(), 1);
        assert_eq!(pack[0].front, "What was explained at 01:05?");
        assert_eq!(pack[0].back, "Listen to the lecture at 01:05.");
        assert!(pack[0].clip.is_some());
    }

    #[test]
    fn two_starred_notes_without_a_recording_keep_cards_of_their_own() {
        let _turn = english();
        let mut p = Page::new("x");
        p.strokes = vec![stroke(1, 100.0, 0.0), stroke(2, 900.0, 0.0)];
        for (id, y) in [(11, 140.0), (12, 940.0)] {
            let mut f = block(0.0, y, 100.0, Kind::Text { text: String::new(), heading: 0 });
            f.id = id;
            f.tag = Tag::Important;
            p.blocks.push(f);
        }
        let pack = study_pack(&p);
        let ink: Vec<&PackCard> = pack.iter().filter(|c| !c.ink.is_empty()).collect();
        assert_eq!(ink.len(), 2, "{pack:?}");
        assert_eq!(ink[0].front, ink[1].front, "the same generic question …");
        let keys: Vec<String> = ink.iter().map(|c| c.key(p.id)).collect();
        assert_ne!(keys[0], keys[1], "… but a key each");
        assert_eq!(keys, study_pack(&p).iter().filter(|c| !c.ink.is_empty()).map(|c| c.key(p.id)).collect::<Vec<_>>(), "stable");
        assert!(keys.iter().all(|k| k.len() == 17 && k.starts_with('q')), "shaped like a card key, so progress keeps it: {keys:?}");
        assert_ne!(flag_key(1, 2), flag_key(12, 0), "page and flag cannot run together");
    }

    #[test]
    fn untimed_ink_is_found_beside_the_flag() {
        let mut p = Page::new("x");
        p.strokes = vec![stroke(1, 100.0, 0.0), stroke(2, 900.0, 0.0)];
        let mut f = block(0.0, 140.0, 100.0, Kind::Text { text: "Key idea".into(), heading: 0 });
        f.t = 0.0;
        f.tag = Tag::Important;
        p.blocks.push(f);
        assert_eq!(ink_around(&p, &p.blocks[0]), vec![1]);
    }

    #[test]
    fn the_ink_picture_is_a_png_in_the_inks_colour() {
        let p = lecture();
        let strokes: Vec<&Stroke> = p.strokes.iter().take(2).collect();
        let png = ink_png(&strokes, 320).expect("a picture");
        let img = image::load_from_memory(&png).expect("png").to_rgba8();
        assert!(img.width() <= 321 && img.height() <= 321);
        assert!(img.pixels().any(|q| q.0[..3] == [30, 41, 59]), "the ink keeps its colour");
        assert!(ink_png(&[], 320).is_none());
    }
}
