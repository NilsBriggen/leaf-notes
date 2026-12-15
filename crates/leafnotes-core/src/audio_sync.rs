//! Ink that remembers the moment of the lecture it was written in.
//!
//! While a recording runs, every stroke is stamped with an [`AudioStamp`]: which recording, and
//! how far into it the pen went down, in milliseconds **of the audio clock**. That clock is the
//! count of samples that reached the recording's file (see [`AudioClock::stamp_frames`]), not the
//! wall clock: the wall clock jumps (time zone, NTP, a phone that wakes up) and drifts against the
//! microphone, while the sample count is by construction the position in the file. Tapping a
//! stroke later seeks the player to exactly that sample.
//!
//! Strokes written before 0.9.0 only have the wall-clock time [`Stroke::t`]; for those
//! [`seek_for_stroke`] falls back to `t - recording.start`, and says so ([`SeekTarget::exact`]
//! is `false`).
use crate::model::{Page, Recording, Stroke};

/// A point in a recording on the audio clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct AudioStamp {
    /// The recording (`Recording::id`) the stroke was written during.
    pub rec: u64,
    /// Milliseconds from the first sample of that recording.
    pub ms: u32,
}

impl AudioStamp {
    /// The moment `frames` samples into recording `rec`, at `sample_rate` frames per second
    /// (rounded down to the millisecond, saturating). The count of samples that reached the file
    /// only ever grows, so stamps made from it are monotonic without any bookkeeping.
    pub fn from_frames(rec: u64, frames: u64, sample_rate: u32) -> AudioStamp {
        let ms = (frames as u128 * 1000 / sample_rate.max(1) as u128).min(u32::MAX as u128) as u32;
        AudioStamp { rec, ms }
    }
}

/// The audio clock of one running recording: turns "frames captured so far" into stamps that
/// **never go backwards**, even if a caller reads the counter out of order.
#[derive(Clone, Debug)]
pub struct AudioClock {
    rec: u64,
    rate: u32,
    last_ms: u32,
}

impl AudioClock {
    /// A clock for recording `rec`, whose file has `sample_rate` frames per second.
    pub fn new(rec: u64, sample_rate: u32) -> Self {
        Self { rec, rate: sample_rate.max(1), last_ms: 0 }
    }

    pub fn recording(&self) -> u64 {
        self.rec
    }

    /// The stamp for the moment `frames` samples have reached the file. Rounded down to the
    /// millisecond, saturating at `u32::MAX` ms, and never smaller than an earlier stamp.
    pub fn stamp_frames(&mut self, frames: u64) -> AudioStamp {
        let ms = (frames as u128 * 1000 / self.rate as u128).min(u32::MAX as u128) as u32;
        self.last_ms = self.last_ms.max(ms);
        AudioStamp { rec: self.rec, ms: self.last_ms }
    }

    /// Like [`stamp_frames`](Self::stamp_frames), from a monotonic time source (`Instant`
    /// differences) for recorders that can't report a frame count.
    pub fn stamp_elapsed(&mut self, elapsed: std::time::Duration) -> AudioStamp {
        let ms = elapsed.as_millis().min(u32::MAX as u128) as u32;
        self.last_ms = self.last_ms.max(ms);
        AudioStamp { rec: self.rec, ms: self.last_ms }
    }
}

/// Where to put the player to hear a stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeekTarget {
    /// The recording to open (an id from [`Page::recordings`]).
    pub recording: u64,
    /// Seconds from its start, inside `0 ..= recording length`.
    pub secs: f32,
    /// `true` when it comes from the audio clock; `false` for the wall-clock guess of old strokes.
    pub exact: bool,
}

impl SeekTarget {
    /// The same moment `secs` earlier (clamped at the start), so a listener hears the sentence
    /// being said when the pen went down.
    pub fn with_pre_roll(self, secs: f32) -> SeekTarget {
        SeekTarget { secs: (self.secs - secs).max(0.0), ..self }
    }
}

fn clamp_into(rec: &Recording, secs: f64) -> f32 {
    secs.clamp(0.0, rec.secs.max(0.0) as f64) as f32
}

/// Where a stamp is on its recording; `None` if the recording is not on this page any more.
pub fn seek_for_stamp(page: &Page, stamp: AudioStamp) -> Option<SeekTarget> {
    let rec = page.recordings.iter().find(|r| r.id == stamp.rec)?;
    Some(SeekTarget { recording: rec.id, secs: clamp_into(rec, stamp.ms as f64 / 1000.0), exact: true })
}

/// The recording that covers the wall-clock moment `t` (Unix seconds), with one second of slack
/// before it and two after it (a stroke is stamped when the pen goes down, the file is cut a
/// moment later).
pub fn seek_for_wallclock(page: &Page, t: f64) -> Option<SeekTarget> {
    let rec = page.recordings.iter().find(|r| t >= r.start - 1.0 && t <= r.start + r.secs as f64 + 2.0)?;
    Some(SeekTarget { recording: rec.id, secs: clamp_into(rec, t - rec.start), exact: false })
}

/// Where the player must go when this stroke is tapped: its stamp if it has one, else the old
/// wall-clock time. `None` if the stroke wasn't written during any recording of the page.
pub fn seek_for_stroke(page: &Page, stroke_id: u64) -> Option<SeekTarget> {
    let s = page.strokes.iter().find(|s| s.id == stroke_id)?;
    seek_for_stroke_value(page, s)
}

/// [`seek_for_stroke`] for a stroke you already hold.
pub fn seek_for_stroke_value(page: &Page, s: &Stroke) -> Option<SeekTarget> {
    match s.audio {
        Some(stamp) => seek_for_stamp(page, stamp),
        None if s.t > 0.0 => seek_for_wallclock(page, s.t),
        None => None,
    }
}

/// The stroke a tap at `p` (page units, `r` wide) lands on, if any, and where it seeks. When ink
/// overlaps the topmost (latest drawn) stroke wins. Strokes with no moment are skipped, so a tap on
/// a stroke from before any recording falls through to the next one below.
pub fn tap_to_seek(page: &Page, p: [f32; 2], r: f32) -> Option<(u64, SeekTarget)> {
    page.strokes.iter().rev().filter(|s| crate::model::stroke_hit(s, p, r + s.width * 0.5)).find_map(|s| seek_for_stroke_value(page, s).map(|t| (s.id, t)))
}

/// Every stroke written during recording `rec` in `[from_ms, to_ms]` on the audio clock, in the
/// order they were drawn (what the replay scrubber shows around the playhead).
pub fn strokes_between(page: &Page, rec: u64, from_ms: u32, to_ms: u32) -> Vec<u64> {
    let mut v: Vec<(u32, u64)> =
        page.strokes.iter().filter_map(|s| s.audio.filter(|a| a.rec == rec && (from_ms..=to_ms).contains(&a.ms)).map(|a| (a.ms, s.id))).collect();
    v.sort();
    v.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PenKind;

    fn stroke(id: u64, x: f32, audio: Option<AudioStamp>, t: f64) -> Stroke {
        Stroke {
            id,
            points: vec![[x, 10.0, 1.0], [x + 20.0, 10.0, 1.0]],
            color: [0, 0, 0, 255],
            width: 2.0,
            highlighter: false,
            pen: PenKind::Ballpoint,
            t,
            audio,
        }
    }

    fn page() -> Page {
        let mut p = Page::new("Lecture");
        p.recordings =
            vec![Recording { id: 7, file: "7.wav".into(), start: 1_000.0, secs: 60.0 }, Recording { id: 8, file: "8.wav".into(), start: 5_000.0, secs: 30.0 }];
        p
    }

    #[test]
    fn clock_counts_samples_and_never_goes_back() {
        let mut c = AudioClock::new(7, 16_000);
        assert_eq!(c.stamp_frames(0).ms, 0);
        assert_eq!(c.stamp_frames(16_000).ms, 1000);
        assert_eq!(c.stamp_frames(24_000).ms, 1500);
        // a late reader with an older count must not move the clock back
        assert_eq!(c.stamp_frames(8_000).ms, 1500);
        assert_eq!(c.stamp_elapsed(std::time::Duration::from_millis(900)).ms, 1500);
        assert_eq!(c.stamp_elapsed(std::time::Duration::from_millis(2_000)).ms, 2000);
        assert_eq!(c.recording(), 7);
        // odd rates round down instead of drifting up
        let mut c = AudioClock::new(1, 44_100);
        assert_eq!(c.stamp_frames(44_100 * 3 + 441).ms, 3010);
    }

    #[test]
    fn clock_saturates_instead_of_wrapping() {
        let mut c = AudioClock::new(1, 1);
        assert_eq!(c.stamp_frames(u64::MAX).ms, u32::MAX);
        assert_eq!(AudioClock::new(1, 0).stamp_frames(5).ms, 5000, "a zero rate counts as 1 Hz, never divides by zero");
    }

    #[test]
    fn a_stamped_stroke_seeks_to_its_exact_moment() {
        let mut p = page();
        // wall-clock t is far off on purpose: the stamp wins
        p.strokes.push(stroke(1, 0.0, Some(AudioStamp { rec: 8, ms: 12_345 }), 99.0));
        let t = seek_for_stroke(&p, 1).unwrap();
        assert_eq!((t.recording, t.exact), (8, true));
        assert!((t.secs - 12.345).abs() < 1e-4);
        assert!((t.with_pre_roll(2.0).secs - 10.345).abs() < 1e-4);
        assert_eq!(t.with_pre_roll(60.0).secs, 0.0);
    }

    #[test]
    fn a_stamp_past_the_end_is_clamped_and_a_missing_recording_is_none() {
        let mut p = page();
        p.strokes.push(stroke(1, 0.0, Some(AudioStamp { rec: 7, ms: 999_000 }), 0.0));
        p.strokes.push(stroke(2, 0.0, Some(AudioStamp { rec: 404, ms: 5 }), 1_010.0));
        assert_eq!(seek_for_stroke(&p, 1).unwrap().secs, 60.0);
        // the stamp names a recording that is gone: no guess from the wall clock, the stamp is the truth
        assert_eq!(seek_for_stroke(&p, 2), None);
        assert_eq!(seek_for_stroke(&p, 3), None, "no such stroke");
    }

    #[test]
    fn old_strokes_fall_back_to_the_wall_clock() {
        let mut p = page();
        p.strokes.push(stroke(1, 0.0, None, 1_020.5));
        p.strokes.push(stroke(2, 0.0, None, 5_010.0));
        p.strokes.push(stroke(3, 0.0, None, 3_000.0)); // between the two recordings
        p.strokes.push(stroke(4, 0.0, None, 0.0)); // never had a time
        let a = seek_for_stroke(&p, 1).unwrap();
        assert_eq!((a.recording, a.exact), (7, false));
        assert!((a.secs - 20.5).abs() < 1e-4);
        assert_eq!(seek_for_stroke(&p, 2).unwrap().recording, 8);
        assert_eq!(seek_for_stroke(&p, 3), None);
        assert_eq!(seek_for_stroke(&p, 4), None);
        // a stroke a hair before the first sample clamps to 0
        assert_eq!(seek_for_wallclock(&p, 999.5).unwrap().secs, 0.0);
    }

    #[test]
    fn tapping_ink_seeks_the_topmost_stroke_with_a_moment() {
        let mut p = page();
        p.strokes.push(stroke(1, 0.0, Some(AudioStamp { rec: 7, ms: 1_000 }), 0.0));
        p.strokes.push(stroke(2, 0.0, Some(AudioStamp { rec: 7, ms: 9_000 }), 0.0)); // on top of 1
        p.strokes.push(stroke(3, 200.0, None, 0.0)); // ink without a moment
        let (id, t) = tap_to_seek(&p, [10.0, 10.0], 3.0).unwrap();
        assert_eq!((id, t.secs), (2, 9.0));
        assert_eq!(tap_to_seek(&p, [210.0, 10.0], 3.0), None, "a stroke with no moment seeks nowhere");
        assert_eq!(tap_to_seek(&p, [500.0, 500.0], 3.0), None, "empty paper");
        // the one on top has no moment: the tap falls through to the stroke below
        p.strokes.push(stroke(4, 0.0, None, 0.0));
        assert_eq!(tap_to_seek(&p, [10.0, 10.0], 3.0).unwrap().0, 2);
    }

    #[test]
    fn strokes_between_lists_ink_by_audio_time() {
        let mut p = page();
        for (id, rec, ms) in [(1, 7, 500), (2, 7, 1_500), (3, 8, 1_500), (4, 7, 1_000)] {
            p.strokes.push(stroke(id, 0.0, Some(AudioStamp { rec, ms }), 0.0));
        }
        assert_eq!(strokes_between(&p, 7, 500, 1_500), vec![1, 4, 2]);
        assert_eq!(strokes_between(&p, 8, 0, 100), Vec::<u64>::new());
    }

    #[test]
    fn the_stamp_survives_saving_and_old_files_still_read() {
        let mut p = page();
        p.strokes.push(stroke(1, 0.0, Some(AudioStamp { rec: 7, ms: 42 }), 3.0));
        p.strokes.push(stroke(2, 0.0, None, 3.0));
        let bytes = crate::migrate::encode_page(&p).unwrap();
        let (back, _) = crate::migrate::decode_page(&bytes).unwrap();
        assert_eq!(back.strokes[0].audio, Some(AudioStamp { rec: 7, ms: 42 }));
        assert_eq!(back.strokes[1].audio, None);
        // a stroke without a stamp writes no key at all: files of strokes that have none stay byte for byte as before
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.matches("\"audio\"").count(), 1);
        // and a stroke from 0.8 (no key) reads
        let old = r#"{"id":1,"points":[[0,0,1]],"color":[0,0,0,255],"width":2.0,"highlighter":false}"#;
        let s: Stroke = serde_json::from_str(old).unwrap();
        assert_eq!(s.audio, None);
    }

    #[test]
    fn erasing_the_middle_keeps_the_moment_on_both_halves() {
        let mut p = page();
        let mut s = stroke(1, 0.0, Some(AudioStamp { rec: 7, ms: 4_000 }), 0.0);
        s.points = (0..40).map(|i| [i as f32 * 5.0, 0.0, 1.0]).collect();
        p.strokes.push(s);
        assert!(crate::model::erase_partial(&mut p.strokes, [100.0, 0.0], 6.0));
        assert_eq!(p.strokes.len(), 2);
        for s in &p.strokes {
            assert_eq!(seek_for_stroke_value(&p, s).unwrap().secs, 4.0);
        }
    }
}
