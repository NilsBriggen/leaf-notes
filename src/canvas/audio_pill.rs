//! The lecture audio on the touch layout: one small pill floating over the bottom corner of the page.
//!
//! Collapsed it is 32 dp tall and holds a play/pause button, the time and a chevron; the chevron opens the scrubber,
//! skip, speed and the rest *upwards over the page*, so playing a recording never moves the page. It also replaces the
//! mini-player bar: audio from another page shows as the same pill, with that page's title (tap it to go there) and a ✕.
//! While recording, the one indicator is the red "● 00:12 ■" in the title bar, so nothing is added here for that.
//!
//! The pill is painted 32 dp high but its buttons are 44 dp tall (they reach 6 dp above and below it), so a finger
//! still hits them.

use super::audio_bar::{current_recording, ensure_player, mmss, recording_actions, speed_items};
use crate::*;
use eframe::egui::epaint::{RectShape, StrokeKind};
use eframe::egui::{Align2, FontId, Rect, RichText, Sense, Shape};

/// Height of the collapsed pill, in dp.
pub(crate) const PILL_H: f32 = 32.0;
/// A finger target, in dp.
const HIT: f32 = 44.0;
/// How far a button reaches above and below the painted pill.
const REACH: f32 = (HIT - PILL_H) / 2.0;
/// Gap between the pill and the edges of the page.
const MARGIN: f32 = 24.0;
/// What the open pill adds above the pill row: a little air, the scrubber row and the buttons row.
const OPEN_EXTRA: f32 = 6.0 + HIT + HIT;
/// Width of the recording pill (writing mode): the running time, ⚑ and ■.
const REC_W: f32 = 176.0;

/// Whether the recording pill is drawn: in writing mode there is no title bar to show that a recording is running.
pub(crate) fn recording_shown(st: &St) -> bool {
    st.p.writing_mode && st.audio.recorder.is_some() && st.canvas.capture.is_none()
}

/// What a tap on the recording pill asked for.
#[derive(Default)]
pub(crate) struct RecPill {
    pub stop: bool,
    pub mark: bool,
}

/// The recording pill of writing mode: a red pill in the bottom-left corner of the page with the running time, ⚑ (mark
/// this moment) and ■ (stop). It is the only trace of the chrome while writing: the title bar's red timer is hidden.
pub(crate) fn recording_pill(ctx: &egui::Context, area: Rect, st: &mut St) -> RecPill {
    let mut out = RecPill::default();
    if !recording_shown(st) || !area.is_positive() {
        return out;
    }
    let secs = st.audio.recorder.as_ref().map_or(0, |r| (now_f() - r.3).max(0.0) as u64);
    let red = Color32::from_rgb(200, 40, 38);
    let pulse = (ctx.input(|i| i.time) * 2.0).sin() > 0.0;
    let shown = egui::Area::new(egui::Id::unique("recording-pill"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(area.left() + MARGIN, area.bottom() - MARGIN + REACH - HIT))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let back = ui.painter().add(Shape::Noop);
            let row = ui
                .horizontal(|ui| {
                    let (rect, label) = ui.allocate_exact_size(Vec2::new(REC_W - 2.0 * HIT, HIT), Sense::hover());
                    let time = format!("{}  {:02}:{:02}", if pulse { icons::RECORD } else { icons::CIRCLE }, secs / 60, secs % 60);
                    label.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Timer, true, tf!("Recording {t}", t = format!("{:02}:{:02}", secs / 60, secs % 60)))
                    });
                    ui.painter().text(rect.center() + Vec2::new(4.0, 0.0), Align2::CENTER_CENTER, time, FontId::monospace(14.0), Color32::WHITE);
                    let mark = zone(ui, HIT, "Mark this moment").tip("Mark this moment (a note linked to it)");
                    ui.painter().text(mark.rect.center(), Align2::CENTER_CENTER, icons::FLAG, FontId::proportional(17.0), Color32::WHITE);
                    let stop = zone(ui, HIT, "Stop recording").tip("Stop recording");
                    ui.painter().rect_filled(Rect::from_center_size(stop.rect.center(), Vec2::splat(11.0)), 2.0, Color32::WHITE);
                    out.mark = mark.clicked();
                    out.stop = stop.clicked();
                })
                .response
                .rect;
            let mut vis = row;
            vis.min.y += REACH;
            vis.max.y -= REACH;
            let shadow = Color32::from_black_alpha(if ui.visuals().dark_mode { 90 } else { 40 });
            ui.painter().set(
                back,
                Shape::Vec(vec![
                    egui::Shadow { offset: [0, 2], blur: 14, spread: 0, color: shadow }.as_shape(vis, PILL_H / 2.0).into(),
                    RectShape::filled(vis, PILL_H / 2.0, red).into(),
                ]),
            );
            vis.height()
        });
    st.audio.pill_lift = st.audio.pill_lift.max((MARGIN - 12.0) + shown.inner + 8.0);
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    out
}

#[derive(Clone, Copy)]
enum Glyph {
    Play,
    Pause,
    Up,
    Down,
    Close,
    Dots,
}

/// Icons are drawn, not typed: they look the same on every device and need no font.
fn glyph(ui: &egui::Ui, rect: Rect, g: Glyph, col: Color32) {
    let (p, c) = (ui.painter(), rect.center());
    let at = |x: f32, y: f32| c + Vec2::new(x, y);
    let line = EStroke::new(2.0, col);
    match g {
        Glyph::Play => {
            p.add(Shape::convex_polygon(vec![at(-4.0, -6.5), at(-4.0, 6.5), at(6.5, 0.0)], col, EStroke::NONE));
        }
        Glyph::Pause => {
            for x in [-4.5f32, 1.0] {
                p.rect_filled(Rect::from_min_size(at(x, -6.0), Vec2::new(3.5, 12.0)), 1.0, col);
            }
        }
        Glyph::Up => {
            p.add(Shape::line(vec![at(-5.5, 2.5), at(0.0, -3.0), at(5.5, 2.5)], line));
        }
        Glyph::Down => {
            p.add(Shape::line(vec![at(-5.5, -2.5), at(0.0, 3.0), at(5.5, -2.5)], line));
        }
        Glyph::Close => {
            p.add(Shape::line_segment([at(-4.5, -4.5), at(4.5, 4.5)], line));
            p.add(Shape::line_segment([at(-4.5, 4.5), at(4.5, -4.5)], line));
        }
        Glyph::Dots => {
            for x in [-6.0f32, 0.0, 6.0] {
                p.circle_filled(at(x, 0.0), 1.9, col);
            }
        }
    }
}

/// A finger target `w` dp wide and 44 dp tall inside the pill, named for screen readers and tests.
fn zone(ui: &mut egui::Ui, w: f32, name: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::new(w, HIT), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if r.is_pointer_button_down_on() || r.hovered() {
        ui.painter().rect_filled(rect.shrink2(Vec2::new(2.0, REACH)), PILL_H / 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    r
}

fn icon(ui: &mut egui::Ui, g: Glyph, name: &str, col: Color32) -> egui::Response {
    let r = zone(ui, HIT, name);
    glyph(ui, r.rect, g, col);
    r
}

/// A short text button (a skip, the speed) in the pill.
fn word(ui: &mut egui::Ui, text: &str, name: &str, w: f32, col: Color32) -> egui::Response {
    let r = zone(ui, w, name);
    ui.painter().text(r.rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.5), col);
    r
}

/// The pill: the recording of this page, or (as a mini-player) the audio that is still playing from another page.
/// Returns the page to open when the title of that mini-player is tapped. `area` is the free part of the window
/// (what the page occupies); the pill floats over its bottom-left corner.
pub(crate) fn audio_pill(ctx: &egui::Context, area: Rect, page: &mut Page, st: &mut St) -> Option<u64> {
    st.audio.pill_lift = 0.0;
    // a PDF export photographs the screen: it must not get the pill
    if st.canvas.capture.is_some() || !area.is_positive() {
        return None;
    }

    let own = !matches!(page.kind, PageKind::Deck | PageKind::Locked) && !page.recordings.is_empty();
    let other = st.audio.player_page.clone().filter(|(pid, _)| *pid != page.id && st.audio.player.is_some());
    let other_playing = st.audio.player.as_ref().is_some_and(|p| p.playing());
    // audio from another page keeps the pill while it plays (or when this page has nothing of its own)
    let mini = other.filter(|_| !own || other_playing);
    let mut rec = if mini.is_none() && own { current_recording(page, st) } else { None };
    if mini.is_none() && rec.is_none() {
        return None;
    }

    let (playing, now, dur) = match (&mini, rec) {
        (Some(_), _) => st.audio.player.as_ref().map_or((false, 0.0, 0.1), |p| (p.playing() && p.time() < p.len - 0.1, p.time(), p.len.max(0.1))),
        (None, Some(i)) => {
            let r = &page.recordings[i];
            let pl = st.audio.player.as_ref().filter(|p| p.id == r.id);
            (pl.is_some_and(|p| p.playing() && p.time() < r.secs - 0.1), pl.map_or(0.0, |p| p.time()), r.secs.max(0.1))
        }
        _ => return None,
    };

    let open = st.audio.pill_open;
    // while the recording pill (writing mode) sits in the corner, the playback pill moves over to make room, or, opened
    // up (too wide to sit beside it on a phone), stacks above it
    let rec_on = recording_shown(st);
    let shift = if rec_on && !open { REC_W + 8.0 } else { 0.0 };
    let stack = if rec_on && open { HIT + 4.0 } else { 0.0 };
    let width = (area.width() - 2.0 * MARGIN - shift).clamp(180.0, 340.0);
    let mut open_page = None;
    let (mut toggle, mut seek, mut close, mut flip) = (false, None::<f32>, false, false);
    let v = ctx.global_style().visuals.clone();
    let (acc, text, weak) = (if v.dark_mode { mix(accent_base(), Color32::WHITE, 0.45) } else { accent_base() }, v.text_color(), v.weak_text_color());

    let out = egui::Area::new(egui::Id::unique("audio-pill"))
        .order(egui::Order::Foreground)
        // placed by its known height (a pivot would lag a frame behind when it opens)
        .fixed_pos(Pos2::new(area.left() + MARGIN + shift, area.bottom() - MARGIN + REACH - HIT - stack - if open { OPEN_EXTRA } else { 0.0 }))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.spacing_mut().interact_size.y = HIT;
            let back = ui.painter().add(Shape::Noop);
            let content = ui
                .vertical(|ui| {
                    if open {
                        ui.set_min_width(width);
                        ui.add_space(6.0);
                        // the scrubber
                        ui.horizontal(|ui| {
                            ui.add_space(16.0);
                            ui.spacing_mut().slider_width = (width - 16.0 - 12.0 - 56.0).max(60.0);
                            let mut t = now;
                            if ui.add(egui::Slider::new(&mut t, 0.0..=dur).show_value(false)).changed() {
                                seek = Some(t);
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new(format!("/ {}", mmss(dur))).size(12.0).monospace().weak());
                        });
                        // skip, speed and the rest
                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            if word(ui, "-10", "-10", HIT, text).tip("Back 10 seconds (←)").clicked() {
                                seek = Some((now - 10.0).max(0.0));
                            }
                            if word(ui, "+10", "+10", HIT, text).tip("Ahead 10 seconds (→)").clicked() {
                                seek = Some(now + 10.0);
                            }
                            let sp = word(ui, &format!("{}×", st.audio.speed), "Speed", 52.0, text).tip("Playback speed");
                            egui::Popup::menu(&sp).show(|ui| {
                                ui.spacing_mut().interact_size.y = HIT;
                                speed_items(ui, st);
                            });
                            if let Some(i) = rec {
                                let on = st.audio.listen;
                                let jump = zone(ui, 56.0, &ti(icons::TAP, "Tap notes to jump"))
                                    .tip("On: clicking a note or ink plays what was said while you wrote it");
                                if on {
                                    ui.painter().rect_filled(jump.rect.shrink2(Vec2::new(4.0, REACH + 3.0)), 12.0, v.selection.bg_fill);
                                }
                                ui.painter().text(
                                    jump.rect.center(),
                                    Align2::CENTER_CENTER,
                                    icons::TAP,
                                    FontId::proportional(16.0),
                                    if on { acc } else { weak },
                                );
                                if jump.clicked() {
                                    st.audio.listen ^= true;
                                }
                                let more = icon(ui, Glyph::Dots, icons::MORE, text).tip("More for this recording");
                                egui::Popup::menu(&more).show(|ui| {
                                    ui.spacing_mut().interact_size.y = HIT;
                                    if page.recordings.len() > 1 {
                                        for (k, r) in page.recordings.clone().iter().enumerate() {
                                            if ui.selectable_label(k == i, tf!("Recording {n} · {len}", n = k + 1, len = mmss(r.secs))).clicked() {
                                                rec = Some(k);
                                                st.audio.player = None;
                                                st.audio.player_page = None;
                                                let _ = ensure_player(page, st, k);
                                                ui.close();
                                            }
                                        }
                                        ui.separator();
                                    }
                                    if let Some(i) = rec.filter(|i| *i < page.recordings.len()) {
                                        recording_actions(ui, page, st, i);
                                    }
                                });
                            }
                        });
                    }
                    // the pill itself
                    ui.horizontal(|ui| {
                        if icon(ui, if playing { Glyph::Pause } else { Glyph::Play }, if playing { "Pause" } else { "Play" }, acc)
                            .tip(if playing { "Pause" } else { "Play" })
                            .clicked()
                        {
                            toggle = true;
                        }
                        let tw = zone(ui, 50.0, "Time");
                        ui.painter().text(tw.rect.center(), Align2::CENTER_CENTER, mmss(now), FontId::monospace(13.0), text);
                        if tw.clicked() {
                            flip = true;
                        }
                        if let Some((pid, title)) = &mini {
                            let label = if title.trim().is_empty() { tr("Untitled page").to_string() } else { title.clone() };
                            let lw = ui.painter().layout_no_wrap(label.clone(), FontId::proportional(13.0), acc).size().x;
                            let r = zone(ui, (lw + 16.0).min(136.0), &label).tip("Open this page");
                            let mut job = egui::text::LayoutJob::simple_singleline(label.clone(), FontId::proportional(13.0), acc);
                            job.wrap =
                                egui::text::TextWrapping {
                                    max_width: r.rect.width() - 16.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…')
                                };
                            let galley = ui.painter().layout_job(job);
                            ui.painter().galley(r.rect.left_center() + Vec2::new(8.0, -galley.size().y / 2.0), galley, acc);
                            if r.clicked() {
                                open_page = Some(*pid);
                            }
                        }
                        let ch =
                            icon(ui, if open { Glyph::Down } else { Glyph::Up }, if open { "Hide playback controls" } else { "Show playback controls" }, weak)
                                .tip(if open { "Fewer controls" } else { "More controls: scrubber, skip, speed" });
                        if ch.clicked() {
                            flip = true;
                        }
                        if mini.is_some() && icon(ui, Glyph::Close, "Close", weak).tip("Close").clicked() {
                            close = true;
                        }
                        ui.add_space(4.0);
                    });
                })
                .response
                .rect;
            // painted last into the slot reserved first, so it lies behind the buttons
            let mut vis = content;
            vis.max.y -= REACH;
            if !open {
                vis.min.y += REACH;
            }
            let radius = if open { 20.0 } else { PILL_H / 2.0 };
            let shadow = Color32::from_black_alpha(if v.dark_mode { 90 } else { 34 });
            ui.painter().set(
                back,
                Shape::Vec(vec![
                    egui::Shadow { offset: [0, 2], blur: 14, spread: 0, color: shadow }.as_shape(vis, radius).into(),
                    RectShape::new(vis, radius, v.extreme_bg_color, v.widgets.noninteractive.bg_stroke, StrokeKind::Inside).into(),
                ]),
            );
            vis.height()
        });
    st.audio.pill_lift = (MARGIN - 12.0) + out.inner + 8.0 + stack;

    if flip {
        st.audio.pill_open ^= true;
    }
    if close {
        st.audio.player = None;
        st.audio.player_page = None;
        st.audio.pill_open = false;
    } else if toggle {
        match (&mini, rec) {
            (Some(_), _) => {
                if let Some(p) = &st.audio.player {
                    p.set_playing(!playing);
                }
            }
            (None, Some(i)) if i < page.recordings.len() && ensure_player(page, st, i) => {
                if let Some(p) = &st.audio.player {
                    p.set_playing(!playing);
                }
            }
            _ => {}
        }
    }
    if let Some(t) = seek {
        let ok = match (&mini, rec) {
            (None, Some(i)) if i < page.recordings.len() => ensure_player(page, st, i),
            _ => true,
        };
        if let Some(p) = st.audio.player.as_ref().filter(|_| ok) {
            p.seek(t);
        }
    }
    if playing {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    open_page
}
