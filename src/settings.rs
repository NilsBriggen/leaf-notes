//! The Settings window: appearance, pen & input, notes & pages, AI, your data and sync.
use crate::chrome::sheet::Reveal;
use crate::chrome::{ago, choice_row, danger_color, heading, one_line, row, row_below, toggle};
use crate::state::{ActiveModal, AiJobKind};
use crate::*;
use eframe::egui::{Align, Layout, RichText, Sense};

impl NotesApp {
    /// Returns `true` while Settings should stay on the modal stack.
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context, settings_tab: &mut u8) -> bool {
        let mut open = true;
        let mut test = false;
        let (mut diag_export, mut diag_clear) = (false, false);
        let mut compare: Option<(u64, u64)> = None;
        #[allow(unused_mut)]
        let (mut restore, mut import, mut backup_to): (Option<std::path::PathBuf>, Vec<std::path::PathBuf>, Option<std::path::PathBuf>) = (None, vec![], None);
        // the encrypted backup: where to save one, or which one to restore
        let mut leafbak: Option<crate::vaultbak::BakMode> = None;
        #[cfg_attr(target_os = "android", allow(unused_mut))]
        let mut pdfs: Vec<std::path::PathBuf> = vec![];
        let before = self.st.p.clone();
        let narrow = ctx.content_rect().width() < 640.0;
        // keys, passwords and addresses get finger-sized boxes and buttons on a touch screen
        let touch = self.st.nav.touch_ui;
        let v2 = self.st.nav.v2;
        let fit = chrome::sheet::Fit::of(ctx, &self.st);
        let spec = chrome::sheet::Spec::new(if narrow { f32::MAX } else { (fit.room.width() - 80.0).clamp(560.0, 800.0) })
            .margin(if narrow { 12 } else { 22 })
            .no_scroll();
        let modal = chrome::sheet::modal(ctx, fit, egui::Id::unique("settings"), spec, |ui, max_h| {
            // everything below the title scrolls on its own; what's left of the room after the title row is its height.
            // With the keyboard up on a phone on its side there is next to no room: no title row then, the close
            // button leads the tabs instead and the page gets all the height.
            let tight = max_h < 240.0;
            let head = if tight {
                4.0
            } else if fit.phone {
                92.0
            } else {
                58.0
            };
            let size = Vec2::new(fit.width(&spec), (max_h - head).clamp(40.0, 560.0));
            if !tight {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Settings")).font(rich::serif(24.0)).color(ui.visuals().strong_text_color()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() {
                            open = false;
                        }
                        // help and the shortcuts live here now that the toolbar has no Help tab; they take the sheet's place
                        if ui
                            .add(crate::touch::button(RichText::new(icons::KEYBOARD).size(15.0)).frame_when_inactive(false))
                            .tip("Keyboard shortcuts")
                            .clicked()
                        {
                            open = false;
                            self.st.modals.push(ActiveModal::Shortcuts);
                        }
                        if ui.add(crate::touch::button(RichText::new(icons::QUESTION).size(15.0)).frame_when_inactive(false)).tip("Help").clicked() {
                            open = false;
                            self.st.modals.push(ActiveModal::Help);
                        }
                    });
                });
                ui.add_space(10.0);
            }
            ui.horizontal_top(|ui| {
                ui.set_height(size.y);
                let side_w = if narrow { if fit.phone { 52.0 } else { 40.0 } } else { 182.0 };
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                ui.spacing_mut().scroll.bar_width = 5.0;
                let mut draw_tabs = |ui: &mut egui::Ui| {
                    ui.vertical(|ui| {
                        ui.set_width(side_w);
                        ui.set_max_width(side_w);
                        if tight && ui.add_sized([if narrow { side_w - 2.0 } else { side_w - 4.0 }, chrome::sheet::PHONE_ACTION], crate::touch::button(RichText::new(icons::CLOSE).size(15.0)).frame_when_inactive(false)).tip("Close (Esc)").clicked() { open = false; }
                        for (i, (icon, name)) in [(icons::COLOUR, "Appearance"), (icons::PENCIL, "Pen & input"), (icons::PARAGRAPH, "Notes & pages"), (icons::SPARKLE, "AI"), (icons::SAVE, "Your data"), (icons::SYNC, "Sync")].iter().enumerate() {
                            let sel = *settings_tab == i as u8;
                            let (rect, r) = ui.allocate_exact_size(Vec2::new(if narrow { side_w - 2.0 } else { side_w - 4.0 }, if fit.phone { chrome::sheet::PHONE_ACTION } else if narrow { crate::touch::tap(40.0) } else { crate::touch::tap(34.0) }), Sense::click());
                            if sel || r.hovered() {
                                ui.painter().rect_filled(rect, 8.0, if sel { ui.visuals().selection.bg_fill } else { ui.visuals().widgets.hovered.weak_bg_fill });
                            }
                            let col = if sel { accent(ui) } else { ui.visuals().text_color() };
                            ui.painter().text(rect.left_center() + Vec2::new(18.0, 0.0), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(14.0), col);
                            if !narrow {
                                let label_left = rect.left() + 38.0;
                                let room = (rect.right() - 6.0 - label_left).max(20.0);
                                let g = one_line(ui.painter(), tr(name), egui::FontId::proportional(14.0), col, room);
                                ui.painter().galley(Pos2::new(label_left, rect.center().y - g.size().y / 2.0), g, col);
                            }
                            crate::chrome::focus_ring(ui, &r, rect, 8.0);
                            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, sel, tr(name)));
                            let r = if narrow { r.tip(*name) } else { r };
                            if r.clicked() { *settings_tab = i as u8; }
                        }
                    });
                };
                if size.y < 260.0 {
                    egui::ScrollArea::vertical().id_salt("settings-tabs").max_width(side_w + 10.0).max_height(size.y).auto_shrink([true, false]).show(ui, |ui| draw_tabs(ui));
                } else {
                    draw_tabs(ui);
                }
                ui.add_space(if narrow { 2.0 } else { 8.0 });
                ui.separator();
                ui.add_space(if narrow { 2.0 } else { 8.0 });
                // Clamp inner scroll width to remaining modal room so rows wrap cleanly on 412 px phones.
                let content_w = (ui.available_width() - 10.0).max(160.0);
                let scrolled = egui::ScrollArea::vertical().id_salt("settings-scroll").auto_shrink([false, false]).max_width(ui.available_width()).max_height(size.y).show(ui, |ui| ui.vertical(|ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    ui.spacing_mut().item_spacing.y = 10.0;
                    let p = &mut self.st.p;
                    match *settings_tab {
                        0 => {
                            heading(ui, "Appearance");
                            choice_row(ui, "Theme", "Light, dark, or the same as the system.", |ui| {
                                let mut mode = if p.follow_system { 2 } else if p.dark { 1 } else { 0 };
                                for (i, l) in ["Light", "Dark", "System"].iter().enumerate() { ui.selectable_value(&mut mode, i, tr(l)); }
                                p.follow_system = mode == 2;
                                if mode < 2 { p.dark = mode == 1; }
                            });
                            row_below(ui, "Accent colour", "Used for the toolbar, selections and highlights.", |ui| {
                                for (name, c) in crate::ACCENTS {
                                    let (r, resp) = ui.allocate_exact_size(Vec2::splat(crate::touch::tap(26.0)), Sense::click());
                                    ui.painter().circle_filled(r.center(), 11.0, c3(c));
                                    if p.accent == c { ui.painter().circle_stroke(r.center(), 13.0, EStroke::new(2.0, ui.visuals().strong_text_color())); }
                                    if resp.tip(name).clicked() { p.accent = c; }
                                }
                                let mut col = c3(p.accent);
                                ui.add_space(2.0);
                                ui.label(RichText::new(icons::COLOUR).size(13.0));
                                if ui.color_edit_button_srgba(&mut col).tip("Any colour").changed() { p.accent = [col.r(), col.g(), col.b()]; }
                                ui.label(RichText::new(tr("Any colour")).size(12.0).weak());
                            });
                            row(ui, "Interface size", if self.st.nav.touch_ui { "Makes everything larger or smaller." } else { "Makes everything larger or smaller (also Ctrl + / Ctrl −)." }, |ui| {
                                let held = egui::Id::unique("zoom-drag");
                                let mut z = ui.data(|d| d.get_temp::<f32>(held)).unwrap_or(ctx.zoom_factor());
                                let r = ui.add(egui::Slider::new(&mut z, 0.7..=2.0).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                                if r.dragged() { ui.data_mut(|d| d.insert_temp(held, z)); }
                                else if r.drag_stopped() || r.changed() { ui.data_mut(|d| d.remove::<f32>(held)); ctx.set_zoom_factor(z); p.zoom = z; }
                            });
                            choice_row(ui, "Language", "Choose the language of menus, buttons and messages.", |ui| {
                                for (code, name) in crate::i18n::LANGUAGES { ui.selectable_value(&mut p.lang, code.to_string(), if code.is_empty() { tr(name) } else { name }); }
                            });
                            row(ui, "High contrast", "Full-strength text and stronger borders, easier to read.", |ui| { toggle(ui, &mut p.high_contrast); });
                            row(ui, "Serif headings", "Page titles and headings in a book-style typeface.", |ui| { toggle(ui, &mut p.serif); });
                            row(ui, "Show the assistant pane", "The AI pane on the right of the page.", |ui| { toggle(ui, &mut p.show_ai); });
                            if self.st.nav.v2 {
                                choice_row(ui, "Pen toolbar position", "Top: under the top bar, out of the way of a resting hand. Bottom: along the bottom edge, like Apple Notes.", |ui| {
                                    for (bottom, name) in [(false, "Top"), (true, "Bottom")] { ui.selectable_value(&mut p.toolbar_bottom, bottom, tr(name)); }
                                });
                            } else if self.st.nav.compact {
                                row(ui, "Fold the toolbar while writing", "The toolbar folds away when your writing pauses for a moment; the little handle at the top of the page (or the tab chip) brings it back.", |ui| { toggle(ui, &mut p.ribbon_autohide); });
                            } else {
                                row(ui, "Keep the toolbar open", "Off: the toolbar folds away until you click a tab.", |ui| { toggle(ui, &mut p.ribbon_open); });
                            }
                            row(ui, "Compact layout on touch screens", "One slim title row and no status bar, so the page gets the room. Off: the full layout with the tab row and the status bar.", |ui| { toggle(ui, &mut p.compact_chrome); });
                            choice_row(ui, "Writing mode by itself", "Hides every bar after you have been writing for a while, so the page fills the screen. The handle at the top of the page (or Esc) brings them back. The focus button starts it any time.", |ui| {
                                for (secs, name) in [(0u32, "Never"), (30, "After 30 seconds"), (60, "After 1 minute"), (120, "After 2 minutes"), (300, "After 5 minutes")] {
                                    ui.selectable_value(&mut p.writing_auto_secs, secs, tr(name));
                                }
                            });
                        }
                        1 => {
                            heading(ui, "Pen & input");
                            ui.label(RichText::new(tr("A stylus always draws. Choose what else may draw when a pen, highlighter or shape is picked. Otherwise the mouse keeps working as usual (click notes, drag to move the page) and a finger scrolls.")).weak());
                            #[cfg(not(target_os = "android"))]
                            row(ui, "Draw with the mouse or trackpad", "On Linux, drawing tablets act like a mouse — switch this on to draw with them.", |ui| { toggle(ui, &mut p.draw_mouse); });
                            row(ui, "Draw with a finger", "Some phones report finger pressure like a pen; on those, fingers may still draw.", |ui| { toggle(ui, &mut p.draw_finger); });
                            row(ui, "Tap to undo and redo", "Tap the page with two fingers to undo, with three to redo. Never fires over menus, dialogs or while typing, or right after the pen.", |ui| { toggle(ui, &mut p.tap_undo); });
                            #[cfg(target_os = "android")]
                            row(ui, "Palm rejection time", "How long after the pen was last near the screen touches by your hand are ignored. Longer = safer for a resting palm; 0 = only while the pen touches.", |ui| { ui.add(egui::Slider::new(&mut p.palm_grace_ms, 0..=1500).step_by(50.0).suffix(" ms")); });
                            row(ui, "Pressure-sensitive lines", "Press harder for thicker ink (fountain pen, pencil). Off: even lines.", |ui| { toggle(ui, &mut p.pressure); });
                            row(ui, "Predicted ink", "Draws the line a few milliseconds ahead of the pen so writing feels instant. Only the display is ahead: the saved ink is exactly what you wrote.", |ui| { toggle(ui, &mut p.predict_ink); });
                            row(ui, "Floating pen toolbar", "A glass pill over the page with three quick pens, the highlighter, eraser and lasso.", |ui| { toggle(ui, &mut p.ink_dock); });
                            row(ui, "Auto-hide the pen toolbar", "It slides away while the pen writes; tap the thin bar at the page edge to bring it back.", |ui| { toggle(ui, &mut p.ink_autohide); });
                            row(ui, "Smoothing", "Irons out shaky lines; higher values trail the pen slightly.", |ui| { ui.add(egui::Slider::new(&mut p.stabilizer, 0.0..=1.0).show_value(false)); });
                            row_below(ui, "Hold still to snap shapes", "Draw a line, box or circle and keep the pen still at the end: it turns into a perfect one.", |ui| {
                                toggle(ui, &mut p.snap_shapes);
                                if p.snap_shapes { ui.add(egui::Slider::new(&mut p.snap_delay, 0.3..=1.5).suffix(" s")).tip("How long to hold still"); }
                            });
                            row(ui, "Scribble to erase", "Scribbling back and forth over ink erases it (Undo brings it back).", |ui| { toggle(ui, &mut p.scratch_out); });
                            row(ui, "Straighten highlighter strokes", "Nearly straight highlights snap to a ruler-straight line.", |ui| { toggle(ui, &mut p.straighten_hl); });
                            choice_row(ui, "Eraser", "Erase only what you touch, or whole strokes.", |ui| {
                                ui.selectable_value(&mut p.erase_partial, true, tr("Partial"));
                                ui.selectable_value(&mut p.erase_partial, false, tr("Whole strokes"));
                            });
                            row(ui, "My pens", "Restore the original six pens.", |ui| { if ui.button(tr("Reset pens")).clicked() { p.pens = default_pens(); p.pen = 0; } });
                        }
                        2 => {
                            heading(ui, "Notes & pages");
                            row(ui, "Text size", "Size of text in your notes.", |ui| { ui.add(egui::Slider::new(&mut p.note_size, 12.0..=22.0).step_by(0.5).suffix(" pt")); });
                            choice_row(ui, "Line spacing", "Room between lines of text.", |ui| {
                                for (v, l) in [(1.3, "Compact"), (1.55, "Comfortable"), (1.8, "Airy")] { ui.selectable_value(&mut p.line, v, tr(l)); }
                            });
                            row(ui, "New note width", "How wide a new text note starts.", |ui| { ui.add(egui::Slider::new(&mut p.note_width, 280.0..=900.0).step_by(10.0).suffix(" px")); });
                            choice_row(ui, "Paper for new pages", if v2 { "Change any page's paper in the page menu › Page background." } else { "Change any page's paper in View › Paper." }, |ui| {
                                for (v, _, l) in PAPERS { ui.selectable_value(&mut p.new_paper, v, tr(l)); }
                            });
                            row(ui, "Click empty paper to type", if v2 { "Off: add notes from the Type bar only." } else { "Off: add notes from the Insert tab only." }, |ui| {
                                // shows what a tap does now; touching it makes the choice the person's own
                                let mut on = p.click_to_type(touch, false);
                                if toggle(ui, &mut on).changed() { p.click_to_type_choice = Some(on); }
                            });
                            row(ui, "Continue lists", "Enter after a list item starts the next one.", |ui| { toggle(ui, &mut p.auto_lists); });
                        }
                        3 => {
                            heading(ui, "AI (bring your own key)");
                            let a = &mut self.st.ai;
                            ui.label(RichText::new(tr("Pick a service, paste your key. Your key stays on this device and is sent only to the server below.")).weak());
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(tr("Anthropic")).clicked() { *a = ai::AiSettings { keys: std::mem::take(&mut a.keys), ..Default::default() }; }
                                if ui.button(tr("OpenAI")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "https://api.openai.com/v1".into(); a.model = "gpt-4o".into(); a.transcribe_model = "whisper-1".into(); }
                                if ui.button(tr("OpenRouter")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "https://openrouter.ai/api/v1".into(); a.model = "anthropic/claude-sonnet-5.5".into(); a.transcribe_model = "whisper-1".into(); }
                                if ui.button(tr("Ollama (on this computer)")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "http://localhost:11434/v1".into(); a.model = "llama3.2-vision".into(); }
                                if ui.button(tr("LM Studio (on this computer)")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "http://localhost:1234/v1".into(); a.model = "local-model".into(); }
                                if ui.button(tr("Groq")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "https://api.groq.com/openai/v1".into(); a.model = "llama-3.3-70b-versatile".into(); a.transcribe_model = "whisper-large-v3".into(); }
                                if ui.button(tr("Mistral")).clicked() { a.provider = ai::Provider::OpenAiCompatible; a.base_url = "https://api.mistral.ai/v1".into(); a.model = "mistral-large-latest".into(); a.transcribe_model = "whisper-1".into(); }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(tr("Get a key:")).size(12.0).weak());
                                crate::touch::link_to(ui, RichText::new("Anthropic").size(12.0), "https://console.anthropic.com/settings/keys");
                                crate::touch::link_to(ui, RichText::new("OpenAI").size(12.0), "https://platform.openai.com/api-keys");
                                crate::touch::link_to(ui, RichText::new("Groq").size(12.0), "https://console.groq.com/keys");
                                ui.label(RichText::new(tr("· or run one free on this computer with")).size(12.0).weak());
                                crate::touch::link_to(ui, RichText::new("Ollama").size(12.0), "https://ollama.com");
                            });
                            egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(10).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if ui.available_width() < 360.0 {
                                    ui.label(RichText::new(tr("Service")).size(12.5).weak());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.radio_value(&mut a.provider, ai::Provider::Anthropic, tr("Anthropic API"));
                                        ui.radio_value(&mut a.provider, ai::Provider::OpenAiCompatible, tr("OpenAI-compatible"));
                                    });
                                    ui.label(RichText::new(tr("Server address")).size(12.5).weak());
                                    fields::secret_field(ui, &mut a.base_url, &fields::Field::new("ai-url", fields::Kind::Url, f32::INFINITY, touch));
                                    ui.label(RichText::new(tr("API key")).size(12.5).weak());
                                    key_field(ui, a, f32::INFINITY, touch);
                                    ui.label(RichText::new(tr("Model")).size(12.5).weak());
                                    add_edit(ui, text_field("ai-model", &mut a.model).desired_width(f32::INFINITY));
                                    if a.provider == ai::Provider::OpenAiCompatible {
                                        ui.label(RichText::new(tr("Speech to text")).size(12.5).weak());
                                        add_edit(ui, text_field("ai-stt-model", &mut a.transcribe_model).desired_width(f32::INFINITY)).tip("Used to turn recordings into text, e.g. whisper-1 (OpenAI) or whisper-large-v3 (Groq)");
                                    }
                                } else {
                                    egui::Grid::new("ai_grid").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                                        ui.label(tr("Service"));
                                        ui.horizontal_wrapped(|ui| {
                                            ui.radio_value(&mut a.provider, ai::Provider::Anthropic, tr("Anthropic API"));
                                            ui.radio_value(&mut a.provider, ai::Provider::OpenAiCompatible, tr("OpenAI-compatible"));
                                        });
                                        ui.end_row();
                                        ui.label(tr("Server address")); fields::secret_field(ui, &mut a.base_url, &fields::Field::new("ai-url", fields::Kind::Url, ui.available_width().min(300.0), touch)); ui.end_row();
                                        ui.label(tr("API key")); key_field(ui, a, ui.available_width().min(300.0), touch); ui.end_row();
                                        ui.label(tr("Model")); add_edit(ui, text_field("ai-model", &mut a.model).desired_width(ui.available_width().min(300.0))); ui.end_row();
                                        if a.provider == ai::Provider::OpenAiCompatible {
                                            ui.label(tr("Speech to text")); add_edit(ui, text_field("ai-stt-model", &mut a.transcribe_model).desired_width(ui.available_width().min(300.0))).tip("Used to turn recordings into text, e.g. whisper-1 (OpenAI) or whisper-large-v3 (Groq)"); ui.end_row();
                                        }
                                    });
                                }
                            });
                            if sync::is_unencrypted_lan_url(&a.base_url) || a.allow_lan_http {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut a.allow_lan_http, tr("Allow unencrypted local network (http://)"));
                                });
                                ui.label(RichText::new(tr("Warning: credentials and notes travel unencrypted over your local network.")).size(11.5).color(danger_color(ui)));
                            }
                            ui.label(RichText::new(tf!("Your key is kept in {place}.", place = crate::keys::place())).size(11.5).weak());
                            row_below(ui, "Your own prompts", "One per line; each becomes a button in the assistant (e.g. “Make 5 exam questions from this page”).", |ui| {
                                add_edit(ui, egui::TextEdit::multiline(&mut p.prompts).id(field_id("ai-prompts")).desired_rows(3).desired_width(f32::INFINITY));
                            });
                            row(ui, "Use this AI for handwriting", "Off: the built-in recognizer reads handwriting offline. On: sent to your AI (better for cursive; needs a model that reads images).", |ui| { toggle(ui, &mut p.ink_ai); });
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(tr("Test connection")).clicked() { test = true; }
                                if self.st.jobs.ai_jobs.iter().any(|j| matches!(j.kind, AiJobKind::Test)) { ui.spinner(); }
                                match &self.st.jobs.test_result {
                                    Some(Ok(_)) => { ui.label(RichText::new(ti(icons::CHECK, "Connected")).color(accent(ui))); }
                                    Some(Err(e)) => { ui.label(RichText::new(icons::warned(e)).color(danger_color(ui))); }
                                    None => {}
                                }
                            });
                        }
                        5 => {
                            heading(ui, "Sync");
                            ui.label(RichText::new(tr("Keep your notes the same on all your devices. Changes merge note by note; if the same page was changed on two devices at once, you keep both versions.")).weak());
                            let (mut g_start, mut g_cancel, mut g_out) = (false, false, false);
                            let s = &mut self.st.sync_st.settings;
                            let before_s = s.clone();
                            choice_row(ui, "Sync through", "Choose the same place on every device.", |ui| {
                                ui.selectable_value(&mut s.via, sync::Via::Off, tr("Off"));
                                ui.selectable_value(&mut s.via, sync::Via::Google, tr("Google Drive"));
                                #[cfg(not(target_os = "android"))]
                                ui.selectable_value(&mut s.via, sync::Via::Folder, tr("A synced folder"));
                                ui.selectable_value(&mut s.via, sync::Via::WebDav, tr("A WebDAV server"));
                            });
                            match s.via {
                                sync::Via::Folder => row_below(ui, "Folder", "A folder that Dropbox, OneDrive, Google Drive, iCloud or Syncthing keeps in sync. Leaf Notes puts a LeafNotes folder inside it.", |ui| {
                                    add_edit(ui, text_field("sync-folder", &mut s.folder).hint_text(tr("e.g. /home/you/Dropbox")).desired_width(ui.available_width().min(320.0)));
                                    #[cfg(not(target_os = "android"))]
                                    if ui.button(tr("Choose…")).clicked() { if let Some(d) = rfd::FileDialog::new().pick_folder() { s.folder = d.display().to_string(); } }
                                }),
                                sync::Via::WebDav => {
                                    ui.label(RichText::new(tr("Works with Nextcloud, ownCloud, Koofr, Box and most NAS boxes. Nextcloud: https://your-cloud/remote.php/dav/files/USERNAME/ with an app password (Settings › Security).")).size(12.0).weak());
                                    if ui.available_width() < 360.0 {
                                        ui.label(RichText::new(tr("Server address")).size(12.5).weak());
                                        fields::secret_field(ui, &mut s.url, &fields::Field::new("dav-url", fields::Kind::Url, f32::INFINITY, touch).hint(tr("https://")));
                                        ui.label(RichText::new(tr("User name")).size(12.5).weak());
                                        add_edit(ui, text_field("dav-user", &mut s.user).desired_width(f32::INFINITY));
                                        ui.label(RichText::new(tr("Password")).size(12.5).weak());
                                        fields::secret_field(ui, &mut s.password, &fields::Field::new("dav-password", fields::Kind::Password, f32::INFINITY, touch));
                                    } else {
                                        egui::Grid::new("dav_grid").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                                            ui.label(tr("Server address")); fields::secret_field(ui, &mut s.url, &fields::Field::new("dav-url", fields::Kind::Url, ui.available_width().min(320.0), touch).hint(tr("https://"))); ui.end_row();
                                            ui.label(tr("User name")); add_edit(ui, text_field("dav-user", &mut s.user).desired_width(ui.available_width().min(320.0))); ui.end_row();
                                            ui.label(tr("Password")); fields::secret_field(ui, &mut s.password, &fields::Field::new("dav-password", fields::Kind::Password, ui.available_width().min(320.0), touch)); ui.end_row();
                                        });
                                    }
                                    if sync::is_unencrypted_lan_url(&s.url) || s.allow_lan_http {
                                        ui.add_space(4.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.checkbox(&mut s.allow_lan_http, tr("Allow unencrypted local network (http://)"));
                                        });
                                        ui.label(RichText::new(tr("Warning: credentials and notes travel unencrypted over your local network.")).size(11.5).color(danger_color(ui)));
                                    }
                                }
                                sync::Via::Google => {
                                    if !sync::google_ready() {
                                        ui.label(RichText::new(tr("Google Drive sign-in isn't set up in this build yet.")).weak());
                                    } else if s.google_token.is_empty() {
                                        ui.label(RichText::new(tr("Your notes go to a “Leaf Notes” folder in your Google Drive. Leaf Notes can only see the files it made itself, nothing else in your Drive.")).size(12.0).weak());
                                        match &self.st.sync_st.google_rx {
                                            Some((url, _, paste)) => {
                                                ui.horizontal(|ui| {
                                                    ui.spinner();
                                                    ui.label(tr("Finish signing in in your browser…"));
                                                });
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                                    crate::touch::link_to(ui, tr("Open the page again"), url);
                                                    if ui.button(tr("Cancel")).clicked() { g_cancel = true; }
                                                });
                                                ui.label(RichText::new(tr("Browser stuck on a page that won't load after signing in? Copy its address and paste it here:")).size(12.0).weak());
                                                ui.vertical(|ui| {
                                                    let field = fields::secret_field(ui, &mut self.st.sync_st.google_paste, &fields::Field::new("google-paste", fields::Kind::Url, ui.available_width().min(320.0), touch).hint("http://127.0.0.1:…"));
                                                    let go = ui.add(egui::Button::new(tr("Finish")).min_size(Vec2::new(0.0, if touch { 44.0 } else { 0.0 }))).clicked() || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                                    if go && !self.st.sync_st.google_paste.trim().is_empty() {
                                                        if self.st.sync_st.google_paste.contains("code=") {
                                                            let _ = paste.send(std::mem::take(&mut self.st.sync_st.google_paste));
                                                        } else {
                                                            self.st.sync_st.err = tr("That address has no sign-in code in it — copy the whole address from the browser's address bar.").into();
                                                        }
                                                    }
                                                });
                                            }
                                            None => {
                                                ui.horizontal_wrapped(|ui| {
                                                    if ui.add(crate::touch::button(RichText::new(tr("Sign in with Google")).color(Color32::WHITE)).fill(accent_base()).corner_radius(8)).clicked() { g_start = true; }
                                                    crate::touch::link_to(ui, RichText::new(tr("Privacy policy")).size(12.0), "https://leafnotes.briggen.dev/privacy");
                                                });
                                            }
                                        }
                                    } else {
                                        let who = if s.google_email.is_empty() { tr("your Google account").to_string() } else { s.google_email.clone() };
                                        row(ui, "Google Drive", &tf!("Signed in as {who}. Notes are in the “Leaf Notes” folder.", who = who), |ui| { if ui.button(tr("Sign out")).clicked() { g_out = true; } });
                                    }
                                }
                                sync::Via::Off => {}
                            }
                            let on = s.on();
                            if *s != before_s {
                                self.st.sync_st.err.clear();
                                self.st.sync_st.kind = None;
                                self.st.sync_st.fails = 0;
                                self.st.sync_st.retry_at = None;
                                self.st.sync_st.health = None;
                                self.st.sync_st.pending = true;
                                self.st.sync_st.at = f64::INFINITY;
                                self.st.dirty = true;
                            }
                            if on {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    let first = self.st.sync_st.ok == 0;
                                    let b = if first { crate::touch::button(RichText::new(tr("Connect")).color(Color32::WHITE)).fill(accent_base()) } else { crate::touch::button(tr("Sync now")) };
                                    if ui.add_enabled(self.st.sync_st.rx.is_none(), b).clicked() { self.st.sync_st.now = true; }
                                    if self.st.sync_st.rx.is_some() { ui.spinner(); ui.label(tr("Syncing…")); }
                                    else if !self.st.sync_st.err.is_empty() { ui.label(RichText::new(crate::icons::warned(&self.st.sync_st.err)).color(danger_color(ui))); }
                                    else if self.st.sync_st.ok > 0 { ui.label(RichText::new(tfi!(icons::CHECK, "Synced {x}", x = ago(self.st.sync_st.ok))).color(accent(ui))); }
                                });
                                ui.label(RichText::new(tf!("Sign-ins and passwords are kept in {place}. Pictures, PDFs and recordings sync too.", place = crate::keys::place())).size(11.5).weak());
                                let s = &mut self.st.sync_st.settings;
                                row_below(ui, "Big recordings", "Recordings over this size stay on this device (they are large: about 115 MB an hour).", |ui| {
                                    egui::ComboBox::from_id_salt("rec-limit").selected_text(if s.max_recording_mb == 0 { tr("Always sync").to_string() } else { tf!("Over {n} MB stay here", n = s.max_recording_mb) }).show_ui(ui, |ui| {
                                        for n in [0u32, 25, 100, 250] { ui.selectable_value(&mut s.max_recording_mb, n, if n == 0 { tr("Always sync").to_string() } else { tf!("Over {n} MB stay here", n = n) }); }
                                    });
                                });
                            }
                            if self.st.sync_st.settings.via != sync::Via::Off || crate::diag::log_path(&data_dir()).exists() {
                                let ask = self.sync_health_ui(ui);
                                diag_export |= ask.export;
                                diag_clear |= ask.clear;
                                if ask.compare.is_some() {
                                    compare = ask.compare;
                                }
                                if let Some(m) = ask.maint {
                                    self.start_maint(m);
                                }
                                if ask.trash_list {
                                    self.start_shared_trash();
                                }
                                if let Some(id) = ask.trash_restore {
                                    self.restore_from_shared_trash(id);
                                }
                            }
                            if g_start {
                                match sync::google_start() {
                                    Ok((url, sign_in, paste)) => {
                                        ctx.open_url(egui::OpenUrl::new_tab(&url));
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        crate::bg(jobs::Lane::Io, jobs::Priority::Normal, move |_| { let _ = tx.send(sync::google_finish(sign_in)); });
                                        self.st.sync_st.google_rx = Some((url, rx, paste));
                                        self.st.sync_st.google_paste.clear();
                                        self.st.sync_st.err.clear();
                                    }
                                    Err(e) => self.st.sync_st.err = e,
                                }
                            }
                            if g_cancel { self.st.sync_st.google_rx = None; }
                            if g_out {
                                let t = std::mem::take(&mut self.st.sync_st.settings.google_token);
                                self.st.sync_st.settings.google_email.clear();
                                crate::bg(jobs::Lane::Io, jobs::Priority::Low, move |_| { sync::google_revoke(&t); });
                                self.st.dirty = true;
                            }
                            if self.st.sync_st.settings.via == sync::Via::Google && !self.st.sync_st.settings.on() && !self.st.sync_st.err.is_empty() {
                                ui.label(RichText::new(crate::icons::warned(&self.st.sync_st.err)).color(danger_color(ui)));
                            }
                        }
                        _ => {
                            heading(ui, "Your data");
                            let dir = data_dir();
                            row(ui, "Where your notes live", &dir.display().to_string(), |ui| {
                                let _ = &ui;
                                #[cfg(not(target_os = "android"))]
                                if ui.button(tr("Open folder")).clicked() { let _ = std::fs::create_dir_all(&dir); crate::canvas::open_path(&dir); }
                            });
                            row(ui, "Backup", if cfg!(target_os = "android") { "Save a copy of every notebook as one file. Pictures, attachments and recordings are not in it." } else { "Save a copy of every notebook as one file (pictures and attachments stay in the folder above)." }, |ui| {
                                let _ = &ui;
                                #[cfg(not(target_os = "android"))]
                                if ui.button(tr("Save a backup…")).clicked() {
                                    if let Some(path) = rfd::FileDialog::new().set_file_name("leaf-notes-backup.json").save_file() { backup_to = Some(path); }
                                }
                                #[cfg(target_os = "android")]
                                if ui.button(tr("Save a backup…")).clicked() { let d = data_dir().join("exports"); let _ = std::fs::create_dir_all(&d); backup_to = Some(d.join("leaf-notes-backup.json")); }
                            });
                            row(ui, "Restore a backup", "Adds the notebooks from a backup file as extra notebooks. Nothing you have now is replaced.", |ui| {
                                let _ = &ui;
                                #[cfg(not(target_os = "android"))]
                                if ui.button(tr("Restore…")).clicked() { if let Some(f) = rfd::FileDialog::new().add_filter("Leaf Notes backup", &["json"]).pick_file() { restore = Some(f); } }
                                #[cfg(target_os = "android")]
                                if ui.button(tr("Restore…")).clicked() { let _ = crate::droid::pick(4, "application/json,*/*", false); }
                            });
                            row(ui, "Encrypted backup", "Everything in one file under a password of its own: notebooks, page history, pictures, PDFs and recordings. Restoring one replaces your notes.", |ui| {
                                let _ = &ui;
                                #[cfg(not(target_os = "android"))]
                                {
                                    if ui.button(tr("Save an encrypted backup…")).clicked() {
                                        if let Some(p) = rfd::FileDialog::new().set_file_name(crate::vaultbak::default_name()).add_filter("Leaf Notes encrypted backup", &["leafbak"]).save_file() { leafbak = Some(crate::vaultbak::BakMode::Export(p)); }
                                    }
                                    if ui.button(tr("Restore an encrypted backup…")).clicked() {
                                        if let Some(p) = rfd::FileDialog::new().add_filter("Leaf Notes encrypted backup", &["leafbak"]).pick_file() { leafbak = Some(crate::vaultbak::BakMode::Restore { src: p, temp: false }); }
                                    }
                                }
                                #[cfg(target_os = "android")]
                                {
                                    if ui.button(tr("Save an encrypted backup…")).clicked() { let d = data_dir().join("exports"); let _ = std::fs::create_dir_all(&d); leafbak = Some(crate::vaultbak::BakMode::Export(d.join(crate::vaultbak::default_name()))); }
                                    if ui.button(tr("Restore an encrypted backup…")).clicked() { let _ = crate::droid::pick(6, "application/octet-stream,*/*", false); }
                                }
                            });
                            #[cfg(not(target_os = "android"))]
                            row(ui, "Import PDFs", "Each PDF becomes a page of its own, printed on it to write on (lecture slides).", |ui| {
                                if ui.button(tr("Files…")).clicked() { if let Some(f) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).pick_files() { pdfs = f; } }
                            });
                            row(ui, "Daily backups", "A copy of your notes each day in the backups folder (pictures and recordings stay in the files folder); the last 7 are kept.", |ui| { toggle(ui, &mut p.auto_backup); });
                            let info = storage_summary(&data_dir());
                            row(ui, "Storage", &info, |_| {});
                            row(ui, "Import Markdown", "Each Markdown file becomes a page in this section; a folder becomes a new section.", |ui| {
                                let _ = &ui;
                                #[cfg(not(target_os = "android"))]
                                {
                                    if ui.button(tr("Folder…")).clicked() { if let Some(d) = rfd::FileDialog::new().pick_folder() { import = vec![d]; } }
                                    if ui.button(tr("Files…")).clicked() { if let Some(f) = rfd::FileDialog::new().add_filter("Markdown", &["md", "markdown", "txt"]).pick_files() { import = f; } }
                                }
                                #[cfg(target_os = "android")]
                                if ui.button(tr("Files…")).clicked() { let _ = crate::droid::pick(5, "text/*,text/markdown,application/octet-stream", true); }
                            });
                            row(ui, "Recently deleted", &if self.store.trash.is_empty() { tr("Nothing in here right now.").to_string() } else { tf!("{trash_n} item(s) waiting to be restored or removed.", trash_n = self.store.trash.len()) }, |ui| {
                                if ui.button(tr("Open")).clicked() { self.st.modals.push(ActiveModal::Trash); }
                            });
                            row(ui, "Lock sections again", "Opened locked sections close again after this long without use (and always when Leaf Notes closes).", |ui| {
                                egui::ComboBox::from_id_salt("lock-after").selected_text(if p.lock_after_min == 0 { tr("Only when closing").to_string() } else { tf!("After {m} min", m = p.lock_after_min) }).show_ui(ui, |ui| {
                                    for m in [5u32, 10, 30, 60, 0] { ui.selectable_value(&mut p.lock_after_min, m, if m == 0 { tr("Only when closing").to_string() } else { tf!("After {m} min", m = m) }); }
                                });
                            });
                            row_below(ui, "Check for updates", "Once per start, asks GitHub whether a newer version is out (only the app's version is sent).", |ui| {
                                toggle(ui, &mut p.check_updates);
                                if self.st.jobs.update_rx.is_some() { ui.spinner(); }
                                else if ui.button(tr("Check now")).clicked() {
                                    self.st.jobs.update_rx = Some(crate::updates::check(crate::welcome::VERSION, String::new()));
                                    self.st.jobs.update_manual = true;
                                }
                            });
                            row(ui, "Keyboard shortcuts", "Every shortcut on one card.", |ui| {
                                if ui.button(tr("Show")).clicked() { self.st.modals.push(ActiveModal::Shortcuts); }
                            });
                            row_below(ui, "Privacy and terms", &tf!("Notes stay on your devices; secrets are kept in {place}. Leaf Notes is free software under the GPL-3.0.", place = crate::keys::place()), |ui| {
                                crate::touch::link_to(ui, tr("Terms"), "https://leafnotes.briggen.dev/terms");
                                crate::touch::link_to(ui, tr("Privacy policy"), "https://leafnotes.briggen.dev/privacy");
                            });
                            row(ui, "Reset settings", "Appearance, pen, writing and view settings go back to how they started. Your notes, pens, favourites, AI and sync settings stay.", |ui| {
                                let sure_id = egui::Id::unique("reset-sure");
                                if !ui.data(|d| d.get_temp::<bool>(sure_id)).unwrap_or(false) {
                                    if ui.button(tr("Reset")).clicked() { ui.data_mut(|d| d.insert_temp(sure_id, true)); }
                                } else {
                                    if ui.button(RichText::new(tr("Yes, reset")).color(danger_color(ui))).clicked() {
                                        let keep = Prefs { last: p.last, pens: p.pens.clone(), favorites: p.favorites.clone(), recent: p.recent.clone(), mic_ok: p.mic_ok, pen_detect: p.pen_detect, seen_version: p.seen_version.clone(), ..Prefs::default() };
                                        *p = keep;
                                        ctx.set_zoom_factor(1.0);
                                        ui.data_mut(|d| d.remove::<bool>(sure_id));
                                    }
                                    if ui.button(tr("Cancel")).clicked() { ui.data_mut(|d| d.remove::<bool>(sure_id)); }
                                }
                            });
                        }
                    }
                    // room under the last card, so it clears the fade at the bottom when scrolled to the end
                    ui.add_space(28.0);
                }));
                crate::chrome::scroll_fade(ui, &scrolled);
            });
        });
        if modal.should_close() {
            open = false;
        }
        if test {
            self.test_ai();
        }
        if diag_export {
            self.export_sync_report();
        }
        if diag_clear {
            crate::diag::clear(&data_dir());
            self.st.say("Sync log cleared.");
        }
        if let Some((orig, copy)) = compare {
            self.st.modals.push(ActiveModal::Compare { orig, copy });
        }
        if let Some(f) = restore {
            self.st.modals.push(ActiveModal::RestoreAsk { path: f, parsed: None });
        }
        if let Some(mode) = leafbak {
            self.st.modals.push(ActiveModal::Leafbak(crate::vaultbak::BackupPrompt::new(mode)));
        }
        if let Some(path) = backup_to {
            let r = self.write_backup(&path);
            if r.is_ok() {
                crate::shared(&path);
            }
            self.st.say(match r {
                Ok(_) => tf!("Backup saved to {path}", path = crate::where_saved(&path)),
                Err(e) => tfi!(icons::WARNING, "Backup failed: {e}", e = e),
            });
        }
        if !import.is_empty() {
            self.import_markdown(import);
        }
        if !pdfs.is_empty() {
            self.import_pdfs(pdfs);
        }
        if self.st.p != before {
            apply_prefs(ctx, &self.st.p);
            self.st.dirty = true;
        }
        if !open {
            self.st.dirty = true;
        }
        open
    }

    /// The first sync with a place that already has notes: combine, or take the synced notes.
    pub(crate) fn sync_ask_window(&mut self, ctx: &egui::Context, pages: usize) -> bool {
        let mut choice = None;
        let fit = chrome::sheet::Fit::of(ctx, &self.st);
        chrome::sheet::modal(ctx, fit, egui::Id::unique("sync-ask"), chrome::sheet::Spec::new(460.0), |ui, _| {
            ui.label(RichText::new(tr("Join your synced notes")).font(rich::serif(22.0)).color(ui.visuals().strong_text_color()));
            ui.add_space(6.0);
            ui.label(tf!("The sync location already has notes ({pages} pages), and this device has its own. How should this device join?", pages = pages));
            ui.add_space(12.0);
            if ui
                .add(
                    crate::touch::button(RichText::new(tr("Combine both")).size(14.0).color(Color32::WHITE))
                        .fill(accent_base())
                        .min_tap(Vec2::new(ui.available_width(), 36.0))
                        .corner_radius(10),
                )
                .clicked()
            {
                choice = Some(Some(sync::First::Merge));
            }
            ui.label(RichText::new(tr("Every notebook from both sides, on every device")).size(11.5).weak());
            ui.add_space(6.0);
            if ui
                .add(
                    crate::touch::button(RichText::new(tr("Use only the synced notes")).size(14.0))
                        .min_tap(Vec2::new(ui.available_width(), 36.0))
                        .corner_radius(10),
                )
                .clicked()
            {
                choice = Some(Some(sync::First::UseShared));
            }
            ui.label(RichText::new(tr("This device's current notes are saved to a backup file first")).size(11.5).weak());
            ui.add_space(6.0);
            if ui.add(crate::touch::button(tr("Not now — turn sync off")).frame_when_inactive(false)).clicked() {
                choice = Some(None);
            }
        });
        let Some(c) = choice else { return true };
        match c {
            None => {
                self.st.sync_st.settings.via = sync::Via::Off;
                self.st.dirty = true;
                self.st.say("Sync is off.");
            }
            Some(first) => {
                if first == sync::First::UseShared {
                    let path = data_dir().join(format!("before-sync-{}.json", now_secs()));
                    let notes = self.sealed().unwrap_or_else(|| self.store.clone());
                    match serde_json::to_vec(&notes).map_err(|e| e.to_string()).and_then(|b| crate::storage::write_atomic(&path, &b).map_err(|e| e.to_string()))
                    {
                        Ok(()) => self.st.say(tf!("This device's notes were saved to {path}", path = path.display())),
                        Err(e) => {
                            self.st.warn(tf!("Couldn't back up this device's notes ({e}), so nothing was replaced.", e = e));
                            return false;
                        }
                    }
                }
                self.start_sync(Some(first));
            }
        }
        false
    }
}

/// "Recordings 1.1 GB · Pictures 80 MB · …" for the files folder and the notes themselves (cached a few seconds).
fn storage_summary(dir: &std::path::Path) -> String {
    thread_local! { static CACHE: std::cell::RefCell<(f64, String)> = const { std::cell::RefCell::new((-100.0, String::new())) }; }
    if let Some(s) = CACHE.with(|c| {
        let c = c.borrow();
        (now_f() - c.0 < 5.0).then(|| c.1.clone())
    }) {
        return s;
    }
    let mut sizes = [0u64; 4];
    for e in std::fs::read_dir(dir.join("files")).into_iter().flatten().flatten() {
        let len = e.metadata().map(|m| m.len()).unwrap_or(0);
        let name = e.file_name().to_string_lossy().to_lowercase();
        let k = if name.ends_with(".wav") || name.ends_with(".wav.part") {
            0
        } else if [".png", ".jpg", ".jpeg", ".webp"].iter().any(|x| name.ends_with(x)) {
            1
        } else {
            2
        };
        sizes[k] += len;
    }
    for sub in ["pages", "history"] {
        for e in std::fs::read_dir(dir.join(sub)).into_iter().flatten().flatten() {
            sizes[3] += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    let mb = |b: u64| {
        if b >= 1 << 30 {
            format!("{:.1} GB", b as f64 / (1u64 << 30) as f64)
        } else {
            format!("{:.0} MB", (b as f64 / (1u64 << 20) as f64).ceil())
        }
    };
    let s = tf!(
        "Recordings {a} · Pictures {b} · PDFs and files {c} · Notes and history {d}",
        a = mb(sizes[0]),
        b = mb(sizes[1]),
        c = mb(sizes[2]),
        d = mb(sizes[3])
    );
    CACHE.with(|c| *c.borrow_mut() = (now_f(), s.clone()));
    s
}

/// The key box. A key belongs to the server named in the address, so it follows the address: pick
/// another service and this box shows (and edits) that service's key, never the previous one's.
fn key_field(ui: &mut egui::Ui, a: &mut ai::AiSettings, width: f32, touch: bool) {
    ui.vertical(|ui| {
        let Some(host) = ai::key_host(&a.base_url) else {
            ui.add_enabled(false, egui::TextEdit::singleline(&mut String::new()).hint_text(tr("enter the server address first")).desired_width(width));
            return;
        };
        let mut key = a.keys.get(&host).cloned().unwrap_or_default();
        let field = fields::Field::new("ai-key", fields::Kind::Key, width, touch).hint(tr("paste your key")).prefix(fields::key_prefix(&host));
        if fields::secret_field(ui, &mut key, &field).changed() {
            a.set_key(&host, key.clone());
        }
        let note = if key.trim().is_empty() && a.local() {
            tr("No key needed for a server on this computer or home network.").to_string()
        } else {
            tf!("Key is sent to {host}", host = host)
        };
        ui.label(RichText::new(note).size(11.5).weak());
    });
}

/// The id of a settings text field is its name, not its place in the layout. egui numbers widgets by how many came before
/// them, so a field whose neighbours change (a warning appearing above it, the phone and the wide layout switching, a
/// section opening) would otherwise become a different widget, lose focus, and take the soft keyboard down with it.
fn field_id(name: &str) -> egui::Id {
    egui::Id::unique(("settings-field", name))
}

fn text_field<'a>(name: &str, text: &'a mut String) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text).id(field_id(name))
}

/// A settings field: scrolled to the middle of the settings page when it gains focus or the keyboard takes room under it.
fn add_edit(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    ui.add(edit).reveal()
}
