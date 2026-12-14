//! The AI assistant: chat, rewrite, ink conversion, background jobs.
use crate::*;

impl NotesApp {
    // ---------- AI & Background Jobs ----------
    pub(crate) fn start_ai_job(
        &mut self,
        kind: AiJobKind,
        system: &str,
        prompt: String,
        png: Option<Vec<u8>>,
        chat_idx: Option<usize>,
    ) {
        if !self.st.ai.ready() {
            self.st.modals.open_settings(3);
            self.st
                .say("Add your AI key first — it stays on this device.");
            return;
        }
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let (s, system) = (self.st.ai.clone(), system.to_string());
        bg_with(
            jobs::Lane::Io,
            jobs::Priority::Normal,
            jobs::CancelToken::from_flag(cancel.clone()),
            move |_| {
                let r = ai::ask(&s, &system, &prompt, png.as_deref(), &cancel_bg)
                    .map_err(|e| e.message);
                let _ = tx.send(AiEvent::Done(r));
            },
        );
        self.st.jobs.ai_jobs.push(AiJob {
            kind,
            rx,
            cancel,
            chat_idx,
        });
    }

    pub(crate) fn chat(&mut self, prompt: String) {
        if !self.st.ai.ready() {
            self.st.modals.open_settings(3);
            self.st
                .say("Add your AI key first — it stays on this device.");
            return;
        }
        let mut page = self.page().plain_text();
        const MAX_CHARS: usize = 60_000;
        if let Some((byte_idx, _)) = page.char_indices().nth(MAX_CHARS) {
            page.truncate(byte_idx);
            page.push_str("\n[… the rest of the page was left out]");
        }
        let strokes: Vec<&Stroke> = self
            .page()
            .strokes
            .iter()
            .filter(|s| !s.highlighter)
            .collect();
        let png = if strokes.is_empty() {
            None
        } else {
            rasterize(&strokes)
        };
        let since = self
            .st
            .jobs
            .ai_log
            .iter()
            .rposition(|(_, t)| t.starts_with("———"))
            .map_or(0, |i| i + 1);
        // Build structured multi-turn message history instead of flattening into a single user prompt.
        let mut turns: Vec<(bool, String)> = self.st.jobs.ai_log[since..]
            .iter()
            .filter(|(_, t)| !t.is_empty() && !t.starts_with('⚠'))
            .rev()
            .take(8)
            .cloned()
            .collect();
        turns.reverse();
        let current_user =
            format!("--- Current note page ---\n{page}\n\n--- Request ---\n{prompt}");
        turns.push((false, current_user));

        self.st.jobs.ai_log.push((false, prompt));
        let chat_idx = self.st.jobs.ai_log.len();
        self.st.jobs.ai_log.push((true, String::new()));
        self.st.p.show_ai = true;

        let picture = if png.is_some() {
            " The attached picture shows the page's handwritten notes."
        } else {
            ""
        };
        let system = format!(
            "You are a helpful assistant inside a note-taking app. Reply in concise Markdown. Use $...$ for inline math and put display math on its own line as $$...$$. Write action items as '- [ ] item'.{picture}{}",
            crate::i18n::reply_hint()
        );
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = cancel.clone();
        let s = self.st.ai.clone();
        bg_with(
            jobs::Lane::Io,
            jobs::Priority::Normal,
            jobs::CancelToken::from_flag(cancel.clone()),
            move |_| {
                let mut streamed = false;
                let mut r =
                    ai::stream_chat(&s, &system, &turns, png.as_deref(), &cancel_bg, |delta| {
                        streamed = true;
                        let _ = tx.send(AiEvent::Delta(delta.to_string()));
                    });
                // Only retry without vision image if the server explicitly rejected the payload (HTTP 400/415/422) before streaming.
                if let Err(ref e) = r {
                    if !streamed
                        && png.is_some()
                        && e.is_vision_rejected()
                        && !cancel_bg.load(std::sync::atomic::Ordering::Relaxed)
                    {
                        r = ai::stream_chat(&s, &system, &turns, None, &cancel_bg, |delta| {
                            let _ = tx.send(AiEvent::Delta(delta.to_string()));
                        });
                    }
                }
                let _ = tx.send(AiEvent::Done(r.map_err(|e| e.message)));
            },
        );
        self.st.jobs.ai_jobs.push(AiJob {
            kind: AiJobKind::Chat,
            rx,
            cancel,
            chat_idx: Some(chat_idx),
        });
    }

    pub(crate) fn rewrite(&mut self, mode: Rewrite, instruction: &str) {
        let target = self.st.canvas.last_text;
        let page = self.page();
        let Some(b) = target.and_then(|id| page.blocks.iter().find(|b| b.id == id)) else {
            self.st.say("Click into a text note first.");
            return;
        };
        let Kind::Text { text, .. } = &b.kind else {
            return;
        };
        let (pid, bid, text) = (page.id, b.id, text.clone());
        self.st.say("AI is writing…");
        self.start_ai_job(
            AiJobKind::Rewrite { page: pid, block: bid, mode },
            "You edit notes. Keep the author's Markdown formatting and $math$. Reply with only the resulting text.",
            format!("{instruction}\n\n---\n{text}"),
            None,
            None,
        );
    }

    pub(crate) fn equation_from_words(&mut self) {
        let desc = std::mem::take(&mut self.st.jobs.eq_prompt);
        if desc.trim().is_empty() {
            self.st
                .say("Describe the equation first, e.g. “quadratic formula”.");
            return;
        }
        let pid = self.page().id;
        self.st.say("Writing the equation…");
        self.start_ai_job(
            AiJobKind::Equation { page: pid },
            "You write LaTeX math.",
            format!("Write the LaTeX for: {desc}\nReply with only the LaTeX expression, no $ signs, no code fences."),
            None,
            None,
        );
    }

    pub(crate) fn ink_convert(&mut self, math: bool) {
        let sel = self.st.canvas.selected.clone();
        if sel.is_empty() && self.page().strokes.iter().any(|s| !s.highlighter) {
            self.st.canvas.tool = Tool::Lasso;
            self.st.say(
                "Circle the handwriting to convert with the lasso, then press the button again.",
            );
            return;
        }
        let use_ai = self.st.p.ink_ai && self.st.ai.ready();
        let page = self.page();
        let strokes: Vec<&Stroke> = page
            .strokes
            .iter()
            .filter(|s| !s.highlighter && (sel.is_empty() || sel.contains(&s.id)))
            .collect();
        if strokes.is_empty() {
            self.st
                .say("Write something with the pen first (or lasso the ink to convert).");
            return;
        }
        let ids = strokes.iter().map(|s| s.id).collect();
        let at = strokes
            .iter()
            .flat_map(|s| s.points.iter())
            .fold([f32::MAX, f32::MAX], |a, p| {
                [a[0].min(p[0]), a[1].min(p[1])]
            });
        let width = (strokes
            .iter()
            .flat_map(|s| s.points.iter())
            .fold(f32::MIN, |m, p| m.max(p[0]))
            - at[0]
            + 40.0)
            .clamp(220.0, 900.0);
        let pid = page.id;
        if !use_ai {
            let owned: Vec<Stroke> = strokes.iter().map(|s| (*s).clone()).collect();
            let (tx, rx) = channel();
            bg(jobs::Lane::Compute, jobs::Priority::Normal, move |_| {
                let t = std::panic::catch_unwind(|| {
                    if math {
                        hw::recognize_math(&owned)
                    } else {
                        hw::recognize_text(&owned)
                    }
                })
                .unwrap_or_default();
                let _ = tx.send(if t.trim().is_empty() { Err(tr("Couldn't read that handwriting — try writing a little larger and more separated.").into()) } else { Ok(t) });
            });
            self.st.jobs.bg_jobs.push(BgJob {
                kind: BgJobKind::OfflineInk {
                    math,
                    page: pid,
                    strokes: ids,
                    at,
                    width,
                },
                rx,
            });
            self.st.say(if math {
                "Reading your handwriting as math (offline)…"
            } else {
                "Reading your handwriting (offline)…"
            });
            return;
        }
        let Some(png) = rasterize(&strokes) else {
            self.st
                .say("Write something with the pen first (or lasso the ink to convert).");
            return;
        };
        let (system, prompt) = if math {
            ("You convert handwritten math to LaTeX.", "Convert the handwritten math in this image to LaTeX. Reply with only the LaTeX expression, no $ signs, no code fences, no commentary.")
        } else {
            ("You transcribe handwriting.", "Transcribe the handwriting in this image. Reply with only the transcribed text, keeping line breaks. Use Markdown lists if the writing is a list. No commentary.")
        };
        self.st.say(if math {
            "Reading your handwriting as math…"
        } else {
            "Reading your handwriting…"
        });
        self.start_ai_job(
            AiJobKind::Ink {
                math,
                page: pid,
                strokes: ids,
                at,
                width,
            },
            system,
            prompt.into(),
            Some(png),
            None,
        );
    }

    pub(crate) fn test_ai(&mut self) {
        self.st.jobs.test_result = None;
        self.start_ai_job(
            AiJobKind::Test,
            "Reply with the single word OK.",
            "Say OK".into(),
            None,
            None,
        );
    }

    pub(crate) fn poll_ai(&mut self, ctx: &egui::Context) {
        let mut done = vec![];
        let mut jobs = std::mem::take(&mut self.st.jobs.ai_jobs);
        jobs.retain_mut(|job| loop {
            match job.rx.try_recv() {
                Ok(AiEvent::Delta(chunk)) => {
                    if let Some(idx) = job.chat_idx {
                        if let Some((_, text)) = self.st.jobs.ai_log.get_mut(idx) {
                            text.push_str(&chunk);
                        }
                    }
                }
                Ok(AiEvent::Done(r)) => {
                    done.push((
                        std::mem::replace(&mut job.kind, AiJobKind::Chat),
                        job.chat_idx,
                        r,
                    ));
                    return false;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                Err(_) => {
                    done.push((
                        std::mem::replace(&mut job.kind, AiJobKind::Chat),
                        job.chat_idx,
                        Err(tr("That stopped unexpectedly — please try again.").into()),
                    ));
                    return false;
                }
            }
        });
        self.st.jobs.ai_jobs = jobs;
        if self.st.jobs.ai_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        for (kind, chat_idx, r) in done {
            match (kind, r) {
                (AiJobKind::Test, r) => self.st.jobs.test_result = Some(r),
                (AiJobKind::Cards { title }, Ok(t)) => {
                    let cards: Vec<(String, String)> = t
                        .lines()
                        .filter_map(|l| {
                            l.trim()
                                .trim_start_matches(['-', '*', ' '])
                                .split_once("::")
                                .map(|(q, a)| (q.trim().to_string(), a.trim().to_string()))
                        })
                        .filter(|(q, a)| !q.is_empty() && !a.is_empty())
                        .collect();
                    if cards.is_empty() {
                        self.st
                            .say("⚠ The AI didn't return any flashcards — try again.");
                        continue;
                    }
                    let n = cards.len();
                    self.new_deck(&deck_name(&title), cards);
                    self.st.say(tf!(
                        "Made a deck of {n} cards — edit anything you like, then press Study.",
                        n = n
                    ));
                }
                (AiJobKind::Chat, Err(e)) => {
                    if let Some(idx) = chat_idx {
                        if let Some((_, text)) = self.st.jobs.ai_log.get_mut(idx) {
                            if text.is_empty() {
                                *text = format!("⚠ {e}");
                            } else {
                                text.push_str(&format!("\n\n⚠ {e}"));
                            }
                        }
                    } else {
                        self.st.jobs.ai_log.push((true, format!("⚠ {e}")));
                    }
                    self.st.say(e);
                }
                (_, Err(e)) => self.st.say(format!("⚠ {e}")),
                (AiJobKind::Chat, Ok(t)) => {
                    if let Some(idx) = chat_idx {
                        if let Some((_, text)) = self.st.jobs.ai_log.get_mut(idx) {
                            if text.is_empty() {
                                *text = t;
                            }
                        }
                    } else {
                        self.st.jobs.ai_log.push((true, t));
                    }
                }
                (
                    AiJobKind::Ink {
                        math,
                        page,
                        strokes,
                        at,
                        width,
                    },
                    Ok(t),
                ) => {
                    let t = ai::clean(&t);
                    if t.trim().is_empty() {
                        self.st.say(
                            "⚠ Nothing could be read there, so the handwriting stays as it is.",
                        );
                        continue;
                    }
                    self.st.modals.push(ActiveModal::InkReview(InkReview {
                        math,
                        page,
                        strokes,
                        at,
                        width,
                        text: t,
                    }));
                }
                (
                    AiJobKind::Rewrite {
                        page,
                        block: bid,
                        mode,
                    },
                    Ok(t),
                ) => {
                    let Some(p) = self.find_page(page) else {
                        continue;
                    };
                    let snap = p.clone();
                    if let Some(Kind::Text { text, .. }) = p
                        .blocks
                        .iter_mut()
                        .find(|b| b.id == bid)
                        .map(|b| &mut b.kind)
                    {
                        match mode {
                            Rewrite::Replace => *text = t.trim().to_string(),
                            Rewrite::Append => {
                                text.push_str("\n\n");
                                text.push_str(t.trim());
                            }
                        }
                    }
                    self.st.snap(&snap);
                    self.st.say("Done. Undo restores the previous text.");
                }
                (AiJobKind::Equation { page }, Ok(t)) => {
                    if self.page().id == page {
                        self.insert(Kind::Math { src: ai::clean(&t) });
                        self.st.canvas.editing = None;
                        self.st.say("Equation added.");
                    } else {
                        self.st.say("The equation is ready, but you moved to another page — ask again there.");
                    }
                }
            }
        }
    }

    pub(crate) fn poll_bg(&mut self, ctx: &egui::Context) {
        let mut done = vec![];
        self.st
            .jobs
            .bg_jobs
            .retain_mut(|job| match job.rx.try_recv() {
                Ok(r) => {
                    done.push((std::mem::replace(&mut job.kind, BgJobKind::Note), r));
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(_) => {
                    done.push((
                        std::mem::replace(&mut job.kind, BgJobKind::Note),
                        Err(tr("That stopped unexpectedly — please try again.").into()),
                    ));
                    false
                }
            });
        if self.st.jobs.bg_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        for (kind, r) in done {
            match (kind, r) {
                (BgJobKind::Note, Ok(m)) => self.st.say(m),
                (_, Err(e)) => self.st.say(format!("⚠ {e}")),
                (
                    BgJobKind::OfflineInk {
                        math,
                        page,
                        strokes,
                        at,
                        width,
                    },
                    Ok(t),
                ) => {
                    let t = ai::clean(&t);
                    if t.trim().is_empty() {
                        self.st.say(
                            "⚠ Nothing could be read there, so the handwriting stays as it is.",
                        );
                        continue;
                    }
                    self.st.modals.push(ActiveModal::InkReview(InkReview {
                        math,
                        page,
                        strokes,
                        at,
                        width,
                        text: t,
                    }));
                }
                (BgJobKind::Printout { page }, Ok(names)) => {
                    let Some(p) = self.find_page(page) else {
                        continue;
                    };
                    let snap = p.clone();
                    self.st.snap(&snap);
                    let mut extra = String::new();
                    for name in names.lines() {
                        if let Some(n) = name.strip_prefix('…') {
                            extra = tf!(" (first 60 of {n} pages)", n = n);
                            continue;
                        }
                        let (w, h) =
                            image::image_dimensions(files_path(name)).unwrap_or((800, 1000));
                        let width = 640.0;
                        let y = {
                            let heights = std::mem::take(&mut self.st.canvas.heights);
                            let y = self.find_page(page).map_or(8.0, |p| {
                                p.blocks
                                    .iter()
                                    .map(|b| {
                                        b.pos[1]
                                            + heights.get(&b.id).copied().unwrap_or(40.0)
                                            + 18.0
                                    })
                                    .fold(8.0, f32::max)
                            });
                            self.st.canvas.heights = heights;
                            y
                        };
                        let b = block(
                            24.0,
                            y,
                            width,
                            Kind::Image {
                                file: name.to_string(),
                            },
                        );
                        self.st
                            .canvas
                            .heights
                            .insert(b.id, width * h as f32 / w.max(1) as f32);
                        if let Some(p) = self.find_page(page) {
                            p.blocks.push(b);
                        }
                    }
                    self.st.say(tf!(
                        "Printout added{extra} — pick a pen to write on it.",
                        extra = extra
                    ));
                }
            }
        }
    }
}
