//! Page menu › Page history: the page's saved versions (kept on this device, at most every 10
//! minutes) and, since 0.9.0, its timeline: every change the page's op log holds. The timeline
//! starts with this device's log (one small file) and, when syncing is on, adds every device's log
//! from the shared copy, fetched once off the window's thread on the I/O lane; every preview after
//! that is worked out from the log in memory.
//!
//! A moment of the timeline comes back as a copy ("… (restored)") next to the page, or in the
//! section a deleted page was in: the page itself is never touched. Pages in a locked section keep
//! no history (privacy), so the timeline says so and fetches nothing.
use crate::chrome::{ago, format_date, segmented, warn_color};
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align, Layout, RichText, ScrollArea};
use sync::oplog::NoteLog;

/// The dialog's two tabs: (name, tip).
const TABS: [(&str, &str); 2] = [
    ("Saved versions", "Copies of the whole page this device kept, at most every 10 minutes"),
    ("Timeline", "Every change to the page, from all your devices"),
];

/// Texts that reach the screen through [`TABS`] (for the translation check).
#[cfg(test)]
pub(crate) fn indirect_texts() -> Vec<&'static str> {
    TABS.iter().flat_map(|(a, b)| [*a, *b]).collect()
}

/// Changes less than a minute apart are one moment (a burst of writing)…
const BURST_MS: u64 = 60_000;
/// …but a moment spans ten minutes at most, so a long session still has points to go back to.
const BURST_MAX_MS: u64 = 10 * 60_000;

/// One row of the timeline: the page as it was at `at_ms`, after `changes` changes from `devices`
/// device(s) since the row before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moment {
    pub at_ms: u64,
    pub changes: usize,
    pub devices: usize,
}

/// The restore points (oldest first) as timeline rows, newest first.
pub(crate) fn moments(points: &[sync::RestorePoint]) -> Vec<Moment> {
    let mut out: Vec<(u64, Moment, Vec<&str>)> = Vec::new();
    for p in points {
        match out.last_mut() {
            Some((start, m, devs)) if p.at_ms.saturating_sub(m.at_ms) < BURST_MS && p.at_ms.saturating_sub(*start) < BURST_MAX_MS => {
                m.at_ms = p.at_ms;
                m.changes += p.changes;
                for d in &p.devices {
                    if !devs.contains(&d.as_str()) {
                        devs.push(d);
                    }
                }
                m.devices = devs.len();
            }
            _ => out.push((p.at_ms, Moment { at_ms: p.at_ms, changes: p.changes, devices: p.devices.len() }, p.devices.iter().map(String::as_str).collect())),
        }
    }
    out.into_iter().rev().map(|(_, m, _)| m).collect()
}

/// Where the timeline's log comes from.
pub(crate) enum Source {
    /// This device's log only (syncing is off, or the shared one isn't asked for yet).
    Here,
    /// Every device's log is on its way.
    Fetching(Receiver<Result<NoteLog, sync::SyncError>>),
    /// Every device's log, read from the shared copy.
    Everywhere,
    /// The shared copy couldn't be read: this device's log, and why.
    HereOnly(String),
}

/// The Page history dialog.
pub(crate) struct PageHistory {
    pub page: u64,
    /// Saved versions (time in seconds, the page), newest first.
    pub versions: Vec<(u64, Page)>,
    pub sel: usize,
    /// 0: saved versions, 1: timeline.
    pub tab: usize,
    /// The page is in a locked section: no timeline, nothing fetched.
    pub locked: bool,
    pub log: NoteLog,
    pub hist: sync::History,
    pub moments: Vec<Moment>,
    pub tsel: usize,
    /// A moment was picked by hand (otherwise the newest stays selected when the log grows).
    pub picked: bool,
    /// The selected moment's page (worked out once per selection).
    pub preview: Option<(u64, Result<Page, String>)>,
    pub source: Source,
}

impl PageHistory {
    pub(crate) fn new(page: u64, versions: Vec<(u64, Page)>, log: NoteLog, locked: bool) -> Self {
        let mut h = PageHistory {
            page,
            versions,
            sel: 0,
            tab: 0,
            locked,
            log: NoteLog::default(),
            hist: sync::History::default(),
            moments: vec![],
            tsel: 0,
            picked: false,
            preview: None,
            source: Source::Here,
        };
        h.set_log(if locked { NoteLog::default() } else { log });
        h
    }

    /// Use `log` from now on. The newest moment stays selected unless one was picked; a picked one
    /// stays picked: the moment that now holds its time (other devices' changes can make a moment
    /// end later), never an older one.
    pub(crate) fn set_log(&mut self, log: NoteLog) {
        let was = self.moments.get(self.tsel).map(|m| m.at_ms).filter(|_| self.picked);
        self.hist = sync::history_in(&log, self.page);
        self.moments = moments(&self.hist.points);
        self.log = log;
        // newest first: the oldest moment that ends at or after `t` is the last one that does
        self.tsel = was.and_then(|t| self.moments.iter().rposition(|m| m.at_ms >= t)).unwrap_or(0);
        self.preview = None;
    }

    /// Take the shared log when it has come.
    fn poll(&mut self, ctx: &egui::Context) {
        let Source::Fetching(rx) = &self.source else { return };
        match rx.try_recv() {
            Ok(Ok(log)) => {
                self.set_log(log);
                self.source = Source::Everywhere;
            }
            Ok(Err(e)) => self.source = Source::HereOnly(e.msg),
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            Err(_) => self.source = Source::HereOnly(tr("Sync stopped unexpectedly — trying again shortly.").to_string()),
        }
    }

    /// The selected moment's page, worked out if it isn't yet.
    fn selected(&mut self) -> Option<(u64, &Result<Page, String>)> {
        let m = *self.moments.get(self.tsel)?;
        if self.preview.as_ref().is_none_or(|(t, _)| *t != m.at_ms) {
            self.preview = Some((m.at_ms, sync::page_in(&self.log, self.page, m.at_ms)));
        }
        self.preview.as_ref().map(|(t, p)| (*t, p))
    }
}

/// A page drawn small: its ink fitted into the width, then its text.
pub(crate) fn page_preview(ui: &mut egui::Ui, p: &Page) {
    if !p.strokes.is_empty() {
        let (lo, hi) = p
            .strokes
            .iter()
            .flat_map(|s| s.points.iter())
            .fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), q| ([lo[0].min(q[0]), lo[1].min(q[1])], [hi[0].max(q[0]), hi[1].max(q[1])]));
        let w = ui.available_width().clamp(80.0, 480.0);
        let k = (w / (hi[0] - lo[0] + 20.0)).min(1.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, ((hi[1] - lo[1] + 20.0) * k).clamp(32.0, 320.0)), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let dark = ui.visuals().dark_mode;
        painter.rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
        for s in &p.strokes {
            let pts: Vec<Pos2> = s.points.iter().map(|q| rect.min + Vec2::new((q[0] - lo[0] + 10.0) * k, (q[1] - lo[1] + 10.0) * k)).collect();
            // Chalk ink in dark mode so dark pen strokes remain legible in history preview.
            let col = if dark && !s.highlighter && s.color[0].max(s.color[1]).max(s.color[2]) < 90 {
                Color32::from_rgba_unmultiplied(230, 234, 232, s.color[3])
            } else {
                Color32::from_rgba_unmultiplied(s.color[0], s.color[1], s.color[2], s.color[3])
            };
            painter.add(egui::Shape::line(pts, EStroke::new((s.width * k).max(1.0), col)));
        }
    }
    ui.label(p.plain_text());
    ui.add_space(6.0);
}

/// "5 min ago · 10:31" for a moment in ms today, "3 days ago · December 12, 10:31" before.
fn when(at_ms: u64) -> String {
    let secs = at_ms / 1000;
    let local = |s: u64| (s as i64 + crate::chrome::local_offset(s)).max(0) as u64;
    let clock = format!("{:02}:{:02}", (local(secs) / 3600) % 24, (local(secs) / 60) % 60);
    let at = if local(secs) / 86_400 == local(now_secs()) / 86_400 {
        clock
    } else {
        let d = crate::chrome::short_date(secs);
        // without the weekday: "December 12", "12. Dezember"
        let d = d.split_once(", ").map_or(d.as_str(), |(_, x)| x).to_string();
        format!("{d}, {clock}")
    };
    tf!("{ago} · {at}", ago = ago(secs), at = at)
}

/// What was asked for in the dialog.
enum Pick {
    /// Saved versions: put this one back (the page now goes to Undo).
    Version(usize),
    /// Saved versions: this one as a new page.
    VersionCopy(usize),
    /// Timeline: this page back as a copy.
    Restore(Page),
}

impl NotesApp {
    /// Open the history of the page on screen.
    pub(crate) fn show_history(&mut self) {
        let id = self.page().id;
        self.open_history(id);
    }

    /// Is `id` a page of a locked section (open or not)?
    fn in_locked_section(&self, id: u64) -> bool {
        self.store.notebooks.iter().flat_map(|n| &n.sections).any(|s| (s.lock.is_some() || s.sealed()) && s.pages.iter().any(|p| p.id == id))
    }

    /// Open the history of page `id`, which may be in Recently deleted (then the timeline comes first:
    /// a saved version can't go back into a page that isn't there).
    pub(crate) fn open_history(&mut self, id: u64) {
        let locked = self.in_locked_section(id);
        let persist = self.st.persist;
        let versions = if persist { storage::history(&data_dir(), id) } else { vec![] };
        let log = if persist && !locked { sync::local_log(&data_dir(), id) } else { NoteLog::default() };
        let mut h = PageHistory::new(id, versions, log, locked);
        if self.locate(id).is_none() {
            h.tab = 1;
            self.fetch_shared_log(&mut h);
        }
        self.st.modals.push(ActiveModal::History(Box::new(h)));
    }

    /// Ask the shared copy for every device's log of the page (once; not for a locked page).
    fn fetch_shared_log(&self, h: &mut PageHistory) {
        if h.locked || !matches!(h.source, Source::Here) || !self.st.persist || !self.st.sync_st.settings.on() {
            return;
        }
        let (s, home, page) = (self.st.sync_st.settings.clone(), data_dir(), h.page);
        let (tx, rx) = channel();
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let _ = tx.send(sync::shared_log(&s, &home, page));
        });
        h.source = Source::Fetching(rx);
    }

    /// Put `page` back as a new page "… (restored)" and go there. The page it was stays as it is.
    pub(crate) fn insert_restored_copy(&mut self, page: Page) -> bool {
        let original = page.id;
        match sync::insert_restored(&mut self.store, page) {
            Ok(id) => {
                // saved and synced like any edit
                self.st.dirty = true;
                self.st.full_save = true;
                let Some((a, b, c)) = self.locate(id) else {
                    self.st.say("Restored as a new page. Nothing else was changed.");
                    return true;
                };
                let sec = &self.store.notebooks[a].sections[b];
                // right after the page it was when that is still in the notes; else name where it went
                if c > 0 && sec.pages[c - 1].id == original {
                    self.st.say("Restored as a new page, next to the original. Nothing else was changed.");
                } else {
                    let name = if sec.name.trim().is_empty() { tr("Untitled section").to_string() } else { sec.name.clone() };
                    self.st.say(tf!("Restored as a new page in the section “{section}”. Nothing else was changed.", section = name));
                }
                self.go_to(a, b, c);
                true
            }
            Err(e) => {
                self.st.warn(e);
                false
            }
        }
    }

    pub(crate) fn history_window(&mut self, ctx: &egui::Context, h: &mut PageHistory) -> bool {
        h.poll(ctx);
        let mut close = false;
        let mut pick = None;
        let mut fetch = false;
        let here = self.locate(h.page).is_some();
        let narrow = ctx.content_rect().width() < 600.0;
        let sync_on = self.st.sync_st.settings.on();
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let modal = crate::chrome::sheet::modal(
            ctx,
            fit,
            egui::Id::unique("history"),
            crate::chrome::sheet::Spec::new(780.0).margin(if narrow { 14 } else { 20 }).no_scroll(),
            |ui, max_modal_h| {
                let max_h = (max_modal_h - 100.0).clamp(60.0, 520.0);
                ScrollArea::vertical().id_salt("history-outer").max_height(max_modal_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Page history")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    if let Some(t) = segmented(ui, &TABS, h.tab) {
                        h.tab = t;
                    }
                    ui.add_space(8.0);
                    if h.tab == 0 {
                        versions_tab(ui, h, here, narrow, max_h, &mut pick);
                    } else {
                        fetch = true;
                        timeline_tab(ui, h, sync_on, narrow, max_h, &mut pick);
                    }
                });
            },
        );
        if fetch {
            self.fetch_shared_log(h);
        }
        match pick {
            Some(Pick::Restore(p)) => {
                self.insert_restored_copy(p);
                return false;
            }
            Some(Pick::VersionCopy(i)) => {
                if let Some((a, b, c)) = self.locate(h.page) {
                    let (t, mut p) = h.versions[i].clone();
                    p.id = new_id();
                    p.other_of = None;
                    p.title = tf!("{title} (from {when})", title = p.title, when = format_date(t, false));
                    for b in &mut p.blocks {
                        b.id = new_id();
                    }
                    for s in &mut p.strokes {
                        s.id = new_id();
                    }
                    for k in &mut p.cards {
                        k.id = new_id();
                    }
                    for r in &mut p.recordings {
                        r.id = new_id();
                    }
                    self.store.notebooks[a].sections[b].pages.insert(c + 1, p);
                    self.go_to(a, b, c + 1);
                    self.st.say("The old version is now a page of its own, next to the current one.");
                }
                return false;
            }
            Some(Pick::Version(i)) => {
                let (t, old) = h.versions[i].clone();
                let id = h.page;
                if let Some(cur) = self.find_page(id).cloned() {
                    self.st.snap(&cur);
                    if let Some(p) = self.find_page(id) {
                        *p = Page { id, other_of: cur.other_of, ..old };
                    }
                    self.st.dirty = true;
                    self.st.say(tf!("Restored the version from {when}.", when = format_date(t, true)));
                }
                return false;
            }
            None => {}
        }
        !(close || modal.should_close())
    }
}

/// The list on the left (or on top on a phone), the preview next to it (or under it).
fn split(ui: &mut egui::Ui, narrow: bool, max_h: f32, list: impl FnOnce(&mut egui::Ui, f32), preview: impl FnOnce(&mut egui::Ui, f32)) {
    if narrow {
        list(ui, (max_h * 0.35).max(80.0));
        ui.separator();
        preview(ui, (max_h * 0.45).max(100.0));
    } else {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(240.0);
                list(ui, (max_h - 40.0).max(120.0));
            });
            ui.separator();
            ui.vertical(|ui| preview(ui, (max_h - 120.0).max(110.0)));
        });
    }
}

fn title_of(p: &Page) -> &str {
    if p.title.trim().is_empty() {
        tr("Untitled page")
    } else {
        &p.title
    }
}

fn versions_tab(ui: &mut egui::Ui, h: &mut PageHistory, here: bool, narrow: bool, max_h: f32, pick: &mut Option<Pick>) {
    if h.versions.is_empty() {
        ui.label(RichText::new(tr("No older versions yet. Leaf Notes keeps the previous version each time a page changes, at most every 10 minutes.")).weak());
        return;
    }
    h.sel = h.sel.min(h.versions.len() - 1);
    let versions = &h.versions;
    let sel = std::cell::Cell::new(h.sel);
    split(
        ui,
        narrow,
        max_h,
        |ui, lh| {
            ScrollArea::vertical().id_salt("history-list").max_height(lh).show(ui, |ui| {
                for (i, (t, p)) in versions.iter().enumerate() {
                    let words = p.plain_text().split_whitespace().count();
                    let text = tf!("{when}\n{words} words · {strokes} ink strokes", when = format_date(*t, true), words = words, strokes = p.strokes.len());
                    if ui.selectable_label(i == sel.get(), text).clicked() {
                        sel.set(i);
                    }
                }
            });
        },
        |ui, ph| {
            let p = &versions[sel.get()].1;
            ui.label(RichText::new(title_of(p)).size(17.0).strong());
            ScrollArea::vertical().id_salt("history-preview").max_height(ph).show(ui, |ui| page_preview(ui, p));
            ui.add_space(8.0);
            if here {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(ti(icons::RESTORE, "Restore this version")).clicked() {
                        *pick = Some(Pick::Version(sel.get()));
                    }
                    if ui.button(tr("Restore as a new page")).clicked() {
                        *pick = Some(Pick::VersionCopy(sel.get()));
                    }
                });
                ui.label(RichText::new(tr("The page as it is now goes to Undo, so you can switch back.")).size(11.5).weak());
            } else {
                ui.label(RichText::new(tr("This page is in Recently deleted: restore it from there first, or use the timeline.")).size(11.5).weak());
            }
        },
    );
    h.sel = sel.get();
}

fn timeline_tab(ui: &mut egui::Ui, h: &mut PageHistory, sync_on: bool, narrow: bool, max_h: f32, pick: &mut Option<Pick>) {
    let weak = ui.visuals().weak_text_color();
    if h.locked {
        ui.label(RichText::new(tr("No history for this page.")).strong());
        ui.label(RichText::new(tr("Pages in a locked section keep no timeline, so nothing about them is written down outside the lock.")).weak());
        return;
    }
    // the timeline is written down in sync rounds: without syncing there is none
    if !sync_on && h.moments.is_empty() {
        ui.label(RichText::new(tr("No history for this page.")).strong());
        ui.label(
            RichText::new(tr(
                "The timeline is recorded while syncing is on. Turn it on in Settings › Sync; until then, Saved versions keeps copies of this page.",
            ))
            .weak(),
        );
        return;
    }
    // where the timeline comes from
    ui.horizontal_wrapped(|ui| match &h.source {
        Source::Here if !sync_on => {
            ui.label(RichText::new(tr("The changes recorded while syncing was on.")).size(12.0).color(weak));
        }
        Source::Here => {
            ui.label(RichText::new(tr("Every change made on this device.")).size(12.0).color(weak));
        }
        Source::Fetching(_) => {
            ui.spinner();
            ui.label(RichText::new(tr("Adding the changes from your other devices…")).size(12.0).color(weak));
        }
        Source::Everywhere => {
            ui.label(RichText::new(tr("Every change, from all your devices.")).size(12.0).color(weak));
        }
        Source::HereOnly(e) => {
            ui.label(RichText::new(tfi!(icons::WARNING, "Only this device's changes: {e}", e = e)).size(12.0).color(warn_color(ui)));
        }
    });
    if h.moments.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new(tr("No history for this page.")).strong());
        if !matches!(h.source, Source::Fetching(_)) {
            ui.label(
                RichText::new(tr(
                    "The timeline starts with the first change after updating to Leaf Notes 0.9. Pages deleted for good and pages in a locked section keep none.",
                ))
                .weak(),
            );
        }
        return;
    }
    h.tsel = h.tsel.min(h.moments.len() - 1);
    let moments = h.moments.clone();
    let chosen = std::cell::Cell::new(h.tsel);
    let picked = std::cell::Cell::new(h.picked);
    let earliest = h.hist.earliest_ms;
    split(
        ui,
        narrow,
        max_h,
        |ui, lh| {
            ScrollArea::vertical().id_salt("timeline-list").max_height(lh).show_rows(ui, ROW_H, moments.len(), |ui, rows| {
                for i in rows {
                    let m = moments[i];
                    let text = tf!("{when}\n{n} change(s) · {d} device(s)", when = when(m.at_ms), n = m.changes, d = m.devices);
                    let b = egui::Button::selectable(i == chosen.get(), text).min_size(Vec2::new(ui.available_width(), ROW_H - ui.spacing().item_spacing.y));
                    if ui.add(b).clicked() {
                        chosen.set(i);
                        picked.set(true);
                    }
                }
            });
            if earliest > 0 {
                ui.label(
                    RichText::new(tf!(
                        "Older changes were merged: the timeline starts {date}. Saved versions may go further back.",
                        date = format_date(earliest / 1000, true)
                    ))
                    .size(11.5)
                    .color(weak),
                );
            }
        },
        |ui, ph| {
            h.tsel = chosen.get();
            h.picked = picked.get();
            let deleted = h.hist.deleted;
            match h.selected() {
                Some((at, Ok(p))) => {
                    ui.label(RichText::new(title_of(p)).size(17.0).strong());
                    ui.label(RichText::new(tf!("As it was {when}", when = when(at))).size(12.0).color(weak));
                    ScrollArea::vertical().id_salt("timeline-preview").max_height(ph).show(ui, |ui| page_preview(ui, p));
                    ui.add_space(8.0);
                    if ui.button(ti(icons::RESTORE, "Restore as copy")).clicked() {
                        *pick = Some(Pick::Restore(p.clone()));
                    }
                    let note = if deleted {
                        tr("The page was deleted: the copy goes back into the section it was in. Nothing else changes.")
                    } else {
                        tr("The copy, “… (restored)”, goes next to this page. This page stays as it is.")
                    };
                    ui.label(RichText::new(note).size(11.5).weak());
                }
                Some((_, Err(e))) => {
                    ui.label(RichText::new(e.as_str()).weak());
                }
                None => {}
            }
        },
    );
}

/// The height of a timeline row: two lines, and a finger's worth.
const ROW_H: f32 = 48.0;

/// A timeline for `page` as pictures and tests want it: the page with only its first block three
/// hours ago (on the tablet), half its ink 50 minutes ago (on the phone), and as it is now.
#[cfg(test)]
pub(crate) fn demo(page: &Page) -> PageHistory {
    use sync::oplog::{record, Clock};
    let now = crate::now_secs() * 1000;
    let (mut log, mut clock) = (NoteLog::default(), Clock::default());
    let mut step = |log: &mut NoteLog, p: &Page, device: &str, at: u64| {
        for op in record(log, p.id, Some(p), device, &mut clock, at) {
            log.insert(op);
        }
    };
    let mut early = page.clone();
    early.blocks.truncate(1);
    early.strokes.clear();
    step(&mut log, &early, "tab-s11", now - 3 * 3_600_000);
    let mut mid = page.clone();
    mid.strokes.truncate(page.strokes.len() / 2);
    step(&mut log, &mid, "phone", now - 50 * 60_000);
    step(&mut log, page, "tab-s11", now - 4 * 60_000);
    let mut h = PageHistory::new(page.id, vec![], log, false);
    h.tab = 1;
    h.source = Source::Everywhere;
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(at_ms: u64, devs: &[&str], changes: usize) -> sync::RestorePoint {
        sync::RestorePoint { at_ms, devices: devs.iter().map(|d| d.to_string()).collect(), changes }
    }

    #[test]
    fn a_locked_page_has_no_timeline_even_when_a_log_is_handed_in() {
        let mut p = Page::new("Diary");
        p.blocks.push(block(10.0, 10.0, 300.0, Kind::Text { text: "secret words".into(), heading: 0 }));
        let mut h = demo(&p);
        assert!(!h.moments.is_empty());
        h = PageHistory::new(p.id, vec![], h.log.clone(), true);
        assert!(h.moments.is_empty() && h.hist.points.is_empty() && h.log.ops.is_empty());
    }

    #[test]
    fn a_moment_shows_the_page_as_it_was_then() {
        let mut p = Page::new("Lecture");
        p.blocks.push(block(10.0, 10.0, 300.0, Kind::Text { text: "first words".into(), heading: 0 }));
        p.blocks.push(block(10.0, 60.0, 300.0, Kind::Text { text: "added later".into(), heading: 0 }));
        let mut h = demo(&p);
        assert_eq!(h.moments.len(), 2, "no ink: the phone step changed nothing");
        assert!(h.moments.iter().all(|m| m.devices == 1));
        h.tsel = 1;
        let (_, then) = h.selected().unwrap();
        let then = then.as_ref().unwrap();
        assert!(then.plain_text().contains("first words") && !then.plain_text().contains("added later"), "{}", then.plain_text());
        h.tsel = 0;
        assert!(h.selected().unwrap().1.as_ref().unwrap().plain_text().contains("added later"));
    }

    #[test]
    fn the_selection_never_slips_to_an_older_moment_when_other_devices_changes_arrive() {
        use sync::oplog::{record, Clock};
        let text = |s: &str, y: f32| block(10.0, y, 300.0, Kind::Text { text: s.into(), heading: 0 });
        let mut p = Page::new("Lecture");
        p.blocks.push(text("first words", 10.0));
        let t0 = 1_800_000_000_000u64;
        let (mut log, mut clock) = (NoteLog::default(), Clock::default());
        let mut step = |log: &mut NoteLog, p: &Page, device: &str, at: u64| {
            for op in record(log, p.id, Some(p), device, &mut clock, at) {
                log.insert(op);
            }
        };
        // this device: two moments, five minutes apart
        step(&mut log, &p, "tab", t0);
        p.blocks.push(text("second note", 60.0));
        step(&mut log, &p, "tab", t0 + 5 * 60_000);
        let here = log.clone();
        // the phone adds a note 20 s later: it joins the newest moment, which now ends later
        let mut joined = log.clone();
        let mut q = p.clone();
        q.blocks.push(text("from the phone", 110.0));
        step(&mut joined, &q, "phone", t0 + 5 * 60_000 + 20_000);
        // …or 5 min later: a moment of its own, newer than all
        let mut newer = log;
        step(&mut newer, &q, "phone", t0 + 10 * 60_000);
        let start = |tsel: usize, picked: bool| {
            let mut h = PageHistory::new(p.id, vec![], here.clone(), false);
            assert_eq!(h.moments.len(), 2);
            (h.tsel, h.picked) = (tsel, picked);
            h
        };
        // (log, selected before, picked by hand, selected after)
        for (log, was, picked, want, what) in [
            (&joined, 0, false, 0, "nothing picked: the newest, now with the phone's note"),
            (&joined, 0, true, 0, "the picked newest moment holds the phone's note now"),
            (&joined, 1, true, 1, "an older picked moment stays"),
            (&newer, 0, false, 0, "nothing picked: the newest, the phone's moment"),
            (&newer, 0, true, 1, "the picked moment, now second"),
            (&newer, 1, true, 2, "the oldest, now third"),
        ] {
            let mut h = start(was, picked);
            let at = h.moments[was].at_ms;
            h.set_log(log.clone());
            assert_eq!(h.tsel, want, "{what}: {:?}", h.moments);
            assert!(h.moments[h.tsel].at_ms >= at, "{what}: never older than the moment that was selected");
        }
        let mut h = start(0, false);
        h.set_log(joined);
        assert_eq!(h.moments[0].devices, 2);
        let now = h.selected().unwrap().1.as_ref().unwrap().plain_text();
        assert!(now.contains("from the phone") && now.contains("second note"), "{now}");
    }

    #[test]
    fn changes_close_together_are_one_moment_newest_first() {
        let m = moments(&[pt(1_000, &["a"], 2), pt(20_000, &["b"], 1), pt(70_000, &["a"], 1), pt(500_000, &["a"], 3)]);
        assert_eq!(
            m,
            vec![Moment { at_ms: 500_000, changes: 3, devices: 1 }, Moment { at_ms: 70_000, changes: 4, devices: 2 },],
            "1 s, 20 s and 70 s are less than a minute apart one after the other; 500 s is not"
        );
        assert!(moments(&[]).is_empty());
    }

    #[test]
    fn a_long_burst_is_cut_every_ten_minutes() {
        let pts: Vec<_> = (0..30).map(|i| pt(i * 30_000, &["a"], 1)).collect();
        let m = moments(&pts);
        assert_eq!(m.len(), 2, "15 min of a change every 30 s: {m:?}");
        assert_eq!(m.iter().map(|x| x.changes).sum::<usize>(), 30, "no change is lost");
        assert_eq!(m[0].at_ms, 29 * 30_000, "the newest moment ends at the last change");
    }
}
