//! Keyboard shortcuts, back navigation and ink selection.
use crate::*;

impl NotesApp {
    pub(crate) fn handle_keys(&mut self, ctx: &egui::Context) {
        // Android's Back: closes whatever is on top, one layer per press.
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
            self.back(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            let lock_busy = matches!(self.st.locks.pending, Some(PendingLockOp::Lock { .. }));
            if self.st.canvas.popup.take().is_some() {
                return;
            }
            if self.st.canvas.capture.is_some() {
                self.cancel_capture("PDF export cancelled.");
                return;
            }
            if egui::Popup::is_any_open(ctx) {
                egui::Popup::close_all(ctx);
                return;
            }
            if self.st.modals.handle_escape(lock_busy) {
                return;
            }
            if self.st.nav.rename.take().is_some() {
                return;
            }
            if self.st.canvas.current.take().is_some() {
                self.st.canvas.anchor = None;
                return;
            }
            if self.st.canvas.editing.take().is_some() {
                return;
            }
            if !self.st.canvas.selected.is_empty() {
                self.st.clear_selection();
                return;
            }
            if self.st.p.writing_mode {
                self.set_writing_mode(false);
                return;
            }
            if !self.st.nav.search.is_empty()
                || self.st.nav.tag_filter.is_some()
                || self.st.nav.search_open
            {
                self.st.nav.search.clear();
                self.st.nav.tag_filter = None;
                self.st.nav.search_open = false;
                return;
            }
            return;
        }
        // Global canvas/navigation/window shortcuts pause whenever any modal dialog is open.
        if !self.st.modals.is_empty() {
            return;
        }

        let typing = ctx.egui_wants_keyboard_input();
        let cmd = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, k));
        if !typing {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z))
                || cmd(Key::Y)
            {
                self.undo(true);
            }
            if cmd(Key::Z) {
                self.undo(false);
            }
            let key = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if key(Key::T) {
                self.st.canvas.tool = Tool::Type;
            }
            if key(Key::P) {
                self.st.canvas.tool = Tool::Pen;
            }
            if key(Key::H) {
                self.st.canvas.tool = Tool::Highlighter;
            }
            if key(Key::E) {
                self.st.canvas.tool = Tool::Eraser;
            }
            if key(Key::L) {
                self.st.canvas.tool = Tool::Lasso;
            }
            if !self.st.canvas.selected.is_empty() && (key(Key::Delete) || key(Key::Backspace)) {
                self.delete_selected_ink();
            }
            if self.st.canvas.tool == Tool::Lasso {
                if cmd(Key::A) {
                    self.st.canvas.selected = self.page().strokes.iter().map(|s| s.id).collect();
                }
                let ev = |f: fn(&egui::Event) -> bool| ctx.input(|i| i.events.iter().any(f));
                if !self.st.canvas.selected.is_empty()
                    && (cmd(Key::C) || ev(|e| matches!(e, egui::Event::Copy)))
                {
                    self.copy_ink(ctx, false);
                }
                if !self.st.canvas.selected.is_empty()
                    && (cmd(Key::X) || ev(|e| matches!(e, egui::Event::Cut)))
                {
                    self.copy_ink(ctx, true);
                }
            }
            if ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Paste(t) if is_ink_mark(t)))
            }) || cmd(Key::V)
            {
                self.paste_ink();
            }
            if let (Some(pl), false) = (&self.st.audio.player, ctx.input(|i| i.modifiers.alt)) {
                if key(Key::ArrowLeft) {
                    pl.seek(pl.time() - 10.0);
                }
                if key(Key::ArrowRight) {
                    pl.seek(pl.time() + 10.0);
                }
            }
            for (i, k) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .into_iter()
            .enumerate()
            {
                if i < self.st.p.pens.len() && key(k) {
                    self.st.p.pen = i;
                    self.st.canvas.tool = Tool::Pen;
                }
            }
            if key(Key::S) {
                self.st.canvas.tool = Tool::Shape(match self.st.canvas.tool {
                    Tool::Shape(Shape::Line) => Shape::Arrow,
                    Tool::Shape(Shape::Arrow) => Shape::Rect,
                    Tool::Shape(Shape::Rect) => Shape::Ellipse,
                    _ => Shape::Line,
                });
            }
            let alt = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::ALT, k));
            if alt(Key::Equals) || alt(Key::Plus) {
                self.st.canvas.zoom_req = Some(ZoomReq::By(1.25));
            }
            if alt(Key::Minus) {
                self.st.canvas.zoom_req = Some(ZoomReq::By(1.0 / 1.25));
            }
            if alt(Key::Num0) {
                self.st.canvas.zoom_req = Some(ZoomReq::To(1.0));
            }
            if alt(Key::Num9) {
                self.st.canvas.zoom_req = Some(ZoomReq::FitWidth);
            }
        }
        if cmd(Key::N) {
            self.new_page(None);
        }
        let (nb, sec, pg) = (self.nb, self.sec, self.pg);
        let pages = self.store.notebooks[nb].sections[sec].pages.len();
        if cmd(Key::PageDown) && pg + 1 < pages {
            self.go_to(nb, sec, pg + 1);
        }
        if cmd(Key::PageUp) && pg > 0 {
            self.go_to(nb, sec, pg - 1);
        }
        let (mb, mf) = ctx.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Extra1),
                i.pointer.button_pressed(egui::PointerButton::Extra2),
            )
        });
        if mb || (!typing && ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowLeft))) {
            self.go_back(true);
        }
        if mf || (!typing && ctx.input_mut(|i| i.consume_key(Modifiers::ALT, Key::ArrowRight))) {
            self.go_back(false);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
            self.st.nav.focus_id = Some(egui::Id::unique("page-title"));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.st.modals.push(ActiveModal::Shortcuts);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F11)) {
            self.set_writing_mode(!self.st.p.writing_mode);
        }
        if !typing && cmd(Key::D) {
            self.duplicate_page(nb, sec, pg);
        }
        if !typing && cmd(Key::B) {
            if self.st.p.writing_mode {
                self.set_writing_mode(false);
            } else {
                self.st.p.show_nav ^= true;
            }
            self.st.dirty = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T)) {
            self.st.nav.tasks ^= true;
            if self.st.nav.tasks {
                self.st.p.show_nav = true;
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::R)) {
            self.start_review();
        }
        if cmd(Key::Comma) {
            self.st.modals.open_settings(0);
        }
        if cmd(Key::F) {
            if self.st.nav.search_icon_mode {
                self.st.p.show_nav = true;
                if ctx.content_rect().width() < 760.0 {
                    self.st.p.show_ai = false;
                }
                self.st.nav.tasks = false;
                self.st.nav.search_open = true;
                self.st.nav.focus_id = Some(egui::Id::unique("search-panel-input"));
            } else {
                if self.st.nav.narrow {
                    self.st.p.show_nav = true;
                }
                self.st.nav.focus_id = Some(egui::Id::unique("search"));
            }
        }
        if cmd(Key::K) || cmd(Key::P) {
            self.st.modals.push(ActiveModal::Switcher {
                query: String::new(),
                sel: 0,
            });
        }
    }

    pub(crate) fn back(&mut self, ctx: &egui::Context) {
        let lock_busy = matches!(self.st.locks.pending, Some(PendingLockOp::Lock { .. }));
        if egui::Popup::is_any_open(ctx) {
            egui::Popup::close_all(ctx);
        } else if self.st.canvas.popup.take().is_some() {
        } else if self.st.canvas.capture.is_some() {
            self.cancel_capture("PDF export cancelled.");
        } else if self.st.modals.handle_escape(lock_busy)
            || self.st.nav.rename.take().is_some()
            || self.st.canvas.editing.take().is_some()
        {
        } else if !self.st.canvas.selected.is_empty() {
            self.st.clear_selection();
        } else if self.st.p.writing_mode {
            self.set_writing_mode(false);
        } else if self.st.nav.narrow && self.st.p.show_ai {
            self.st.p.show_ai = false;
        } else if !self.st.nav.search.is_empty()
            || self.st.nav.tag_filter.is_some()
            || self.st.nav.search_open
        {
            self.st.nav.search.clear();
            self.st.nav.tag_filter = None;
            self.st.nav.search_open = false;
        } else if self.st.nav.narrow && self.st.p.show_nav {
            self.st.p.show_nav = false;
        } else if !self.st.nav.nav_back.is_empty() {
            self.go_back(true);
        } else {
            #[cfg(target_os = "android")]
            droid::to_background();
        }
    }

    pub(crate) fn apply_ink(&mut self, r: InkReview, keep: bool) {
        let Some(p) = self.find_page(r.page) else {
            return;
        };
        let snap = p.clone();
        let (x, y) = if keep {
            (
                r.at[0],
                r.at[1]
                    + p.strokes
                        .iter()
                        .filter(|s| r.strokes.contains(&s.id))
                        .flat_map(|s| s.points.iter())
                        .map(|q| q[1])
                        .fold(r.at[1], f32::max)
                    - r.at[1]
                    + 16.0,
            )
        } else {
            (r.at[0], r.at[1])
        };
        if !keep {
            p.strokes.retain(|s| !r.strokes.contains(&s.id));
        }
        let kind = if r.math {
            Kind::Math { src: r.text }
        } else {
            Kind::Text {
                text: r.text,
                heading: 0,
            }
        };
        p.blocks.push(block(x.max(0.0), y.max(0.0), r.width, kind));
        self.st.snap(&snap);
        self.st.canvas.selected.clear();
        self.st.say(if keep {
            "Added the typed version under the handwriting."
        } else {
            "Ink converted. Undo brings the handwriting back."
        });
    }

    pub(crate) fn copy_ink(&mut self, ctx: &egui::Context, cut: bool) {
        let sel = self.st.canvas.selected.clone();
        if sel.is_empty() {
            return;
        }
        self.st.canvas.ink_clip = self
            .page()
            .strokes
            .iter()
            .filter(|s| sel.contains(&s.id))
            .cloned()
            .collect();
        ctx.copy_text(tr(INK_MARK).to_string());
        if cut {
            self.delete_selected_ink();
        }
        self.st.say(if cut {
            "Cut. Paste with Ctrl+V."
        } else {
            "Copied. Paste with Ctrl+V, also on another page."
        });
    }

    pub(crate) fn paste_ink(&mut self) {
        if self.st.canvas.ink_clip.is_empty() {
            return;
        }
        let copies: Vec<Stroke> = self
            .st
            .canvas
            .ink_clip
            .iter()
            .map(|s| Stroke {
                id: new_id(),
                points: s
                    .points
                    .iter()
                    .map(|p| [p[0] + 24.0, p[1] + 24.0, p[2]])
                    .collect(),
                ..s.clone()
            })
            .collect();
        self.st.canvas.ink_clip = copies.clone();
        let ids = copies.iter().map(|s| s.id).collect();
        let page = self.page();
        let snap = page.clone();
        page.strokes.extend(copies);
        self.st.snap(&snap);
        self.st.canvas.selected = ids;
        self.st.canvas.tool = Tool::Lasso;
    }

    pub(crate) fn delete_selected_ink(&mut self) {
        let sel = std::mem::take(&mut self.st.canvas.selected);
        let page = self.page();
        let snap = page.clone();
        page.strokes.retain(|s| !sel.contains(&s.id));
        self.st.snap(&snap);
    }
}
