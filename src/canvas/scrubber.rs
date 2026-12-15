//! The ink replay strip under the page: when the ink on it was written, the Lecture Strip's star flags and the
//! recordings, on one compact timeline.
//!
//! * Bars: how much was written at each moment (stroke density).
//! * The band under them: where a recording covers the time; playing it moves the cursor along.
//! * Stars: the page's flags (notes tagged Important, and the "Mark this moment" notes); tap one to jump there,
//!   on the page and in the recording.
//! * Tap or drag anywhere on it to replay the ink: what was written later fades out, and the recording (if one
//!   covers that moment) plays from there. "Show all" brings the page back to now.

use crate::*;
use eframe::egui::{Align2, FontId, Rect, Sense};

/// Height of the strip (a full finger target).
pub(crate) const STRIP_H: f32 = 44.0;
/// Bars are this wide (plus a 1 dp gap).
const BAR_W: f32 = 4.0;
/// Ink written after the replay moment is shown this faint.
pub(crate) const REPLAY_FADE: f32 = 0.12;

/// The timeline of a page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Timeline {
    pub t0: f64,
    pub t1: f64,
    /// Strokes per bin, `t0` to `t1`.
    pub bins: Vec<u32>,
    /// Recordings, as (start, end).
    pub recs: Vec<(f64, f64)>,
    /// Flags, as (time, note id).
    pub flags: Vec<(f64, u64)>,
}

/// The timeline of `page` in `n` bins; none when there is nothing to put on one (fewer than two timed strokes and
/// no recording).
pub(crate) fn timeline(page: &Page, n: usize) -> Option<Timeline> {
    let times: Vec<f64> = page.strokes.iter().map(|s| s.t).filter(|t| *t > 0.0).collect();
    let recs: Vec<(f64, f64)> = page.recordings.iter().map(|r| (r.start, r.start + r.secs.max(0.0) as f64)).collect();
    if times.len() < 2 && recs.is_empty() {
        return None;
    }
    let lo = times.iter().copied().chain(recs.iter().map(|r| r.0)).fold(f64::MAX, f64::min);
    let hi = times.iter().copied().chain(recs.iter().map(|r| r.1)).fold(f64::MIN, f64::max);
    // at least a minute wide, so three strokes in a row don't fill the strip
    let (t0, t1) = if hi - lo < 60.0 { (lo, lo + 60.0) } else { (lo, hi) };
    let n = n.max(1);
    let mut bins = vec![0u32; n];
    for t in &times {
        let i = (((t - t0) / (t1 - t0)) * n as f64).floor().clamp(0.0, (n - 1) as f64) as usize;
        bins[i] += 1;
    }
    let flags = leafnotes_core::study_pack::flags(page).into_iter().filter(|b| b.t >= t0 && b.t <= t1).map(|b| (b.t, b.id)).collect();
    Some(Timeline { t0, t1, bins, recs, flags })
}

impl Timeline {
    pub(crate) fn x_of(&self, t: f64, r: Rect) -> f32 {
        r.left() + ((t - self.t0) / (self.t1 - self.t0)).clamp(0.0, 1.0) as f32 * r.width()
    }
    pub(crate) fn t_of(&self, x: f32, r: Rect) -> f64 {
        self.t0 + ((x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0) as f64 * (self.t1 - self.t0)
    }
}

/// Whether a stroke written at `t` shows in full while replaying the page at `at`.
pub(crate) fn written_by(t: f64, at: f64) -> bool {
    t <= 0.0 || t <= at
}

/// What the strip asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum StripAction {
    /// Scroll the page to this height (a flag's note).
    ScrollTo(f32),
}

/// The strip itself, in `rect` at the bottom of the page.
pub(crate) fn replay_strip(ui: &mut egui::Ui, rect: Rect, page: &Page, st: &mut St) -> Option<StripAction> {
    let p = crate::chrome::pal(ui);
    let mut act = None;
    let painter = ui.painter_at(rect.expand(2.0));
    painter.hline(rect.x_range(), rect.top(), EStroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
    // left: play the recording (or the timeline's icon); right: the time and "Show all"
    let btn = Rect::from_min_size(rect.min, Vec2::new(STRIP_H, STRIP_H));
    let has_rec = !page.recordings.is_empty();
    let rec_i = super::audio_bar::current_recording(page, st);
    let playing = rec_i.is_some_and(|i| st.audio.player.as_ref().is_some_and(|pl| pl.id == page.recordings[i].id && pl.playing()));
    let r = ui.interact(btn, ui.scope_id().with("strip-play"), Sense::click());
    if has_rec && r.hovered() {
        painter.circle_filled(btn.center(), 16.0, p.hover);
    }
    let icon = if !has_rec {
        icons::CLOCK_HISTORY
    } else if playing {
        icons::PAUSE
    } else {
        icons::PLAY
    };
    painter.text(btn.center(), Align2::CENTER_CENTER, icon, FontId::proportional(18.0), if has_rec { p.text } else { p.text2 });
    let label = if !has_rec {
        tr("Ink timeline")
    } else if playing {
        tr("Pause the lecture")
    } else {
        tr("Play the lecture from the replay point")
    };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, has_rec, label));
    if has_rec && r.on_hover_text(label).clicked() {
        if let Some(i) = rec_i {
            if super::audio_bar::ensure_player(page, st, i) {
                if let Some(pl) = st.audio.player.as_ref() {
                    // replaying a moment: play from there
                    if let (false, Some((pid, t))) = (playing, st.canvas.replay) {
                        let rec = &page.recordings[i];
                        if pid == page.id && t >= rec.start && t <= rec.start + rec.secs as f64 {
                            pl.seek((t - rec.start) as f32);
                        }
                    }
                    pl.set_playing(!playing);
                    if !playing {
                        st.canvas.replay = None;
                    }
                }
            }
        }
    }
    let replay = st.canvas.replay.filter(|(id, _)| *id == page.id).map(|(_, t)| t);
    let live_w = if replay.is_some() { 104.0 } else { 0.0 };
    let time_w = 92.0;
    let track = Rect::from_min_max(Pos2::new(btn.right() + 4.0, rect.top() + 4.0), Pos2::new(rect.right() - time_w - live_w - 4.0, rect.bottom() - 4.0));
    if track.width() < 60.0 {
        return None;
    }
    let n = ((track.width() / (BAR_W + 1.0)) as usize).max(8);
    let tl = timeline(page, n)?;
    // where the cursor is: replaying, or playing back
    let playback = st.audio.fade_after.map(|(now, _, _)| now);
    let cursor = replay.or(playback);
    let acc = accent(ui);
    let base = track.bottom() - 8.0;
    let max = tl.bins.iter().copied().max().unwrap_or(1).max(1) as f32;
    let bw = track.width() / tl.bins.len() as f32;
    for (i, &c) in tl.bins.iter().enumerate() {
        if c == 0 {
            continue;
        }
        let x = track.left() + i as f32 * bw;
        let h = 3.0 + (c as f32 / max).sqrt() * 19.0;
        let t_mid = tl.t0 + (i as f64 + 0.5) / tl.bins.len() as f64 * (tl.t1 - tl.t0);
        let faded = cursor.is_some_and(|at| t_mid > at);
        let col = if faded { acc.gamma_multiply(0.25) } else { acc.gamma_multiply(0.8) };
        painter.rect_filled(Rect::from_min_max(Pos2::new(x, base - h), Pos2::new(x + (bw - 1.0).max(1.0), base)), 1.0, col);
    }
    // the recordings: a band under the bars
    painter.rect_filled(Rect::from_min_max(Pos2::new(track.left(), base + 3.0), Pos2::new(track.right(), base + 5.0)), 1.0, p.div);
    for (a, z) in &tl.recs {
        let band = Rect::from_min_max(Pos2::new(tl.x_of(*a, track), base + 2.0), Pos2::new(tl.x_of(*z, track).max(tl.x_of(*a, track) + 2.0), base + 6.0));
        painter.rect_filled(band, 2.0, p.text2.gamma_multiply(0.45));
    }
    // scrub: tap or drag the track
    let r = ui.interact(track.expand2(Vec2::new(0.0, 4.0)), ui.scope_id().with("strip-track"), Sense::click_and_drag());
    let hover_t = r.hover_pos().map(|q| tl.t_of(q.x, track));
    if let Some(t) = hover_t.filter(|_| !r.dragged()) {
        let x = tl.x_of(t, track);
        painter.vline(x, track.y_range(), EStroke::new(1.0, p.text2.gamma_multiply(0.6)));
    }
    let pick = if r.dragged() || r.clicked() { r.interact_pointer_pos().map(|q| tl.t_of(q.x, track)) } else { None };
    if let Some(t) = pick {
        st.canvas.replay = Some((page.id, t));
        // the recording follows: from that moment while dragging stops, at once on a tap
        if r.clicked() || r.drag_stopped() {
            crate::canvas::jump_to(page, st, t);
            if let Some(pl) = st.audio.player.as_ref() {
                if let Some(rec) = page.recordings.iter().find(|rc| rc.id == pl.id) {
                    pl.seek((t - rec.start) as f32);
                    // the recording covers that moment and plays: its cursor takes over the replay
                    if pl.playing() && t >= rec.start && t <= rec.start + rec.secs as f64 {
                        st.canvas.replay = None;
                    }
                }
            }
        }
    }
    let label = tr("Ink replay: tap or drag to see the page as it was then; the recording plays from there");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, label));
    let r = r.on_hover_text(match hover_t {
        Some(t) => format!("{}  ·  {label}", super::audio_bar::mmss((t - tl.t0) as f32)),
        None => label.to_string(),
    });
    let _ = r;
    // the flags: stars over the bars
    let star = Color32::from_rgb(202, 138, 4);
    for (t, id) in &tl.flags {
        let x = tl.x_of(*t, track);
        // a full finger target: the strip's height, 44 dp wide (the star sits at its top)
        let hit = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(44.0, STRIP_H));
        let fr = ui.interact(hit, ui.scope_id().with(("strip-flag", *id)), Sense::click());
        if fr.hovered() {
            painter.circle_filled(Pos2::new(x, track.top() + 8.0), 12.0, p.hover);
        }
        let pin = Pos2::new(x, track.top() + 8.0);
        painter.text(pin, Align2::CENTER_CENTER, icons::STAR_FILL, FontId::proportional(14.0), star);
        let text: String = page
            .blocks
            .iter()
            .find(|b| b.id == *id)
            .map(|b| b.kind.summary())
            .unwrap_or_default()
            .chars()
            .filter(|c| !(0xF0000..=0x10FFFF).contains(&(*c as u32)))
            .collect();
        let text = text.trim();
        let tip = tf!("Flag at {t}: {text}", t = super::audio_bar::mmss((*t - tl.t0) as f32), text = text);
        fr.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &tip));
        if fr.on_hover_text(&tip).clicked() {
            st.canvas.replay = Some((page.id, *t));
            crate::canvas::jump_to(page, st, *t);
            if st.audio.player.as_ref().is_some_and(|pl| pl.playing()) {
                st.canvas.replay = None;
            }
            if let Some(b) = page.blocks.iter().find(|b| b.id == *id) {
                act = Some(StripAction::ScrollTo(b.pos[1]));
            }
        }
    }
    if let Some(at) = cursor {
        let x = tl.x_of(at, track);
        painter.vline(x, (track.top() + 2.0)..=(base + 6.0), EStroke::new(2.0, p.text));
        painter.circle_filled(Pos2::new(x, track.top() + 2.0), 4.5, p.text);
    }
    // the time: where the cursor is, of how long
    let total = super::audio_bar::mmss((tl.t1 - tl.t0) as f32);
    let time = match cursor {
        Some(at) => format!("{} / {total}", super::audio_bar::mmss((at - tl.t0) as f32)),
        None => total,
    };
    let tr_ = Rect::from_min_size(Pos2::new(rect.right() - time_w - live_w, rect.top()), Vec2::new(time_w, STRIP_H));
    painter.text(tr_.center(), Align2::CENTER_CENTER, time, FontId::monospace(12.0), p.text2);
    if replay.is_some() {
        let lr = Rect::from_min_size(Pos2::new(rect.right() - live_w, rect.top()), Vec2::new(live_w, STRIP_H));
        let pill = Rect::from_center_size(lr.center(), Vec2::new(live_w - 8.0, 32.0));
        let r = ui.interact(lr, ui.scope_id().with("strip-live"), Sense::click());
        painter.rect_filled(pill, 16.0, if r.hovered() { p.sel } else { p.hover });
        let text = tr("Show all");
        painter.text(pill.center(), Align2::CENTER_CENTER, ti(icons::CLOSE, text), FontId::proportional(13.0), p.ink);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
        if r.on_hover_text(tr("Leave the replay and show all the ink")).clicked() {
            st.canvas.replay = None;
        }
    }
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(t: f64) -> Stroke {
        Stroke {
            id: new_id(),
            points: vec![[0.0, 0.0, 1.0], [5.0, 5.0, 1.0]],
            color: [0, 0, 0, 255],
            width: 2.0,
            highlighter: false,
            pen: PenKind::Ballpoint,
            t,
            audio: None,
        }
    }

    #[test]
    fn the_timeline_counts_strokes_over_the_lecture_and_marks_its_flags() {
        let mut p = Page::new("x");
        p.recordings.push(Recording { id: 1, file: "a.wav".into(), start: 1000.0, secs: 400.0 });
        p.strokes = vec![stroke(1010.0), stroke(1020.0), stroke(1390.0), stroke(0.0)];
        let mut f = block(0.0, 300.0, 100.0, Kind::Text { text: "key".into(), heading: 0 });
        f.t = 1200.0;
        f.tag = Tag::Important;
        p.blocks.push(f);
        let tl = timeline(&p, 4).expect("a timeline");
        assert_eq!((tl.t0, tl.t1), (1000.0, 1400.0), "the recording sets the span");
        assert_eq!(tl.bins, vec![2, 0, 0, 1], "untimed ink (older pages) is left out");
        assert_eq!(tl.recs, vec![(1000.0, 1400.0)]);
        assert_eq!(tl.flags.len(), 1);
        let r = Rect::from_min_size(Pos2::new(100.0, 0.0), Vec2::new(400.0, 40.0));
        assert_eq!(tl.x_of(1200.0, r), 300.0);
        assert_eq!(tl.t_of(300.0, r), 1200.0);
        assert_eq!(tl.t_of(-50.0, r), 1000.0, "clamped to the start");
    }

    #[test]
    fn a_page_without_times_has_no_timeline() {
        let mut p = Page::new("x");
        assert!(timeline(&p, 10).is_none());
        p.strokes = vec![stroke(0.0), stroke(0.0), stroke(5.0)];
        assert!(timeline(&p, 10).is_none(), "a single timed stroke is no timeline");
        p.strokes.push(stroke(9.0));
        let tl = timeline(&p, 10).expect("two timed strokes");
        assert_eq!(tl.t1 - tl.t0, 60.0, "a short burst still gets a minute");
    }

    #[test]
    fn replaying_fades_only_what_came_later() {
        assert!(written_by(5.0, 10.0));
        assert!(!written_by(11.0, 10.0));
        assert!(written_by(0.0, 10.0), "ink without a time always shows");
    }
}
