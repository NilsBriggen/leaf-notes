//! Settings › Sync › Sync health: how syncing is doing (provider, last sync, what went wrong and
//! when it tries again), what is waiting to go out from this device, sync conflicts to sort out,
//! the server's clock, and the diagnostics log with its export.
//!
//! The figures come from the last rounds' health record and from comparing the notes here with the
//! last synced state; both are read off the window's thread, at most every few seconds while the
//! panel is open. Nothing here talks to the network.
use crate::chrome::{ago, danger_color, warn_color};
use crate::*;
use eframe::egui::RichText;

/// What was pressed in the panel (the Settings window acts on it afterwards).
#[derive(Default)]
pub(crate) struct HealthAsk {
    pub export: bool,
    pub clear: bool,
    /// Compare a page with the copy the other device kept: (this device's, the other device's).
    pub compare: Option<(u64, u64)>,
    /// Upkeep of the shared copy.
    pub maint: Option<MaintAsk>,
}

/// `12 KB`, `3.4 MB`.
fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

/// A wait or a length of time, roughly.
fn span(secs: f64) -> String {
    if secs < 90.0 {
        tf!("{n} s", n = format!("{:.0}", secs.max(0.0)))
    } else {
        tf!("{n} min", n = format!("{:.0}", secs / 60.0))
    }
}

fn provider(v: sync::Via) -> &'static str {
    match v {
        sync::Via::Off => tr("Off"),
        sync::Via::Folder => tr("A synced folder"),
        sync::Via::WebDav => tr("A WebDAV server"),
        sync::Via::Google => tr("Google Drive"),
    }
}

/// One line about a clean-up.
fn gc_summary(g: &sync::GcReport) -> String {
    match &g.held_back {
        Some(why) => tf!("Clean-up: nothing removed. {why}", why = why),
        None if g.unused == 0 => tr("Clean-up: nothing unused in the shared copy.").to_string(),
        None => tf!("Clean-up: {removed} unused item(s) removed; {waiting} wait out their week first.", removed = g.removed.len(), waiting = g.waiting),
    }
}

impl NotesApp {
    /// Start Verify & repair or the clean-up off the window's thread (not while a round runs; no
    /// round starts until it is done).
    pub(crate) fn start_maint(&mut self, m: MaintAsk) {
        let st = &self.st.sync_st;
        if st.maint_rx.is_some() || st.rx.is_some() || !self.st.persist || !st.settings.on() {
            return;
        }
        let (s, home, local) = (st.settings.clone(), data_dir(), self.sealed().unwrap_or_else(|| self.store.clone()));
        let (tx, rx) = channel();
        // network and disk for as long as it takes: the I/O lane, not a thread of its own
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let done = match m {
                MaintAsk::CleanUp => MaintDone::CleanUp(sync::clean_up(&s, &home, &local)),
                MaintAsk::Check => MaintDone::Verify(sync::verify(&s, &home, &local, sync::Check::default())),
                MaintAsk::Repair => MaintDone::Verify(sync::verify(&s, &home, &local, sync::Check { repair: true, deep: true, rebuild: false })),
                MaintAsk::Rebuild => MaintDone::Verify(sync::verify(&s, &home, &local, sync::Check { repair: true, deep: false, rebuild: true })),
            };
            let _ = tx.send(done);
        });
        self.st.sync_st.maint_rx = Some(rx);
        self.st.sync_st.maint = None;
    }

    /// Take the upkeep's result when it is there.
    pub(crate) fn poll_maint(&mut self) {
        let Some(rx) = &self.st.sync_st.maint_rx else { return };
        let done = match rx.try_recv() {
            Ok(d) => d,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => MaintDone::Verify(Err(sync::SyncError::new(sync::ErrKind::Other, tr("Sync stopped unexpectedly — trying again shortly.")))),
        };
        self.st.sync_st.maint_rx = None;
        let say = match &done {
            MaintDone::Verify(Ok(r)) => {
                if r.fixed() > 0 {
                    // what was put back goes round to the other devices
                    self.st.sync_st.pending = true;
                }
                sync::verify_summary(r)
            }
            MaintDone::Verify(Err(e)) => tfi!(icons::WARNING, "The check of the shared copy failed: {e}", e = e),
            MaintDone::CleanUp(Ok(g)) => gc_summary(g),
            MaintDone::CleanUp(Err(e)) => tfi!(icons::WARNING, "The clean-up of the shared copy failed: {e}", e = e),
        };
        self.st.say(say);
        self.st.sync_st.maint = Some(done);
        self.st.sync_st.health = None;
    }

    /// Work the figures out again when they are a few seconds old (and no round is running).
    fn refresh_health(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.st.sync_st.health_rx {
            match rx.try_recv() {
                Ok((q, h)) => {
                    self.st.sync_st.health = Some((now_f(), q, h));
                    self.st.sync_st.health_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
                Err(_) => self.st.sync_st.health_rx = None,
            }
            return;
        }
        let old = self.st.sync_st.health.as_ref().is_none_or(|(t, _, _)| now_f() - t > 5.0);
        if old && self.st.persist && self.st.sync_st.rx.is_none() {
            let (s, home, local) = (self.st.sync_st.settings.clone(), data_dir(), self.sealed().unwrap_or_else(|| self.store.clone()));
            let (tx, rx) = channel();
            bg(jobs::Lane::Io, jobs::Priority::Low, move |_| {
                let _ = tx.send((sync::queue(&s, &home, &local), sync::health(&home)));
            });
            self.st.sync_st.health_rx = Some(rx);
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(5));
    }

    /// Pages kept twice by sync here: (this device's page, the other device's copy, title).
    fn conflict_pages(&self) -> Vec<(u64, u64, String)> {
        let all = || self.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages);
        all().filter_map(|p| p.other_of.filter(|o| all().any(|x| x.id == *o)).map(|o| (o, p.id, p.title.clone()))).collect()
    }

    pub(crate) fn sync_health_ui(&mut self, ui: &mut egui::Ui) -> HealthAsk {
        let mut ask = HealthAsk::default();
        self.refresh_health(ui.ctx());
        let conflicts = self.conflict_pages();
        let kept_sections = self.store.notebooks.iter().flat_map(|n| &n.sections).filter(|s| s.name.ends_with("(other device)")).count();
        let st = &self.st.sync_st;
        let (queue, health) = match &st.health {
            Some((_, q, h)) => (Some(q), Some(h)),
            None => (None, None),
        };
        let last_ok = st.ok.max(health.map_or(0, |h| h.last_ok));
        // this session's failure; after a restart, the one the last round recorded
        let (kind, err) = if st.err.is_empty() && st.ok == 0 {
            (health.and_then(|h| h.kind), health.map(|h| h.error.clone()).unwrap_or_default())
        } else {
            (st.kind, st.err.clone())
        };
        let wait = st.retry_at.map(|t| span(t - now_f()));
        let weak = ui.visuals().weak_text_color();
        let (ok_col, warn, bad) = (accent(ui), warn_color(ui), danger_color(ui));
        egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(tr("Sync health")).strong());

            // status
            let soon = || wait.clone().unwrap_or_else(|| tr("a moment").to_string());
            let (col, text) = if !st.settings.on() {
                (weak, tr("Sync is off.").to_string())
            } else if st.rx.is_some() {
                (ok_col, tr("Syncing now…").to_string())
            } else {
                match kind.filter(|_| !err.is_empty()) {
                    None if last_ok > 0 => (ok_col, tr("Working").to_string()),
                    None => (weak, tr("Not synced yet").to_string()),
                    Some(sync::ErrKind::Offline) => (warn, tf!("Can't reach the shared copy — trying again in {t}", t = soon())),
                    Some(sync::ErrKind::Busy) => (warn, tf!("Another device is syncing — trying again in {t}", t = soon())),
                    Some(sync::ErrKind::SignIn) => (bad, tr("Sign-in needed: the server refused it").to_string()),
                    Some(sync::ErrKind::Full) => (bad, tr("The shared copy is full").to_string()),
                    Some(sync::ErrKind::Damaged) => (bad, tr("The shared copy can't be read").to_string()),
                    Some(sync::ErrKind::Setup) => (bad, tr("Check the settings above").to_string()),
                    Some(sync::ErrKind::Other) => (warn, tf!("The last sync failed — trying again in {t}", t = soon())),
                }
            };
            ui.horizontal_wrapped(|ui| {
                // a painted dot (not a glyph: not every font has one)
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, col);
                ui.label(RichText::new(text).color(col).strong());
                ui.label(RichText::new(tf!("· {via}", via = provider(st.settings.via))).color(weak));
            });
            if !err.is_empty() && kind.is_some() {
                ui.label(RichText::new(&err).size(12.0).color(weak));
            }
            if kind.is_some_and(|k| !k.passing()) && st.fails > 0 {
                ui.label(
                    RichText::new(tr("This needs you: syncing waits 15 min between tries until it's fixed. “Sync now” tries at once.")).size(12.0).color(weak),
                );
            }

            // when
            ui.label(if last_ok > 0 { tf!("Last synced: {when}", when = ago(last_ok)) } else { tr("Last synced: never").to_string() });
            if let Some(h) = health.filter(|h| h.last_try > 0) {
                ui.label(
                    RichText::new(tf!(
                        "Last try {when}, took {took}; {n} network retries; {up} file(s) sent, {down} fetched.",
                        when = ago(h.last_try),
                        took = span(h.last_ms as f64 / 1000.0),
                        n = h.retries,
                        up = h.up,
                        down = h.down
                    ))
                    .size(12.0)
                    .color(weak),
                );
            }

            // the queue
            match queue {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Checking what's waiting…")).size(12.0).color(weak));
                    });
                }
                Some(q) => {
                    if q.pages == 0 && q.files == 0 && !q.library && q.synced_before {
                        ui.label(tr("Nothing waiting: everything here is in the shared copy."));
                    } else if q.pages == 0 && q.files == 0 {
                        ui.label(tr("Waiting to go out: changes to notebooks or sections."));
                    } else {
                        ui.label(tf!("Waiting to go out: {pages} page(s), {files} file(s) ({size}).", pages = q.pages, files = q.files, size = size(q.bytes)));
                    }
                    if !q.unfinished.is_empty() {
                        ui.label(
                            RichText::new(tf!("{n} big upload(s) stopped part way; they carry on where they stopped.", n = q.unfinished.len()))
                                .size(12.0)
                                .color(weak),
                        );
                    }
                    if q.kept_here > 0 {
                        ui.label(
                            RichText::new(tf!("{n} recording(s) stay on this device (over the size limit above).", n = q.kept_here)).size(12.0).color(weak),
                        );
                    }
                }
            }
            if let Some(h) = health.filter(|h| !h.failed_files.is_empty()) {
                ui.label(
                    RichText::new(tf!("{n} file(s) couldn't be synced last time; they are tried again.", n = h.failed_files.len())).size(12.0).color(warn),
                );
            }

            // the server's clock
            if let Some(k) = health.and_then(|h| h.skew_secs).filter(|k| k.abs() > 120) {
                let d = span(k.unsigned_abs() as f64);
                let t = if k > 0 {
                    tf!("This device's clock is {d} behind the server's. Syncing doesn't depend on clocks, but times shown on notes may look off.", d = d)
                } else {
                    tf!("This device's clock is {d} ahead of the server's. Syncing doesn't depend on clocks, but times shown on notes may look off.", d = d)
                };
                ui.label(RichText::new(t).size(12.0).color(warn));
            }

            // conflicts
            ui.separator();
            if conflicts.is_empty() && kept_sections == 0 {
                ui.label(RichText::new(tr("No sync conflicts.")).color(weak));
            } else {
                ui.label(RichText::new(tr("Changed on two devices at once — both versions are kept:")).color(warn));
                for (orig, copy, title) in conflicts.iter().take(12) {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Compare")).clicked() {
                            ask.compare = Some((*orig, *copy));
                        }
                        ui.label(title);
                    });
                }
                if conflicts.len() > 12 {
                    ui.label(RichText::new(tf!("…and {n} more (Sync conflicts in the sidebar).", n = conflicts.len() - 12)).size(12.0).color(weak));
                }
                if kept_sections > 0 {
                    ui.label(
                        RichText::new(tf!(
                            "{n} section(s) kept twice (“… (other device)”): unlock the locked one and move the pages back in.",
                            n = kept_sections
                        ))
                        .size(12.0)
                        .color(weak),
                    );
                }
            }

            // upkeep of the shared copy: Verify & repair, the clean-up
            ui.separator();
            ui.label(RichText::new(tr("Shared copy upkeep")).strong());
            let busy = st.maint_rx.is_some() || st.rx.is_some();
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!busy && st.settings.on(), |ui| {
                    if ui.button(tr("Check")).on_hover_text(tr("Is everything the shared copy names there and readable? Changes nothing.")).clicked() {
                        ask.maint = Some(MaintAsk::Check);
                    }
                    if ui
                        .button(tr("Verify & repair"))
                        .on_hover_text(tr("Downloads every attachment to compare it with this device's copy, and puts back what is missing or damaged from this device."))
                        .clicked()
                    {
                        ask.maint = Some(MaintAsk::Repair);
                    }
                    if ui.button(tr("Clean up")).on_hover_text(tr("Removes pages and files nothing uses any more, a week after they were last needed.")).clicked() {
                        ask.maint = Some(MaintAsk::CleanUp);
                    }
                });
                if st.maint_rx.is_some() {
                    ui.spinner();
                    ui.label(RichText::new(tr("Working on the shared copy…")).size(12.0).color(weak));
                }
            });
            match &st.maint {
                Some(MaintDone::Verify(Ok(r))) => {
                    ui.label(RichText::new(sync::verify_summary(r)).color(if r.open() > 0 { warn } else { ok_col }));
                    for f in r.findings.iter().take(10) {
                        ui.label(RichText::new(format!("• {}", sync::finding_text(f))).size(12.0).color(weak));
                    }
                    if r.findings.len() > 10 {
                        ui.label(RichText::new(tf!("…and {n} more.", n = r.findings.len() - 10)).size(12.0).color(weak));
                    }
                    if r.newer_pages > 0 {
                        ui.label(
                            RichText::new(tf!("{n} page(s) are newer than the shared library says (a device was mid-sync); the next sync sorts that out.", n = r.newer_pages))
                                .size(12.0)
                                .color(weak),
                        );
                    }
                    // Sync Doctor: the history logs
                    if r.logs_unnamed {
                        ui.label(
                            RichText::new(tr("An older Leaf Notes wrote the shared copy last: the next sync from this version names the history logs again."))
                                .size(12.0)
                                .color(weak),
                        );
                    }
                    if r.logs_in_flux > 0 {
                        ui.label(
                            RichText::new(tf!("{n} page(s) have history another device is writing right now; checked next time.", n = r.logs_in_flux))
                                .size(12.0)
                                .color(weak),
                        );
                    }
                    if r.kept_both > 0 {
                        ui.label(
                            RichText::new(tf!("{n} paragraph(s) or stroke(s) changed on two devices at once are kept twice; the next sync settles them.", n = r.kept_both))
                                .size(12.0)
                                .color(weak),
                        );
                    }
                    let now_ms = (now_f() * 1000.0) as u64;
                    let stale = r.stale_devices(now_ms);
                    if !stale.is_empty() {
                        ui.label(
                            RichText::new(tf!(
                                "{n} device(s) haven't synced for two months ({list}); until they do, old history isn't compacted.",
                                n = stale.len(),
                                list = stale.join(", ")
                            ))
                            .size(12.0)
                            .color(weak),
                        );
                    }
                    if r.findings.iter().any(|f| f.problem == sync::Problem::LibraryDamaged && f.fix == sync::Fix::NotTried) {
                        ui.label(
                            RichText::new(tr(
                                "The shared library.json is damaged, so no device can sync. Rebuild it from the device with the newest notes (see docs/recovery.md).",
                            ))
                            .size(12.0)
                            .color(bad),
                        );
                        let sure_id = egui::Id::unique("rebuild-shared-sure");
                        let sure = ui.data(|d| d.get_temp::<bool>(sure_id)).unwrap_or(false);
                        ui.horizontal_wrapped(|ui| {
                            if !sure {
                                if ui.add_enabled(!busy, egui::Button::new(tr("Rebuild from this device…"))).clicked() {
                                    ui.data_mut(|d| d.insert_temp(sure_id, true));
                                }
                            } else {
                                ui.label(RichText::new(tr("Replace the shared library with this device's notes?")).color(warn));
                                if ui.add_enabled(!busy, egui::Button::new(tr("Rebuild"))).clicked() {
                                    ask.maint = Some(MaintAsk::Rebuild);
                                    ui.data_mut(|d| d.remove::<bool>(sure_id));
                                }
                                if ui.button(tr("Cancel")).clicked() {
                                    ui.data_mut(|d| d.remove::<bool>(sure_id));
                                }
                            }
                        });
                    }
                }
                Some(MaintDone::Verify(Err(e))) => {
                    ui.label(RichText::new(tfi!(icons::WARNING, "The check of the shared copy failed: {e}", e = e)).size(12.0).color(warn));
                }
                Some(MaintDone::CleanUp(Ok(g))) => {
                    ui.label(RichText::new(gc_summary(g)).size(12.0));
                }
                Some(MaintDone::CleanUp(Err(e))) => {
                    ui.label(RichText::new(tfi!(icons::WARNING, "The clean-up of the shared copy failed: {e}", e = e)).size(12.0).color(warn));
                }
                None => {}
            }
            ui.label(
                RichText::new(tr("The clean-up also runs by itself once a day after syncing. If the shared copy is damaged, see docs/recovery.md."))
                    .size(11.5)
                    .color(weak),
            );

            // diagnostics
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Export report…")).clicked() {
                    ask.export = true;
                }
                if ui.button(tr("Clear log")).clicked() {
                    ask.clear = true;
                }
            });
            ui.label(
                RichText::new(tr(
                    "A log of what syncing did, without passwords, sign-ins, addresses or note text. Send the report along when syncing misbehaves.",
                ))
                .size(11.5)
                .color(weak),
            );
            egui::CollapsingHeader::new(tr("Recent sync log")).id_salt("sync-log").show(ui, |ui| {
                let lines = crate::diag::recent(&data_dir(), 12);
                if lines.is_empty() {
                    ui.label(RichText::new(tr("Nothing logged yet.")).size(11.5).color(weak));
                }
                for l in lines {
                    ui.add(egui::Label::new(RichText::new(l).monospace().size(10.5)).wrap());
                }
            });
        });
        ask
    }
}
