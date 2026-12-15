use super::*;
use crate::model::PenKind;
use proptest::prelude::*;

const A4: [f32; 2] = [595.0, 842.0];

fn fp(index: usize, text: &str) -> PageFingerprint {
    PageFingerprint::from_text(index, text, A4, content_hash_of(&[text.as_bytes()], A4))
}

fn deck(slides: &[&str]) -> Vec<PageFingerprint> {
    slides.iter().enumerate().map(|(i, t)| fp(i, t)).collect()
}

fn stroke(id: u64, x: f32, y: f32) -> Stroke {
    Stroke {
        id,
        points: vec![[x, y, 1.0], [x + 10.0, y + 10.0, 0.5]],
        color: [0, 0, 0, 255],
        width: 2.0,
        highlighter: false,
        pen: PenKind::Ballpoint,
        t: 0.0,
        audio: None,
    }
}

fn ink(page: usize, ids: &[u64]) -> InkPage {
    InkPage { pdf_page: page, strokes: ids.iter().map(|&i| stroke(i, 100.0 * i as f32, 50.0)).collect() }
}

fn ids(p: &InkPage) -> Vec<u64> {
    p.strokes.iter().map(|s| s.id).collect()
}

const TITLE: &str = "Fourier transform\nThe Fourier transform maps a signal from time to frequency and back again";
const CONV: &str = "Convolution theorem\nConvolution in time is multiplication in frequency for linear systems";
const SAMPLING: &str = "Sampling theorem\nA band limited signal is fully determined by samples taken above twice its bandwidth";
const FILTERS: &str = "Filter design\nButterworth filters are maximally flat in the pass band and roll off slowly";
const EXAM: &str = "Exam information\nThe exam takes place in January and covers all chapters of the lecture";

#[test]
fn an_identical_deck_changes_nothing() {
    let old = deck(&[TITLE, CONV, SAMPLING]);
    let d = diff(&old, &old);
    assert!(d.unchanged());
    assert!(d.matches.iter().all(|m| m.kind == MatchKind::Same && m.new == Some(m.old) && m.score == 1.0));
    let r = remap_ink(&d, &old, &old, vec![ink(0, &[1]), ink(2, &[2, 3])]);
    assert!(r.flags.is_empty() && r.orphans.is_empty());
    assert_eq!(r.pages.iter().map(|p| (p.pdf_page, ids(p))).collect::<Vec<_>>(), vec![(0, vec![1]), (2, vec![2, 3])]);
}

#[test]
fn a_slide_inserted_at_the_front_moves_everything_down_with_its_ink() {
    let old = deck(&[TITLE, CONV, SAMPLING]);
    let new = deck(&[EXAM, TITLE, CONV, SAMPLING]);
    let d = diff(&old, &new);
    assert_eq!(d.added, vec![0]);
    assert!(d.matches.iter().all(|m| m.kind == MatchKind::Moved && m.new == Some(m.old + 1)));
    let r = remap_ink(&d, &old, &new, vec![ink(0, &[1]), ink(1, &[2]), ink(2, &[3])]);
    assert_eq!(r.pages.iter().map(|p| (p.pdf_page, ids(p))).collect::<Vec<_>>(), vec![(1, vec![1]), (2, vec![2]), (3, vec![3])]);
    assert_eq!(r.flags.len(), 3, "moved pages with ink are flagged");
    assert!(r.flags.iter().all(|f| f.kind == MatchKind::Moved));
    assert_eq!(r.flags[0].title, "Fourier transform");
}

#[test]
fn an_edited_slide_keeps_its_ink_and_is_flagged_as_changed() {
    let old = deck(&[TITLE, CONV, SAMPLING]);
    let edited = "Convolution theorem\nConvolution in time is multiplication in frequency for linear time invariant systems";
    let new = deck(&[TITLE, edited, SAMPLING]);
    let d = diff(&old, &new);
    assert_eq!(d.matches[0].kind, MatchKind::Same);
    assert_eq!(d.matches[2].kind, MatchKind::Same);
    let m = d.matches[1];
    assert_eq!((m.new, m.kind), (Some(1), MatchKind::Changed));
    assert!(m.score >= SIMILAR && m.score < 1.0, "{}", m.score);
    let r = remap_ink(&d, &old, &new, vec![ink(1, &[7, 8])]);
    assert_eq!(r.pages.len(), 1);
    assert_eq!((r.pages[0].pdf_page, ids(&r.pages[0])), (1, vec![7, 8]));
    assert_eq!(r.flags, vec![ReviewFlag { old_page: 1, new_page: Some(1), kind: MatchKind::Changed, strokes: 2, title: "Convolution theorem".into() }]);
}

#[test]
fn a_removed_slide_keeps_its_ink_as_an_orphan_that_knows_where_it_was() {
    let old = deck(&[TITLE, CONV, SAMPLING, FILTERS]);
    let new = deck(&[TITLE, SAMPLING, FILTERS]);
    let d = diff(&old, &new);
    assert_eq!(d.matches[1], PageMatch { old: 1, new: None, kind: MatchKind::Removed, score: 0.0 });
    assert_eq!((d.matches[2].new, d.matches[2].kind), (Some(1), MatchKind::Moved));
    assert!(d.added.is_empty());
    let r = remap_ink(&d, &old, &new, vec![ink(0, &[1]), ink(1, &[2, 3, 4]), ink(3, &[5])]);
    assert_eq!(r.orphans.len(), 1);
    let o = &r.orphans[0];
    assert_eq!((o.old_page, o.after_new, o.title.as_str(), o.strokes.len()), (1, Some(0), "Convolution theorem", 3));
    assert_eq!(r.stroke_count(), 5, "not one stroke lost");
    assert!(r.flags.iter().any(|f| f.kind == MatchKind::Removed && f.new_page.is_none() && f.strokes == 3));
    // the page after it moved up one
    assert!(r.pages.iter().any(|p| p.pdf_page == 2 && ids(p) == vec![5]));
}

#[test]
fn ink_on_a_removed_first_slide_comes_back_before_everything() {
    let old = deck(&[EXAM, TITLE]);
    let new = deck(&[TITLE]);
    let d = diff(&old, &new);
    let r = remap_ink(&d, &old, &new, vec![ink(0, &[1])]);
    assert_eq!(r.orphans[0].after_new, None);
    assert_eq!(r.stroke_count(), 1);
}

#[test]
fn reordered_slides_are_found_where_they_went() {
    let old = deck(&[TITLE, CONV, SAMPLING, FILTERS]);
    let new = deck(&[TITLE, SAMPLING, CONV, FILTERS]);
    let d = diff(&old, &new);
    let to: Vec<Option<usize>> = d.matches.iter().map(|m| m.new).collect();
    assert_eq!(to, vec![Some(0), Some(2), Some(1), Some(3)]);
    assert_eq!(d.matches[0].kind, MatchKind::Same);
    assert_eq!(d.matches[1].kind, MatchKind::Moved);
    assert_eq!(d.matches[3].kind, MatchKind::Same);
}

#[test]
fn identical_blank_slides_keep_their_order() {
    let blank = "";
    let old = deck(&[TITLE, blank, CONV, blank]);
    let new = deck(&[TITLE, blank, CONV, blank, blank]);
    let d = diff(&old, &new);
    assert!(d.matches.iter().all(|m| m.kind == MatchKind::Same), "{:?}", d.matches);
    assert_eq!(d.added, vec![4], "the extra blank slide is the new one, not the second");
    // a slide added in the middle: the old blank at 3 is still the one that followed the old CONV
    let new = deck(&[TITLE, blank, EXAM, CONV, blank]);
    let d = diff(&old, &new);
    assert_eq!((d.matches[1].new, d.matches[3].new), (Some(1), Some(4)));
    assert_eq!(d.matches[2].new, Some(3));
}

#[test]
fn image_only_slides_that_changed_in_place_are_still_paired() {
    let hash = |h: u64| PageFingerprint { index: 0, size: A4, content_hash: h, anchors: vec![], words: 0, title: String::new() };
    let mk = |hs: &[u64]| -> Vec<PageFingerprint> { hs.iter().enumerate().map(|(i, h)| PageFingerprint { index: i, ..hash(*h) }).collect() };
    let old = mk(&[1, 2, 3]);
    let new = mk(&[1, 99, 3]);
    let d = diff(&old, &new);
    assert_eq!((d.matches[1].new, d.matches[1].kind, d.matches[1].score), (Some(1), MatchKind::Changed, 0.0));
    // a different page size is a different slide: no guessing
    let mut resized = new.clone();
    resized[1].size = [800.0, 600.0];
    let d = diff(&old, &resized);
    assert_eq!(d.matches[1].kind, MatchKind::Removed);
    assert_eq!(d.added, vec![1]);
}

#[test]
fn a_completely_new_deck_orphans_all_ink_and_loses_none() {
    let old = deck(&[TITLE, CONV]);
    let new = deck(&[EXAM, FILTERS]);
    let d = diff(&old, &new);
    assert!(d.matches.iter().all(|m| m.kind == MatchKind::Removed));
    let r = remap_ink(&d, &old, &new, vec![ink(0, &[1, 2]), ink(1, &[3])]);
    assert!(r.pages.is_empty());
    assert_eq!(r.orphans.iter().map(|o| o.strokes.len()).sum::<usize>(), 3);
    let empty = diff(&old, &[]);
    assert_eq!(remap_ink(&empty, &old, &[], vec![ink(0, &[9])]).stroke_count(), 1);
    assert!(diff(&[], &new).matches.is_empty());
    assert_eq!(diff(&[], &new).added, vec![0, 1]);
}

#[test]
fn ink_on_a_page_the_old_deck_never_had_is_kept_too() {
    let old = deck(&[TITLE]);
    let d = diff(&old, &old);
    let r = remap_ink(&d, &old, &old, vec![ink(5, &[1])]);
    assert_eq!(r.orphans.len(), 1);
    assert_eq!(r.stroke_count(), 1);
    // an empty page of ink is nothing to keep
    assert!(remap_ink(&d, &old, &old, vec![InkPage { pdf_page: 0, strokes: vec![] }]).pages.is_empty());
}

#[test]
fn a_page_that_got_a_new_size_scales_its_ink_with_it() {
    let old = deck(&[TITLE]);
    let mut new = deck(&[TITLE]);
    new[0].size = [1190.0, 1684.0]; // twice as big
    new[0].content_hash ^= 1;
    let d = diff(&old, &new);
    assert_eq!(d.matches[0].kind, MatchKind::Changed);
    let r = remap_ink(&d, &old, &new, vec![InkPage { pdf_page: 0, strokes: vec![stroke(1, 100.0, 50.0)] }]);
    assert_eq!(r.pages[0].strokes[0].points, vec![[200.0, 100.0, 1.0], [220.0, 120.0, 0.5]]);
    // same size: the points are not touched at all
    let same = remap_ink(&diff(&old, &old), &old, &old, vec![InkPage { pdf_page: 0, strokes: vec![stroke(1, 100.0, 50.0)] }]);
    assert_eq!(same.pages[0].strokes[0].points, stroke(1, 100.0, 50.0).points);
}

#[test]
fn similarity_ignores_case_punctuation_and_spacing() {
    let a = fp(0, "The Fourier-transform: maps a signal, from time to frequency");
    let b = fp(1, "the fourier transform maps a signal from time\n\nto   frequency!");
    assert_eq!(a.similarity(&b), 1.0);
    assert_eq!(a.similarity(&fp(2, "Something else entirely about exams and grading")), 0.0);
    assert_eq!(a.similarity(&fp(3, "")), 0.0, "a page with no text is like nothing");
    // short pages still have anchors
    assert_eq!(fp(0, "Agenda").anchors.len(), 1);
    assert_eq!(fp(0, "Agenda").similarity(&fp(1, "agenda")), 1.0);
}

proptest! {
    /// Whatever the two decks look like, every old page is matched at most once, every new page
    /// at most once, and no stroke is lost.
    #[test]
    fn no_edit_to_a_deck_ever_loses_a_stroke(
        old_ids in proptest::collection::vec(0u8..6, 0..14),
        new_ids in proptest::collection::vec(0u8..8, 0..14),
        inked in proptest::collection::vec((0usize..16, 1usize..4), 0..10),
    ) {
        let texts = ["alpha beta gamma delta", "one two three four five", "red green blue yellow", "north south east west", "", "alpha beta gamma epsilon", "mon tue wed thu fri", "zeta eta theta iota"];
        let mk = |v: &[u8]| -> Vec<PageFingerprint> { v.iter().enumerate().map(|(i, k)| fp(i, texts[*k as usize])).collect() };
        let (old, new) = (mk(&old_ids), mk(&new_ids));
        let d = diff(&old, &new);
        prop_assert_eq!(d.matches.len(), old.len());
        let mut seen = std::collections::HashSet::new();
        for m in &d.matches {
            if let Some(n) = m.new {
                prop_assert!(n < new.len());
                prop_assert!(seen.insert(n), "new page {} matched twice", n);
            } else {
                prop_assert_eq!(m.kind, MatchKind::Removed);
            }
        }
        for a in &d.added {
            prop_assert!(seen.insert(*a), "added page {} was also matched", a);
        }
        prop_assert_eq!(seen.len(), new.len(), "every new page is matched or added");
        let mut next = 0u64;
        let pages: Vec<InkPage> = inked.iter().map(|(p, n)| InkPage { pdf_page: *p, strokes: (0..*n).map(|_| { next += 1; stroke(next, 1.0, 1.0) }).collect() }).collect();
        let total: usize = pages.iter().map(|p| p.strokes.len()).sum();
        let r = remap_ink(&d, &old, &new, pages);
        prop_assert_eq!(r.stroke_count(), total);
        let mut all: Vec<u64> = r.pages.iter().flat_map(|p| p.strokes.iter().map(|s| s.id)).chain(r.orphans.iter().flat_map(|o| o.strokes.iter().map(|s| s.id))).collect();
        all.sort_unstable();
        all.dedup();
        prop_assert_eq!(all.len(), total, "no stroke duplicated");
        for p in &r.pages {
            prop_assert!(p.pdf_page < new.len());
        }
    }
}

// ---- real PDFs ----

/// A PDF with one page per entry of `slides`, each a few lines of text; `image` adds the bytes of an
/// extra content stream (an embedded picture) to a page.
pub(crate) fn make_pdf(slides: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut kids: Vec<Object> = vec![];
    for (text, image) in slides {
        let mut xobjects = dictionary! {};
        if let Some(bytes) = image {
            let img = doc.add_object(Stream::new(
                dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 },
                bytes.to_vec(),
            ));
            xobjects.set("Im1", img);
        }
        let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font }, "XObject" => xobjects });
        let mut ops = vec![];
        // one text object per line: that is where a reader of the PDF starts a new line
        for (n, line) in text.lines().enumerate() {
            ops.push(Operation::new("BT", vec![]));
            ops.push(Operation::new("Tf", vec!["F1".into(), 24.into()]));
            ops.push(Operation::new("Td", vec![50.into(), (700 - 30 * n as i64).into()]));
            ops.push(Operation::new("Tj", vec![Object::string_literal(line)]));
            ops.push(Operation::new("ET", vec![]));
        }
        let content = Content { operations: ops };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => content_id, "Resources" => resources, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()] });
        kids.push(page.into());
    }
    let n = kids.len() as i64;
    doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n }));
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = vec![];
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn fingerprints_come_from_a_real_pdf() {
    let pdf = make_pdf(&[("Fourier transform\nmaps time to frequency", None), ("Convolution theorem\nin time is multiplication in frequency", None)]);
    let f = fingerprint_pdf(&pdf).unwrap();
    assert_eq!(f.len(), 2);
    assert_eq!((f[0].index, f[1].index), (0, 1));
    assert_eq!(f[0].size, [595.0, 842.0]);
    assert!(f[0].title.contains("Fourier"), "{:?}", f[0].title);
    assert!(f[1].words >= 8, "{}", f[1].words);
    assert_ne!(f[0].content_hash, f[1].content_hash);
    // the same file twice gives the same fingerprints
    assert_eq!(f, fingerprint_pdf(&pdf).unwrap());
}

#[test]
fn a_real_deck_update_remaps_the_ink_of_a_semester() {
    let l1 = "Fourier transform\nmaps a signal from time to frequency";
    let l2 = "Convolution theorem\nconvolution in time is multiplication in frequency";
    let l3 = "Sampling theorem\na band limited signal is determined by its samples";
    let l4 = "Filter design\nbutterworth filters are maximally flat";
    let v1 = make_pdf(&[(l1, None), (l2, None), (l3, None), (l4, None)]);
    // v2: a new agenda slide up front, the convolution slide gets a correction, filters are dropped,
    // and the sampling slide gets a picture
    let l2b = "Convolution theorem\nconvolution in time is multiplication in frequency for LTI systems";
    let v2 = make_pdf(&[("Agenda\nwhat we do today in the lecture", None), (l1, None), (l2b, None), (l3, Some(&[1, 2, 3, 4]))]);
    let (old, new) = (fingerprint_pdf(&v1).unwrap(), fingerprint_pdf(&v2).unwrap());
    let d = diff(&old, &new);
    assert_eq!(d.added, vec![0]);
    assert_eq!((d.matches[0].new, d.matches[0].kind), (Some(1), MatchKind::Moved));
    assert_eq!((d.matches[1].new, d.matches[1].kind), (Some(2), MatchKind::Changed));
    assert_eq!((d.matches[2].new, d.matches[2].kind), (Some(3), MatchKind::Changed), "a picture was added to this slide");
    assert_eq!(d.matches[3].kind, MatchKind::Removed);
    let r = remap_ink(&d, &old, &new, vec![ink(0, &[1]), ink(1, &[2]), ink(2, &[3]), ink(3, &[4, 5])]);
    assert_eq!(r.stroke_count(), 5);
    assert_eq!(r.pages.iter().map(|p| p.pdf_page).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(r.orphans.len(), 1);
    assert_eq!(r.orphans[0].after_new, Some(3));
    assert_eq!(r.orphans[0].title, "Filter design");
    assert_eq!(r.flags.len(), 4, "all four slides with ink need a look: moved, changed, changed, removed");
}

#[test]
fn a_file_that_is_not_a_pdf_is_an_error_not_a_crash() {
    for bytes in [&b""[..], b"not a pdf at all", b"%PDF-1.5\n1 0 obj << /Type /Catalog >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF", &[0xff; 4096]] {
        assert!(fingerprint_pdf(bytes).is_err(), "{:?}", &bytes[..bytes.len().min(16)]);
    }
    // a good PDF cut short never panics either, whatever it comes out as
    let pdf = make_pdf(&[("Hello world again and again", None), ("Second page of words", None)]);
    for cut in (0..pdf.len()).step_by(37) {
        let _ = fingerprint_pdf(&pdf[..cut]);
    }
}
