//! A professor uploads a new version of the slides mid-semester: some slides are corrected, some
//! added, some removed, some moved. The notes you wrote on the old deck must land on the right
//! slides of the new one, and **no stroke may be lost**.
//!
//! # Fingerprints
//! Each page of a PDF gets a [`PageFingerprint`]: a **content hash** (the page's content stream, the
//! streams of the images and forms it uses, and its size, so two pages with the same hash draw the
//! same thing) and **text anchors** (hashes of every run of three consecutive words, so a page whose
//! title was fixed or one bullet reworded is still recognisably the same slide). [`fingerprint_pdf`]
//! reads them from the bytes of a PDF; [`PageFingerprint::from_text`] builds one from text that
//! was extracted some other way.
//!
//! # The diff
//! [`diff`] matches every page of the old deck to at most one page of the new one, in this order:
//! 1. **identical content**, aligned in reading order (a longest common subsequence, so the second
//!    of two identical blank slides stays the second one): [`MatchKind::Same`] when it is still
//!    the same page number, [`MatchKind::Moved`] when slides were added or removed before it;
//! 2. **identical content that was reordered**: [`MatchKind::Moved`];
//! 3. **similar text** (Jaccard similarity of the anchors at least [`SIMILAR`], best pairs first):
//!    [`MatchKind::Changed`], and for image-only slides with nothing to compare, the unmatched pair
//!    at the same position, also [`MatchKind::Changed`] with a score of 0;
//! 4. whatever is left in the old deck: [`MatchKind::Removed`].
//!
//! # The ink
//! [`remap_ink`] moves each old page's strokes to the matched page of the new deck (scaled if the
//! page size changed). Ink on a [`Removed`](MatchKind::Removed) page is not dropped: it comes back
//! as an [`Orphan`], told where in the new deck it used to sit, to be kept as a page of its own.
//! Every moved or changed page that carries ink is listed in [`Remapped::flags`] for the person to
//! look at. The counts always add up: strokes in = strokes on pages + strokes in orphans.
use crate::model::Stroke;

/// Two pages whose text anchors overlap by at least this share (Jaccard) are the same slide, edited.
pub const SIMILAR: f32 = 0.5;
/// The most pages a PDF may have to be fingerprinted (a damaged file can claim millions).
pub const MAX_PAGES: usize = 5000;
/// DP table cells above which the alignment falls back to matching in order, greedily.
const LCS_BUDGET: usize = 4_000_000;

/// What identifies one page of a deck.
#[derive(Clone, Debug, PartialEq)]
pub struct PageFingerprint {
    /// 0-based page number in its deck.
    pub index: usize,
    /// Size in PDF points; `[0, 0]` if unknown.
    pub size: [f32; 2],
    /// Hash of what the page draws (see the module docs).
    pub content_hash: u64,
    /// Sorted, deduplicated hashes of every three consecutive words (or of the words, on pages with fewer).
    pub anchors: Vec<u64>,
    /// How many words the page has.
    pub words: usize,
    /// The first line of the page's text, for telling the person which slide it is.
    pub title: String,
}

fn fnv(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
const FNV_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// Lower-cased alphanumeric words of a text (accents kept, punctuation and spacing dropped), so a
/// changed line break or a comma doesn't change a slide's anchors.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
}

impl PageFingerprint {
    /// A fingerprint from a page's text. `content_hash` is whatever the caller considers the page's
    /// identity; [`content_hash_of`] makes one from bytes.
    pub fn from_text(index: usize, text: &str, size: [f32; 2], content_hash: u64) -> Self {
        let w = words(text);
        let mut anchors: Vec<u64> = if w.len() >= 3 {
            w.windows(3).map(|t| t.iter().fold(FNV_BASIS, |h, s| fnv(&[0], fnv(s.as_bytes(), h)))).collect()
        } else {
            w.iter().map(|s| fnv(s.as_bytes(), FNV_BASIS)).collect()
        };
        anchors.sort_unstable();
        anchors.dedup();
        let title = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(80).collect();
        PageFingerprint { index, size, content_hash, anchors, words: w.len(), title }
    }

    /// How alike the text of two pages is, 0 (nothing in common) to 1 (the same words in the same
    /// runs). Pages with no text at all are alike in nothing: 0.
    pub fn similarity(&self, other: &PageFingerprint) -> f32 {
        if self.anchors.is_empty() || other.anchors.is_empty() {
            return 0.0;
        }
        let (mut i, mut j, mut common) = (0, 0, 0usize);
        while i < self.anchors.len() && j < other.anchors.len() {
            match self.anchors[i].cmp(&other.anchors[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    common += 1;
                    i += 1;
                    j += 1;
                }
            }
        }
        common as f32 / (self.anchors.len() + other.anchors.len() - common) as f32
    }

    fn same_size(&self, other: &PageFingerprint) -> bool {
        (0..2).all(|k| (self.size[k] - other.size[k]).abs() <= 0.5)
    }
}

/// A content hash from the bytes a page draws and its size.
pub fn content_hash_of(parts: &[&[u8]], size: [f32; 2]) -> u64 {
    let mut h = FNV_BASIS;
    for p in parts {
        h = fnv(&(p.len() as u64).to_le_bytes(), h);
        h = fnv(p, h);
    }
    // sizes within a hair of each other hash alike
    for v in size {
        h = fnv(&(v.round() as i64).to_le_bytes(), h);
    }
    h
}

/// Why a PDF could not be fingerprinted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReimportError {
    #[error("This PDF can't be read ({0}).")]
    Unreadable(String),
    #[error("This PDF has {0} pages, more than can be compared.")]
    TooManyPages(usize),
    #[error("The PDF crashed the reader.")]
    Crashed,
}

/// The fingerprint of every page of a PDF, in page order. A page whose text can't be read still
/// gets its content hash (and no anchors).
pub fn fingerprint_pdf(bytes: &[u8]) -> Result<Vec<PageFingerprint>, ReimportError> {
    // lopdf has panicked on hostile files before: that is an error, not an abort
    std::panic::catch_unwind(|| fingerprint_pdf_inner(bytes)).unwrap_or(Err(ReimportError::Crashed))
}

fn fingerprint_pdf_inner(bytes: &[u8]) -> Result<Vec<PageFingerprint>, ReimportError> {
    use lopdf::{Document, Object};
    let doc = Document::load_mem(bytes).map_err(|e| ReimportError::Unreadable(e.to_string()))?;
    let pages = doc.get_pages();
    if pages.is_empty() {
        return Err(ReimportError::Unreadable("no pages".into()));
    }
    if pages.len() > MAX_PAGES {
        return Err(ReimportError::TooManyPages(pages.len()));
    }
    let mut out = Vec::with_capacity(pages.len());
    for (index, (&number, &id)) in pages.iter().enumerate() {
        let size = media_box(&doc, id).unwrap_or([0.0, 0.0]);
        let content = doc.get_page_content(id);
        // the images and forms the page draws: their bytes are part of what it looks like
        let mut parts: Vec<Vec<u8>> = vec![content];
        if let Ok((res, inherited)) = doc.get_page_resources(id) {
            for r in res.into_iter().chain(inherited.iter().filter_map(|i| doc.get_dictionary(*i).ok())) {
                let xo = r.get(b"XObject").ok().and_then(|o| match o {
                    Object::Reference(i) => doc.get_dictionary(*i).ok(),
                    Object::Dictionary(d) => Some(d),
                    _ => None,
                });
                for (_, v) in xo.into_iter().flat_map(|d| d.iter()) {
                    if let Object::Reference(i) = v {
                        if let Ok(Object::Stream(s)) = doc.get_object(*i) {
                            parts.push(s.content.clone());
                        }
                    }
                }
            }
        }
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let text = doc.extract_text(&[number]).unwrap_or_default();
        out.push(PageFingerprint::from_text(index, &text, size, content_hash_of(&refs, size)));
    }
    Ok(out)
}

fn media_box(doc: &lopdf::Document, page: lopdf::ObjectId) -> Option<[f32; 2]> {
    use lopdf::Object;
    let mut id = page;
    for _ in 0..32 {
        let d = doc.get_dictionary(id).ok()?;
        if let Ok(Object::Array(a)) = d.get(b"MediaBox") {
            let n: Vec<f32> = a.iter().filter_map(|o| o.as_float().ok().or_else(|| o.as_i64().ok().map(|i| i as f32))).collect();
            if let [x0, y0, x1, y1] = n[..] {
                return Some([(x1 - x0).abs(), (y1 - y0).abs()]);
            }
            return None;
        }
        id = d.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// The text of every page of a PDF, in page order (at most [`MAX_PAGES`] pages, 100 000 characters
/// each), for the search index. A page whose text can't be read is an empty string.
pub fn pdf_page_texts(bytes: &[u8]) -> Result<Vec<String>, ReimportError> {
    std::panic::catch_unwind(|| {
        let doc = lopdf::Document::load_mem(bytes).map_err(|e| ReimportError::Unreadable(e.to_string()))?;
        let pages = doc.get_pages();
        if pages.len() > MAX_PAGES {
            return Err(ReimportError::TooManyPages(pages.len()));
        }
        Ok(pages.keys().map(|n| doc.extract_text(&[*n]).unwrap_or_default().chars().take(100_000).collect()).collect())
    })
    .unwrap_or(Err(ReimportError::Crashed))
}

/// How an old page was found in the new deck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    /// The same page, at the same page number.
    Same,
    /// The same page at another page number.
    Moved,
    /// A page that looks like the old one but isn't identical: the slide was edited.
    Changed,
    /// Nothing in the new deck corresponds to it.
    Removed,
}

/// What became of one page of the old deck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageMatch {
    pub old: usize,
    /// Its page in the new deck, unless it was [`MatchKind::Removed`].
    pub new: Option<usize>,
    pub kind: MatchKind,
    /// 1 for identical content, the text similarity for a changed page, 0 for no match.
    pub score: f32,
}

/// The comparison of two decks.
#[derive(Clone, Debug, PartialEq)]
pub struct Diff {
    /// One entry per page of the old deck, in order.
    pub matches: Vec<PageMatch>,
    /// Pages of the new deck that no old page maps to, in order.
    pub added: Vec<usize>,
}

impl Diff {
    pub fn of_old(&self, old: usize) -> Option<&PageMatch> {
        self.matches.get(old)
    }

    /// Whether the decks are the same, page for page.
    pub fn unchanged(&self) -> bool {
        self.added.is_empty() && self.matches.iter().all(|m| m.kind == MatchKind::Same)
    }
}

/// Longest common subsequence of the content hashes: pairs `(old, new)` in increasing order.
fn align_identical(old: &[PageFingerprint], new: &[PageFingerprint]) -> Vec<(usize, usize)> {
    // trim what both decks share at the start and the end (the common case: one slide changed)
    let mut head = 0;
    while head < old.len() && head < new.len() && old[head].content_hash == new[head].content_hash {
        head += 1;
    }
    let mut tail = 0;
    while tail < old.len() - head && tail < new.len() - head && old[old.len() - 1 - tail].content_hash == new[new.len() - 1 - tail].content_hash {
        tail += 1;
    }
    let mut pairs: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
    let (o, n) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    if !o.is_empty() && !n.is_empty() {
        if o.len().saturating_mul(n.len()) <= LCS_BUDGET {
            let w = n.len() + 1;
            let mut t = vec![0u32; (o.len() + 1) * w];
            for i in (0..o.len()).rev() {
                for j in (0..n.len()).rev() {
                    t[i * w + j] = if o[i].content_hash == n[j].content_hash { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
                }
            }
            let (mut i, mut j) = (0, 0);
            while i < o.len() && j < n.len() {
                if o[i].content_hash == n[j].content_hash {
                    pairs.push((head + i, head + j));
                    i += 1;
                    j += 1;
                } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        } else {
            // too big for the table: take the next equal page, in order
            let mut j = 0;
            for (i, p) in o.iter().enumerate() {
                if let Some(k) = n[j..].iter().position(|q| q.content_hash == p.content_hash) {
                    pairs.push((head + i, head + j + k));
                    j += k + 1;
                }
            }
        }
    }
    pairs.extend((0..tail).map(|k| (old.len() - tail + k, new.len() - tail + k)));
    pairs
}

/// Match the pages of the old deck to those of the new one.
pub fn diff(old: &[PageFingerprint], new: &[PageFingerprint]) -> Diff {
    let mut to_new: Vec<Option<(usize, MatchKind, f32)>> = vec![None; old.len()];
    let mut taken = vec![false; new.len()];
    let kind_of = |o: usize, n: usize| if o == n { MatchKind::Same } else { MatchKind::Moved };

    // 1. identical content in reading order
    for (o, n) in align_identical(old, new) {
        to_new[o] = Some((n, kind_of(o, n), 1.0));
        taken[n] = true;
    }
    // 2. identical content that was reordered: the nearest page number first
    let mut by_hash: std::collections::HashMap<u64, Vec<usize>> = std::collections::HashMap::new();
    for (j, p) in new.iter().enumerate().filter(|(j, _)| !taken[*j]) {
        by_hash.entry(p.content_hash).or_default().push(j);
    }
    for i in 0..old.len() {
        if to_new[i].is_some() {
            continue;
        }
        if let Some(c) = by_hash.get_mut(&old[i].content_hash) {
            if let Some(k) = (0..c.len()).min_by_key(|&k| c[k].abs_diff(i)) {
                let j = c.remove(k);
                to_new[i] = Some((j, kind_of(i, j), 1.0));
                taken[j] = true;
            }
        }
    }
    // 3. similar text: the best pairs first, the nearer page number on a tie
    let mut pairs: Vec<(f32, usize, usize, usize)> = vec![];
    for (i, p) in old.iter().enumerate().filter(|(i, _)| to_new[*i].is_none()) {
        for (j, q) in new.iter().enumerate().filter(|(j, _)| !taken[*j]) {
            let s = p.similarity(q);
            if s >= SIMILAR {
                pairs.push((s, i.abs_diff(j), i, j));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    for (s, _, i, j) in pairs {
        if to_new[i].is_none() && !taken[j] {
            to_new[i] = Some((j, MatchKind::Changed, s));
            taken[j] = true;
        }
    }
    // pages with no text to compare (scanned or image-only slides): the unmatched pair at the same
    // place, if it is the same size and neither says anything
    for (i, p) in old.iter().enumerate() {
        if to_new[i].is_none() && p.anchors.is_empty() && new.get(i).is_some_and(|q| !taken[i] && q.anchors.is_empty() && p.same_size(q)) {
            to_new[i] = Some((i, MatchKind::Changed, 0.0));
            taken[i] = true;
        }
    }
    let matches = to_new
        .into_iter()
        .enumerate()
        .map(|(old, m)| match m {
            Some((n, kind, score)) => PageMatch { old, new: Some(n), kind, score },
            None => PageMatch { old, new: None, kind: MatchKind::Removed, score: 0.0 },
        })
        .collect();
    Diff { matches, added: (0..new.len()).filter(|j| !taken[*j]).collect() }
}

/// The ink on one page of a deck.
#[derive(Clone, Debug)]
pub struct InkPage {
    /// The page's number in its deck (0-based): the old deck going in, the new one coming out.
    pub pdf_page: usize,
    /// In the page's own coordinates (PDF points from the top left, like the page's size).
    pub strokes: Vec<Stroke>,
}

/// Ink from a page the new deck no longer has.
#[derive(Clone, Debug)]
pub struct Orphan {
    pub old_page: usize,
    /// The page of the new deck it used to sit after (the nearest earlier old page that survived),
    /// `None` if it was before every surviving page.
    pub after_new: Option<usize>,
    pub title: String,
    pub strokes: Vec<Stroke>,
}

/// A page the person should look at.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewFlag {
    pub old_page: usize,
    pub new_page: Option<usize>,
    pub kind: MatchKind,
    /// How many strokes are on it.
    pub strokes: usize,
    /// The slide's first line of text, to know which one it is.
    pub title: String,
}

/// The ink on the new deck.
#[derive(Clone, Debug, Default)]
pub struct Remapped {
    /// Ink per page of the new deck (only pages that have some), in page order.
    pub pages: Vec<InkPage>,
    /// Ink of removed pages, kept.
    pub orphans: Vec<Orphan>,
    /// Moved, changed and removed pages that carry ink.
    pub flags: Vec<ReviewFlag>,
}

impl Remapped {
    /// Every stroke, wherever it ended up (always as many as went in).
    pub fn stroke_count(&self) -> usize {
        self.pages.iter().map(|p| p.strokes.len()).sum::<usize>() + self.orphans.iter().map(|o| o.strokes.len()).sum::<usize>()
    }
}

fn scaled(strokes: Vec<Stroke>, from: [f32; 2], to: [f32; 2]) -> Vec<Stroke> {
    let ok = |v: f32| v.is_finite() && v > 0.0;
    if !(ok(from[0]) && ok(from[1]) && ok(to[0]) && ok(to[1])) || ((from[0] - to[0]).abs() <= 0.5 && (from[1] - to[1]).abs() <= 0.5) {
        return strokes;
    }
    let (sx, sy) = (to[0] / from[0], to[1] / from[1]);
    strokes.into_iter().map(|s| Stroke { points: s.points.iter().map(|p| [p[0] * sx, p[1] * sy, p[2]]).collect(), ..s }).collect()
}

/// Move the ink of the old deck (`ink`, with `pdf_page` = old page numbers) onto the new deck
/// following `d`, which was made by `diff(old, new)`. Ink on pages the diff doesn't know is kept as
/// an orphan, like ink on removed pages.
pub fn remap_ink(d: &Diff, old: &[PageFingerprint], new: &[PageFingerprint], ink: Vec<InkPage>) -> Remapped {
    let mut out = Remapped::default();
    let mut by_new: std::collections::BTreeMap<usize, Vec<Stroke>> = std::collections::BTreeMap::new();
    let mut order: Vec<InkPage> = ink.into_iter().filter(|p| !p.strokes.is_empty()).collect();
    order.sort_by_key(|p| p.pdf_page);
    for page in order {
        let title = old.get(page.pdf_page).map(|p| p.title.clone()).unwrap_or_default();
        let m = d.of_old(page.pdf_page).copied();
        match m {
            Some(PageMatch { new: Some(n), kind, .. }) if n < new.len() => {
                if kind != MatchKind::Same {
                    out.flags.push(ReviewFlag { old_page: page.pdf_page, new_page: Some(n), kind, strokes: page.strokes.len(), title });
                }
                let (from, to) = (old.get(page.pdf_page).map_or([0.0; 2], |p| p.size), new[n].size);
                by_new.entry(n).or_default().extend(scaled(page.strokes, from, to));
            }
            _ => {
                let after_new = (0..page.pdf_page.min(d.matches.len())).rev().find_map(|i| d.matches[i].new);
                out.flags.push(ReviewFlag {
                    old_page: page.pdf_page,
                    new_page: None,
                    kind: MatchKind::Removed,
                    strokes: page.strokes.len(),
                    title: title.clone(),
                });
                out.orphans.push(Orphan { old_page: page.pdf_page, after_new, title, strokes: page.strokes });
            }
        }
    }
    out.pages = by_new.into_iter().map(|(pdf_page, strokes)| InkPage { pdf_page, strokes }).collect();
    out
}

#[cfg(test)]
pub(crate) mod tests;
