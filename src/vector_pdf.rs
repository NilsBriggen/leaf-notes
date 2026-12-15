//! Vector PDF export (0.7.0).
//!
//! * Ink becomes real PDF paths: each stroke is split into runs of nearly the same width, and each
//!   run is one smooth path (Catmull-Rom through the pen samples, written as cubic Béziers `c`),
//!   stroked with round caps and joins. Highlighters use the Multiply blend mode so whatever is
//!   underneath stays sharp and readable.
//! * Typed notes become real PDF text (selectable, searchable).
//! * Pictures are embedded as pictures (they are pictures to begin with).
//! * The pages of an imported PDF are placed as Form XObjects built from their original content
//!   streams and resources, so their own text layer, fonts and vector drawings come through as
//!   they were: nothing is rasterized.
//!
//! The canvas is cut onto A4 pages (fit to width, title on the first) at rows where as little as
//! possible crosses; whatever does cross a cut is drawn on both pages, each clipped to its part.
use crate::export::{inherited, note_text, num, winansi};
use crate::model::*;
use eframe::egui::{Pos2, Rect, Vec2};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

/// A4 in points, and the margin around the content.
const PW: f32 = 595.0;
const PH: f32 = 842.0;
const MARGIN: f32 = 40.0;
const TITLE_H: f32 = 46.0;
/// Content streams of imported pages are decompressed up to this size (a hostile PDF can't
/// inflate without limit).
const MAX_PAGE_CONTENT: usize = 256 << 20;
/// Pictures are embedded at most this many pixels on their long side.
const MAX_PICTURE_PX: u32 = 2400;

/// Graphics states (opacity, blend mode) a content stream uses: `/LNa{alpha}` (Normal) and
/// `/LNm{alpha}` (Multiply, for highlighters).
#[derive(Default)]
pub(crate) struct GStates {
    normal: Vec<u8>,
    multiply: Vec<u8>,
}

impl GStates {
    pub(crate) fn normal(&mut self, a: u8) -> String {
        let a = if a >= 250 { 255 } else { a };
        if !self.normal.contains(&a) {
            self.normal.push(a);
        }
        format!("/LNa{a} gs\n")
    }

    fn multiply(&mut self, a: u8) -> String {
        if !self.multiply.contains(&a) {
            self.multiply.push(a);
        }
        format!("/LNm{a} gs\n")
    }

    /// Add the states used to an `/ExtGState` dictionary.
    pub(crate) fn install(&self, d: &mut Dictionary) {
        for (list, mode, prefix) in [(&self.normal, "Normal", "LNa"), (&self.multiply, "Multiply", "LNm")] {
            for a in list {
                let f = *a as f32 / 255.0;
                d.set(format!("{prefix}{a}"), Object::Dictionary(dictionary! { "Type" => "ExtGState", "CA" => f, "ca" => f, "BM" => mode }));
            }
        }
    }
}

/// A stroke as runs of nearly constant width: (width in canvas units, points). Consecutive runs
/// share their end point, and round caps close the joint, so a stroke never shows a gap.
pub(crate) fn stroke_runs(s: &Stroke) -> Vec<(f32, Vec<[f32; 2]>)> {
    let xy = |p: &[f32; 3]| [p[0], p[1]];
    match s.points.as_slice() {
        [] => vec![],
        [p] => vec![(crate::canvas::seg_width(s, p[2], 0.0, 0.0), vec![xy(p), xy(p)])],
        pts => {
            let mut out = vec![];
            let (mut cur, mut first_w, mut sum, mut n): (Vec<[f32; 2]>, f32, f32, f32) = (vec![], 0.0, 0.0, 0.0);
            for seg in pts.windows(2) {
                let w = crate::canvas::seg_width(s, (seg[0][2] + seg[1][2]) * 0.5, seg[1][0] - seg[0][0], seg[1][1] - seg[0][1]);
                if !cur.is_empty() && (w - first_w).abs() <= first_w.max(0.05) * 0.12 {
                    cur.push(xy(&seg[1]));
                    sum += w;
                    n += 1.0;
                    continue;
                }
                if !cur.is_empty() {
                    out.push((sum / n, std::mem::take(&mut cur)));
                }
                cur = vec![xy(&seg[0]), xy(&seg[1])];
                (first_w, sum, n) = (w, w, 1.0);
            }
            if !cur.is_empty() {
                out.push((sum / n, cur));
            }
            out
        }
    }
}

/// A smooth path through `pts` (already in PDF space): `m`, then `c` (Catmull-Rom as cubic Béziers),
/// or a single `l` for two points.
fn path_ops(out: &mut String, pts: &[(f32, f32)]) {
    let Some(&(x, y)) = pts.first() else { return };
    let _ = write!(out, "{x:.2} {y:.2} m");
    if pts.len() == 2 {
        let (x, y) = pts[1];
        let _ = write!(out, " {x:.2} {y:.2} l");
        return;
    }
    let n = pts.len();
    for i in 0..n - 1 {
        let (p_prev, p0, p1, p2) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1], pts[(i + 2).min(n - 1)]);
        let c1 = (p0.0 + (p1.0 - p_prev.0) / 6.0, p0.1 + (p1.1 - p_prev.1) / 6.0);
        let c2 = (p1.0 - (p2.0 - p0.0) / 6.0, p1.1 - (p2.1 - p0.1) / 6.0);
        let _ = write!(out, " {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c", c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    }
}

/// Content-stream operators drawing `strokes` as vector paths: highlighters first (Multiply), then
/// ink. `map`: canvas point → PDF user space; `scale`: how much a canvas length grows.
pub(crate) fn ink_ops<'a>(strokes: impl Iterator<Item = &'a Stroke> + Clone, map: &dyn Fn(f32, f32) -> (f32, f32), scale: f32, gs: &mut GStates) -> String {
    let mut out = String::from("1 J 1 j\n");
    for s in strokes.clone().filter(|s| s.highlighter).chain(strokes.filter(|s| !s.highlighter)) {
        if s.points.is_empty() {
            continue;
        }
        out += &if s.highlighter { gs.multiply(s.color[3]) } else { gs.normal(s.color[3]) };
        let _ = writeln!(out, "{:.3} {:.3} {:.3} RG", s.color[0] as f32 / 255.0, s.color[1] as f32 / 255.0, s.color[2] as f32 / 255.0);
        for (w, pts) in stroke_runs(s) {
            let mapped: Vec<(f32, f32)> = pts.iter().map(|p| map(p[0], p[1])).collect();
            let _ = write!(out, "{:.2} w ", (w * scale).max(0.1));
            path_ops(&mut out, &mapped);
            out += " S\n";
        }
    }
    out
}

/// Where a printed PDF page came from, as a Form XObject.
struct Form {
    id: ObjectId,
    /// The page's visible box in its own user space, and its rotation.
    bx: [f32; 4],
    rot: i32,
}

impl Form {
    /// Shown size as width / height (after rotation).
    fn aspect(&self) -> f32 {
        let (w, h) = (self.bx[2] - self.bx[0], self.bx[3] - self.bx[1]);
        if self.rot == 90 || self.rot == 270 {
            h / w.max(1.0)
        } else {
            w / h.max(1.0)
        }
    }

    /// The `cm` matrix placing this page into `(ax, ay_top, aw, ah)` (PDF space, top-left anchored),
    /// following its rotation.
    fn matrix(&self, ax: f32, ay_top: f32, aw: f32, ah: f32) -> [f32; 6] {
        let [x0, y0, x1, y1] = self.bx;
        let (w, h) = ((x1 - x0).max(1e-3), (y1 - y0).max(1e-3));
        // (u, v) in 0..1 across / down the shown page, as linear functions of the user-space point
        let ((ux, uy, u0), (vx, vy, v0)) = match self.rot {
            90 => ((0.0, 1.0 / h, -y0 / h), (1.0 / w, 0.0, -x0 / w)),
            180 => ((-1.0 / w, 0.0, x1 / w), (0.0, 1.0 / h, -y0 / h)),
            270 => ((0.0, -1.0 / h, y1 / h), (-1.0 / w, 0.0, x1 / w)),
            _ => ((1.0 / w, 0.0, -x0 / w), (0.0, -1.0 / h, y1 / h)),
        };
        [aw * ux, -ah * vx, aw * uy, -ah * vy, ax + aw * u0, ay_top - ah * v0]
    }
}

/// Make a Form XObject of page `pid` of `doc` (its content streams joined, its resources kept).
fn page_form(doc: &mut Document, pid: ObjectId) -> Option<Form> {
    let bx = inherited(doc, pid, b"CropBox")
        .or_else(|| inherited(doc, pid, b"MediaBox"))
        .and_then(|o| match o {
            Object::Reference(r) => doc.get_object(*r).ok(),
            other => Some(other),
        })
        .and_then(|o| o.as_array().ok())
        .map(|a| a.iter().map(num).collect::<Vec<_>>())
        .filter(|b| b.len() == 4)?;
    let bx = [bx[0].min(bx[2]), bx[1].min(bx[3]), bx[0].max(bx[2]), bx[1].max(bx[3])];
    let rot = inherited(doc, pid, b"Rotate").map(|o| (num(o) as i32).rem_euclid(360)).unwrap_or(0);
    let res = match inherited(doc, pid, b"Resources") {
        Some(Object::Reference(r)) => Object::Reference(*r),
        Some(Object::Dictionary(d)) => Object::Dictionary(d.clone()),
        _ => Object::Dictionary(Dictionary::new()),
    };
    let content = doc.get_page_content_with_limit(pid, MAX_PAGE_CONTENT).ok()?;
    let mut form = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "FormType" => 1,
            "BBox" => bx.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
            "Resources" => res,
        },
        content,
    );
    let _ = form.compress();
    Some(Form { id: doc.add_object(form), bx, rot })
}

/// A picture ready to embed: its pixels as JPEG and their size.
struct Picture {
    jpeg: Vec<u8>,
    w: u32,
    h: u32,
}

fn load_picture(files: &Path, file: &str) -> Option<Picture> {
    if !safe_name(file) {
        return None;
    }
    let raw = crate::attach::read(&files.join(file)).ok()?;
    let img = image::load_from_memory(&raw).ok()?;
    let img = if img.width().max(img.height()) > MAX_PICTURE_PX { img.thumbnail(MAX_PICTURE_PX, MAX_PICTURE_PX) } else { img };
    // transparent parts on white paper
    let rgba = img.to_rgba8();
    let rgb = image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])])
    });
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode_image(&rgb).ok()?;
    Some(Picture { jpeg, w: rgb.width(), h: rgb.height() })
}

/// What a block is drawn as.
enum Look {
    /// A page of the imported PDF (index into the forms).
    Form(usize),
    /// A picture (index into the pictures).
    Picture(usize),
    /// Typed text, with its font size factor and whether it is bold.
    Text(String, f32, bool),
    /// Nothing drawable (an empty note, a picture that couldn't be read).
    Nothing,
}

/// Lines of `text` wrapped to about `per_line` characters.
fn wrap(text: &str, per_line: usize) -> Vec<String> {
    let mut lines = vec![];
    for line in text.lines() {
        let mut cur = String::new();
        for word in line.split(' ') {
            if cur.chars().count() + word.chars().count() + 1 > per_line && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        lines.push(cur);
    }
    lines
}

/// Export the whole page as a vector PDF on A4 pages. Returns how many A4 pages it took.
pub fn export_vector(page: &Page, files: &Path, heights: &dyn Fn(u64) -> Option<f32>, note_size: f32, out: &Path) -> Result<usize, String> {
    let bytes = vector_pdf(page, files, heights, note_size)?;
    crate::storage::write_atomic(out, &bytes.0).map_err(|e| format!("Couldn't write the PDF ({e})"))?;
    Ok(bytes.1)
}

/// The PDF bytes and the number of A4 pages.
pub(crate) fn vector_pdf(page: &Page, files: &Path, heights: &dyn Fn(u64) -> Option<f32>, note_size: f32) -> Result<(Vec<u8>, usize), String> {
    // Start from the imported PDF when there is one: its pages become forms in the same document,
    // so every font, image and text object they use is already here.
    let printout = crate::export::printout_source(page, heights);
    let source = printout.as_ref().and_then(|(pdf, _)| {
        let raw = crate::attach::read(&files.join(pdf)).ok()?;
        Document::load_mem(&raw).ok().filter(|d| !d.is_encrypted()).map(|d| (pdf.clone(), d))
    });
    let (mut doc, printed_pdf) = match source {
        Some((pdf, d)) => (d, Some(pdf)),
        None => (Document::with_version("1.5"), None),
    };
    if doc.version.as_str() < "1.4" {
        // transparency (highlighters) needs 1.4
        doc.version = "1.5".into();
    }
    let source_pages = doc.get_pages();
    let mut forms: Vec<Form> = vec![];
    let mut form_of_page: HashMap<u32, usize> = HashMap::new();
    let mut pictures: Vec<Picture> = vec![];

    // what each block looks like, and where it sits on the canvas
    let mut items: Vec<(Rect, Look)> = vec![];
    for b in &page.blocks {
        let look = match &b.kind {
            Kind::Image { file } => {
                let printed = printed_pdf.as_ref().and_then(|pdf| {
                    let (stem, n) = file.strip_suffix(".png")?.rsplit_once("-page")?;
                    let n: u32 = n.parse().ok()?;
                    (format!("{stem}.pdf") == *pdf).then_some(n)
                });
                let form = printed.and_then(|n| {
                    if let Some(i) = form_of_page.get(&n) {
                        return Some(*i);
                    }
                    let f = page_form(&mut doc, *source_pages.get(&n)?)?;
                    forms.push(f);
                    form_of_page.insert(n, forms.len() - 1);
                    Some(forms.len() - 1)
                });
                match form {
                    Some(i) => Look::Form(i),
                    None => match load_picture(files, file) {
                        Some(p) => {
                            pictures.push(p);
                            Look::Picture(pictures.len() - 1)
                        }
                        None => Look::Nothing,
                    },
                }
            }
            Kind::Text { heading, .. } => {
                let t = note_text(&b.kind);
                let (k, bold) = match heading {
                    1 => (1.6, true),
                    2 => (1.35, true),
                    3 => (1.15, true),
                    _ => (1.0, false),
                };
                if t.trim().is_empty() {
                    Look::Nothing
                } else {
                    Look::Text(t, k, bold)
                }
            }
            other => {
                let t = note_text(other);
                if t.trim().is_empty() {
                    Look::Nothing
                } else {
                    Look::Text(t, 1.0, false)
                }
            }
        };
        let h = heights(b.id).unwrap_or_else(|| match &look {
            Look::Form(i) => b.width / forms[*i].aspect().max(0.05),
            Look::Picture(i) => b.width * pictures[*i].h as f32 / pictures[*i].w.max(1) as f32,
            Look::Text(t, k, _) => {
                let per = ((b.width / (note_size * k * 0.5)) as usize).max(8);
                wrap(t, per).len() as f32 * note_size * k * 1.35 + 8.0
            }
            Look::Nothing => 30.0,
        });
        items.push((Rect::from_min_size(Pos2::new(b.pos[0], b.pos[1]), Vec2::new(b.width, h)), look));
    }

    // the part of the canvas that has anything on it
    let stroke_rects: Vec<Rect> = page
        .strokes
        .iter()
        .filter(|s| !s.points.is_empty())
        .map(|s| {
            let mut r = Rect::NOTHING;
            for p in &s.points {
                r = r.union(Rect::from_center_size(Pos2::new(p[0], p[1]), Vec2::splat(s.width * 1.8 + 2.0)));
            }
            r
        })
        .collect();
    let mut content = Rect::NOTHING;
    for r in items.iter().filter(|(_, l)| !matches!(l, Look::Nothing)).map(|(r, _)| *r).chain(stroke_rects.iter().copied()) {
        content = content.union(r);
    }
    if !content.is_positive() {
        return Err("This page is empty — nothing to export.".into());
    }
    let content = content.expand(8.0);
    let s = (PW - 2.0 * MARGIN) / content.width();

    // cut onto A4 pages where as little as possible crosses the cut
    let obstacles: Vec<Rect> = items.iter().filter(|(_, l)| !matches!(l, Look::Nothing)).map(|(r, _)| *r).chain(stroke_rects.iter().copied()).collect();
    let crossing = |y: f32| obstacles.iter().filter(|r| r.top() < y && r.bottom() > y).count();
    let mut bands: Vec<(f32, f32)> = vec![];
    let mut y = content.top();
    while y < content.bottom() - 0.5 {
        let first = bands.is_empty();
        let avail = (PH - 2.0 * MARGIN - if first { TITLE_H } else { 0.0 }) / s;
        let mut end = (y + avail).min(content.bottom());
        if end < content.bottom() {
            let lo = end - avail * 0.18;
            let (mut best, mut best_n) = (end, crossing(end));
            let mut cand = end;
            while cand > lo && best_n > 0 {
                cand -= 2.0;
                let n = crossing(cand);
                if n < best_n {
                    (best, best_n) = (cand, n);
                }
            }
            end = best;
        }
        bands.push((y, end));
        y = end;
    }

    // shared resources
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let bold = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica-Bold", "Encoding" => "WinAnsiEncoding" });
    let picture_ids: Vec<ObjectId> = pictures
        .iter()
        .map(|p| {
            doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => p.w as i64,
                    "Height" => p.h as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                    "Filter" => "DCTDecode"
                },
                p.jpeg.clone(),
            ))
        })
        .collect();

    let pages_id = doc.new_object_id();
    let mut kids = vec![];
    for (k, &(y0, y1)) in bands.iter().enumerate() {
        let top = PH - MARGIN - if k == 0 { TITLE_H } else { 0.0 };
        let bottom = top - (y1 - y0) * s;
        let map = |x: f32, y: f32| (MARGIN + (x - content.left()) * s, top - (y - y0) * s);
        let band = Rect::from_min_max(Pos2::new(content.left(), y0), Pos2::new(content.right(), y1));
        let mut gs = GStates::default();
        let mut xobjects = Dictionary::new();
        let mut ops = String::new();
        let _ = writeln!(ops, "q {MARGIN:.2} {bottom:.2} {:.2} {:.2} re W n", content.width() * s, top - bottom);
        // pictures and printed pages first: everything else goes on top
        for (r, look) in items.iter().filter(|(r, _)| r.intersects(band)) {
            let (ax, ay_top) = map(r.left(), r.top());
            let (aw, ah) = (r.width() * s, r.height() * s);
            match look {
                Look::Form(i) => {
                    let m = forms[*i].matrix(ax, ay_top, aw, ah);
                    xobjects.set(format!("LNp{i}"), Object::Reference(forms[*i].id));
                    let _ = writeln!(ops, "q {:.5} {:.5} {:.5} {:.5} {:.3} {:.3} cm /LNp{i} Do Q", m[0], m[1], m[2], m[3], m[4], m[5]);
                }
                Look::Picture(i) => {
                    xobjects.set(format!("LNi{i}"), Object::Reference(picture_ids[*i]));
                    let _ = writeln!(ops, "q {aw:.3} 0 0 {ah:.3} {ax:.3} {:.3} cm /LNi{i} Do Q", ay_top - ah);
                }
                _ => {}
            }
        }
        // typed notes
        let mut text_ops: Vec<u8> = vec![];
        for (r, look) in items.iter().filter(|(r, _)| r.intersects(band)) {
            let Look::Text(t, k, b) = look else { continue };
            if text_ops.is_empty() {
                text_ops.extend_from_slice(gs.normal(255).as_bytes());
            }
            let size = note_size * k * s;
            let per = ((r.width() / (note_size * k * 0.5)) as usize).max(8);
            let (tx, ty) = map(r.left(), r.top() + note_size * k * 1.1);
            text_ops.extend_from_slice(
                format!("BT /{} {size:.2} Tf 0.12 0.16 0.23 rg {:.2} TL 1 0 0 1 {tx:.2} {ty:.2} Tm\n", if *b { "LNb" } else { "LNf" }, size * 1.35).as_bytes(),
            );
            for line in wrap(t, per) {
                text_ops.push(b'(');
                text_ops.extend(winansi(&line));
                text_ops.extend_from_slice(b") Tj T*\n");
            }
            text_ops.extend_from_slice(b"ET\n");
        }
        // ink
        let strokes = page.strokes.iter().zip(&stroke_rects).filter(|(_, r)| r.intersects(band)).map(|(s, _)| s);
        let ink = ink_ops(strokes, &map, s, &mut gs);
        let mut bytes = ops.into_bytes();
        bytes.extend(text_ops);
        bytes.extend_from_slice(ink.as_bytes());
        bytes.extend_from_slice(b"Q\n");
        if k == 0 {
            bytes.extend_from_slice(gs.normal(255).as_bytes());
            bytes.extend_from_slice(format!("BT /LNb 20 Tf 0.1 0.13 0.16 rg {MARGIN} {:.2} Td (", PH - MARGIN - 22.0).as_bytes());
            let title = if page.title.trim().is_empty() { "Untitled page" } else { page.title.trim() };
            bytes.extend(winansi(title));
            bytes.extend_from_slice(b") Tj ET\n");
        }
        bytes.extend_from_slice(format!("BT /LNf 9 Tf 0.5 0.55 0.6 rg {:.2} 20 Td ({}) Tj ET\n", PW / 2.0 - 4.0, k + 1).as_bytes());
        let mut gstates = Dictionary::new();
        gs.install(&mut gstates);
        let mut stream = Stream::new(Dictionary::new(), bytes);
        let _ = stream.compress();
        let contents = doc.add_object(stream);
        let pid = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => contents,
            "MediaBox" => vec![0.into(), 0.into(), PW.into(), PH.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "LNf" => font, "LNb" => bold },
                "ExtGState" => gstates,
                "XObject" => xobjects,
            }
        });
        kids.push(Object::Reference(pid));
    }
    let count = kids.len();
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count as i64 }));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    // the imported PDF's own page tree, outlines and forms are no longer reachable: drop them
    doc.prune_objects();
    let mut bytes = vec![];
    doc.save_to(&mut bytes).map_err(|e| format!("Couldn't write the PDF ({e})"))?;
    Ok((bytes, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::Content;

    fn ink(points: Vec<[f32; 3]>, color: [u8; 4], width: f32, pen: PenKind, highlighter: bool) -> Stroke {
        Stroke { id: new_id(), points, color, width, highlighter, pen, t: 0.0 }
    }

    /// Every operator in every content stream of page `n` (1-based), forms included.
    fn operators(doc: &Document, n: u32) -> Vec<String> {
        let pid = doc.get_pages()[&n];
        let mut ops: Vec<String> = Content::decode(&doc.get_page_content(pid)).unwrap().operations.into_iter().map(|o| o.operator).collect();
        if let Ok((Some(res), _)) = doc.get_page_resources(pid) {
            if let Ok(xo) = res.get(b"XObject").and_then(Object::as_dict) {
                for (_, r) in xo.iter() {
                    let s = doc.get_object(r.as_reference().unwrap()).unwrap().as_stream().unwrap();
                    if s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form") {
                        let c = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                        ops.extend(Content::decode(&c).unwrap().operations.into_iter().map(|o| o.operator));
                    }
                }
            }
        }
        ops
    }

    fn image_xobjects(doc: &Document) -> usize {
        doc.objects.values().filter(|o| o.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))).count()
    }

    fn render(bytes: &[u8], page: usize) -> image::RgbaImage {
        let doc = hayro::hayro_syntax::Pdf::new(bytes.to_vec()).unwrap();
        let pix = hayro::PixmapSettings { x_scale: 1.0, y_scale: 1.0, bg_color: hayro::vello_cpu::color::palette::css::WHITE };
        let png = hayro::render(&doc.pages()[page], &hayro::RenderCache::new(), &Default::default(), &Default::default(), &pix).into_png().unwrap();
        image::load_from_memory(&png).unwrap().to_rgba8()
    }

    #[test]
    fn handwriting_is_exported_as_vector_paths_not_pixels() {
        let dir = std::env::temp_dir().join(format!("leafnotes-vector-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut page = Page::new("Lecture 3 — Fourier");
        page.blocks.push(block(20.0, 20.0, 400.0, Kind::Text { text: "Typed **note** stays text".into(), heading: 0 }));
        // a curvy fountain-pen stroke with changing pressure, a dot, and a highlighter
        let curve: Vec<[f32; 3]> = (0..40).map(|i| [40.0 + i as f32 * 10.0, 200.0 + (i as f32 * 0.4).sin() * 30.0, 0.3 + (i % 10) as f32 * 0.07]).collect();
        page.strokes.push(ink(curve, [20, 20, 160, 255], 3.0, PenKind::Fountain, false));
        page.strokes.push(ink(vec![[300.0, 300.0, 1.0]], [0, 0, 0, 255], 4.0, PenKind::Ballpoint, false));
        page.strokes.push(ink(vec![[20.0, 30.0, 1.0], [300.0, 30.0, 1.0]], [253, 224, 71, 120], 16.0, PenKind::Marker, true));
        let (bytes, n) = vector_pdf(&page, &dir, &|_| None, 15.0).unwrap();
        assert_eq!(n, 1);
        let doc = Document::load_mem(&bytes).unwrap();
        assert_eq!(image_xobjects(&doc), 0, "no picture of the handwriting: it's all vector");
        let ops = operators(&doc, 1);
        let count = |op: &str| ops.iter().filter(|o| o.as_str() == op).count();
        assert!(count("m") >= 3 && count("S") >= 3, "a path per stroke run: {ops:?}");
        assert!(count("c") >= 30, "the curve is drawn with Bézier segments, not a polyline of pixels: {}", count("c"));
        assert!(count("J") >= 1 && count("j") >= 1, "round caps and joins");
        assert!(count("Tj") >= 2 && count("BT") >= 2, "title and typed note are real text");
        let text = doc.extract_text(&[1]).unwrap();
        assert!(text.contains("Typed note stays text"), "typed notes are selectable text: {text:?}");
        assert!(text.contains("Lecture 3"), "{text:?}");
        // the highlighter blends with Multiply
        let res = doc.get_page_resources(doc.get_pages()[&1]).unwrap().0.unwrap().clone();
        let gs = res.get(b"ExtGState").unwrap().as_dict().unwrap();
        assert_eq!(gs.get(b"LNm120").unwrap().as_dict().unwrap().get(b"BM").unwrap().as_name().unwrap(), b"Multiply");
        // and it renders: ink where the stroke is
        let img = render(&bytes, 0);
        let dark = img.pixels().filter(|p| p.0[2] > 100 && p.0[0] < 90 && p.0[1] < 90).count();
        assert!(dark > 50, "blue ink visible ({dark} px)");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pressure_changes_split_a_stroke_into_runs_that_join_without_gaps() {
        let s = ink(vec![[0.0, 0.0, 0.1], [10.0, 0.0, 0.1], [20.0, 0.0, 1.0], [30.0, 0.0, 1.0], [40.0, 0.0, 1.0]], [0; 4], 4.0, PenKind::Fountain, false);
        let runs = stroke_runs(&s);
        assert!(runs.len() >= 2, "{runs:?}");
        for w in runs.windows(2) {
            assert_eq!(w[0].1.last(), w[1].1.first(), "consecutive runs share their joint");
        }
        let total: usize = runs.iter().map(|r| r.1.len() - 1).sum();
        assert_eq!(total, 4, "every segment drawn exactly once");
        // constant pressure: one run
        let flat = ink((0..20).map(|i| [i as f32, 0.0, 0.5]).collect(), [0; 4], 4.0, PenKind::Ballpoint, false);
        assert_eq!(stroke_runs(&flat).len(), 1);
    }

    #[test]
    fn imported_pdf_pages_keep_their_text_layer_and_vectors() {
        let dir = std::env::temp_dir().join(format!("leafnotes-vector-pdf-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a 2-page lecture PDF with real text (Courier) and a vector rectangle, page 2 rotated
        let mut src = Document::with_version("1.4");
        let pages_id = src.new_object_id();
        let f = src.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier", "Encoding" => "WinAnsiEncoding" });
        let res = src.add_object(dictionary! { "Font" => dictionary! { "F0" => f } });
        let c1 = src.add_object(Stream::new(dictionary! {}, b"BT /F0 24 Tf 60 700 Td (Eigenvalues slide) Tj ET 0 0 1 rg 100 100 200 200 re f\n".to_vec()));
        let c2 = src.add_object(Stream::new(dictionary! {}, b"BT /F0 24 Tf 60 500 Td (Second page) Tj ET\n".to_vec()));
        let p1 = src.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => c1, "Resources" => res, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()] });
        let p2 = src.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => c2, "Resources" => res, "Rotate" => 90, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()] });
        src.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![p1.into(), p2.into()], "Count" => 2 }));
        let cat = src.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        src.trailer.set("Root", cat);
        src.save(dir.join("91.pdf")).unwrap();
        // the PNG previews exist too, but must not be what ends up in the export
        let png = image::RgbImage::from_pixel(60, 84, image::Rgb([200, 200, 200]));
        png.save(dir.join("91-page1.png")).unwrap();
        png.save(dir.join("91-page2.png")).unwrap();

        let mut page = Page::new("Lecture");
        page.blocks.push(block(0.0, 0.0, 595.0, Kind::Image { file: "91-page1.png".into() }));
        page.blocks.push(block(0.0, 900.0, 842.0, Kind::Image { file: "91-page2.png".into() }));
        page.strokes.push(ink(vec![[100.0, 300.0, 1.0], [200.0, 320.0, 1.0], [300.0, 300.0, 1.0]], [220, 30, 30, 255], 4.0, PenKind::Ballpoint, false));
        let heights = |_| None;
        let (bytes, n) = vector_pdf(&page, &dir, &heights, 15.0).unwrap();
        assert!(n >= 2, "{n} pages");
        let doc = Document::load_mem(&bytes).unwrap();
        assert_eq!(image_xobjects(&doc), 0, "printed pages come through as vectors, not their PNG previews");
        // the original text operators and font are inside the forms
        let forms: Vec<&Stream> = doc
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form"))
            .collect();
        assert_eq!(forms.len(), 2);
        let all: String = forms.iter().map(|s| String::from_utf8_lossy(&s.decompressed_content().unwrap_or_else(|_| s.content.clone())).to_string()).collect();
        assert!(all.contains("(Eigenvalues slide) Tj") && all.contains("(Second page) Tj"), "text layer preserved: {all}");
        assert!(all.contains("re f"), "vector drawing preserved");
        let ops = operators(&doc, 1);
        assert!(ops.iter().any(|o| o == "Do") && ops.iter().any(|o| o == "c" || o == "l"), "{ops:?}");
        // the source PDF's own page tree is gone: only the new A4 pages remain
        assert_eq!(doc.get_pages().len(), n);
        // renders: the blue square of the slide and the red ink are both there
        let img = render(&bytes, 0);
        let blue = img.pixels().filter(|p| p.0[2] > 200 && p.0[0] < 60 && p.0[1] < 60).count();
        let red = img.pixels().filter(|p| p.0[0] > 180 && p.0[1] < 90 && p.0[2] < 90).count();
        assert!(blue > 200 && red > 20, "blue {blue} red {red}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pictures_are_embedded_and_cuts_avoid_crossing_content() {
        let dir = std::env::temp_dir().join(format!("leafnotes-vector-pic-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 200, 0, 255])).save(dir.join("p.png")).unwrap();
        let mut page = Page::new("Long");
        page.blocks.push(block(0.0, 0.0, 400.0, Kind::Image { file: "p.png".into() }));
        // a long page of lines of text, one every 60 units
        for i in 0..60 {
            page.blocks.push(block(0.0, 260.0 + i as f32 * 60.0, 500.0, Kind::Text { text: format!("Line {i}"), heading: 0 }));
        }
        let heights = |_| None;
        let (bytes, n) = vector_pdf(&page, &dir, &heights, 15.0).unwrap();
        assert!(n >= 3, "{n}");
        let doc = Document::load_mem(&bytes).unwrap();
        assert_eq!(image_xobjects(&doc), 1, "the picture is embedded once");
        let mut text = String::new();
        for p in 1..=n as u32 {
            text += &doc.extract_text(&[p]).unwrap();
        }
        for i in 0..60 {
            assert!(text.contains(&format!("Line {i}")), "line {i} on some page");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_pages_are_refused() {
        let heights = |_| None;
        assert!(vector_pdf(&Page::new("x"), Path::new("."), &heights, 15.0).is_err());
    }
}
