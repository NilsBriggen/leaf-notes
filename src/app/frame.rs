//! The eframe frame loop: drawing every panel, and the exit hook.
use crate::*;

impl eframe::App for NotesApp {
    /// Fingers are hidden from egui while a stylus is down, so a second contact can't cut the stroke.
    /// Android: what the soft keyboard did (typed, composed, deleted, pasted) then joins the events of this frame.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Palm rejection by pen state (stylus.rs): while the pen is on (or just left) the screen, finger touches never
        // reach the app, so a resting hand can neither pan the page nor start a pinch with the pen as its second finger.
        {
            let now = raw_input.time.unwrap_or(0.0);
            let mut cancel = vec![];
            let stylus = &mut self.st.canvas.stylus;
            raw_input.events.retain(|e| match e {
                egui::Event::Touch { id, pos, force, phase, .. } => {
                    let (tip, _) = stylus::decode(*force);
                    stylus.touch(id.0, *pos, tip, *phase, now, &mut cancel) == stylus::Verdict::Keep
                }
                _ => true,
            });
            for (id, pos) in cancel {
                raw_input.events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(0),
                    id: egui::TouchId(id),
                    phase: egui::TouchPhase::Cancel,
                    pos,
                    force: None,
                });
            }
        }
        self.st.canvas.pointers.filter(raw_input);
        #[cfg(not(target_os = "android"))]
        let _ = ctx;
        #[cfg(target_os = "android")]
        {
            droid::ime_attach(ctx);
            if insets::current().is_none() {
                droid::insets_pull();
            } // before the first push, ask once
            if self.kb.shown() && raw_input.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. })) {
                // a tap moves the cursor: the word the keyboard was composing stays as it is, the next one starts afresh
                raw_input.events.extend(self.ime.finish_composition());
                droid::ime_moved();
            }
            if droid::ime_pending() {
                let msgs = ime::parse(&droid::ime_take());
                raw_input.events.extend(self.ime.events(msgs));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.st.canvas.frame_force = None;
        self.st.canvas.typing_at_start = self.st.nav.touch_ui && ctx.egui_wants_keyboard_input();
        self.st.canvas.tilt = None;
        if let Some(t) = self.st.canvas.stylus.take_restore() {
            self.st.canvas.tool = t;
        }
        let mut tap = 0;
        // palm rejection: the winit patch reads these on every touch (Android only; the undo tap below also checks)
        #[cfg(target_os = "android")]
        winit::platform::android::set_palm_guard(self.st.p.palm_grace_ms, self.st.canvas.tool != Tool::Type || self.st.p.pen_detect);
        let grace = self.st.p.palm_grace_ms as f64 / 1000.0;
        // A finger tap undoes only when it lands on the page itself: nothing open on top, no field being typed in.
        let page_rect = self.st.canvas.rect.take();
        let tap_blocked = !self.st.modals.is_empty() || self.st.canvas.editing.is_some() || ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(&ctx);
        let tap_on = self.st.p.tap_undo;
        // the toolbar floats over the page: a tap on it is not a tap on the page
        let toolbar = self.toolbar_rect(&ctx);
        let mut radial_at: Option<Pos2> = None;
        ctx.input(|i| {
            let touched = i.events.iter().any(|e| matches!(e, egui::Event::Touch { .. }));
            for e in &i.events {
                match e {
                    egui::Event::Touch { force: None, phase, id, pos, .. } => {
                        let (cs, now) = (&mut self.st.canvas, i.time);
                        if *phase == egui::TouchPhase::Start {
                            if cs.taps.idle() {
                                cs.gesture_pts.clear();
                                cs.gesture_ok = true;
                            }
                            cs.gesture_ok &= tap_on
                                && !tap_blocked
                                && page_rect.is_some_and(|r| r.contains(*pos))
                                && !toolbar.is_some_and(|r| r.contains(*pos))
                                && now - cs.last_pen_at > grace;
                            cs.gesture_pts.push(*pos);
                            cs.gesture_last_down = now;
                        }
                        // a tap that follows the pen closely is the hand resting, not an undo
                        if let Some(n) = cs.taps.touch(id.0, *pos, *phase, now) {
                            if now - cs.last_pen_at > grace
                                && cs.gesture_ok
                                && !tap_blocked
                                && tap_on
                                && tap_gesture_ok(cs.taps.began(), cs.gesture_last_down, &cs.gesture_pts)
                            {
                                tap = n;
                            }
                        }
                        if *phase == egui::TouchPhase::Start {
                            // a finger never proves a stylus exists: pen_detect comes from stylus events only
                            self.st.canvas.input = Input::Finger;
                        }
                    }
                    egui::Event::Touch { force, phase, pos, .. } => {
                        let (tip, pressure) = stylus::decode(*force);
                        // a quick, still tap with the barrel button held opens the radial quick palette there
                        match phase {
                            egui::TouchPhase::Start if tip == stylus::Tip::Barrel => self.st.canvas.barrel.press(i.time, *pos),
                            egui::TouchPhase::Start => self.st.canvas.barrel.cancel(),
                            egui::TouchPhase::Move => self.st.canvas.barrel.moved(*pos),
                            egui::TouchPhase::End => {
                                if let Some(at) = self.st.canvas.barrel.lift(i.time, *pos) {
                                    radial_at = Some(at);
                                }
                            }
                            egui::TouchPhase::Cancel => self.st.canvas.barrel.cancel(),
                        }
                        if let Some(f) = pressure {
                            self.st.canvas.force = Some(f);
                            self.st.canvas.frame_force = Some(f);
                            self.st.canvas.tilt = stylus::pen_tilt();
                            self.st.canvas.last_pen_at = i.time;
                        }
                        if *phase == egui::TouchPhase::Start && self.st.canvas.stylus.begin(tip, self.st.canvas.tool) {
                            self.st.canvas.tool = Tool::Eraser;
                        }
                        if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                            self.st.canvas.stylus.lifted();
                        }
                        if *phase == egui::TouchPhase::Start {
                            self.st.canvas.input = Input::Pen;
                            if !self.st.p.pen_detect {
                                self.st.p.pen_detect = true;
                                self.st.dirty = true;
                            }
                        }
                    }
                    egui::Event::PointerButton { pressed: true, .. } if !touched && i.time - self.st.canvas.last_pen_at > 0.25 => {
                        self.st.canvas.input = Input::Mouse;
                    }
                    egui::Event::WindowFocused(false) => {
                        self.st.canvas.taps.reset();
                        self.st.canvas.stylus.reset();
                    }
                    _ => {}
                }
            }
        });
        if let Some(at) = radial_at {
            self.open_radial(&ctx, at);
        }
        if let Some(act) = canvas::gestures::action(tap) {
            let redo = act == canvas::gestures::TapAction::Redo;
            self.st.canvas.current = None;
            if self.undo(redo) {
                self.st.say(if redo { "Redone (three-finger tap)." } else { "Undone (two-finger tap)." });
                self.st.canvas.tap_undone = Some((now_f(), redo));
            }
        }
        if self.st.p.follow_system {
            if let Some(t) = ctx.system_theme() {
                let dark = t == egui::Theme::Dark;
                if dark != self.st.p.dark {
                    self.st.p.dark = dark;
                    apply_prefs(&ctx, &self.st.p);
                }
            }
        }
        for img in
            ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::PasteImage(img) = e { Some(img.clone()) } else { None }).collect::<Vec<_>>())
        {
            let file = format!("{}.png", new_id());
            let dir = data_dir().join("files");
            let pic = image::RgbaImage::from_raw(img.size[0] as u32, img.size[1] as u32, img.as_raw().to_vec()).map(image::DynamicImage::ImageRgba8).map(|p| {
                if p.width().max(p.height()) > 2400 {
                    p.resize(2400, 2400, image::imageops::FilterType::Triangle)
                } else {
                    p
                }
            });
            let r = std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|_| pic.ok_or_else(|| "not a picture".to_string())?.save(dir.join(format!(".{file}"))).map_err(|e| e.to_string()))
                .and_then(|_| {
                    let part = dir.join(format!(".{file}"));
                    storage::set_private_perms(&part);
                    std::fs::rename(part, dir.join(&file)).map_err(|e| e.to_string())
                });
            match r {
                Ok(()) => {
                    self.insert(Kind::Image { file });
                    self.st.canvas.editing = None;
                    self.st.say("Pasted the picture onto the page.");
                }
                Err(e) => self.st.warn(tf!("Couldn't paste the picture: {e}", e = e)),
            }
        }
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            let p = f.path().to_path_buf();
            if p.as_os_str().is_empty() {
                continue;
            }
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
                self.st.modals.push(ActiveModal::DropPdf { path: p });
            } else {
                self.insert_file(&p, Ins::Printout);
            }
        }
        // Unattended idle auto-relock: pauses while recording; schedules wakeup even when unattended.
        let after = self.st.p.lock_after_min as f64 * 60.0;
        let user_active = ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving()) || self.st.audio.recorder.is_some();
        if !self.st.locks.keys.is_empty() && after > 0.0 {
            let idle = now_f() - self.st.locks.last_input;
            if idle > after && self.st.audio.recorder.is_none() {
                self.relock_all();
                self.st.say("Locked sections were closed again after a while without use.");
            } else {
                let left = (after - idle).max(1.0);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.min(30.0)));
            }
        }
        if user_active {
            self.st.locks.last_input = now_f();
        }
        // fingerprint unlock: what the key store answered, the button pressed last frame, and whether the
        // section on screen offers it (asked once per frame; the Android side remembers the answer)
        self.poll_bio();
        if std::mem::take(&mut self.st.locks.bio_go) {
            let id = self.section().id;
            self.start_bio_unlock(id);
        }
        let here = self.section().id;
        self.st.locks.bio_here = self.section().sealed() && self.bio_can_unlock(here);
        if std::mem::take(&mut self.st.theme_dirty) {
            apply_theme(&ctx, self.st.p.dark);
        }
        if !self.st.opened_args {
            self.st.opened_args = true;
            for f in OPEN_AT_START.get().cloned().unwrap_or_default() {
                match f.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref() {
                    Some("md" | "markdown" | "txt") => self.import_markdown(vec![f]),
                    Some("pdf") => self.st.modals.push(ActiveModal::DropPdf { path: f }),
                    _ => self.insert_file(&f, Ins::Printout),
                }
            }
        }
        self.handle_keys(&ctx);
        self.poll_ai(&ctx);
        self.poll_bg(&ctx);
        self.poll_locks(&ctx);
        if let Some(worker) = &self.st.save_worker {
            if let Some(t) = worker.poll_backup_done() {
                self.st.p.last_backup = t;
            }
            if let Some(e) = worker.poll_error() {
                self.st.warn(tf!("Could not save: {e}", e = e));
                self.st.dirty = true;
            }
        }
        self.clamp();

        // Android: the system tells us (LeafActivity pushes every change of the window insets and wakes the app), so the
        // frame after the keyboard opens, or a bar changes, already lays out with the new numbers: nothing is polled.
        #[cfg(target_os = "android")]
        if let Some(i) = insets::current() {
            let l = i.layout(ctx.pixels_per_point());
            (self.st.bars, self.st.kb) = (l.bars, l.kb);
            // the bars are drawn by us now: dark icons on a light page, light ones on a dark page
            let light = !ui.visuals().dark_mode;
            if self.bars_light != Some(light) {
                self.bars_light = Some(light);
                droid::bars_light(light);
            }
            // writing mode: the system bars go too (a swipe from the edge shows them for a moment)
            if self.immersive != Some(self.st.p.writing_mode) {
                self.immersive = Some(self.st.p.writing_mode);
                droid::immersive(self.st.p.writing_mode);
            }
        }
        let [top, bottom, left, right] = self.st.bars;
        let blank = egui::Frame::new().fill(ui.visuals().panel_fill);
        if top > 0.0 {
            egui::Panel::top("bar-top").exact_size(top).resizable(false).show_separator_line(false).frame(blank).show(ui, |_| {});
        }
        if bottom > 0.0 {
            egui::Panel::bottom("bar-bottom").exact_size(bottom).resizable(false).show_separator_line(false).frame(blank).show(ui, |_| {});
        }
        if left > 0.0 {
            egui::Panel::left("bar-left").exact_size(left).resizable(false).show_separator_line(false).frame(blank).show(ui, |_| {});
        }
        if right > 0.0 {
            egui::Panel::right("bar-right").exact_size(right).resizable(false).show_separator_line(false).frame(blank).show(ui, |_| {});
        }

        let narrow = ctx.content_rect().width() < 1000.0;
        if narrow != self.st.nav.narrow {
            self.st.nav.narrow = narrow;
            self.st.p.rail_collapsed = narrow;
            if self.st.p.writing_mode {
                // the panels stay hidden; what comes back when writing mode ends follows the new width
                if self.st.nav.wm_saved.is_some() {
                    self.st.nav.wm_saved = Some((!narrow, false));
                }
            } else {
                self.st.p.show_nav = !narrow;
                if narrow {
                    self.st.p.show_ai = false;
                }
            }
        }
        let short = ctx.content_rect().height() < 520.0;
        if short != self.st.nav.short {
            self.st.nav.short = short;
            // compact chrome keeps the toolbar folded by itself; a keyboard opening and closing must not toggle it
            if !self.st.nav.compact {
                self.st.p.ribbon_open = !short;
            }
        }
        let touch = cfg!(target_os = "android") || matches!(self.st.canvas.input, Input::Finger | Input::Pen);
        // Defer touch_ui layout spacing shift while an active stroke is in flight so coordinates don't jump mid-stroke.
        if touch != self.st.nav.touch_ui && self.st.canvas.current.is_none() {
            self.st.nav.touch_ui = touch;
            ctx.all_styles_mut(|s| {
                s.spacing.interact_size = if touch { Vec2::splat(TOUCH_MIN) } else { Vec2::new(40.0, 26.0) };
                s.spacing.button_padding = if touch { Vec2::new(14.0, 8.0) } else { Vec2::new(10.0, 5.0) };
                s.spacing.item_spacing = if touch { Vec2::new(10.0, 8.0) } else { Vec2::new(8.0, 6.0) };
                // a panel edge is a 6 dp line: a finger needs a wider grab zone around it
                s.interaction.resize_grab_radius_side = if touch { TOUCH_MIN / 2.0 } else { 3.0 };
                s.interaction.resize_grab_radius_corner = if touch { TOUCH_MIN / 2.0 } else { 10.0 };
            });
        }
        crate::touch::set(self.st.nav.touch_ui);
        let (w, h) = (ctx.content_rect().width(), ctx.content_rect().height());
        // A phone (or a phone-sized window on a touch screen) keeps the one-row compact chrome; every bigger screen gets
        // the capsule layout: two bars over the notebooks, the page list and the paper.
        let phone_size = w < PHONE_W || h < PHONE_LAND_H;
        self.st.nav.compact = self.st.p.compact_chrome && (self.st.nav.touch_ui || h < 520.0) && phone_size;
        self.st.nav.phone = self.st.nav.compact;
        // a phone-sized window with the compact layout turned off keeps the full desktop one
        self.st.nav.v2 = !phone_size;
        // Compact chrome starts with the toolbar folded away (a handle brings it back); leaving it restores the desktop choice.
        if self.st.nav.compact != self.st.nav.was_compact {
            self.st.nav.was_compact = self.st.nav.compact;
            self.st.nav.ribbon_sheet = false;
            if self.st.nav.compact {
                self.st.nav.desktop_ribbon = self.st.p.ribbon_open;
                self.st.p.ribbon_open = false;
            } else {
                self.st.p.ribbon_open = self.st.nav.desktop_ribbon;
            }
        }
        self.st.index.tick(&self.store, data_dir().join("files"), self.st.persist, now_f());
        #[cfg(target_os = "android")]
        self.take_incoming();
        #[cfg(target_os = "android")]
        {
            self.st.canvas.typing_kb = self.st.canvas.editing.is_some() && self.st.kb > 0.0;
        }
        self.writing_step();
        self.writing_auto(&ctx);
        if self.st.p.writing_mode {
            // no bars; only the messages that need you float over the page
            self.toasts(ui);
        } else if self.st.nav.v2 {
            chrome::backdrop(ui);
            self.capsules(ui);
            // no status bar: messages and running jobs float as a pill over the bottom of the page
            self.toasts(ui);
        } else {
            chrome::backdrop(ui);
            self.title_bar(ui);
            // a touch layout's toolbar floats over the page (below), so folding it never moves the page
            if !self.st.nav.compact {
                self.ribbon(ui);
            }
            self.status_bar(ui);
        }
        // the capsule layout lays the assistant out first, so the panes see the room it leaves (and fold the
        // notebooks into the page list's title rather than squeeze the paper)
        let ai_first = self.st.nav.v2 && self.st.p.show_ai && !self.st.p.writing_mode;
        if ai_first {
            self.ai_pane(ui);
        }
        if self.st.p.show_nav && !self.st.p.writing_mode {
            if self.st.nav.v2 {
                self.panes(ui);
            } else {
                self.nav(ui);
            }
        }
        if self.st.p.show_ai && !self.st.p.writing_mode && !ai_first {
            self.ai_pane(ui);
        }
        self.clamp();
        let (nb, sec, pg) = (self.nb, self.sec, self.pg);
        let crumb = format!("{}  ·  {}", self.store.notebooks[nb].name, self.store.notebooks[nb].sections[sec].name);
        let mut page_action = None;
        let mut split_act: Option<canvas::split::SplitAction> = None;

        // Recompute derived library stats only when dirty, on page change, or once a minute (for newly due cards).
        let here_id = self.store.notebooks[nb].sections[sec].pages[pg].id;
        if self.st.cache.derived_dirty || self.st.cache.backlinks_for != here_id || now_f() - self.st.cache.derived_at > 60.0 {
            self.st.cache.derived_dirty = false;
            self.st.cache.derived_at = now_f();
            self.st.cache.backlinks_for = here_id;
            self.st.cache.due_now = self.due_cards().len();
            self.st.cache.open_tasks_n = self.open_tasks().len();
            self.st.cache.conflict_pair = self.conflict_pair();
            let here = self.store.notebooks[nb].sections[sec].pages[pg].title.clone();
            let all = || self.store.notebooks.iter().flat_map(|n| n.sections.iter()).flat_map(|s| s.pages.iter());
            rich::set_known_titles(all().map(|p| p.title.trim().to_lowercase()).filter(|t| !t.is_empty()).collect());
            self.st.cache.page_titles = all().filter(|p| p.id != here_id).map(|p| p.title.clone()).filter(|t| !t.trim().is_empty()).collect();
            let rows = chrome::backlinks::backlinks(&self.store, (nb, sec, pg), &here);
            self.st.cache.backlinks = rows.iter().map(|l| (l.title.clone(), l.at)).collect();
            self.st.cache.backlink_rows = rows;
        }
        let backlinks = self.st.cache.backlinks.clone();
        let fav = self.st.p.favorites.contains(&here_id);
        let conflict = self.st.cache.conflict_pair;
        // Keep Nav and AI mutually exclusive on narrower windows so sidebars never crush the canvas.
        if ctx.content_rect().width() < 760.0 && self.st.p.show_nav && self.st.p.show_ai {
            self.st.p.show_ai = false;
        }
        // On phones / narrow drawers, when a full-width drawer (Nav or AI) is open, skip CentralPanel so no sliver renders.
        let phone_covered = ctx.content_rect().width() < DRAWER_COVER_W && (self.st.p.show_nav || self.st.p.show_ai);
        let page_area = ui.available_rect_before_wrap();
        let handle_gap = if phone_covered || (self.st.nav.v2 && !self.st.p.writing_mode) { 0.0 } else { self.ribbon_handle_gap() };
        let v2 = self.st.nav.v2 && !self.st.p.writing_mode;
        // the capsule layout: the paper keeps the gutters of the panes and stops 22 dp above the bottom edge
        let v2_bottom = if self.st.p.toolbar_bottom { 0.0 } else { chrome::capsules::BOTTOM_CLEAR };
        let central_frame = if v2 {
            let g = chrome::capsules::GUTTER as i8;
            egui::Frame::NONE.inner_margin(egui::Margin { left: g, right: g, top: 0, bottom: v2_bottom as i8 })
        } else {
            egui::Frame::NONE
        };
        // what floats over the paper stays on the paper
        let paper_area = if v2 {
            let g = chrome::capsules::GUTTER;
            egui::Rect::from_min_max(page_area.min + Vec2::new(g, 0.0), page_area.max - Vec2::new(g, v2_bottom))
        } else {
            page_area
        };
        let central = egui::CentralPanel::default().frame(central_frame).show(ui, |ui| {
            if phone_covered {
                return;
            }
            ui.add_space(handle_gap);
            if !self.st.persist && self.screenshot.is_none() {
                let dark = ui.visuals().dark_mode;
                let bg = if dark { Color32::from_rgb(72, 34, 28) } else { Color32::from_rgb(254, 226, 226) };
                let fg = if dark { Color32::from_rgb(254, 202, 202) } else { Color32::from_rgb(153, 27, 27) };
                egui::Frame::new().fill(bg).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 7)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(egui::RichText::new(ti(icons::WARNING, "Read-only mode — changes won't be saved.")).color(fg).strong());
                });
                ui.add_space(4.0);
            }
            if let Some((orig, copy)) = conflict {
                if NotesApp::conflict_banner(ui) {
                    self.st.modals.push(ActiveModal::Compare { orig, copy });
                }
            }
            // split view: the page in front on the left, the second page on the right
            let split_room = ui.available_width() >= canvas::split::MIN_SPLIT_W && v2 && !phone_covered && self.st.canvas.capture.is_none();
            let other_at = self.st.p.split_with.filter(|id| *id != here_id && split_room).and_then(|id| {
                self.store.notebooks.iter().enumerate().find_map(|(a, n)| {
                    n.sections.iter().enumerate().find_map(|(b, s)| s.pages.iter().position(|p| p.id == id && !s.sealed()).map(|c| (a, b, c)))
                })
            });
            let page = &mut self.store.notebooks[nb].sections[sec].pages[pg];
            let Some(at) = other_at else {
                page_action = canvas::page_view(ui, page, &mut self.st, &crumb, &backlinks, fav, &self.store.study);
                return;
            };
            let full = ui.available_rect_before_wrap();
            let ratio = self.st.p.split_ratio;
            let (left, div, right) = canvas::split::split_rects(full, ratio);
            let mut lu = ui.new_child(egui::UiBuilder::new().max_rect(left).id_salt("split-front"));
            page_action = canvas::page_view(&mut lu, page, &mut self.st, &crumb, &backlinks, fav, &self.store.study);
            if let Some(r) = canvas::split::divider(ui, div, full, ratio) {
                self.st.p.split_ratio = r;
                self.st.dirty = true;
            }
            let choices = self.split_choices();
            let mut ru = ui.new_child(egui::UiBuilder::new().max_rect(right).id_salt("split-beside"));
            let other = &self.store.notebooks[at.0].sections[at.1].pages[at.2];
            split_act = canvas::split::split_pane(&mut ru, other, &mut self.st, &choices, ratio);
            ui.advance_cursor_after_rect(full);
        });
        match split_act {
            Some(canvas::split::SplitAction::Close) => {
                self.st.p.split_with = None;
                self.st.dirty = true;
            }
            Some(canvas::split::SplitAction::Swap) => self.swap_split(),
            Some(canvas::split::SplitAction::Show(id)) => self.show_beside(id),
            Some(canvas::split::SplitAction::Ratio(r)) => {
                self.st.p.split_ratio = r;
                self.st.dirty = true;
            }
            None => {}
        }
        // a note dragged out of the second page: under the finger until it is let go of over the page in front
        if let Some(sn) = self.st.canvas.snippet.clone() {
            let (pos, down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
            match (pos, down) {
                (Some(p), true) => {
                    canvas::split::paint_ghost(&ctx, &sn, p);
                    ctx.request_repaint();
                }
                (Some(p), false) => {
                    self.st.canvas.snippet = None;
                    self.drop_snippet(sn, p);
                }
                (None, _) => self.st.canvas.snippet = None,
            }
        }
        self.radial_palette(&ctx);
        // the capsule layout carries the pen tools in its bar: no floating toolbar over the paper
        if !phone_covered && !v2 && !self.st.canvas.typing_kb && self.st.canvas.capture.is_none() && self.st.modals.is_empty() {
            self.st.canvas.dock.paper_now = self.page().paper;
            chrome::ink_dock::show(&ctx, &mut self.st, central.response.rect);
        }
        if let Some(p) = self.st.canvas.dock.paper_pick.take() {
            self.set_paper(p);
        }
        if std::mem::take(&mut self.st.canvas.dock.delete) {
            self.delete_selected_ink();
        }
        if phone_covered || v2 {
            self.st.nav.ribbon_sheet = false;
        } else {
            self.ribbon_float(&ctx, page_area);
            self.ribbon_handle(&ctx, page_area);
        }
        // touch, capsule layout and writing mode: the lecture audio is a small pill over the page (the old desktop layout has its bar under the title)
        let pills = (self.st.nav.compact || self.st.nav.v2 || self.st.p.writing_mode) && !phone_covered;
        if pills {
            // the pill floats over the page in front, above the replay strip
            let mut pill_area = paper_area;
            pill_area.max.y -= self.st.canvas.strip_h;
            if self.st.p.split_with.is_some() && v2 && pill_area.width() >= canvas::split::MIN_SPLIT_W {
                pill_area.max.x = canvas::split::split_rects(pill_area, self.st.p.split_ratio).0.right();
            }
            let page = &mut self.store.notebooks[nb].sections[sec].pages[pg];
            if let Some(id) = canvas::audio_pill(&ctx, pill_area, page, &mut self.st) {
                if let Some((a, b, c)) = self.locate(id) {
                    self.go_to(a, b, c);
                }
            }
            // writing mode hides the title bar's recording timer, so a running recording is a red pill instead
            let rec = canvas::recording_pill(&ctx, page_area, &mut self.st);
            if rec.mark {
                self.mark_moment();
            }
            if rec.stop {
                self.st.audio.rec_toggle = true;
            }
        } else {
            self.st.audio.pill_lift = 0.0;
        }
        self.writing_handle(&ctx, page_area);
        if let Some(t) = self.st.canvas.open_link.take() {
            self.open_title(&t);
        }
        self.ribbon_autohide(&ctx);
        if let Some((f, b)) = self.st.canvas.make_card.take() {
            self.add_card(f, b);
        }
        if let Some(id) = self.st.jobs.transcribe_req.take() {
            self.start_transcribe(id);
        }
        if self.st.canvas.capture.as_ref().is_some_and(|c| c.page != self.store.notebooks[nb].sections[sec].pages[pg].id) {
            self.cancel_capture("PDF export cancelled because the page changed.");
        }
        if std::mem::take(&mut self.st.audio.rec_toggle) {
            self.toggle_record();
        }
        if let Some(e) = self.st.audio.recorder.as_ref().and_then(|(r, ..)| r.error.lock().ok().and_then(|mut g| g.take())) {
            self.st.warn(tf!("The microphone reported a problem ({e}). The recording may have gaps.", e = e));
        }
        if let Some(since) = self.st.audio.mic_wait {
            if audio::mic_granted() {
                self.st.audio.mic_wait = None;
                self.toggle_record();
            } else if now_f() - since > 60.0 {
                self.st.audio.mic_wait = None;
                self.st.warn("The microphone wasn't allowed. You can allow it for Leaf Notes in your phone's settings.");
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(300));
            }
        }
        if self.st.audio.recorder.is_some() || self.st.audio.player.as_ref().is_some_and(|p| p.playing()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        if self.st.canvas.capture.as_ref().is_some_and(|c| c.done()) {
            let c = self.st.canvas.capture.take().unwrap_or_else(|| unreachable!("checked above"));
            (self.st.p.show_nav, self.st.p.show_ai, self.st.p.ribbon_open) = c.keep;
            if let Some(v) = c.view {
                self.st.canvas.views.insert(c.page, v);
            }
            match c.scale {
                Some(s) => {
                    self.st.canvas.scales.insert(c.page, s);
                }
                None => {
                    self.st.canvas.scales.remove(&c.page);
                }
            }
            let (tx, rx) = channel();
            bg(jobs::Lane::Compute, jobs::Priority::Normal, move |_| {
                let r = export::write_image_pdf_tiles(&c.title, &c.tiles, &c.path).map(|n| {
                    shared(&c.path);
                    tf!("Exported {n} PDF page(s) to {out}", n = n, out = where_saved(&c.path))
                });
                let _ = tx.send(r);
            });
            self.st.jobs.bg_jobs.push(BgJob { kind: BgJobKind::Note, rx });
        }
        let page_action = page_action.or_else(|| self.st.nav.page_action.take());
        match page_action {
            Some(canvas::PageAction::Export) => self.export_page(),
            Some(canvas::PageAction::Retitled(old)) => {
                let (id, new) = (self.page().id, std::mem::replace(&mut self.page().title, old));
                self.rename(id, new);
            }
            Some(canvas::PageAction::Copy) => {
                let md = self.page().plain_text();
                ctx.copy_text(md);
                self.st.say("Page copied as Markdown.");
            }
            Some(canvas::PageAction::Delete) => {
                let id = self.page().id;
                self.delete(id);
            }
            Some(canvas::PageAction::Duplicate) => self.duplicate_page(nb, sec, pg),
            Some(canvas::PageAction::History) => self.show_history(),
            Some(canvas::PageAction::Unlock(pw)) => {
                let id = self.section().id;
                self.start_unlock_section(id, pw);
            }
            Some(canvas::PageAction::Go(a, b, c)) => self.go_to(a, b, c),
            Some(canvas::PageAction::Nav(back)) => self.go_back(back),
            Some(canvas::PageAction::Study) => self.start_deck(),
            Some(canvas::PageAction::Pdf(whole)) => self.export_pdf(whole),
            Some(canvas::PageAction::PdfPicture) => self.export_pdf_picture(),
            Some(canvas::PageAction::Writing) => self.set_writing_mode(true),
            Some(canvas::PageAction::Beside(id)) => self.show_beside(id),
            Some(canvas::PageAction::StudyPack) => self.open_study_pack(),
            Some(canvas::PageAction::ToggleFav) => {
                let id = self.page().id;
                if fav {
                    self.st.p.favorites.retain(|f| *f != id);
                } else {
                    self.st.p.favorites.push(id);
                }
                self.st.dirty = true;
            }
            None => {}
        }
        self.dialogs(&ctx);

        if self.st.nav.commit_rename {
            self.st.nav.commit_rename = false;
            if let Some((_, id, name)) = self.st.nav.rename.take() {
                if !name.trim().is_empty() {
                    self.rename(id, name.trim().to_string());
                    self.st.dirty = true;
                }
            }
        }

        let now_t = ctx.input(|i| i.time);
        let dt = ((now_t - self.st.prev_t).max(0.0) as f32).min(2.0);
        self.st.prev_t = now_t;
        self.st.since_save += dt;
        self.st.status_age += dt;
        if self.st.dirty && self.st.since_save > 1.5 {
            self.save_now();
        }
        // Android: onPause gives this frame as the last one before the app stops drawing, and the system may kill the
        // process any time after that. Write everything out now instead of waiting for the next timer.
        #[cfg(target_os = "android")]
        if winit::platform::android::in_background() {
            if !self.bg_flushed {
                self.bg_flushed = true;
                // Locked sections close before the save, so it writes (and the task switcher shows) only their sealed form.
                let closed = self.lock_for_background();
                let was_dirty = self.st.dirty;
                if self.st.persist {
                    if self.st.dirty {
                        self.st.full_save = true;
                        self.save_now();
                    }
                    if let Some(w) = &self.st.save_worker {
                        w.flush();
                    }
                }
                droid_log(&format!("paused: notes written (unsaved changes: {was_dirty}), locked sections closed: {closed}"));
            }
        } else {
            self.bg_flushed = false;
        }
        if self.st.dirty {
            ctx.request_repaint_after(std::time::Duration::from_millis(600));
        }
        if self.st.persist && self.st.sync_st.settings.on() {
            let since = now_f() - self.st.sync_st.at;
            // after a failure: the backed-off retry time; otherwise every 3 min, or soon after a change
            let due = match self.st.sync_st.retry_at {
                Some(t) => now_f() >= t,
                None => since > 180.0 || (self.st.sync_st.pending && since > 20.0),
            };
            if (self.st.sync_st.now || due) && !self.st.modals.has_sync_ask() && !self.st.dirty {
                self.start_sync(None);
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(if self.st.sync_st.rx.is_some() { 1 } else { 20 }));
        }
        if !self.st.modals.has_settings() && self.st.sync_st.at.is_infinite() {
            self.st.sync_st.at = now_f();
        }
        self.poll_sync();
        self.poll_transcribe();
        let t = ctx.input(|i| i.time);
        self.st.cache.poll_images(&ctx, t);
        if let Some(rx) = &self.st.jobs.update_rx {
            if let Ok(r) = rx.try_recv() {
                let manual = std::mem::take(&mut self.st.jobs.update_manual);
                match r {
                    Ok(Some(u)) => self.st.jobs.update = Some(u),
                    Ok(None) => {
                        self.st.jobs.update = None;
                        if manual {
                            self.st.say("Leaf Notes is up to date.");
                        }
                    }
                    Err(e) => {
                        if manual {
                            self.st.warn(e.to_string());
                        }
                    }
                }
                self.st.jobs.update_rx = None;
            }
        }
        if self.st.jobs.transcribe.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        if let Some((_, rx, _)) = &self.st.sync_st.google_rx {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(500)),
                r => {
                    self.st.sync_st.google_rx = None;
                    match r {
                        Ok(Ok((token, email))) => {
                            (self.st.sync_st.settings.via, self.st.sync_st.settings.google_token, self.st.sync_st.settings.google_email) =
                                (sync::Via::Google, token, email);
                            self.st.sync_st.err.clear();
                            self.st.sync_st.now = true;
                            self.st.dirty = true;
                            self.st.say("Signed in to Google Drive — syncing your notes.");
                        }
                        Ok(Err(e)) => self.st.sync_st.err = e,
                        Err(_) => {}
                    }
                }
            }
        }

        #[cfg(target_os = "android")]
        if self.android.is_some() {
            let wants = ctx.egui_wants_keyboard_input();
            let now = ctx.input(|i| i.time);
            // the keyboard follows focus changes (softkb.rs); whether it is up is what the system says, not a guess
            let focus = ctx.memory(|m| m.focused());
            let out = self.kb.step(softkb::Frame {
                now,
                wants,
                focus,
                // what the keyboard edits: an API key or password, or not. egui only reports that while the field is on screen.
                // A key or password box that is showing its text (the Show button) is still a secret to the keyboard.
                purpose: if focus.is_some_and(|f| fields::is_secret(&ctx, f)) {
                    Some(true)
                } else {
                    ctx.output(|o| o.ime.as_ref().map(|i| i.purpose == egui::IMEPurpose::Password))
                },
                tapped: softkb::tap_on_field(&ctx, focus),
                visible: insets::current().is_some_and(|i| i.ime_visible),
            });
            if out.forget {
                self.ime.forget();
            }
            if let Some((secret, restart)) = out.show {
                droid::ime_show(secret, restart);
            }
            if out.hide {
                droid::ime_hide();
            }
            match out.repaint {
                Some(s) if s <= 0.0 => ctx.request_repaint(),
                Some(s) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(s)),
                None => {}
            }
            let busy = self.st.dirty
                || self.st.audio.recorder.is_some()
                || self.st.audio.player.is_some()
                || self.st.canvas.capture.is_some()
                || self.st.jobs.ai_busy()
                || self.st.jobs.bg_busy()
                || self.st.sync_st.rx.is_some()
                || self.st.sync_st.google_rx.is_some()
                || self.st.focus.is_some()
                || self.st.audio.mic_wait.is_some()
                || self.st.index.busy()
                || self.st.jobs.transcribe.is_some()
                || now_f() - self.st.picking_since < 120.0;
            WAKE_FAST.store(busy, std::sync::atomic::Ordering::Relaxed);
            // One wake-up thread per activity: it ends when the activity does (ANDROID_ACTIVE false), and the next
            // activity of this process (a relaunch) starts its own. TICKER_GEN tells a stale thread to stop even if
            // the next activity set ANDROID_ACTIVE again before the old thread noticed.
            static TICKER_GEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            static WAKE_CTX: std::sync::Mutex<Option<egui::Context>> = std::sync::Mutex::new(None);
            if let Ok(mut c) = WAKE_CTX.lock() {
                if c.as_ref() != Some(&ctx) {
                    *c = Some(ctx.clone());
                }
            }
            if self.ticker_gen == 0 {
                let me = TICKER_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                self.ticker_gen = me;
                // lives as long as the activity: a service thread, not a pool job
                let _ = jobs::spawn_service("wake-ticker", move || {
                    let mut idle = 0u32;
                    let current = || ANDROID_ACTIVE.load(std::sync::atomic::Ordering::Acquire) && TICKER_GEN.load(std::sync::atomic::Ordering::Acquire) == me;
                    while current() {
                        let fast = WAKE_FAST.load(std::sync::atomic::Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(if fast { 400 } else { 2000 }));
                        if !current() {
                            break;
                        }
                        idle += 1;
                        if fast || idle >= 15 || droid::has_incoming() {
                            idle = 0;
                            if let Some(c) = WAKE_CTX.lock().ok().and_then(|c| c.clone()) {
                                c.request_repaint();
                            }
                        }
                    }
                });
            }
        }

        if let Some(path) = self.screenshot.clone() {
            self.frames += 1;
            SHOT_FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
            let t = ctx.input(|i| i.time);
            if (self.frames >= 120 || t >= 2.5) && !self.shot_requested {
                self.shot_requested = true;
                let done = self.shot_done.clone();
                ctx.request_screenshot(move |img| {
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if let Err(e) = image::save_buffer(&path, img.as_raw(), img.size[0] as u32, img.size[1] as u32, image::ColorType::Rgba8) {
                        eprintln!("screenshot failed: {e}");
                    }
                    done.store(true, std::sync::atomic::Ordering::SeqCst);
                });
            }
            if self.shot_done.load(std::sync::atomic::Ordering::SeqCst) || self.frames > 600 || t > 30.0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.st.audio.recorder.is_some() {
            self.toggle_record();
        }
        if self.st.canvas.capture.is_some() {
            self.cancel_capture("");
        }
        // Android: the activity's main thread is blocked in onDestroy until this returns, so only local writes here:
        // no waiting for a running sync and no final network sync (the next start syncs again).
        // If a background sync is already in flight, give it a brief window to finish cleanly so its merge & base aren't lost.
        // One that is still running after that is cancelled (it stops before its next file or page and commits nothing).
        #[cfg(not(target_os = "android"))]
        if self.st.sync_st.rx.is_some() {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while self.st.sync_st.rx.is_some() && std::time::Instant::now() < until {
                self.poll_sync();
                if self.st.sync_st.rx.is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
            }
            if self.st.sync_st.rx.is_some() {
                self.cancel_sync();
                let grace = std::time::Instant::now() + std::time::Duration::from_secs(1);
                while self.st.sync_st.rx.is_some() && std::time::Instant::now() < grace {
                    self.poll_sync();
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        let unsynced = self.st.sync_st.pending || self.st.dirty;
        self.st.full_save = true;
        self.save_now();
        if let Some(w) = &self.st.save_worker {
            w.flush();
        }
        self.st.index.flush_with(Some(&self.store), self.st.persist);
        #[cfg(not(target_os = "android"))]
        if self.st.persist && self.st.sync_st.settings.on() && self.st.sync_st.rx.is_none() && !self.st.modals.has_sync_ask() && unsynced {
            let sealed = self.sealed();
            if let Ok(sync::Outcome::Synced { store, base, .. }) =
                sync::run(&self.st.sync_st.settings, &data_dir(), sealed.as_ref().unwrap_or(&self.store), None, true)
            {
                self.store = self.reopen(store);
                self.st.full_save = true;
                self.save_now();
                if let Some(w) = &self.st.save_worker {
                    w.flush();
                }
                let had_err = self.st.save_worker.as_ref().and_then(|w| w.poll_error()).is_some();
                if !self.st.dirty && !had_err {
                    let _ = base.commit(&data_dir());
                }
            }
        }
        #[cfg(target_os = "android")]
        {
            droid_log("on_exit: notes written");
            ANDROID_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
            audio::clear_activity();
        }
    }

    fn clear_color(&self, v: &egui::Visuals) -> [f32; 4] {
        v.panel_fill.to_normalized_gamma_f32()
    }
}

/// Fingers of one hand tapping together land within `TAP_LANDING_SECS` of each other and no two are
/// farther apart than `TAP_SPREAD` points. Anything slower or wider is a resting hand, a pinch or
/// two separate touches, not an undo. (The caller also requires a short, motionless touch.)
pub(crate) const TAP_LANDING_SECS: f64 = 0.06;
pub(crate) const TAP_SPREAD: f32 = 300.0;

pub(crate) fn tap_gesture_ok(first_down: f64, last_down: f64, pts: &[Pos2]) -> bool {
    last_down - first_down <= TAP_LANDING_SECS && pts.iter().all(|a| pts.iter().all(|b| a.distance(*b) <= TAP_SPREAD))
}
