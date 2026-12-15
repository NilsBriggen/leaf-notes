//! Right-hand AI assistant side pane.

use crate::state::AiJobKind;
use crate::*;
use eframe::egui::{Align, Layout, RichText};

impl NotesApp {
    pub(crate) fn ai_pane(&mut self, ui: &mut egui::Ui) {
        let full = ui.ctx().content_rect().width();
        let panel = egui::Panel::right("ai").show_separator_line(false);
        let panel = if full < crate::DRAWER_COVER_W {
            panel.exact_size((full - 28.0).max(220.0)).resizable(false)
        } else if self.st.nav.v2 {
            // the capsule layout: a drawer as wide as the page list, the room for its header buttons and a reply
            panel.exact_size(super::panes::PAGES_W + 44.0 + super::capsules::GUTTER).resizable(false)
        } else {
            // a tablet in portrait (800 dp) keeps room for the page: at most half the width, never past 520
            let most = (full * 0.5).clamp(240.0, 520.0);
            panel.default_size(284.0_f32.min(most)).size_range(240.0..=most)
        };
        let frame = if self.st.nav.v2 {
            // the capsule layout: a pane like the notebooks, in the same gutters
            let bottom = if self.st.p.toolbar_bottom { 0 } else { super::capsules::BOTTOM_CLEAR as i8 };
            super::capsule(ui, super::pal(ui).pane, 14).inner_margin(14).outer_margin(egui::Margin {
                left: 0,
                right: super::capsules::GUTTER as i8,
                top: 0,
                bottom,
            })
        } else {
            super::glass(ui).inner_margin(14).outer_margin(egui::Margin { left: 6, right: 14, top: 0, bottom: 12 })
        };
        panel.frame(frame).show(ui, |ui| {
            let acc = accent(ui);
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::SPARKLE).size(17.0).color(acc));
                // the name only where it fits beside the four buttons
                if ui.available_width() > 4.0 * 48.0 + 96.0 {
                    ui.label(RichText::new(tr("Assistant")).size(16.0).strong());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(crate::touch::button(icons::CLOSE).frame_when_inactive(false)).tip("Close").clicked() {
                        self.st.p.show_ai = false;
                        self.st.dirty = true;
                    }
                    if ui.add(crate::touch::button(icons::SETTINGS).frame_when_inactive(false)).tip("AI settings").clicked() {
                        self.st.modals.open_settings(3);
                    }
                    let more = ui
                        .add(crate::touch::button(icons::MORE).frame_when_inactive(false))
                        .tip("More AI tools: flashcards, rewriting, handwriting, equations");
                    egui::Popup::menu(&more).show(|ui| self.ai_tools_menu(ui));
                    if !self.st.jobs.ai_log.is_empty()
                        && ui.add(crate::touch::button(icons::TRASH).frame_when_inactive(false)).tip("Clear the conversation").clicked()
                    {
                        self.st.jobs.ai_log.clear();
                    }
                });
            });
            let short_pane = ui.available_height() < 340.0;
            let mut open_ai_settings = false;
            let mut chip_prompt: Option<String> = None;
            let render_top_extras = |ui: &mut egui::Ui, ai: &crate::ai::AiSettings, prompts: &str, open_settings: &mut bool, picked: &mut Option<String>| {
                if ai.ready() {
                    ui.label(RichText::new(tf!("{model} · your own key", model = ai.model)).size(11.0).weak());
                } else {
                    egui::Frame::new().fill(ui.visuals().selection.bg_fill).corner_radius(8).inner_margin(10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(tr("Bring your own AI key")).strong());
                        ui.label(RichText::new(tr("Works with Anthropic, OpenAI, OpenRouter or a local model. Your key stays on this device.")).size(12.0));
                        if ui.button(tr("Add a key…")).clicked() {
                            *open_settings = true;
                        }
                    });
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(crate::touch::gap(4.0));
                    for (label, prompt) in [
                        ("Summarize", "Summarize this page in a few bullet points."),
                        ("Action items", "List the action items from this page as a checklist."),
                        ("Quiz me", "Write 3 short quiz questions about this page. Put the answers at the end."),
                        ("Explain", "Explain the main idea of this page simply, with one example."),
                    ] {
                        if ui.add(crate::touch::button(RichText::new(tr(label)).size(12.0)).corner_radius(10)).clicked() {
                            *picked = Some(tr(prompt).into());
                        }
                    }
                    for p in prompts.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from) {
                        let label: String = p.chars().take(24).collect();
                        if ui.add(crate::touch::button(RichText::new(label).size(12.0)).corner_radius(10)).tip(&p).clicked() {
                            *picked = Some(p);
                        }
                    }
                });
                ui.add_space(4.0);
            };
            if !short_pane {
                let prompts = self.st.p.prompts.clone();
                render_top_extras(ui, &self.st.ai, &prompts, &mut open_ai_settings, &mut chip_prompt);
            }
            let mut insert = None;
            let colors = rich::Colors::from(ui, acc);
            // Keep the prompt input and Send footer permanently visible even on short landscape viewports (< 420 px).
            let prompt_rows = if short_pane { 1 } else { 2 };
            let footer_h = if self.st.nav.touch_ui {
                if short_pane {
                    82.0
                } else {
                    114.0
                }
            } else if short_pane {
                76.0
            } else {
                104.0
            };
            let h = (ui.available_height() - footer_h).max(40.0);
            let streaming_idx = self.st.jobs.ai_jobs.iter().find_map(|j| matches!(j.kind, AiJobKind::Chat).then_some(j.chat_idx).flatten());
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ui.spacing_mut().scroll.bar_width = 4.0;
            egui::ScrollArea::vertical().id_salt("ai-scroll").max_height(h).stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                if short_pane {
                    let prompts = self.st.p.prompts.clone();
                    render_top_extras(ui, &self.st.ai, &prompts, &mut open_ai_settings, &mut chip_prompt);
                }
                if self.st.jobs.ai_log.is_empty() {
                    if !short_pane {
                        ui.add_space(24.0);
                    }
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(tr("Ask anything about this page.\nAnswers can be inserted as notes,\nincluding equations and checklists.")).weak(),
                        )
                    });
                }
                let w = ui.available_width();
                for (i, (from_ai, text)) in self.st.jobs.ai_log.iter().enumerate() {
                    if text.starts_with("———") {
                        ui.vertical_centered(|ui| ui.label(RichText::new(text).size(11.0).weak()));
                    } else if *from_ai {
                        egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(10).inner_margin(10).show(ui, |ui| {
                            ui.set_width((w - 20.0).max(80.0));
                            let _ = rich::view(ui, text, 13.5, 0, &colors);
                            if !icons::is_warned(text) && streaming_idx != Some(i) && !text.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.menu_button(
                                        {
                                            let t = RichText::new(ti(icons::INSERT, "Insert"));
                                            if crate::touch::on() {
                                                t
                                            } else {
                                                t.small()
                                            }
                                        },
                                        |ui| {
                                            if ui.button(tr("At the end of the page")).clicked() {
                                                insert = Some(i);
                                                ui.close();
                                            }
                                            if self.st.canvas.last_text.is_some() && ui.button(tr("Below the note I was writing in")).clicked() {
                                                insert = Some(i);
                                                self.st.jobs.insert_near = true;
                                                ui.close();
                                            }
                                        },
                                    );
                                    if ui.add(crate::touch::small_button(ti(icons::COPY, "Copy"))).clicked() {
                                        ui.ctx().copy_text(text.clone());
                                    }
                                });
                            }
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                            egui::Frame::new().fill(ui.visuals().selection.bg_fill).corner_radius(10).inner_margin(egui::Margin::symmetric(10, 7)).show(
                                ui,
                                |ui| {
                                    ui.set_max_width((w * 0.85).max(80.0));
                                    ui.label(RichText::new(text).size(13.5));
                                },
                            );
                        });
                    }
                    ui.add_space(6.0);
                }
                if self.st.jobs.ai_busy() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Thinking…")).weak());
                        if ui.add(crate::touch::small_button(tr("Stop"))).clicked() {
                            self.st.jobs.cancel_ai();
                            self.st.say("Stopped.");
                        }
                    });
                }
            });
            if open_ai_settings {
                self.st.modals.open_settings(3);
            }
            if let Some(p) = chip_prompt {
                self.chat(p);
            }
            if let Some(i) = insert {
                let t = self.st.jobs.ai_log[i].1.clone();
                self.insert_markdown(&t);
            }
            ui.add_space(4.0);
            // Consume plain Enter before TextEdit so pressing Enter on an empty box doesn't insert a stray newline.
            let input_id = egui::Id::unique("ai-input");
            let focused = ui.memory(|m| m.has_focus(input_id));
            let enter = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ui.add(
                egui::TextEdit::multiline(&mut self.st.jobs.ai_prompt)
                    .id(input_id)
                    .hint_text(tr("Ask about this page…"))
                    .desired_rows(prompt_rows)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal_wrapped(|ui| {
                let send = ui.add(crate::touch::button(RichText::new(ti(icons::SEND, "Send")).color(Color32::WHITE)).fill(accent_base())).clicked();
                if !self.st.nav.touch_ui {
                    ui.label(RichText::new(tr("Shift+Enter for a new line")).size(10.5).weak());
                }
                if (send || enter) && !self.st.jobs.ai_prompt.trim().is_empty() {
                    let p = std::mem::take(&mut self.st.jobs.ai_prompt);
                    self.chat(p.trim().to_string());
                }
            });
        });
    }

    /// The AI tools the old AI tab had: cards from the page, rewriting the note in hand, handwriting and equations.
    fn ai_tools_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(250.0);
        ui.spacing_mut().interact_size.y = crate::touch::tap(30.0);
        if ui.button(ti(icons::CARDS, "Flashcards")).tip("Write flashcards from this page into it").clicked() {
            self.ai_cards();
            ui.close();
        }
        ui.separator();
        let has_text = self.st.canvas.last_text.is_some();
        ui.add_enabled_ui(has_text, |ui| {
            if ui.button(ti(icons::CHECK, "Fix spelling")).tip("Fix spelling and grammar in the note you last typed in").clicked() {
                self.rewrite(Rewrite::Replace, "Fix spelling and grammar. Change nothing else.");
                ui.close();
            }
            if ui.button(ti(icons::SCISSORS, "Shorter")).clicked() {
                self.rewrite(Rewrite::Replace, "Make this more concise without losing information.");
                ui.close();
            }
            if ui.button(ti(icons::ARROW_RIGHT, "Continue")).clicked() {
                self.rewrite(Rewrite::Append, "Continue this note with one or two short paragraphs in the same style. Reply with only the new text.");
                ui.close();
            }
        });
        ui.separator();
        if ui.button(ti(icons::TEXT_AA, "Ink to text")).clicked() {
            self.ink_convert(false);
            ui.close();
        }
        if ui.button(ti(icons::SIGMA, "Ink to math")).clicked() {
            self.ink_convert(true);
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new(tr("Equation from words")).size(11.5).weak());
        let r = ui.add(egui::TextEdit::singleline(&mut self.st.jobs.eq_prompt).hint_text(tr("e.g. area of a circle")).desired_width(230.0));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.button(ti(icons::SIGMA, "Insert equation")).clicked() || enter {
            self.equation_from_words();
            ui.close();
        }
    }
}
