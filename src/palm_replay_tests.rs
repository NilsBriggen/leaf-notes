//! Replays recorded `MotionEvent` sequences (src/palm_fixtures/*.motion, format in its README) through the
//! Android palm guard and checks every event's output. The guard is plain logic, so these run on any desktop
//! in `cargo test`, which is how CI covers input code that otherwise only runs on a tablet.

use crate::palm_guard::{Action, Motion, Out, PalmGuard, Phase, Ptr, Routed, Tool};
use std::time::{Duration, Instant};

const FIXTURES: &[(&str, &str)] = &[
    (
        "palm_then_pen",
        include_str!("palm_fixtures/palm_then_pen.motion"),
    ),
    (
        "pen_then_palm",
        include_str!("palm_fixtures/pen_then_palm.motion"),
    ),
    (
        "palm_after_lift",
        include_str!("palm_fixtures/palm_after_lift.motion"),
    ),
    (
        "two_finger_tap",
        include_str!("palm_fixtures/two_finger_tap.motion"),
    ),
    (
        "two_finger_tap_after_pen",
        include_str!("palm_fixtures/two_finger_tap_after_pen.motion"),
    ),
    (
        "two_finger_tap_pen_armed",
        include_str!("palm_fixtures/two_finger_tap_pen_armed.motion"),
    ),
    (
        "armed_quick_tap",
        include_str!("palm_fixtures/armed_quick_tap.motion"),
    ),
    (
        "armed_palm_before_pen",
        include_str!("palm_fixtures/armed_palm_before_pen.motion"),
    ),
    (
        "palm_tool_type",
        include_str!("palm_fixtures/palm_tool_type.motion"),
    ),
    (
        "large_contact",
        include_str!("palm_fixtures/large_contact.motion"),
    ),
    (
        "flag_canceled",
        include_str!("palm_fixtures/flag_canceled.motion"),
    ),
    (
        "hover_tools",
        include_str!("palm_fixtures/hover_tools.motion"),
    ),
    (
        "cancel_all_pointers",
        include_str!("palm_fixtures/cancel_all_pointers.motion"),
    ),
    (
        "pen_lands_with_fingers_down",
        include_str!("palm_fixtures/pen_lands_with_fingers_down.motion"),
    ),
    (
        "stale_hover",
        include_str!("palm_fixtures/stale_hover.motion"),
    ),
    ("grace_off", include_str!("palm_fixtures/grace_off.motion")),
    (
        "focus_lost",
        include_str!("palm_fixtures/focus_lost.motion"),
    ),
    (
        "other_actions",
        include_str!("palm_fixtures/other_actions.motion"),
    ),
];

fn phase_name(p: Phase) -> &'static str {
    match p {
        Phase::Start => "START",
        Phase::Move => "MOVE",
        Phase::End => "END",
        Phase::Cancel => "CANCEL",
    }
}

fn action(s: &str) -> Action {
    match s {
        "DOWN" => Action::Down,
        "POINTER_DOWN" => Action::PointerDown,
        "UP" => Action::Up,
        "POINTER_UP" => Action::PointerUp,
        "MOVE" => Action::Move,
        "CANCEL" => Action::Cancel,
        "HOVER_ENTER" => Action::HoverEnter,
        "HOVER_MOVE" => Action::HoverMove,
        "HOVER_EXIT" => Action::HoverExit,
        "OTHER" => Action::Other,
        _ => panic!("unknown action {s}"),
    }
}

fn tool(s: &str) -> Tool {
    match s {
        "finger" => Tool::Finger,
        "stylus" => Tool::Stylus,
        "eraser" => Tool::Eraser,
        "palm" => Tool::Palm,
        "mouse" => Tool::Mouse,
        "unknown" => Tool::Unknown,
        _ => panic!("unknown tool {s}"),
    }
}

/// `id:tool:x,y:major`
fn pointer(s: &str) -> Ptr {
    let f: Vec<&str> = s.split(':').collect();
    assert_eq!(f.len(), 4, "pointer `{s}` is not id:tool:x,y:major");
    let (x, y) = f[2]
        .split_once(',')
        .unwrap_or_else(|| panic!("bad position in `{s}`"));
    Ptr {
        id: f[0].parse().unwrap(),
        tool: tool(f[1]),
        pos: [x.parse().unwrap(), y.parse().unwrap()],
        touch_major: f[3].parse().unwrap(),
    }
}

fn finger_lines(outs: Vec<Out>, got: &mut Vec<String>) {
    for o in outs {
        got.push(format!("FINGER {} {}", phase_name(o.phase), o.id));
    }
}

/// One replayed event: source line, its text, what the guard produced, what the fixture expects.
struct Step {
    line: usize,
    text: String,
    got: Vec<String>,
    want: Vec<String>,
}

impl Step {
    fn check(self, problems: &mut Vec<String>) {
        if self.got != self.want {
            problems.push(format!(
                "line {}: `{}`\n      expected {:?}\n      got      {:?}",
                self.line, self.text, self.want, self.got
            ));
        }
    }
}

/// Replays one fixture; returns every mismatch as a readable block (empty = pass).
fn replay(text: &str) -> Vec<String> {
    let (t0, mut guard) = (Instant::now(), PalmGuard::default());
    let (mut grace, mut armed, mut palm_px) = (Duration::from_millis(500), false, 220.0_f32);
    let mut problems = vec![];
    let mut cur: Option<Step> = None;
    for (i, raw) in text.lines().enumerate() {
        let (n, line) = (i + 1, raw.trim());
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("=>") {
            cur.as_mut()
                .unwrap_or_else(|| panic!("line {n}: `=>` before any event"))
                .want
                .push(rest.split_whitespace().collect::<Vec<_>>().join(" "));
            continue;
        }
        if let Some(step) = cur.take() {
            step.check(&mut problems);
        }
        let mut words = line.split_whitespace();
        let first = words.next().unwrap();
        if first == "config" {
            for kv in words {
                let (k, v) = kv
                    .split_once('=')
                    .unwrap_or_else(|| panic!("line {n}: bad config `{kv}`"));
                match k {
                    "grace" => grace = Duration::from_millis(v.parse().unwrap()),
                    "armed" => armed = v == "1",
                    "palm_px" => palm_px = v.parse().unwrap(),
                    _ => panic!("line {n}: unknown config key {k}"),
                }
            }
            continue;
        }
        let now = t0
            + Duration::from_millis(
                first
                    .parse()
                    .unwrap_or_else(|_| panic!("line {n}: no time")),
            );
        let kind = words
            .next()
            .unwrap_or_else(|| panic!("line {n}: no action"));
        let mut got = vec![];
        match kind {
            "tick" => finger_lines(guard.tick(now, grace), &mut got),
            "reset" => finger_lines(guard.reset(), &mut got),
            _ => {
                let (mut index, mut canceled, mut pointers) = (0, false, vec![]);
                for w in words {
                    if let Some(v) = w.strip_prefix("idx=") {
                        index = v.parse().unwrap();
                    } else if w == "canceled" {
                        canceled = true;
                    } else {
                        pointers.push(pointer(w));
                    }
                }
                let m = Motion {
                    action: action(kind),
                    index,
                    pointers: &pointers,
                    canceled,
                    device: 1,
                };
                for r in guard.motion(now, &m, palm_px, armed, grace) {
                    match r {
                        Routed::Finger(o) => finger_lines(vec![o], &mut got),
                        Routed::Pen { index, phase } => {
                            got.push(format!("PEN {} {}", phase_name(phase), index))
                        }
                    }
                }
            }
        }
        cur = Some(Step {
            line: n,
            text: line
                .split_whitespace()
                .skip(1)
                .collect::<Vec<_>>()
                .join(" "),
            got,
            want: vec![],
        });
    }
    if let Some(step) = cur.take() {
        step.check(&mut problems);
    }
    problems
}

#[test]
fn every_recorded_sequence_replays_as_expected() {
    let mut failed = vec![];
    for (name, text) in FIXTURES {
        let problems = replay(text);
        if !problems.is_empty() {
            failed.push(format!("{name}.motion\n  {}", problems.join("\n  ")));
        }
    }
    assert!(
        failed.is_empty(),
        "palm guard replay mismatches:\n{}",
        failed.join("\n")
    );
}

#[test]
fn all_fixture_files_are_listed() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/palm_fixtures");
    let mut on_disk: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".motion"))
                .map(String::from)
        })
        .collect();
    on_disk.sort();
    let mut listed: Vec<String> = FIXTURES.iter().map(|(n, _)| n.to_string()).collect();
    listed.sort();
    assert_eq!(
        on_disk, listed,
        "add new .motion files to FIXTURES in src/palm_replay_tests.rs"
    );
}

/// The harness itself must be able to fail, or a green run proves nothing.
#[test]
fn replay_reports_a_wrong_expectation() {
    let bad = "config grace=500 armed=0 palm_px=220\n0 DOWN 0:finger:1,1:40\n    => FINGER END 0\n";
    assert_eq!(replay(bad).len(), 1);
    let unexpected = "config grace=500 armed=0 palm_px=220\n0 DOWN 0:finger:1,1:40\n";
    assert_eq!(
        replay(unexpected).len(),
        1,
        "output where none was listed is a mismatch"
    );
}
