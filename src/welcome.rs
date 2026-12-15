//! First-run tour, help, "What's new" after an update, and sending feedback.
use crate::state::ActiveModal;
use crate::*;
use eframe::egui::{Align, Layout, RichText, Sense};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const ISSUES: &str = "https://github.com/NilsBriggen/leaf-notes/issues/new";

/// What changed in each version, newest first (shown once after an update).
const CHANGES: &[(&str, &[&str])] = &[
    (
        "0.8.0",
        &[
            "A new look on tablets and computers: two glass bars float over a soft green ground, with your notebooks, the pages of the section and the page side by side under them.",
            "Pen or Type, one tap in the top bar: the bar below swaps to the pens, three colours and three widths, or to headings, bold, italic, lists and checkboxes. Colours and widths no longer float over the page.",
            "Search opens over the middle of the window; the assistant slides in from the right; Settings › Appearance can move the tool bar to the bottom of the screen.",
        ],
    ),
    (
        "0.7.0",
        &[
            "Exporting a page as PDF now writes crisp vector ink and real, selectable text, and imported PDF pages keep their own text layer instead of becoming pictures.",
            "Settings › Sync › Sync health can check the shared copy and put back missing or damaged pages and files from this device (Verify & repair).",
            "Pages and files nothing uses any more are cleaned out of the shared copy a week after they were last needed.",
            "Syncing rides out dropped connections and busy servers by itself, and big recordings and PDFs upload in chunks that carry on where they stopped.",
            "Settings › Sync › Sync health shows when you last synced, what's waiting to go out, any sync conflicts to compare, and the diagnostics report.",
            "WebDAV sync (Nextcloud and others) connects again: the app's network library had started refusing WebDAV's own requests.",
            "Every way a sync can break off half way is now tested automatically, so an interrupted sync never damages your notes here or in the shared copy.",
            "Pictures, PDFs and recordings in locked sections are now encrypted with the section's password too, on this device and wherever they sync.",
            "Safer syncing through Dropbox, Syncthing or a network folder: clock differences between devices can no longer let two syncs collide or block syncing.",
            "Settings › Sync keeps a diagnostics log you can export as a report, without passwords, sign-ins or note text.",
            "Sharing into Leaf Notes asks which page it goes to; writing mode, palm rejection and a floating toolbar make phones and tablets nicer to write on.",
            "Hold the pen still at the end of a line, arrow, box, circle or triangle and it snaps to the crisp shape. Arrows are recognised now too.",
            "A ruler to move with a finger, turn with its knob and draw along with the pen: dead-straight lines, with centimetres on one edge and inches on the other.",
            "Page backgrounds on a glass sheet from the pen toolbar: blank, ruled, dot grid, square grid, Cornell notes and music staff, in light and dark.",
            "Writing feels quicker: the line is drawn a few milliseconds ahead of the pen, a ring shows the pen's size while it hovers (S Pen), and two fingers tap to undo, three to redo.",
            "A floating pen toolbar: three quick pens, highlighter, eraser and lasso on a glass pill. It slides away while you write and comes back with a tap on the thin bar at the page edge.",
            "Dark pages show black ink as light ink, and white ink on a light page as dark ink, without changing what was stored: notes stay readable in both themes.",
            "Lasso: draw a loop around ink to select it, drag to move it, or delete it. Long straight lines are picked by their length.",
            "Choose how pen pressure feels (Soft, Medium, Firm) and tilt the highlighter on pens that report tilt for a broader band.",
            "A cleaner sidebar: notebooks and shortcuts on the left, your sections as tabs above the pages, and a rail that folds down to icons.",
            "Ink is smoother and never jumps when the pen lifts: strokes are drawn as tapered curves while you write.",
            "S Pen: a resting palm is ignored, the side button erases while held, and the eraser end removes whole strokes.",
            "Crisp vector icons everywhere, and a frosted-glass look for the toolbars and sidebars.",
        ],
    ),
    (
        "0.4.1",
        &[
            "Pen drawing works on the first stroke over any note, switching to Draw arms the pen, and scribble-to-erase ignores shading and diagrams.",
            "Esc and Back close one layer at a time; narrow search (the search button / Ctrl+F) opens full-text search directly, and toolbar arrows no longer cover buttons.",
            "Tables have shaded headers and clean borders; equations edit in a floating popup that never overlaps nearby notes.",
            "Smoother phones, landscape AI chat, and narrow windows: Settings, shortcuts, drawers, breadcrumbs, and solid scrollbars all fit cleanly.",
            "Dark-mode pen previews, sharper High Contrast paper rulings, cleaner LaTeX search snippets, and German/French polish.",
        ],
    ),
    (
        "0.4.0",
        &[
            "Tables fill their full width with wrapping cells; audio keeps playing across pages in a compact mini-player.",
            "Cleaner scrolling toolbar with overflow arrows, stacked dialogs, and dark-mode and maths fixes.",
            "Stronger Argon2id encryption for locked sections, background saving and image loading, and safe cleanup of unused files.",
            "Faster incremental per-page sync with automatic migration, live streaming AI answers with Stop, and disk-streaming audio playback.",
            "Sharper PDF exports (highlighters, rotated pages, full tables and code) and Android polish.",
        ],
    ),
    (
        "0.3.2",
        &[
            "Your notes are safer: fixes for locked sections, a damaged notes file, the welcome tour and sync, a lock against two windows, and daily backups.",
            "The eraser catches straight lines anywhere; undo stays on the page you're on; highlighting works on printed PDFs.",
            "Back and forward between pages, commands in Ctrl+K, copy and paste for ink, and handwriting you can correct before it becomes text.",
            "Study: new cards show up in review, ratings can be undone, flashcards from any note, and page templates.",
            "Phones: titles wrap, Settings and Ctrl+K fit the screen, the Draw toolbar holds still, and Google Drive sign-in works on Android.",
            "Pages look the same on phone and laptop, undo is more reliable, and locking a section on one device keeps what you wrote on another.",
        ],
    ),
    (
        "0.3.1",
        &[
            "The eraser has its own settings: a size, and \"Part of a stroke\" or \"Whole stroke\" as one clear switch.",
            "The highlighter has a size and can take any colour.",
            "Pens can be removed with a visible button; recording speed is picked from a menu.",
            "The small arrow button hides the toolbar, and View › Dark mode stays on even when the theme followed the system.",
        ],
    ),
    (
        "0.3.0",
        &[
            "Phones: every screen fits, pages fit the width when opened, the toolbar folds away on short screens, and Back closes whatever is open.",
            "Gestures: tap with two fingers to undo, three to redo; scribble back and forth over ink to erase it.",
            "Take a photo straight onto the page (Android). Pictures are stored upright and at a sensible size.",
            "Selected ink has its own Delete and Duplicate buttons.",
            "Recordings play at 0.75× to 2× speed.",
            "Search and the page finder forgive typos; tapping just above or below a note edits it.",
            "Exports open the share menu on Android, and saving is safer if the device switches off suddenly.",
        ],
    ),
    (
        "0.2.3",
        &[
            "The title bar shows the same, more detailed logo as the app icon.",
            "The paper fills the whole page card, and panning stops at its edge instead of showing a blank border.",
        ],
    ),
    ("0.2.2", &["The paper fills the whole page card, and panning stops at its edge instead of showing a blank border."]),
    (
        "0.2.1",
        &[
            "More room to write: a slimmer page header with a clear edge where the paper starts.",
            "One set of pens: your pens, a highlighter group and the pen's settings, clearly labelled.",
            "Recordings can always be removed from their menu, however narrow the window.",
            "Android: no more freezing when the screen rotates or dark mode switches.",
            "Typing with the on-screen keyboard keeps your note in view; tapping a page with a recording starts a note again.",
            "Many smaller layout, dark mode and wording fixes.",
        ],
    ),
    (
        "0.2.0",
        &[
            "A short welcome tour, a help page and a feedback button.",
            "Page history: bring back an earlier version of any page (page menu › Page history).",
            "Lock a section with a password; its pages are encrypted.",
            "Restore a backup and import Markdown files and folders (Settings › Your data).",
            "Pages changed on two devices can be compared side by side.",
            "Notes are stored one file per page: faster with big notebooks and safer.",
            "Search finds words in handwriting and PDF printouts.",
            "Recordings can be turned into text with your AI key.",
            "On phones the side panels fold away; better pen handling and accessibility.",
        ],
    ),
];

impl NotesApp {
    /// Decide what to show at start: the tour on a new install, What's new after an update.
    pub(crate) fn greet(&mut self, fresh_install: bool) {
        if fresh_install {
            self.st.modals.push(ActiveModal::Tour { step: 0, fresh: true });
        } else if self.st.p.seen_version != VERSION && CHANGES.iter().any(|(v, _)| *v == VERSION) {
            self.st.modals.push(ActiveModal::News);
        }
        if self.st.p.seen_version != VERSION {
            self.st.p.seen_version = VERSION.into();
            self.st.dirty = true;
        }
    }

    pub(crate) fn tour_window(&mut self, ctx: &egui::Context, mut step: u8, fresh: bool) -> Option<(u8, bool)> {
        const STEPS: u8 = 5;
        let (mut close, mut empty_start) = (false, false);
        let mut open_settings_tab = None;
        let id = egui::Id::unique("tour");
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let spec = crate::chrome::sheet::Spec::new(520.0).margin(24).radius(20).top((fit.room.height() * 0.08).min(80.0));
        // the body scrolls inside the dialog; what stays is the step dots and the Back / Next row (taller on a phone)
        let body_max_h = (fit.max_h(&spec) - if fit.phone { 160.0 } else { 125.0 }).max(80.0);
        let modal = crate::chrome::sheet::modal(ctx, fit, id, spec, |ui, _| {
            let w = ui.available_width();
            let big = |ui: &mut egui::Ui, t: &str| {
                ui.label(RichText::new(tr(t)).font(rich::serif(26.0)).color(ui.visuals().strong_text_color()));
                ui.add_space(6.0);
            };
            let text = |ui: &mut egui::Ui, t: &str| {
                ui.label(RichText::new(tr(t)).size(15.0));
                ui.add_space(4.0);
            };
            let min_h = if step == 4 && !fresh { 0.0 } else { (if w < 480.0 { 260.0_f32 } else { 230.0_f32 }).min(body_max_h) };
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ui.spacing_mut().scroll.bar_width = 5.0;
            egui::ScrollArea::vertical().id_salt(("tour-body", step)).max_height(body_max_h).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_min_height(min_h);
                    match step {
                        0 => {
                            big(ui, "Welcome to Leaf Notes");
                            text(ui, "Your notes live in notebooks. A notebook has sections (like the tabs of a binder), and each section has pages.");
                            let (touch, narrow) = (self.st.nav.touch_ui, self.st.nav.narrow);
                            text(
                                ui,
                                if narrow {
                                    "Tap the menu button to see your notebooks, their sections and pages."
                                } else {
                                    "Pick a notebook at the top left, a section below it, and a page in the next column."
                                },
                            );
                            text(ui, "Everything stays on this device and works offline.");
                            text(
                                ui,
                                if touch {
                                    "The search button finds any page; type [[ in a note to link another page."
                                } else {
                                    "Ctrl+K jumps to any page; type [[ in a note to link another page."
                                },
                            );
                        }
                        1 => {
                            big(ui, "Type or write");
                            text(
                                ui,
                                if self.st.nav.v2 && self.st.nav.touch_ui && !self.st.click_to_type() {
                                    "Pick Type in the top bar, then a style or Checkbox in the bar below to start typing. Type / for headings, lists, tables, equations and more."
                                } else if self.st.nav.touch_ui && !self.st.click_to_type() {
                                    "Add a note from the Insert tab to start typing. Type / for headings, lists, tables, equations and more."
                                } else if self.st.nav.touch_ui {
                                    "Tap anywhere on a page to start typing there. Type / for headings, lists, tables, equations and more."
                                } else {
                                    "Click anywhere on a page to start typing there. Type / for headings, lists, tables, equations and more."
                                },
                            );
                            text(
                                ui,
                                if self.st.nav.v2 {
                                    "Pick Pen in the top bar to write by hand: the bar below has the pens, colours and widths. A stylus always draws; handwriting can be turned into text or maths."
                                } else {
                                    "Choose a pen in the Draw tab to write by hand. A stylus always draws; handwriting can be turned into text or maths."
                                },
                            );
                            text(ui, "Record a lecture while you write, then tap your notes to hear that moment again.");
                        }
                        2 => {
                            big(ui, "Make it yours");
                            ui.label(RichText::new(tr("Language")).strong());
                            ui.horizontal_wrapped(|ui| {
                                for (code, name) in i18n::LANGUAGES {
                                    if ui.selectable_label(self.st.p.lang == code, if code.is_empty() { tr(name) } else { name }).clicked() {
                                        self.st.p.lang = code.into();
                                        apply_prefs(ctx, &self.st.p);
                                        self.st.dirty = true;
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(tr("Theme")).strong());
                            ui.horizontal_wrapped(|ui| {
                                for (dark, name) in [(false, "Light"), (true, "Dark")] {
                                    if ui.selectable_label(self.st.p.dark == dark && !self.st.p.follow_system, tr(name)).clicked() {
                                        self.st.p.follow_system = false;
                                        self.st.p.dark = dark;
                                        apply_prefs(ctx, &self.st.p);
                                        self.st.dirty = true;
                                    }
                                }
                                if ui.selectable_label(self.st.p.follow_system, tr("System")).clicked() {
                                    self.st.p.follow_system = true;
                                    apply_prefs(ctx, &self.st.p);
                                    self.st.dirty = true;
                                }
                            });
                            ui.add_space(8.0);
                            text(ui, "More in Settings (top right): pens, paper, text size and more.");
                        }
                        3 => {
                            big(ui, "Optional extras");
                            text(ui, "AI with your own key: summaries, flashcards, rewriting and reading handwriting. Your key stays on this device.");
                            text(ui, "Sync keeps notes the same on all your devices, through Google Drive, a synced folder or a WebDAV server.");
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(tr("Add an AI key…")).clicked() {
                                    open_settings_tab = Some(3);
                                    close = true;
                                }
                                if ui.button(tr("Set up sync…")).clicked() {
                                    open_settings_tab = Some(5);
                                    close = true;
                                }
                            });
                            ui.label(RichText::new(tr("Both can be set up any time later in Settings.")).weak());
                        }
                        _ => {
                            big(ui, "Ready");
                            if fresh {
                                text(ui, "There's a sample notebook to look around in. Keep it, or start with an empty one.");
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .add(
                                            crate::touch::button(RichText::new(tr("Keep the sample notes")).color(Color32::WHITE))
                                                .fill(accent_base())
                                                .corner_radius(10),
                                        )
                                        .clicked()
                                    {
                                        close = true;
                                    }
                                    if ui.button(tr("Start with an empty notebook")).clicked() {
                                        empty_start = true;
                                        close = true;
                                    }
                                });
                            }
                            text(ui, "You can see this tour again from Help (?, top right).");
                        }
                    }
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                for i in 0..STEPS {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, if i == step { accent(ui) } else { ui.visuals().widgets.inactive.bg_fill });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if step + 1 < STEPS
                        && ui
                            .add(crate::touch::button(RichText::new(tr("Next")).color(Color32::WHITE)).fill(accent_base()).min_tap(Vec2::new(90.0, 30.0)))
                            .clicked()
                    {
                        step += 1;
                    }
                    if step + 1 == STEPS
                        && !fresh
                        && ui
                            .add(crate::touch::button(RichText::new(tr("Done")).color(Color32::WHITE)).fill(accent_base()).min_tap(Vec2::new(90.0, 30.0)))
                            .clicked()
                    {
                        close = true;
                    }
                    if step > 0 && ui.button(tr("Back")).clicked() {
                        step -= 1;
                    }
                    if step + 1 < STEPS && ui.add(crate::touch::button(tr("Skip")).frame_when_inactive(false)).clicked() {
                        close = true;
                    }
                });
            });
        });
        if let Some(tab) = open_settings_tab {
            self.st.modals.open_settings(tab);
        }
        if empty_start {
            let now = now_secs();
            for n in std::mem::take(&mut self.store.notebooks) {
                self.store.trash.push(Trashed { label: tf!("Notebook “{name}”", name = n.name), deleted: now, item: TrashItem::Notebook(n), at: None });
            }
            self.store.notebooks = vec![Notebook {
                id: new_id(),
                name: tr("My Notebook").into(),
                color: PALETTE[0],
                sections: vec![Section {
                    id: new_id(),
                    name: tr("Quick Notes").into(),
                    color: PALETTE[1],
                    pages: vec![Page::new(tr("First page"))],
                    lock: None,
                    locked_files: vec![],
                }],
            }];
            (self.nb, self.sec, self.pg) = (0, 0, 0);
            self.st.dirty = true;
            self.st.cache.derived_dirty = true;
        }
        if close || modal.should_close() {
            None
        } else {
            Some((step, fresh))
        }
    }

    pub(crate) fn news_window(&mut self, ctx: &egui::Context) -> bool {
        let mut close = false;
        let id = egui::Id::unique("news");
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let spec = crate::chrome::sheet::Spec::new(460.0).margin(20).top((fit.room.height() * 0.08).min(64.0));
        // the list gets what the title and the "Got it" button leave
        let max_h = (fit.max_h(&spec) - if fit.phone { 170.0 } else { 130.0 }).clamp(60.0, 420.0);
        let modal = crate::chrome::sheet::modal(ctx, fit, id, spec, |ui, _| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tf!("What's new in Leaf Notes {v}", v = VERSION)).font(rich::serif(20.0)).color(ui.visuals().strong_text_color()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ui.spacing_mut().scroll.bar_width = 5.0;
            egui::ScrollArea::vertical().min_scrolled_height(max_h).max_height(max_h).auto_shrink([false, false]).show(ui, |ui| {
                if let Some((_, items)) = CHANGES.iter().find(|(v, _)| *v == VERSION) {
                    for item in *items {
                        ui.label(RichText::new(format!("•  {}", tr(item))).size(14.0));
                        ui.add_space(4.0);
                    }
                }
            });
            ui.add_space(8.0);
            if ui.button(tr("Got it")).clicked() {
                close = true;
            }
        });
        !(close || modal.should_close())
    }

    pub(crate) fn help_window(&mut self, ctx: &egui::Context) -> bool {
        let mut close = false;
        let topics: [(&str, &str); 11] = [
            ("Gestures", "Pinch to zoom; two fingers scroll. Tap with two fingers to undo, three to redo. Scribble back and forth over ink to erase it. Long-press (or right-click) for more options. On Android, Back closes whatever is open."),
            ("Organising", "Notebooks hold sections, sections hold pages. Right-click a notebook, section or page to rename, move, colour or delete it; deleted things wait in Recently deleted. Right-click a page › Make subpage to tuck it under the one above. Ctrl+K jumps to any page."),
            ("Typing", if self.st.nav.v2 && self.st.nav.touch_ui && !self.st.click_to_type() {
                "Pick Type in the top bar, then a style or Checkbox in the bar below to add a note. Type / for headings, lists, checklists, tables, code, equations and more, and [[ to link to another page. **bold**, *italic*, ==highlight== and $maths$ work as you type."
            } else if self.st.nav.touch_ui && !self.st.click_to_type() {
                "Add a note from the Insert tab to type. Type / for headings, lists, checklists, tables, code, equations and more, and [[ to link to another page. **bold**, *italic*, ==highlight== and $maths$ work as you type."
            } else {
                "Click empty paper to type. Type / for headings, lists, checklists, tables, code, equations and more, and [[ to link to another page. **bold**, *italic*, ==highlight== and $maths$ work as you type."
            }),
            ("Pen and handwriting", if self.st.nav.v2 {
                "Pick Pen in the top bar: the bar below has the pens, three colours and three widths (tap the pen in hand again for every colour and kind). A stylus always draws; the mouse and fingers only if you allow it in Settings › Pen & input. Select ink with the lasso to move it, or convert it to text or maths. The built-in reader knows printed letters, also ä, é, ç and the like; for joined-up handwriting switch on Settings › AI › Use this AI for handwriting. Search also finds words in your handwriting and in PDF printouts."
            } else {
                "Pick a pen in the Draw tab. A stylus always draws; the mouse and fingers only if you allow it in Settings › Pen & input. Select ink with the lasso to move it, or convert it to text or maths. The built-in reader knows printed letters, also ä, é, ç and the like; for joined-up handwriting switch on Settings › AI › Use this AI for handwriting. Search also finds words in your handwriting and in PDF printouts."
            }),
            ("Maths", "Write LaTeX between $ signs inside text, or insert an Equation note for bigger formulas."),
            ("Flashcards", if self.st.nav.v2 {
                "Make a deck with Study in the top bar, by hand, from your notes or with AI. Study shows the cards that are due."
            } else {
                "Make a deck from the Study tab, by hand, from your notes or with AI. Study shows the cards that are due."
            }),
            ("Recordings", "Press Record while you take notes. Later, tap a note or ink to hear what was said at that moment, or turn the recording into text with an AI key."),
            ("AI", "Add your own key in Settings › AI. The assistant can summarise, quiz you, rewrite and read handwriting. Only what you ask about is sent."),
            ("Sync and backups", "Settings › Sync keeps devices in step. Settings › Your data saves and restores backups; page menu › Page history brings back earlier versions of a page."),
            ("Locked sections", "Right-click a section › Lock with a password. Its pages are encrypted; without the password they can't be opened, by anyone."),
            ("Keyboard", "Settings › Your data › Keyboard shortcuts lists them all."),
        ];
        let id = egui::Id::unique("help");
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let spec = crate::chrome::sheet::Spec::new(560.0).margin(20).top((fit.room.height() * 0.06).min(52.0));
        let max_h = (fit.max_h(&spec) - if fit.phone { 250.0 } else { 170.0 }).clamp(60.0, 640.0);
        let modal = crate::chrome::sheet::modal(ctx, fit, id, spec, |ui, _| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Help")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ui.spacing_mut().scroll.bar_width = 5.0;
            egui::ScrollArea::vertical().min_scrolled_height(max_h).max_height(max_h).auto_shrink([false, false]).show(ui, |ui| {
                for (title, body) in topics {
                    ui.label(RichText::new(tr(title)).size(16.0).strong());
                    let mut body = tr(body).to_string();
                    if self.st.nav.touch_ui {
                        if !body.contains(tr("Long-press")) {
                            body =
                                body.replace("Right-click", tr("Long-press")).replace("Rechtsklick", tr("Long-press")).replace("Clic droit", tr("Long-press"));
                        }
                        body = body
                            .replace("Click empty paper", tr("Tap empty paper"))
                            .replace("Klicke auf leeres Papier", tr("Tap empty paper"))
                            .replace("Cliquez sur une zone vide", tr("Tap empty paper"))
                            .replace(" Ctrl+K jumps to any page.", "")
                            .replace(" Strg+K springt zu jeder Seite.", "")
                            .replace(" Ctrl+K ouvre n'importe quelle page.", "");
                    }
                    ui.label(body);
                    ui.add_space(8.0);
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Show the welcome tour")).clicked() {
                    self.st.modals.push(ActiveModal::Tour { step: 0, fresh: false });
                    close = true;
                }
                if ui.button(tr("What's new")).clicked() {
                    self.st.modals.push(ActiveModal::News);
                }
                if ui.button(ti(icons::MAIL, "Send feedback")).clicked() {
                    let body = format!("\n\n---\nLeaf Notes {VERSION} · {} {}", std::env::consts::OS, std::env::consts::ARCH);
                    ctx.open_url(egui::OpenUrl::new_tab(format!("{ISSUES}?body={}", enc(&body))));
                }
            });
            ui.label(RichText::new(tf!("Leaf Notes {v} · free software under the GPL-3.0", v = VERSION)).size(11.5).weak());
        });
        !(close || modal.should_close())
    }
}

/// Format and write a crash report into `dir`.
fn write_crash_report(dir: &std::path::Path, info: &std::panic::PanicHookInfo<'_>) {
    let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
    let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let text =
        without_home(&format!("Leaf Notes {VERSION} · {} {}\n\npanicked at {at}: {}\n\n{trace}", std::env::consts::OS, std::env::consts::ARCH, redact(&msg)));
    let _ = crate::storage::write_atomic(&dir.join(format!("crash-{}.txt", now_secs())), text.as_bytes());
}

/// Crash reports: if the app itself panics, a short report is kept; next start asks whether to send it.
pub(crate) fn install_crash_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    static UI: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();
    ONCE.call_once(|| {
        let _ = UI.set(std::thread::current().id());
        let dir = data_dir();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if UI.get() == Some(&std::thread::current().id()) {
                write_crash_report(&dir, info);
            }
            previous(info);
        }));
    });
}

/// Reports left by earlier crashes in `dir`, newest first.
pub(crate) fn crash_reports_in(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt")))
        .collect();
    v.sort();
    v.reverse();
    v
}

/// Reports left by earlier crashes, newest first.
pub(crate) fn crash_reports() -> Vec<std::path::PathBuf> {
    crash_reports_in(&data_dir())
}

impl NotesApp {
    pub(crate) fn crash_window(&mut self, ctx: &egui::Context, _path: &std::path::Path, text: &str) -> bool {
        let (mut send, mut delete, mut later) = (false, false, false);
        let fit = crate::chrome::sheet::Fit::of(ctx, &self.st);
        let modal = crate::chrome::sheet::modal(ctx, fit, egui::Id::unique("crash"), crate::chrome::sheet::Spec::new(520.0).no_scroll(), |ui, max_modal_h| {
            egui::ScrollArea::vertical().id_salt("crash-outer").max_height(max_modal_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.label(RichText::new(tr("Leaf Notes closed unexpectedly")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
                ui.label(tr("Your notes were saved up to a few seconds before. A short report of what went wrong can help fix it; it contains no notes, only where in the program it happened. You'll see it before it's sent."));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height((max_modal_h * 0.4).clamp(72.0, 160.0)).show(ui, |ui| {
                    ui.label(RichText::new(report_part(text)).monospace().size(11.0).weak());
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(crate::touch::button(RichText::new(tr("Send report…")).color(Color32::WHITE)).fill(accent_base())).clicked() { send = true; }
                    if ui.button(tr("Delete it")).clicked() { delete = true; }
                    if ui.button(tr("Not now")).clicked() { later = true; }
                });
            });
        });
        if later || modal.should_close() {
            return false;
        }
        if send {
            let body: String = format!("What were you doing when it happened?\n\n\n```\n{}\n```", report_part(text));
            ctx.open_url(egui::OpenUrl::new_tab(format!("{ISSUES}?title={}&body={}", enc("Crash report"), enc(&body))));
        }
        if send || delete {
            for p in crash_reports() {
                let _ = std::fs::remove_file(p);
            }
            return false;
        }
        true
    }
}

fn report_part(text: &str) -> String {
    text.chars().take(2000).collect()
}

fn redact(msg: &str) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for c in msg.lines().next().unwrap_or("").chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                out.push('…');
                out.push(c);
            }
            Some(_) => {}
            None => {
                out.push(c);
                if matches!(c, '`' | '"') {
                    quote = Some(c);
                }
            }
        }
    }
    // then what the sync log is cleaned with too: tokens, e-mail addresses, addresses' paths and queries
    crate::diag::redact(&out, &[]).chars().take(300).collect()
}

fn without_home(s: &str) -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    if home.len() > 1 {
        s.replace(&home, "~")
    } else {
        s.to_string()
    }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    /// The panic hook is process-global: one test at a time swaps it.
    static HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn keeps_a_report_when_the_app_crashes() {
        let _turn = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        // Test crash-report writing without mutating process-global LEAFNOTES_DATA env var.
        let dir = std::env::temp_dir().join(format!("ln-crash-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir_hook = dir.clone();
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            super::write_crash_report(&dir_hook, info);
        }));
        let _ = std::panic::catch_unwind(|| panic!("test crash"));
        std::panic::set_hook(prev);
        let reports = super::crash_reports_in(&dir);
        assert_eq!(reports.len(), 1);
        let text = std::fs::read_to_string(&reports[0]).unwrap();
        assert!(text.contains("test crash") && text.contains(super::VERSION));
        let r = super::redact("byte index 3 is not a char boundary of `my secret note`\nmore \"also secret\"");
        assert!(!r.contains("secret") && r.contains("byte index 3"), "{r}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A panic message can carry more than quoted text: tokens, e-mail addresses and URL paths are dropped too.
    #[test]
    fn a_crash_report_drops_tokens_addresses_and_url_paths() {
        let token = "ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789";
        let msg = format!(
            "sync failed: Bearer {token} for nils.briggen@example.org at https://cloud.example.com/remote.php/dav/files/nils/Private/thesis.md?token=abc123 (password=hunter22)"
        );
        let r = super::redact(&msg);
        for leaked in [token, "nils.briggen", "example.org", "remote.php", "thesis", "abc123", "hunter22", "Private"] {
            assert!(!r.contains(leaked), "{leaked} leaked: {r}");
        }
        assert!(r.contains("sync failed") && r.contains("https://cloud.example.com/…") && r.contains("<email>"), "{r}");
        // each kind on its own, and with the quote stripping still in front
        for (one, gone) in [
            ("bad header Bearer sk-ant-api03-AbCdEfGhIjKlMnOp", "AbCdEfGh"),
            ("could not mail anna@uni.example.ch", "anna@"),
            ("GET https://dav.example.com/files/anna/diary.md failed", "diary"),
            ("note `my diary` at https://x.example/secret/path", "secret"),
        ] {
            let r = super::redact(one);
            assert!(!r.contains(gone), "{gone} leaked: {r}");
        }
        assert!(super::redact(&"x".repeat(1000)).chars().count() <= 300);
        // and the report itself goes through it (the hook is process-global: one test at a time touches it)
        let dir = std::env::temp_dir().join(format!("ln-crash-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir_hook = dir.clone();
        let _turn = HOOK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| super::write_crash_report(&dir_hook, info)));
        let _ = std::panic::catch_unwind(|| panic!("{}", msg));
        std::panic::set_hook(prev);
        let text = std::fs::read_to_string(&super::crash_reports_in(&dir)[0]).unwrap();
        let first = text.lines().find(|l| l.contains("panicked at")).unwrap();
        assert!(!first.contains(token) && !first.contains("nils.briggen") && !first.contains("remote.php"), "{first}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
