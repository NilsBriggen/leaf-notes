//! Draws the app without a window, for `--screenshot` when the window gets no frames
//! (a locked or blanked screen, a hidden session, a server). It runs the same app code for the
//! same number of frames and paints egui's triangles on the CPU, blending like the GPU renderer
//! does (premultiplied colours in gamma space).
use eframe::egui::{self, epaint, Color32, TextureId};
use std::collections::HashMap;
use std::path::Path;

/// A texture as plain pixels: width, height, premultiplied colours.
type Tex = (usize, usize, Vec<Color32>);

/// How `--screenshot` draws: `--size WxH` (points, i.e. dp), `--ppp N` (pixels per point) and `--touch`
/// (the finger/stylus layout of a phone or tablet). Giving any of them skips the window and draws headless,
/// so the picture is the same on every machine: it uses only egui's built-in fonts, not the system's.
/// `--toolbar [TAB]` draws with the toolbar unfolded (touch layouts start with it folded away; TAB is home, insert,
/// draw, ai, study or view) and `--sheet` also opens the phone's "More" sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShotOpts {
    pub size: egui::Vec2,
    pub ppp: f32,
    pub touch: bool,
    pub headless: bool,
    pub toolbar: Option<usize>,
    pub sheet: bool,
}

impl Default for ShotOpts {
    fn default() -> Self {
        ShotOpts { size: egui::vec2(1280.0, 800.0), ppp: 1.5, touch: false, headless: false, toolbar: None, sheet: false }
    }
}

impl ShotOpts {
    /// Reads `--size`, `--ppp`, `--touch`, `--headless`, `--toolbar` and `--sheet` from the command line.
    pub fn parse(args: &[String]) -> Result<ShotOpts, String> {
        let mut o = ShotOpts::default();
        let value = |flag: &str| -> Result<Option<&String>, String> {
            match args.iter().position(|a| a == flag) {
                None => Ok(None),
                Some(i) => args.get(i + 1).filter(|v| !v.starts_with("--")).map(Some).ok_or_else(|| format!("{flag} needs a value")),
            }
        };
        if let Some(i) = args.iter().position(|a| a == "--toolbar") {
            let tabs = ["home", "insert", "draw", "ai", "study", "view"];
            o.toolbar = Some(match args.get(i + 1).filter(|v| !v.starts_with("--")) {
                None => 0,
                Some(v) => tabs.iter().position(|t| t.eq_ignore_ascii_case(v)).ok_or_else(|| format!("--toolbar {v:?} is not one of {}", tabs.join(", ")))?,
            });
            o.headless = true;
        }
        if args.iter().any(|a| a == "--sheet") {
            o.sheet = true;
            o.toolbar.get_or_insert(0);
            o.headless = true;
        }
        if let Some(v) = value("--size")? {
            let (w, h) = v.split_once(['x', 'X']).ok_or_else(|| format!("--size wants WIDTHxHEIGHT (like 411x891), not {v:?}"))?;
            let dim = |s: &str| {
                s.trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite() && (100.0..=8192.0).contains(n))
                    .ok_or_else(|| format!("--size {v:?}: {s:?} is not a size between 100 and 8192"))
            };
            o.size = egui::vec2(dim(w)?, dim(h)?);
            o.headless = true;
        }
        if let Some(v) = value("--ppp")? {
            o.ppp = v
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|n| n.is_finite() && (0.5..=8.0).contains(n))
                .ok_or_else(|| format!("--ppp {v:?} is not a number between 0.5 and 8"))?;
            o.headless = true;
        }
        if args.iter().any(|a| a == "--touch") {
            o.touch = true;
            o.headless = true;
        }
        if args.iter().any(|a| a == "--headless") {
            o.headless = true;
        }
        Ok(o)
    }
}

/// Run the app for `frames` frames and save the last one as a PNG (see [`ShotOpts`]).
pub fn screenshot(path: &Path, frames: usize, opts: &ShotOpts) -> Result<(), String> {
    use eframe::App;
    let (size, ppp) = (opts.size, opts.ppp);
    crate::BUNDLED_FONTS_ONLY.store(std::env::var_os("LEAFNOTES_SYSTEM_FONTS").is_none(), std::sync::atomic::Ordering::Relaxed);
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = crate::NotesApp::new(&cc, Some(path.to_path_buf()));
    if opts.touch {
        app.st.canvas.input = crate::Input::Finger;
    }
    let mut frame = eframe::Frame::_new_kittest();
    let mut textures: HashMap<TextureId, Tex> = HashMap::new();
    let mut last = (vec![], ppp);
    for i in 0..frames.max(1) {
        if i == 8 {
            if let Some(t) = opts.toolbar {
                app.st.tab = [crate::Tab::Home, crate::Tab::Insert, crate::Tab::Draw, crate::Tab::Ai, crate::Tab::Study, crate::Tab::View][t];
                app.st.p.ribbon_open = true;
                app.st.nav.ribbon_sheet = opts.sheet;
                if app.st.tab == crate::Tab::Draw {
                    app.st.canvas.tool = crate::Tool::Pen;
                }
            }
        }
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(i as f64 / 60.0),
            predicted_dt: 1.0 / 60.0,
            focused: true,
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let mut out = ctx.run_ui(raw, |ui| app.ui(ui, &mut frame));
        for (id, deltas) in &out.textures_delta.set {
            for d in deltas {
                apply(&mut textures, *id, d);
            }
        }
        last = (ctx.tessellate(out.shapes, out.pixels_per_point), out.pixels_per_point);
        for id in &out.textures_delta.free {
            textures.remove(id);
        }
        out.textures_delta.clear();
    }
    let (prims, ppp) = last;
    let (w, h) = ((size.x * ppp).round() as usize, (size.y * ppp).round() as usize);
    let bg = app.clear_color(&ctx.global_style().visuals);
    let mut px = vec![bg; w * h];
    for p in &prims {
        paint(&mut px, w, h, ppp, p, &textures);
    }
    let bytes: Vec<u8> = px.iter().flat_map(|c| [c[0], c[1], c[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).into_iter().chain([255])).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())
}

/// Paints a piece of UI on its own (no app around it) to a PNG, to look at icons and ink at any scale
/// in light and dark.
#[cfg(test)]
pub(crate) fn paint_ui(path: &Path, size: egui::Vec2, ppp: f32, dark: bool, mut add: impl FnMut(&mut egui::Ui)) {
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
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let mut out = ctx.run_ui(raw, |ui| {
            egui::Frame::new().fill(ui.visuals().panel_fill).show(ui, |ui| {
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
    let (w, h) = ((size.x * ppp).round() as usize, (size.y * ppp).round() as usize);
    let [r, g, b, a] = ctx.global_style().visuals.panel_fill.to_array().map(|v| v as f32 / 255.0);
    let mut px = vec![[r, g, b, a]; w * h];
    for p in &last {
        paint(&mut px, w, h, ppp, p, &textures);
    }
    let bytes: Vec<u8> = px.iter().flat_map(|c| [c[0], c[1], c[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).into_iter().chain([255])).collect();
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
        let c = pixels[((y0 + dy).clamp(0.0, *th as f32 - 1.0) as usize) * tw + (x0 + dx).clamp(0.0, *tw as f32 - 1.0) as usize];
        [c.r(), c.g(), c.b(), c.a()].map(|v| v as f32 / 255.0)
    };
    let (a, b, c, d) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

fn paint(px: &mut [[f32; 4]], w: usize, h: usize, ppp: f32, p: &epaint::ClippedPrimitive, textures: &HashMap<TextureId, Tex>) {
    let epaint::Primitive::Mesh(mesh) = &p.primitive else {
        return;
    };
    let tex = textures.get(&mesh.texture_id);
    let cx0 = (p.clip_rect.min.x * ppp).floor().max(0.0) as usize;
    let cy0 = (p.clip_rect.min.y * ppp).floor().max(0.0) as usize;
    let cx1 = ((p.clip_rect.max.x * ppp).ceil().max(0.0) as usize).min(w);
    let cy1 = ((p.clip_rect.max.y * ppp).ceil().max(0.0) as usize).min(h);
    let edge = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    for t in mesh.indices.as_chunks::<3>().0 {
        let v = [t[0], t[1], t[2]].map(|i| &mesh.vertices[i as usize]);
        let q = v.map(|v| [v.pos.x * ppp, v.pos.y * ppp]);
        let area = edge(q[0], q[1], q[2]);
        if area.abs() < 1e-6 {
            continue;
        }
        let col = v.map(|v| [v.color.r(), v.color.g(), v.color.b(), v.color.a()].map(|c| c as f32 / 255.0));
        let x0 = q.iter().map(|p| p[0]).fold(f32::MAX, f32::min).floor().max(cx0 as f32) as usize;
        let x1 = (q.iter().map(|p| p[0]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cx1);
        let y0 = q.iter().map(|p| p[1]).fold(f32::MAX, f32::min).floor().max(cy0 as f32) as usize;
        let y1 = (q.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(cy1);
        for y in y0..y1 {
            for x in x0..x1 {
                // a pixel centre exactly on an edge two triangles share is drawn by one of them only (as a GPU's
                // fill rule does): nudged off the edge, or see-through ink showed a darker seam at every edge
                let c = [x as f32 + 0.5 + 1.0e-3, y as f32 + 0.5 + 0.7e-3];
                let (b0, b1) = (edge(q[1], q[2], c) / area, edge(q[2], q[0], c) / area);
                let b2 = 1.0 - b0 - b1;
                if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
                    continue;
                }
                let mut src: [f32; 4] = std::array::from_fn(|i| col[0][i] * b0 + col[1][i] * b1 + col[2][i] * b2);
                if let Some(tex) = tex {
                    let (u, vv) = (v[0].uv.x * b0 + v[1].uv.x * b1 + v[2].uv.x * b2, v[0].uv.y * b0 + v[1].uv.y * b1 + v[2].uv.y * b2);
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
        controls: HashMap<accesskit::NodeId, (accesskit::Role, String, egui::Rect)>,
        parent: HashMap<accesskit::NodeId, accesskit::NodeId>,
        all: HashMap<accesskit::NodeId, (accesskit::Role, String)>,
        clickable: std::collections::HashSet<accesskit::NodeId>,
        size: egui::Vec2,
        touch: bool,
        pixels: Option<(HashMap<egui::TextureId, super::Tex>, Vec<egui::epaint::ClippedPrimitive>, f32)>,
        /// What the plain text labels on screen say (egui keeps their text in the node's value, not its label).
        texts: HashMap<accesskit::NodeId, String>,
    }

    impl Harness {
        fn new() -> Harness {
            Harness::sized(egui::vec2(1280.0, 800.0), None, false)
        }
        fn sized(size: egui::Vec2, ppp: Option<f32>, touch: bool) -> Harness {
            crate::i18n::set("en");
            // layout numbers must not depend on which fonts the machine has
            crate::BUNDLED_FONTS_ONLY.store(std::env::var_os("LEAFNOTES_SYSTEM_FONTS").is_none(), std::sync::atomic::Ordering::Relaxed);
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let app = crate::NotesApp::new(&eframe::CreationContext::_new_kittest(ctx.clone()), Some(std::env::temp_dir().join("ln-click.png")));
            let mut h = Harness {
                ctx,
                app,
                frame: eframe::Frame::_new_kittest(),
                t: 0.0,
                nodes: HashMap::new(),
                controls: HashMap::new(),
                parent: HashMap::new(),
                all: HashMap::new(),
                clickable: Default::default(),
                size,
                touch,
                pixels: ppp.map(|p| (HashMap::new(), vec![], p)),
                texts: HashMap::new(),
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
                raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(*ppp);
            }
            self.app.raw_input_hook(&self.ctx, &mut raw);
            let mut out = self.ctx.run_ui(raw, |ui| self.app.ui(ui, &mut self.frame));
            if let Some((tex, prims, ppp)) = &mut self.pixels {
                for (id, deltas) in &out.textures_delta.set {
                    for d in deltas {
                        super::apply(tex, *id, d);
                    }
                }
                *prims = self.ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
                *ppp = out.pixels_per_point;
                for id in &out.textures_delta.free {
                    tex.remove(id);
                }
            }
            out.textures_delta.clear();
            if let Some(u) = out.platform_output.accesskit_update {
                // egui sends the whole tree every frame: what is not in it is gone
                self.controls.clear();
                self.texts.clear();
                for (id, node) in u.nodes {
                    if node.role() == accesskit::Role::Label {
                        if let Some(v) = node.value() {
                            self.texts.insert(id, v.to_string());
                        }
                    }
                    for c in node.children() {
                        self.parent.insert(*c, id);
                    }
                    if node.supports_action(accesskit::Action::Click) {
                        self.clickable.insert(id);
                    } else {
                        self.clickable.remove(&id);
                    }
                    self.all.insert(id, (node.role(), node.label().unwrap_or_default().to_string()));
                    if let Some(b) = node.bounds() {
                        let r = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                        if !node.is_hidden() {
                            self.controls.insert(id, (node.role(), node.label().unwrap_or_default().to_string(), r));
                        }
                    }
                    if let (Some(label), Some(b)) = (node.label(), node.bounds()) {
                        self.nodes.insert(
                            id,
                            (label.to_string(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))),
                        );
                    } else {
                        self.nodes.remove(&id);
                    }
                }
            }
        }
        fn click(&mut self, label: &str) {
            if !self.try_click(label) {
                panic!("no control named {label:?}; there are: {:?}", self.nodes.values().map(|v| &v.0).collect::<Vec<_>>());
            }
        }
        fn try_click(&mut self, label: &str) -> bool {
            let names = [label, crate::tr(label)];
            let top_left = |a: &egui::Rect, b: &egui::Rect| (a.top(), a.left()).partial_cmp(&(b.top(), b.left())).unwrap();
            let exact = self.nodes.values().filter(|(l, _)| names.contains(&l.as_str())).map(|(_, r)| *r).min_by(top_left);
            let Some(rect) = exact.or_else(|| self.nodes.values().filter(|(l, _)| names.iter().any(|n| l.starts_with(n))).map(|(_, r)| *r).min_by(top_left))
            else {
                return false;
            };
            let p = rect.center();
            let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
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
            let (w, h) = ((self.size.x * ppp).round() as usize, (self.size.y * ppp).round() as usize);
            let mut px = vec![self.app.clear_color(&self.ctx.global_style().visuals); w * h];
            for p in prims {
                super::paint(&mut px, w, h, *ppp, p, tex);
            }
            let bytes: Vec<u8> =
                px.iter().flat_map(|c| [c[0], c[1], c[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).into_iter().chain([255])).collect();
            image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
        }
    }

    #[test]
    fn main_tasks_by_clicking() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages.len();
        h.click("New page (Ctrl+N)");
        assert_eq!(h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages.len(), before + 1);
        // a new page starts in Type mode: the Checkbox pill of the tool bar puts a checklist on it
        h.click("Checkbox");
        let page = &h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg];
        assert!(page.blocks.iter().any(|b| matches!(b.kind, crate::model::Kind::Checklist { .. })));
        h.click("Ideas");
        assert_eq!(h.app.store.notebooks[h.app.nb].sections[h.app.sec].name, "Ideas");
        // help is a button in the Settings sheet
        h.click("Settings");
        h.click(crate::icons::QUESTION);
        assert!(h.app.st.modals.has_help());
    }

    #[test]
    fn tour_from_help_never_replaces_the_notes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = h.app.store.notebooks.len();
        h.click("Settings");
        h.click(crate::icons::QUESTION);
        h.run(vec![]);
        h.run(vec![]);
        h.click("Show the welcome tour");
        h.run(vec![]);
        for _ in 0..10 {
            if h.nodes.values().any(|(l, _)| l == "Next") {
                h.click("Next");
            }
        }
        assert!(!h.nodes.values().any(|(l, _)| l == "Start with an empty notebook"), "only offered on the first start");
        h.click("Done");
        assert!(!h.app.st.modals.has_tour() && h.app.store.notebooks.len() == before);
    }

    /// A phone on its side (860 x 412, a mouse): the compact layout with its floating pen toolbar.
    fn small() -> Harness {
        Harness::sized(egui::vec2(860.0, 412.0), None, false)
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
        let button = |pressed| egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        h.run(vec![egui::Event::PointerMoved(from)]);
        h.run(vec![button(true)]);
        for i in 1..10 {
            h.run(vec![egui::Event::PointerMoved(from + egui::vec2(i as f32 * 14.0, (i as f32 * 0.6).sin() * 10.0))]);
        }
    }

    fn finish_the_line(h: &mut Harness, at: egui::Pos2) {
        h.run(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        for _ in 0..30 {
            h.run(vec![]);
        }
    }

    /// A point on the paper of a 1280 x 800 window, clear of the notebooks and the page list.
    const PAGE_AT: egui::Pos2 = egui::pos2(760.0, 300.0);

    /// Where the page is on the screen: the page position under the screen point [`PAGE_AT`], and the zoom.
    /// Found by writing one short line and reading where it began.
    fn page_map(h: &mut Harness) -> (egui::Pos2, f32) {
        let at = PAGE_AT;
        write_a_line(h, at);
        finish_the_line(h, at + egui::vec2(126.0, 0.0));
        let p = h.app.page().strokes[0].points[0];
        h.app.page().strokes.clear();
        h.app.st.undo.clear();
        (egui::pos2(p[0], p[1]), h.app.st.canvas.zoom_now)
    }

    fn at_page(map: (egui::Pos2, f32), p: egui::Pos2) -> egui::Pos2 {
        egui::pos2(PAGE_AT.x + (p.x - map.0.x) * map.1, PAGE_AT.y + (p.y - map.0.y) * map.1)
    }

    fn press(h: &mut Harness, at: egui::Pos2) {
        h.run(vec![egui::Event::PointerMoved(at)]);
        h.run(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
    }

    fn release(h: &mut Harness, at: egui::Pos2) {
        h.run(vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        h.run(vec![]);
    }

    #[test]
    fn a_pen_against_the_ruler_draws_dead_straight() {
        use crate::canvas::ruler::THICK;
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        let map = page_map(&mut h);
        let centre = map.0 + egui::vec2(200.0, 80.0);
        let r = &mut h.app.st.canvas.ruler;
        (r.on, r.center, r.angle) = (true, Some(centre), 0.0);
        settle(&mut h);
        // the same shaky line, once beside the ruler and once far from it
        let top = centre.y - THICK / 2.0;
        let from = at_page(map, egui::pos2(map.0.x + 40.0, top - 6.0));
        write_a_line(&mut h, from);
        finish_the_line(&mut h, from + egui::vec2(126.0, 0.0));
        let far = at_page(map, egui::pos2(map.0.x + 40.0, centre.y + 260.0));
        write_a_line(&mut h, far);
        finish_the_line(&mut h, far + egui::vec2(126.0, 0.0));
        let strokes = h.app.page().strokes.clone();
        assert_eq!(strokes.len(), 2);
        let along: Vec<f32> = strokes[0].points.iter().map(|p| p[1]).collect();
        assert!(along.len() >= 2);
        assert!(along.iter().all(|y| (y - top).abs() < 0.01), "against the edge: {along:?}");
        let free: Vec<f32> = strokes[1].points.iter().map(|p| p[1]).collect();
        let spread = free.iter().cloned().fold(f32::MIN, f32::max) - free.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread > 2.0, "away from the ruler the hand's wobble stays");
    }

    #[test]
    fn a_finger_moves_the_ruler_the_knob_turns_it_and_the_cross_puts_it_away() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        let map = page_map(&mut h);
        let centre = map.0 + egui::vec2(150.0, 100.0);
        let r = &mut h.app.st.canvas.ruler;
        (r.on, r.center, r.angle) = (true, Some(centre), 0.0);
        // the mouse works as usual here (it does not draw): it moves the ruler, and no ink comes of it
        h.app.st.p.draw_mouse = false;
        settle(&mut h);
        let grab = at_page(map, centre);
        press(&mut h, grab);
        for i in 1..=4 {
            h.run(vec![egui::Event::PointerMoved(grab + egui::vec2(15.0 * i as f32, 8.0 * i as f32))]);
        }
        release(&mut h, grab + egui::vec2(60.0, 32.0));
        let moved = h.app.st.canvas.ruler.center.unwrap();
        let k = h.app.st.canvas.zoom_now;
        assert!(
            (moved.x - centre.x - 60.0 / k).abs() < 1.0 && (moved.y - centre.y - 32.0 / k).abs() < 1.0,
            "moved by the drag: {centre:?} to {moved:?} at zoom {k}"
        );
        assert!(h.app.page().strokes.is_empty(), "moving the ruler leaves no ink");
        // the knob at the end turns it: drag it to straight below the middle
        let knob = at_page(map, h.app.st.canvas.ruler.knob());
        let below = at_page(map, moved + egui::vec2(0.0, 300.0));
        press(&mut h, knob);
        h.run(vec![egui::Event::PointerMoved((knob + below.to_vec2()) / 2.0)]);
        h.run(vec![egui::Event::PointerMoved(below)]);
        release(&mut h, below);
        assert_eq!(h.app.st.canvas.ruler.degrees(), 90, "turned upright, clicked into place");
        assert_eq!(h.app.st.canvas.ruler.center, Some(moved), "turning does not move it");
        // the cross at the other end puts it away
        let cross = at_page(map, h.app.st.canvas.ruler.close());
        press(&mut h, cross);
        release(&mut h, cross);
        assert!(!h.app.st.canvas.ruler.on);
    }

    #[test]
    fn the_toolbar_has_a_ruler_that_comes_and_goes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        assert!(!h.app.st.canvas.ruler.on);
        h.click("Ruler: draw along its edge; drag to move, knob to turn");
        settle(&mut h);
        assert!(h.app.st.canvas.ruler.on);
        assert!(h.app.st.canvas.ruler.center.is_some(), "it appears in the middle of the view");
        h.click("Ruler: draw along its edge; drag to move, knob to turn");
        assert!(!h.app.st.canvas.ruler.on);
    }

    fn fingers(h: &mut Harness, n: u64, phase: egui::TouchPhase) {
        h.run(
            (0..n)
                .map(|id| egui::Event::Touch {
                    device_id: egui::TouchDeviceId(1),
                    id: egui::TouchId(10 + id),
                    phase,
                    pos: egui::pos2(800.0 + id as f32 * 70.0, 420.0),
                    force: None,
                })
                .collect(),
        );
    }

    #[test]
    fn a_two_finger_tap_undoes_and_a_three_finger_tap_redoes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        write_a_line(&mut h, PAGE_AT);
        finish_the_line(&mut h, PAGE_AT + egui::vec2(126.0, 0.0));
        assert_eq!(h.app.page().strokes.len(), 1);
        // two fingers touch down together and lift together
        fingers(&mut h, 2, egui::TouchPhase::Start);
        h.run(vec![]);
        fingers(&mut h, 2, egui::TouchPhase::End);
        assert_eq!(h.app.page().strokes.len(), 0, "undone");
        // a three-finger tap brings it back
        fingers(&mut h, 3, egui::TouchPhase::Start);
        h.run(vec![]);
        fingers(&mut h, 3, egui::TouchPhase::End);
        assert_eq!(h.app.page().strokes.len(), 1, "redone");
        // fingers that stay down and drag are a scroll or a pinch: nothing is undone
        fingers(&mut h, 2, egui::TouchPhase::Start);
        h.run(
            (0..2)
                .map(|id| egui::Event::Touch {
                    device_id: egui::TouchDeviceId(1),
                    id: egui::TouchId(10 + id),
                    phase: egui::TouchPhase::Move,
                    pos: egui::pos2(800.0 + id as f32 * 70.0, 520.0),
                    force: None,
                })
                .collect(),
        );
        fingers(&mut h, 2, egui::TouchPhase::End);
        assert_eq!(h.app.page().strokes.len(), 1, "a drag is not a tap");
    }

    #[test]
    fn the_background_picker_puts_a_paper_on_the_page_and_undo_takes_it_off() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        blank_page_with_pen(&mut h);
        h.app.page().paper = crate::Paper::Plain;
        h.click("Page background");
        settle(&mut h);
        assert!(h.app.st.canvas.dock.paper_open, "the sheet opened");
        h.click("Dot grid");
        settle(&mut h);
        assert!(h.app.page().paper == crate::Paper::Dots, "the page has dots");
        assert!(!h.app.st.canvas.dock.paper_open, "the sheet put itself away");
        // it is saved with the page, and one undo gives the blank page back
        let json = serde_json::to_string(&*h.app.page()).unwrap();
        assert!(json.contains("\"paper\":\"Dots\""), "{json}");
        assert!(h.app.undo(false));
        assert!(h.app.page().paper == crate::Paper::Plain);
        assert!(h.app.undo(true));
        assert!(h.app.page().paper == crate::Paper::Dots, "and redo again");
        // choosing the paper the page already has changes nothing
        let steps = h.app.st.undo.len();
        h.click("Page background");
        settle(&mut h);
        h.click("Dot grid");
        settle(&mut h);
        assert_eq!(h.app.st.undo.len(), steps);
    }

    #[test]
    fn a_press_elsewhere_closes_the_picker_and_the_options_sheet_replaces_it() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        blank_page_with_pen(&mut h);
        h.click("Page background");
        settle(&mut h);
        assert!(h.app.st.canvas.dock.paper_open);
        // one sheet at a time
        h.click("Colour, size and toolbar options");
        settle(&mut h);
        assert!(h.app.st.canvas.dock.flyout && !h.app.st.canvas.dock.paper_open);
        h.click("Page background");
        settle(&mut h);
        assert!(h.app.st.canvas.dock.paper_open && !h.app.st.canvas.dock.flyout);
        // a press on the page puts it away
        press(&mut h, egui::pos2(120.0, 150.0));
        release(&mut h, egui::pos2(120.0, 150.0));
        assert!(!h.app.st.canvas.dock.paper_open);
    }

    #[test]
    fn predicted_ink_runs_ahead_of_the_pen_but_only_on_the_screen() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.0), false);
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_autohide = false;
        let from = egui::pos2(760.0, 450.0);
        write_a_line(&mut h, from);
        let live = h.app.st.canvas.current.clone().expect("the pen is writing");
        let last = *live.points.last().unwrap();
        assert!(h.app.st.canvas.trace.fresh(h.t));
        let ahead = h.app.st.canvas.trace.predict(crate::canvas::predict::LEAD, 100.0);
        assert!(!ahead.is_empty(), "the pen is moving fast");
        assert!(ahead.iter().all(|p| p.x > last[0]) && ahead.windows(2).all(|w| w[1].x > w[0].x), "heading the way the line goes: {ahead:?} after {last:?}");
        // what is on the screen with and without it: only the tip differs, and only past the last point
        let dir = std::env::temp_dir();
        let (on, off) = (dir.join("ln-predict-on.png"), dir.join("ln-predict-off.png"));
        h.shot(&on);
        h.app.st.p.predict_ink = false;
        h.run(vec![]);
        h.shot(&off);
        let (a, b) = (image::open(&on).unwrap().to_rgba8(), image::open(&off).unwrap().to_rgba8());
        let ahead_px = a.enumerate_pixels().filter(|(x, y, p)| *x > 892 && b.get_pixel(*x, *y) != *p).count();
        assert!(ahead_px > 10, "ink was drawn beyond where the pen has been: {ahead_px}");
        // the saved stroke is exactly the points the pen gave
        let drawn = h.app.st.canvas.current.clone().unwrap().points;
        finish_the_line(&mut h, from + egui::vec2(126.0, 0.0));
        let saved = h.app.page().strokes.clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].points, drawn, "nothing predicted was kept");
    }

    #[test]
    fn a_pen_hovering_over_the_page_shows_a_ring_the_size_of_its_line() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.0), false);
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_autohide = false;
        let dir = std::env::temp_dir();
        let (bare, ring) = (dir.join("ln-ring-off.png"), dir.join("ln-ring-on.png"));
        h.run(vec![egui::Event::PointerGone]);
        h.run(vec![]);
        h.shot(&bare);
        // the pen comes close without touching
        let over = egui::pos2(700.0, 330.0);
        h.run(vec![egui::Event::PointerMoved(over)]);
        h.run(vec![egui::Event::PointerMoved(over + egui::vec2(1.0, 0.0))]);
        h.shot(&ring);
        let (a, b) = (image::open(&bare).unwrap().to_rgba8(), image::open(&ring).unwrap().to_rgba8());
        let changed: Vec<(u32, u32)> = a.enumerate_pixels().filter(|(x, y, p)| b.get_pixel(*x, *y) != *p).map(|(x, y, _)| (x, y)).collect();
        assert!(!changed.is_empty(), "a ring appeared");
        let near = changed.iter().all(|(x, y)| (*x as f32 - 701.0).hypot(*y as f32 - 330.0) < 40.0);
        assert!(near, "and only around the pen, not elsewhere on the page");
        assert!(h.app.page().strokes.is_empty(), "hovering writes nothing");
    }

    #[test]
    fn the_pen_toolbar_slides_away_while_writing_and_an_edge_tap_brings_it_back() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        blank_page_with_pen(&mut h);
        let pill = h.app.st.canvas.dock.rect.expect("the pill is out with the pen in hand");
        assert!(h.app.st.canvas.dock.open);
        let from = egui::pos2(150.0, 200.0);
        assert!(!pill.contains(from), "the line starts away from the toolbar");
        write_a_line(&mut h, from);
        assert!(h.app.st.canvas.current.is_some(), "the pen is writing");
        assert!(!h.app.st.canvas.dock.open, "the toolbar slid away at the first stroke");
        finish_the_line(&mut h, from + egui::vec2(126.0, 0.0));
        assert_eq!(h.app.page().strokes.len(), 1, "the line was written");
        assert!(!h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_none(), "and stays away after the pen lifts");
        h.click("Show the pen toolbar");
        for _ in 0..30 {
            h.run(vec![]);
        }
        assert!(h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_some());
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen, "the tool did not change");
    }

    #[test]
    fn with_auto_hide_off_the_toolbar_stays_out_while_writing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_autohide = false;
        write_a_line(&mut h, egui::pos2(150.0, 200.0));
        assert!(h.app.st.canvas.current.is_some());
        finish_the_line(&mut h, egui::pos2(276.0, 200.0));
        assert!(h.app.st.canvas.dock.open && h.app.st.canvas.dock.rect.is_some());
    }

    #[test]
    fn the_edge_handle_in_type_mode_starts_drawing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        for _ in 0..10 {
            h.run(vec![]);
        }
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Type);
        assert!(h.app.st.canvas.dock.rect.is_none(), "no pill over typed notes");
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
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = small();
        blank_page_with_pen(&mut h);
        h.app.st.p.pen = 0;
        let second = h.app.st.p.pens[1];
        h.click(&format!("{}, size {:.1}", crate::tr(second.kind.name()), second.width));
        assert_eq!(h.app.st.p.pen, 1);
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen);
        h.click("Eraser (E)");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Eraser);
        h.click("Select ink");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Lasso);
    }

    /// The capsule bar: tools, three colours and three widths right in the bar, and a second tap for the rest.
    #[test]
    fn the_tool_bar_picks_tools_colours_and_widths_in_place() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        h.click("Teal");
        assert_eq!(h.app.st.pen().color, [15, 118, 110, 255], "the teal dot inks the pen in hand");
        h.click("Thick");
        assert_eq!(h.app.st.pen().width, 4.5);
        h.click("Fine");
        assert_eq!(h.app.st.pen().width, 1.5);
        h.click("Highlighter (H). Tap again for more colours and the size");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Highlighter);
        h.click("Green");
        assert_eq!(h.app.st.p.hl_color, [134, 239, 172, 120]);
        h.click("Eraser (E). Tap again for its size and what it erases");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Eraser);
        h.click("Whole stroke");
        assert!(!h.app.st.p.erase_partial);
        h.click("Select ink (L): draw a loop around it, then drag, recolour or copy it");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Lasso);
        // the pen again, then a second tap: its settings open under it, with My pens
        h.click("Pen (P). Tap again for every colour, the pen kind and pressure");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen);
        assert!(!h.app.st.canvas.dock.flyout);
        h.click("Pen (P). Tap again for every colour, the pen kind and pressure");
        settle(&mut h);
        assert!(h.app.st.canvas.dock.flyout, "the second tap opens the pen's settings");
        // a press on the page puts them away
        press(&mut h, egui::pos2(900.0, 600.0));
        release(&mut h, egui::pos2(900.0, 600.0));
        assert!(!h.app.st.canvas.dock.flyout);
        // Type and back: the pen in hand comes back
        h.click("Type");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Type);
        h.click("Pen");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen);
    }

    #[test]
    fn the_lasso_flyout_deletes_the_selection() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        blank_page_with_pen(&mut h);
        let make = |id: u64| crate::model::Stroke {
            audio: None,
            id,
            points: vec![[100.0 + id as f32 * 50.0, 200.0, 0.8], [140.0 + id as f32 * 50.0, 210.0, 0.8]],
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
        assert_eq!(h.app.page().strokes.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
        assert!(h.app.st.canvas.selected.is_empty());
        assert!(h.app.st.canvas.dock.flyout, "the flyout stays for the next selection");
    }

    /// The colours that paint on the page, taken from a rendering with the stroke and one without it.
    fn ink_pixels(h: &mut Harness) -> (Vec<[u8; 3]>, Vec<[u8; 3]>) {
        use eframe::App;
        let size = |h: &Harness| {
            let (_, _, ppp) = h.pixels.as_ref().unwrap();
            ((h.size.x * ppp).round() as usize, (h.size.y * ppp).round() as usize)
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
            px.iter().map(|c| [c[0], c[1], c[2]].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect()
        };
        let strokes = std::mem::take(&mut h.app.page().strokes);
        let without = capture(h);
        h.app.page().strokes = strokes;
        let with = capture(h);
        (without, with)
    }

    #[test]
    fn dark_pages_paint_dark_ink_light_and_the_stored_colour_never_changes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let luma = |c: [u8; 3]| 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
        let stored = [20u8, 24, 30, 255];
        let mut h = Harness::sized(egui::vec2(1000.0, 700.0), Some(1.0), false);
        // an empty page with one thick dark stroke on it, the toolbar out of the way
        h.app.st.p.ink_dock = false;
        {
            let page = h.app.page();
            page.blocks.clear();
            page.strokes = vec![crate::model::Stroke {
                audio: None,
                id: 4242,
                points: (0..40).map(|i| [200.0 + i as f32 * 8.0, 260.0, 1.0]).collect(),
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
            let changed: Vec<([u8; 3], [u8; 3])> = with.iter().zip(&without).filter(|(a, b)| a != b).map(|(a, b)| (*a, *b)).collect();
            assert!(changed.len() > 500, "the stroke was drawn ({} px)", changed.len());
            // the pixel the stroke changed most, and what it was before: the page colour behind it
            let (ink, page) = *changed.iter().max_by(|a, b| (luma(a.0) - luma(a.1)).abs().total_cmp(&(luma(b.0) - luma(b.1)).abs())).unwrap();
            seen.push((dark, luma(ink), luma(page)));
            assert_eq!(h.app.page().strokes[0].color, stored, "painting on {} changed the stored colour", if dark { "dark" } else { "light" });
        }
        for (dark, ink, page) in seen {
            if dark {
                assert!(ink > page + 60.0, "light ink on the dark page: {ink} on {page}");
            } else {
                assert!(ink < page - 60.0, "dark ink on the light page: {ink} on {page}");
            }
        }
    }

    #[test]
    fn a_lasso_loop_selects_moves_and_deletes_ink() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.0), false);
        blank_page_with_pen(&mut h);
        h.app.st.p.ink_dock = false;
        let make = |id: u64, x: f32| crate::model::Stroke {
            audio: None,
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
        let button = |p, pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // a loop around the first stroke only
        let loop_pts = [(280.0, 110.0), (390.0, 110.0), (390.0, 190.0), (280.0, 190.0), (280.0, 112.0)];
        h.run(vec![egui::Event::PointerMoved(at(loop_pts[0].0, loop_pts[0].1))]);
        h.run(vec![button(at(loop_pts[0].0, loop_pts[0].1), true)]);
        for (x, y) in &loop_pts[1..] {
            h.run(vec![egui::Event::PointerMoved(at(*x, *y))]);
        }
        h.run(vec![button(at(280.0, 112.0), false)]);
        h.run(vec![]);
        assert_eq!(h.app.st.canvas.selected, vec![1], "only the ink in the loop");
        let before = h.app.page().strokes[0].points[0];
        // drag it
        let grab = at(330.0, 150.0);
        h.run(vec![egui::Event::PointerMoved(grab)]);
        h.run(vec![button(grab, true)]);
        for k in 1..=5 {
            h.run(vec![egui::Event::PointerMoved(grab + egui::vec2(10.0 * k as f32, 6.0 * k as f32))]);
        }
        h.run(vec![button(grab + egui::vec2(50.0, 30.0), false)]);
        h.run(vec![]);
        let after = h.app.page().strokes[0].points[0];
        assert!(after[0] > before[0] + 20.0 && after[1] > before[1] + 10.0, "moved: {before:?} -> {after:?}");
        assert_eq!(h.app.page().strokes[1].points[0][0], 700.0, "the other stroke stayed");
        assert_eq!(h.app.page().strokes[0].color, [30, 30, 30, 255]);
        // delete with the toolbar's Delete key
        key(&mut h, egui::Key::Delete, Default::default());
        h.run(vec![]);
        assert_eq!(h.app.page().strokes.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
    }

    fn key(h: &mut Harness, key: egui::Key, modifiers: egui::Modifiers) {
        h.run(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        h.run(vec![egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
    }

    #[test]
    fn undo_stays_on_the_page_in_front_and_esc_closes_windows() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let blocks = |h: &Harness, nb: usize, sec: usize, pg: usize| h.app.store.notebooks[nb].sections[sec].pages[pg].blocks.len();
        insert_checklist(&mut h);
        let (nb, sec, pg) = (h.app.nb, h.app.sec, h.app.pg);
        let with_list = blocks(&h, nb, sec, pg);
        h.app.st.canvas.editing = None;
        h.click("Ideas");
        key(&mut h, egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(blocks(&h, nb, sec, pg), with_list);
        // Esc pops stacked modals one layer at a time: Settings -> Trash -> Esc -> Settings -> Esc -> page
        h.click("Settings");
        assert!(h.app.st.modals.has_settings());
        h.app.st.modals.push(ActiveModal::Trash);
        h.run(vec![]);
        assert!(h.app.st.modals.has_trash() && h.app.st.modals.has_settings());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.app.st.modals.has_trash() && h.app.st.modals.has_settings());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.app.st.modals.has_settings());
    }

    // ---- 0.9.0 point-in-time restore: the page timeline and the shared copy's trash ----

    /// The current page with two typed notes, so an earlier moment (only the first) differs from now.
    fn two_notes(h: &mut Harness) -> crate::Page {
        let p = &mut h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg];
        p.blocks.clear();
        p.strokes.clear();
        p.title = "Lecture 4".into();
        for (y, t) in [(10.0, "first words of the lecture"), (60.0, "added in the second hour")] {
            p.blocks.push(crate::model::block(10.0, y, 300.0, crate::model::Kind::Text { text: t.into(), heading: 0 }));
        }
        p.clone()
    }

    fn pages(h: &Harness) -> Vec<&crate::Page> {
        h.app.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).collect()
    }

    #[test]
    fn a_moment_of_the_timeline_comes_back_as_a_copy_next_to_the_page() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let page = two_notes(&mut h);
        let before = pages(&h).len();
        h.app.st.modals.push(ActiveModal::History(Box::new(crate::page_history::demo(&page))));
        for _ in 0..4 {
            h.run(vec![]);
        }
        // the oldest moment: three hours ago, only the first note
        h.click("3 h ago");
        h.click(&crate::icons::ti(crate::icons::RESTORE, "Restore as copy"));
        h.run(vec![]);
        assert!(!h.app.st.modals.has_history(), "the dialog closes after restoring");
        assert_eq!(pages(&h).len(), before + 1, "one page more, none replaced");
        let (a, b, c) = h.app.locate(page.id).expect("the page itself is still there");
        let sec = &h.app.store.notebooks[a].sections[b];
        assert_eq!(sec.pages[c].plain_text(), page.plain_text(), "the page itself is untouched");
        let copy = &sec.pages[c + 1];
        assert_eq!(copy.title, format!("{} (restored)", page.title), "the copy goes right after the page");
        assert!(copy.plain_text().contains("first words") && !copy.plain_text().contains("second hour"), "{}", copy.plain_text());
        assert_ne!(copy.blocks[0].id, page.blocks[0].id, "the copy has ids of its own");
        assert_eq!((h.app.nb, h.app.sec, h.app.pg), (a, b, c + 1), "and is opened");
        assert!(h.app.st.dirty && h.app.st.full_save, "saved and synced like any edit");
        assert_eq!(h.app.st.status, "Restored as a new page, next to the original. Nothing else was changed.");
    }

    #[test]
    fn the_bin_opens_a_deleted_pages_timeline_on_top_of_itself() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let page = two_notes(&mut h);
        let (nb, sec) = (h.app.store.notebooks[h.app.nb].id, h.app.store.notebooks[h.app.nb].sections[h.app.sec].id);
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages.retain(|p| p.id != page.id);
        h.app.store.trash.push(crate::model::Trashed {
            label: page.title.clone(),
            deleted: crate::now_secs(),
            item: crate::model::TrashItem::Page { notebook: nb, section: sec, page: page.clone() },
            at: None,
        });
        h.app.st.modals.push(ActiveModal::Trash);
        h.run(vec![]);
        h.run(vec![]);
        h.click(crate::icons::CLOCK_HISTORY);
        for _ in 0..3 {
            h.run(vec![]);
        }
        assert!(h.app.st.modals.has_history() && h.app.st.modals.has_trash(), "the history opens over the bin");
        let Some(ActiveModal::History(hist)) = h.app.st.modals.pop() else { unreachable!() };
        assert_eq!((hist.page, hist.tab), (page.id, 1), "on the timeline: a saved version can't go back into a deleted page");
        h.app.st.modals.push(ActiveModal::History(hist));
        // nothing on disk in a test: the timeline says there is none
        h.run(vec![]);
        assert!(h.texts.values().any(|t| t == "No history for this page."), "{:?}", h.texts.values().collect::<Vec<_>>());
        // syncing is off in a test: the timeline is only recorded while it is on, and says so
        assert!(h.texts.values().any(|t| t.starts_with("The timeline is recorded while syncing is on.")), "{:?}", h.texts.values().collect::<Vec<_>>());
        assert!(!h.texts.values().any(|t| t == "Every change made on this device."), "no promise of a timeline that never comes");
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.app.st.modals.has_history() && h.app.st.modals.has_trash(), "Esc goes back to the bin");
        // a deleted page's copy goes into its old section, and the message names it (no original to be next to)
        let name = h.app.store.notebooks.iter().flat_map(|n| &n.sections).find(|s| s.id == sec).unwrap().name.clone();
        assert!(h.app.insert_restored_copy(page.clone()));
        assert_eq!(h.app.st.status, format!("Restored as a new page in the section “{name}”. Nothing else was changed."));
    }

    #[test]
    fn a_page_from_the_shared_copys_trash_comes_back_as_a_copy() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = pages(&h).len();
        let mut gone = crate::Page::new("Lab notes");
        gone.blocks.push(crate::model::block(10.0, 10.0, 300.0, crate::model::Kind::Text { text: "titration results".into(), heading: 0 }));
        let t = &mut h.app.st.sync_st.shared_trash;
        t.list = Some(Ok(vec![crate::sync_health::TrashedPage { id: gone.id, title: Some("Lab notes".into()), made: None }]));
        let (tx, rx) = std::sync::mpsc::channel();
        t.restoring = Some((gone.id, rx));
        assert!(t.busy(), "no sync round starts while it is fetched");
        h.run(vec![]);
        assert_eq!(pages(&h).len(), before, "nothing yet");
        tx.send(Ok(gone.clone())).unwrap();
        h.run(vec![]);
        assert_eq!(pages(&h).len(), before + 1);
        let copy = pages(&h).into_iter().find(|p| p.title == "Lab notes (restored)").expect("the copy is in the notes").clone();
        assert!(copy.plain_text().contains("titration") && copy.id != gone.id);
        let t = &h.app.st.sync_st.shared_trash;
        assert!(t.restoring.is_none() && matches!(&t.list, Some(Ok(l)) if l.is_empty()), "and is gone from the list");
        assert!(h.app.st.dirty);
        assert!(
            h.app.st.status.starts_with("Restored as a new page in the section “") && !h.app.st.status.contains("next to the original"),
            "there is no original here: {}",
            h.app.st.status
        );
        // a failure says so and changes nothing
        let (tx, rx) = std::sync::mpsc::channel();
        h.app.st.sync_st.shared_trash.restoring = Some((7, rx));
        tx.send(Err(crate::sync::SyncError::new(crate::sync::ErrKind::Offline, "offline"))).unwrap();
        h.run(vec![]);
        assert_eq!(pages(&h).len(), before + 1);
        assert!(h.app.st.status.contains("offline"), "{}", h.app.st.status);
    }

    #[test]
    fn undo_after_a_nudge_keeps_the_typing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        insert_checklist(&mut h);
        let id = h.app.st.canvas.editing.expect("the new checklist is being edited");
        let block = |h: &Harness| h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.iter().find(|b| b.id == id).cloned().unwrap();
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
            assert!(matches!(&b.kind, crate::model::Kind::Checklist { items } if items.iter().any(|i| i.1.contains("milk"))), "and keeps what was typed");
        }
        assert!(typed, "the harness typed into the checklist");
    }

    #[test]
    fn the_toolbar_keeps_its_height() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for touch in [false, true] {
            let mut h = Harness::sized(egui::vec2(1280.0, 800.0), None, touch);
            for _ in 0..3 {
                h.run(vec![]);
            }
            // the panes under the bars start at the same height whatever the bar holds
            let top =
                |h: &Harness| h.nodes.values().filter(|(l, _)| l == "New page (Ctrl+N)").map(|(_, r)| r.top()).reduce(f32::max).expect("the page list's +");
            let home = top(&h);
            for tool in [
                crate::Tool::Pen,
                crate::Tool::Eraser,
                crate::Tool::Highlighter,
                crate::Tool::Lasso,
                crate::Tool::Shape(crate::Shape::Arrow),
                crate::Tool::Type,
            ] {
                h.app.st.canvas.tool = tool;
                for _ in 0..6 {
                    h.run(vec![]);
                }
                assert_eq!(top(&h), home, "with {tool:?} in hand (touch: {touch})");
            }
            (h.app.st.p.pressure, h.app.st.canvas.force, h.app.st.canvas.tool) = (true, Some(0.5), crate::Tool::Pen);
            h.run(vec![]);
            h.run(vec![]);
            assert_eq!(top(&h), home, "with pen pressure (touch: {touch})");
        }
    }

    fn touch(id: u64, x: f32, y: f32, phase: egui::TouchPhase) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(id), phase, pos: egui::pos2(x, y), force: None }
    }

    fn page_blocks(h: &Harness) -> usize {
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.len()
    }

    /// Adds a checklist block (one undo step) and leaves nothing being edited.
    fn insert_block(h: &mut Harness) {
        insert_checklist(h);
        h.app.st.canvas.editing = None;
        h.ctx.memory_mut(|m| m.stop_text_input());
        h.run(vec![]);
        h.run(vec![]);
    }

    /// A checklist on the page from the Type bar's Checkbox (with no text note in hand it adds a checklist note), or
    /// from the Insert button of the phone layout.
    fn insert_checklist(h: &mut Harness) {
        if !h.app.st.nav.v2 {
            h.click("Insert");
            let item = if h.nodes.values().any(|(l, _)| l == "Checklist") { "Checklist".to_string() } else { "\u{fe186}  Checklist".to_string() };
            h.click(&item);
            return;
        }
        h.app.st.canvas.tool = crate::Tool::Type;
        h.app.st.canvas.editing = None;
        h.app.st.canvas.last_text = None;
        h.run(vec![]);
        h.click("Checkbox");
    }

    /// Fingers tapping at `pts`: each lands `gap` frames after the previous one, all held `hold` more frames.
    fn tap(h: &mut Harness, pts: &[(f32, f32)], gap: usize, hold: usize) {
        use egui::TouchPhase::{End, Start};
        for (i, (x, y)) in pts.iter().enumerate() {
            h.run(vec![touch(i as u64 + 1, *x, *y, Start)]);
            if i + 1 < pts.len() {
                for _ in 1..gap {
                    h.run(vec![]);
                }
            }
        }
        for _ in 0..hold {
            h.run(vec![]);
        }
        h.run(pts.iter().enumerate().map(|(i, (x, y))| touch(i as u64 + 1, *x, *y, End)).collect());
        h.run(vec![]);
    }

    #[test]
    fn two_finger_tap_undoes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // a finger device: the Redo button floats over the page in the compact layout (a mouse would switch back to the desktop one)
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), None, true);
        let before = page_blocks(&h);
        insert_block(&mut h);
        assert_eq!(page_blocks(&h), before + 1);
        let c = h.app.st.canvas.rect.expect("the page area is known once drawn").center();
        let two = [(c.x, c.y), (c.x + 100.0, c.y)];
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), before, "a quick two-finger tap on the page undoes");
        assert!(h.app.st.canvas.tap_undone.is_some(), "the toast offers Redo");
        for _ in 0..16 {
            h.run(vec![]);
        }
        h.click("\u{fe08c}  Redo");
        assert_eq!(page_blocks(&h), before + 1, "the Redo button on the toast takes it back");
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), before);
        tap(&mut h, &[two[0], two[1], (c.x + 180.0, c.y)], 1, 2);
        assert_eq!(page_blocks(&h), before + 1, "three fingers redo");
        // a drag is not a tap
        use egui::TouchPhase::{End, Move, Start};
        h.run(vec![touch(1, two[0].0, two[0].1, Start), touch(2, two[1].0, two[1].1, Start)]);
        h.run(vec![touch(1, two[0].0, two[0].1, Move), touch(2, two[1].0, two[1].1 - 100.0, Move)]);
        h.run(vec![touch(1, two[0].0, two[0].1, End), touch(2, two[1].0, two[1].1 - 100.0, End)]);
        assert_eq!(page_blocks(&h), before + 1);
    }

    #[test]
    fn finger_tap_undo_ignores_what_is_not_a_tap_on_the_page() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        insert_block(&mut h);
        let n = page_blocks(&h);
        let rect = h.app.st.canvas.rect.expect("page area");
        let c = rect.center();
        let two = [(c.x, c.y), (c.x + 100.0, c.y)];
        tap(&mut h, &[(300.0, 20.0), (400.0, 20.0)], 1, 2);
        assert_eq!(page_blocks(&h), n, "a tap on the title bar is not an undo");
        tap(&mut h, &two, 6, 1);
        assert_eq!(page_blocks(&h), n, "fingers landing apart in time are not one tap");
        tap(&mut h, &[(rect.left() + 20.0, c.y), (rect.right() - 20.0, c.y)], 1, 2);
        assert_eq!(page_blocks(&h), n, "fingers a whole screen apart are not a tap");
        tap(&mut h, &two, 1, 30);
        assert_eq!(page_blocks(&h), n, "a long press is not a tap");
        h.app.st.canvas.last_pen_at = h.t;
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), n, "right after the pen is a resting hand");
        h.app.st.canvas.last_pen_at = -10.0;
        h.app.st.modals.open_settings(0);
        h.run(vec![]);
        tap(&mut h, &two, 1, 2);
        h.app.st.modals.pop();
        h.run(vec![]);
        assert_eq!(page_blocks(&h), n, "nothing undoes behind a dialog");
        h.app.st.canvas.editing = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.last().map(|b| b.id);
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), n, "nothing undoes while typing");
        h.app.st.canvas.editing = None;
        h.ctx.memory_mut(|m| m.stop_text_input());
        h.run(vec![]);
        h.app.st.p.tap_undo = false;
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), n, "the setting turns it off");
        h.app.st.p.tap_undo = true;
        tap(&mut h, &two, 1, 2);
        assert_eq!(page_blocks(&h), n - 1, "and on again");
    }

    /// A stylus touch the way winit delivers it: the touch itself plus the pointer events egui-winit derives from it.
    fn pen_touch(id: u64, x: f32, y: f32, phase: egui::TouchPhase) -> Vec<egui::Event> {
        let pos = egui::pos2(x, y);
        let mut v = vec![egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(id), phase, pos, force: Some(0.5) }];
        match phase {
            egui::TouchPhase::Start => {
                v.push(egui::Event::PointerMoved(pos));
                v.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
            }
            egui::TouchPhase::Move => v.push(egui::Event::PointerMoved(pos)),
            _ => v.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }),
        }
        v
    }

    fn page_strokes(h: &Harness) -> Vec<crate::Stroke> {
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.clone()
    }

    /// A stylus stroke along y = 420 (one 6 px step per frame, 40 frames) while `fingers(frame)` adds finger events;
    /// returns the strokes it made.
    fn write_with_fingers(h: &mut Harness, fingers: impl Fn(usize) -> Vec<egui::Event>) -> Vec<crate::Stroke> {
        use egui::TouchPhase::{End, Move, Start};
        h.app.st.canvas.tool = crate::Tool::Pen;
        for _ in 0..3 {
            h.run(vec![]);
        }
        let before = page_strokes(h).len();
        let (x0, y) = (PAGE_AT.x, 420.0);
        h.run(pen_touch(7, x0, y, Start));
        for k in 1..=40 {
            let mut ev = pen_touch(7, x0 + 6.0 * k as f32, y, Move);
            ev.extend(fingers(k));
            h.run(ev);
        }
        h.run(pen_touch(7, x0 + 240.0, y, End));
        h.run(vec![]);
        page_strokes(h)[before..].to_vec()
    }

    fn assert_continuous(s: &crate::Stroke, what: &str) {
        assert!(s.points.len() >= 30, "{what}: only {} points", s.points.len());
        // (the first steps ease in from the press point, finger or no finger)
        let worst = s.points.windows(2).skip(3).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).fold(0.0, f32::max);
        assert!(worst <= 12.0, "{what}: a gap of {worst} px in the stroke: {:?}", s.points.iter().map(|p| (p[0] as i32, p[1] as i32)).collect::<Vec<_>>());
        let (first, last) = (s.points[0], s.points.last().unwrap());
        assert!(last[0] - first[0] > 230.0, "{what}: the stroke covers {} of 240 px", last[0] - first[0]);
    }

    #[test]
    fn pen_stroke_is_continuous_while_fingers_touch_down() {
        use egui::TouchPhase::{End, Move, Start};
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // one finger lands mid-stroke, then a second one: egui would call that a multi-touch gesture
        let mut h = Harness::new();
        let strokes = write_with_fingers(&mut h, |k| match k {
            8 => vec![touch(1, 300.0, 300.0, Start)],
            10 => vec![touch(2, 340.0, 300.0, Start), touch(1, 291.0, 300.0, Move)],
            11..=30 => vec![touch(1, 300.0 - k as f32, 300.0, Move), touch(2, 340.0 + k as f32, 300.0, Move)],
            31 => vec![touch(1, 270.0, 300.0, End), touch(2, 370.0, 300.0, End)],
            _ => vec![],
        });
        assert_eq!(strokes.len(), 1, "one stroke, not several");
        assert_continuous(&strokes[0], "finger lands during the stroke");
        assert!(!h.app.st.canvas.pointers.stylus_down());

        // fingers already resting when the pen lands
        let mut h = Harness::new();
        h.run(vec![touch(1, 300.0, 300.0, Start), touch(2, 340.0, 300.0, Start)]);
        let strokes = write_with_fingers(&mut h, |k| if k == 30 { vec![touch(1, 300.0, 300.0, End), touch(2, 340.0, 300.0, End)] } else { vec![] });
        assert_eq!(strokes.len(), 1);
        assert_continuous(&strokes[0], "fingers rest while the pen lands");
    }

    #[test]
    fn only_a_stylus_proves_there_is_a_stylus() {
        use egui::TouchPhase::{End, Start};
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        assert!(!h.app.st.p.pen_detect);
        h.run(vec![touch(1, 300.0, 300.0, Start)]);
        h.run(vec![touch(1, 300.0, 300.0, End)]);
        assert_eq!(h.app.st.canvas.input, crate::Input::Finger);
        assert!(!h.app.st.p.pen_detect, "a finger must not switch pen detection on (it is saved)");
        h.run(pen_touch(5, 400.0, 400.0, Start));
        assert_eq!(h.app.st.canvas.input, crate::Input::Pen);
        assert!(h.app.st.p.pen_detect);
        // a finger landing while the pen is down does not flip the input kind
        h.run(vec![touch(2, 300.0, 300.0, Start)]);
        assert_eq!(h.app.st.canvas.input, crate::Input::Pen, "the stroke is still the pen's");
        assert_eq!(h.app.st.canvas.pointers.kind(5), Some(crate::Input::Pen));
        assert_eq!(h.app.st.canvas.pointers.kind(2), None, "the finger is shielded while the pen is down");
        h.run(pen_touch(5, 400.0, 400.0, End));
        h.run(vec![touch(2, 300.0, 300.0, End)]);
        // (a hand that is still settling just after the pen lifts is a palm: stylus.rs keeps its grace, then fingers count)
        h.t += crate::stylus::PALM_GRACE + 0.1;
        h.run(vec![touch(3, 300.0, 300.0, Start)]);
        assert_eq!(h.app.st.canvas.pointers.kind(3), Some(crate::Input::Finger), "fingers count again once the pen has lifted");
        assert_eq!(h.app.st.canvas.input, crate::Input::Finger);
    }

    #[test]
    fn pen_draws_on_first_attempt_and_escape_is_layered() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.st.p.draw_mouse = true;
        // Start editing a Checklist block, then switch to Pen mode (must arm the pen and clear focus).
        insert_checklist(&mut h);
        assert!(h.app.st.canvas.editing.is_some());
        h.click("Pen");
        assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen, "the Pen half of the switch arms the pen");
        let strokes_before = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.len();
        // Right-clicking in Pen mode must NOT create an ink dot.
        let pt = egui::pos2(680.0, 420.0);
        h.run(vec![
            egui::Event::PointerMoved(pt),
            egui::Event::PointerButton { pos: pt, button: egui::PointerButton::Secondary, pressed: true, modifiers: egui::Modifiers::NONE },
        ]);
        h.run(vec![egui::Event::PointerButton { pos: pt, button: egui::PointerButton::Secondary, pressed: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.len(), strokes_before, "right-click must not draw");
        // Attempt 1 primary stroke must draw immediately (no second attempt needed).
        h.run(vec![
            egui::Event::PointerMoved(pt),
            egui::Event::PointerButton { pos: pt, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        ]);
        h.run(vec![egui::Event::PointerMoved(pt + egui::vec2(40.0, 15.0))]);
        h.run(vec![egui::Event::PointerButton {
            pos: pt + egui::vec2(40.0, 15.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.len(), strokes_before + 1, "Attempt 1 must create ink");

        // Esc must step back one layer at a time (editing -> selected -> search), and respect busy LockPrompt.
        let drawn_id = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.last().unwrap().id;
        h.app.st.canvas.tool = crate::Tool::Lasso;
        h.app.st.canvas.selected = vec![drawn_id];
        h.app.st.nav.search = "sine".into();
        h.app.st.canvas.editing = Some(1);
        // Set directly before Esc (simulating active text edit + active selection/search layers).
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.canvas.editing.is_none() && !h.app.st.canvas.selected.is_empty() && !h.app.st.nav.search.is_empty());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.canvas.selected.is_empty() && !h.app.st.nav.search.is_empty());
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.nav.search.is_empty());

        // LockPrompt cannot be dismissed by Esc while Argon2id encryption is pending.
        let (_tx, rx) = std::sync::mpsc::channel();
        h.app.st.locks.pending = Some(crate::state::PendingLockOp::Lock { section: 1, rx });
        h.app.st.modals.push(ActiveModal::LockPrompt(crate::locks::LockPrompt::for_section(1)));
        h.run(vec![]);
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(matches!(h.app.st.modals.top(), Some(ActiveModal::LockPrompt(_))), "busy LockPrompt must block Esc");
        h.app.st.locks.pending = None;
        key(&mut h, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(h.app.st.modals.is_empty(), "idle LockPrompt closes on Esc");
    }

    /// The lock prompt's two boxes and the unlock box of a closed locked section are password boxes: what is typed
    /// into them must not stay behind in egui's undo history (their own `String`s are zeroized by the app).
    #[test]
    fn passwords_typed_into_the_lock_and_unlock_boxes_do_not_stay_in_egui() {
        use crate::fields::tests::remembered;
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let sid = h.app.store.notebooks[h.app.nb].sections[h.app.sec].id;
        let settle = |h: &mut Harness| (0..120).for_each(|_| h.run(vec![]));

        // the lock prompt: the first box has the focus
        h.app.st.modals.push(ActiveModal::LockPrompt(crate::locks::LockPrompt::for_section(sid)));
        h.run(vec![]);
        h.run(vec![egui::Event::Text("hunter22".into())]);
        settle(&mut h);
        assert!(matches!(h.app.st.modals.top(), Some(ActiveModal::LockPrompt(lp)) if lp.pw == "hunter22"), "the keystrokes reached the box");
        for id in [crate::locks::lock_pw_id(sid), crate::locks::lock_again_id(sid)] {
            assert!(remembered(&h.ctx, id).iter().all(|t| t.is_empty()), "{:?}", remembered(&h.ctx, id));
        }
        // cancelling it forgets the boxes altogether
        h.click("Cancel");
        h.run(vec![]);
        assert!(h.app.st.modals.is_empty());
        for id in [crate::locks::lock_pw_id(sid), crate::locks::lock_again_id(sid)] {
            assert!(remembered(&h.ctx, id).is_empty());
        }

        // the unlock box of a closed section
        h.app.lock_section(sid, "correct horse").unwrap();
        h.app.relock(sid);
        h.run(vec![]);
        h.run(vec![]);
        assert!(h.app.section().sealed());
        h.run(vec![egui::Event::Text("hunter22".into())]);
        settle(&mut h);
        assert_eq!(&*h.app.st.locks.unlock_pw, "hunter22", "the keystrokes reached the box");
        let kept = remembered(&h.ctx, crate::locks::unlock_pw_id());
        assert!(kept.iter().all(|t| t.is_empty()), "{kept:?}");
    }

    fn settings(h: &mut Harness, tab: u8) {
        h.app.st.modals.open_settings(tab);
    }

    fn tour(h: &mut Harness, step: usize) {
        // Help is a button in the Settings sheet (the phone has it in its menu too)
        h.app.st.modals.push(ActiveModal::Help);
        h.run(vec![]);
        h.run(vec![]);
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
                    [x0 + t * 7.0, y0 + (t * 0.5).sin() * amp + (t * 1.7).cos() * 2.0, 0.35 + 0.6 * ((t * 0.21).sin() * 0.5 + 0.5)]
                })
                .collect()
        };
        let mk = |id: u64, pts, color, width, highlighter| crate::model::Stroke {
            audio: None,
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
            mk(1, wave(60.0, 120.0, 46, 14.0), [20, 24, 30, 255], 3.0, false),
            mk(2, wave(60.0, 190.0, 38, 10.0), [30, 41, 59, 255], 3.0, false),
            mk(3, wave(60.0, 260.0, 30, 12.0), [37, 99, 235, 255], 3.0, false),
            mk(4, wave(60.0, 330.0, 34, 6.0), [220, 38, 38, 255], 3.0, false),
            mk(5, wave(80.0, 395.0, 40, 3.0), [253, 224, 71, 120], 16.0, true),
        ];
    }

    type Scene = (&'static str, fn(&mut Harness));

    /// A line of loops in every pen (fountain, ballpoint, pencil, calligraphy, marker) and a highlighter band
    /// over them, black and blue: to judge ink on the page (solid, crisp, no watercolour fringe).
    fn every_pen_ink(h: &mut Harness) {
        use crate::model::PenKind;
        let hand = |y0: f32, seed: f32| -> Vec<[f32; 3]> {
            (0..64)
                .map(|i| {
                    let t = i as f32;
                    let x = 60.0 + t * 7.5 + (t * 0.9 + seed).sin() * 8.0;
                    let y = y0 + (t * 0.55 + seed).sin() * 16.0 + (t * 1.9).cos() * 3.0;
                    [x, y, 0.3 + 0.65 * ((t * 0.17 + seed).sin() * 0.5 + 0.5)]
                })
                .collect()
        };
        let rows = [
            (PenKind::Fountain, 3.0, [20, 24, 30, 255]),
            (PenKind::Ballpoint, 2.4, [37, 99, 235, 255]),
            // the real default pencil colour, so the dark shots show what a new notebook draws
            (PenKind::Pencil, 2.6, crate::model::default_pens().iter().find(|p| p.kind == PenKind::Pencil).unwrap().color),
            (PenKind::Calligraphy, 2.6, [20, 24, 30, 255]),
            (PenKind::Marker, 4.0, [220, 38, 38, 255]),
            (PenKind::Fountain, 1.4, [30, 41, 59, 255]),
        ];
        let page = h.app.page();
        page.blocks.clear();
        page.strokes = rows
            .iter()
            .enumerate()
            .map(|(i, (pen, width, color))| crate::model::Stroke {
                audio: None,
                id: 1 + i as u64,
                points: hand(110.0 + i as f32 * 62.0, i as f32),
                color: *color,
                width: *width,
                highlighter: false,
                pen: *pen,
                t: 0.0,
            })
            .collect();
        page.strokes.push(crate::model::Stroke {
            audio: None,
            id: 99,
            points: (0..40).map(|i| [70.0 + i as f32 * 9.0, 172.0, 1.0]).collect(),
            color: [253, 224, 71, 120],
            width: 16.0,
            highlighter: true,
            pen: PenKind::Fountain,
            t: 0.0,
        });
    }

    /// The first page as a recorded lecture: a 25-minute recording, ink written at known moments through it, two
    /// star flags (a starred note and a "Mark this moment" note) and a `term :: meaning` card.
    fn lecture_page(h: &mut Harness) {
        let start = crate::model::now_f() - 1800.0;
        let page = h.app.page();
        page.recordings = vec![crate::Recording { id: 777, file: "lecture-777.wav".into(), start, secs: 1500.0 }];
        // the sample's ink, spread over the lecture, and more of it in bursts
        let n = page.strokes.len().max(1);
        for (i, s) in page.strokes.iter_mut().enumerate() {
            s.t = start + 240.0 + i as f64 * 900.0 / n as f64;
        }
        for k in 0..36 {
            let burst = [300.0, 420.0, 700.0, 1120.0, 1380.0][k % 5];
            let y = 800.0 + (k / 6) as f32 * 30.0;
            let x = 40.0 + (k % 6) as f32 * 52.0;
            page.strokes.push(crate::model::Stroke {
                id: 9_000 + k as u64,
                points: (0..10).map(|j| [x + j as f32 * 4.0, y + (j as f32 * 0.9).sin() * 6.0, 0.7]).collect(),
                color: if k % 7 == 0 { [37, 99, 235, 255] } else { [30, 41, 59, 255] },
                width: 2.4,
                highlighter: false,
                pen: crate::model::PenKind::Ballpoint,
                t: start + burst + (k / 5) as f64 * 9.0,
                audio: None,
            });
        }
        for b in page.blocks.iter_mut() {
            b.t = start + 120.0 + b.pos[1] as f64;
        }
        if let Some(b) = page.blocks.iter_mut().find(|b| b.tag == crate::Tag::Important) {
            b.t = start + 430.0;
        }
        let mut mark = crate::model::block(376.0, 480.0, 232.0, crate::Kind::Text { text: format!("{}  Marked at 11:40", crate::icons::FLAG), heading: 0 });
        mark.tag = crate::Tag::Important;
        mark.t = start + 700.0;
        page.blocks.push(mark);
        page.blocks.push(crate::model::block(376.0, 560.0, 232.0, crate::Kind::Text { text: "Gibbs overshoot :: about 9 % at every jump".into(), heading: 0 }));
        h.app.st.cache.derived_dirty = true;
    }

    /// The screens and dialogs the app has, each as a step that brings it up. The gallery draws them and the
    /// finger-target check walks them.
    fn scenes() -> Vec<Scene> {
        vec![
            ("home", |_| {}),
            ("pen", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
            }),
            ("pens", |h| {
                every_pen_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
            }),
            ("pens-focus", |h| {
                every_pen_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.show_nav = false;
            }),
            ("pen-focus", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.show_nav = false;
            }),
            ("pen-bottom", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.toolbar_bottom = true;
            }),
            ("pen-options", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.canvas.dock.flyout = true;
            }),
            // ---- 0.9.0 "Lecture Flow" ----
            ("slots", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.pen_slots[4] = None;
                h.app.use_slot(1);
            }),
            ("radial", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.p.pen_slots[4] = None;
                h.app.use_slot(2);
                settle(h);
                let at = h.app.st.canvas.sheet.center();
                let ctx = h.ctx.clone();
                h.app.open_radial(&ctx, at);
            }),
            ("split", |h| {
                lecture_page(h);
                h.app.st.p.show_nav = false;
                let other = h.app.store.notebooks[0].sections[0].pages[1].id;
                h.app.show_beside(other);
            }),
            ("split-70", |h| {
                lecture_page(h);
                h.app.st.p.show_nav = false;
                let other = h.app.store.notebooks[0].sections[0].pages[1].id;
                h.app.show_beside(other);
                h.app.st.p.split_ratio = 0.7;
            }),
            ("split-drag", |h| {
                lecture_page(h);
                h.app.st.p.show_nav = false;
                let other = h.app.store.notebooks[0].sections[0].pages[1].id;
                h.app.show_beside(other);
                settle(h);
                let over = h.app.st.canvas.sheet.center();
                let input = h.app.st.canvas.input;
                h.run(vec![egui::Event::PointerMoved(over)]);
                h.run(vec![egui::Event::PointerButton { pos: over, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
                // the press was a mouse's: keep the device's own layout (a finger drags the same way)
                h.app.st.canvas.input = input;
                h.run(vec![]);
                let p = &h.app.store.notebooks[0].sections[0].pages[1];
                h.app.st.canvas.snippet =
                    Some(crate::canvas::split::Snippet { from: p.id, title: p.title.clone(), kind: p.blocks[0].kind.clone(), width: p.blocks[0].width });
            }),
            ("replay", |h| {
                lecture_page(h);
                let (id, start) = (h.app.page().id, h.app.page().recordings[0].start);
                h.app.st.canvas.replay = Some((id, start + 760.0));
            }),
            ("study-pack", |h| {
                lecture_page(h);
                h.app.open_study_pack();
            }),
            ("backlinks", |h| {
                let (nb, sec) = (h.app.nb, h.app.sec);
                h.app.go_to(nb, sec, 1);
                settle(h);
                // the capsule layout only: a phone keeps the links in the page menu
                let _ = h.try_click("Linked from");
            }),
            ("type", |h| {
                h.app.st.canvas.tool = crate::Tool::Type;
            }),
            ("eraser", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Eraser;
            }),
            ("lasso", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Lasso;
            }),
            ("spotlight", |h| {
                h.app.open_spotlight();
                h.app.st.nav.search = "fourier".into();
            }),
            ("ai-drawer", |h| {
                h.app.st.p.show_ai = true;
            }),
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
            ("dock-ruler", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                h.app.st.canvas.ruler.on = true;
                settle(h);
                h.app.st.canvas.ruler.angle = 15f32.to_radians();
            }),
            ("dock-paper", |h| {
                sample_ink(h);
                h.app.st.canvas.tool = crate::Tool::Pen;
                settle(h);
                h.app.st.canvas.dock.paper_open = true;
            }),
            ("paper-ruled", |h| {
                sample_ink(h);
                h.app.page().paper = crate::Paper::Ruled;
            }),
            ("paper-grid", |h| {
                sample_ink(h);
                h.app.page().paper = crate::Paper::Grid;
            }),
            ("paper-dots", |h| {
                sample_ink(h);
                h.app.page().paper = crate::Paper::Dots;
            }),
            ("paper-cornell", |h| {
                sample_ink(h);
                h.app.page().paper = crate::Paper::Cornell;
            }),
            ("hover-ring", |h| {
                sample_ink(h);
                h.app.st.p.draw_mouse = true;
                h.app.st.canvas.tool = crate::Tool::Pen;
                settle(h);
                let over = egui::pos2(640.0, 380.0);
                h.run(vec![egui::Event::PointerMoved(over)]);
                h.run(vec![egui::Event::PointerMoved(over + egui::vec2(1.0, 0.0))]);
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
            ("sync-health", |h| {
                h.app.st.modals.open_settings(5);
                let s = &mut h.app.st.sync_st;
                s.settings.via = crate::sync::Via::WebDav;
                s.settings.url = "https://cloud.example.org/remote.php/dav/files/nils/".into();
                s.err = "Couldn't reach the sync server: timeout".into();
                s.kind = Some(crate::sync::ErrKind::Offline);
                s.fails = 2;
                s.retry_at = Some(crate::model::now_f() + 55.0);
                let now = crate::model::now_f() as u64;
                let unfinished =
                    vec![crate::sync::Unfinished { target: String::new(), name: "1.wav".into(), size: 40 << 20, session: String::new(), started: now }];
                let q = crate::sync::Queue { synced_before: true, pages: 2, library: false, files: 1, bytes: 3_400_000, kept_here: 1, unfinished };
                let health = crate::sync::Health {
                    last_ok: now - 300,
                    last_try: now - 20,
                    last_ms: 2400,
                    retries: 3,
                    up: 1,
                    skew_secs: Some(-420),
                    ..Default::default()
                };
                s.health = Some((f64::INFINITY, q, health));
                // a page kept twice by sync
                let sec = &mut h.app.store.notebooks[0].sections[0];
                let mut copy = sec.pages[0].clone();
                copy.other_of = Some(copy.id);
                copy.id = crate::model::new_id();
                copy.title = format!("{} (other device)", copy.title);
                sec.pages.push(copy);
            }),
            ("google", |h| {
                h.app.st.modals.open_settings(5);
                h.app.st.sync_st.settings.via = crate::sync::Via::Google;
                let (tx, rx) = std::sync::mpsc::channel();
                let (ptx, prx) = std::sync::mpsc::channel();
                std::mem::forget((tx, prx));
                h.app.st.sync_st.google_rx = Some(("https://accounts.google.com/o/oauth2/v2/auth".into(), rx, ptx));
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
            ("bin-page", |h| {
                let id = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].id;
                h.app.delete(id);
                h.app.st.modals.push(ActiveModal::Trash);
            }),
            ("history", |h| {
                let p = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone();
                let mut older = p.clone();
                older.title = format!("{} (earlier)", p.title);
                let versions = vec![(crate::now_secs() - 3600, older), (crate::now_secs() - 600, p.clone())];
                h.app.st.modals.push(ActiveModal::History(Box::new(crate::page_history::PageHistory::new(p.id, versions, Default::default(), false))));
            }),
            ("timeline", |h| {
                let p = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone();
                h.app.st.modals.push(ActiveModal::History(Box::new(crate::page_history::demo(&p))));
            }),
            ("timeline-none", |h| {
                let p = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone();
                let mut d = crate::page_history::PageHistory::new(p.id, vec![], Default::default(), true);
                d.tab = 1;
                h.app.st.modals.push(ActiveModal::History(Box::new(d)));
            }),
            ("timeline-off", |h| {
                // syncing off and no log: the timeline says it needs syncing
                let p = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone();
                let mut d = crate::page_history::PageHistory::new(p.id, vec![], Default::default(), false);
                d.tab = 1;
                h.app.st.modals.push(ActiveModal::History(Box::new(d)));
            }),
            ("shared-trash-many", |h| {
                // after a bulk clean-up: 26 pages, idle, the list scrolls
                (scenes().into_iter().find(|(n, _)| *n == "sync-health").unwrap().1)(h);
                let now = crate::now_secs();
                let titles = ["Linear algebra — week 3", "Lab notes: titration", "Reading list", "Exam prep"];
                h.app.st.sync_st.shared_trash.list = Some(Ok((0..26u64)
                    .map(|i| crate::sync_health::TrashedPage {
                        id: (now - (i + 3) * 86_400) * 1_000_000,
                        title: titles.get(i as usize).map(|t| t.to_string()),
                        made: Some(now - (i + 3) * 86_400),
                    })
                    .collect()));
            }),
            ("shared-trash", |h| {
                (scenes().into_iter().find(|(n, _)| *n == "sync-health").unwrap().1)(h);
                let now = crate::now_secs();
                let page = |days: u64, title: Option<&str>| crate::sync_health::TrashedPage {
                    id: (now - days * 86_400) * 1_000_000,
                    title: title.map(String::from),
                    made: Some(now - days * 86_400),
                };
                let t = &mut h.app.st.sync_st.shared_trash;
                t.list = Some(Ok(vec![
                    page(12, Some("Linear algebra — week 3")),
                    page(40, None),
                    page(75, Some("Lab notes: titration and a rather long title that has to wrap or cut")),
                ]));
                // the second one is being fetched back
                let (tx, rx) = std::sync::mpsc::channel();
                std::mem::forget(tx);
                t.restoring = Some(((now - 40 * 86_400) * 1_000_000, rx));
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
                h.app.store.notebooks[nb].sections[sec].pages[pg].recordings.push(crate::model::Recording {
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
                h.app.st.modals.push(ActiveModal::LockPrompt(crate::locks::LockPrompt::for_section(sid)));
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
            ("share", |h| h.app.offer_share(vec![crate::share::Item::Link { url: "https://doc.rust-lang.org/".into(), title: "The Rust docs".into() }])),
            ("crash", |h| {
                h.app.st.modals.push(ActiveModal::Crash {
                    path: std::path::PathBuf::from("crash.txt"),
                    text: format!("Leaf Notes {}\npanicked at src/lib.rs:1", crate::welcome::VERSION),
                });
            }),
            // menus and popups that open from a control
            ("overflow", |h| {
                h.try_click("\u{fe1fe}");
            }),
            ("tab-chip", |h| {
                h.try_click("Home  \u{fe136}");
            }),
            ("paper-menu", |h| {
                h.app.st.tab = crate::Tab::Insert;
                h.app.st.p.ribbon_open = true;
                h.run(vec![]);
                h.try_click("Paper  \u{fe136}");
            }),
            // the capsule layout: page backgrounds live in the page menu, and the mic grows into a red pill
            ("page-menu", |h| {
                h.run(vec![]);
                if h.try_click("Page actions") {
                    h.run(vec![]);
                    h.try_click(&crate::ti(crate::icons::SQUARES_FOUR, "Page background"));
                }
            }),
            ("recording", |h| {
                let (pid, id) = (h.app.page().id, crate::new_id());
                h.app.st.audio.recorder =
                    Some((crate::audio::Recorder::silent(&std::env::temp_dir().join(format!("{id}.wav"))), pid, id, crate::now_f() - 754.0));
            }),
            ("tab-eraser", |h| {
                h.app.st.tab = crate::Tab::Draw;
                h.app.st.canvas.tool = crate::Tool::Eraser;
                h.app.st.p.ribbon_open = true;
            }),
            ("tab-highlighter", |h| {
                h.app.st.tab = crate::Tab::Draw;
                h.app.st.canvas.tool = crate::Tool::Highlighter;
                h.app.st.p.ribbon_open = true;
            }),
            ("tab-selection", |h| {
                h.app.st.tab = crate::Tab::Draw;
                h.app.st.canvas.tool = crate::Tool::Lasso;
                h.app.st.p.ribbon_open = true;
                h.app.st.canvas.selected = h.app.page().strokes.iter().map(|s| s.id).take(1).collect();
            }),
            ("tasks", |h| {
                h.app.st.p.show_nav = true;
                h.app.st.nav.tasks = true;
            }),
            ("tag-filter", |h| {
                h.app.st.p.show_nav = true;
                h.app.st.nav.tag_filter = Some(crate::Tag::None);
            }),
        ]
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
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        let scenes = scenes();
        let configs = [
            // the capsule layout on a Galaxy Tab S11 in landscape, at 1:1 (1280 x 800 pixels), light and dark
            ("v2", 1280.0, 800.0, 1.0, false, true, false, "en"),
            ("v2d", 1280.0, 800.0, 1.0, true, true, false, "en"),
            ("v2p", 800.0, 1280.0, 1.0, false, true, false, "en"),
            // the same at the tablet's real density (2560 x 1600 pixels, 2 per point): ink edges and icon
            // placement as the device shows them
            ("v2x2", 1280.0, 800.0, 2.0, false, true, false, "en"),
            ("v2x2d", 1280.0, 800.0, 2.0, true, true, false, "en"),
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
                let pick = std::env::var("LEAFNOTES_SHOTS_SCENES").unwrap_or_default();
                if !pick.is_empty() && !pick.split(',').any(|s| s == *name) {
                    continue;
                }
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

    // ---- layout checks at the sizes we ship to: Galaxy Tab S11 and a phone, both ways round ----

    /// Pictures of Settings › Sync scrolled down to the Sync health panel, at laptop and phone sizes:
    /// `LEAFNOTES_SHOTS=dir cargo test sync_health_shots -- --ignored`.
    #[test]
    #[ignore]
    fn sync_health_shots() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else { return };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        let scene = scenes().into_iter().find(|(n, _)| *n == "sync-health").unwrap().1;
        for (tag, w, hgt, ppp, touch, lang) in
            [("lap", 1280.0, 800.0, 1.5, false, "en"), ("ph", 412.0, 880.0, 2.6, true, "en"), ("phde", 412.0, 880.0, 2.6, true, "de")]
        {
            let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), touch);
            h.app.st.p.lang = lang.into();
            crate::apply_prefs(&h.ctx, &h.app.st.p);
            crate::i18n::set(lang);
            h.run(vec![]);
            scene(&mut h);
            for _ in 0..8 {
                h.run(vec![]);
            }
            let over = egui::pos2(w * 0.7, hgt * 0.6);
            for _ in 0..12 {
                h.run(vec![
                    egui::Event::PointerMoved(over),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -400.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
            for _ in 0..16 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{tag}-sync-health.png")));
        }
        crate::i18n::set("en");
    }

    /// Pictures of the 0.9.0 restore UI (the page timeline, a page with none, the shared copy's
    /// trash in Sync health) on the Tab S11 both ways round and on a phone, light, plus the tablet in
    /// dark and the phone in German: `LEAFNOTES_SHOTS=dir cargo test --lib pitr_shots -- --ignored`.
    #[test]
    #[ignore]
    fn pitr_shots() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else { return };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        let all = scenes();
        let scene = |n: &str| all.iter().find(|(x, _)| *x == n).unwrap().1;
        for (tag, w, hgt, ppp, dark, lang) in [
            ("tab-land", 1280.0, 800.0, 1.5, false, "en"),
            ("tab-land-dark", 1280.0, 800.0, 1.5, true, "en"),
            ("tab-port", 800.0, 1280.0, 1.5, false, "en"),
            ("phone", 411.0, 891.0, 2.625, false, "en"),
            ("phone-de", 411.0, 891.0, 2.625, false, "de"),
        ] {
            for name in ["timeline", "timeline-none", "timeline-off", "shared-trash", "shared-trash-many"] {
                let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), true);
                h.app.st.p.lang = lang.into();
                h.app.st.p.dark = dark;
                crate::apply_prefs(&h.ctx, &h.app.st.p);
                crate::i18n::set(lang);
                for _ in 0..20 {
                    h.run(vec![]);
                }
                scene(name)(&mut h);
                for _ in 0..10 {
                    h.run(vec![]);
                }
                if name.starts_with("shared-trash") {
                    let many = name == "shared-trash-many";
                    let over = egui::pos2(w * 0.5, hgt * 0.6);
                    for _ in 0..30 {
                        h.run(vec![
                            egui::Event::PointerMoved(over),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0.0, -400.0),
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Wheel,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]);
                    }
                    // up again, to where the trash list sits above the diagnostics
                    let up = if w < 600.0 { 520.0 } else { 260.0 };
                    h.run(vec![
                        egui::Event::PointerMoved(over),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, up),
                            phase: egui::TouchPhase::Move,
                            source: egui::MouseWheelSource::Wheel,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                    // the long list: wheel just under it (where the page around it scrolls) until
                    // the heading and the count above it are in view
                    let look_again = crate::tr("Look again").to_string();
                    for _ in 0..if many { 60 } else { 0 } {
                        for _ in 0..8 {
                            h.run(vec![]);
                        }
                        let Some(la) = h.nodes.values().find(|(l, _)| *l == look_again).map(|(_, r)| *r) else { break };
                        if la.bottom() >= hgt * if w < 600.0 { 0.86 } else { 0.8 } {
                            break;
                        }
                        let at = egui::pos2(w * 0.5, (la.bottom() + 40.0).min(hgt * 0.85));
                        h.run(vec![
                            egui::Event::PointerMoved(at),
                            egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0.0, 30.0),
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Wheel,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]);
                    }
                }
                for _ in 0..30 {
                    h.run(vec![]);
                }
                h.shot(&dir.join(format!("{tag}-{name}.png")));
            }
        }
        crate::i18n::set("en");
    }

    /// (name, width dp, height dp, pixels per dp): the Tab S11 is 2560x1600 px at 2.0, the phone 1079x2339 px at 2.625.
    const DEVICES: [(&str, f32, f32, f32); 4] =
        [("tab-land", 1280.0, 800.0, 2.0), ("tab-port", 800.0, 1280.0, 2.0), ("phone-port", 411.0, 891.0, 2.625), ("phone-land", 891.0, 411.0, 2.625)];
    /// The devices that get the compact (phone) layout with its folding toolbar; a tablet gets the capsule bars.
    const PHONES: [(&str, f32, f32, f32); 2] = [DEVICES[2], DEVICES[3]];

    /// A finger-and-stylus device showing the first page, as it is a few frames after the start.
    fn device(w: f32, h: f32, ppp: f32) -> Harness {
        let mut h = Harness::sized(egui::vec2(w, h), Some(ppp), true);
        for _ in 0..30 {
            h.run(vec![]);
        }
        h
    }

    /// What may answer a tap without being a control of its own: selectable text, rendered equations (content, not
    /// controls), and the scroll bars and panel
    /// edges that a finger moves by dragging anywhere (egui widens a panel edge's grab zone on a finger layout).
    fn is_exempt(role: accesskit::Role) -> bool {
        use accesskit::Role::*;
        matches!(role, Label | ScrollBar | Splitter | Image)
    }

    fn is_interactive(role: accesskit::Role) -> bool {
        use accesskit::Role::*;
        matches!(
            role,
            Button
                | CheckBox
                | RadioButton
                | Switch
                | Link
                | Tab
                | Slider
                | SpinButton
                | ComboBox
                | TextInput
                | MultilineTextInput
                | SearchInput
                | MenuItem
                | DisclosureTriangle
        )
    }

    /// The finger targets of the chrome on screen: the controls egui names (buttons, tabs, fields...) and anything
    /// else that answers a tap, except a part of a control (the text run inside a text field) and what
    /// `is_exempt` lists. What sits on the page itself (the blocks) is not chrome: it is drawn at the page's zoom
    /// and its rects are in page units.
    fn targets(h: &Harness) -> Vec<(String, egui::Rect)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
        let part_of_a_control =
            |id: &accesskit::NodeId, r: &egui::Rect| h.controls.iter().any(|(o, (orole, _, or))| o != id && is_interactive(*orole) && or.contains_rect(*r));
        let mut v: Vec<(String, egui::Rect)> = h
            .controls
            .iter()
            .filter(|(id, (role, _, r))| {
                (is_interactive(*role) || (h.clickable.contains(*id) && !is_exempt(*role) && !part_of_a_control(id, r)))
                    && r.is_positive()
                    && screen.contains_rect(*r)
                    && !on_the_page(h, **id)
            })
            .map(|(_, (role, label, r))| (format!("{role:?} {label:?}"), *r))
            .collect();
        v.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x).then(a.1.min.y.total_cmp(&b.1.min.y)).then(a.0.cmp(&b.0)));
        v
    }

    /// Controls on screen that are smaller than `min` dp on a side, as "role label WxH @x,y".
    fn too_small(h: &Harness, min: f32) -> Vec<String> {
        let mut v: Vec<String> = targets(h)
            .into_iter()
            .filter(|(_, r)| r.width() < min - 0.01 || r.height() < min - 0.01)
            .map(|(what, r)| format!("{what} {:.0}x{:.0} at {:.0},{:.0}", r.width(), r.height(), r.left(), r.top()))
            .collect();
        v.sort();
        v
    }

    /// Pairs of neighbouring finger targets with less than `gap` dp of air between them (a finger lands between
    /// two targets, not on one), as "a | b: Ndp". Targets that touch or overlap are one control to the eye (the
    /// pill of a tab row, a button and its menu) and are not counted.
    fn crowded(h: &Harness, gap: f32) -> Vec<String> {
        let t = targets(h);
        let mut v = vec![];
        for (i, (a, ra)) in t.iter().enumerate() {
            for (b, rb) in &t[i + 1..] {
                let (dx, dy) = ((rb.left() - ra.right()).max(ra.left() - rb.right()), (rb.top() - ra.bottom()).max(ra.top() - rb.bottom()));
                // side by side (they share some height) or stacked (they share some width), and close
                let (beside, stacked) = (dy < 0.0 && dx > 0.01 && dx < gap - 0.01, dx < 0.0 && dy > 0.01 && dy < gap - 0.01);
                if beside || stacked {
                    v.push(format!("{a} | {b}: {:.1} dp", if beside { dx } else { dy }));
                }
            }
        }
        v
    }

    /// Whether the control sits inside a block of the page (the canvas labels them `crate::canvas::PAGE_BLOCK`).
    fn on_the_page(h: &Harness, id: accesskit::NodeId) -> bool {
        let mut c = id;
        if h.all.get(&c).is_some_and(|(_, l)| l == crate::canvas::PAGE_BLOCK) {
            return true;
        }
        while let Some(p) = h.parent.get(&c) {
            if h.all.get(p).is_some_and(|(_, l)| l == crate::canvas::PAGE_BLOCK) {
                return true;
            }
            c = *p;
        }
        false
    }

    /// Prints what the checks below see at every size and in every scene:
    /// `cargo test --release layout_report -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn layout_report() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let h = device(w, hgt, ppp);
            let sheet = h.app.st.canvas.sheet;
            eprintln!(
                "== {name}: touch_ui {} sheet {:?} = {:.0}% of the height; {} controls",
                h.app.st.nav.touch_ui,
                sheet,
                sheet.height() / hgt * 100.0,
                h.controls.len()
            );
            let small = too_small(&h, MIN_TARGET);
            // one line per device, to compare the CI jobs of different systems at a glance
            eprintln!("LAYOUT {name}: canvas {:.1}% of the height, {} controls under {MIN_TARGET} dp", sheet.height() / hgt * 100.0, small.len());
            for s in small {
                eprintln!("   {s}");
            }
        }
        let only = std::env::var("LEAFNOTES_SCENES").unwrap_or_default();
        for (name, w, hgt, ppp) in DEVICES {
            for (scene, step) in scenes() {
                if !only.is_empty() && !only.split(',').any(|o| o == scene) {
                    continue;
                }
                let h = in_scene(w, hgt, ppp, step);
                let small = too_small(&h, MIN_TARGET);
                eprintln!("SCENE {name}/{scene}: {} controls under {MIN_TARGET} dp", small.len());
                for s in small {
                    eprintln!("   {s}");
                }
                for s in crowded(&h, MIN_GAP) {
                    eprintln!("   CROWDED {s}");
                }
            }
        }
    }

    /// The smallest a finger target may be, in dp (and the card's "44 dp" rule).
    const MIN_TARGET: f32 = 44.0;
    /// The least air between two neighbouring finger targets, in dp.
    const MIN_GAP: f32 = crate::touch::TOUCH_GAP;

    /// A device with one scene brought up and settled.
    fn in_scene(w: f32, hgt: f32, ppp: f32, step: fn(&mut Harness)) -> Harness {
        let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), true);
        for _ in 0..30 {
            h.run(vec![]);
        }
        step(&mut h);
        // 16 frames (~0.27 s): egui's 0.2 s fade-in of dialogs and menus is over
        for _ in 0..16 {
            h.run(vec![]);
        }
        h
    }

    /// What a phone or tablet must keep: the writing area's share of the screen height (70%, every device,
    /// keyboard closed).
    ///   (device, least canvas share)
    const LAYOUT_FLOOR: [(&str, f32); 4] = [("tab-land", 0.70), ("tab-port", 0.70), ("phone-port", 0.70), ("phone-land", 0.70)];

    #[test]
    fn the_canvas_keeps_its_share_of_the_screen() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for ((name, w, hgt, ppp), (floor_name, least)) in DEVICES.into_iter().zip(LAYOUT_FLOOR) {
            assert_eq!(name, floor_name);
            let h = device(w, hgt, ppp);
            let share = h.app.st.canvas.sheet.height() / hgt;
            assert!(h.app.st.canvas.sheet.is_positive(), "{name}: no writing area was drawn");
            assert!(share >= least, "{name}: the writing area is {:.0}% of the screen height, down from the {:.0}% it must keep", share * 100.0, least * 100.0);
            if hgt > w {
                eprintln!("{name}: canvas {:.0}% of the height (goal for portrait: 70%)", share * 100.0);
            }
            // the toolbar open (it is closed by default on a phone) must not push the page under the floor either
            let mut h = device(w, hgt, ppp);
            h.app.st.p.ribbon_open = true;
            for _ in 0..8 {
                h.run(vec![]);
            }
            let open = h.app.st.canvas.sheet.height() / hgt;
            // a phone on its side is 411 dp tall: a 48 dp title row and a 44 dp tool strip alone take 22% of it
            let open_least = if hgt < 500.0 { 0.65 } else { least };
            assert!(
                open >= open_least,
                "{name}: with the toolbar open the writing area is {:.0}% of the screen height, it must keep {:.0}%",
                open * 100.0,
                open_least * 100.0
            );
        }
    }

    /// The golden test of the card: on a finger device, every control of every screen is at least 44 dp each way.
    #[test]
    fn every_finger_target_is_44_dp_on_every_screen() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut bad = vec![];
        for (name, w, hgt, ppp) in DEVICES {
            for (scene, step) in scenes() {
                let h = in_scene(w, hgt, ppp, step);
                assert!(h.app.st.nav.touch_ui, "{name}/{scene}: the finger layout is on");
                for s in too_small(&h, MIN_TARGET) {
                    bad.push(format!("{name}/{scene}: {s}"));
                }
            }
        }
        assert!(bad.is_empty(), "{} controls under {MIN_TARGET} dp:\n  {}", bad.len(), bad.join("\n  "));
    }

    #[test]
    fn desktop_layout_is_not_the_finger_layout() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.5), false);
        assert!(!h.app.st.nav.touch_ui);
        // the check is aimed at touch: it must see small mouse controls, or it would be looking at nothing
        assert!(!too_small(&h, MIN_TARGET).is_empty());
    }

    // ---- compact chrome (touch layout): one slim title row, no status bar ----

    #[test]
    fn compact_chrome_follows_the_screen_and_the_setting() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // a phone gets the compact layout; the Tab S11, either way round, gets the capsule bars
        for ((name, w, hgt, ppp), phone) in DEVICES.into_iter().zip([false, false, true, true]) {
            let mut h = device(w, hgt, ppp);
            assert_eq!(h.app.st.nav.compact, phone, "{name}: compact on a phone-sized touch screen by default");
            assert_eq!(h.app.st.nav.phone, phone, "{name}: phone layout");
            assert_eq!(h.app.st.nav.v2, !phone, "{name}: the capsule layout");
            h.app.st.p.compact_chrome = false;
            h.run(vec![]);
            assert!(!h.app.st.nav.compact && !h.app.st.nav.phone, "{name}: the setting turns it off");
            if phone {
                assert!(h.app.st.canvas.sheet.height() / hgt < 0.70, "{name}: and the full layout is back");
            }
        }
        let desktop = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.5), false);
        assert!(!desktop.app.st.nav.compact && desktop.app.st.nav.v2, "a mouse-and-keyboard window gets the capsule layout too");
    }

    #[test]
    fn phone_menu_holds_what_the_title_row_has_no_room_for() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        let pages = |h: &Harness| h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages.len();
        h.click("\u{fe1fe}");
        for item in [
            "\u{fe30c}  Search all notes",
            "\u{fe6a2}  Assistant",
            "\u{fe08a}  Undo",
            "\u{fe08c}  Redo",
            "\u{fe46a}  Add to favourites",
            "\u{fe1fe}  Page actions",
            "?  Help",
            "\u{fe272}  Settings",
        ] {
            assert!(
                h.nodes.values().any(|(l, _)| l == crate::tr(item) || l == item),
                "the more menu lacks {item:?}; it has {:?}",
                h.nodes.values().map(|v| &v.0).collect::<Vec<_>>()
            );
        }
        for _ in 0..8 {
            h.run(vec![]);
        }
        h.click("\u{fe272}  Settings");
        assert!(h.app.st.modals.has_settings(), "settings open from the menu");
        h.app.st.modals.toggle_settings(0);
        h.run(vec![]);
        h.click("\u{fe1fe}");
        h.click("\u{fe6a2}  Assistant");
        assert!(h.app.st.p.show_ai, "the assistant opens from the menu");
        let before = pages(&h);
        h.click("\u{fe1fe}");
        h.click("\u{fe1fe}  Page actions");
        for item in ["\u{fe1ca}  Duplicate page", "\u{fe19a}  Page history…", "\u{fe4a6}  Delete page"] {
            assert!(h.nodes.values().any(|(l, _)| l == item), "the page actions lack {item:?}");
        }
        h.click("\u{fe1ca}  Duplicate page");
        assert_eq!(pages(&h), before + 1, "a page action picked in the title bar menu is carried out");
    }

    #[test]
    fn phone_tab_chip_picks_the_toolbar_tab() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        assert!(!h.nodes.values().any(|(l, _)| l == "Insert"), "no tab row on a phone");
        h.click("Home  \u{fe136}");
        h.click("Draw");
        assert!(h.app.st.tab == crate::Tab::Draw && h.app.st.p.ribbon_open);
        assert!(h.app.st.nav.ribbon_sheet, "a tab picked from the chip opens its sheet on a phone");
        h.app.st.nav.ribbon_sheet = false;
        h.run(vec![]);
        h.click("Draw  \u{fe136}");
        h.click("\u{fe13c}  Hide the toolbar");
        assert!(!h.app.st.p.ribbon_open, "the chip folds the toolbar away");
        h.run(vec![]);
        assert!(h.app.st.canvas.sheet.height() / 891.0 > 0.85, "and the page gets even more room");
    }

    /// A finger tap on the screen at `p`.
    fn press_at(h: &mut Harness, p: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let finger = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
        h.run(vec![egui::Event::PointerMoved(p)]);
        h.run(vec![finger(egui::TouchPhase::Start), button(true)]);
        h.run(vec![finger(egui::TouchPhase::End), button(false)]);
        for _ in 0..3 {
            h.run(vec![]);
        }
    }

    fn control<'a>(h: &'a Harness, label: &str) -> Option<&'a (accesskit::Role, String, egui::Rect)> {
        h.controls.values().filter(|c| c.1 == label || c.1 == crate::tr(label)).min_by(|a, b| a.2.top().total_cmp(&b.2.top()))
    }

    #[test]
    fn the_folded_toolbar_handle_keeps_clear_of_the_title_and_every_other_control() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in PHONES {
            let mut h = device(w, hgt, ppp);
            let handle = control(&h, "Show the toolbar").unwrap_or_else(|| panic!("{name}: no handle")).2;
            // what the finger could mean instead: named buttons and tabs, and the title field (the widest text field
            // above the writing area; unnamed ones belong to notes that are scrolled out of sight)
            let clash: Vec<String> = h
                .controls
                .values()
                .filter(|c| {
                    matches!(c.0, accesskit::Role::Button | accesskit::Role::Tab | accesskit::Role::ComboBox)
                        && !c.1.is_empty()
                        && c.1 != crate::tr("Show the toolbar")
                        && c.2.intersects(handle)
                })
                .map(|c| format!("{:?} {:?} {:?}", c.0, c.1, c.2))
                .collect();
            assert!(clash.is_empty(), "{name}: the handle {handle:?} covers:\n  {}", clash.join("\n  "));
            let sheet = h.app.st.canvas.sheet;
            let title = h
                .controls
                .values()
                .filter(|c| matches!(c.0, accesskit::Role::TextInput | accesskit::Role::MultilineTextInput) && c.2.top() < sheet.top())
                .map(|c| c.2)
                .max_by(|a, b| a.width().total_cmp(&b.width()))
                .unwrap_or_else(|| panic!("{name}: no title field above the writing area"));
            assert!(!title.intersects(handle), "{name}: the handle {handle:?} sits on the title field {title:?}");
            // it hangs from the page column, not the middle of the screen
            assert!(sheet.x_range().contains(handle.center().x), "{name}: the handle {handle:?} is over the page column {sheet:?}");
            assert!((handle.center().x - sheet.center().x).abs() < 12.0, "{name}: the handle {handle:?} is centred on the page column {sheet:?}");
            // a tap in the middle of the title is the title's, not the handle's
            press_at(&mut h, title.center());
            assert!(!h.app.st.p.ribbon_open, "{name}: tapping the title must not open the toolbar");
        }
    }

    #[test]
    fn the_toolbar_starts_folded_on_touch_screens_and_a_handle_brings_it_back() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in PHONES {
            let mut h = device(w, hgt, ppp);
            assert!(!h.app.st.p.ribbon_open, "{name}: folded by default");
            let folded = h.app.st.canvas.sheet;
            let handle = control(&h, "Show the toolbar").unwrap_or_else(|| panic!("{name}: no handle to bring the toolbar back")).2;
            assert!(handle.width() >= 44.0 && handle.height() >= 44.0, "{name}: the handle is a finger target, not {handle:?}");
            assert!(handle.top() < folded.top() + 60.0, "{name}: it sits at the top of the page");
            press_at(&mut h, handle.center());
            assert!(h.app.st.p.ribbon_open, "{name}: a tap on the handle shows the toolbar");
            assert_eq!(h.app.st.canvas.sheet, folded, "{name}: and the page stays exactly where it was: the toolbar floats over it");
            assert!(control(&h, "Show the toolbar").is_none(), "{name}: the handle is gone while the toolbar shows");
        }
        // a swipe down from the handle does the same
        let mut h = device(411.0, 891.0, 2.625);
        let p = control(&h, "Show the toolbar").unwrap().2.center();
        h.run(vec![egui::Event::PointerMoved(p)]);
        h.run(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        for dy in [8.0, 20.0, 34.0] {
            h.run(vec![egui::Event::PointerMoved(p + egui::vec2(0.0, dy))]);
        }
        h.run(vec![egui::Event::PointerButton {
            pos: p + egui::vec2(0.0, 34.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        for _ in 0..3 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.ribbon_open, "swiping down from the handle shows the toolbar");
        // the desktop layout is as it was: toolbar open, no handle
        let desktop = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.5), false);
        assert!(desktop.app.st.p.ribbon_open && control(&desktop, "Show the toolbar").is_none());
    }

    #[test]
    fn compact_chrome_never_saves_its_folded_toolbar_as_the_desktop_choice() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        assert!(!h.app.st.p.ribbon_open && h.app.st.nav.desktop_ribbon);
        h.app.st.p.compact_chrome = false;
        h.run(vec![]);
        h.run(vec![]);
        assert!(h.app.st.p.ribbon_open, "turning compact chrome off brings the desktop toolbar back");
        h.app.st.p.compact_chrome = true;
        h.run(vec![]);
        h.run(vec![]);
        assert!(!h.app.st.p.ribbon_open && h.app.st.nav.desktop_ribbon, "and on folds it again, remembering the desktop choice");
    }

    #[test]
    fn the_phone_strip_has_the_common_tools_one_tap_away() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt) in [("phone-port", 411.0, 891.0), ("phone-land", 891.0, 411.0)] {
            let mut h = device(w, hgt, 2.625);
            h.app.st.p.ribbon_open = true;
            for _ in 0..3 {
                h.run(vec![]);
            }
            let cells: Vec<egui::Rect> = ["Type", "Pen", "Eraser", "Undo", "Insert", "More"]
                .map(|l| control(&h, l).unwrap_or_else(|| panic!("{name}: no {l:?} in the strip")).2)
                .to_vec();
            for (i, c) in cells.iter().enumerate() {
                assert!(c.width() >= 44.0 && c.height() >= 44.0, "{name}: strip button {i} is {c:?}");
                assert_eq!(c.top(), cells[0].top(), "{name}: one row");
                assert!(c.right() <= w, "{name}: button {i} fits the screen");
            }
            assert!(h.app.st.canvas.sheet.height() / hgt > if hgt > w { 0.72 } else { 0.5 }, "{name}: the strip leaves the page its room");
            press_at(&mut h, cells[2].center());
            assert_eq!(h.app.st.canvas.tool, crate::Tool::Eraser, "{name}: the eraser, one tap");
            press_at(&mut h, cells[1].center());
            assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen, "{name}: the pen, one tap");
            press_at(&mut h, cells[0].center());
            assert_eq!(h.app.st.canvas.tool, crate::Tool::Type, "{name}: and typing");
        }
    }

    #[test]
    fn the_phone_insert_button_puts_things_on_the_page_and_more_opens_a_sheet() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        h.app.st.p.ribbon_open = true;
        for _ in 0..3 {
            h.run(vec![]);
        }
        let blocks = page_blocks(&h);
        let insert = control(&h, "Insert").unwrap().2;
        press_at(&mut h, insert.center());
        for item in ["\u{fe960}  Text", "\u{fe186}  Checklist", "\u{fe476}  Table", "\u{feab8}  Equation", "\u{fe2ca}  Picture", "\u{fe19a}  Date & time"] {
            assert!(h.nodes.values().any(|(l, _)| l == item), "Insert lacks {item:?}; it has {:?}", h.nodes.values().map(|v| &v.0).collect::<Vec<_>>());
        }
        h.click("\u{fe476}  Table");
        for _ in 0..3 {
            h.run(vec![]);
        }
        assert_eq!(page_blocks(&h), blocks + 1, "a table lands on the page");
        let more = control(&h, "More").unwrap().2;
        press_at(&mut h, more.center());
        assert!(h.app.st.nav.ribbon_sheet, "More opens the sheet");
        let shown = |h: &Harness, l: &str| h.nodes.values().any(|(n, _)| n == l);
        for tab in ["Home", "Insert", "Draw", "AI", "View"] {
            assert!(shown(&h, tab), "the sheet has the {tab} tab");
        }
        assert!(shown(&h, "Select ink"), "and the tools of the open tab");
        h.click("Draw");
        for _ in 0..3 {
            h.run(vec![]);
        }
        assert!(shown(&h, "Ink to text") && h.app.st.nav.ribbon_sheet, "another tab, same sheet");
        let screen = h.size;
        assert!(h.app.st.nav.ribbon_sheet && control(&h, "Ink to text").is_some_and(|c| c.2.bottom() <= screen.y), "the sheet sits on the screen");
        // a tap outside (on the dimmed page) closes it, leaving the strip
        press_at(&mut h, egui::pos2(205.0, 150.0));
        assert!(!h.app.st.nav.ribbon_sheet && h.app.st.p.ribbon_open, "a tap outside closes the sheet");
    }

    fn a_stroke() -> crate::Stroke {
        crate::Stroke {
            audio: None,
            id: 1,
            points: vec![[10.0, 10.0, 0.8], [40.0, 30.0, 0.8]],
            color: [30, 30, 30, 255],
            width: 2.0,
            highlighter: false,
            pen: crate::PenKind::Ballpoint,
            t: 0.0,
        }
    }

    /// Lets `secs` of the app's own time go by with nothing happening (frames come a few times a second when idle).
    fn pause(h: &mut Harness, secs: f64) {
        let end = h.t + secs;
        while h.t < end {
            h.t += 0.1;
            h.run(vec![]);
        }
    }

    #[test]
    fn the_toolbar_folds_away_after_a_pause_in_the_writing_but_never_in_the_middle_of_a_stroke() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in PHONES {
            let mut h = device(w, hgt, ppp);
            h.app.st.p.ribbon_open = true;
            for _ in 0..3 {
                h.run(vec![]);
            }
            let page = h.app.st.canvas.sheet;
            h.app.st.canvas.current = Some(a_stroke());
            h.app.st.nav.was_inking = false;
            h.app.ribbon_autohide(&h.ctx.clone());
            assert!(h.app.st.p.ribbon_open && h.app.st.nav.was_inking, "{name}: a stroke in flight keeps the toolbar (the page must not slide under the pen)");
            pause(&mut h, 10.0);
            assert!(h.app.st.p.ribbon_open, "{name}: and it stays however long the stroke takes");
            h.app.st.canvas.current = None;
            h.run(vec![]);
            assert!(h.app.st.p.ribbon_open, "{name}: the stroke ended: the toolbar does NOT fold at that moment");
            pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS - 0.5);
            assert!(h.app.st.p.ribbon_open, "{name}: nor while the pause is still short");
            // the next stroke, inside the window, cancels it
            h.app.st.canvas.current = Some(a_stroke());
            h.run(vec![]);
            pause(&mut h, 1.0);
            h.app.st.canvas.current = None;
            h.run(vec![]);
            pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS - 0.5);
            assert!(h.app.st.p.ribbon_open, "{name}: a new stroke started the wait again");
            pause(&mut h, 1.0);
            assert!(!h.app.st.p.ribbon_open, "{name}: the writing paused: the toolbar folds away");
            for _ in 0..3 {
                h.run(vec![]);
            }
            assert_eq!(h.app.st.canvas.sheet, page, "{name}: and the page does not move (the toolbar only floated over it)");
            // switched off in Settings, it stays
            h.app.st.p.ribbon_autohide = false;
            h.app.st.p.ribbon_open = true;
            h.app.st.canvas.current = Some(a_stroke());
            h.app.ribbon_autohide(&h.ctx.clone());
            h.app.st.canvas.current = None;
            h.app.ribbon_autohide(&h.ctx.clone());
            pause(&mut h, 5.0);
            assert!(h.app.st.p.ribbon_open, "{name}: unless the setting is off");
        }
    }

    #[test]
    fn the_toolbar_waits_while_a_dialog_a_menu_or_the_keyboard_is_up() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(891.0, 411.0, 2.625);
        let stroke = |h: &mut Harness| {
            h.app.st.p.ribbon_open = true;
            h.app.st.canvas.current = Some(a_stroke());
            h.app.ribbon_autohide(&h.ctx.clone());
            h.app.st.canvas.current = None;
            h.app.ribbon_autohide(&h.ctx.clone());
        };
        // the keyboard (a note being typed in) holds it
        stroke(&mut h);
        h.app.st.canvas.typing_kb = true;
        pause(&mut h, 4.0);
        assert!(h.app.st.p.ribbon_open, "the keyboard is up: no fold");
        h.app.st.canvas.typing_kb = false;
        pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS - 0.5);
        assert!(h.app.st.p.ribbon_open, "the keyboard went: the pause starts then, not before");
        pause(&mut h, 1.0);
        assert!(!h.app.st.p.ribbon_open, "and then it folds");
        // the phone's "More" sheet holds it
        stroke(&mut h);
        h.app.st.nav.ribbon_sheet = true;
        pause(&mut h, 4.0);
        assert!(h.app.st.p.ribbon_open, "a sheet of the toolbar is open: no fold");
        h.app.st.nav.ribbon_sheet = false;
        // a dialog holds it
        stroke(&mut h);
        h.app.st.modals.push(ActiveModal::Help);
        pause(&mut h, 4.0);
        assert!(h.app.st.p.ribbon_open, "a dialog is open: no fold");
        h.app.st.modals.pop();
        pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS - 0.5);
        assert!(h.app.st.p.ribbon_open, "the dialog closed: the pause starts then");
        pause(&mut h, 1.0);
        assert!(!h.app.st.p.ribbon_open, "and then it folds");
    }

    #[test]
    fn the_toolbar_folds_away_when_the_typing_pauses() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        h.app.st.p.ribbon_open = true;
        for _ in 0..3 {
            h.run(vec![]);
        }
        insert_checklist(&mut h);
        assert!(h.app.st.canvas.editing.is_some() && h.app.st.p.ribbon_open, "starting a note keeps the toolbar");
        h.run(vec![egui::Event::Text("milk".into())]);
        h.run(vec![]);
        assert!(h.app.st.p.ribbon_open, "a key typed does not fold it at that moment");
        h.run(vec![egui::Event::Text("y".into())]);
        pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS - 0.5);
        assert!(h.app.st.p.ribbon_open, "typing on keeps it");
        pause(&mut h, 1.0);
        assert!(!h.app.st.p.ribbon_open, "the typing paused: it folds away");
        // the handle is there to get it back, and a tab pick from the title bar works too
        assert!(control(&h, "Show the toolbar").is_some());
    }

    #[test]
    fn a_real_pen_stroke_does_not_fold_the_toolbar_when_it_lifts_only_after_a_pause() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        // a stylus: touches that carry a pressure (the harness has no stylus of its own)
        h.app.st.canvas.tool = crate::Tool::Pen;
        h.app.st.p.ribbon_open = true;
        for _ in 0..12 {
            h.run(vec![]);
        }
        let page = h.app.st.canvas.sheet;
        let tools = control(&h, "Select ink").expect("the Home tab's tools").2.top();
        let strokes = |h: &Harness| h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.len();
        let before = strokes(&h);
        let button =
            |p: egui::Pos2, pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let pen = |p: egui::Pos2, phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(9), phase, pos: p, force: Some(0.6) };
        let write_line = |h: &mut Harness, dy: f32| {
            let at = |dx: f32, dy2: f32| egui::pos2(page.center().x + dx, page.center().y + dy + dy2);
            h.run(vec![egui::Event::PointerMoved(at(0.0, 0.0))]);
            h.run(vec![pen(at(0.0, 0.0), egui::TouchPhase::Start), button(at(0.0, 0.0), true)]);
            for i in 1..8 {
                let p = at(i as f32 * 12.0, (i as f32).sin() * 10.0);
                h.run(vec![egui::Event::PointerMoved(p), pen(p, egui::TouchPhase::Move)]);
            }
            assert!(h.app.st.canvas.current.is_some(), "the pen is down");
            assert!(h.app.st.p.ribbon_open, "the toolbar stays while the stroke is being drawn");
            h.run(vec![pen(at(84.0, 6.0), egui::TouchPhase::End), button(at(84.0, 6.0), false)]);
        };
        write_line(&mut h, 0.0);
        assert_eq!(control(&h, "Select ink").map(|c| c.2.top()), Some(tools), "and does not slide down under the pen (a phone strip may scroll sideways)");
        for _ in 0..3 {
            h.run(vec![]);
        }
        assert_eq!(strokes(&h), before + 1, "the stroke was written");
        assert!(h.app.st.p.ribbon_open, "the pen lifted: the toolbar is still there under it");
        // the next line follows after a short pause: still there, and the wait starts over
        pause(&mut h, 1.0);
        write_line(&mut h, 40.0);
        pause(&mut h, 1.0);
        assert_eq!(strokes(&h), before + 2, "the second line was written");
        assert!(h.app.st.p.ribbon_open, "1 s after the second line: the first line's window has long gone, the second's has not");
        pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS);
        assert!(!h.app.st.p.ribbon_open, "the writing paused: the toolbar folded away");
    }

    /// Where a point of the page (in page units, as strokes keep them) is on the screen right now.
    fn on_screen(h: &Harness, p: [f32; 2]) -> egui::Pos2 {
        let id = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].id;
        let view = h.app.st.canvas.views.get(&id).copied().expect("the page has been drawn");
        let scale = h.app.st.canvas.scales.get(&id).copied().unwrap_or(1.0);
        h.app.st.canvas.sheet.min + (egui::pos2(p[0], p[1]) - view.min) * scale
    }

    /// The picture of the screen from `top` dp down, as the renderer paints it, boiled down to a checksum.
    fn picture_below(h: &Harness, top: f32) -> u64 {
        use std::hash::{Hash, Hasher};
        let (tex, prims, ppp) = h.pixels.as_ref().expect("a harness with pixels");
        let (w, hgt) = ((h.size.x * ppp).round() as usize, (h.size.y * ppp).round() as usize);
        let mut px = vec![[0.0; 4]; w * hgt];
        for p in prims {
            super::paint(&mut px, w, hgt, *ppp, p, tex);
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for c in &px[((top * ppp).ceil() as usize).min(hgt) * w..] {
            c.map(|v| (v * 255.0).round() as i32).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// What the person sees of the page: where two of its points are, where the page starts, and (below the toolbar and
    /// its shadow, which are what the other states differ by) every pixel.
    #[derive(PartialEq, Debug)]
    struct PageView {
        title_row: Option<egui::Rect>,
        a: egui::Pos2,
        b: egui::Pos2,
        sheet: egui::Rect,
        below: u64,
    }

    fn page_view(h: &Harness, bar_bottom: f32) -> PageView {
        let title_row = h
            .controls
            .values()
            .filter(|c| c.0 == accesskit::Role::MultilineTextInput && c.2.bottom() <= h.app.st.canvas.sheet.top() + 1.0 && c.2.top() >= 0.0)
            .map(|c| c.2)
            .max_by(|a, b| a.width().total_cmp(&b.width()));
        PageView {
            title_row,
            a: on_screen(h, [120.0, 260.0]),
            b: on_screen(h, [300.0, 610.0]),
            sheet: h.app.st.canvas.sheet,
            below: picture_below(h, bar_bottom),
        }
    }

    #[test]
    fn folding_or_unfolding_the_toolbar_never_moves_the_page() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in PHONES {
            // at the top of the page (where it used to slide most) and scrolled down
            for scroll in [0.0, 300.0] {
                let mut h = device(w, hgt, ppp);
                {
                    let (nb, sec, pg) = (h.app.nb, h.app.sec, h.app.pg);
                    let page = &mut h.app.store.notebooks[nb].sections[sec].pages[pg];
                    page.strokes.push(crate::Stroke { id: 7, points: vec![[120.0, 260.0, 0.8], [300.0, 610.0, 0.8]], ..a_stroke() });
                    let (id, size) = (page.id, h.app.st.canvas.sheet.size());
                    h.app.st.canvas.views.insert(id, egui::Rect::from_min_size(egui::pos2(0.0, scroll), size));
                }
                let settle = |h: &mut Harness| {
                    for _ in 0..8 {
                        h.run(vec![]);
                    }
                };
                h.app.st.p.ribbon_open = true;
                settle(&mut h);
                let bar = h.app.toolbar_rect(&h.ctx).unwrap_or_else(|| panic!("{name}: the open toolbar is somewhere"));
                // the toolbar and the shadow it throws stay out of the comparison; everything under them is compared
                let below = bar.bottom() + 24.0;
                let open = page_view(&h, below);
                assert!(bar.width() > 300.0 && bar.height() >= 44.0, "{name}: the toolbar is drawn over the page: {bar:?}");
                assert!(open.sheet.top() < bar.bottom(), "{name}: it floats over the page ({bar:?} over {:?}), it does not push it down", open.sheet);

                // 1. the first stroke ends: the toolbar folds by itself
                h.app.st.canvas.current = Some(a_stroke());
                h.app.ribbon_autohide(&h.ctx.clone());
                h.app.st.canvas.current = None;
                settle(&mut h);
                assert!(h.app.st.p.ribbon_open, "{name}: not at the moment the stroke ended");
                pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS + 0.5);
                assert!(!h.app.st.p.ribbon_open, "{name}: the writing paused: folded");
                assert_eq!(page_view(&h, below), open, "{name} (scrolled {scroll}): the page moved when the toolbar folded after a stroke");

                // 2. the handle brings it back
                let handle = control(&h, "Show the toolbar").unwrap_or_else(|| panic!("{name}: no handle")).2;
                press_at(&mut h, handle.center());
                settle(&mut h);
                assert!(h.app.st.p.ribbon_open, "{name}: unfolded by the handle");
                assert_eq!(page_view(&h, below), open, "{name} (scrolled {scroll}): the page moved when the toolbar unfolded");

                // 3. folded by the toolbar's own button, and unfolded by a tab picked in the title bar
                h.app.st.p.ribbon_open = false;
                settle(&mut h);
                let folded = page_view(&h, below);
                assert_eq!(folded, open, "{name} (scrolled {scroll}): the page moved when the toolbar was folded by hand");

                // 4. the keyboard hides the toolbar while a note is typed in, and gives it back (the page's own title row
                // goes while typing, that is not the toolbar's doing: here it is the room kept for the toolbar that counts)
                h.app.st.p.ribbon_open = true;
                settle(&mut h);
                let (gap, top) = (h.app.ribbon_handle_gap(), h.app.st.canvas.sheet.top());
                h.app.st.canvas.typing_kb = true;
                settle(&mut h);
                assert!(h.app.toolbar_rect(&h.ctx).is_none(), "{name}: the keyboard hides the toolbar");
                assert_eq!(h.app.ribbon_handle_gap(), gap, "{name}: and the room kept for the toolbar does not change with it");
                h.app.st.canvas.typing_kb = false;
                settle(&mut h);
                assert_eq!((h.app.ribbon_handle_gap(), h.app.st.canvas.sheet.top()), (gap, top), "{name}: the keyboard went: the page is back where it was");
            }
        }
    }

    #[test]
    fn the_ink_stays_under_the_pen_when_the_toolbar_folds_after_the_first_line() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in PHONES {
            let mut h = device(w, hgt, ppp);
            h.app.st.canvas.tool = crate::Tool::Pen;
            h.app.st.p.ribbon_open = true;
            for _ in 0..12 {
                h.run(vec![]);
            }
            let page = h.app.st.canvas.sheet;
            let bar = h.app.toolbar_rect(&h.ctx).unwrap_or_else(|| panic!("{name}: no toolbar"));
            // the first line, written just under the toolbar
            let y0 = bar.bottom().max(page.top()) + 40.0;
            let at = |dx: f32, dy: f32| egui::pos2(page.left() + 60.0 + dx, y0 + dy);
            let pen = |p: egui::Pos2, phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(9), phase, pos: p, force: Some(0.6) };
            let strokes = |h: &Harness| h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].strokes.clone();
            let before = strokes(&h).len();
            h.run(vec![egui::Event::PointerMoved(at(0.0, 0.0))]);
            h.run(vec![pen(at(0.0, 0.0), egui::TouchPhase::Start), button(at(0.0, 0.0), true)]);
            let path: Vec<egui::Pos2> = (1..8).map(|i| at(i as f32 * 12.0, (i as f32).sin() * 10.0)).collect();
            for p in &path {
                h.run(vec![egui::Event::PointerMoved(*p), pen(*p, egui::TouchPhase::Move)]);
            }
            let end = *path.last().unwrap();
            // where the ink is on the screen while the pen is still down (and the toolbar is still there)
            let wet_page: Vec<[f32; 2]> =
                h.app.st.canvas.current.as_ref().unwrap_or_else(|| panic!("{name}: the pen is down")).points.iter().map(|q| [q[0], q[1]]).collect();
            let wet: Vec<egui::Pos2> = wet_page.iter().map(|q| on_screen(&h, *q)).collect();
            assert!(wet.len() >= 4, "{name}: {} points so far", wet.len());
            h.run(vec![pen(end, egui::TouchPhase::End), button(end, false)]);
            for _ in 0..8 {
                h.run(vec![]);
            }
            assert!(h.app.st.p.ribbon_open, "{name}: the pen lifted: the toolbar is still there, a moment later");
            pause(&mut h, crate::RIBBON_FOLD_IDLE_SECS + 0.5);
            assert!(!h.app.st.p.ribbon_open, "{name}: the writing paused: the toolbar folded");
            let written = strokes(&h);
            assert_eq!(written.len(), before + 1, "{name}: the line was written");
            // every point of the line is still under the place where the pen put it
            let line = written.last().unwrap();
            assert!(line.points.len() >= 4, "{name}: a line of {} points", line.points.len());
            // the ink as the pen laid it down is still exactly where it was
            for (q, was) in wet_page.iter().zip(&wet) {
                let now = on_screen(&h, *q);
                assert!(now.distance(*was) < 0.01, "{name}: ink that was at {was:?} is at {now:?} after the toolbar folded: the page moved");
            }
            // and the line that was kept ends where the pen lifted (it is smoothed a little, so a few dp)
            let last = line.points.last().unwrap();
            assert!(
                on_screen(&h, [last[0], last[1]]).distance(end) < 6.0,
                "{name}: the line ends at {:?}, the pen lifted at {end:?}",
                on_screen(&h, [last[0], last[1]])
            );
            assert_eq!(h.app.st.canvas.sheet, page, "{name}: the page did not move");
        }
    }

    #[test]
    fn writing_mode_in_and_out_leaves_the_toolbar_out_of_the_page_position() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut folded = device(w, hgt, ppp);
            let page = folded.app.st.canvas.sheet;
            // ⛶ with the toolbar open and folded: the page ends up in the same place
            let mut open = device(w, hgt, ppp);
            open.app.st.p.ribbon_open = true;
            for _ in 0..6 {
                open.run(vec![]);
            }
            assert_eq!(open.app.st.canvas.sheet, page, "{name}: the open toolbar does not push the page");
            writing(&mut folded);
            writing(&mut open);
            assert_eq!(open.app.st.canvas.sheet, folded.app.st.canvas.sheet, "{name}: entering writing mode: the same page with the toolbar open or folded");
            // and out again (through the handle, which unfolds the toolbar): the page is where it was before
            for h in [&mut folded, &mut open] {
                let at = control(h, "Show the bars").unwrap_or_else(|| panic!("{name}: no handle")).2.center();
                press_at(h, at);
                assert!(!h.app.st.p.writing_mode && h.app.st.p.ribbon_open, "{name}: out of writing mode, toolbar open");
                assert_eq!(h.app.st.canvas.sheet, page, "{name}: leaving writing mode moved the page for the toolbar");
            }
        }
    }

    #[test]
    fn the_toolbar_stays_put_while_the_phone_keyboard_opens_and_closes() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        h.app.st.p.ribbon_open = true;
        h.size = egui::vec2(411.0, 400.0); // the keyboard took the screen: a "short" window
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.ribbon_open, "a short window does not decide for the person in compact chrome");
        h.size = egui::vec2(411.0, 891.0);
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.ribbon_open);
    }

    #[test]
    fn the_page_title_is_edited_in_the_phone_title_bar() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(411.0, 891.0, 2.625);
        h.app.st.nav.focus_id = Some(egui::Id::unique("page-title"));
        h.run(vec![]);
        h.run(vec![egui::Event::Text("ZZ".into())]);
        h.run(vec![]);
        h.run(vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        for _ in 0..3 {
            h.run(vec![]);
        }
        let title = &h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].title;
        assert!(title.contains("ZZ"), "typed into the title field: {title:?}");
    }

    #[test]
    fn messages_float_over_the_page_instead_of_moving_it() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (_, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let page = h.app.st.canvas.sheet;
            h.app.st.say("Exported to the Documents folder.");
            h.app.st.canvas.tap_undone = Some((crate::now_f(), false));
            for _ in 0..16 {
                h.run(vec![]);
            }
            let chip = h.nodes.values().find(|(l, _)| l == "\u{fe08c}  Redo").unwrap_or_else(|| panic!("the message pill shows at {w}x{hgt}")).1;
            assert!(page.intersects(chip), "the pill floats over the page at {w}x{hgt}: {chip:?} in {page:?}");
            assert_eq!(h.app.st.canvas.sheet, page, "the page does not jump when a message appears at {w}x{hgt}");
        }
    }

    // ---- lecture audio on the touch layout: one small pill that floats over the page ----

    /// Puts a recording (and, if asked, a silent player holding it) on the page in front.
    fn lecture(h: &mut Harness, player: bool) -> u64 {
        let id = crate::new_id();
        let page = h.app.page();
        page.recordings.push(crate::Recording { id, file: format!("{id}.wav"), start: crate::now_f() - 120.0, secs: 95.0 });
        let pid = page.id;
        if player {
            h.app.st.audio.player = Some(crate::audio::Player::silent(id, 95.0));
            h.app.st.audio.player_page = Some((pid, "Lecture".into()));
        }
        for _ in 0..12 {
            h.run(vec![]);
        }
        id
    }

    fn node(h: &Harness, label: &str) -> Option<egui::Rect> {
        h.controls.values().find(|(_, l, _)| l == label).map(|v| v.2)
    }

    #[test]
    fn a_lecture_recording_is_a_pill_that_costs_the_page_nothing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let (page, small) = (h.app.st.canvas.sheet, too_small(&h, MIN_TARGET).len());
            lecture(&mut h, false);
            // 0.9.0: a page with a recording has the ink replay strip under it; the pill itself still costs nothing
            let strip = h.app.st.canvas.strip_h;
            assert!(strip == 0.0 || (strip - crate::canvas::scrubber::STRIP_H - 4.0).abs() < 0.5, "{name}: the strip is {strip} dp");
            let page = egui::Rect::from_min_max(page.min, page.max - egui::vec2(0.0, strip));
            assert_eq!(h.app.st.canvas.sheet, page, "{name}: the page does not move for the recording (the old bar cost ~46 dp)");
            let pill = h.app.st.audio.pill_lift - 20.0;
            assert!((pill - 32.0).abs() < 0.5, "{name}: the collapsed pill is 32 dp tall, not {pill}");
            let play = node(&h, "Play").unwrap_or_else(|| panic!("{name}: no play button"));
            assert!(page.contains_rect(play), "{name}: the pill floats over the page: {play:?} in {page:?}");
            assert!(play.width() >= 44.0 && play.height() >= 44.0, "{name}: the play button is a finger target: {play:?}");
            assert_eq!(too_small(&h, MIN_TARGET).len(), small, "{name}: the pill adds no small controls");
            assert!(node(&h, "Show playback controls").is_some(), "{name}: a chevron opens the rest");
            assert!(!h.nodes.values().any(|(l, _)| l.starts_with("Recording ") || l.contains("Tap notes")), "{name}: no second bar under the title");
            assert!(h.app.st.audio.recorder.is_none() && node(&h, "Stop").is_none(), "{name}: not recording, so no recording indicator");

            h.click("Show playback controls");
            for _ in 0..4 {
                h.run(vec![]);
            }
            assert_eq!(h.app.st.canvas.sheet, page, "{name}: opened, it still floats over the page");
            for label in ["-10", "+10", "Speed", "Hide playback controls"] {
                assert!(node(&h, label).is_some(), "{name}: open pill lacks {label:?}");
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
            assert!(
                h.controls.values().filter(|(_, l, _)| ["-10", "+10", "Speed", "\u{fe1fe}"].contains(&l.as_str())).all(|(_, _, r)| screen.contains_rect(*r)),
                "{name}: the open pill fits on the screen"
            );
            assert_eq!(too_small(&h, MIN_TARGET).len(), small, "{name}: and the open pill has no small controls either");
            h.click("Hide playback controls");
            for _ in 0..4 {
                h.run(vec![]);
            }
            assert!(node(&h, "-10").is_none(), "{name}: the chevron folds it again");
        }
    }

    #[test]
    fn the_pill_plays_pauses_and_scrubs() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(800.0, 1280.0, 2.0);
        lecture(&mut h, true);
        h.click("Play");
        assert!(h.app.st.audio.player.as_ref().unwrap().playing(), "play starts it");
        assert!(node(&h, "Pause").is_some() && node(&h, "Play").is_none(), "and the button turns into pause");
        h.click("Pause");
        assert!(!h.app.st.audio.player.as_ref().unwrap().playing());
        h.click("Show playback controls");
        h.click("+10");
        assert!((h.app.st.audio.player.as_ref().unwrap().time() - 10.0).abs() < 0.1, "+10 skips ahead, at {}", h.app.st.audio.player.as_ref().unwrap().time());
        h.click("-10");
        assert!(h.app.st.audio.player.as_ref().unwrap().time() < 0.1, "-10 skips back");
        h.click("Speed");
        h.click("1.5×");
        assert_eq!(h.app.st.audio.speed, 1.5, "the speed menu sets the speed");
    }

    #[test]
    fn audio_left_on_another_page_is_the_same_pill_not_another_bar() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let first = h.app.page().id;
            lecture(&mut h, true);
            h.app.st.audio.player.as_ref().unwrap().set_playing(true);
            assert!(h.app.new_page(None));
            for _ in 0..12 {
                h.run(vec![]);
            }
            let page = h.app.st.canvas.sheet;
            assert_ne!(h.app.page().id, first);
            let title = node(&h, "Lecture").unwrap_or_else(|| panic!("{name}: the pill names the page the audio is from"));
            assert!(page.contains_rect(title), "{name}: it floats over the page");
            assert!((h.app.st.audio.pill_lift - 20.0 - 32.0).abs() < 0.5, "{name}: and is one 32 dp pill, with no mini-player bar besides");
            h.click("Pause");
            assert!(!h.app.st.audio.player.as_ref().unwrap().playing(), "{name}: pause works from the other page");
            h.click("Lecture");
            for _ in 0..4 {
                h.run(vec![]);
            }
            assert_eq!(h.app.page().id, first, "{name}: the title takes you back to the page");
            h.app.st.audio.player_page = Some((first + 1, "Elsewhere".into()));
            h.app.st.audio.player.as_ref().unwrap().set_playing(true);
            for _ in 0..4 {
                h.run(vec![]);
            }
            h.click("Close");
            assert!(h.app.st.audio.player.is_none(), "{name}: ✕ ends it");
        }
    }

    #[test]
    /// The full desktop layout (a narrow window with a mouse) keeps the bar under the title; the capsule layout has the pill.
    fn the_desktop_layout_keeps_its_audio_bar() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(560.0, 800.0), Some(1.5), false);
        for _ in 0..20 {
            h.run(vec![]);
        }
        let page = h.app.st.canvas.sheet;
        lecture(&mut h, false);
        assert!(h.app.st.canvas.sheet.top() > page.top() + 20.0, "the bar under the title is there");
        assert_eq!(h.app.st.audio.pill_lift, 0.0, "and no pill");
        assert!(node(&h, "Show playback controls").is_none());
    }

    /// Pictures of the lecture audio on the four devices, and what it costs the page: `LEAFNOTES_SHOTS=dir cargo test --release lecture_shots -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn lecture_shots() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        for (name, w, hgt, ppp) in DEVICES {
            // what the old full-width bar costs: the page's top edge with and without a recording, finger layout, compact chrome off
            let mut old = device(w, hgt, ppp);
            old.app.st.p.compact_chrome = false;
            for _ in 0..4 {
                old.run(vec![]);
            }
            let bare = old.app.st.canvas.sheet;
            lecture(&mut old, false);
            let cost_before = old.app.st.canvas.sheet.top() - bare.top();
            let mut h = device(w, hgt, ppp);
            let page = h.app.st.canvas.sheet;
            lecture(&mut h, true);
            h.shot(&dir.join(format!("{name}-pill.png")));
            let (collapsed, shift) = (h.app.st.audio.pill_lift - 20.0, h.app.st.canvas.sheet.top() - page.top());
            h.click("Show playback controls");
            for _ in 0..8 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{name}-pill-open.png")));
            h.click("Hide playback controls");
            h.app.st.audio.player.as_ref().unwrap().set_playing(true);
            h.app.new_page(None);
            for _ in 0..12 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{name}-pill-mini.png")));
            eprintln!("LECTURE {name}: old bar cost the page {cost_before:.0} dp, the pill is {collapsed:.0} dp tall and moves the page by {shift:.0} dp; canvas {:.1}% of the height", page.height() / hgt * 100.0);
        }
    }

    #[test]
    fn screenshots_come_out_the_size_asked_for() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("ln-shots-{}", std::process::id()));
        for (name, w, hgt, ppp) in DEVICES {
            let path = dir.join(format!("{name}.png"));
            let opts = super::ShotOpts { size: egui::vec2(w, hgt), ppp, touch: true, headless: true, ..Default::default() };
            super::screenshot(&path, 30, &opts).unwrap_or_else(|e| panic!("{name}: {e}"));
            let img = image::open(&path).unwrap().to_rgba8();
            assert_eq!((img.width(), img.height()), ((w * ppp).round() as u32, (hgt * ppp).round() as u32), "{name}");
            let distinct = img.pixels().step_by(97).collect::<std::collections::HashSet<_>>().len();
            assert!(distinct > 20, "{name}: the picture looks blank ({distinct} colours)");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shot_options_from_the_command_line() {
        use super::ShotOpts;
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let plain = ShotOpts::parse(&args("leafnotes --screenshot a.png")).unwrap();
        assert_eq!((plain.size, plain.ppp, plain.touch, plain.headless), (egui::vec2(1280.0, 800.0), 1.5, false, false), "no flags: the window as before");
        let phone = ShotOpts::parse(&args("leafnotes --screenshot a.png --size 411x891 --ppp 2.625 --touch")).unwrap();
        assert_eq!((phone.size, phone.ppp, phone.touch, phone.headless), (egui::vec2(411.0, 891.0), 2.625, true, true));
        assert!(ShotOpts::parse(&args("x --size 891X411")).unwrap().headless, "the X may be upper case");
        assert!(ShotOpts::parse(&args("x --ppp 2")).unwrap().headless, "a scale alone also means a window-less picture");
        assert_eq!(ShotOpts::parse(&args("x --toolbar")).unwrap().toolbar, Some(0), "--toolbar alone unfolds the Home tab");
        let sheet = ShotOpts::parse(&args("x --toolbar draw --sheet")).unwrap();
        assert_eq!((sheet.toolbar, sheet.sheet, sheet.headless), (Some(2), true, true));
        assert!(ShotOpts::parse(&args("x --toolbar nonsense")).is_err());
        assert_eq!(ShotOpts::parse(&args("x --size 411x891")).unwrap().toolbar, None, "folded unless asked");
        for bad in
            ["x --size", "x --size 411", "x --size 0x500", "x --size axb", "x --size 99999x500", "x --ppp", "x --ppp 0", "x --ppp fast", "x --ppp --touch"]
        {
            assert!(ShotOpts::parse(&args(bad)).is_err(), "{bad:?} should be refused");
        }
    }

    // ---- dialogs fit the room that is left, with and without the keyboard ----

    /// How far up the soft keyboard reaches on each of `DEVICES` (dp): Gboard is about 330 dp on a phone in portrait, a bit
    /// over half the height on a phone on its side, and on the Tab S11 around 340 landscape / 420 portrait. A little more
    /// than real, so there is no luck in it.
    const KEYBOARD: [f32; 4] = [340.0, 420.0, 330.0, 220.0];
    /// The status bar, and a navigation bar when the keyboard is closed.
    const BAR: f32 = 24.0;

    type Open = fn(&mut Harness);

    /// (name, id, how to open it): every dialog the app has.
    fn dialogs() -> Vec<(&'static str, &'static str, Open)> {
        fn page(h: &Harness) -> crate::Page {
            h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].clone()
        }
        vec![
            ("settings", "settings", |h| h.app.st.modals.open_settings(0)),
            ("settings-ai", "settings", |h| h.app.st.modals.open_settings(3)),
            ("settings-data", "settings", |h| h.app.st.modals.open_settings(4)),
            ("settings-sync", "settings", |h| h.app.st.modals.open_settings(5)),
            ("switcher", "switcher", |h| h.app.st.modals.push(ActiveModal::Switcher { query: String::new(), sel: 0 })),
            ("help", "help", |h| h.app.st.modals.push(ActiveModal::Help)),
            ("shortcuts", "shortcuts", |h| h.app.st.modals.push(ActiveModal::Shortcuts)),
            ("bin", "trash", |h| h.app.st.modals.push(ActiveModal::Trash)),
            ("history", "history", |h| {
                let p = page(h);
                let mut older = p.clone();
                older.title = format!("{} (earlier)", p.title);
                let versions = vec![(crate::now_secs() - 3600, older), (crate::now_secs() - 600, p.clone())];
                h.app.st.modals.push(ActiveModal::History(Box::new(crate::page_history::PageHistory::new(p.id, versions, Default::default(), false))));
            }),
            ("timeline", "history", |h| {
                let p = page(h);
                h.app.st.modals.push(ActiveModal::History(Box::new(crate::page_history::demo(&p))));
            }),
            ("compare", "compare", |h| {
                let id = page(h).id;
                h.app.st.modals.push(ActiveModal::Compare { orig: id, copy: id });
            }),
            ("lock", "lock-section", |h| {
                let sid = h.app.store.notebooks[h.app.nb].sections[h.app.sec].id;
                h.app.st.modals.push(ActiveModal::LockPrompt(crate::locks::LockPrompt::for_section(sid)));
            }),
            ("mic", "mic", |h| h.app.st.modals.push(ActiveModal::MicPrompt)),
            ("sync-ask", "sync-ask", |h| h.app.st.modals.push(ActiveModal::SyncAsk { pages: 14 })),
            ("news", "news", |h| h.app.st.modals.push(ActiveModal::News)),
            ("tour", "tour", |h| h.app.st.modals.push(ActiveModal::Tour { step: 0, fresh: true })),
            ("tour-last", "tour", |h| h.app.st.modals.push(ActiveModal::Tour { step: 4, fresh: true })),
            ("crash", "crash", |h| {
                h.app.st.modals.push(ActiveModal::Crash {
                    path: std::path::PathBuf::from("crash.txt"),
                    text: format!("Leaf Notes {}\npanicked at src/lib.rs:1", crate::welcome::VERSION),
                })
            }),
            ("study", "study", |h| h.app.start_review()),
            ("ink-review", "ink-review", |h| {
                h.app.st.modals.push(ActiveModal::InkReview(crate::InkReview {
                    math: true,
                    page: 1,
                    strokes: vec![],
                    at: [0.0; 2],
                    width: 300.0,
                    text: "\\frac{a}{b}".into(),
                }))
            }),
            ("transcribe", "transcribe-ask", |h| h.app.st.modals.push(ActiveModal::TranscribeAsk { rec_id: 1 })),
            ("drop-pdf", "drop-pdf", |h| h.app.st.modals.push(ActiveModal::DropPdf { path: std::path::PathBuf::from("lecture.pdf") })),
            ("share", "share", |h| {
                h.app.offer_share(vec![
                    crate::share::Item::Link { url: "https://doc.rust-lang.org/std/vec/struct.Vec.html".into(), title: "Vec in std::vec - Rust".into() },
                    crate::share::Item::Text("Some words that were selected on a page".into()),
                    crate::share::Item::Image { path: std::path::PathBuf::from("photo.png"), name: "photo.png".into() },
                ])
            }),
            ("restore", "restore-ask", |h| {
                let s = h.app.store.clone();
                h.app.st.modals.push(ActiveModal::RestoreAsk { path: std::path::PathBuf::from("backup.json"), parsed: Some(s) });
            }),
        ]
    }

    fn set_bars(h: &mut Harness, bottom: f32, kb: f32) {
        h.app.st.bars = [BAR, bottom, 0.0, 0.0];
        h.app.st.kb = kb;
    }

    /// The screen minus the bars, as the dialogs see it.
    fn room(h: &Harness) -> egui::Rect {
        crate::chrome::sheet::Fit::new(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size), h.app.st.bars, h.app.st.nav.phone).room
    }

    fn dialog_rect(h: &Harness, id: &str) -> Option<egui::Rect> {
        h.ctx.memory(|m| m.area_rect(egui::Id::unique(id)))
    }

    #[test]
    fn every_dialog_fits_the_room_on_every_device_with_and_without_the_keyboard() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut bad = vec![];
        for ((dev, w, hgt, ppp), kb) in DEVICES.into_iter().zip(KEYBOARD) {
            for (name, id, open) in dialogs() {
                for (open_kb, bottom) in [(false, BAR), (true, kb)] {
                    let mut h = device(w, hgt, ppp);
                    set_bars(&mut h, bottom, if open_kb { kb } else { 0.0 });
                    open(&mut h);
                    for _ in 0..24 {
                        h.run(vec![]);
                    }
                    let label = format!("{name} on {dev} {}", if open_kb { "with the keyboard" } else { "without it" });
                    let Some(r) = dialog_rect(&h, id) else {
                        bad.push(format!("{label}: not on screen"));
                        continue;
                    };
                    let room = room(&h);
                    if !room.expand(1.0).contains_rect(r) {
                        bad.push(format!("{label}: {r:?} sticks out of the room {room:?}"));
                    }
                    if h.app.st.nav.phone {
                        if (r.left() - room.left()).abs() > 1.0 || (r.right() - room.right()).abs() > 1.0 || (r.bottom() - room.bottom()).abs() > 1.0 {
                            bad.push(format!("{label}: a phone gets a full-width sheet standing on the keyboard, this is {r:?} in {room:?}"));
                        }
                    } else if r.left() < room.left() + 7.0 || r.right() > room.right() - 7.0 {
                        bad.push(format!("{label}: {r:?} touches the sides of {room:?}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} dialogs don't fit:\n  {}", bad.len(), bad.join("\n  "));
    }

    /// A finger tap (touch and the mouse press egui makes of it).
    fn tap_at(h: &mut Harness, p: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
        h.run(vec![egui::Event::PointerMoved(p)]);
        h.run(vec![touch(egui::TouchPhase::Start), button(true)]);
        h.run(vec![touch(egui::TouchPhase::End), button(false)]);
        h.run(vec![]);
    }

    /// Is the field on screen: inside the scroll area it is in (a tall multi-line field only needs its first 44 dp: the
    /// line being typed in), and that inside the room?
    fn field_visible(h: &Harness, id: egui::Id) -> Result<(), String> {
        let Some(f) = h.ctx.read_response(id) else {
            return Err("the field isn't drawn".into());
        };
        let (seen, room) = (f.interact_rect, room(h));
        if !seen.is_positive() || seen.height() < (f.rect.height() - 1.0).min(44.0) {
            return Err(format!("only {seen:?} of the field {:?} is in the scroll area", f.rect));
        }
        if !room.expand(1.0).contains_rect(seen) {
            return Err(format!("the field {seen:?} is outside the room {room:?} (under the keyboard)"));
        }
        Ok(())
    }

    /// Scroll the dialog with the mouse wheel until the field is in view, like a person would before tapping it.
    fn scroll_to_field(h: &mut Harness, dialog: &str, id: egui::Id) {
        for _ in 0..80 {
            if field_visible(h, id).is_ok() {
                return;
            }
            let at = dialog_rect(h, dialog).map_or(egui::pos2(300.0, 300.0), |d| d.center());
            h.run(vec![
                egui::Event::PointerMoved(at),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -30.0),
                    modifiers: Default::default(),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                },
            ]);
            for _ in 0..12 {
                h.run(vec![]);
            } // let it glide to a stop before looking
        }
    }

    /// The tap on a field, then what the keyboard does to the room: it can already be up (the dialog opens with it) or
    /// come up after the tap. Either way the field has to be fully visible above the keyboard at the end.
    fn focus_check(open: Open, dialog: &str, field_of: fn(&Harness) -> egui::Id, what: &str) {
        let mut bad = vec![];
        for ((dev, w, hgt, ppp), kb) in DEVICES.into_iter().zip(KEYBOARD) {
            for keyboard_first in [false, true] {
                let mut h = device(w, hgt, ppp);
                let first = if keyboard_first { kb } else { BAR };
                set_bars(&mut h, first, if keyboard_first { kb } else { 0.0 });
                open(&mut h);
                for _ in 0..24 {
                    h.run(vec![]);
                }
                let field = field_of(&h);
                scroll_to_field(&mut h, dialog, field);
                for _ in 0..20 {
                    h.run(vec![]);
                } // the scrolling glides
                let label = format!("{what} on {dev}, {}", if keyboard_first { "keyboard up before the tap" } else { "keyboard comes up after the tap" });
                if let Err(e) = field_visible(&h, field) {
                    bad.push(format!("{label}: can't even reach it before the tap: {e}"));
                    continue;
                }
                let f = h.ctx.read_response(field).unwrap();
                tap_at(&mut h, f.rect.center());
                if !h.ctx.memory(|m| m.has_focus(field)) {
                    bad.push(format!("{label}: the tap didn't focus the field"));
                    continue;
                }
                set_bars(&mut h, kb, kb);
                for _ in 0..30 {
                    h.run(vec![]);
                }
                if let Err(e) = field_visible(&h, field) {
                    bad.push(format!("{label}: {e}"));
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n  "));
    }

    /// The tallest dialog content (Settings › AI) with a field far down it.
    #[test]
    fn a_field_in_settings_stays_above_the_keyboard() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        focus_check(
            |h| h.app.st.modals.open_settings(3),
            "settings",
            |_| egui::Id::unique(("settings-field", "ai-prompts")),
            "Settings › AI › your own prompts",
        );
    }

    #[test]
    fn a_field_in_the_lock_dialog_stays_above_the_keyboard() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        focus_check(
            |h| {
                let sid = h.app.store.notebooks[h.app.nb].sections[h.app.sec].id;
                h.app.st.modals.push(ActiveModal::LockPrompt(crate::locks::LockPrompt::for_section(sid)));
            },
            "lock-section",
            |h| egui::Id::unique(("lock-again", h.app.store.notebooks[h.app.nb].sections[h.app.sec].id)),
            "Lock › password again",
        );
    }

    /// On a phone every button in a dialog is a 48 dp target.
    #[test]
    fn phone_dialog_actions_are_48_dp() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut small = vec![];
        for (dev, w, hgt, ppp) in [DEVICES[2], DEVICES[3]] {
            let behind: Vec<(String, egui::Rect)> = {
                let mut b = device(w, hgt, ppp);
                set_bars(&mut b, BAR, 0.0);
                for _ in 0..24 {
                    b.run(vec![]);
                }
                b.controls.values().map(|(_, l, r)| (l.clone(), *r)).collect()
            };
            for (name, id, open) in dialogs() {
                let mut h = device(w, hgt, ppp);
                set_bars(&mut h, BAR, 0.0);
                open(&mut h);
                for _ in 0..24 {
                    h.run(vec![]);
                }
                let Some(d) = dialog_rect(&h, id) else {
                    continue;
                };
                for (role, label, r) in h.controls.values() {
                    // what the page already has behind the dialog is not the dialog's
                    if behind.iter().any(|(l, br)| l == label && br == r) {
                        continue;
                    }
                    if matches!(role, accesskit::Role::Button | accesskit::Role::Tab)
                        && d.contains_rect(*r)
                        && r.is_positive()
                        && d.intersects(*r)
                        && r.height() < 47.5
                        && r.min.y >= d.min.y
                        && r.max.y <= d.max.y - 1.0
                    {
                        small.push(format!("{name} on {dev}: {role:?} {label:?} {:.0}x{:.0}", r.width(), r.height()));
                    }
                }
            }
        }
        small.sort();
        small.dedup();
        assert!(small.is_empty(), "{} dialog controls under 48 dp on a phone:\n  {}", small.len(), small.join("\n  "));
    }

    /// Pictures of the dialogs with the keyboard up, for a look: `LEAFNOTES_SHOTS=/tmp/x cargo test --release dialog_gallery -- --ignored`.
    /// The keyboard is drawn as a grey block so it is clear what the room is.
    #[test]
    #[ignore]
    fn dialog_gallery() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        for ((dev, w, hgt, ppp), kb) in DEVICES.into_iter().zip(KEYBOARD) {
            for (name, _, open) in dialogs() {
                if !["settings-ai", "lock", "switcher", "bin", "help", "ink-review", "share"].contains(&name) {
                    continue;
                }
                for open_kb in [false, true] {
                    let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), true);
                    for _ in 0..30 {
                        h.run(vec![]);
                    }
                    set_bars(&mut h, if open_kb { kb } else { BAR }, if open_kb { kb } else { 0.0 });
                    open(&mut h);
                    for _ in 0..30 {
                        h.run(vec![]);
                    }
                    h.shot(&dir.join(format!("{dev}-{name}-{}.png", if open_kb { "kb" } else { "nokb" })));
                }
            }
        }
    }

    /// Where there is room (a laptop, the Tab S11 without the keyboard) a dialog is not a scrolled one: its own
    /// scroll area has nothing to scroll, so no button of it is out of sight.
    #[test]
    fn dialogs_do_not_scroll_where_there_is_room() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut bad = vec![];
        let screens = [
            ("laptop", 1280.0, 800.0, 1.5, false),
            ("window", 900.0, 700.0, 1.0, false),
            ("tab-land", 1280.0, 800.0, 2.0, true),
            ("tab-port", 800.0, 1280.0, 2.0, true),
        ];
        for (dev, w, hgt, ppp, touch) in screens {
            for (name, id, open) in dialogs() {
                let mut h = Harness::sized(egui::vec2(w, hgt), Some(ppp), touch);
                for _ in 0..30 {
                    h.run(vec![]);
                }
                set_bars(&mut h, BAR, 0.0);
                open(&mut h);
                for _ in 0..24 {
                    h.run(vec![]);
                }
                if let Some(over) = crate::chrome::sheet::overflow(&h.ctx, egui::Id::unique(id)) {
                    if over > 1.0 {
                        bad.push(format!("{name} on {dev}: {over:.0} dp of it are out of sight (dialog {:?})", dialog_rect(&h, id)));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n  "));
    }

    // ---- writing mode: every bar hidden, the page fills the screen ----

    /// Writing mode on, and a few frames for the layout to settle.
    fn writing(h: &mut Harness) {
        h.app.set_writing_mode(true);
        for _ in 0..6 {
            h.run(vec![]);
        }
    }

    fn finger(p: egui::Pos2, phase: egui::TouchPhase) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None }
    }

    fn button(p: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// A finger dragged straight down by `dy` dp from `from`.
    fn swipe_down(h: &mut Harness, from: egui::Pos2, dy: f32) {
        h.run(vec![egui::Event::PointerMoved(from)]);
        h.run(vec![finger(from, egui::TouchPhase::Start), button(from, true)]);
        let mut p = from;
        for k in 1..=8 {
            p = from + egui::vec2(0.0, dy * k as f32 / 8.0);
            h.run(vec![egui::Event::PointerMoved(p), finger(p, egui::TouchPhase::Move)]);
        }
        h.run(vec![finger(p, egui::TouchPhase::End), button(p, false)]);
        for _ in 0..3 {
            h.run(vec![]);
        }
    }

    #[test]
    fn writing_mode_hides_every_bar_and_the_page_gets_the_screen() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let (before, controls) = (h.app.st.canvas.sheet, h.controls.values().filter(|c| is_interactive(c.0)).count());
            assert!(control(&h, "Show the bars").is_none(), "{name}: no handle while the bars are there");
            writing(&mut h);
            let page = h.app.st.canvas.sheet;
            let share = page.height() / hgt;
            assert!(
                page.top() < before.top() && page.bottom() >= before.bottom() && page.width() >= before.width(),
                "{name}: the page grew: {before:?} to {page:?}"
            );
            assert!(share >= 0.85, "{name}: the page is {:.0}% of the screen height, not (nearly) all of it", share * 100.0);
            let left = h.controls.values().filter(|c| is_interactive(c.0)).count();
            assert!(left < controls, "{name}: fewer controls on screen ({controls} before, {left} now)");
            for gone in ["Show the toolbar", "Play", "Pause"] {
                assert!(control(&h, gone).is_none(), "{name}: {gone:?} is hidden");
            }
            let handle = control(&h, "Show the bars").unwrap_or_else(|| panic!("{name}: no handle")).2;
            assert!(handle.height() >= 40.0 - 0.01 && handle.width() >= 40.0, "{name}: the handle is a 40 dp target: {handle:?}");
            assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, h.size).contains_rect(handle), "{name}: and on the screen");
            // it covers no button, tab or the title field
            let clash: Vec<String> = h
                .controls
                .values()
                .filter(|c| {
                    matches!(c.0, accesskit::Role::Button | accesskit::Role::Tab | accesskit::Role::ComboBox)
                        && !c.1.is_empty()
                        && c.1 != crate::tr("Show the bars")
                        && c.1 != crate::tr("Swipe down to show the bars")
                        && c.2.intersects(handle)
                })
                .map(|c| c.1.clone())
                .collect();
            assert!(clash.is_empty(), "{name}: the handle covers {clash:?}");
            // the title field is the widest text field above the writing area (unnamed ones belong to notes scrolled out of sight)
            if let Some(title) = h
                .controls
                .values()
                .filter(|c| c.0 == accesskit::Role::MultilineTextInput && c.2.bottom() <= page.top() + 1.0 && c.2.top() >= 0.0)
                .map(|c| c.2)
                .max_by(|a, b| a.width().total_cmp(&b.width()))
            {
                assert!(title.width() > 150.0 && !title.intersects(handle), "{name}: the handle is not on the title field: {title:?} vs {handle:?}");
            }
        }
    }

    #[test]
    fn the_handle_brings_the_bars_back_with_a_tap_or_a_swipe() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let before = h.app.st.canvas.sheet;
            writing(&mut h);
            let at = control(&h, "Show the bars").unwrap().2.center();
            press_at(&mut h, at);
            assert!(!h.app.st.p.writing_mode, "{name}: a tap on the handle ends writing mode");
            assert_eq!(h.app.st.canvas.sheet, before, "{name}: and the bars are back, the page where it was (the toolbar floats over it)");
            assert!(h.app.st.p.ribbon_open, "{name}: with the toolbar open, ready to use");
            assert!(control(&h, "Show the bars").is_none());

            writing(&mut h);
            let handle = control(&h, "Show the bars").unwrap().2;
            swipe_down(&mut h, handle.center(), 60.0);
            assert!(!h.app.st.p.writing_mode, "{name}: so does a swipe down from the handle");

            // a short drag is not a swipe
            writing(&mut h);
            let handle = control(&h, "Show the bars").unwrap().2;
            swipe_down(&mut h, handle.center(), 10.0);
            assert!(h.app.st.p.writing_mode, "{name}: a nudge of 10 dp does nothing");

            // the whole top edge of a tablet's page is a swipe strip (a phone's page starts at the top: only the handle)
            if !h.app.st.nav.phone {
                let strip = control(&h, "Swipe down to show the bars").unwrap_or_else(|| panic!("{name}: no swipe strip")).2;
                assert!(strip.width() > handle.width() * 3.0, "{name}: the strip spans the page: {strip:?}");
                swipe_down(&mut h, egui::pos2(strip.left() + 40.0, strip.top() + 6.0), 60.0);
                assert!(!h.app.st.p.writing_mode, "{name}: a swipe down from the top edge of the page ends it");
            }
        }
    }

    #[test]
    fn writing_mode_works_in_both_orientations_of_the_tablet() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(1280.0, 800.0, 2.0);
        writing(&mut h);
        let land = h.app.st.canvas.sheet;
        // the tablet is turned: still writing, still full screen, the handle is where it should be
        h.size = egui::vec2(800.0, 1280.0);
        for _ in 0..8 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.writing_mode, "turning the tablet does not end writing mode");
        let port = h.app.st.canvas.sheet;
        assert!(port.height() / 1280.0 >= 0.85 && port.width() >= 760.0, "portrait: the page fills the screen: {port:?}");
        let handle = control(&h, "Show the bars").expect("the handle in portrait").2;
        assert!((handle.center().x - port.center().x).abs() < 12.0, "centred on the page: {handle:?} / {port:?}");
        h.size = egui::vec2(1280.0, 800.0);
        for _ in 0..8 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.writing_mode && h.app.st.canvas.sheet == land, "and back to landscape: {:?} vs {land:?}", h.app.st.canvas.sheet);
        assert!(!h.app.st.p.show_nav && !h.app.st.p.show_ai, "no notebook pane sneaks in on the wide screen");
        // leaving it in landscape brings the wide layout's notebook pane back
        h.app.set_writing_mode(false);
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.show_nav, "the notebooks are back on the wide screen");
    }

    #[test]
    fn writing_mode_is_remembered_and_old_settings_still_load() {
        let mut p = crate::Prefs::default();
        assert!(!p.writing_mode && p.writing_auto_secs == 0, "off until asked for");
        p.writing_mode = true;
        p.writing_auto_secs = 60;
        let back: crate::Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert!(back.writing_mode && back.writing_auto_secs == 60, "saved with the other settings");
        let old: crate::Prefs = serde_json::from_str("{\"dark\":true}").unwrap();
        assert!(old.dark && !old.writing_mode && old.writing_auto_secs == 0, "settings from before this feature load unchanged");
    }

    #[test]
    fn leaving_writing_mode_after_a_restart_brings_the_side_panes_back_on_wide_windows_only() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let key = |k: egui::Key| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        for (size, wide) in [(egui::vec2(1280.0, 800.0), true), (egui::vec2(800.0, 1280.0), false)] {
            let mut h = Harness::sized(size, Some(2.0), false);
            for _ in 0..20 {
                h.run(vec![]);
            }
            assert_eq!(h.app.st.p.show_nav, wide, "{size:?}: the notebook pane follows the width");
            h.app.set_writing_mode(true);
            for _ in 0..4 {
                h.run(vec![]);
            }
            // what save_now writes, read back by a fresh app (wm_saved lives in memory only)
            let saved: crate::Prefs = serde_json::from_str(&serde_json::to_string(&h.app.st.p).unwrap()).unwrap();
            assert!(saved.writing_mode && !saved.show_nav, "saved while writing: the panes are hidden");
            let mut h = Harness::sized(size, Some(2.0), false);
            h.app.st.p = saved;
            assert!(h.app.st.nav.wm_saved.is_none(), "a restart forgets what writing mode hid");
            for _ in 0..20 {
                h.run(vec![]);
            }
            assert!(h.app.st.p.writing_mode && !h.app.st.p.show_nav, "{size:?}: it starts in writing mode");
            h.run(vec![key(egui::Key::Escape)]);
            for _ in 0..4 {
                h.run(vec![]);
            }
            assert!(!h.app.st.p.writing_mode, "Esc ends writing mode");
            assert_eq!(h.app.st.p.show_nav, wide, "{size:?}: the notebook pane is back exactly where the layout has room for it");
            assert!(!h.app.st.p.show_ai);
        }
    }

    #[test]
    fn esc_f11_and_the_focus_button_toggle_writing_mode_on_the_desktop() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(1280.0, 800.0), Some(1.5), false);
        for _ in 0..20 {
            h.run(vec![]);
        }
        let (page, nav) = (h.app.st.canvas.sheet, h.app.st.p.show_nav);
        assert!(nav, "the notebook pane is open on a wide window");
        let key = |k: egui::Key| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        h.click("Page actions");
        h.click(&crate::icons::ti(crate::icons::FOCUS, "Writing mode"));
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.writing_mode && !h.app.st.p.show_nav, "the Focus button hides every bar, the notebook pane too");
        assert!(
            h.app.st.canvas.sheet.left() < page.left() && h.app.st.canvas.sheet.top() < page.top(),
            "the page took the room: {page:?} to {:?}",
            h.app.st.canvas.sheet
        );
        h.run(vec![key(egui::Key::Escape)]);
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(!h.app.st.p.writing_mode && h.app.st.p.show_nav, "Esc ends it and the notebooks are back");
        assert_eq!(h.app.st.canvas.sheet, page, "exactly as it was");
        h.run(vec![key(egui::Key::F11)]);
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(h.app.st.p.writing_mode, "F11 starts it");
        h.run(vec![key(egui::Key::F11)]);
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(!h.app.st.p.writing_mode, "and ends it");
        // asking for a pane (here what Ctrl+F or the notebook shortcut do) is a way out too, never a hidden request
        writing(&mut h);
        h.app.st.p.show_nav = true;
        h.run(vec![]);
        assert!(!h.app.st.p.writing_mode && h.app.st.p.show_nav, "something that wants the notebook pane ends writing mode");
    }

    #[test]
    fn the_tablet_title_bar_has_a_writing_mode_button() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // a tablet: in the page's menu, the capsule bar has no room to spare
        for (name, w, hgt, ppp) in [DEVICES[0], DEVICES[1]] {
            let mut h = device(w, hgt, ppp);
            let b = control(&h, "Page actions").unwrap_or_else(|| panic!("{name}: no page menu")).2;
            assert!(b.width() >= 44.0 && b.height() >= 44.0, "{name}: a finger target: {b:?}");
            h.click("Page actions");
            h.click(&crate::icons::ti(crate::icons::FOCUS, "Writing mode"));
            assert!(h.app.st.p.writing_mode, "{name}: it starts writing mode");
        }
        // the phone has it in the more menu
        let mut h = device(411.0, 891.0, 2.625);
        h.click("\u{fe1fe}");
        h.click("\u{fe1d0}  Writing mode");
        assert!(h.app.st.p.writing_mode, "phone: the more menu starts it");
    }

    #[test]
    fn a_recording_shows_as_a_red_pill_that_can_mark_and_stop() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let (pid, id) = (h.app.page().id, crate::new_id());
            h.app.st.audio.recorder = Some((crate::audio::Recorder::silent(&std::env::temp_dir().join(format!("{id}.wav"))), pid, id, crate::now_f() - 65.0));
            for _ in 0..4 {
                h.run(vec![]);
            }
            assert!(control(&h, "Stop recording").is_none(), "{name}: with the bars up, the title bar shows the recording, not a pill");
            writing(&mut h);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
            let (stop, mark) =
                (control(&h, "Stop recording").unwrap_or_else(|| panic!("{name}: no stop button")).2, control(&h, "Mark this moment").unwrap().2);
            assert!(h.app.st.canvas.sheet.contains_rect(stop) && screen.contains_rect(mark), "{name}: the pill floats over the page: {stop:?}");
            assert!(stop.width() >= 44.0 && stop.height() >= 44.0 && mark.width() >= 44.0 && mark.height() >= 44.0, "{name}: both are finger targets");
            assert!(h.nodes.values().any(|(l, _)| l == "Recording 01:05"), "{name}: the running time is on it");
            assert!((h.app.st.audio.pill_lift - 20.0 - 32.0).abs() < 0.5, "{name}: the pill is 32 dp tall, lift {}", h.app.st.audio.pill_lift);
            let blocks = h.app.page().blocks.len();
            h.click("Mark this moment");
            assert_eq!(h.app.page().blocks.len(), blocks + 1, "{name}: ⚑ drops a marked note");
            h.click("Stop recording");
            for _ in 0..3 {
                h.run(vec![]);
            }
            assert!(h.app.st.audio.recorder.is_none() && h.app.page().recordings.len() == 1, "{name}: ■ stops it and keeps the recording");
            assert!(control(&h, "Stop recording").is_none(), "{name}: and the pill is gone");
            assert!(control(&h, "Play").is_some(), "{name}: the finished recording is the playback pill");
        }
    }

    #[test]
    fn the_playback_pill_makes_room_for_the_recording_pill() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            lecture(&mut h, false);
            writing(&mut h);
            let play = control(&h, "Play").unwrap_or_else(|| panic!("{name}: playback pill in writing mode")).2;
            assert!(h.app.st.canvas.sheet.contains_rect(play), "{name}: playback stays a pill in writing mode, as on the touch layout");
            let (pid, id) = (h.app.page().id, crate::new_id());
            h.app.st.audio.recorder = Some((crate::audio::Recorder::silent(&std::env::temp_dir().join(format!("{id}.wav"))), pid, id, crate::now_f()));
            for _ in 0..6 {
                h.run(vec![]);
            }
            let (stop, play) = (control(&h, "Stop recording").unwrap().2, control(&h, "Play").unwrap().2);
            assert!(!stop.intersects(play) && play.left() >= stop.right(), "{name}: the two pills sit side by side: {stop:?} / {play:?}");
            assert!(h.app.st.canvas.sheet.contains_rect(play), "{name}: both on the page");
            // opened up, the playback pill stacks above the recording pill instead of running off the screen
            h.click("Show playback controls");
            for _ in 0..4 {
                h.run(vec![]);
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
            let stop = control(&h, "Stop recording").unwrap().2;
            for label in ["-10", "+10", "Speed", "\u{fe1fe}", "Hide playback controls"] {
                let r = control(&h, label).unwrap_or_else(|| panic!("{name}: open pill lacks {label:?}")).2;
                assert!(screen.contains_rect(r) && !r.intersects(stop), "{name}: {label:?} is on the screen and clear of the recording pill: {r:?} / {stop:?}");
            }
            h.click("Hide playback controls");
            let _ = h.app.st.audio.recorder.take();
        }
    }

    #[test]
    fn desktop_writing_mode_keeps_the_lecture_audio_as_a_pill() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::sized(egui::vec2(560.0, 800.0), Some(1.5), false);
        for _ in 0..20 {
            h.run(vec![]);
        }
        lecture(&mut h, false);
        assert!(control(&h, "Play").is_none() || h.app.st.audio.pill_lift == 0.0, "the bar under the title, not a pill, with the bars up");
        writing(&mut h);
        let play = control(&h, "Play").expect("the pill").2;
        assert!(h.app.st.canvas.sheet.contains_rect(play), "writing mode shows the audio as a pill over the page");
        assert!(!h.nodes.values().any(|(l, _)| l.starts_with("Recording ") && l.contains('·')), "and no bar under the title");
    }

    #[test]
    fn only_warnings_float_over_the_page_in_writing_mode() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(1280.0, 800.0, 2.0);
        h.app.st.say("Saved a thing.");
        assert!(h.app.status_toast(), "with the bars up every message shows");
        writing(&mut h);
        h.app.st.say("Saved a thing.");
        assert!(!h.app.status_toast(), "chatter stays out of the way in writing mode");
        h.app.st.warn("The microphone stopped.");
        assert!(h.app.status_toast(), "a warning still gets through");
        // and the toast row is drawn without the bars: the undo chip of a two-finger tap
        h.app.st.canvas.tap_undone = Some((crate::now_f(), false));
        for _ in 0..8 {
            h.run(vec![]);
        }
        assert!(h.nodes.values().any(|(l, _)| l == "\u{fe08c}  Redo"), "toasts still float over the page");
    }

    /// One more frame at `at` seconds after the start, with the sign of writing (a key typed) or without.
    fn tick(h: &mut Harness, at: f64, typed: bool) {
        h.t = at;
        h.app.st.canvas.typed = typed;
        h.run(vec![]);
    }

    #[test]
    fn writing_mode_starts_by_itself_after_a_stretch_of_writing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(1280.0, 800.0, 2.0);
        let t0 = h.t + 1.0;
        // off by default: hours of typing change nothing
        for k in 0..10 {
            tick(&mut h, t0 + k as f64 * 15.0, true);
        }
        assert!(!h.app.st.p.writing_mode, "never unless asked for");

        h.app.st.p.writing_auto_secs = 60;
        let t0 = h.t + 1.0;
        tick(&mut h, t0, true);
        for k in 1..4 {
            tick(&mut h, t0 + k as f64 * 15.0, true);
        }
        assert!(!h.app.st.p.writing_mode, "45 seconds of writing is not 60");
        // a long pause starts the count again
        tick(&mut h, t0 + 80.0, false);
        tick(&mut h, t0 + 81.0, true);
        tick(&mut h, t0 + 100.0, true);
        assert!(!h.app.st.p.writing_mode, "after a pause of over 20 seconds it counts from the new start");
        // a stroke in flight is never interrupted: the count is up at 145 s, the pen lifts a second later
        tick(&mut h, t0 + 115.0, true);
        tick(&mut h, t0 + 130.0, true);
        assert!(!h.app.st.p.writing_mode, "49 seconds into the new stretch");
        h.app.st.canvas.current = Some(a_stroke());
        tick(&mut h, t0 + 145.0, false);
        assert!(!h.app.st.p.writing_mode, "not in the middle of a stroke");
        h.app.st.canvas.current = None;
        tick(&mut h, t0 + 146.0, false);
        assert!(h.app.st.p.writing_mode, "a minute of writing, and the bars go away when the pen lifts");
        for _ in 0..4 {
            h.run(vec![]);
        }
        assert!(control(&h, "Show the bars").is_some());

        // leaving by hand does not bounce straight back in
        let at = control(&h, "Show the bars").unwrap().2.center();
        press_at(&mut h, at);
        assert!(!h.app.st.p.writing_mode);
        let t1 = h.t + 1.0;
        tick(&mut h, t1, true);
        assert!(!h.app.st.p.writing_mode, "the count starts over after leaving");
    }

    /// Pictures of writing mode on the four devices (with the bars up for comparison): `LEAFNOTES_SHOTS=dir cargo test --release writing_shots -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn writing_shots() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            let before = h.app.st.canvas.sheet;
            h.shot(&dir.join(format!("{name}-bars.png")));
            lecture(&mut h, true);
            writing(&mut h);
            for _ in 0..8 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{name}-writing-playback.png")));
            let (pid, id) = (h.app.page().id, crate::new_id());
            h.app.st.audio.recorder = Some((crate::audio::Recorder::silent(&std::env::temp_dir().join(format!("{id}.wav"))), pid, id, crate::now_f() - 754.0));
            for _ in 0..8 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{name}-writing-recording.png")));
            let _ = h.app.st.audio.recorder.take();
            let page = h.app.st.canvas.sheet;
            eprintln!(
                "WRITING {name}: page {:.1}% of the height (was {:.1}%), {:.1}% of the width",
                page.height() / hgt * 100.0,
                before.height() / hgt * 100.0,
                page.width() / w * 100.0
            );
        }
    }

    // ---- key, password and address fields (fields.rs) ----

    const KEY: &str = "sk-ant-api03-0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-0123456789abcdefghijklxyz";

    /// Settings › AI (Anthropic, no key yet) with the keyboard `kb` dp tall covering the bottom of the screen.
    fn ai_settings(w: f32, hgt: f32, ppp: f32, kb: f32) -> Harness {
        let mut h = device(w, hgt, ppp);
        h.app.st.bars = [0.0, kb, 0.0, 0.0];
        h.app.st.ai.base_url = "https://api.anthropic.com".into();
        h.app.st.modals.open_settings(3);
        for _ in 0..20 {
            h.run(vec![]);
        }
        h
    }

    fn key_in(h: &Harness) -> String {
        h.app.st.ai.keys.get("api.anthropic.com").cloned().unwrap_or_default()
    }

    fn is_input(role: accesskit::Role) -> bool {
        matches!(role, accesskit::Role::TextInput | accesskit::Role::PasswordInput)
    }

    /// The key box, found through its Show / Hide button (the only one on the page): the box right above it.
    /// (The address box above that has its own Paste and Clear.)
    fn key_box(h: &Harness) -> Option<egui::Rect> {
        let show = h.controls.values().find(|(_, l, _)| l == "\u{fe220}  Show" || l == "\u{fe224}  Hide").map(|c| c.2)?;
        h.controls
            .values()
            .filter(|(role, _, r)| is_input(*role) && r.bottom() <= show.top() + 1.0 && (r.left() - show.left()).abs() < 400.0)
            .map(|c| c.2)
            .max_by(|a, b| a.bottom().partial_cmp(&b.bottom()).unwrap())
    }

    /// The button called `label` that belongs to the key box.
    fn key_button(h: &Harness, label: &str) -> Option<egui::Rect> {
        let key = key_box(h)?;
        h.controls.values().filter(|(_, l, r)| l == label && r.top() >= key.bottom() - 1.0).map(|c| c.2).min_by(|a, b| a.top().partial_cmp(&b.top()).unwrap())
    }

    /// The address box (above the key box).
    fn address_box(h: &Harness) -> Option<egui::Rect> {
        let key = key_box(h)?;
        h.controls
            .values()
            .filter(|(role, _, r)| is_input(*role) && r.bottom() <= key.top() && (r.left() - key.left()).abs() < 1.0)
            .map(|c| c.2)
            .max_by(|a, b| a.bottom().partial_cmp(&b.bottom()).unwrap())
    }

    /// Scroll Settings (with the wheel over it) until the key box and its buttons are inside the scrolling area.
    fn reach_the_key(h: &mut Harness) {
        for _ in 0..40 {
            let area = h
                .controls
                .values()
                .filter(|(role, _, r)| *role == accesskit::Role::ScrollBar && r.width() <= 6.0 && r.height() > 100.0)
                .map(|c| c.2)
                .max_by(|a, b| a.left().partial_cmp(&b.left()).unwrap()); // the page's bar is the right-most (the tab list has one too)
            let (Some(area), Some(key)) = (area, key_box(h)) else {
                return;
            };
            let buttons = key_button(h, "\u{fe198}  Paste").map_or(key, |b| b.union(key));
            let dy = if buttons.bottom() > area.bottom() {
                -50.0
            } else if buttons.top() < area.top() {
                50.0
            } else {
                return;
            };
            let p = egui::pos2(key.center().x.min(area.left() - 10.0), area.center().y);
            h.run(vec![egui::Event::PointerMoved(p)]);
            h.run(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                modifiers: Default::default(),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            }]);
            h.run(vec![]);
        }
    }

    fn finger_tap(h: &mut Harness, p: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
        h.run(vec![egui::Event::PointerMoved(p)]);
        h.run(vec![touch(egui::TouchPhase::Start), button(true)]);
        h.run(vec![touch(egui::TouchPhase::End), button(false)]);
        for _ in 0..3 {
            h.run(vec![]);
        }
    }

    fn tap_key_button(h: &mut Harness, label: &str) {
        reach_the_key(h);
        let r = key_button(h, label).unwrap_or_else(|| panic!("no {label} button for the key\n  {}", dump(h)));
        finger_tap(h, r.center());
    }

    /// Where the box, its buttons and its check line are, for a failure message.
    fn dump(h: &Harness) -> String {
        let mut v: Vec<String> =
            h.controls.values().map(|(role, l, r)| format!("{role:?} {l:?} {:.0}x{:.0} at {:.0},{:.0}", r.width(), r.height(), r.left(), r.top())).collect();
        v.sort();
        v.extend(h.texts.values().map(|t| format!("text {t:?}")));
        v.join("\n  ")
    }

    /// Pictures of the key box (pasted, shown, and with the keyboard up) on the four devices:
    /// `LEAFNOTES_SHOTS=dir cargo test --release fields_shots -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn fields_shots() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(&dir).unwrap();
        for ((name, w, hgt, ppp), kb) in DEVICES.into_iter().zip([330.0, 420.0, 300.0, 190.0]) {
            let mut h = ai_settings(w, hgt, ppp, kb);
            crate::clip::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = Some(format!("Bearer {KEY}\n")));
            tap_key_button(&mut h, "\u{fe198}  Paste");
            h.shot(&dir.join(format!("{name}-pasted.png")));
            tap_key_button(&mut h, "\u{fe220}  Show");
            let key = key_box(&h).expect("a key box");
            finger_tap(&mut h, key.center());
            for _ in 0..30 {
                h.run(vec![]);
            }
            h.shot(&dir.join(format!("{name}-shown-keyboard.png")));
        }
    }

    #[test]
    fn a_key_is_one_tap_after_copying_on_every_device() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = ai_settings(w, hgt, ppp, 0.0);
            assert!(key_in(&h).is_empty());
            // copied in a browser: with the line break and "Bearer" that came along
            crate::clip::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = Some(format!("Bearer {KEY}\n")));
            assert!(key_button(&h, "\u{fe198}  Paste").is_some(), "{name}: no Paste button\n  {}", dump(&h));
            tap_key_button(&mut h, "\u{fe198}  Paste");
            assert_eq!(key_in(&h), KEY, "{name}: one tap puts the clean key in\n  {}", dump(&h));
            let want = format!("{}  {} chars · sk-ant-…xyz", crate::icons::CHECK, KEY.len());
            let shown = h.texts.values().any(|l| *l == want);
            assert!(shown, "{name}: the check line says what arrived\n  {}", dump(&h));
            // the buttons are finger targets, the box too
            for label in ["\u{fe198}  Paste", "\u{fe4f6}  Clear", "\u{fe220}  Show"] {
                let r = key_button(&h, label).unwrap_or_else(|| panic!("{name}: no {label} button\n  {}", dump(&h)));
                assert!(r.width() >= 44.0 && r.height() >= 44.0, "{name}: {label} is {:.0}x{:.0}", r.width(), r.height());
            }
            let (key, address) = (key_box(&h), address_box(&h));
            for (what, r) in [("key", key), ("address", address)] {
                let r = r.unwrap_or_else(|| panic!("{name}: no {what} box\n  {}", dump(&h)));
                assert!(r.height() >= 44.0, "{name}: the {what} box is {:.0} dp tall", r.height());
            }
            // Show / Hide
            tap_key_button(&mut h, "\u{fe220}  Show");
            assert!(key_button(&h, "\u{fe224}  Hide").is_some() && key_button(&h, "\u{fe220}  Show").is_none(), "{name}: the button turns into Hide");
            assert_eq!(key_in(&h), KEY, "{name}: showing changes nothing");
            tap_key_button(&mut h, "\u{fe224}  Hide");
            assert!(key_button(&h, "\u{fe220}  Show").is_some(), "{name}: and back");
            // Clear
            tap_key_button(&mut h, "\u{fe4f6}  Clear");
            assert!(key_in(&h).is_empty(), "{name}: clear empties the key");
        }
    }

    #[test]
    fn an_empty_or_unreadable_clipboard_says_so_and_keeps_the_key() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = ai_settings(800.0, 1280.0, 2.0, 0.0);
        h.app.st.ai.set_key("api.anthropic.com", "sk-ant-keep".into());
        h.run(vec![]);
        for (clip, says) in [(Some("  \n".to_string()), "Nothing to paste: copy the text first"), (None, "Couldn't read the clipboard")] {
            crate::clip::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = clip);
            tap_key_button(&mut h, "\u{fe198}  Paste");
            assert_eq!(key_in(&h), "sk-ant-keep", "a failed paste never wipes the key");
            assert!(h.texts.values().any(|l| l == says), "{says:?} not shown\n  {}", dump(&h));
        }
    }

    #[test]
    fn a_wrong_key_is_flagged_and_still_kept() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = ai_settings(800.0, 1280.0, 2.0, 0.0);
        crate::clip::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = Some("sk-proj-0123456789abcdefghijklmnopqrstuvwxyz".into()));
        tap_key_button(&mut h, "\u{fe198}  Paste");
        assert!(h.texts.values().any(|l| l.starts_with(crate::icons::WARNING) && l.contains("sk-ant-")), "the Anthropic prefix is named\n  {}", dump(&h));
        assert_eq!(key_in(&h), "sk-proj-0123456789abcdefghijklmnopqrstuvwxyz", "it warns, it doesn't decide");
    }

    #[test]
    fn typing_in_the_box_is_cleaned_too() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = ai_settings(800.0, 1280.0, 2.0, 0.0);
        let key_box = key_box(&h).expect("a key box");
        finger_tap(&mut h, key_box.center());
        // what Ctrl+V and the keyboard's paste chip deliver
        h.run(vec![egui::Event::Paste(format!("Bearer {KEY}\r\n"))]);
        h.run(vec![]);
        assert_eq!(key_in(&h), KEY);
    }

    #[test]
    fn the_buttons_stay_in_view_with_the_keyboard_open() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // (device, keyboard height in dp): the Tab S11 has a ~420 dp keyboard in portrait, a phone ~300 in portrait, ~190 in landscape
        for ((name, w, hgt, ppp), kb) in DEVICES.into_iter().zip([330.0, 420.0, 300.0, 190.0]) {
            let mut h = ai_settings(w, hgt, ppp, kb);
            let visible = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(w, hgt - kb));
            // scroll to the key box and tap into it
            reach_the_key(&mut h);
            let before = key_box(&h).unwrap_or_else(|| panic!("{name}: no key box\n  {}", dump(&h)));
            finger_tap(&mut h, before.center());
            for _ in 0..30 {
                h.run(vec![]);
            }
            let after = key_box(&h).unwrap_or_else(|| panic!("{name}: key box gone\n  {}", dump(&h)));
            assert!(visible.contains_rect(after), "{name}: the key box {after:?} is hidden by the keyboard (visible {visible:?})\n  {}", dump(&h));
            let paste = key_button(&h, "\u{fe198}  Paste");
            assert!(paste.is_some_and(|r| visible.contains_rect(r)), "{name}: Paste {paste:?} is hidden by the keyboard (visible {visible:?})\n  {}", dump(&h));
        }
    }

    // ---- share into Leaf Notes: the picker, and what lands on the page ----

    use crate::model::Kind;
    use crate::share::{Dest, Item};

    fn shared_link(title: &str) -> Item {
        Item::Link { url: "https://doc.rust-lang.org/std/vec/struct.Vec.html".into(), title: title.into() }
    }

    /// Something is shared into the running app, a few frames later the picker is up.
    fn share(h: &mut Harness, items: Vec<Item>) {
        h.app.offer_share(items);
        for _ in 0..6 {
            h.run(vec![]);
        }
    }

    fn picker_open(h: &Harness) -> bool {
        matches!(h.app.st.modals.top(), Some(ActiveModal::Share(_)))
    }

    fn draft(h: &Harness) -> &crate::share::ShareDraft {
        match h.app.st.modals.top() {
            Some(ActiveModal::Share(d)) => d,
            _ => panic!("the share picker is not open"),
        }
    }

    fn names(h: &Harness) -> Vec<String> {
        // only what the picker itself shows (the notebook pane behind it lists pages too)
        let d = dialog_rect(h, "share");
        let mut v: Vec<String> = h.nodes.values().filter(|(_, r)| d.is_none_or(|d| d.contains_rect(*r))).map(|(l, _)| l.clone()).collect();
        v.sort();
        v
    }

    /// Tap a control of the picker by its name (the same names are in the notebook pane behind it).
    fn try_pick(h: &mut Harness, label: &str) -> bool {
        // a dialog settles over a frame or two after its contents changed: aim at where the control is by then
        for _ in 0..3 {
            h.run(vec![]);
        }
        let d = dialog_rect(h, "share").expect("the picker is not on screen");
        let Some(r) = h
            .nodes
            .values()
            .filter(|(l, r)| l == label && d.contains_rect(*r))
            .map(|(_, r)| *r)
            // the lowest one: on a wide layout the section tabs behind the picker reach up under its top edge, above its list
            .max_by(|a, b| (a.top(), a.left()).partial_cmp(&(b.top(), b.left())).unwrap())
        else {
            return false;
        };
        // a mouse press on a mouse layout, a touch on a finger layout (as `try_click` does)
        if h.touch {
            tap_at(h, r.center());
        } else {
            let p = r.center();
            let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            h.run(vec![egui::Event::PointerMoved(p)]);
            h.run(vec![button(true)]);
            h.run(vec![button(false)]);
            h.run(vec![]);
        }
        true
    }

    fn pick(h: &mut Harness, label: &str) {
        if !try_pick(h, label) {
            panic!("no {label:?} in the picker; it shows {:?}", names(h));
        }
    }

    fn page_by(h: &Harness, title: &str) -> crate::Page {
        h.app
            .store
            .notebooks
            .iter()
            .flat_map(|n| &n.sections)
            .flat_map(|s| &s.pages)
            .find(|p| p.title == title)
            .unwrap_or_else(|| panic!("no page {title:?}"))
            .clone()
    }

    fn open_page(h: &mut Harness) -> crate::Page {
        h.app.page().clone()
    }

    fn title_field(h: &Harness) -> Option<egui::Rect> {
        h.ctx.read_response(egui::Id::unique("share-title")).map(|r| r.rect)
    }

    #[test]
    fn a_share_asks_where_to_put_it_and_starts_on_the_page_that_is_open() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let here = open_page(&mut h);
        share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
        assert!(picker_open(&h));
        // nothing is on the page yet: it is a question first
        assert_eq!(open_page(&mut h).blocks.len(), here.blocks.len());
        let want = Dest { nb: h.app.store.notebooks[0].id, sec: h.app.store.notebooks[0].sections[0].id, page: Some(here.id) };
        assert_eq!(draft(&h).dest, Some(want), "the first time it starts where you are");
        let seen = names(&h);
        for label in ["Study", "Personal", "Lectures", "Ideas", "Quick Notes", "＋  New page here", "Signals & Systems — Week 3", "Add", "Cancel"] {
            assert!(seen.iter().any(|l| l == label), "no {label:?} in the picker: {seen:?}");
        }
        assert!(!seen.iter().any(|l| l == "Fourier — flashcards"), "a flashcard deck is no place for a link");
    }

    #[test]
    fn a_link_is_added_as_a_link_block_with_its_title_on_the_page_picked() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
        pick(&mut h, "Ideas");
        assert_eq!(draft(&h).dest.map(|d| d.page), Some(None), "a section chosen starts a new page in it");
        pick(&mut h, "App ideas");
        let before = page_by(&h, "App ideas").blocks.len();
        pick(&mut h, "Add");
        assert!(!picker_open(&h));
        let page = page_by(&h, "App ideas");
        assert_eq!(page.blocks.len(), before + 1);
        match &page.blocks.last().unwrap().kind {
            Kind::Link { url, title } => {
                assert_eq!((url.as_str(), title.as_str()), ("https://doc.rust-lang.org/std/vec/struct.Vec.html", "Vec in std::vec - Rust"))
            }
            _ => panic!("a link block was expected"),
        }
        assert_eq!(open_page(&mut h).id, page.id, "the app shows where it went");
        assert!(h.app.st.canvas.editing.is_none(), "the link is not opened for typing: no keyboard");
        assert!(!h.app.st.nav.nav_back.is_empty(), "Back goes to where you were");
    }

    #[test]
    fn a_new_page_here_gets_the_shared_title_and_is_the_last_of_its_section() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
        pick(&mut h, "Personal");
        let pages = h.app.store.notebooks[1].sections[0].pages.len();
        assert_eq!(draft(&h).dest.map(|d| (d.nb, d.page)), Some((h.app.store.notebooks[1].id, None)));
        assert_eq!(draft(&h).title, "Vec in std::vec - Rust", "the title is suggested");
        pick(&mut h, "Add");
        let sec = &h.app.store.notebooks[1].sections[0];
        assert_eq!(sec.pages.len(), pages + 1);
        let new = sec.pages.last().unwrap();
        assert_eq!(new.title, "Vec in std::vec - Rust");
        assert!(matches!(new.blocks.as_slice(), [b] if matches!(&b.kind, Kind::Link { title, .. } if title == "Vec in std::vec - Rust")));
        let id = new.id;
        assert_eq!(open_page(&mut h).id, id);
    }

    #[test]
    fn the_title_of_a_new_page_can_be_changed_before_adding() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
        pick(&mut h, "＋  New page here");
        for _ in 0..6 {
            h.run(vec![]);
        }
        let field = title_field(&h).expect("the title field");
        finger_tap(&mut h, field.center());
        h.run(vec![egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND }]);
        h.run(vec![egui::Event::Text("Rust Vec docs".into())]);
        h.run(vec![]);
        assert_eq!(draft(&h).title, "Rust Vec docs");
        pick(&mut h, "Add");
        assert_eq!(open_page(&mut h).title, "Rust Vec docs");
    }

    #[test]
    fn the_last_place_a_share_went_is_preselected_next_time() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        share(&mut h, vec![shared_link("One")]);
        pick(&mut h, "Quick Notes");
        pick(&mut h, "＋  New page here");
        pick(&mut h, "Add");
        let quick = h.app.store.notebooks[0].sections[2].id;
        // go somewhere else entirely, then share again
        h.app.go_to(1, 0, 0);
        share(&mut h, vec![shared_link("Two")]);
        assert_eq!(
            draft(&h).dest,
            Some(Dest { nb: h.app.store.notebooks[0].id, sec: quick, page: None }),
            "\"new page here\" in Quick Notes, not the open page"
        );
        pick(&mut h, "Cancel");
        // an existing page is remembered too, and survives a restart (the setting is saved with the others)
        share(&mut h, vec![shared_link("Three")]);
        pick(&mut h, "Quick notes");
        pick(&mut h, "Add");
        let json = serde_json::to_string(&h.app.st.p).unwrap();
        let back: crate::Prefs = serde_json::from_str(&json).unwrap();
        assert_eq!(back.share_dest, h.app.st.p.share_dest);
        assert_eq!(back.share_dest.map(|d| d.page.is_some()), Some(true));
        h.app.go_to(1, 0, 0);
        share(&mut h, vec![shared_link("Four")]);
        assert_eq!(draft(&h).dest, back.share_dest);
        // an old settings file without the field still loads
        let old: crate::Prefs = serde_json::from_str("{\"dark\":true}").unwrap();
        assert!(old.dark && old.share_dest.is_none());
    }

    #[test]
    fn cancel_adds_nothing_and_cleans_up_what_was_copied_for_it() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("ln-share-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = Harness::new();
        let count = |h: &Harness| h.app.store.notebooks.iter().flat_map(|n| &n.sections).flat_map(|s| &s.pages).map(|p| 1 + p.blocks.len()).sum::<usize>();
        let before = count(&h);
        let remembered = h.app.st.p.share_dest;
        for how in ["Cancel", "\u{fe4f6}", "Esc"] {
            let png = dir.join(format!("{}.png", how.len()));
            image::RgbaImage::new(8, 8).save(&png).unwrap();
            share(&mut h, vec![Item::Image { path: png.clone(), name: "photo.png".into() }, shared_link("x")]);
            assert!(picker_open(&h) && png.exists());
            if how == "Esc" {
                key(&mut h, egui::Key::Escape, egui::Modifiers::NONE)
            } else {
                pick(&mut h, how)
            }
            h.run(vec![]);
            assert!(!picker_open(&h), "{how} closes it");
            assert!(!png.exists(), "{how}: the copy of the picture is deleted");
            assert_eq!(h.app.st.p.share_dest, remembered, "{how}: nothing is remembered");
            assert_eq!(count(&h), before, "{how}: the notes are as they were");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tap_beside_the_picker_does_not_throw_the_share_away() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = device(1280.0, 800.0, 2.0);
        share(&mut h, vec![shared_link("x")]);
        tap_at(&mut h, egui::pos2(8.0, 790.0));
        tap_at(&mut h, egui::pos2(8.0, 120.0));
        assert!(picker_open(&h));
    }

    #[test]
    fn pictures_become_image_blocks_and_the_copy_in_the_cache_is_removed() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("ln-share-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        crate::model::TEST_DATA.with(|t| *t.borrow_mut() = Some(dir.join("data")));
        let png = dir.join("cache/1-photo.png");
        image::RgbaImage::new(40, 30).save(&png).unwrap();
        let mut h = Harness::new();
        let before = open_page(&mut h).blocks.len();
        share(&mut h, vec![Item::Image { path: png.clone(), name: "photo.png".into() }]);
        pick(&mut h, "Add");
        let page = open_page(&mut h);
        assert_eq!(page.blocks.len(), before + 1);
        let Kind::Image { file } = &page.blocks.last().unwrap().kind else { panic!("an image block was expected") };
        let stored = dir.join("data/files").join(file);
        assert_eq!(image::image_dimensions(&stored).unwrap(), (40, 30), "the picture is in the notes' files");
        assert!(!png.exists(), "the temporary copy is gone");
        crate::model::TEST_DATA.with(|t| *t.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_text_is_printed_as_note_blocks_and_several_shares_arrive_in_one_picker() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let before = open_page(&mut h).blocks.len();
        share(&mut h, vec![Item::Text("Some notes\n\n- one\n- two".into())]);
        share(&mut h, vec![shared_link("Second")]);
        assert_eq!(draft(&h).items.len(), 2, "the second share joined the open question");
        pick(&mut h, "Add");
        let blocks = open_page(&mut h).blocks;
        assert!(blocks.len() >= before + 2);
        assert!(blocks.iter().any(|b| matches!(&b.kind, Kind::Link { title, .. } if title == "Second")));
        assert!(blocks.iter().any(|b| b.kind.summary().contains("Some notes")));
    }

    #[test]
    fn a_closed_locked_section_cannot_be_picked() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        {
            let s = &mut h.app.store.notebooks[0].sections[1];
            s.lock = Some(crate::model::Lock { v: 1, salt: String::new(), nonce: String::new(), data: String::new(), kdf: None });
            s.pages = vec![s.placeholder()];
        }
        share(&mut h, vec![shared_link("x")]);
        let before = draft(&h).dest;
        assert!(names(&h).iter().any(|l| l == "\u{fe2fa}  Ideas"), "{:?}", names(&h));
        try_pick(&mut h, "\u{fe2fa}  Ideas");
        assert_eq!(draft(&h).dest, before, "a locked section does nothing when tapped");
    }

    #[test]
    fn if_every_section_is_locked_it_says_so_instead_of_offering_nothing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        for s in h.app.store.notebooks.iter_mut().flat_map(|n| n.sections.iter_mut()) {
            s.lock = Some(crate::model::Lock { v: 1, salt: String::new(), nonce: String::new(), data: String::new(), kdf: None });
            s.pages = vec![s.placeholder()];
        }
        share(&mut h, vec![shared_link("x")]);
        assert_eq!(draft(&h).dest, None);
        assert!(h.texts.values().any(|l| l.starts_with("Every section is locked")), "{:?}", h.texts.values().collect::<Vec<_>>());
        pick(&mut h, "Cancel");
        assert!(!picker_open(&h));
    }

    #[test]
    fn a_destination_deleted_while_the_picker_is_open_asks_again_instead_of_losing_the_share() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        share(&mut h, vec![shared_link("x")]);
        pick(&mut h, "Ideas");
        pick(&mut h, "App ideas");
        h.app.store.notebooks[0].sections[1].pages.clear(); // a sync took the page away
        pick(&mut h, "Add");
        assert!(picker_open(&h), "the share is still there to be placed");
        assert!(draft(&h).dest.is_some());
        pick(&mut h, "Add");
        assert!(!picker_open(&h));
    }

    #[test]
    fn the_picker_comes_on_top_of_what_is_open_and_gives_it_back() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // the app was started by the share while the first-run tour is showing
        let mut h = Harness::new();
        h.app.st.modals.push(ActiveModal::Tour { step: 0, fresh: true });
        h.run(vec![]);
        share(&mut h, vec![shared_link("x")]);
        assert!(picker_open(&h));
        pick(&mut h, "Cancel");
        assert!(matches!(h.app.st.modals.top(), Some(ActiveModal::Tour { .. })));
    }

    #[test]
    fn the_picker_is_usable_with_a_finger_on_the_tablet_and_the_phone_with_the_keyboard_open() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for ((name, w, hgt, ppp), kb) in DEVICES.into_iter().zip(KEYBOARD) {
            let mut h = device(w, hgt, ppp);
            set_bars(&mut h, kb, kb);
            share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
            for _ in 0..24 {
                h.run(vec![]);
            }
            let room = room(&h);
            // Add is reachable (scrolling the sheet if the room is short) and is a full-size target
            let mut add = node(&h, "Add");
            for _ in 0..12 {
                if add.is_some_and(|r| room.expand(1.0).contains_rect(r)) {
                    break;
                }
                let p = room.center();
                h.run(vec![
                    egui::Event::PointerMoved(p),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -200.0),
                        modifiers: Default::default(),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                    },
                ]);
                for _ in 0..12 {
                    h.run(vec![]);
                }
                add = node(&h, "Add");
            }
            let add = add.unwrap_or_else(|| panic!("{name}: no Add button"));
            assert!(room.expand(1.0).contains_rect(add), "{name}: Add {add:?} can't be reached above the keyboard {room:?}");
            assert!(add.width() >= 43.9 && add.height() >= 43.9, "{name}: Add is {:.0}x{:.0}", add.width(), add.height());
            for label in ["Cancel", "＋  New page here"] {
                if let Some(r) = node(&h, label) {
                    assert!(r.height() >= 43.9, "{name}: {label} is {:.0} high", r.height());
                }
            }
        }
    }

    /// The picker for a new page, which has the one field the keyboard comes up for.
    fn picker_for_a_new_page(h: &mut Harness) {
        h.app.offer_share(vec![shared_link("Vec in std::vec - Rust")]);
        if let Some(d) = h.app.st.modals.share_mut() {
            d.dest = d.dest.map(|x| Dest { page: None, ..x });
        }
    }

    #[test]
    fn the_title_field_of_the_picker_stays_above_the_keyboard() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        focus_check(picker_for_a_new_page, "share", |_| egui::Id::unique("share-title"), "Share › title of the new page");
    }

    #[test]
    fn the_picker_keeps_its_size_and_its_buttons_in_place_while_you_choose() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (name, w, hgt, ppp) in DEVICES {
            let mut h = device(w, hgt, ppp);
            share(&mut h, vec![shared_link("Vec in std::vec - Rust")]);
            for _ in 0..24 {
                h.run(vec![]);
            }
            let (rect, add) = (dialog_rect(&h, "share").unwrap(), node(&h, "Add").unwrap());
            for label in ["Ideas", "＋  New page here", "Quick Notes", "Lectures"] {
                pick(&mut h, label);
                for _ in 0..24 {
                    h.run(vec![]);
                }
                assert_eq!((dialog_rect(&h, "share"), node(&h, "Add")), (Some(rect), Some(add)), "{name}: choosing {label:?} moved the dialog or its buttons");
            }
        }
    }

    // ---- focus: a tap outside a text field lets go of it (softkb.rs then hides the keyboard) ----

    fn focused(h: &Harness) -> Option<egui::Id> {
        h.ctx.memory(|m| m.focused())
    }

    /// What the Android soft keyboard does: `softkb::Ctl` driven by the real app's frames, the way `app/frame.rs` drives it,
    /// with a keyboard that is up after a show and down after a hide (or Back).
    #[derive(Default)]
    struct Keyboard {
        ctl: crate::softkb::Ctl,
        up: bool,
        shows: u32,
        hides: u32,
    }

    impl Keyboard {
        fn run(&mut self, h: &mut Harness, events: Vec<egui::Event>) {
            h.run(events);
            let focus = focused(h);
            let out = self.ctl.step(crate::softkb::Frame {
                now: h.t,
                wants: focus.is_some(),
                focus,
                purpose: Some(focus.is_some_and(|f| crate::fields::is_secret(&h.ctx, f))),
                tapped: crate::softkb::tap_on_field(&h.ctx, focus),
                visible: self.up,
            });
            if out.show.is_some() {
                self.up = true;
                self.shows += 1;
            }
            if out.hide {
                self.up = false;
                self.hides += 1;
            }
        }

        fn frames(&mut self, h: &mut Harness, n: usize) {
            for _ in 0..n {
                self.run(h, vec![]);
            }
        }

        fn tap(&mut self, h: &mut Harness, p: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
            self.run(h, vec![egui::Event::PointerMoved(p)]);
            self.run(h, vec![touch(egui::TouchPhase::Start), button(true)]);
            self.run(h, vec![touch(egui::TouchPhase::End), button(false)]);
            // long enough for the grace (0.15 s) to pass and for the keyboard to settle
            self.frames(h, 20);
        }

        /// The system's Back: it hides the keyboard, the field keeps its focus.
        fn back(&mut self) {
            self.up = false;
        }
    }

    /// A touch device on an empty first page, nothing focused, with the settings as they start (never touched).
    fn fresh_page() -> Harness {
        let mut h = device(800.0, 1280.0, 2.0);
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.clear();
        for _ in 0..5 {
            h.run(vec![]);
        }
        assert!(h.app.st.nav.touch_ui && focused(&h).is_none());
        assert_eq!(h.app.st.p.click_to_type_choice, None, "nobody has chosen yet");
        h
    }

    /// The same, for someone who switched "Click empty paper to type" on (a tap on empty paper starts a note).
    fn empty_page() -> Harness {
        let mut h = fresh_page();
        h.app.st.p.click_to_type_choice = Some(true);
        h
    }

    /// Where a field is on screen (a widget's rect is in its layer's own coordinates, and the page is a transformed layer).
    /// (Not `read_response`: it re-runs the interaction, and after a click elsewhere that drops the field's focus.)
    fn rect_of(h: &Harness, id: egui::Id) -> egui::Rect {
        let (layer, rect) =
            h.ctx.viewport(|v| v.this_pass.widgets.get(id).or_else(|| v.prev_pass.widgets.get(id)).map(|w| (w.layer_id, w.rect))).expect("the field is drawn");
        h.ctx.layer_transform_to_global(layer).unwrap_or_default() * rect
    }

    /// A tap on empty paper starts a note; a tap on the note then puts the cursor in it. Returns the note's field.
    fn start_note(h: &mut Harness, kb: &mut Keyboard, on_paper: egui::Pos2) -> egui::Id {
        kb.tap(h, on_paper);
        let id = egui::Id::unique(("ed", h.app.st.canvas.editing.expect("a tap on empty paper starts a note")));
        if focused(h) != Some(id) {
            let at = rect_of(h, id).center();
            kb.tap(h, at);
        }
        assert_eq!(focused(h), Some(id), "the note has the cursor");
        id
    }

    #[test]
    fn a_finger_tap_on_empty_paper_starts_nothing_until_the_person_turns_it_on() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = fresh_page();
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        let (spot, elsewhere) = (sheet.left_top() + egui::vec2(150.0, 200.0), sheet.left_top() + egui::vec2(300.0, 700.0));
        // taps on empty paper: no note, no cursor, no keyboard
        kb.tap(&mut h, spot);
        kb.tap(&mut h, elsewhere);
        assert_eq!((page_blocks(&h), h.app.st.canvas.editing, focused(&h)), (0, None, None), "a finger tap on empty paper starts no note");
        assert_eq!((kb.shows, kb.up), (0, false), "and the keyboard stays down");
        // the Insert tab's Text button still makes a note, with the cursor in it and the keyboard up
        h.app.insert(crate::Kind::Text { text: String::new(), heading: 0 });
        kb.frames(&mut h, 20);
        assert_eq!((page_blocks(&h), h.app.st.canvas.editing.is_some(), kb.up), (1, true, true), "the Text button makes a note and opens the keyboard");
        kb.run(&mut h, vec![egui::Event::Text("hello".into())]); // (an empty note is dropped when the cursor leaves it)
                                                                 // a tap on empty paper only drops the cursor, as before
        kb.tap(&mut h, elsewhere);
        assert_eq!((page_blocks(&h), focused(&h), kb.up), (1, None, false));
        kb.tap(&mut h, spot);
        assert_eq!((page_blocks(&h), kb.shows), (1, 1), "and tapping again starts nothing");
        // switched on in Settings: the paper starts a note again
        h.app.st.p.click_to_type_choice = Some(true);
        kb.tap(&mut h, elsewhere);
        assert_eq!((page_blocks(&h), h.app.st.canvas.editing.is_some()), (2, true), "an explicit \"on\" is respected on a touch screen");
    }

    /// Two stylus taps on empty paper of a fresh touch page (nobody has chosen "Click empty paper to type").
    /// Returns (notes, a note is being edited, tool) after each tap.
    fn stylus_taps_on_a_fresh_page(draw_finger: bool) -> Vec<(usize, bool, crate::Tool)> {
        let mut h = fresh_page();
        h.app.st.p.draw_finger = draw_finger;
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        let mut after = vec![];
        for at in [sheet.left_top() + egui::vec2(150.0, 200.0), sheet.left_top() + egui::vec2(300.0, 700.0)] {
            kb.run(&mut h, pen_touch(1, at.x, at.y, egui::TouchPhase::Start));
            kb.run(&mut h, pen_touch(1, at.x, at.y, egui::TouchPhase::End));
            kb.frames(&mut h, 20);
            after.push((page_blocks(&h), h.app.st.canvas.editing.is_some(), h.app.st.canvas.tool));
        }
        after
    }

    #[test]
    fn a_stylus_tap_on_empty_paper_starts_a_note_only_with_finger_drawing_on() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Draw with a finger on: the pen is not picked up, and the stylus (unlike a finger) starts a note although
        // nobody switched "Click empty paper to type" on. (The second tap, while the empty note has the cursor, only drops it.)
        let taps = stylus_taps_on_a_fresh_page(true);
        assert_eq!(taps[0], (1, true, crate::Tool::Type), "a stylus tap starts a note");
        assert_eq!((taps[1].0, taps[1].1), (0, false), "the next tap drops the cursor, and the empty note with it");
        // The defaults: a stylus tap picks up the pen (as it did before) and starts no note.
        let taps = stylus_taps_on_a_fresh_page(false);
        assert_eq!(taps, vec![(0, false, crate::Tool::Pen); 2], "by default a stylus tap picks up the pen and starts no note");
    }

    #[test]
    fn a_click_with_the_mouse_still_starts_a_note_by_default() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.clear();
        for _ in 0..5 {
            h.run(vec![]);
        }
        assert!(!h.app.st.nav.touch_ui && h.app.st.p.click_to_type_choice.is_none());
        let p = h.app.st.canvas.sheet.left_top() + egui::vec2(150.0, 200.0);
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        h.run(vec![egui::Event::PointerMoved(p)]);
        h.run(vec![button(true)]);
        h.run(vec![button(false)]);
        h.run(vec![]);
        assert_eq!((page_blocks(&h), h.app.st.canvas.editing.is_some()), (1, true), "a click on empty paper starts a note, as it always did");
    }

    #[test]
    fn click_to_type_follows_the_device_until_it_is_chosen_and_old_settings_migrate() {
        use crate::Prefs;
        let from = |json: &str| serde_json::from_str::<Prefs>(json).unwrap().migrate();
        // (touch layout, stylus): the device decides while nothing is chosen
        let default = Prefs::default();
        assert_eq!(default.click_to_type_choice, None);
        assert!(default.click_to_type(false, false), "a mouse clicks to type");
        assert!(!default.click_to_type(true, false), "a finger does not");
        assert!(default.click_to_type(true, true), "a stylus tap still does");
        // a settings file from before the choice existed: `true` was the default, so it shows no choice; `false` can only be a choice
        for json in ["{\"dark\":true}", "{\"click_to_type\":true}"] {
            let p = from(json);
            assert_eq!(p.click_to_type_choice, None, "{json}: never chosen, the device decides");
            assert!(p.click_to_type(false, false) && !p.click_to_type(true, false), "{json}");
        }
        let off = from("{\"click_to_type\":false}");
        assert_eq!(off.click_to_type_choice, Some(false), "an old explicit off is kept");
        assert!(!off.click_to_type(false, false) && !off.click_to_type(true, true), "off stays off on every device");
        // a new explicit choice wins over a stale old key and survives a save and a load
        assert_eq!(from("{\"click_to_type\":false,\"click_to_type_choice\":true}").click_to_type_choice, Some(true));
        for want in [true, false] {
            let p = Prefs { click_to_type_choice: Some(want), ..Prefs::default() };
            let json = serde_json::to_string(&p).unwrap();
            assert!(!json.contains("\"click_to_type\""), "the old key is not written any more");
            let back = from(&json);
            assert_eq!(back.click_to_type_choice, Some(want), "a chosen value is saved");
            assert_eq!((back.click_to_type(true, false), back.click_to_type(false, false)), (want, want), "and wins on touch and mouse");
        }
        // loading what was saved again changes nothing
        let again = from(&serde_json::to_string(&off).unwrap());
        assert_eq!(again.click_to_type_choice, Some(false));
    }

    #[test]
    fn a_tap_on_empty_paper_while_typing_drops_focus_and_hides_the_keyboard_and_starts_nothing() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = empty_page();
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        let (spot, elsewhere) = (sheet.left_top() + egui::vec2(150.0, 200.0), sheet.left_top() + egui::vec2(300.0, 700.0));
        // a tap on empty paper starts a note; a tap on that note puts the cursor in it and the keyboard comes up
        let note = start_note(&mut h, &mut kb, spot);
        let on_note = rect_of(&h, note); // while it is a field; afterwards it is plain text in the same place
        assert_eq!((page_blocks(&h), kb.shows, kb.up), (1, 1, true));
        kb.run(&mut h, vec![egui::Event::Text("hello".into())]);
        // a tap outside it: the cursor goes, the keyboard goes, no second note
        kb.tap(&mut h, elsewhere);
        assert_eq!(focused(&h), None, "focus is dropped");
        assert_eq!(h.app.st.canvas.editing, None);
        assert_eq!((page_blocks(&h), kb.hides, kb.up), (1, 1, false), "no new note, the keyboard hides once");
        // and it doesn't come back by itself, however many frames pass
        kb.frames(&mut h, 120);
        assert_eq!((kb.shows, kb.up, focused(&h)), (1, false, None));
        // just beside the note counts as outside too (it used to give the note focus back)
        kb.tap(&mut h, on_note.center());
        assert_eq!((focused(&h), kb.shows), (Some(note), 2), "a tap on the note opens the keyboard at once");
        let r = on_note;
        kb.tap(&mut h, egui::pos2(r.center().x, r.bottom() + 10.0));
        assert_eq!((focused(&h), kb.up, page_blocks(&h)), (None, false, 1), "a tap just under the note is outside it");
        // the next tap on empty paper is a new tap: it starts a note, as the setting says
        kb.tap(&mut h, elsewhere);
        assert_eq!((page_blocks(&h), h.app.st.canvas.editing.is_some()), (2, true));
    }

    #[test]
    fn after_back_a_tap_outside_ends_the_typing_and_only_a_tap_on_the_field_brings_the_keyboard_back() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = empty_page();
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        let note = start_note(&mut h, &mut kb, sheet.left_top() + egui::vec2(150.0, 200.0));
        let on_note = rect_of(&h, note);
        kb.run(&mut h, vec![egui::Event::Text("hi".into())]);
        kb.back();
        kb.frames(&mut h, 120);
        assert_eq!((kb.up, kb.shows, focused(&h)), (false, 1, Some(note)), "Back hides it and it stays hidden by itself");
        // a tap on empty paper: not on the field, so it must not bring the keyboard back
        kb.tap(&mut h, sheet.left_top() + egui::vec2(300.0, 700.0));
        assert_eq!((kb.up, kb.shows, focused(&h), page_blocks(&h)), (false, 1, None, 1));
        kb.frames(&mut h, 60);
        assert_eq!((kb.up, kb.shows), (false, 1));
        // Back again, this time a tap on the field itself
        kb.tap(&mut h, on_note.center());
        assert_eq!((kb.up, kb.shows, focused(&h)), (true, 2, Some(note)));
        kb.back();
        kb.frames(&mut h, 60); // a second or so later
        kb.tap(&mut h, on_note.center());
        assert_eq!((kb.up, kb.shows), (true, 3), "the field is tapped again: the keyboard returns");
    }

    #[test]
    fn after_back_a_finger_drag_on_the_paper_does_not_bring_the_keyboard_back() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = empty_page();
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        let note = start_note(&mut h, &mut kb, sheet.left_top() + egui::vec2(150.0, 200.0));
        kb.run(&mut h, vec![egui::Event::Text("hi".into())]);
        kb.back();
        kb.frames(&mut h, 60);
        assert_eq!((kb.up, kb.shows, focused(&h)), (false, 1, Some(note)));
        // a pan: the finger goes down on the paper, moves 10 x 30 px and lifts. That is no tap (egui keeps the focus),
        // and a primary release that is not on the field must not count as one on it either
        let from = sheet.left_top() + egui::vec2(300.0, 400.0);
        let touch = |phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: None };
        let button = |pressed, pos| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        kb.run(&mut h, vec![egui::Event::PointerMoved(from)]);
        kb.run(&mut h, vec![touch(egui::TouchPhase::Start, from), button(true, from)]);
        let mut at = from;
        for _ in 0..10 {
            at += egui::vec2(0.0, 30.0);
            kb.run(&mut h, vec![touch(egui::TouchPhase::Move, at), egui::Event::PointerMoved(at)]);
        }
        kb.run(&mut h, vec![touch(egui::TouchPhase::End, at), button(false, at)]);
        kb.frames(&mut h, 30);
        assert_eq!((kb.up, kb.shows), (false, 1), "a drag on the paper must not bring the keyboard back");
    }

    #[test]
    fn a_tap_on_a_printed_pdf_page_while_typing_drops_focus_and_starts_no_note() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = empty_page();
        let mut kb = Keyboard::default();
        let sheet = h.app.st.canvas.sheet;
        // a printed page (a pinned picture named like the printout's pages) under where the note will be typed
        let page = h.app.pg;
        let (nb, sec) = (h.app.nb, h.app.sec);
        h.app.store.notebooks[nb].sections[sec].pages[page].blocks.push(crate::model::Block {
            id: 9001,
            pos: [0.0, 600.0],
            width: 600.0,
            tag: Default::default(),
            kind: crate::model::Kind::Image { file: "lecture-page1.png".into() },
            t: 0.0,
        });
        kb.frames(&mut h, 10);
        start_note(&mut h, &mut kb, sheet.left_top() + egui::vec2(150.0, 100.0));
        kb.run(&mut h, vec![egui::Event::Text("hello".into())]);
        assert_eq!((page_blocks(&h), kb.up, kb.shows), (2, true, 1));
        // a tap on the printed page: it only ends the typing
        kb.tap(&mut h, sheet.left_top() + egui::vec2(300.0, 800.0));
        assert_eq!(focused(&h), None, "focus is dropped");
        assert_eq!((h.app.st.canvas.editing, h.app.st.nav.focus_id), (None, None));
        assert_eq!((page_blocks(&h), kb.up, kb.hides), (2, false, 1), "no new note, the keyboard hides");
        kb.frames(&mut h, 60);
        assert_eq!((kb.up, kb.shows), (false, 1), "and it stays down");
    }

    #[test]
    fn a_mouse_click_on_empty_paper_while_typing_still_starts_a_note() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        for _ in 0..30 {
            h.run(vec![]);
        }
        h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages[h.app.pg].blocks.clear();
        h.run(vec![]);
        let sheet = h.app.st.canvas.sheet;
        for (k, at) in [egui::vec2(150.0, 200.0), egui::vec2(300.0, 400.0)].into_iter().enumerate() {
            let p = sheet.left_top() + at;
            h.run(vec![egui::Event::PointerMoved(p)]);
            h.run(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
            h.run(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
            for _ in 0..5 {
                h.run(vec![]);
            }
            if k == 0 {
                h.run(vec![egui::Event::Text("hi".into())]);
            }
        }
        assert_eq!(page_blocks(&h), 2, "with a mouse a click on empty paper is a new note, as before");
    }

    #[test]
    fn switching_between_fields_never_lets_go_of_the_keyboard_and_a_tap_beside_them_does() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = ai_settings(800.0, 1280.0, 2.0, 0.0);
        reach_the_key(&mut h);
        let (server, key) = (address_box(&h).expect("the server box"), key_box(&h).expect("the key box"));
        let mut kb = Keyboard::default();
        kb.tap(&mut h, server.center());
        let server_id = focused(&h).expect("the server box has focus");
        assert_eq!((kb.shows, kb.up), (1, true));
        // Server → Key → Server: focus moves in the very frame of the tap, the keyboard is never hidden and restarts for each field
        for (k, to) in [key, server, key].into_iter().enumerate() {
            let before = focused(&h);
            let p = to.center();
            let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: None };
            kb.run(&mut h, vec![egui::Event::PointerMoved(p)]);
            kb.run(&mut h, vec![touch(egui::TouchPhase::Start), button(true)]);
            kb.run(&mut h, vec![touch(egui::TouchPhase::End), button(false)]);
            assert!(focused(&h).is_some() && focused(&h) != before, "switch {k}: the tapped field has focus right away");
            for _ in 0..20 {
                kb.run(&mut h, vec![]);
                assert!(focused(&h).is_some(), "switch {k}: no frame without focus");
            }
        }
        assert_eq!((kb.hides, kb.up, kb.shows), (0, true, 4), "the keyboard restarts for each field and is never hidden in between");
        assert_ne!(focused(&h), Some(server_id));
        // a tap beside the box lets go of it and hides the keyboard
        kb.tap(&mut h, egui::pos2(key.left() - 6.0, key.center().y));
        assert_eq!((focused(&h), kb.up, kb.hides), (None, false, 1));
        kb.frames(&mut h, 120);
        assert_eq!((kb.up, kb.shows), (false, 4), "and it stays down");
    }

    /// Samsung DeX and Android multi-window: the window is resized freely, from a 1080p desktop down to a
    /// phone-narrow strip and back, crossing every layout threshold (desktop, compact, phone). Android
    /// hands that over as a configuration change (see `config_changes` in Cargo.toml), so the same app
    /// lives on: the note being typed keeps its text and its focus, the page, the tool and undo stay.
    const DEX_SIZES: [(f32, f32); 6] = [(1920.0, 1080.0), (1000.0, 700.0), (600.0, 900.0), (412.0, 860.0), (860.0, 412.0), (1280.0, 800.0)];

    #[test]
    fn resizing_the_window_keeps_the_note_being_typed_and_its_focus() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        insert_checklist(&mut h);
        let id = h.app.st.canvas.editing.expect("the new checklist is being edited");
        h.run(vec![egui::Event::Text("milk".into())]);
        h.run(vec![]);
        let at = (h.app.nb, h.app.sec, h.app.pg, h.app.page().id);
        let (undo, tool) = (h.app.st.undo.len(), h.app.st.canvas.tool);
        let items = |h: &mut Harness| match &h.app.page().blocks.iter().find(|b| b.id == id).expect("the note is still there").kind {
            crate::model::Kind::Checklist { items } => items.iter().map(|i| i.1.clone()).collect::<Vec<_>>().join("|"),
            _ => panic!("not a checklist any more"),
        };
        assert!(items(&mut h).contains("milk"), "the harness typed into the note");
        for (w, hgt) in DEX_SIZES {
            h.size = egui::vec2(w, hgt);
            for _ in 0..6 {
                h.run(vec![]);
            }
            assert_eq!(h.app.st.canvas.editing, Some(id), "{w}x{hgt}: still editing the note");
            assert_eq!((h.app.nb, h.app.sec, h.app.pg, h.app.page().id), at, "{w}x{hgt}: same page");
            assert_eq!((h.app.st.undo.len(), h.app.st.canvas.tool), (undo, tool), "{w}x{hgt}: undo and tool untouched");
            assert!(items(&mut h).contains("milk"), "{w}x{hgt}: the text is kept");
        }
        // and the keyboard still types into it: the focus survived every layout
        h.run(vec![egui::Event::Text(" and eggs".into())]);
        h.run(vec![]);
        assert!(items(&mut h).contains("milk and eggs"), "typing goes on in the same note: {}", items(&mut h));
    }

    #[test]
    fn resizing_the_window_in_the_middle_of_a_stroke_keeps_it_one_stroke() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for (w, hgt) in DEX_SIZES {
            let mut h = Harness::new();
            blank_page_with_pen(&mut h);
            let page = h.app.page().id;
            write_a_line(&mut h, PAGE_AT);
            assert!(h.app.st.canvas.current.is_some(), "the pen is down");
            let before = h.app.st.canvas.current.as_ref().map_or(0, |s| s.points.len());
            // DeX: the window is dragged to a new size while the pen is still down
            h.size = egui::vec2(w, hgt);
            h.run(vec![]);
            let to = egui::pos2(w.min(1280.0) * 0.45, hgt.min(800.0) * 0.5);
            for i in 0..6 {
                h.run(vec![egui::Event::PointerMoved(to + egui::vec2(i as f32 * 6.0, 0.0))]);
            }
            finish_the_line(&mut h, to + egui::vec2(36.0, 0.0));
            assert_eq!(h.app.page().id, page, "{w}x{hgt}: same page");
            assert_eq!(h.app.st.canvas.tool, crate::Tool::Pen, "{w}x{hgt}: still the pen");
            assert!(h.app.st.canvas.current.is_none(), "{w}x{hgt}: the stroke ended with the pen");
            let strokes = &h.app.page().strokes;
            assert_eq!(strokes.len(), 1, "{w}x{hgt}: one stroke, not dropped and not cut in two");
            assert!(strokes[0].points.len() >= before, "{w}x{hgt}: nothing of what was drawn before the resize is lost");
            assert_eq!(h.app.st.undo.len(), 1, "{w}x{hgt}: one undo step for it");
        }
    }

    // ---- 0.9.0 "Lecture Flow" ----

    fn hold(h: &mut Harness, p: egui::Pos2, pressed: bool) {
        h.run(vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
        ]);
    }

    fn slot_rect(h: &Harness, i: usize) -> egui::Rect {
        h.controls
            .values()
            .find(|(_, l, _)| l.starts_with(&format!("Favourite pen {}:", i + 1)))
            .map(|c| c.2)
            .unwrap_or_else(|| panic!("favourite pen {} on screen", i + 1))
    }

    #[test]
    fn the_favourite_pens_sit_in_bar_2_tap_to_use_hold_to_keep_drag_to_reorder() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.st.canvas.tool = crate::Tool::Pen;
        settle(&mut h);
        // five slots, each a full finger target, in one row
        let rects: Vec<egui::Rect> = (0..5).map(|i| slot_rect(&h, i)).collect();
        for r in &rects {
            assert!(r.width() >= 44.0 && r.height() >= 44.0, "slot {r:?} is a 44 dp target");
            assert!((r.center().y - rects[0].center().y).abs() < 0.5, "one row");
        }
        // tap: write with it
        let want = h.app.st.p.pen_slots[2].expect("a default pen in slot 3");
        hold(&mut h, rects[2].center(), true);
        hold(&mut h, rects[2].center(), false);
        settle(&mut h);
        assert_eq!(h.app.st.pen().color, want.color, "tapping slot 3 picks its pen");
        // hold: keep the pen in hand there
        {
            let i = h.app.st.p.pen;
            h.app.st.p.pens[i].color = [10, 200, 30, 255];
        }
        {
            let i = h.app.st.p.pen;
            h.app.st.p.pens[i].width = 7.5;
        }
        hold(&mut h, rects[0].center(), true);
        for _ in 0..40 {
            h.run(vec![]);
        }
        hold(&mut h, rects[0].center(), false);
        let kept = h.app.st.p.pen_slots[0].expect("slot 1 kept the pen");
        assert_eq!((kept.color, kept.width), ([10, 200, 30, 255], 7.5), "holding saved the pen in hand");
        // drag slot 1 onto slot 4: it moves there and the others close up
        let before = h.app.st.p.pen_slots;
        hold(&mut h, rects[0].center(), true);
        for k in 1..=10 {
            h.run(vec![egui::Event::PointerMoved(rects[0].center().lerp(rects[3].center(), k as f32 / 10.0))]);
        }
        hold(&mut h, rects[3].center(), false);
        settle(&mut h);
        let after = &h.app.st.p.pen_slots;
        assert_eq!(after[3], before[0], "the dragged pen is in slot 4");
        assert_eq!(after[0], before[1], "the rest moved up");
        assert_eq!(after[2], before[3]);
        assert_eq!(after[4], before[4]);
    }

    #[test]
    fn the_radial_palette_offers_the_same_pens_and_a_pick_closes_it() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.st.canvas.tool = crate::Tool::Pen;
        settle(&mut h);
        let at = egui::pos2(760.0, 400.0);
        // an S Pen barrel tap (still, short) on the page opens it there
        let barrel = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: at, force: Some(1.5) };
        h.run(vec![egui::Event::PointerMoved(at), barrel(egui::TouchPhase::Start)]);
        h.run(vec![barrel(egui::TouchPhase::End)]);
        settle(&mut h);
        assert_eq!(h.app.st.canvas.radial.map(|r| r.0), Some(at), "a barrel tap opens the quick palette where the pen is");
        let pens: Vec<(String, egui::Rect)> =
            h.controls.values().filter(|(_, l, r)| l.starts_with("Favourite pen") && r.center().distance(at) < 120.0).map(|c| (c.1.clone(), c.2)).collect();
        assert_eq!(pens.len(), 5, "the five favourites around it: {pens:?}");
        for (l, r) in &pens {
            assert!(r.width() >= 44.0 && r.height() >= 44.0, "{l}: a 44 dp target ({r:?})");
        }
        let (_, r) = pens.iter().find(|(l, _)| l.starts_with("Favourite pen 2:")).expect("pen 2");
        let want = h.app.st.p.pen_slots[1].expect("pen 2");
        hold(&mut h, r.center(), true);
        hold(&mut h, r.center(), false);
        settle(&mut h);
        assert_eq!(h.app.st.pen().color, want.color, "the pick is the pen in hand");
        assert!(h.app.st.canvas.radial.is_none(), "and the palette closes");
        // Q opens it from the keyboard, Esc closes it
        h.run(vec![
            egui::Event::PointerMoved(at),
            egui::Event::Key { key: egui::Key::Q, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
        ]);
        assert!(h.app.st.canvas.radial.is_some());
        h.run(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        assert!(h.app.st.canvas.radial.is_none());
    }

    #[test]
    fn split_view_shows_two_pages_and_a_dragged_note_lands_as_a_linked_snippet() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        h.app.st.p.show_nav = false;
        settle(&mut h);
        h.click("Split view: a second page beside this one (Ctrl+\\)");
        settle(&mut h);
        let other = h.app.st.p.split_with.expect("split view is on");
        assert_ne!(other, h.app.page().id);
        let page = h.app.st.canvas.sheet;
        let divider = h.controls.values().find(|(_, l, _)| l.starts_with("Split view divider")).map(|c| c.2).expect("the divider");
        assert!(page.right() <= divider.left() + 1.0, "the page in front stays left of the divider");
        // 70/30 from the pane's header, then drag the divider back near the middle: it snaps to 50/50
        h.click("70 / 30");
        settle(&mut h);
        assert!((h.app.st.p.split_ratio - 0.7).abs() < 1e-6);
        let d = h.controls.values().find(|(_, l, _)| l.starts_with("Split view divider")).map(|c| c.2).expect("the divider");
        hold(&mut h, d.center(), true);
        for k in 1..=8 {
            h.run(vec![egui::Event::PointerMoved(egui::pos2(d.center().x - k as f32 * 30.0, d.center().y))]);
        }
        let to = egui::pos2(640.0 - 10.0, d.center().y);
        h.run(vec![egui::Event::PointerMoved(to)]);
        hold(&mut h, to, false);
        settle(&mut h);
        assert!((h.app.st.p.split_ratio - 0.5).abs() < 1e-6, "snapped to 50/50, got {}", h.app.st.p.split_ratio);
        // drag the first note of the second page onto the page in front
        let (title, first) = {
            let p = h.app.find_page(other).expect("the second page");
            (p.title.clone(), p.blocks.iter().min_by(|a, b| a.pos[1].total_cmp(&b.pos[1])).map(|b| b.id).expect("a note"))
        };
        let _ = first;
        let note = h
            .controls
            .values()
            .filter(|(_, l, _)| l.starts_with("Drag onto your page as a linked snippet"))
            .map(|c| c.2)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("the second page's notes can be dragged"));
        // egui reports a scene's widgets in the scene's own coordinates: map onto the screen
        let (view, scale) = (h.app.st.canvas.views[&other], h.app.st.canvas.scales[&other]);
        let header =
            h.controls.values().find(|(_, l, r)| l.contains(title.trim()) && r.left() > divider.right()).map(|c| c.2).expect("the second page's header");
        let local = note.left_top() + egui::vec2(20.0, 16.0);
        let from = egui::pos2(divider.right() + (local.x - view.min.x) * scale, header.bottom() + 2.0 + (local.y - view.min.y) * scale);
        let n_before = h.app.page().blocks.len();
        hold(&mut h, from, true);
        for k in 1..=12 {
            h.run(vec![egui::Event::PointerMoved(from.lerp(egui::pos2(300.0, 420.0), k as f32 / 12.0))]);
        }
        assert!(h.app.st.canvas.snippet.is_some(), "a note of the second page is on its way");
        hold(&mut h, egui::pos2(300.0, 420.0), false);
        settle(&mut h);
        assert!(h.app.st.canvas.snippet.is_none());
        let added: Vec<&crate::Block> = h.app.page().blocks.iter().skip(n_before).collect();
        assert!(!added.is_empty(), "the snippet landed on the page in front");
        let link = format!("[[{}]]", title.trim());
        assert!(added.iter().any(|b| matches!(&b.kind, crate::Kind::Text { text, .. } if text.contains(&link))), "with a link back to “{title}”");
        // Swap and Close
        let front = h.app.page().id;
        h.click("Swap: bring this page to the front to write on it");
        settle(&mut h);
        assert_eq!((h.app.page().id, h.app.st.p.split_with), (other, Some(front)));
        h.click("Close split view");
        settle(&mut h);
        assert!(h.app.st.p.split_with.is_none());
    }

    #[test]
    fn the_replay_strip_rewinds_the_ink_and_its_flags_jump_there() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let start = 1_700_000_000.0;
        {
            let page = h.app.page();
            page.recordings = vec![crate::Recording { id: 5, file: "none.wav".into(), start, secs: 600.0 }];
            let n = page.strokes.len().max(1);
            for (i, s) in page.strokes.iter_mut().enumerate() {
                s.t = start + 30.0 + i as f64 * 500.0 / n as f64;
            }
            let mut f = crate::model::block(40.0, 900.0, 200.0, crate::Kind::Text { text: "the key bit".into(), heading: 0 });
            f.tag = crate::Tag::Important;
            f.t = start + 300.0;
            page.blocks.push(f);
        }
        settle(&mut h);
        assert!(h.app.st.canvas.strip_h > 0.0, "a recorded page has the strip");
        let track = h.controls.values().find(|(_, l, _)| l.starts_with("Ink replay")).map(|c| c.2).expect("the track");
        assert!(track.height() >= 40.0, "the track is a finger target ({track:?})");
        assert!(track.top() >= h.app.st.canvas.sheet.bottom(), "the strip sits under the page");
        // tap a third of the way: the page shows its ink as it was then
        let p = egui::pos2(track.left() + track.width() / 3.0, track.center().y);
        hold(&mut h, p, true);
        hold(&mut h, p, false);
        settle(&mut h);
        let (id, at) = h.app.st.canvas.replay.expect("replaying");
        assert_eq!(id, h.app.page().id);
        assert!((at - (start + 200.0)).abs() < 8.0, "a third into the 10-minute lecture, got {}", at - start);
        // the flag: a star on the strip, a tap jumps there
        let star = h.controls.values().find(|(_, l, _)| l.starts_with("Flag at 05:00")).map(|c| c.2).expect("the flag on the strip");
        assert!(star.width() >= 24.0);
        hold(&mut h, star.center(), true);
        hold(&mut h, star.center(), false);
        settle(&mut h);
        assert_eq!(h.app.st.canvas.replay.map(|r| r.1), Some(start + 300.0));
        // Show all leaves the replay
        h.click("Show all");
        settle(&mut h);
        assert!(h.app.st.canvas.replay.is_none());
    }

    #[test]
    fn the_study_pack_turns_flags_into_cards_and_exports_them_for_anki() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        {
            let page = h.app.page();
            let mut f = crate::model::block(40.0, 900.0, 200.0, crate::Kind::Text { text: "Gibbs overshoot is about 9 %".into(), heading: 0 });
            f.tag = crate::Tag::Important;
            f.t = 1_700_000_100.0;
            page.blocks.push(f);
        }
        settle(&mut h);
        h.app.open_study_pack();
        settle(&mut h);
        let Some(ActiveModal::StudyPack(d)) = h.app.st.modals.top() else {
            panic!("the study pack is open");
        };
        assert!(d.cards.iter().any(|c| c.back.contains("Gibbs overshoot")), "the starred note is a card");
        let n = d.keep.iter().filter(|k| **k).count();
        let draft = crate::chrome::study_pack::PackDraft { page: d.page, title: d.title.clone(), cards: d.cards.clone(), keep: d.keep.clone() };
        // the Anki package
        let out = std::env::temp_dir().join(format!("ln-pack-{}.apkg", std::process::id()));
        assert_eq!(h.app.export_pack_to(&draft, &out), Ok(n));
        let bytes = std::fs::read(&out).expect("written");
        assert_eq!(&bytes[..4], b"PK\x03\x04", "a zip");
        assert!(bytes.windows(16).any(|w| w == b"collection.anki2"), "with Anki's collection in it");
        let _ = std::fs::remove_file(&out);
        // … and as a deck next to the page
        let decks_before = h.app.store.notebooks[h.app.nb].sections[h.app.sec].pages.iter().filter(|p| p.kind == crate::PageKind::Deck).count();
        h.click(&format!("Make deck ({n})"));
        settle(&mut h);
        let sec = &h.app.store.notebooks[h.app.nb].sections[h.app.sec];
        assert_eq!(sec.pages.iter().filter(|p| p.kind == crate::PageKind::Deck).count(), decks_before + 1);
        assert!(h.app.st.modals.is_empty(), "the dialog closed");
    }

    #[test]
    fn two_starred_notes_without_a_recording_stay_two_cards_in_anki_and_in_the_deck() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        {
            let page = h.app.page();
            page.recordings.clear();
            let make = |id: u64, y: f32| crate::model::Stroke {
                id,
                points: vec![[100.0, y, 0.8], [180.0, y + 6.0, 0.8]],
                color: [30, 30, 30, 255],
                width: 3.0,
                highlighter: false,
                pen: crate::model::PenKind::Fountain,
                audio: None,
                t: 0.0,
            };
            page.strokes = vec![make(9_001, 2_000.0), make(9_002, 2_600.0)];
            for (id, y) in [(9_011, 2_020.0), (9_012, 2_620.0)] {
                // (an empty note would be tidied away; the words go on the back, the question stays generic)
                let mut f = crate::model::block(40.0, y, 200.0, crate::Kind::Text { text: "Key idea".into(), heading: 0 });
                f.id = id;
                f.tag = crate::Tag::Important;
                f.t = 0.0;
                page.blocks.push(f);
            }
        }
        settle(&mut h);
        h.app.open_study_pack();
        settle(&mut h);
        let Some(ActiveModal::StudyPack(d)) = h.app.st.modals.top() else {
            panic!("the study pack is open");
        };
        let draft = crate::chrome::study_pack::PackDraft { page: d.page, title: d.title.clone(), cards: d.cards.clone(), keep: d.keep.clone() };
        let twins: Vec<usize> = (0..draft.cards.len()).filter(|i| [Some(9_011), Some(9_012)].contains(&draft.cards[*i].flag)).collect();
        assert_eq!(twins.len(), 2, "{:?}", draft.cards);
        assert_eq!(draft.cards[twins[0]].front, draft.cards[twins[1]].front, "both ask the same generic question");
        // Anki: a key (so a GUID) and media of their own, the same on the next export
        let (a, media) = h.app.pack_to_anki(&draft);
        let key = |i: usize| a[i].key.clone();
        assert_ne!(key(twins[0]), key(twins[1]), "a GUID each");
        assert!(a[twins[0]].front.contains(&key(twins[0])) && a[twins[1]].front.contains(&key(twins[1])), "each shows its own ink picture");
        let names: std::collections::HashSet<&str> = media.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names.len(), media.len(), "no two media files share a name");
        let (again, _) = h.app.pack_to_anki(&draft);
        assert_eq!(a.iter().map(|c| &c.key).collect::<Vec<_>>(), again.iter().map(|c| &c.key).collect::<Vec<_>>(), "a re-export names the same notes");
        // the deck: both kept, and a second pack of the page adds nothing twice
        let added = h.app.pack_to_deck(&draft);
        assert!(added >= 2, "both flag cards are kept ({added})");
        assert_eq!(h.app.pack_to_deck(&draft), 0, "the same cards are recognised, not added again");
        let name = crate::deck_name(&draft.title);
        let sec = &h.app.store.notebooks[h.app.nb].sections[h.app.sec];
        let deck = sec.pages.iter().find(|p| p.kind == crate::PageKind::Deck && p.title == name).expect("the deck");
        let srcs: Vec<String> = twins.iter().map(|i| draft.cards[*i].key(draft.page)).collect();
        assert!(srcs.iter().all(|s| deck.cards.iter().filter(|c| c.src.as_ref() == Some(s)).count() == 1), "each flag card once");
        // progress made in the deck travels into the export
        let id = deck.cards.iter().find(|c| c.src.as_ref() == Some(&srcs[0])).map(|c| c.id).expect("card");
        let reviewed = crate::model::CardState { bx: 2, due: 1_900_000_000, ef: 2.6, ivl: 6, reps: 2 };
        h.app.store.study.insert(format!("card{id}"), reviewed);
        let (studied, _) = h.app.pack_to_anki(&draft);
        assert_eq!(studied[twins[0]].state, Some(reviewed));
        assert_eq!(studied[twins[1]].state, None);
    }

    #[test]
    fn the_backlinks_panel_lists_the_linking_line_and_opens_it_beside() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut h = Harness::new();
        let (nb, sec) = (h.app.nb, h.app.sec);
        h.app.go_to(nb, sec, 1);
        settle(&mut h);
        assert!(!h.app.st.cache.backlink_rows.is_empty(), "the sample's first page links to the second");
        let row = h.app.st.cache.backlink_rows[0].clone();
        assert!(row.line.contains("[["), "the row shows the line with the link: {}", row.line);
        h.click("Linked from");
        settle(&mut h);
        h.click("Open it beside this page (split view)");
        settle(&mut h);
        assert_eq!(h.app.st.p.split_with, Some(row.id), "the linking page opens beside this one");
    }
}
