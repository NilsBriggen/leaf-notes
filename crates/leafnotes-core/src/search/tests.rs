use super::*;
use crate::groupcommit::GroupCommit;
use crate::model::{block, Notebook, Recording, Section, Store};
use crate::storage::Saver;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn text_block(x: f32, y: f32, s: &str) -> crate::model::Block {
    block(x, y, 300.0, Kind::Text { text: s.into(), heading: 0 })
}

fn page(title: &str, blocks: &[&str]) -> Page {
    let mut p = Page::new(title);
    for (i, b) in blocks.iter().enumerate() {
        p.blocks.push(text_block(10.0, 10.0 + 40.0 * i as f32, b));
    }
    p
}

fn store_of(pages: Vec<Page>) -> Store {
    Store {
        notebooks: vec![Notebook {
            id: 1,
            name: "n".into(),
            color: [0; 3],
            sections: vec![Section { id: 2, name: "s".into(), color: [0; 3], pages, lock: None, locked_files: vec![] }],
        }],
        trash: vec![],
        study: Default::default(),
    }
}

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ln-search-{}", crate::model::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn pdf_block(file: &str) -> crate::model::Block {
    block(10.0, 300.0, 300.0, Kind::File { file: file.into(), name: file.into(), size: 1 })
}

#[test]
fn finds_typed_notes_regardless_of_case_accents_and_punctuation() {
    let mut ix = SearchIndex::new();
    let p = page("Signale & Systeme", &["Die Faltung ist kommutativ", "Übung 4: Café-Aufgabe, Straße"]);
    ix.index_page(&p);
    assert_eq!(ix.search("FALTUNG", 5).len(), 1);
    assert_eq!(ix.search("ubung", 5)[0].block, Some(p.blocks[1].id));
    assert_eq!(ix.search("cafe aufgabe", 5).len(), 1);
    assert_eq!(ix.search("strasse", 5).len(), 1, "ß is ss");
    assert_eq!(ix.search("signale systeme", 5)[0].source, Source::Title);
    assert!(ix.search("nothing like it", 5).is_empty());
    assert!(ix.search("   ", 5).is_empty() && ix.search("!!!", 5).is_empty());
    assert!(ix.search("faltung", 0).is_empty());
}

#[test]
fn every_word_must_match_and_the_last_may_be_unfinished() {
    let mut ix = SearchIndex::new();
    ix.index_page(&page("Notes", &["convolution theorem for linear systems", "the sampling theorem", "convolution only"]));
    assert_eq!(ix.search("convolution theorem", 10).len(), 1, "both words");
    assert_eq!(ix.search("theorem", 10).len(), 2);
    assert_eq!(ix.search("convol", 10).len(), 2, "as you type");
    assert_eq!(ix.search("convol ", 10).len(), 0, "a space ends the word: `convol` is not a word here");
    assert_eq!(ix.search("convolution theo", 10).len(), 1, "only the last word may be unfinished");
    assert_eq!(ix.search("conv theorem", 10).len(), 0);
    assert_eq!(ix.search("convolution theorem zzz", 10).len(), 0);
}

#[test]
fn titles_and_rare_words_rank_higher() {
    let mut ix = SearchIndex::new();
    let a = page("Wavelets", &["intro"]);
    let b = page("Misc", &["wavelets are mentioned once here among many other words about nothing in particular"]);
    ix.index_page(&a);
    ix.index_page(&b);
    let hits = ix.search("wavelets", 10);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].page, a.id, "the title wins");
    assert!(hits[0].score > hits[1].score);
}

#[test]
fn a_saved_page_replaces_its_old_entries_and_deleting_removes_them() {
    let mut ix = SearchIndex::new();
    let mut p = page("Draft", &["old wording about fourier"]);
    ix.index_page(&p);
    assert_eq!(ix.search("fourier", 5).len(), 1);
    let entries = ix.stats().entries;
    p.blocks[0].kind = Kind::Text { text: "new wording about laplace".into(), heading: 0 };
    ix.index_page(&p);
    assert!(ix.search("fourier", 5).is_empty(), "the old text is gone");
    assert_eq!(ix.search("laplace", 5).len(), 1);
    assert_eq!(ix.stats().entries, entries, "replaced, not piled up");
    assert!(ix.remove_page(p.id));
    assert!(ix.search("laplace", 5).is_empty() && ix.search("draft", 5).is_empty());
    assert_eq!(ix.stats(), IndexStats { pages: 0, entries: 0, terms: 0 }, "nothing is left behind");
    assert!(!ix.remove_page(p.id));
}

#[test]
fn every_kind_of_block_with_text_is_searchable() {
    let mut p = Page::new("Mixed");
    p.blocks.push(block(0.0, 0.0, 100.0, Kind::Math { src: "\\int_0^\\infty e^{-x} dx".into() }));
    p.blocks.push(block(0.0, 40.0, 100.0, Kind::Checklist { items: vec![(false, "buy markers".into()), (true, "read chapter".into())] }));
    p.blocks.push(block(0.0, 80.0, 100.0, Kind::Table { rows: vec![vec!["freq".into(), "gain".into()], vec!["100".into(), "minus3dB".into()]] }));
    p.blocks.push(block(0.0, 120.0, 100.0, Kind::Code { lang: "rust".into(), code: "fn fft(buf: &mut [f32])".into() }));
    p.blocks.push(block(0.0, 160.0, 100.0, Kind::Link { url: "https://example.org/dsp".into(), title: "DSP primer".into() }));
    p.blocks.push(block(0.0, 200.0, 100.0, Kind::Image { file: "1.png".into() }));
    p.cards.push(crate::model::DeckCard::new("What is aliasing?", "Folding of frequencies above Nyquist"));
    let mut ix = SearchIndex::new();
    ix.index_page(&p);
    for q in ["infty", "markers", "minus3db", "fft", "primer", "aliasing", "nyquist"] {
        assert_eq!(ix.search(q, 5).len(), 1, "{q}");
    }
    assert!(ix.search("1 png", 5).is_empty(), "a picture's file name is nothing to search");
}

#[test]
fn locked_pages_are_never_indexed_and_are_forgotten() {
    let mut ix = SearchIndex::new();
    let mut p = page("Secret diary", &["dear diary"]);
    ix.index_page(&p);
    assert_eq!(ix.search("diary", 5).len(), 2);
    // the page is now locked: what is saved in its place is the placeholder
    p.kind = PageKind::Locked;
    p.blocks.clear();
    ix.index_page(&p);
    assert!(ix.search("diary", 5).is_empty() && ix.search("secret", 5).is_empty());
    // an opened locked section in a store is skipped altogether
    let mut s = store_of(vec![page("Open but locked", &["classified material"])]);
    s.notebooks[0].sections[0].lock = Some(crate::model::Lock { v: 1, salt: String::new(), nonce: String::new(), data: String::new(), kdf: None });
    let mut ix = SearchIndex::new();
    assert_eq!(ix.index_store(&s).pages_indexed, 0);
    assert!(ix.search("classified", 5).is_empty());
}

#[test]
fn pdf_text_is_found_with_its_page_number() {
    let mut p = page("Slides", &["my own remark"]);
    p.blocks.push(pdf_block("77.pdf"));
    let mut ix = SearchIndex::new();
    let wanted = ix.index_page(&p);
    assert_eq!(wanted, vec![PdfRequest { page: p.id, file: "77.pdf".into() }], "the index asks for the text it doesn't have");
    assert!(!ix.has_pdf(p.id, "77.pdf"));
    ix.index_pdf(p.id, "77.pdf", &["Fourier transform basics".into(), "".into(), "Convolution theorem proof".into()]);
    assert!(ix.has_pdf(p.id, "77.pdf"));
    let h = ix.search("convolution", 5);
    assert_eq!(h.len(), 1);
    assert_eq!((h[0].source, h[0].pdf.clone()), (Source::Pdf, Some(("77.pdf".into(), 2))));
    assert_eq!(h[0].deep_link(), DeepLink::Pdf { page: p.id, file: "77.pdf".into(), pdf_page: 2 });
    // saving the page again doesn't ask again, and keeps the text
    assert!(ix.index_page(&p).is_empty());
    assert_eq!(ix.search("convolution", 5).len(), 1);
    // a scanned PDF with no text is remembered as read
    ix.index_pdf(p.id, "77.pdf", &["".into()]);
    assert!(ix.index_page(&p).is_empty());
    // the PDF is taken off the page: its text goes
    ix.index_pdf(p.id, "77.pdf", &["Convolution theorem proof".into()]);
    p.blocks.pop();
    ix.index_page(&p);
    assert!(ix.search("convolution", 5).is_empty());
}

#[test]
fn a_real_pdf_goes_from_bytes_to_a_page_deep_link() {
    let pdf = crate::reimport::tests::make_pdf(&[("Intro\nwelcome to signals", None), ("Sampling theorem\nnyquist rate explained", None)]);
    let texts = crate::reimport::pdf_page_texts(&pdf).unwrap();
    assert_eq!(texts.len(), 2);
    let mut p = page("Lecture 2", &[]);
    p.blocks.push(pdf_block("5.pdf"));
    let mut ix = SearchIndex::new();
    ix.index_page(&p);
    ix.index_pdf(p.id, "5.pdf", &texts);
    let h = ix.search("nyquist", 3);
    assert_eq!(h.len(), 1);
    assert_eq!(h[0].deep_link(), DeepLink::Pdf { page: p.id, file: "5.pdf".into(), pdf_page: 1 });
    assert!(crate::reimport::pdf_page_texts(b"garbage").is_err());
}

#[test]
fn transcripts_and_timed_notes_link_to_the_moment() {
    let mut p = page("Lecture", &[]);
    p.recordings.push(Recording { id: 9, file: "9.wav".into(), start: 10_000.0, secs: 3600.0 });
    let mut b = text_block(10.0, 10.0, "the professor defines the Laplace transform");
    b.t = 10_125.5; // written 125.5 s into the recording
    p.blocks.push(b.clone());
    let mut before = text_block(10.0, 60.0, "typed at home before the lecture: laplace");
    before.t = 500.0;
    p.blocks.push(before);
    let mut ix = SearchIndex::new();
    ix.index_page(&p);
    ix.index_transcript(p.id, 9, &[(0.0, "welcome everybody".into()), (300.25, "now the inverse Laplace transform".into())]);
    let hits = ix.search("laplace", 10);
    assert_eq!(hits.len(), 3);
    let timed = hits.iter().find(|h| h.block == Some(b.id)).unwrap();
    assert_eq!(timed.audio, Some((9, 125_500)), "a note remembers when it was written");
    assert_eq!(timed.deep_link(), DeepLink::Page { page: p.id, block: Some(b.id) });
    let untimed = hits.iter().find(|h| h.block == Some(p.blocks[1].id)).unwrap();
    assert_eq!(untimed.audio, None, "a note from outside any recording has no moment");
    let said = hits.iter().find(|h| h.source == Source::Transcript).unwrap();
    assert_eq!(said.deep_link(), DeepLink::Audio { page: p.id, recording: 9, ms: 300_250 });
    assert!(said.snippet.contains("inverse"));
    // re-running a transcript replaces it, and another recording's is left alone
    ix.index_transcript(p.id, 9, &[(1.0, "completely different words".into())]);
    ix.index_transcript(p.id, 10, &[(2.0, "second recording words".into())]);
    assert!(ix.search("inverse", 5).is_empty());
    assert_eq!(ix.search("words", 5).len(), 2);
}

#[test]
fn handwriting_text_can_be_set_and_cleared() {
    let mut ix = SearchIndex::new();
    let p = page("Sketch", &[]);
    ix.index_page(&p);
    ix.set_handwriting(p.id, "integral of x squared");
    let h = ix.search("integral", 5);
    assert_eq!((h.len(), h[0].source), (1, Source::Handwriting));
    ix.set_handwriting(p.id, "");
    assert!(ix.search("integral", 5).is_empty());
    // re-saving the page keeps what handwriting recognition found
    ix.set_handwriting(p.id, "derivative");
    ix.index_page(&p);
    assert_eq!(ix.search("derivative", 5).len(), 1);
}

#[test]
fn deep_links_round_trip_through_their_text_form() {
    for l in [
        DeepLink::Page { page: 12, block: None },
        DeepLink::Page { page: 12, block: Some(99) },
        DeepLink::Pdf { page: 3, file: "12.pdf".into(), pdf_page: 41 },
        DeepLink::Pdf { page: 3, file: "we ird&name=1?.pdf".into(), pdf_page: 0 },
        DeepLink::Audio { page: 3, recording: 77, ms: 1_234_567 },
    ] {
        let uri = l.to_uri();
        assert!(uri.starts_with("leafnotes://page/"), "{uri}");
        assert_eq!(DeepLink::parse(&uri), Some(l.clone()), "{uri}");
        assert_eq!(l.page(), DeepLink::parse(&uri).unwrap().page());
    }
    assert_eq!(DeepLink::Audio { page: 3, recording: 77, ms: 5 }.to_uri(), "leafnotes://page/3?rec=77&t=5");
    for bad in [
        "",
        "http://x",
        "leafnotes://page/",
        "leafnotes://page/x",
        "leafnotes://page/1?block=x",
        "leafnotes://page/1?pdf=a.pdf",
        "leafnotes://page/1?rec=1",
        "leafnotes://page/1?foo=1",
        "leafnotes://page/1?pdf=a.pdf&p=1&rec=2&t=3",
        "leafnotes://page/1?pdf=%zz&p=1",
        "leafnotes://page/1?rec=1&t=99999999999",
    ] {
        assert_eq!(DeepLink::parse(bad), None, "{bad}");
    }
}

#[test]
fn snippets_show_the_words_around_the_match() {
    let long = format!("{} needle in the middle {}", "filler ".repeat(40), "tail ".repeat(40));
    let mut ix = SearchIndex::new();
    ix.index_page(&page("Long", &[&long]));
    let s = &ix.search("needle", 1)[0].snippet;
    assert!(s.contains("needle in the middle"), "{s}");
    assert!(s.starts_with('…') && s.ends_with('…'));
    assert!(s.chars().count() < 140, "{}", s.chars().count());
    let short = &{
        let mut ix = SearchIndex::new();
        ix.index_page(&page("Short", &["one\ntwo\nthree"]));
        ix.search("two", 1)
    }[0]
    .snippet;
    assert_eq!(short, "one two three", "newlines are spaces and a short text has no ellipsis");
}

#[test]
fn applying_journal_ops_indexes_pages_and_drops_deleted_ones() {
    let mut ix = SearchIndex::new();
    let a = page("Alpha", &["quantum entanglement"]);
    let b = page("Beta", &["classical mechanics"]);
    let ops = vec![
        Op::put(format!("pages/{}.json", a.id), crate::migrate::encode_page(&a).unwrap()),
        Op::put(format!("pages/{}.json", b.id), crate::migrate::encode_page(&b).unwrap()),
        Op::put("library.json", b"{}".to_vec()),
    ];
    let u = ix.apply_ops(&ops);
    assert_eq!((u.pages_indexed, u.pages_removed), (2, 0));
    assert_eq!(ix.search("entanglement", 5).len(), 1);
    let u = ix.apply_ops(&[Op::delete(format!("pages/{}.json", a.id)), Op::delete("pages/999.json")]);
    assert_eq!((u.pages_indexed, u.pages_removed), (0, 1));
    assert!(ix.search("entanglement", 5).is_empty());
    assert_eq!(ix.search("mechanics", 5).len(), 1);
    // a damaged page file changes nothing
    ix.apply_ops(&[Op::put(format!("pages/{}.json", b.id), b"{ not json".to_vec())]);
    assert_eq!(ix.search("mechanics", 5).len(), 1);
}

#[test]
fn the_index_follows_real_saves_through_the_journal() {
    let dir = tmp();
    let mut p1 = page("Lecture 1", &["Fourier series of a square wave"]);
    let store = store_of(vec![p1.clone()]);
    let mut saver = Saver::default();
    saver.save(&dir, &store).unwrap();
    // open: reads what is there, then follows
    let (mut ix, first) = Indexer::open(&dir).unwrap();
    assert_eq!(first.pages_indexed, 1);
    assert_eq!(ix.index().search("square", 5).len(), 1);
    // a new page and an edit, saved in one go
    let p2 = page("Lecture 2", &["Laplace transform and its region of convergence"]);
    p1.blocks[0].kind = Kind::Text { text: "Fourier series of a triangle wave".into(), heading: 0 };
    let store = store_of(vec![p1.clone(), p2.clone()]);
    saver.save(&dir, &store).unwrap();
    let u = ix.pump();
    assert!(u.pages_indexed >= 2, "{u:?}");
    assert_eq!(ix.index().search("convergence", 5)[0].page, p2.id);
    assert_eq!(ix.index().search("triangle", 5)[0].block, Some(p1.blocks[0].id));
    assert!(ix.index().search("square", 5).is_empty(), "the old wording is gone without any rescan");
    // delete a page: its file goes in the same transaction
    saver.save(&dir, &store_of(vec![p1.clone()])).unwrap();
    let u = ix.pump();
    assert_eq!(u.pages_removed, 1);
    assert!(ix.index().search("convergence", 5).is_empty());
    // nothing new: nothing to do
    assert_eq!(ix.pump(), Update::default());
}

#[test]
fn saves_through_the_group_committer_reach_the_index_too() {
    let dir = tmp();
    let p = page("Grouped", &["batched into one flush"]);
    let mut saver = Saver::default();
    saver.set_group_commit(Arc::new(GroupCommit::with_window(&dir, Duration::from_millis(5))));
    saver.save(&dir, &store_of(vec![])).unwrap();
    let (mut ix, _) = Indexer::open(&dir).unwrap();
    saver.save(&dir, &store_of(vec![p.clone()])).unwrap();
    assert_eq!(ix.pump().pages_indexed, 1);
    assert_eq!(ix.index().search("flush", 5)[0].page, p.id);
}

#[test]
fn a_new_indexer_sees_pages_a_crash_left_in_the_journal() {
    use crate::wal;
    let dir = tmp();
    std::fs::create_dir_all(dir.join("pages")).unwrap();
    let p = page("Recovered", &["survived the power cut"]);
    // the journal holds a complete transaction that never reached its files
    wal::journal_only(&dir, &[Op::put(format!("pages/{}.json", p.id), crate::migrate::encode_page(&p).unwrap())]).unwrap();
    let stream_before_start = wal::stream(&dir);
    let rep = wal::recover(&dir).unwrap();
    assert_eq!(rep.txns, 1);
    let c = stream_before_start.try_next().expect("recovery announces what it replayed");
    let mut ix = SearchIndex::new();
    assert_eq!(ix.apply_ops(&c.ops).pages_indexed, 1);
    assert_eq!(ix.search("power", 5)[0].page, p.id);
}

#[test]
fn a_slow_reader_is_told_to_rebuild_and_ends_up_current() {
    let dir = tmp();
    let mut saver = Saver::default();
    saver.save(&dir, &store_of(vec![])).unwrap();
    let (mut ix, _) = Indexer::open(&dir).unwrap();
    let mut last = None;
    // far more saves than the stream holds, without reading
    for i in 0..300 {
        let p = page(&format!("Page {i}"), &[&format!("unique{i} marker")]);
        last = Some(p.id);
        saver.save(&dir, &store_of(vec![p])).unwrap();
    }
    let u = ix.pump();
    assert!(u.pages_indexed >= 1);
    let hits = ix.index().search("unique299", 5);
    assert_eq!(hits.len(), 1, "the newest state is in the index");
    assert_eq!(hits[0].page, last.unwrap());
    assert!(ix.index().search("unique0", 5).is_empty(), "pages that no longer exist are not");
}

#[test]
fn many_pages_stay_fast_to_search() {
    let mut ix = SearchIndex::new();
    for i in 0..400 {
        let words: Vec<String> = (0..60).map(|j| format!("w{}x{}", i % 50, j)).collect();
        ix.index_page(&page(&format!("Page {i}"), &[&words.join(" "), "shared lecture content about transforms"]));
    }
    let t = std::time::Instant::now();
    for _ in 0..50 {
        assert_eq!(ix.search("transforms", 10).len(), 10);
        assert!(!ix.search("w7x", 10).is_empty());
    }
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}
