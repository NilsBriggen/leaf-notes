//! Which kind of pointer each touch id belongs to, and the shield that keeps a stylus stroke whole.
//!
//! Android reports pressure only for a stylus (see the winit patch), so `force: Some(_)` on a touch means pen
//! or eraser and `None` means finger. The kind is remembered per touch id for as long as the contact lasts.
//! While a stylus is down, finger contacts are taken out of the raw input before egui sees them: a second
//! contact would otherwise turn into a multi-touch pan/zoom and cut the stroke into gaps and straight lines.
//! Fingers that were already down when the pen landed are cancelled; every swallowed finger stays swallowed
//! until it lifts, so a resting hand never starts a pan after the pen leaves.
use crate::Input;
use eframe::egui::{self, Pos2};
use std::collections::{HashMap, HashSet};

/// A stylus that went quiet this long without lifting is assumed lost (missed Up), so fingers work again.
const STALE_PEN_SECS: f64 = 10.0;

#[derive(Default)]
pub(crate) struct Pointers {
    /// Kind of every contact currently down (Finger or Pen).
    kinds: HashMap<u64, Input>,
    pos: HashMap<u64, Pos2>,
    /// Finger contacts hidden from egui until they lift.
    swallowed: HashSet<u64>,
    pen_seen: f64,
}

impl Pointers {
    /// A stylus (or its eraser end) is touching the screen.
    pub fn stylus_down(&self) -> bool {
        self.kinds.values().any(|k| *k == Input::Pen)
    }

    #[cfg(test)]
    pub fn kind(&self, id: u64) -> Option<Input> {
        self.kinds.get(&id).copied()
    }

    fn forget(&mut self) {
        self.kinds.clear();
        self.pos.clear();
        self.swallowed.clear();
    }

    /// Runs on the raw input of every frame, before egui turns it into pointer state.
    pub fn filter(&mut self, raw: &mut egui::RawInput) {
        let now = raw.time.unwrap_or(self.pen_seen);
        if self.stylus_down() && now - self.pen_seen > STALE_PEN_SECS {
            self.kinds.retain(|_, k| *k != Input::Pen);
        }
        if raw.events.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(raw.events.len());
        for e in std::mem::take(&mut raw.events) {
            let egui::Event::Touch {
                device_id,
                id,
                phase,
                pos,
                force,
            } = e
            else {
                if matches!(e, egui::Event::WindowFocused(false)) {
                    self.forget();
                }
                out.push(e);
                continue;
            };
            let up = matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel);
            if force.is_some() {
                self.pen_seen = now;
                if up {
                    self.kinds.remove(&id.0);
                } else {
                    if phase == egui::TouchPhase::Start && !self.stylus_down() {
                        // fingers already down would form a gesture that must not exist: cancel them
                        let mut fingers: Vec<u64> = self
                            .kinds
                            .iter()
                            .filter(|(i, k)| **k == Input::Finger && !self.swallowed.contains(i))
                            .map(|(i, _)| *i)
                            .collect();
                        fingers.sort_unstable();
                        for f in fingers {
                            let at = self.pos.get(&f).copied().unwrap_or(pos);
                            out.push(egui::Event::Touch {
                                device_id,
                                id: egui::TouchId(f),
                                phase: egui::TouchPhase::Cancel,
                                pos: at,
                                force: None,
                            });
                            self.kinds.remove(&f);
                            self.swallowed.insert(f);
                        }
                    }
                    self.kinds.insert(id.0, Input::Pen);
                }
                out.push(e);
                continue;
            }
            // a finger
            let known = self.kinds.contains_key(&id.0);
            if self.swallowed.contains(&id.0) || (self.stylus_down() && !known) {
                if up {
                    self.swallowed.remove(&id.0);
                } else {
                    self.swallowed.insert(id.0);
                }
                continue;
            }
            if up {
                self.kinds.remove(&id.0);
                self.pos.remove(&id.0);
            } else {
                self.kinds.insert(id.0, Input::Finger);
                self.pos.insert(id.0, pos);
            }
            out.push(e);
        }
        raw.events = out;
    }
}
