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
    /// List the pages in the shared copy's trash.
    pub trash_list: bool,
    /// Bring this page back from the shared copy's trash as a copy.
    pub trash_restore: Option<u64>,
}

/// A page in the shared copy's trash as the list shows it: its id, its title when this device
/// still knows it, and when it was made (from its id).
#[derive(Clone, Debug)]
pub(crate) struct TrashedPage {
    pub id: u64,
    pub title: Option<String>,
    pub made: Option<u64>,
}

/// Sync health › Pages in the shared copy's trash (0.9.0): what the clean-up moved there (the first
/// half of its two-phase delete), listed and brought back on the I/O lane.
#[derive(Default)]
pub(crate) struct SharedTrash {
    pub rx: Option<Receiver<Result<Vec<TrashedPage>, sync::SyncError>>>,
    pub list: Option<Result<Vec<TrashedPage>, String>>,
    /// The page being fetched back, and where it arrives.
    pub restoring: Option<(u64, Receiver<Result<Page, sync::SyncError>>)>,
}

impl SharedTrash {
    /// Talking to the shared copy (no sync round or upkeep starts meanwhile).
    pub(crate) fn busy(&self) -> bool {
        self.rx.is_some() || self.restoring.is_some()
    }
}

/// When a page was made, from its id (micro-seconds then, plus up to ~70 min of randomness), if the
/// id looks like one.
fn made_secs(id: u64) -> Option<u64> {
    let secs = id / 1_000_000;
    (1_600_000_000..=now_secs() + 86_400).contains(&secs).then_some(secs)
}

/// The title this device still knows for page `id`: in the notes, in Recently deleted, in its saved
/// versions or in its timeline.
fn known_title(home: &std::path::Path, local: &Store, id: u64) -> Option<String> {
    let live = local.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).find(|p| p.id == id).map(|p| p.title.clone());
    let binned = || {
        local.trash.iter().find_map(|t| match &t.item {
            TrashItem::Page { page, .. } if page.id == id => Some(page.title.clone()),
            _ => None,
        })
    };
    let saved = || storage::history(home, id).into_iter().next().map(|(_, p)| p.title);
    let logged = || {
        let log = sync::local_log(home, id);
        let h = sync::history_in(&log, id);
        h.points.iter().rev().take(4).find_map(|pt| sync::page_in(&log, id, pt.at_ms).ok()).map(|p| p.title)
    };
    live.or_else(binned).or_else(saved).or_else(logged).filter(|t| !t.trim().is_empty())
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
        if st.maint_rx.is_some() || st.rx.is_some() || st.shared_trash.busy() || !self.st.persist || !st.settings.on() {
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
        self.poll_shared_trash();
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
        // a clean-up changes what is in the shared copy's trash
        self.st.sync_st.shared_trash.list = None;
    }

    /// List the pages in the shared copy's trash on the I/O lane (not while a round or upkeep runs).
    pub(crate) fn start_shared_trash(&mut self) {
        let st = &self.st.sync_st;
        if st.shared_trash.busy() || st.maint_rx.is_some() || st.rx.is_some() || !self.st.persist || !st.settings.on() {
            return;
        }
        let local = self.sealed().unwrap_or_else(|| self.store.clone());
        let (s, home) = (self.st.sync_st.settings.clone(), data_dir());
        let (tx, rx) = channel();
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let got = sync::shared_trash(&s, &home)
                .map(|ids| ids.into_iter().rev().map(|id| TrashedPage { id, title: known_title(&home, &local, id), made: made_secs(id) }).collect::<Vec<_>>());
            let _ = tx.send(got);
        });
        self.st.sync_st.shared_trash.rx = Some(rx);
    }

    /// Fetch page `id` back from the shared copy's trash; it goes into the notes as a copy when it comes.
    pub(crate) fn restore_from_shared_trash(&mut self, id: u64) {
        let st = &self.st.sync_st;
        if st.shared_trash.busy() || st.maint_rx.is_some() || st.rx.is_some() || !self.st.persist || !st.settings.on() {
            return;
        }
        let (s, home) = (st.settings.clone(), data_dir());
        let (tx, rx) = channel();
        bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| {
            let _ = tx.send(sync::from_shared_trash(&s, &home, id));
        });
        self.st.sync_st.shared_trash.restoring = Some((id, rx));
    }

    /// Take the list or the restored page when they are there.
    fn poll_shared_trash(&mut self) {
        let lost = || tr("Sync stopped unexpectedly — trying again shortly.").to_string();
        let t = &mut self.st.sync_st.shared_trash;
        if let Some(rx) = &t.rx {
            match rx.try_recv() {
                Ok(r) => {
                    t.list = Some(r.map_err(|e| e.msg));
                    t.rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => {
                    t.list = Some(Err(lost()));
                    t.rx = None;
                }
            }
        }
        let Some((id, rx)) = &t.restoring else { return };
        let id = *id;
        let got = match rx.try_recv() {
            Ok(r) => r.map_err(|e| e.msg),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(lost()),
        };
        t.restoring = None;
        match got {
            Ok(page) => {
                if self.insert_restored_copy(page) {
                    if let Some(Ok(list)) = &mut self.st.sync_st.shared_trash.list {
                        list.retain(|p| p.id != id);
                    }
                }
            }
            Err(e) => self.st.warn(tf!("The page couldn't be brought back from the shared copy's trash: {e}", e = e)),
        }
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
                            RichText::new(tf!("{n} paragraph(s), stroke(s) or page title(s) changed on two devices at once are kept twice on their page (the other title as a heading at the bottom, on a flashcard deck as a card at the end); the next sync settles them.", n = r.kept_both))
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

            // pages the clean-up moved to the shared copy's trash
            ui.separator();
            shared_trash_ui(st, ui, &mut ask, busy);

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

/// A row of the shared trash list: a title and a date, and a finger's worth.
const TRASH_ROW_H: f32 = 46.0;
/// Rows in view before the list scrolls.
const TRASH_ROWS_SHOWN: usize = 6;

/// Sync health › Pages in the shared copy's trash: what the clean-up moved out of the way (deleted
/// for good by a later clean-up), each with a Restore that brings it back as a copy.
fn shared_trash_ui(st: &SyncState, ui: &mut egui::Ui, ask: &mut HealthAsk, busy: bool) {
    shared_trash_list(&st.shared_trash, st.settings.on(), ui, ask, busy);
}

fn shared_trash_list(t: &SharedTrash, sync_on: bool, ui: &mut egui::Ui, ask: &mut HealthAsk, busy: bool) {
    let weak = ui.visuals().weak_text_color();
    if t.busy() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    let can = !busy && !t.busy() && sync_on;
    ui.label(RichText::new(tr("Pages in the shared copy's trash")).strong());
    ui.label(
        RichText::new(tr("The clean-up first moves pages no device uses any more to the shared copy's trash, and a later clean-up deletes them for good. Until then you can bring one back as a copy."))
            .size(11.5)
            .color(weak),
    );
    if t.rx.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(tr("Looking in the shared copy's trash…")).size(12.0).color(weak));
        });
        return;
    }
    match &t.list {
        None => {
            if ui.add_enabled(can, egui::Button::new(ti(icons::TRASH, "Show pages in the trash"))).clicked() {
                ask.trash_list = true;
            }
        }
        Some(Err(e)) => {
            ui.label(RichText::new(tfi!(icons::WARNING, "The shared copy's trash couldn't be read: {e}", e = e)).size(12.0).color(warn_color(ui)));
            if ui.add_enabled(can, egui::Button::new(tr("Try again"))).clicked() {
                ask.trash_list = true;
            }
        }
        Some(Ok(list)) => {
            if list.is_empty() {
                ui.label(RichText::new(tr("The shared copy's trash is empty.")).color(weak));
            }
            if list.len() > TRASH_ROWS_SHOWN {
                ui.label(RichText::new(tf!("{n} pages: scroll the list to see them all.", n = list.len())).size(12.0).color(weak));
            }
            // every page can be reached however many a bulk clean-up moved there (rows are laid
            // out only when in view)
            let mut row = |ui: &mut egui::Ui, p: &TrashedPage| {
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), TRASH_ROW_H), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.set_min_height(TRASH_ROW_H);
                    if t.restoring.as_ref().is_some_and(|(id, _)| *id == p.id) {
                        ui.add(egui::Spinner::new().size(18.0));
                    } else if ui.add_enabled(can, egui::Button::new(tr("Restore"))).on_hover_text(tr("Bring it back as a new page “… (restored)”")).clicked()
                    {
                        ask.trash_restore = Some(p.id);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.vertical(|ui| {
                            let title = p.title.as_deref().unwrap_or(tr("A page that isn't on this device"));
                            ui.add(egui::Label::new(title).truncate());
                            if let Some(made) = p.made {
                                // without the weekday: "December 3, 2026", "3. Dezember 2026"
                                let d = crate::chrome::format_date(made, false);
                                let d = d.split_once(", ").map_or(d.as_str(), |(_, x)| x);
                                ui.label(RichText::new(tf!("Made {date}", date = d)).size(11.0).color(weak));
                            }
                        });
                    });
                });
            };
            let list_h = (TRASH_ROWS_SHOWN as f32 + 0.5) * (TRASH_ROW_H + ui.spacing().item_spacing.y);
            egui::ScrollArea::vertical()
                .id_salt("shared-trash-list")
                .max_height(list_h)
                // inside the Settings page's own scrolling the room below is unbounded: keep the rows in view
                .min_scrolled_height(list_h)
                .auto_shrink([false, true])
                .show_rows(ui, TRASH_ROW_H, list.len(), |ui, rows| {
                    for p in &list[rows] {
                        row(ui, p);
                    }
                });
            if ui.add_enabled(can, egui::Button::new(tr("Look again"))).clicked() {
                ask.trash_list = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of the shared trash list on its own: what it asked for, and every labelled node.
    fn frame(ctx: &egui::Context, t: &SharedTrash, time: f64, events: Vec<egui::Event>, asked: &mut Option<u64>) -> Vec<(String, egui::Rect)> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 800.0))),
            time: Some(time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let mut ask = HealthAsk::default();
            shared_trash_list(t, true, ui, &mut ask, false);
            if ask.trash_restore.is_some() {
                *asked = ask.trash_restore;
            }
        });
        out.textures_delta.clear();
        let Some(u) = out.platform_output.accesskit_update else { return vec![] };
        u.nodes
            .into_iter()
            .filter_map(|(_, n)| {
                let text = n.label().or(n.value())?.to_string();
                let b = n.bounds()?;
                Some((text, egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
            })
            .collect()
    }

    #[test]
    fn every_page_in_a_long_shared_trash_can_be_restored() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::i18n::set("en");
        let n = 26;
        let t = SharedTrash {
            list: Some(Ok((1..=n).map(|i| TrashedPage { id: i, title: Some(format!("Page {i}")), made: None }).collect())),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let (mut time, mut asked) = (0.0, None);
        let mut step = |events: Vec<egui::Event>, asked: &mut Option<u64>| {
            time += 1.0 / 60.0;
            frame(&ctx, &t, time, events, asked)
        };
        let mut nodes = step(vec![], &mut asked);
        nodes = if nodes.is_empty() { step(vec![], &mut asked) } else { nodes };
        assert!(nodes.iter().any(|(l, _)| l == "26 pages: scroll the list to see them all."), "the count says there are more than in view");
        assert!(nodes.iter().any(|(l, _)| l == "Page 1") && !nodes.iter().any(|(l, _)| l == "Page 26"), "only the rows in view are laid out");
        // scroll the list itself (not a page around it) to its end, like a finger would
        let over = nodes.iter().find(|(l, _)| l == "Page 2").expect("the second row").1.center();
        for _ in 0..40 {
            step(
                vec![
                    egui::Event::PointerMoved(over),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -200.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut asked,
            );
        }
        for _ in 0..60 {
            nodes = step(vec![], &mut asked);
        }
        let last = nodes.iter().find(|(l, _)| l == "Page 26").map(|(_, r)| *r).expect("the 26th page is reachable");
        let restore = nodes
            .iter()
            .filter(|(l, _)| l == "Restore")
            .map(|(_, r)| *r)
            .min_by(|a, b| (a.center().y - last.center().y).abs().total_cmp(&(b.center().y - last.center().y).abs()))
            .expect("its Restore button");
        assert!((restore.center().y - last.center().y).abs() < TRASH_ROW_H / 2.0, "the button is on the 26th page's row: {restore:?} vs {last:?}");
        let p = restore.center();
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        step(vec![egui::Event::PointerMoved(p)], &mut asked);
        step(vec![button(true)], &mut asked);
        step(vec![button(false)], &mut asked);
        assert_eq!(asked, Some(n), "the 26th page is asked back");
    }
}
