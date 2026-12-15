//! One search over everything you wrote, heard or were given: typed notes, PDF text, recording
//! transcripts and (when the app supplies it) recognised handwriting. On this device only, built
//! as you go.
//!
//! # Incremental, from the journal
//! Every save already passes through the write-ahead journal as a transaction of whole files. The
//! index follows that stream ([`Indexer`], built on [`wal::stream`]): a `pages/<id>.json` that
//! was written is re-indexed (and only that page: its old entries are replaced), one that was
//! deleted is dropped. Nothing is rescanned. If the index falls too far behind the saves
//! ([`wal::Stream::lagged`]) it rebuilds from the files, and a new [`Indexer`] subscribes *before*
//! it reads them, so no save can slip between the two.
//!
//! Text that the journal doesn't carry is handed in: PDF text ([`SearchIndex::index_pdf`], asked for
//! through [`Update::pdfs_wanted`] when a page mentions a PDF the index hasn't read), transcripts
//! kept outside the page ([`SearchIndex::index_transcript`]) and handwriting
//! ([`SearchIndex::set_handwriting`]).
//!
//! # Hits that open the right place
//! A [`Hit`] says where the words are and a [`DeepLink`] is the address of that place: a page and
//! the block on it, the page of a PDF, or a moment in a recording. Notes written (or transcript
//! paragraphs placed) during a recording carry the recording's timestamp in [`Hit::audio`] too, so
//! a result can offer "play from here". A link has a text form (`leafnotes://page/…`) that
//! backlinks and shared notes can use.
//!
//! # Matching
//! Case, accents and punctuation don't matter (`Übung` finds `ubung`, `café` finds `cafe`); every
//! word of the query must be in the entry, and the last word may be unfinished (`convol`
//! finds `convolution`) so results appear as you type. Ranking is BM25 with titles counting double.
//!
//! Pages of locked sections are never indexed: their files hold only a placeholder, which is skipped.
use crate::model::{Kind, Page, PageKind};
use crate::wal::{self, Op};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What kind of text a hit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The title of a page.
    Title,
    /// A typed note, formula, checklist, table, code block, link or flashcard.
    Note,
    /// The text of a page of a PDF attached to a note.
    Pdf,
    /// A paragraph of a recording's transcript.
    Transcript,
    /// Handwriting, recognised offline.
    Handwriting,
}

/// The address of a place in the notes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    /// A page, and the block on it to scroll to.
    Page { page: u64, block: Option<u64> },
    /// A page of a PDF attached to a note page (`pdf_page` counts from 0, like tiles do).
    Pdf { page: u64, file: String, pdf_page: u32 },
    /// A moment of a recording on a note page.
    Audio { page: u64, recording: u64, ms: u32 },
}

const SCHEME: &str = "leafnotes://page/";

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn dec(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

impl DeepLink {
    pub fn page(&self) -> u64 {
        match self {
            DeepLink::Page { page, .. } | DeepLink::Pdf { page, .. } | DeepLink::Audio { page, .. } => *page,
        }
    }

    /// `leafnotes://page/<id>`, with `?block=<id>`, `?pdf=<file>&p=<n>` or `?rec=<id>&t=<ms>`.
    pub fn to_uri(&self) -> String {
        match self {
            DeepLink::Page { page, block: None } => format!("{SCHEME}{page}"),
            DeepLink::Page { page, block: Some(b) } => format!("{SCHEME}{page}?block={b}"),
            DeepLink::Pdf { page, file, pdf_page } => format!("{SCHEME}{page}?pdf={}&p={pdf_page}", enc(file)),
            DeepLink::Audio { page, recording, ms } => format!("{SCHEME}{page}?rec={recording}&t={ms}"),
        }
    }

    /// The link a [`to_uri`](Self::to_uri) made; `None` for anything else.
    pub fn parse(uri: &str) -> Option<DeepLink> {
        let rest = uri.strip_prefix(SCHEME)?;
        let (id, query) = rest.split_once('?').map_or((rest, ""), |(a, b)| (a, b));
        let page: u64 = id.parse().ok()?;
        let q: HashMap<&str, &str> = query.split('&').filter(|s| !s.is_empty()).map(|kv| kv.split_once('=').unwrap_or((kv, ""))).collect();
        let num = |k: &str| q.get(k).and_then(|v| v.parse::<u64>().ok());
        match (q.get("pdf"), q.get("rec"), q.get("block")) {
            (None, None, None) if q.is_empty() => Some(DeepLink::Page { page, block: None }),
            (None, None, Some(_)) if q.len() == 1 => Some(DeepLink::Page { page, block: Some(num("block")?) }),
            (Some(f), None, None) if q.len() == 2 => Some(DeepLink::Pdf { page, file: dec(f)?, pdf_page: u32::try_from(num("p")?).ok()? }),
            (None, Some(_), None) if q.len() == 2 => Some(DeepLink::Audio { page, recording: num("rec")?, ms: u32::try_from(num("t")?).ok()? }),
            _ => None,
        }
    }
}

/// One result.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: u64,
    pub page_title: String,
    pub source: Source,
    /// The block on the page it is in (typed notes).
    pub block: Option<u64>,
    /// The PDF file and its page (from 0), for PDF text.
    pub pdf: Option<(String, u32)>,
    /// The recording and the moment in it, if this was written or said during one.
    pub audio: Option<(u64, u32)>,
    /// The words around the match.
    pub snippet: String,
    pub score: f32,
}

impl Hit {
    /// Where opening this hit goes: the PDF page for PDF text, the moment for a transcript paragraph,
    /// the block on the page for everything else.
    pub fn deep_link(&self) -> DeepLink {
        match (self.source, &self.pdf, self.audio) {
            (Source::Pdf, Some((file, p)), _) => DeepLink::Pdf { page: self.page, file: file.clone(), pdf_page: *p },
            (Source::Transcript, _, Some((rec, ms))) => DeepLink::Audio { page: self.page, recording: rec, ms },
            _ => DeepLink::Page { page: self.page, block: self.block },
        }
    }
}

/// A PDF a page refers to that the index has no text of yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfRequest {
    pub page: u64,
    pub file: String,
}

/// What a batch of journal changes did to the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub pages_indexed: usize,
    pub pages_removed: usize,
    /// PDFs to read and hand to [`SearchIndex::index_pdf`].
    pub pdfs_wanted: Vec<PdfRequest>,
}

struct Doc {
    page: u64,
    source: Source,
    block: Option<u64>,
    pdf: Option<(String, u32)>,
    audio: Option<(u64, u32)>,
    text: String,
    len: u32,
    terms: Vec<String>,
}

#[derive(Default)]
struct PageDocs {
    title: String,
    /// Title, typed notes and cards: replaced whenever the page is saved.
    notes: Vec<u64>,
    /// PDF text per file.
    pdfs: HashMap<String, Vec<u64>>,
    transcripts: Vec<u64>,
    ink: Option<u64>,
}

/// The index. Plain data: wrap it in a lock to share it.
#[derive(Default)]
pub struct SearchIndex {
    docs: HashMap<u64, Doc>,
    /// term → entry → how often it occurs there. Ordered, so a prefix is a range.
    postings: BTreeMap<String, HashMap<u64, u32>>,
    pages: HashMap<u64, PageDocs>,
    next: u64,
    total_len: u64,
}

/// What the index holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexStats {
    pub pages: usize,
    pub entries: usize,
    pub terms: usize,
}

/// Fold a character to the plain letters a person would type for it.
fn fold(c: char, out: &mut String) {
    for l in c.to_lowercase() {
        match l {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => out.push('a'),
            'ç' | 'č' | 'ć' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ě' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' => out.push('i'),
            'ñ' | 'ń' | 'ň' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'š' | 'ś' => out.push('s'),
            'ž' | 'ź' | 'ż' => out.push('z'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            other => out.push(other),
        }
    }
}

/// The words of a text as `(start, end, folded)`, `start..end` being bytes of `text`.
fn tokens(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = vec![];
    let mut start: Option<usize> = None;
    let mut cur = String::new();
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
            fold(c, &mut cur);
        } else if let Some(s) = start.take() {
            out.push((s, i, std::mem::take(&mut cur)));
        }
    }
    if let Some(s) = start {
        out.push((s, text.len(), cur));
    }
    out
}

/// The searchable text of a block, and nothing for blocks that are not text.
fn block_text(k: &Kind) -> String {
    match k {
        Kind::Text { text, .. } => text.clone(),
        Kind::Math { src } => src.clone(),
        Kind::Checklist { items } => items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n"),
        Kind::Table { rows } => rows.iter().map(|r| r.join(" ")).collect::<Vec<_>>().join("\n"),
        Kind::Code { code, .. } => code.clone(),
        Kind::Link { url, title } => format!("{title} {url}"),
        Kind::File { name, .. } => name.clone(),
        Kind::Image { .. } => String::new(),
    }
}

/// Characters of text kept per entry (a PDF page can be enormous).
const MAX_TEXT: usize = 100_000;

impl SearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stats(&self) -> IndexStats {
        IndexStats { pages: self.pages.len(), entries: self.docs.len(), terms: self.postings.len() }
    }

    fn add(&mut self, page: u64, source: Source, block: Option<u64>, pdf: Option<(String, u32)>, audio: Option<(u64, u32)>, text: &str) -> Option<u64> {
        let text: String = text.chars().take(MAX_TEXT).collect();
        let toks = tokens(&text);
        if toks.is_empty() {
            return None;
        }
        self.next += 1;
        let id = self.next;
        let mut tf: HashMap<&str, u32> = HashMap::new();
        for (_, _, t) in &toks {
            *tf.entry(t.as_str()).or_insert(0) += 1;
        }
        for (t, n) in &tf {
            self.postings.entry((*t).to_string()).or_default().insert(id, *n);
        }
        let terms: Vec<String> = tf.keys().map(|t| (*t).to_string()).collect();
        self.total_len += toks.len() as u64;
        self.docs.insert(id, Doc { page, source, block, pdf, audio, len: toks.len() as u32, terms, text });
        Some(id)
    }

    fn drop_doc(&mut self, id: u64) {
        let Some(d) = self.docs.remove(&id) else { return };
        self.total_len = self.total_len.saturating_sub(d.len as u64);
        for t in &d.terms {
            if let Some(p) = self.postings.get_mut(t) {
                p.remove(&id);
                if p.is_empty() {
                    self.postings.remove(t);
                }
            }
        }
    }

    /// Forget everything about a page.
    pub fn remove_page(&mut self, page: u64) -> bool {
        let Some(p) = self.pages.remove(&page) else { return false };
        let all: Vec<u64> = p.notes.into_iter().chain(p.pdfs.into_values().flatten()).chain(p.transcripts).chain(p.ink).collect();
        for id in all {
            self.drop_doc(id);
        }
        true
    }

    /// Whether the text of this PDF (as attached to this page) is in the index.
    pub fn has_pdf(&self, page: u64, file: &str) -> bool {
        self.pages.get(&page).is_some_and(|p| p.pdfs.contains_key(file))
    }

    /// (Re)index a saved page: its typed text replaces what the index had of it. Returns the PDFs
    /// the page mentions whose text is not in the index yet. A locked page is forgotten, not indexed.
    pub fn index_page(&mut self, p: &Page) -> Vec<PdfRequest> {
        if p.kind == PageKind::Locked {
            self.remove_page(p.id);
            return vec![];
        }
        let mut entry = self.pages.remove(&p.id).unwrap_or_default();
        for id in std::mem::take(&mut entry.notes) {
            self.drop_doc(id);
        }
        entry.title = p.title.clone();
        let mut notes = vec![];
        notes.extend(self.add(p.id, Source::Title, None, None, None, &p.title));
        for b in &p.blocks {
            let audio = (b.t > 0.0).then(|| crate::audio_sync::seek_for_wallclock(p, b.t)).flatten().map(|t| (t.recording, (t.secs * 1000.0) as u32));
            notes.extend(self.add(p.id, Source::Note, Some(b.id), None, audio, &block_text(&b.kind)));
        }
        for c in &p.cards {
            notes.extend(self.add(p.id, Source::Note, None, None, None, &format!("{}\n{}", c.front, c.back)));
        }
        entry.notes = notes;
        // PDFs this page no longer has lose their text; the ones it has keep it
        let wanted: Vec<String> = p
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::File { file, name, .. } if file.to_lowercase().ends_with(".pdf") || name.to_lowercase().ends_with(".pdf") => Some(file.clone()),
                _ => None,
            })
            .collect();
        let gone: Vec<String> = entry.pdfs.keys().filter(|f| !wanted.contains(f)).cloned().collect();
        for f in gone {
            for id in entry.pdfs.remove(&f).unwrap_or_default() {
                self.drop_doc(id);
            }
        }
        let mut seen = HashSet::new();
        let missing =
            wanted.into_iter().filter(|f| !entry.pdfs.contains_key(f) && seen.insert(f.clone())).map(|file| PdfRequest { page: p.id, file }).collect();
        self.pages.insert(p.id, entry);
        missing
    }

    /// The text of a PDF attached to `page`: one string per PDF page, in order. Replaces any text
    /// of the same file.
    pub fn index_pdf(&mut self, page: u64, file: &str, page_texts: &[String]) {
        let mut entry = self.pages.remove(&page).unwrap_or_default();
        for id in entry.pdfs.remove(file).unwrap_or_default() {
            self.drop_doc(id);
        }
        let ids = page_texts.iter().enumerate().filter_map(|(i, t)| self.add(page, Source::Pdf, None, Some((file.to_string(), i as u32)), None, t)).collect();
        // an empty list is remembered too (a scanned PDF with no text must not be asked for again)
        entry.pdfs.insert(file.to_string(), ids);
        self.pages.insert(page, entry);
    }

    /// Paragraphs of a transcript of `recording`: `(seconds from the start, text)`. Replaces the
    /// transcript the index had of that recording.
    pub fn index_transcript(&mut self, page: u64, recording: u64, paragraphs: &[(f32, String)]) {
        let mut entry = self.pages.remove(&page).unwrap_or_default();
        let (old, keep): (Vec<u64>, Vec<u64>) =
            entry.transcripts.iter().copied().partition(|id| self.docs.get(id).is_some_and(|d| d.audio.is_some_and(|a| a.0 == recording)));
        for id in old {
            self.drop_doc(id);
        }
        entry.transcripts = keep;
        for (secs, text) in paragraphs {
            let ms = (secs.max(0.0) * 1000.0) as u32;
            entry.transcripts.extend(self.add(page, Source::Transcript, None, None, Some((recording, ms)), text));
        }
        self.pages.insert(page, entry);
    }

    /// The text recognised from a page's handwriting (empty: none).
    pub fn set_handwriting(&mut self, page: u64, text: &str) {
        let mut entry = self.pages.remove(&page).unwrap_or_default();
        if let Some(id) = entry.ink.take() {
            self.drop_doc(id);
        }
        entry.ink = self.add(page, Source::Handwriting, None, None, None, text);
        self.pages.insert(page, entry);
    }

    /// Apply the changes of one journal transaction: pages written are re-indexed, pages deleted dropped.
    pub fn apply_ops(&mut self, ops: &[Op]) -> Update {
        let mut u = Update::default();
        for op in ops {
            match op {
                Op::Put { path, data } => {
                    if page_id(path).is_some() {
                        if let Ok((page, _)) = crate::migrate::decode_page(data) {
                            u.pdfs_wanted.extend(self.index_page(&page));
                            u.pages_indexed += 1;
                        }
                    }
                }
                Op::Delete { path } => {
                    if let Some(id) = page_id(path) {
                        u.pages_removed += usize::from(self.remove_page(id));
                    }
                }
            }
        }
        u
    }

    /// Index a whole store (what [`Indexer::open`] does once, to start from).
    pub fn index_store(&mut self, store: &crate::model::Store) -> Update {
        let mut u = Update::default();
        for s in store.notebooks.iter().flat_map(|n| &n.sections) {
            for p in &s.pages {
                if s.lock.is_some() && p.kind != PageKind::Locked {
                    continue; // an opened locked section: never into the index
                }
                u.pdfs_wanted.extend(self.index_page(p));
                u.pages_indexed += 1;
            }
        }
        u
    }

    /// The best `limit` entries for `query`.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        let q = tokens(query);
        if q.is_empty() || limit == 0 || self.docs.is_empty() {
            return vec![];
        }
        // the last word may be unfinished, unless the query ends in a space or punctuation
        let open_end = query.chars().last().is_some_and(char::is_alphanumeric);
        let n = self.docs.len() as f64;
        let avg = (self.total_len as f64 / n).max(1.0);
        let mut scores: Option<HashMap<u64, f64>> = None;
        for (k, (_, _, term)) in q.iter().enumerate() {
            let prefix = open_end && k == q.len() - 1;
            let mut hit: HashMap<u64, f64> = HashMap::new();
            let lists: Vec<(&String, &HashMap<u64, u32>, f64)> = if prefix {
                self.postings
                    .range(term.clone()..)
                    .take_while(|(t, _)| t.starts_with(term.as_str()))
                    .take(64)
                    .map(|(t, p)| (t, p, if t == term { 1.0 } else { 0.7 }))
                    .collect()
            } else {
                self.postings.get_key_value(term).map(|(t, p)| (t, p, 1.0)).into_iter().collect()
            };
            for (_, post, weight) in lists {
                let idf = ((n - post.len() as f64 + 0.5) / (post.len() as f64 + 0.5) + 1.0).ln();
                for (id, tf) in post {
                    let Some(d) = self.docs.get(id) else { continue };
                    let tf = *tf as f64;
                    let s = idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * d.len as f64 / avg));
                    let boost = if d.source == Source::Title { 2.0 } else { 1.0 };
                    *hit.entry(*id).or_insert(0.0) += s * weight * boost;
                }
            }
            scores = Some(match scores {
                None => hit,
                Some(prev) => prev.into_iter().filter_map(|(id, s)| hit.get(&id).map(|h| (id, s + h))).collect(),
            });
            if scores.as_ref().is_some_and(HashMap::is_empty) {
                return vec![];
            }
        }
        let mut ranked: Vec<(u64, f64)> = scores.unwrap_or_default().into_iter().collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked.truncate(limit);
        ranked
            .into_iter()
            .filter_map(|(id, score)| {
                let d = self.docs.get(&id)?;
                let title = self.pages.get(&d.page).map(|p| p.title.clone()).unwrap_or_default();
                Some(Hit {
                    page: d.page,
                    page_title: title,
                    source: d.source,
                    block: d.block,
                    pdf: d.pdf.clone(),
                    audio: d.audio,
                    snippet: snippet(&d.text, &q, open_end),
                    score: score as f32,
                })
            })
            .collect()
    }
}

/// `pages/<id>.json` → its id.
fn page_id(path: &str) -> Option<u64> {
    path.strip_prefix("pages/")?.strip_suffix(".json")?.parse().ok()
}

/// About 120 characters around the first word that matches the query.
fn snippet(text: &str, q: &[(usize, usize, String)], open_end: bool) -> String {
    const SIDE: usize = 50;
    let toks = tokens(text);
    let at = toks
        .iter()
        .find(|(_, _, t)| q.iter().enumerate().any(|(k, (_, _, w))| if open_end && k == q.len() - 1 { t.starts_with(w.as_str()) } else { t == w }))
        .map_or(0, |(s, _, _)| *s);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let centre = chars.partition_point(|(i, _)| *i < at);
    let (from, to) = (centre.saturating_sub(SIDE), (centre + SIDE + 20).min(chars.len()));
    let body: String = chars[from..to].iter().map(|(_, c)| if c.is_whitespace() { ' ' } else { *c }).collect();
    format!("{}{}{}", if from > 0 { "…" } else { "" }, body.trim(), if to < chars.len() { "…" } else { "" })
}

/// A search index kept current from the journal.
pub struct Indexer {
    dir: std::path::PathBuf,
    stream: wal::Stream,
    index: SearchIndex,
}

impl Indexer {
    /// Follow the saves in `dir` and index what is there now. The stream is opened *before* the
    /// files are read, so a save during the read is seen twice at worst (indexing is idempotent), never lost.
    pub fn open(dir: &std::path::Path) -> Result<(Indexer, Update), crate::error::StorageError> {
        let stream = wal::stream(dir);
        let mut index = SearchIndex::new();
        let update = rebuild(dir, &mut index)?;
        Ok((Indexer { dir: dir.to_path_buf(), stream, index }, update))
    }

    /// Take in every save since the last call. If too many saves piled up unread, rebuild from the files.
    pub fn pump(&mut self) -> Update {
        let mut total = Update::default();
        if self.stream.lagged() {
            // what is queued is older than what the files hold now: drop it, then read the files
            while self.stream.try_next().is_some() {}
            let mut fresh = SearchIndex::new();
            if let Ok(u) = rebuild(&self.dir, &mut fresh) {
                self.index = fresh;
                total = u;
            }
        }
        while let Some(c) = self.stream.try_next() {
            let u = self.index.apply_ops(&c.ops);
            total.pages_indexed += u.pages_indexed;
            total.pages_removed += u.pages_removed;
            total.pdfs_wanted.extend(u.pdfs_wanted);
        }
        total
    }

    pub fn index(&self) -> &SearchIndex {
        &self.index
    }

    pub fn index_mut(&mut self) -> &mut SearchIndex {
        &mut self.index
    }
}

fn rebuild(dir: &std::path::Path, index: &mut SearchIndex) -> Result<Update, crate::error::StorageError> {
    match crate::storage::load_read_only(dir)? {
        crate::storage::Loaded::Fresh => Ok(Update::default()),
        crate::storage::Loaded::Store(store, _) => Ok(index.index_store(&store)),
    }
}

#[cfg(test)]
mod tests;
