//! Draws the app without a window, for `--screenshot` when the window gets no frames
//! (a locked or blanked screen, a hidden session, a server). It runs the same app code for the
//! same number of frames and paints egui's triangles on the CPU, blending like the GPU renderer
//! does (premultiplied colours in gamma space).
use eframe::egui::{self, epaint, Color32, TextureId};
use std::collections::HashMap;
use std::path::Path;

/// A texture as plain pixels: width, height, premultiplied colours.
type Tex = (usize, usize, Vec<Color32>);

/// Run the app for `frames` frames in a `size` (points) window at `ppp` pixels per point and save the last one as a PNG.
pub fn screenshot(path: &Path, frames: usize, size: egui::Vec2, ppp: f32) -> Result<(), String> {
    use eframe::App;
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = crate::NotesApp::new(&cc, Some(path.to_path_buf()));
    let mut frame = eframe::Frame::_new_kittest();
    let mut textures: HashMap<TextureId, Tex> = HashMap::new();
    let mut last = (vec![], ppp);
    for i in 0..frames.max(1) {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(i as f64 / 60.0),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(ppp);
        let mut out = ctx.run_ui(raw, |ui| app.ui(ui, &mut frame));
        for (id, deltas) in &out.textures_delta.set {
            for d in deltas {
                apply(&mut textures, *id, d);
            }
        }
        last = (
            ctx.tessellate(out.shapes, out.pixels_per_point),
            out.pixels_per_point,
        );
        for id in &out.textures_delta.free {
            textures.remove(id);
        }
        out.textures_delta.clear();
    }
    let (prims, ppp) = last;
    let (w, h) = (
        (size.x * ppp).round() as usize,
        (size.y * ppp).round() as usize,
    );
    let bg = app.clear_color(&ctx.global_style().visuals);
    let mut px = vec![bg; w * h];
    for p in &prims {
        paint(&mut px, w, h, ppp, p, &textures);
    }
    let bytes: Vec<u8> = px
        .iter()
        .flat_map(|c| {
            [c[0], c[1], c[2]]
                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                .into_iter()
                .chain([255])
        })
        .collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8)
        .map_err(|e| e.to_string())
}

/// Paints a piece of UI on its own (no app around it) to a PNG, to look at icons and ink at any scale
/// in light and dark.
#[cfg(test)]
pub(crate) fn paint_ui(
    path: &Path,
    size: egui::Vec2,
    ppp: f32,
    dark: bool,
    mut add: impl FnMut(&mut egui::Ui),
) {
    let ctx = egui::Context::default();
    crate::setup_fonts(&ctx);
    crate::apply_theme(&ctx, dark);
    let mut textures: HashMap<TextureId, Tex> = HashMap::new();
    let mut last = vec![];
    for i in 0..4 {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(i as f64 / 60.0),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(ppp);
        let mut out = ctx.run_ui(raw, |ui| {
            egui::Frame::new()
                .fill(ui.visuals().panel_fill)
                .show(ui, |ui| {
                    ui.set_min_size(size);
                    add(ui);
                });
        });
        for (id, deltas) in &out.textures_delta.set {
            for d in deltas {
                apply(&mut textures, *id, d);
            }
        }
        last = ctx.tessellate(out.shapes, out.pixels_per_point);
        for id in &out.textures_delta.free {
            textures.remove(id);
        }
        out.textures_delta.clear();
    }
    let (w, h) = (
        (size.x * ppp).round() as usize,
        (size.y * ppp).round() as usize,
    );
    let [r, g, b, a] = ctx
        .global_style()
        .visuals
        .panel_fill
        .to_array()
        .map(|v| v as f32 / 255.0);
    let mut px = vec![[r, g, b, a]; w * h];
    for p in &last {
        paint(&mut px, w, h, ppp, p, &textures);
    }
    let bytes: Vec<u8> = px
        .iter()
        .flat_map(|c| {
            [c[0], c[1], c[2]]
                .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                .into_iter()
                .chain([255])
        })
        .collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
}

fn apply(textures: &mut HashMap<TextureId, Tex>, id: TextureId, delta: &epaint::ImageDelta) {
    let epaint::ImageData::Color(img) = &delta.image;
    let [dw, dh] = img.size;
    match delta.pos {
        None => {
            textures.insert(id, (dw, dh, img.pixels.clone()));
        }
        Some([x0, y0]) => {
            let Some((tw, th, pixels)) = textures.get_mut(&id) else {
                return;
            };
            for y in 0..dh.min(th.saturating_sub(y0)) {
                for x in 0..dw.min(tw.saturating_sub(x0)) {
                    pixels[(y0 + y) * *tw + x0 + x] = img.pixels[y * dw + x];
                }
            }
        }
    }
}

/// Bilinear sample (clamped), premultiplied RGBA in 0..1.
fn sample((tw, th, pixels): &Tex, u: f32, v: f32) -> [f32; 4] {
    let (x, y) = (u * *tw as f32 - 0.5, v * *th as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |dx: f32, dy: f32| {
        let c = pixels[((y0 + dy).clamp(0.0, *th as f32 - 1.0) as usize) * tw
            + (x0 + dx).clamp(0.0, *tw as f32 - 1.0) as usize];
        [c.r(), c.g(), c.b(), c.a()].map(|v| v as f32 / 255.0)
    };
    let (a, b, c, d) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0));
    std::array::from_fn(|i| {
        (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy
    })
}

fn paint(
    px: &mut [[f32; 4]],
    w: usize,
    h: usize,
    ppp: f32,
    p: &epaint::ClippedPrimitive,
    textures: &HashMap<TextureId, Tex>,
) {
    let epaint::Primitive::Mesh(mesh) = &p.primitive else {
        return;
    };
    let tex = textures.get(&mesh.texture_id);
    let cx0 = (p.clip_rect.min.x * ppp).floor().max(0.0) as usize;
    let cy0 = (p.clip_rect.min.y * ppp).floor().max(0.0) as usize;
    let cx1 = ((p.clip_rect.max.x * ppp).ceil().max(0.0) as usize).min(w);
    let cy1 = ((p.clip_rect.max.y * ppp).ceil().max(0.0) as usize).min(h);
    let edge = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    for t in mesh.indices.as_chunks::<3>().0 {
        let v = [t[0], t[1], t[2]].map(|i| &mesh.vertices[i as usize]);
        let q = v.map(|v| [v.pos.x * ppp, v.pos.y * ppp]);
        let area = edge(q[0], q[1], q[2]);
        if area.abs() < 1e-6 {
            continue;
        }
        let col = v.map(|v| {
            [v.color.r(), v.color.g(), v.color.b(), v.color.a()].map(|c| c as f32 / 255.0)
        });
        let x0 = q
            .iter()
            .map(|p| p[0])
            .fold(f32::MAX, f32::min)
            .floor()
            .max(cx0 as f32) as usize;
        let x1 = (q
            .iter()
            .map(|p| p[0])
            .fold(f32::MIN, f32::max)
            .ceil()
            .max(0.0) as usize)
            .min(cx1);
        let y0 = q
            .iter()
            .map(|p| p[1])
            .fold(f32::MAX, f32::min)
            .floor()
            .max(cy0 as f32) as usize;
        let y1 = (q
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max)
            .ceil()
            .max(0.0) as usize)
            .min(cy1);
        for y in y0..y1 {
            for x in x0..x1 {
                let c = [x as f32 + 0.5, y as f32 + 0.5];
                let (b0, b1) = (edge(q[1], q[2], c) / area, edge(q[2], q[0], c) / area);
                let b2 = 1.0 - b0 - b1;
                if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
                    continue;
                }
                let mut src: [f32; 4] =
                    std::array::from_fn(|i| col[0][i] * b0 + col[1][i] * b1 + col[2][i] * b2);
                if let Some(tex) = tex {
                    let (u, vv) = (
                        v[0].uv.x * b0 + v[1].uv.x * b1 + v[2].uv.x * b2,
                        v[0].uv.y * b0 + v[1].uv.y * b1 + v[2].uv.y * b2,
                    );
                    let s = sample(tex, u, vv);
                    for i in 0..4 {
                        src[i] *= s[i];
                    }
                }
                let d = &mut px[y * w + x];
                for i in 0..4 {
                    d[i] = src[i] + d[i] * (1.0 - src[3]);
                }
            }
        }
    }
}

/// Click-through tests: the real app, driven by its accessibility tree.
#[cfg(test)]
mod clickthrough {
    use crate::state::ActiveModal;
    use eframe::egui::{self, accesskit};
    use std::collections::HashMap;

    struct Harness {
        ctx: egui::Context,
        app: crate::NotesApp,
        frame: eframe::Frame,
        t: f64,
        nodes: HashMap<accesskit::NodeId, (String, egui::Rect)>,
        size: egui::Vec2,
        touch: bool,
        pixels: Option<(
            HashMap<egui::TextureId, super::Tex>,
            Vec<egui::epaint::ClippedPrimitive>,
            f32,
        )>,
    }

    impl Harness {
        fn new() -> Harness {
            Harness::sized(egui::vec2(1280.0, 800.0), None, false)
        }
        fn sized(size: egui::Vec2, ppp: Option<f32>, touch: bool) -> Harness {
            crate::i18n::set("en");
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let app = crate::NotesApp::new(
                &eframe::CreationContext::_new_kittest(ctx.clone()),
                Some(std::env::temp_dir().join("ln-click.png")),
            );
            let mut h = Harness {
                ctx,
                app,
                frame: eframe::Frame::_new_kittest(),
                t: 0.0,
                nodes: HashMap::new(),
                size,
                touch,
                pixels: ppp.map(|p| (HashMap::new(), vec![], p)),
            };
            if touch {
                h.app.st.canvas.input = crate::Input::Finger;
            }
            h.run(vec![]);
            h.run(vec![]);
            h
        }
        fn run(&mut self, events: Vec<egui::Event>) {
            use eframe::App;
            self.t += 1.0 / 60.0;
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.t),
                events,
                focused: true,
                ..Default::default()
            };
            if let Some((_, _, ppp)) = &self.pixels {
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(*ppp);
            }
            let mut out = self.ctx.run_ui(raw, |ui| self.app.ui(ui, &mut self.frame));
            if let Some((tex, prims, ppp)) = &mut self.pixels {
                for (id, deltas) in &out.textures_delta.set {
                    for d in deltas {
                        super::apply(tex, *id, d);
                    }
                }
                *prims = self
                    .ctx
                    .tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
                *ppp = out.pixels_per_point;
                for id in &out.textures_delta.free {
                    tex.remove(id);
                }
            }
            out.textures_delta.clear();
            if let Some(u) = out.platform_output.accesskit_update {
                for (id, node) in u.nodes {
                    if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                        self.nodes.insert(
                            id,
                            (
                                label.to_string(),
                                egui::Rect::from_min_max(
                                    egui::pos2(b.x0 as f32, b.y0 as f32),
                                    egui::pos2(b.x1 as f32, b.y1 as f32),
                                ),
                            ),
                        );
                    } else {
                        self.nodes.remove(&id);
                    }
                }
            }
        }
        fn click(&mut self, label: &str) {
            if !self.try_click(label) {
                panic!(
                    "no control named {label:?}; there are: {:?}",
                    self.nodes.values().map(|v| &v.0).collect::<Vec<_>>()
                );
            }
        }
        fn try_click(&mut self, label: &str) -> bool {
            let names = [label, crate::tr(label)];
            let top_left = |a: &egui::Rect, b: &egui::Rect| {
                (a.top(), a.left())
                    .partial_cmp(&(b.top(), b.left()))
                    .unwrap()
            };
            let exact = self
                .nodes
                .values()
                .filter(|(l, _)| names.contains(&l.as_str()))
                .map(|(_, r)| *r)
                .min_by(top_left);
            let Some(rect) = exact.or_else(|| {
                self.nodes
                    .values()
                    .filter(|(l, _)| names.iter().any(|n| l.starts_with(n)))
                    .map(|(_, r)| *r)
                    .min_by(top_left)
            }) else {
                return false;
            };
            let p = rect.center();
            let button = |pressed| egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let touch = |phase| egui::Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase,
                pos: p,
                force: None,
            };
            self.run(vec![egui::Event::PointerMoved(p)]);
            if self.touch {
                self.run(vec![touch(egui::TouchPhase::Start), button(true)]);
                self.run(vec![touch(egui::TouchPhase::End), button(false)]);
            } else {
                self.run(vec![button(true)]);
                self.run(vec![button(false)]);
            }
            self.run(vec![]);
            true
        }
        fn shot(&self, path: &std::path::Path) {
            use eframe::App;
            let Some((tex, prims, ppp)) = &self.pixels else {
                return;
            };
            let (w, h) = (
                (self.size.x * ppp).round() as usize,
                (self.size.y * ppp).round() as usize,
            );
            let mut px = vec![self.app.clear_color(&self.ctx.global_style().visuals); w * h];
            for p in prims {
                super::paint(&mut px, w, h, *ppp, p, tex);
            }
            let bytes: Vec<u8> = px
                .iter()
                .flat_map(|c| {
                    [c[0], c[1], c[2]]
                        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                        .into_iter()
                        .chain([255])
                })
                .collect();
            image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
        }
    }

    #[test]
    fn main_tasks_by_clicking() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = h.app.store.notebooks[h.app.nb].sections[h.app.sec]
            .pages
            .len();
        h.click(&format!("{}  Page", crate::icons::PLUS));
        assert_eq!(
            h.app.store.notebooks[h.app.nb].sections[h.app.sec]
                .pages
                .len(),
            before + 1
        );
        h.click("Insert");
        h.click("Checklist");
        let page = &h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg];
        assert!(page
            .blocks
            .iter()
            .any(|b| matches!(b.kind, crate::model::Kind::Checklist { .. })));
        h.click("Ideas");
        assert_eq!(
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].name,
            "Ideas"
        );
        h.click(crate::icons::QUESTION);
        assert!(h.app.st.modals.has_help());
    }

    #[test]
    fn tour_from_help_never_replaces_the_notes() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = h.app.store.notebooks.len();
        h.click(crate::icons::QUESTION);
        h.click("Show the welcome tour");
        h.run(vec![]);
        for _ in 0..10 {
            if h.nodes.values().any(|(l, _)| l == "Next") {
                h.click("Next");
            }
        }
        assert!(
            !h.nodes
                .values()
                .any(|(l, _)| l == "Start with an empty notebook"),
            "only offered on the first start"
        );
        h.click("Done");
        assert!(!h.app.st.modals.has_tour() && h.app.store.notebooks.len() == before);
    }

    /// A page with nothing on it, the mouse allowed to draw, the pen in hand.
    fn blank_page_with_pen(h: &mut Harness) {
        let page = h.app.page();
        page.blocks.clear();
        page.strokes.clear();
        h.app.st.p.draw_mouse = true;
        h.app.st.canvas.tool = crate::Tool::Pen;
        for _ in 0..30 {
            h.run(vec![]);
        }
    }

    fn write_a_line(h: &mut Harness, from: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        h.run(vec![egui::Event::PointerMoved(from)]);
        h.run(vec![button(true)]);
        for i in 1..10 {
            h.run(vec![egui::Event::PointerMoved(
                from + egui::vec2(i as f32 * 14.0, (i as f32 * 0.6).sin() * 10.0),
            )]);
        }
    }

    fn finish_the_line(h: &mut Harness, at: egui::Pos2) {
        h.run(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        for _ in 0..30 {
            h.run(vec![]);
        }
    }

    #[test]
    fn the_pen_toolbar_slides_away_while_writing_and_an_edge_tap_brings_it_back() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        let pill = h
            .app
            .st
            .canvas
            .dock
            .rect
            .expect("the pill is out with the pen in hand");
        assert!(h.app.st.canvas.dock.open);
        let from = egui::pos2(500.0, 300.0);
        assert!(
            !pill.contains(from),
            "the line starts away from the toolbar"
        );
        write_a_line(&mut h, from);
        assert!(h.app.st.canvas.current.is_some(), "the pen is writing");
        assert!(
            !h.app.st.canvas.dock.open,
            "the toolbar slid away at the first stroke"
        );
        finish_the_line(&mut h, from + egui::vec2(126.0, 0.0));
        assert_eq!(h.app.page().strokes.len(), 1, "the line was written");
        assert!(
            !h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_none(),
            "and stays away after the pen lifts"
        );
        h.click("Show the pen toolbar");
        for _ in 0..30 {
            h.run(vec![]);
        }
        assert!(h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_some());
        assert_eq!(
            h.app.st.canvas.tool,
            crate::Tool::Pen,
            "the tool did not change"
        );
    }

    #[test]
    fn with_auto_hide_off_the_toolbar_stays_out_while_writing() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_autohide = false;
        write_a_line(&mut h, egui::pos2(500.0, 300.0));
        assert!(h.app.st.canvas.current.is_some());
        finish_the_line(&mut h, egui::pos2(626.0, 300.0));
        assert!(h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_some());
    }

    #[test]
    fn the_edge_handle_in_type_mode_starts_drawing() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        for _ in 0..10 {
            h.run(vec![]);
        }
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Type);
        assert!(
            h.app.st.canvas.dock.rect.is_none(),
            "no pill over typed notes"
        );
        h.click("Show the pen toolbar");
        for _ in 0..30 {
            h.run(vec![]);
        }
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen);
        assert!(h.app.st.canvas.dock.rect.is_some());
        // the first pen button is the pen in hand; tapping Type goes back
        h.click("Type");
        for _ in 0..30 {
            h.run(vec![]);
        }
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Type);
        assert!(h.app.st.canvas.dock.rect.is_none());
    }

    #[test]
    fn a_quick_pen_is_picked_from_the_toolbar() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        h.app.st.p.pen = 0;
        let second = h.app.st.p.pens[1];
        h.click(&format!(
            "{}, size {:.1}",
            crate::tr(second.kind.name()),
            second.width
        ));
        assert_eq!(h.app.st.p.pen, 1);
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen);
        h.click("Eraser (E)");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Eraser);
        h.click("Select ink");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Lasso);
    }

    #[test]
    fn the_lasso_flyout_deletes_the_selection() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        let make = |id: u64| crate::model::Stroke {
            id,
            points: vec![
                [100.0 + id as f32 * 50.0, 200.0, 0.8],
                [140.0 + id as f32 * 50.0, 210.0, 0.8],
            ],
            color: [30, 30, 30, 255],
            width: 3.0,
            highlighter: false,
            pen: crate::model::PenKind::Fountain,
            t: 0.0,
        };
        h.app.page().strokes = vec![make(1), make(2)];
        h.app.st.canvas.tool = crate::Tool::Lasso;
        h.app.st.canvas.selected = vec![1];
        h.app.st.canvas.dock.flyout = true;
        for _ in 0..30 {
            h.run(vec![]);
        }
        h.click(&crate::icons::ti(crate::icons::TRASH, "Delete selection"));
        h.run(vec![]);
        assert_eq!(
            h.app
                .page()
                .strokes
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert!(h.app.st.canvas.selected.is_empty());
        assert!(
            h.app.st.canvas.dock.flyout,
            "the flyout stays for the next selection"
        );
    }

    /// The colours that paint on the page, taken from a rendering with the stroke and one without it.
    fn ink_pixels(h: &mut Harness) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
        use eframe::App;
        let size = |h: &Harness| {
            let (_, _, ppp) = h.pixels.as_ref().unwrap();
            (
                (h.size.x * ppp).round() as usize,
                (h.size.y * ppp).round() as usize,
            )
        };
        let capture = |h: &mut Harness| -> Vec<[u8; 3]> {
            for _ in 0..4 {
                h.run(vec![]);
            }
            let (tex, prims, ppp) = h.pixels.as_ref().unwrap();
            let (w, hgt) = size(h);
            let mut px = vec![h.app.clear_color(&h.ctx.global_style().visuals); w * hgt];
            for p in prims {
                super::paint(&mut px, w, hgt, *ppp, p, tex);
            }
            px.iter()
                .map(|c| [c[0], c[1], c[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
                .collect()
        };
        let strokes = std::mem::take(&mut h.app.page().strokes);
        let without = capture(h);
        h.app.page().strokes = strokes;
        let with = capture(h);
        (without, with)
    }

    #[test]
    fn dark_pages_paint_dark_ink_light_and_the_stored_colour_never_changes() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let luma = |c: [u8; 3]| 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
        let stored = [20u8, 24, 30, 255];
        let mut h = Harness::sized(egui::vec2(1000.0, 700.0), Some(1.0), false);
        // an empty page with one thick dark stroke on it, the toolbar out of the way
        h.app.st.p.ink_dock = false;
        {
            let page = h.app.page();
            page.blocks.clear();
            page.strokes = vec![crate::model::Stroke {
                id: 4242,
                points: (0..40)
                    .map(|i| [200.0 + i as f32 * 8.0, 260.0, 1.0])
                    .collect(),
                color: stored,
                width: 14.0,
                highlighter: false,
                pen: crate::model::PenKind::Ballpoint,
                t: 0.0,
            }];
        }
        let mut seen = vec![];
        for dark in [true, false, true] {
            h.app.st.p.dark = dark;
            crate::apply_prefs(&h.ctx, &h.app.st.p);
            let (without, with) = ink_pixels(&mut h);
            let changed: Vec<[u8; 3]> = with
                .iter()
                .zip(&without)
                .filter(|(a, b)| a != b)
                .map(|(a, _)| *a)
                .collect();
            assert!(
                changed.len() > 500,
                "the stroke was drawn ({} px)",
                changed.len()
            );
            // the page colour behind it
            let page = without[(260usize + 100) * 1000 + 300];
            let ink = *changed
                .iter()
                .max_by(|a, b| {
                    (luma(**a) - luma(page))
                        .abs()
                        .total_cmp(&(luma(**b) - luma(page)).abs())
                })
                .unwrap();
            seen.push((dark, luma(ink), luma(page)));
            assert_eq!(
                h.app.page().strokes[0].color,
                stored,
                "painting on {} changed the stored colour",
                if dark { "dark" } else { "light" }
            );
        }
        for (dark, ink, page) in seen {
            if dark {
                assert!(
                    ink > page + 60.0,
                    "light ink on the dark page: {ink} on {page}"
                );
            } else {
                assert!(
                    ink < page - 60.0,
                    "dark ink on the light page: {ink} on {page}"
                );
            }
        }
    }

    #[test]
    fn a_lasso_loop_selects_moves_and_deletes_ink() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.0), false);
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_dock = false;
        let make = |id: u64, x: f32| crate::model::Stroke {
            id,
            points: (0..12).map(|i| [x + i as f32 * 6.0, 150.0, 0.8]).collect(),
            color: [30, 30, 30, 255],
            width: 3.0,
            highlighter: false,
            pen: crate::model::PenKind::Fountain,
            t: 0.0,
        };
        h.app.page().strokes = vec![make(1, 300.0), make(2, 700.0)];
        h.app.st.canvas.tool = crate::Tool::Lasso;
        // where the page's origin is on screen: the strokes are the only difference between two renderings
        // (the first pair settles the page's fit-to-width zoom, the second one is measured)
        for _ in 0..40 {
            h.run(vec![]);
        }
        let _ = ink_pixels(&mut h);
        let (without, with) = ink_pixels(&mut h);
        let (mut left, mut top, mut right) = (usize::MAX, usize::MAX, 0usize);
        for (i, (a, b)) in with.iter().zip(&without).enumerate() {
            // only the dark ink on the page: the status line, rules and margins may change a little
            let (x, y) = (i % 1280, i / 1280);
            let dark = |c: &[u8; 3]| c[0] as u32 + c[1] as u32 + c[2] as u32;
            if dark(a) + 150 < dark(b) && x > 470 && (300..760).contains(&y) {
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
            }
        }
        assert!(left < 1280, "the strokes are on screen");
        // the page is zoomed to fit the window: the two strokes span 466 page units
        let k = (right - left) as f32 / 466.0;
        let o = egui::pos2(left as f32 - 300.0 * k, top as f32 - 149.0 * k);
        let at = |x: f32, y: f32| o + egui::vec2(x, y) * k;
        let button = |p, pressed| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        // a loop around the first stroke only
        let loop_pts = [
            (280.0, 110.0),
            (390.0, 110.0),
            (390.0, 190.0),
            (280.0, 190.0),
            (280.0, 112.0),
        ];
        h.run(vec![egui::Event::PointerMoved(at(
            loop_pts[0].0,
            loop_pts[0].1,
        ))]);
        h.run(vec![button(at(loop_pts[0].0, loop_pts[0].1), true)]);
        for (x, y) in &loop_pts[1..] {
            h.run(vec![egui::Event::PointerMoved(at(*x, *y))]);
        }
        h.run(vec![button(at(280.0, 112.0), false)]);
        h.run(vec![]);
        assert_eq!(
            h.app.st.canvas.selected,
            vec![1],
            "only the ink in the loop"
        );
        let before = h.app.page().strokes[0].points[0];
        // drag it
        let grab = at(330.0, 150.0);
        h.run(vec![egui::Event::PointerMoved(grab)]);
        h.run(vec![button(grab, true)]);
        for k in 1..=5 {
            h.run(vec![egui::Event::PointerMoved(
                grab + egui::vec2(10.0 * k as f32, 6.0 * k as f32),
            )]);
        }
        h.run(vec![button(grab + egui::vec2(50.0, 30.0), false)]);
        h.run(vec![]);
        let after = h.app.page().strokes[0].points[0];
        assert!(
            after[0] > before[0] + 20.0 && after[1] > before[1] + 10.0,
            "moved: {before:?} -> {after:?}"
        );
        assert_eq!(
            h.app.page().strokes[1].points[0][0],
            700.0,
            "the other stroke stayed"
        );
        assert_eq!(h.app.page().strokes[0].color, [30, 30, 30, 255]);
        // delete with the toolbar's Delete key
        key(&mut h, egui::Key::Delete, Default::default());
        h.run(vec![]);
        assert_eq!(
            h.app
                .page()
                .strokes
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![2]
        );
    }

    fn key(h: &mut Harness, key: egui::Key, modifiers: egui::Modifiers) {
        h.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        h.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }]);
    }

    #[test]
    fn undo_stays_on_the_page_in_front_and_esc_closes_windows() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let blocks = |h: &Harness, nb: usize, sec: usize, pg: usize| {
            h.app.store.notebooks[nb].sections[sec].pages[pg]
                .blocks
                .len()
        };
        h.click("Insert");
        h.click("Checklist");
        let (nb, sec, pg) = (h.app.nb, h.app.sec, h.app.pg);
        let with_list = blocks(&h, nb, sec, pg);
        h.app.st.canvas.editing = None;
        h.click("Ideas");
        key(&mut h, egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(blocks(&h, nb, sec, pg), with_list);
        // Esc pops stacked modals one layer at a time: Settings -> Trash -> Esc -> Settings -> Esc -> page
        h.click(crate::icons::SETTINGS);
        assert!(h.app.st.modals.has_settings());
        h.app.st.modals.push(ActiveModal::Trash);
        h.run(vec![]);
        assert!(h.app.st.modals.has_trash() && h.app.st.modals.has_settings());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.app.st.modals.has_trash() && h.app.st.modals.has_settings());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.app.st.modals.has_settings());
    }

    #[test]
    fn undo_after_a_nudge_keeps_the_typing() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.click("Insert");
        h.click("Checklist");
        let id = h
            .app
            .st
            .canvas
            .editing
            .expect("the new checklist is being edited");
        let block = |h: &Harness| {
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
                .blocks
                .iter()
                .find(|b| b.id == id)
                .cloned()
                .unwrap()
        };
        h.run(vec![egui::Event::Text("milk".into())]);
        h.run(vec![]);
        let typed = matches!(&block(&h).kind, crate::model::Kind::Checklist { items } if items.iter().any(|i| i.1.contains("milk")));
        let y = block(&h).pos[1];
        key(&mut h, egui::Key::ArrowDown, egui::Modifiers::ALT);
        assert!(block(&h).pos[1] > y, "Alt+↓ nudges the note");
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        key(&mut h, egui::Key::Z, egui::Modifiers::COMMAND);
        let b = block(&h);
        assert_eq!(b.pos[1], y, "undo puts it back");
        if typed {
            assert!(
                matches!(&b.kind, crate::model::Kind::Checklist { items } if items.iter().any(|i| i.1.contains("milk"))),
                "and keeps what was typed"
            );
        }
        assert!(typed, "the harness typed into the checklist");
    }

    #[test]
    fn the_toolbar_keeps_its_height() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for touch in [false, true] {
            let mut h = Harness::sized(egui::vec2(1280.0, 800.0), None, touch);
            let top = |h: &Harness| {
                h.nodes
                    .values()
                    .find(|(l, _)| *l == format!("{}  Page", crate::icons::PLUS))
                    .map(|(_, r)| r.top())
                    .expect("the page list's + Page")
            };
            let home = top(&h);
            for tab in ["Insert", "AI", "Study ·", "View", "Draw"] {
                h.click(tab);
                assert_eq!(top(&h), home, "the {tab} tab (touch: {touch})");
            }
            for tool in [
                crate::Tool::Pen,
                crate::Tool::Eraser,
                crate::Tool::Highlighter,
                crate::Tool::Lasso,
                crate::Tool::Type,
            ] {
                h.app.st.canvas.tool = tool;
                for _ in 0..6 {
                    h.run(vec![]);
                }
                assert_eq!(top(&h), home, "with {tool:?} in hand (touch: {touch})");
            }
            (
                h.app.st.p.pressure,
                h.app.st.canvas.force,
                h.app.st.canvas.tool,
            ) = (true, Some(0.5), crate::Tool::Pen);
            h.run(vec![]);
            h.run(vec![]);
            assert_eq!(top(&h), home, "with pen pressure (touch: {touch})");
        }
    }

    #[test]
    fn two_finger_tap_undoes() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let blocks = |h: &Harness| {
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
                .blocks
                .len()
        };
        let before = blocks(&h);
        h.click("Insert");
        h.click("Checklist");
        assert_eq!(blocks(&h), before + 1);
        let touch = |id: u64, x: f32, phase| egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(id),
            phase,
            pos: egui::pos2(x, 600.0),
            force: None,
        };
        h.run(vec![
            touch(1, 900.0, egui::TouchPhase::Start),
            touch(2, 1000.0, egui::TouchPhase::Start),
        ]);
        h.run(vec![
            touch(1, 900.0, egui::TouchPhase::End),
            touch(2, 1000.0, egui::TouchPhase::End),
        ]);
        assert_eq!(blocks(&h), before, "a quick two-finger tap undoes");
        h.click("Checklist");
        assert_eq!(blocks(&h), before + 1);
        h.run(vec![
            touch(1, 900.0, egui::TouchPhase::Start),
            touch(2, 1000.0, egui::TouchPhase::Start),
        ]);
        h.run(vec![
            touch(1, 900.0, egui::TouchPhase::Move),
            egui::Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(2),
                phase: egui::TouchPhase::Move,
                pos: egui::pos2(1000.0, 500.0),
                force: None,
            },
        ]);
        h.run(vec![
            touch(1, 900.0, egui::TouchPhase::End),
            touch(2, 1000.0, egui::TouchPhase::End),
        ]);
        assert_eq!(blocks(&h), before + 1);
    }

    #[test]
    fn pen_draws_on_first_attempt_and_escape_is_layered() {
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.st.p.draw_mouse = true;
        // Start editing a Checklist block, then switch to Draw tab (must auto-arm Pen and clear focus).
        h.click("Insert");
        h.click("Checklist");
        assert!(h.app.st.canvas.editing.is_some());
        h.click("Draw");
        assert_eq!(
            h.app.st.canvas.tool,
            crate::Tool::Pen,
            "clicking Draw from Type arms Pen"
        );
        let strokes_before = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
            .strokes
            .len();
        // Right-clicking in Pen mode must NOT create an ink dot.
        let pt = egui::pos2(680.0, 420.0);
        h.run(vec![
            egui::Event::PointerMoved(pt),
            egui::Event::PointerButton {
                pos: pt,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        h.run(vec![egui::Event::PointerButton {
            pos: pt,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
                .strokes
                .len(),
            strokes_before,
            "right-click must not draw"
        );
        // Attempt 1 primary stroke must draw immediately (no second attempt needed).
        h.run(vec![
            egui::Event::PointerMoved(pt),
            egui::Event::PointerButton {
                pos: pt,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        h.run(vec![egui::Event::PointerMoved(pt + egui::vec2(40.0, 15.0))]);
        h.run(vec![egui::Event::PointerButton {
            pos: pt + egui::vec2(40.0, 15.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
                .strokes
                .len(),
            strokes_before + 1,
            "Attempt 1 must create ink"
        );

        // Esc must step back one layer at a time (editing -> selected -> search), and respect busy LockPrompt.
        let drawn_id = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
            .strokes
            .last()
            .unwrap()
            .id;
        h.app.st.canvas.tool = crate::Tool::Lasso;
        h.app.st.canvas.selected = vec![drawn_id];
        h.app.st.nav.search = "sine".into();
        h.app.st.canvas.editing = Some(1);
        // Set directly before Esc (simulating active text edit + active selection/search layers).
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(
            h.app.st.canvas.editing.is_none()
                && !h.app.st.canvas.selected.is_empty()
                && !h.app.st.nav.search.is_empty()
        );
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.canvas.selected.is_empty() && !h.app.st.nav.search.is_empty());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.nav.search.is_empty());

        // LockPrompt cannot be dismissed by Esc while Argon2id encryption is pending.
        let (_tx, rx) = std::sync::mpsc::channel();
        h.app.st.locks.pending = Some(crate::state::PendingLockOp::Lock { section: 1, rx });
        h.app.st.modals.push(ActiveModal::LockPrompt(
            crate::locks::LockPrompt::for_section(1),
        ));
        h.run(vec![]);
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(
            matches!(h.app.st.modals.top(), Some(ActiveModal::LockPrompt(_))),
            "busy LockPrompt must block Esc"
        );
        h.app.st.locks.pending = None;
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.modals.is_empty(), "idle LockPrompt closes on Esc");
    }

    fn settings(h: &mut Harness, tab: u8) {
        h.app.st.modals.open_settings(tab);
    }

    fn tour(h: &mut Harness, step: usize) {
        h.try_click(crate::icons::QUESTION);
        h.try_click("Show the welcome tour");
        h.run(vec![]);
        for _ in 0..step {
            h.try_click("Next");
        }
    }

    /// Frames enough for the toolbar to have slid in, so the next change shows on its own.
    fn settle(h: &mut Harness) {
        for _ in 0..30 {
            h.run(vec![]);
        }
    }

    /// A few handwritten-looking lines on the open page: black, blue, a highlighter band.
    fn sample_ink(h: &mut Harness) {
        let wave = |x0: f32, y0: f32, n: usize, amp: f32| -> Vec<[f32; 3]> {
            (0..n)
                .map(|i| {
                    let t = i as f32;
                    [
                        x0 + t * 7.0,
                        y0 + (t * 0.5).sin() * amp + (t * 1.7).cos() * 2.0,
                        0.35 + 0.6 * ((t * 0.21).sin() * 0.5 + 0.5),
                    ]
                })
                .collect()
        };
        let mk = |id: u64, pts, color, width, highlighter| crate::model::Stroke {
            id,
            points: pts,
            color,
            width,
            highlighter,
            pen: crate::model::PenKind::Fountain,
            t: 0.0,
        };
        let page = h.app.page();
        page.blocks.clear();
        page.strokes = vec![
            mk(
                1,
                wave(60.0, 120.0, 46, 14.0),
                [20, 24, 30, 255],
                3.0,
                false,
            ),
            mk(
                2,
                wave(60.0, 190.0, 38, 10.0),
                [30, 41, 59, 255],
                3.0,
                false,
            ),
            mk(
                3,
                wave(60.0, 260.0, 30, 12.0),
                [37, 99, 235, 255],
                3.0,
                false,
            ),
            mk(
                4,
                wave(60.0, 330.0, 34, 6.0),
                [220, 38, 38, 255],
                3.0,
                false,
            ),
            mk(
                5,
                wave(80.0, 395.0, 40, 3.0),
                [253, 224, 71, 120],
                16.0,
                true,
            ),
        ];
    }

    /// Draws the main screens at laptop, narrow and phone sizes, light and dark, English and German, to
    /// look the layout over (not a check).
    #[test]
    #[ignore]
    fn render_gallery() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let only = std::env::var("LEAFNOTES_SHOTS_ONLY").unwrap_or_default();
        let _turn = crate::i18n::tests::LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        type Scene = (&'static str, fn(&mut Harness));
        let scenes: Vec<Scene> = vec![
            ("home", |_| {}),
            ("nav", |h| {
                h.app.st.p.show_nav = true;
            }),
            ("tab-insert", |h| {
                h.app.st.tab = crate::Tab::Insert;
                h.app.st.p.ribbon_open = true;
            }),
            ("tab-draw", |h| {
                h.app.st.tab = crate::Tab::Draw;
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.ribbon_open = true;
            }),
            ("dock", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
            }),
            ("dock-flyout", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                settle(h);
                h.app.st.canvas.dock.flyout = true;
            }),
            ("dock-hl", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Highlighter;
                settle(h);
                h.app.st.canvas.dock.flyout = true;
            }),
            ("dock-eraser", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Eraser;
                settle(h);
                h.app.st.canvas.dock.flyout = true;
            }),
            ("dock-away", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                // out first, so that the slide-away is the pen's doing, not a new tool
                for _ in 0..4 {
                    h.run(vec![]);
                }
                h.app.st.canvas.dock.open = false;
            }),
            ("dock-type", |h| {
                sample_ink(h);
            }),
            ("dock-left", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Lasso;
                h.app.st.p.ink_dock_edge = crate::chrome::ink_dock::Edge::Left;
                settle(h);
                h.app.st.canvas.dock.flyout = true;
            }),
            ("tab-ai", |h| {
                h.app.st.tab = crate::Tab::Ai;
                h.app.st.p.ribbon_open = true;
            }),
            ("tab-study", |h| {
                h.app.st.tab = crate::Tab::Study;
                h.app.st.p.ribbon_open = true;
            }),
            ("tab-view", |h| {
                h.app.st.tab = crate::Tab::View;
                h.app.st.p.ribbon_open = true;
            }),
            ("ai-pane", |h| {
                h.app.st.p.show_ai = true;
                h.app.st.p.show_nav = false;
            }),
            ("set0", |h| settings(h, 0)),
            ("set1", |h| settings(h, 1)),
            ("set2", |h| settings(h, 2)),
            ("set3", |h| settings(h, 3)),
            ("set4", |h| settings(h, 4)),
            ("set5", |h| settings(h, 5)),
            ("google", |h| {
                h.app.st.modals.open_settings(5);
                h.app.st.sync_st.settings.via = crate::sync::Via::Google;
                let (tx, rx) = std::sync::mpsc::channel();
                let (ptx, prx) = std::sync::mpsc::channel();
                std::mem::forget((tx, prx));
                h.app.st.sync_st.google_rx = Some((
                    "https://accounts.google.com/o/oauth2/v2/auth".into(),
                    rx,
                    ptx,
                ));
            }),
            ("switcher", |h| {
                key(h, egui::Key::K, egui::Modifiers::COMMAND);
                h.run(vec![egui::Event::Text("fou".into())]);
            }),
            ("commands", |h| {
                key(h, egui::Key::K, egui::Modifiers::COMMAND);
                h.run(vec![egui::Event::Text(">".into())]);
            }),
            ("search", |h| {
                key(h, egui::Key::F, egui::Modifiers::COMMAND);
                h.run(vec![]);
                h.run(vec![egui::Event::Text("sine".into())]);
            }),
            ("tour0", |h| tour(h, 0)),
            ("tour1", |h| tour(h, 1)),
            ("tour2", |h| tour(h, 2)),
            ("tour3", |h| tour(h, 3)),
            ("tour4", |h| tour(h, 4)),
            ("help", |h| {
                h.app.st.modals.push(ActiveModal::Help);
            }),
            ("shortcuts", |h| {
                h.app.st.modals.push(ActiveModal::Shortcuts);
            }),
            ("bin", |h| {
                h.app.st.modals.push(ActiveModal::Trash);
            }),
            ("history", |h| {
                let p = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone();
                let mut older = p.clone();
                older.title = format!("{} (earlier)", p.title);
                h.app.st.modals.push(ActiveModal::History {
                    page: p.id,
                    versions: vec![
                        (crate::now_secs() - 3600, older),
                        (crate::now_secs() - 600, p),
                    ],
                    sel: 0,
                });
            }),
            ("table", |h| {
                h.app.st.tab = crate::Tab::Insert;
                h.app.st.p.ribbon_open = true;
                h.run(vec![]);
                h.try_click("Table");
            }),
            ("checklist", |h| {
                h.app.st.tab = crate::Tab::Insert;
                h.app.st.p.ribbon_open = true;
                h.run(vec![]);
                h.try_click("Checklist");
            }),
            ("eq-edit", |h| {
                let id = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg]
                    .blocks
                    .iter()
                    .find(|b| matches!(b.kind, crate::model::Kind::Math { .. }))
                    .map(|b| b.id);
                h.app.st.canvas.editing = id;
            }),
            ("audio-bar", |h| {
                let (nb, sec, pg) = (h.app.nb, h.app.sec, h.app.pg);
                h.app.store.notebooks[nb].sections[sec].pages[pg]
                    .recordings
                    .push(crate::model::Recording {
                        id: 1,
                        file: "lecture.wav".into(),
                        start: 0.0,
                        secs: 95.0,
                    });
            }),
            ("study", |h| {
                h.app.start_review();
            }),
            ("deck", |h| {
                for (a, n) in h.app.store.notebooks.iter().enumerate() {
                    for (b, s) in n.sections.iter().enumerate() {
                        for (c, p) in s.pages.iter().enumerate() {
                            if p.kind == crate::model::PageKind::Deck {
                                (h.app.nb, h.app.sec, h.app.pg) = (a, b, c);
                                return;
                            }
                        }
                    }
                }
            }),
            ("lock-prompt", |h| {
                let sid = h.app.store.notebooks[h.app.nb].sections[h.app.sec].id;
                h.app.st.modals.push(ActiveModal::LockPrompt(
                    crate::locks::LockPrompt::for_section(sid),
                ));
            }),
            ("mic", |h| {
                h.app.st.modals.push(ActiveModal::MicPrompt);
            }),
            ("sync-ask", |h| {
                h.app.st.modals.push(ActiveModal::SyncAsk { pages: 14 });
            }),
            ("news", |h| {
                h.app.st.modals.push(ActiveModal::News);
            }),
            ("crash", |h| {
                h.app.st.modals.push(ActiveModal::Crash {
                    path: std::path::PathBuf::from("crash.txt"),
                    text: format!(
                        "Leaf Notes {}\npanicked at src/lib.rs:1",
                        crate::welcome::VERSION
                    ),
                });
            }),
        ];
        let configs = [
            ("lap", 1280.0, 800.0, 1.5, false, false, false, "en"),
            ("lapd", 1280.0, 800.0, 1.5, true, false, false, "en"),
            ("lapde", 1280.0, 800.0, 1.5, false, false, false, "de"),
            ("laphc", 1280.0, 800.0, 1.5, false, false, true, "en"),
            ("nar", 900.0, 700.0, 1.0, false, false, false, "en"),
            ("ai580", 580.0, 700.0, 1.0, false, false, false, "en"),
            ("land", 860.0, 412.0, 1.0, false, false, false, "en"),
            ("ph", 412.0, 880.0, 2.6, false, true, false, "en"),
            ("phd", 412.0, 880.0, 2.6, true, true, false, "en"),
            ("phde", 412.0, 880.0, 2.6, false, true, false, "de"),
            ("phfr", 360.0, 800.0, 2.0, false, true, false, "fr"),
        ];
        for (tag, w, hgt, ppp, dark, touch, hc, lang) in configs {
            if !only.is_empty() && !only.split(',').any(|o| o == tag) {
                continue;
            }
            for (name, scene) in &scenes {
                let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), touch);
                h.app.st.p.lang = lang.into();
                h.app.st.p.dark = dark;
                h.app.st.p.high_contrast = hc;
                crate::apply_prefs(&h.ctx, &h.app.st.p);
                crate::i18n::set(lang);
                for _ in 0..3 {
                    h.run(vec![]);
                }
                scene(&mut h);
                // 16 frames (~0.27 s) so egui's 0.2 s modal fade-in finishes cleanly before capturing.
                for _ in 0..16 {
                    h.run(vec![]);
                }
                h.shot(&dir.join(format!("{tag}-{name}.png")));
            }
        }
        crate::HIGH_CONTRAST.store(false, std::sync::atomic::Ordering::Relaxed);
        crate::i18n::set("en");
    }
}
