//! Tiles: fixed-size squares of rendered pixels that are cached by what they show.
//!
//! A page at some zoom is cut into [`TILE`]-pixel squares. Panning or zooming asks the cache for
//! the squares in view; only the ones that are missing are rendered (on the job runner, and
//! dropped again if they scroll out of view first), never the whole page.
//!
//! Two kinds of tile exist:
//! - **PDF tiles** ([`render_pdf_tiles`]): a region of a PDF page rendered by `hayro` with the page
//!   shifted so the region lands at the origin of a small pixmap.
//! - **Ink tiles** ([`render_ink_tile`]): the pen strokes of a page rasterised into a transparent
//!   square, so a page with thousands of strokes is one picture per tile instead of thousands of
//!   segments per frame. The ink rasteriser covers what a stroke is made of (round-capped segments
//!   of the pen's width, drawn once per stroke so a translucent highlighter doesn't darken where it
//!   overlaps itself); the pencil's grain and the calligraphy nib's flat edge are approximated.
//!
//! All pixels are RGBA8 with **premultiplied** alpha (what `hayro` produces).
//! [`TileCache`] bounds all of it by bytes.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::jobs::CancelToken;
use crate::lru::{LruCache, LruStats, Weighted};
use crate::model::{PenKind, Stroke};

/// Edge of a tile in pixels.
pub const TILE: u32 = 256;

/// What a tile is a picture of.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Layer {
    /// A PDF document (`doc` identifies the file: see [`doc_id`]).
    Pdf { doc: u64 },
    /// The pen strokes of a page; `rev` changes whenever the strokes do, so stale tiles are never
    /// shown (and [`TileCache::drop_ink_before`] sweeps them out).
    Ink { page: u64, rev: u64 },
}

/// One tile of one layer at one zoom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TileKey {
    pub layer: Layer,
    /// PDF page number (0-based); 0 for ink.
    pub page: u32,
    /// Zoom in thousandths (1000 = one pixel per page unit), so the key is hashable.
    pub zoom_milli: u32,
    pub tx: i32,
    pub ty: i32,
}

impl TileKey {
    pub fn zoom(&self) -> f32 {
        self.zoom_milli as f32 / 1000.0
    }
}

/// The zoom as a key component: thousandths, never 0.
pub fn zoom_milli(zoom: f32) -> u32 {
    ((zoom.max(0.001) * 1000.0).round() as u32).max(1)
}

/// A stable identity for a PDF's bytes (FNV-1a), so the same file hits the same tiles.
pub fn doc_id(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^ (bytes.len() as u64).rotate_left(32)
}

/// Rendered pixels of one tile.
#[derive(Clone, Debug)]
pub struct Tile {
    pub width: u16,
    pub height: u16,
    /// `width * height * 4` bytes, premultiplied RGBA.
    pub rgba: Arc<[u8]>,
}

impl Weighted for Tile {
    fn weight(&self) -> usize {
        self.rgba.len()
    }
}

/// Why a tile could not be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TileError {
    #[error("This PDF can't be read ({0}).")]
    Pdf(String),
    #[error("This PDF has no page {0}.")]
    NoSuchPage(usize),
    #[error("The PDF page crashed the renderer.")]
    Crashed,
    #[error("cancelled")]
    Cancelled,
}

/// The tile cache: a byte-capped LRU of [`Tile`]s, shared by the UI (which reads) and the
/// render jobs (which fill it).
pub type TileCache = LruCache<TileKey, Tile>;

/// A cache several threads can use. Poisoning is ignored: a tile is plain data.
#[derive(Clone)]
pub struct SharedTiles(Arc<Mutex<TileCache>>);

impl SharedTiles {
    pub fn new(capacity_bytes: usize) -> Self {
        Self(Arc::new(Mutex::new(LruCache::new(capacity_bytes))))
    }

    fn lock(&self) -> MutexGuard<'_, TileCache> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tile (cheap clone: the pixels are shared), now the most recently used.
    pub fn get(&self, k: &TileKey) -> Option<Tile> {
        self.lock().get(k).cloned()
    }

    pub fn contains(&self, k: &TileKey) -> bool {
        self.lock().contains(k)
    }

    /// Store a tile; `false` if it alone is bigger than the whole cache.
    pub fn insert(&self, k: TileKey, t: Tile) -> bool {
        self.lock().insert(k, t).is_ok()
    }

    /// The keys of `wanted` that are not cached yet, in the same order.
    pub fn missing(&self, wanted: &[TileKey]) -> Vec<TileKey> {
        let c = self.lock();
        wanted.iter().filter(|k| !c.contains(k)).copied().collect()
    }

    /// Forget every tile of an ink page that was drawn from older strokes than `rev`.
    pub fn drop_ink_before(&self, page: u64, rev: u64) -> usize {
        self.lock().retain(|k, _| match k.layer {
            Layer::Ink { page: p, rev: r } => !(p == page && r != rev),
            Layer::Pdf { .. } => true,
        })
    }

    /// Forget all tiles of a PDF.
    pub fn drop_pdf(&self, doc: u64) -> usize {
        self.lock().retain(|k, _| k.layer != Layer::Pdf { doc })
    }

    pub fn set_capacity(&self, bytes: usize) {
        self.lock().set_capacity(bytes);
    }

    pub fn bytes(&self) -> usize {
        self.lock().bytes()
    }

    pub fn capacity(&self) -> usize {
        self.lock().capacity()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    pub fn stats(&self) -> LruStats {
        self.lock().stats()
    }
}

/// A memory budget for tiles: a quarter of what a phone can spare for pictures, a quarter more on a desktop.
pub const fn default_budget_bytes() -> usize {
    if cfg!(target_os = "android") {
        32 * 1024 * 1024
    } else {
        96 * 1024 * 1024
    }
}

/// The tile coordinates (column, row) that cover the view rectangle `[x0, y0, x1, y1]` (pixels at
/// this zoom) of a layer whose size in pixels is `size` (`None`: unbounded, like ink), ordered
/// from the middle of the view outwards so the most visible tiles are rendered first.
pub fn tiles_in_view(view: [f32; 4], size: Option<[u32; 2]>) -> Vec<(i32, i32)> {
    let t = TILE as f32;
    let (mut c0, mut r0) = ((view[0] / t).floor() as i32, (view[1] / t).floor() as i32);
    let (mut c1, mut r1) = (
        ((view[2] / t).ceil() as i32) - 1,
        ((view[3] / t).ceil() as i32) - 1,
    );
    if let Some([w, h]) = size {
        let (cols, rows) = (w.div_ceil(TILE) as i32, h.div_ceil(TILE) as i32);
        c0 = c0.max(0);
        r0 = r0.max(0);
        c1 = c1.min(cols - 1);
        r1 = r1.min(rows - 1);
    }
    let mut out = vec![];
    for r in r0..=r1 {
        for c in c0..=c1 {
            out.push((c, r));
        }
    }
    let (cx, cy) = (
        (view[0] + view[2]) / 2.0 / t - 0.5,
        (view[1] + view[3]) / 2.0 / t - 0.5,
    );
    out.sort_by(|a, b| {
        let d = |p: &(i32, i32)| (p.0 as f32 - cx).powi(2) + (p.1 as f32 - cy).powi(2);
        d(a).total_cmp(&d(b))
    });
    out
}

/// Size in pixels of a PDF page at `zoom`.
pub fn pdf_page_pixels(
    bytes: &Arc<Vec<u8>>,
    page: usize,
    zoom: f32,
) -> Result<[u32; 2], TileError> {
    use hayro::hayro_syntax::Pdf;
    let data = bytes.clone();
    let doc = Pdf::new(data).map_err(|e| TileError::Pdf(format!("{e:?}")))?;
    let pages = doc.pages();
    let p = pages.get(page).ok_or(TileError::NoSuchPage(page))?;
    let (w, h) = p.render_dimensions();
    Ok([
        (w * zoom).ceil().max(1.0) as u32,
        (h * zoom).ceil().max(1.0) as u32,
    ])
}

/// Render the given tiles of one PDF page. The document is parsed once for the whole batch, and
/// `cancel` is checked before each tile (a cancelled batch stops with what it has already handed
/// to `on_tile`). Returns how many tiles were rendered.
///
/// `hayro` panics on some malformed files: that is caught and reported as [`TileError::Crashed`].
pub fn render_pdf_tiles(
    bytes: &Arc<Vec<u8>>,
    page: usize,
    zoom: f32,
    coords: &[(i32, i32)],
    cancel: &CancelToken,
    mut on_tile: impl FnMut((i32, i32), Tile),
) -> Result<usize, TileError> {
    use hayro::hayro_interpret::{InterpreterSettings, TransformExt};
    use hayro::hayro_syntax::Pdf;
    use hayro::kurbo::Affine;
    use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
    use hayro::{render_into, RenderCache, RenderSettings};

    let zoom = zoom_milli(zoom) as f32 / 1000.0;
    let data = bytes.clone();
    let work = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let doc = Pdf::new(data).map_err(|e| TileError::Pdf(format!("{e:?}")))?;
        let pages = doc.pages();
        let p = pages.get(page).ok_or(TileError::NoSuchPage(page))?;
        let (pw, ph) = p.render_dimensions();
        let (full_w, full_h) = (
            (pw * zoom).ceil().max(1.0) as u32,
            (ph * zoom).ceil().max(1.0) as u32,
        );
        let (cache, settings) = (RenderCache::new(), InterpreterSettings::default());
        let mut n = 0;
        for &(tx, ty) in coords {
            if cancel.is_cancelled() {
                return Err(TileError::Cancelled);
            }
            let (x0, y0) = (tx.max(0) as u32 * TILE, ty.max(0) as u32 * TILE);
            if tx < 0 || ty < 0 || x0 >= full_w || y0 >= full_h {
                continue; // outside the page: nothing to draw
            }
            let (w, h) = (
                (full_w - x0).min(TILE) as u16,
                (full_h - y0).min(TILE) as u16,
            );
            let mut ctx = RenderContext::new(w, h);
            let shift = Affine::translate((-(x0 as f64), -(y0 as f64)));
            let transform =
                shift * Affine::scale(zoom as f64) * p.initial_transform(true).to_kurbo();
            render_into(
                p,
                &cache,
                &settings,
                &RenderSettings::default(),
                &mut ctx,
                transform,
            );
            ctx.flush();
            let mut pix = Pixmap::new(w, h);
            ctx.render_with(
                &mut pix,
                &mut Resources::default(),
                RasterizerSettings {
                    target_init: TargetInit::Clear(hayro::vello_cpu::color::palette::css::WHITE),
                    ..Default::default()
                },
            );
            on_tile(
                (tx, ty),
                Tile {
                    width: w,
                    height: h,
                    rgba: Arc::from(pix.data_as_u8_slice()),
                },
            );
            n += 1;
        }
        Ok(n)
    }));
    work.unwrap_or(Err(TileError::Crashed))
}

/// Rasterise the strokes that touch one ink tile (`TILE` × `TILE` pixels at `zoom`; the tile at
/// column `tx`, row `ty` covers page units `tx*TILE/zoom ..`). `strokes` can be every stroke of
/// the page: those that miss the tile cost one bounding-box test. `None` if `cancel` turned.
pub fn render_ink_tile(
    strokes: &[Stroke],
    zoom: f32,
    tx: i32,
    ty: i32,
    cancel: &CancelToken,
) -> Option<Tile> {
    let zoom = zoom_milli(zoom) as f32 / 1000.0;
    let side = TILE as usize;
    let (ox, oy) = (
        (tx as i64 * TILE as i64) as f32,
        (ty as i64 * TILE as i64) as f32,
    );
    let mut px = vec![0u8; side * side * 4];
    let mut mask: Vec<u8> = vec![];
    for s in strokes {
        if cancel.is_cancelled() {
            return None;
        }
        if s.points.is_empty() {
            continue;
        }
        let pts: Vec<[f32; 2]> = s
            .points
            .iter()
            .map(|p| [p[0] * zoom - ox, p[1] * zoom - oy])
            .collect();
        let widest = s
            .points
            .windows(2)
            .map(|w| s.width_at(w[0][2].max(w[1][2]), w[1][0] - w[0][0], w[1][1] - w[0][1]))
            .fold(s.width_at(s.points[0][2], 1.0, 0.0), f32::max);
        let reach = widest * zoom * 0.5 + 1.5;
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &pts {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let (bx0, by0) = (
            (lo[0] - reach).floor().max(0.0) as usize,
            (lo[1] - reach).floor().max(0.0) as usize,
        );
        let (bx1, by1) = (
            ((hi[0] + reach).ceil().min(side as f32)) as usize,
            ((hi[1] + reach).ceil().min(side as f32)) as usize,
        );
        if hi[0] + reach < 0.0
            || hi[1] + reach < 0.0
            || lo[0] - reach > side as f32
            || lo[1] - reach > side as f32
            || bx0 >= bx1
            || by0 >= by1
        {
            continue;
        }
        let (bw, bh) = (bx1 - bx0, by1 - by0);
        mask.clear();
        mask.resize(bw * bh, 0);
        let mut cover = |ax: f32, ay: f32, bxp: f32, byp: f32, radius: f32| {
            let (sx0, sx1) = (
                ((ax.min(bxp) - radius - 1.0).floor().max(bx0 as f32)) as usize,
                ((ax.max(bxp) + radius + 1.0).ceil().min(bx1 as f32)) as usize,
            );
            let (sy0, sy1) = (
                ((ay.min(byp) - radius - 1.0).floor().max(by0 as f32)) as usize,
                ((ay.max(byp) + radius + 1.0).ceil().min(by1 as f32)) as usize,
            );
            let (dx, dy) = (bxp - ax, byp - ay);
            let len2 = dx * dx + dy * dy;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let t = if len2 > 0.0 {
                        (((cx - ax) * dx + (cy - ay) * dy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let d = ((cx - (ax + t * dx)).powi(2) + (cy - (ay + t * dy)).powi(2)).sqrt();
                    let c = ((radius + 0.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
                    let m = &mut mask[(y - by0) * bw + (x - bx0)];
                    *m = (*m).max(c);
                }
            }
        };
        if pts.len() == 1 {
            let r = s.width_at(s.points[0][2], 1.0, 0.0) * zoom * 0.5;
            cover(pts[0][0], pts[0][1], pts[0][0], pts[0][1], r);
        } else {
            let even = s.highlighter || s.pen == PenKind::Marker;
            for (i, w) in pts.windows(2).enumerate() {
                let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
                let pr = (s.points[i][2] + s.points[i + 1][2]) * 0.5;
                let wid = if even {
                    s.width_at(0.5, 1.0, 0.0)
                } else {
                    s.width_at(pr, dx, dy)
                };
                cover(w[0][0], w[0][1], w[1][0], w[1][1], wid * zoom * 0.5);
            }
        }
        // one composite per stroke: overlaps inside a stroke never stack the colour
        let alpha = s.color[3] as f32 / 255.0
            * if s.pen == PenKind::Pencil && !s.highlighter {
                0.8
            } else {
                1.0
            };
        let col = [s.color[0] as f32, s.color[1] as f32, s.color[2] as f32];
        for y in by0..by1 {
            for x in bx0..bx1 {
                let cov = mask[(y - by0) * bw + (x - bx0)] as f32 / 255.0;
                if cov <= 0.0 {
                    continue;
                }
                let a = cov * alpha;
                let o = (y * side + x) * 4;
                let keep = 1.0 - a;
                for k in 0..3 {
                    px[o + k] = (col[k] * a + px[o + k] as f32 * keep).round().min(255.0) as u8;
                }
                px[o + 3] = (a * 255.0 + px[o + 3] as f32 * keep).round().min(255.0) as u8;
            }
        }
    }
    Some(Tile {
        width: TILE as u16,
        height: TILE as u16,
        rgba: Arc::from(px),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{JobRunner, Priority};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A one-page PDF, 400 × 400 units, with a blue square at 100..300.
    fn square_pdf() -> Arc<Vec<u8>> {
        let content = "0 0 1 rg 100 100 200 200 re f";
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Contents 4 0 R >>".to_string(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offs = vec![];
        for (i, o) in objs.iter().enumerate() {
            offs.push(pdf.len());
            pdf += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let xref = pdf.len();
        pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
        for o in offs {
            pdf += &format!("{o:010} 00000 n \n");
        }
        pdf += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        );
        Arc::new(pdf.into_bytes())
    }

    fn px(t: &Tile, x: usize, y: usize) -> [u8; 4] {
        let o = (y * t.width as usize + x) * 4;
        [t.rgba[o], t.rgba[o + 1], t.rgba[o + 2], t.rgba[o + 3]]
    }

    fn stroke(points: Vec<[f32; 3]>, color: [u8; 4], width: f32, highlighter: bool) -> Stroke {
        Stroke {
            id: 1,
            points,
            color,
            width,
            highlighter,
            pen: PenKind::Marker,
            t: 0.0,
        }
    }

    #[test]
    fn a_pdf_tile_shows_the_part_of_the_page_it_covers() {
        let pdf = square_pdf();
        // zoom 1: the page is 400 px, so tiles (0,0) (1,0) (0,1) (1,1); the square is 100..300
        assert_eq!(pdf_page_pixels(&pdf, 0, 1.0), Ok([400, 400]));
        let mut got = vec![];
        let n = render_pdf_tiles(
            &pdf,
            0,
            1.0,
            &[(0, 0), (1, 1)],
            &CancelToken::new(),
            |c, t| got.push((c, t)),
        )
        .expect("renders");
        assert_eq!((n, got.len()), (2, 2));
        let (_, t00) = &got[0];
        assert_eq!((t00.width, t00.height), (256, 256));
        assert_eq!(
            px(t00, 10, 10),
            [255, 255, 255, 255],
            "paper corner is white"
        );
        assert_eq!(
            px(t00, 200, 200),
            [0, 0, 255, 255],
            "inside the square is blue"
        );
        let (_, t11) = &got[1];
        // the last tile is only the 144 px that are left of the page
        assert_eq!((t11.width, t11.height), (144, 144));
        // page x 256..300 is still the square (tile x < 44), beyond 300 is paper again
        assert_eq!(px(t11, 10, 10), [0, 0, 255, 255]);
        assert_eq!(px(t11, 100, 100), [255, 255, 255, 255]);
    }

    #[test]
    fn zoomed_pdf_tiles_put_together_are_the_whole_page_render() {
        use hayro::hayro_interpret::InterpreterSettings;
        use hayro::hayro_syntax::Pdf;
        use hayro::{PixmapSettings, RenderCache, RenderSettings};
        let pdf = square_pdf();
        let [fw, fh] = pdf_page_pixels(&pdf, 0, 2.0).expect("size");
        assert_eq!((fw, fh), (800, 800));
        // the whole page in one go, the way `print_pdf` renders it
        let doc = Pdf::new(pdf.clone()).expect("pdf");
        let whole = hayro::render(
            &doc.pages()[0],
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: 2.0,
                y_scale: 2.0,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let whole = whole.data_as_u8_slice();
        // the same page as 4 × 4 tiles
        let coords: Vec<(i32, i32)> = (0..4).flat_map(|r| (0..4).map(move |c| (c, r))).collect();
        let mut tiles = vec![];
        render_pdf_tiles(&pdf, 0, 2.0, &coords, &CancelToken::new(), |c, t| {
            tiles.push((c, t))
        })
        .expect("renders");
        assert_eq!(tiles.len(), 16);
        let mut worst = 0u8;
        for ((c, r), t) in &tiles {
            for y in 0..t.height as usize {
                for x in 0..t.width as usize {
                    let (gx, gy) = (*c as usize * 256 + x, *r as usize * 256 + y);
                    let o = (gy * fw as usize + gx) * 4;
                    for k in 0..4 {
                        worst = worst
                            .max(t.rgba[(y * t.width as usize + x) * 4 + k].abs_diff(whole[o + k]));
                    }
                }
            }
        }
        assert!(
            worst <= 1,
            "tiles differ from the whole render by up to {worst}"
        );
    }

    #[test]
    fn tiles_outside_the_page_are_skipped_and_a_bad_page_is_an_error() {
        let pdf = square_pdf();
        let n = render_pdf_tiles(
            &pdf,
            0,
            1.0,
            &[(5, 5), (-1, 0)],
            &CancelToken::new(),
            |_, _| {},
        )
        .expect("renders");
        assert_eq!(n, 0);
        assert_eq!(
            render_pdf_tiles(&pdf, 3, 1.0, &[(0, 0)], &CancelToken::new(), |_, _| {}),
            Err(TileError::NoSuchPage(3))
        );
        let junk = Arc::new(b"not a pdf".to_vec());
        assert!(matches!(
            render_pdf_tiles(&junk, 0, 1.0, &[(0, 0)], &CancelToken::new(), |_, _| {}),
            Err(TileError::Pdf(_))
        ));
    }

    #[test]
    fn a_cancelled_batch_stops_before_rendering_more() {
        let pdf = square_pdf();
        let cancel = CancelToken::new();
        let mut seen = 0;
        let r = render_pdf_tiles(
            &pdf,
            0,
            1.0,
            &[(0, 0), (1, 0), (0, 1), (1, 1)],
            &cancel,
            |_, _| {
                seen += 1;
                cancel.cancel(); // the person scrolled away after the first tile
            },
        );
        assert_eq!(r, Err(TileError::Cancelled));
        assert_eq!(seen, 1, "no tile is rendered after the cancel");
    }

    #[test]
    fn panning_renders_only_the_tiles_that_are_missing() {
        // the cache is shared with a render job on the runner, like the app uses it
        let pdf = square_pdf();
        let cache = SharedTiles::new(default_budget_bytes());
        let doc = doc_id(&pdf);
        let key = move |c: i32, r: i32| TileKey {
            layer: Layer::Pdf { doc },
            page: 0,
            zoom_milli: zoom_milli(2.0),
            tx: c,
            ty: r,
        };
        let rendered = Arc::new(AtomicUsize::new(0));
        let runner = JobRunner::new("t", 2, 8);
        let show = |view: [f32; 4]| {
            let size = pdf_page_pixels(&pdf, 0, 2.0).expect("size");
            let wanted: Vec<TileKey> = tiles_in_view(view, Some(size))
                .into_iter()
                .map(|(c, r)| key(c, r))
                .collect();
            let todo = cache.missing(&wanted);
            if !todo.is_empty() {
                let (pdf, cache, rendered) = (pdf.clone(), cache.clone(), rendered.clone());
                let coords: Vec<(i32, i32)> = todo.iter().map(|k| (k.tx, k.ty)).collect();
                runner
                    .submit(Priority::High, move |cancel| {
                        let _ = render_pdf_tiles(&pdf, 0, 2.0, &coords, cancel, |(c, r), t| {
                            rendered.fetch_add(1, Ordering::SeqCst);
                            cache.insert(key(c, r), t);
                        });
                    })
                    .expect("submit")
                    .join()
                    .expect("job ran");
            }
            wanted.len()
        };
        // first view: 2 × 2 tiles at the top-left
        assert_eq!(show([0.0, 0.0, 512.0, 512.0]), 4);
        assert_eq!(rendered.load(Ordering::SeqCst), 4);
        // pan right by one tile column: 2 of the 4 are already cached, 2 are new
        assert_eq!(show([256.0, 0.0, 768.0, 512.0]), 4);
        assert_eq!(rendered.load(Ordering::SeqCst), 6);
        // pan back: everything is cached, nothing is rendered
        assert_eq!(show([0.0, 0.0, 512.0, 512.0]), 4);
        assert_eq!(rendered.load(Ordering::SeqCst), 6);
        assert_eq!(cache.len(), 6);
    }

    #[test]
    fn the_tile_cache_stays_under_its_memory_cap() {
        let tile_bytes = (TILE * TILE * 4) as usize;
        let cache = SharedTiles::new(tile_bytes * 3 + 100);
        let tile = || Tile {
            width: TILE as u16,
            height: TILE as u16,
            rgba: Arc::from(vec![0u8; tile_bytes]),
        };
        let key = |i: i32| TileKey {
            layer: Layer::Pdf { doc: 1 },
            page: 0,
            zoom_milli: 1000,
            tx: i,
            ty: 0,
        };
        for i in 0..10 {
            assert!(cache.insert(key(i), tile()));
            assert!(cache.bytes() <= cache.capacity());
        }
        assert_eq!(cache.len(), 3, "only three tiles fit");
        assert!(cache.contains(&key(9)) && !cache.contains(&key(0)));
        assert_eq!(cache.stats().evictions, 7);
        // a tile bigger than the whole cache is refused instead of blowing the cap
        let huge = Tile {
            width: 1024,
            height: 1024,
            rgba: Arc::from(vec![0u8; 1024 * 1024 * 4]),
        };
        assert!(!cache.insert(key(99), huge));
        assert!(cache.bytes() <= cache.capacity());
    }

    #[test]
    fn view_tiles_are_clamped_to_the_page_and_ordered_from_the_middle() {
        let t = tiles_in_view([0.0, 0.0, 1000.0, 600.0], Some([400, 300]));
        assert_eq!(t.len(), 4, "a 400 × 300 page is 2 × 2 tiles");
        let t = tiles_in_view([-300.0, -300.0, 100.0, 100.0], Some([2000, 2000]));
        assert_eq!(t, vec![(0, 0)], "nothing left of or above the page");
        // unbounded (ink): negative tiles exist; the centre one comes first
        let t = tiles_in_view([-300.0, 0.0, 256.0, 256.0], None);
        assert_eq!(t.len(), 3);
        assert!(t.contains(&(-2, 0)) && t.contains(&(-1, 0)) && t.contains(&(0, 0)));
    }

    #[test]
    fn an_ink_tile_holds_the_strokes_that_touch_it() {
        let s = stroke(
            vec![[20.0, 20.0, 1.0], [220.0, 20.0, 1.0]],
            [255, 0, 0, 255],
            8.0,
            false,
        );
        let far = stroke(
            vec![[900.0, 900.0, 1.0], [950.0, 900.0, 1.0]],
            [0, 255, 0, 255],
            8.0,
            false,
        );
        let t = render_ink_tile(&[s.clone(), far.clone()], 1.0, 0, 0, &CancelToken::new())
            .expect("tile");
        assert_eq!(px(&t, 120, 20), [255, 0, 0, 255], "on the line");
        assert_eq!(
            px(&t, 120, 60),
            [0, 0, 0, 0],
            "off the line stays transparent"
        );
        // the far stroke is on another tile and leaves this one alone
        let other = render_ink_tile(&[s, far], 1.0, 3, 3, &CancelToken::new()).expect("tile");
        assert_eq!(px(&other, (900 - 768) + 10, 900 - 768), [0, 255, 0, 255]);
        assert_eq!(px(&other, 5, 5), [0, 0, 0, 0]);
    }

    #[test]
    fn ink_tiles_follow_the_zoom_and_the_tile_offset() {
        // a vertical line at x = 150 units: at zoom 2 it is at pixel 300, i.e. tile 1, pixel 44
        let s = stroke(
            vec![[150.0, 0.0, 1.0], [150.0, 100.0, 1.0]],
            [0, 0, 0, 255],
            4.0,
            false,
        );
        let t = render_ink_tile(std::slice::from_ref(&s), 2.0, 1, 0, &CancelToken::new())
            .expect("tile");
        assert_eq!(px(&t, 44, 50)[3], 255);
        assert_eq!(px(&t, 60, 50)[3], 0);
        let none = render_ink_tile(&[s], 2.0, 0, 0, &CancelToken::new()).expect("tile");
        assert!(
            none.rgba.iter().all(|b| *b == 0),
            "tile 0 doesn't reach x = 300"
        );
    }

    #[test]
    fn a_translucent_stroke_does_not_darken_where_it_crosses_itself() {
        // a highlighter loop that lays down the same area twice
        let pts = vec![[20.0, 50.0, 1.0], [200.0, 50.0, 1.0], [20.0, 50.0, 1.0]];
        let s = stroke(pts, [255, 255, 0, 128], 20.0, true);
        let t = render_ink_tile(&[s], 1.0, 0, 0, &CancelToken::new()).expect("tile");
        let a = px(&t, 100, 50)[3];
        assert!((126..=130).contains(&a), "alpha stays about 128, got {a}");
    }

    #[test]
    fn a_cancelled_ink_tile_is_not_produced() {
        let c = CancelToken::new();
        c.cancel();
        let s = stroke(
            vec![[0.0, 0.0, 1.0], [10.0, 10.0, 1.0]],
            [0, 0, 0, 255],
            2.0,
            false,
        );
        assert!(render_ink_tile(&[s], 1.0, 0, 0, &c).is_none());
    }

    #[test]
    fn stale_ink_tiles_are_swept_when_the_strokes_change() {
        let cache = SharedTiles::new(default_budget_bytes());
        let t = || Tile {
            width: 1,
            height: 1,
            rgba: Arc::from(vec![0u8; 4]),
        };
        let key = |page, rev, tx| TileKey {
            layer: Layer::Ink { page, rev },
            page: 0,
            zoom_milli: 1000,
            tx,
            ty: 0,
        };
        for tx in 0..3 {
            cache.insert(key(7, 1, tx), t());
            cache.insert(key(8, 1, tx), t());
        }
        cache.insert(
            TileKey {
                layer: Layer::Pdf { doc: 5 },
                page: 0,
                zoom_milli: 1000,
                tx: 0,
                ty: 0,
            },
            t(),
        );
        assert_eq!(cache.drop_ink_before(7, 2), 3, "page 7's rev-1 tiles go");
        assert_eq!(cache.len(), 4, "page 8 and the PDF tile are untouched");
        assert_eq!(cache.drop_pdf(5), 1);
    }

    #[test]
    fn doc_ids_tell_files_apart() {
        assert_ne!(doc_id(b"a"), doc_id(b"b"));
        assert_eq!(doc_id(b"same"), doc_id(b"same"));
        assert_eq!(zoom_milli(1.5), 1500);
        assert_eq!(
            TileKey {
                layer: Layer::Pdf { doc: 1 },
                page: 0,
                zoom_milli: 1500,
                tx: 0,
                ty: 0
            }
            .zoom(),
            1.5
        );
    }
}
