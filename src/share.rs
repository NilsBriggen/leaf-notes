//! Share into Leaf Notes: what arrives from another app (a link, some text, a picture, a file), where it may go
//! (notebook, section, page or a new page) and what it becomes on the page.
//!
//! Everything here is plain data and plain functions, so it is tested on every platform. The Android glue that
//! collects the intents is `droid.rs`; the dialog is `chrome/share.rs`; putting the items on the page is
//! `app/share.rs`.
// Only Android hands the app something shared; the logic is compiled and tested everywhere.
#![cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
use crate::model::{PageKind, Section, Store};
use crate::Ins;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The longest address that becomes a link block.
const MAX_URL: usize = 2048;
/// The longest link title kept (characters).
const MAX_TITLE: usize = 200;
/// The most text read from a shared text file (bytes).
const MAX_TEXT: u64 = 1 << 20;

/// One thing that was shared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    /// A web address, with the page title if the other app sent one.
    Link { url: String, title: String },
    /// Plain text that is not a link (becomes Markdown blocks).
    Text(String),
    /// A picture: `path` is the copy the app made, `name` the name it had.
    Image { path: PathBuf, name: String },
    /// Any other file; `how` says whether it is printed onto the page, or attached.
    File {
        path: PathBuf,
        name: String,
        how: Ins,
    },
}

impl Item {
    /// The temporary copy this item owns (None for links and text).
    fn temp_file(&self) -> Option<&Path> {
        match self {
            Item::Image { path, .. } | Item::File { path, .. } => Some(path),
            _ => None,
        }
    }

    /// What the dialog shows for it: an icon and one line.
    pub(crate) fn preview(&self) -> (&'static str, String) {
        match self {
            Item::Link { url, title } => (
                "🔗",
                if title.is_empty() {
                    url.clone()
                } else {
                    title.clone()
                },
            ),
            Item::Text(t) => ("¶", first_line(t, 80)),
            Item::Image { name, .. } => ("🖼", name.clone()),
            Item::File {
                name,
                how: Ins::Printout,
                ..
            } => ("🖨", name.clone()),
            Item::File { name, .. } => ("📎", name.clone()),
        }
    }
}

/// Where a share goes: a notebook and a section (by id, so a sync or a delete while the dialog is open can't
/// point it at the wrong thing), and a page in it, or `None` for a new page at the end of the section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Dest {
    pub nb: u64,
    pub sec: u64,
    pub page: Option<u64>,
}

/// What the share dialog is deciding: what arrived, where it goes, and what a new page is called.
/// Whatever it holds as temporary files goes with it: confirming copies them into the notes first, cancelling
/// (or Back, or Esc) leaves nothing behind.
#[derive(Debug)]
pub(crate) struct ShareDraft {
    pub items: Vec<Item>,
    pub dest: Option<Dest>,
    /// The title a new page gets.
    pub title: String,
    /// The person typed in the title field (a second share arriving later no longer overwrites it).
    pub title_edited: bool,
}

impl ShareDraft {
    pub(crate) fn new(items: Vec<Item>, dest: Option<Dest>) -> ShareDraft {
        let title = page_title(&items);
        ShareDraft {
            items,
            dest,
            title,
            title_edited: false,
        }
    }

    /// More arrived while the dialog is open (several pictures come one after the other).
    pub(crate) fn add(&mut self, more: Vec<Item>) {
        self.items.extend(more);
        if !self.title_edited {
            self.title = page_title(&self.items);
        }
    }

    /// The items go (the temporary copies were taken into the notes already, or are not wanted).
    pub(crate) fn take_items(&mut self) -> Vec<Item> {
        std::mem::take(&mut self.items)
    }
}

impl Drop for ShareDraft {
    fn drop(&mut self) {
        for it in &self.items {
            if let Some(p) = it.temp_file() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

// ---------- reading what arrived ----------

/// Control characters out, runs of white space into one space, at most [`MAX_TITLE`] characters.
fn clean_title(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= MAX_TITLE {
        one
    } else {
        one.chars().take(MAX_TITLE - 1).collect::<String>() + "…"
    }
}

/// `s` without the separators people put between a title and an address ("Title – https://…", "“Title”: …").
fn trim_separators(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || "-–—|:·•\"'“”„‘’«»".contains(c))
}

/// The first line of `s`, at most `max` characters.
fn first_line(s: &str, max: usize) -> String {
    let l = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if l.chars().count() <= max {
        l.to_string()
    } else {
        l.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
    }
}

/// `tok` as a web address, or None. Only http and https become links: a `javascript:`, `file:` or `intent:` address
/// from another app must never be something the page opens with a tap.
fn web_url(tok: &str) -> Option<String> {
    let t = tok
        .trim()
        .trim_start_matches(['(', '['])
        .trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'' || c == '“' || c == '”');
    // a sentence's full stop, comma or closing bracket after an address is not part of it
    let mut t = t.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    while t.ends_with(')') && t.matches(')').count() > t.matches('(').count() {
        t = t[..t.len() - 1].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    }
    let lower = t.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    if t.len() > MAX_URL || t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    // something that can be a host comes next (not "https://" alone, not "https:///x")
    if !rest.chars().next().is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    Some(t.to_string())
}

/// What a shared piece of text is: one address with its title, several addresses, or plain text.
/// `subject` is what the other app called it (Chrome: the page title; the text is the address).
pub(crate) fn parse_text(subject: &str, text: &str) -> Vec<Item> {
    let subject = clean_title(subject);
    let text = text.trim();
    if text.is_empty() {
        return if subject.is_empty() {
            vec![]
        } else {
            vec![Item::Text(subject)]
        };
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    // every line is an address: one link each (the title only fits a single one)
    let urls: Vec<Option<String>> = lines.iter().map(|l| web_url(l)).collect();
    if urls.iter().all(Option::is_some) {
        let one = urls.len() == 1;
        return urls
            .into_iter()
            .flatten()
            .map(|url| {
                let title = if one && subject != url {
                    subject.clone()
                } else {
                    String::new()
                };
                Item::Link { url, title }
            })
            .collect();
    }

    // a title and one address ("Title\nhttps://…", "Title - https://…")
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let found: Vec<usize> = (0..tokens.len())
        .filter(|&i| web_url(tokens[i]).is_some())
        .collect();
    if let [at] = found[..] {
        let url = web_url(tokens[at]).unwrap_or_default();
        let rest = tokens
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, t)| *t)
            .collect::<Vec<_>>()
            .join(" ");
        let rest = clean_title(trim_separators(&rest));
        if lines.len() <= 2
            && rest.chars().count() <= MAX_TITLE
            && text.len() <= MAX_TITLE + MAX_URL + 16
        {
            let title = if !subject.is_empty() && web_url(&subject).is_none() {
                subject
            } else {
                rest
            };
            return vec![Item::Link { url, title }];
        }
    }
    vec![Item::Text(text.to_string())]
}

/// The text file the Android side writes for a shared text: the subject on the first line (may be empty), the text after it.
pub(crate) fn parse_text_file(content: &str) -> Vec<Item> {
    let (subject, text) = content.split_once('\n').unwrap_or(("", content));
    parse_text(subject, text)
}

/// Read a shared text file (at most 1 MB of it).
pub(crate) fn read_text_file(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = vec![];
    std::fs::File::open(path)
        .ok()?
        .take(MAX_TEXT)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// A shared file by what it is: pictures become image blocks, PDFs are printed onto the page, Markdown and text are
/// read onto it, everything else is attached.
pub(crate) fn classify_file(name: &str, path: &Path) -> Item {
    let ext = path
        .extension()
        .or_else(|| Path::new(name).extension())
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let (path, name) = (path.to_path_buf(), name.to_string());
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" => Item::Image { path, name },
        "pdf" | "md" | "markdown" | "txt" => Item::File {
            path,
            name,
            how: Ins::Printout,
        },
        _ => Item::File {
            path,
            name,
            how: Ins::Attach,
        },
    }
}

/// What the Android side hands over as `(kind, name, path)`: a file shared into the app (0), or shared text (9, 10).
/// Other kinds are not shares (the file picker, backups).
pub(crate) fn from_incoming(kind: i32, name: &str, path: &Path) -> Vec<Item> {
    match kind {
        0 => vec![classify_file(name, path)],
        // 9: text without a subject (older), 10: subject, newline, text. The temporary file is read and deleted here.
        9 | 10 => {
            let items = read_text_file(path)
                .map(|t| {
                    if kind == 9 {
                        parse_text("", &t)
                    } else {
                        parse_text_file(&t)
                    }
                })
                .unwrap_or_default();
            let _ = std::fs::remove_file(path);
            items
        }
        _ => vec![],
    }
}

/// The address's host, for naming a page after a link that came without a title.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .trim_start_matches("www.")
}

/// What a new page made from these items is called: the link's title (or its host), the first line of the text.
pub(crate) fn page_title(items: &[Item]) -> String {
    for it in items {
        match it {
            Item::Link { url, title } => {
                return clean_title(if title.is_empty() { host(url) } else { title })
            }
            Item::Text(t) => return clean_title(&first_line(t, 60)),
            _ => {}
        }
    }
    String::new()
}

// ---------- where it may go ----------

/// Notes can be written into this section (a locked section that is closed can't).
pub(crate) fn writable(sec: &Section) -> bool {
    !sec.sealed()
}

/// The pages of a section a share may land on: note pages (not flashcard decks, not locked placeholders).
pub(crate) fn target_pages(sec: &Section) -> impl Iterator<Item = (usize, &crate::model::Page)> {
    sec.pages
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PageKind::Notes)
}

/// `(notebook, section, page)` indices of where `d` points, if it still exists and can be written to.
pub(crate) fn locate(store: &Store, d: Dest) -> Option<(usize, usize, Option<usize>)> {
    let nb = store.notebooks.iter().position(|n| n.id == d.nb)?;
    let sec = store.notebooks[nb]
        .sections
        .iter()
        .position(|s| s.id == d.sec)?;
    let s = &store.notebooks[nb].sections[sec];
    if !writable(s) {
        return None;
    }
    match d.page {
        None => Some((nb, sec, None)),
        Some(id) => target_pages(s)
            .find(|(_, p)| p.id == id)
            .map(|(i, _)| (nb, sec, Some(i))),
    }
}

/// The first place a share can go in `store`: a new page in the first notebook with a section that is not locked.
fn first_writable(store: &Store) -> Option<Dest> {
    store.notebooks.iter().find_map(|n| {
        n.sections.iter().find(|s| writable(s)).map(|s| Dest {
            nb: n.id,
            sec: s.id,
            page: None,
        })
    })
}

/// Where the dialog starts: the last place a share went, as far as it still exists (a page that is gone becomes a
/// new page in its section, a section that is gone the first one of its notebook), else the page that is open,
/// else the first section that can be written to. None when nothing can (every section is locked).
pub(crate) fn resolve(store: &Store, last: Option<Dest>, open: Dest) -> Option<Dest> {
    if let Some(d) = last {
        if locate(store, d).is_some() {
            return Some(d);
        }
        let as_section = Dest { page: None, ..d };
        if locate(store, as_section).is_some() {
            return Some(as_section);
        }
        if let Some(n) = store.notebooks.iter().find(|n| n.id == d.nb) {
            if let Some(s) = n.sections.iter().find(|s| writable(s)) {
                return Some(Dest {
                    nb: n.id,
                    sec: s.id,
                    page: None,
                });
            }
        }
    }
    if locate(store, open).is_some() {
        return Some(open);
    }
    // the open page is a deck or a locked one: a new page in its section
    let open_section = Dest { page: None, ..open };
    if locate(store, open_section).is_some() {
        return Some(open_section);
    }
    first_writable(store)
}

/// A new page at the end of the section `d` points at, titled `title`: its `(notebook, section, page)` indices.
/// A page that already exists is not touched.
pub(crate) fn add_page(
    store: &mut Store,
    d: Dest,
    title: &str,
    paper: crate::model::Paper,
) -> Option<(usize, usize, usize)> {
    let (nb, sec, page) = locate(store, d)?;
    if let Some(pg) = page {
        return Some((nb, sec, pg));
    }
    let pages = &mut store.notebooks[nb].sections[sec].pages;
    pages.push(crate::model::Page {
        paper,
        ..crate::model::Page::new(title)
    });
    Some((nb, sec, pages.len() - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Notebook, Page, Paper};

    fn link(url: &str, title: &str) -> Item {
        Item::Link {
            url: url.into(),
            title: title.into(),
        }
    }

    #[test]
    fn chrome_sends_the_address_as_text_and_the_page_title_as_subject() {
        assert_eq!(
            parse_text(
                "Vec in std::vec - Rust",
                "https://doc.rust-lang.org/std/vec/struct.Vec.html"
            ),
            vec![link(
                "https://doc.rust-lang.org/std/vec/struct.Vec.html",
                "Vec in std::vec - Rust"
            )]
        );
    }

    #[test]
    fn a_bare_address_is_a_link_without_a_title() {
        assert_eq!(
            parse_text("", "  https://example.com/a?b=1#c \n"),
            vec![link("https://example.com/a?b=1#c", "")]
        );
        // a subject that is only the address again is no title
        assert_eq!(
            parse_text("https://example.com", "https://example.com"),
            vec![link("https://example.com", "")]
        );
    }

    #[test]
    fn title_and_address_in_one_text_split_into_a_title_and_a_link() {
        assert_eq!(
            parse_text("", "Rust docs\nhttps://doc.rust-lang.org/"),
            vec![link("https://doc.rust-lang.org/", "Rust docs")]
        );
        assert_eq!(
            parse_text("", "“The book” – https://doc.rust-lang.org/book/"),
            vec![link("https://doc.rust-lang.org/book/", "The book")]
        );
        assert_eq!(
            parse_text("", "https://example.com/x Read this"),
            vec![link("https://example.com/x", "Read this")]
        );
        // the subject wins over the words around the address
        assert_eq!(
            parse_text("Real title", "Look!\nhttps://example.com/x"),
            vec![link("https://example.com/x", "Real title")]
        );
    }

    #[test]
    fn a_full_stop_or_bracket_after_the_address_is_not_part_of_it() {
        assert_eq!(
            parse_text("", "see https://example.com/a."),
            vec![link("https://example.com/a", "see")]
        );
        assert_eq!(
            parse_text("", "(https://example.com/a)"),
            vec![link("https://example.com/a", "")]
        );
        assert_eq!(
            parse_text("", "https://en.wikipedia.org/wiki/Rust_(language)"),
            vec![link("https://en.wikipedia.org/wiki/Rust_(language)", "")]
        );
    }

    #[test]
    fn a_list_of_addresses_is_one_link_each_and_text_with_a_link_in_it_stays_text() {
        assert_eq!(
            parse_text("Reading list", "https://a.example/\nhttps://b.example/"),
            vec![
                link("https://a.example/", ""),
                link("https://b.example/", "")
            ]
        );
        let long = "First line of notes\nsecond line\nthird line with https://a.example/ inside";
        assert_eq!(parse_text("", long), vec![Item::Text(long.into())]);
        let two = "https://a.example/ and https://b.example/ are both good";
        assert_eq!(parse_text("", two), vec![Item::Text(two.into())]);
        assert_eq!(
            parse_text("", "just some words"),
            vec![Item::Text("just some words".into())]
        );
    }

    #[test]
    fn only_web_addresses_become_links() {
        for bad in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "intent://x#Intent;scheme=http;end",
            "mailto:a@b.c",
            "https://",
            "https:///x",
            "ftp://x.example/",
        ] {
            assert!(
                !parse_text("", bad)
                    .iter()
                    .any(|i| matches!(i, Item::Link { .. })),
                "{bad} must not be a link: {:?}",
                parse_text("", bad)
            );
        }
        let huge = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert_eq!(
            parse_text("", &huge),
            vec![Item::Text(huge.clone())],
            "a megabyte-style address is text, not a link"
        );
        assert!(matches!(
            parse_text("", "HTTPS://EXAMPLE.COM/A").as_slice(),
            [Item::Link { .. }]
        ));
    }

    #[test]
    fn titles_are_one_clean_line() {
        let it = parse_text("  Two\n lines\t and \u{7} a bell ", "https://example.com/");
        assert_eq!(
            it,
            vec![link("https://example.com/", "Two lines and a bell")]
        );
        let long = "x".repeat(500);
        match &parse_text(&long, "https://example.com/")[..] {
            [Item::Link { title, .. }] => assert_eq!(title.chars().count(), MAX_TITLE),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn nothing_shared_is_nothing_and_a_lone_subject_is_text() {
        assert!(parse_text("", "  \n ").is_empty());
        assert_eq!(
            parse_text("Only a subject", ""),
            vec![Item::Text("Only a subject".into())]
        );
    }

    #[test]
    fn the_text_file_has_the_subject_on_its_first_line() {
        assert_eq!(
            parse_text_file("The title\nhttps://example.com/"),
            vec![link("https://example.com/", "The title")]
        );
        assert_eq!(
            parse_text_file("\nhttps://example.com/"),
            vec![link("https://example.com/", "")]
        );
        assert_eq!(
            parse_text_file("no newline at all"),
            vec![Item::Text("no newline at all".into())]
        );
    }

    #[test]
    fn files_are_sorted_by_what_they_are() {
        let p = |n: &str| PathBuf::from(format!("/cache/incoming/1-{n}"));
        assert!(matches!(
            classify_file("a.png", &p("a.png")),
            Item::Image { .. }
        ));
        assert!(matches!(
            classify_file("a.JPG", &p("a.JPG")),
            Item::Image { .. }
        ));
        assert!(matches!(
            classify_file("a.pdf", &p("a.pdf")),
            Item::File {
                how: Ins::Printout,
                ..
            }
        ));
        assert!(matches!(
            classify_file("a.md", &p("a.md")),
            Item::File {
                how: Ins::Printout,
                ..
            }
        ));
        assert!(matches!(
            classify_file("a.zip", &p("a.zip")),
            Item::File {
                how: Ins::Attach,
                ..
            }
        ));
        assert!(matches!(
            classify_file("noext", &p("noext")),
            Item::File {
                how: Ins::Attach,
                ..
            }
        ));
    }

    #[test]
    fn incoming_text_files_are_read_and_removed_and_other_kinds_are_not_shares() {
        let dir = std::env::temp_dir().join(format!("ln-share-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("1-shared.txt");
        std::fs::write(&f, "Title\nhttps://example.com/").unwrap();
        assert_eq!(
            from_incoming(10, "shared.txt", &f),
            vec![link("https://example.com/", "Title")]
        );
        assert!(!f.exists(), "the temporary copy is gone once read");
        std::fs::write(&f, "https://example.com/").unwrap();
        assert_eq!(
            from_incoming(9, "shared.txt", &f),
            vec![link("https://example.com/", "")]
        );
        std::fs::write(&f, "x").unwrap();
        assert!(
            from_incoming(1, "p.png", &f).is_empty() && f.exists(),
            "a file the picker returned is not a share and is left alone"
        );
        assert!(from_incoming(10, "missing", &dir.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_page_is_named_after_what_was_shared() {
        assert_eq!(
            page_title(&[link("https://www.example.com/a", "A title")]),
            "A title"
        );
        assert_eq!(
            page_title(&[link("https://www.example.com/a?b", "")]),
            "example.com"
        );
        assert_eq!(
            page_title(&[Item::Text("\n first words \nmore".into())]),
            "first words"
        );
        assert_eq!(
            page_title(&[Item::Image {
                path: "/x.png".into(),
                name: "x.png".into()
            }]),
            ""
        );
    }

    /// Two notebooks; the second has a locked section.
    fn store() -> Store {
        let mut s = Store {
            notebooks: vec![],
            trash: vec![],
            study: Default::default(),
        };
        let page = |t: &str| Page::new(t);
        let sec = |id: u64, name: &str, pages: Vec<Page>| Section {
            id,
            name: name.into(),
            color: [0; 3],
            pages,
            lock: None,
            locked_files: vec![],
        };
        s.notebooks = vec![
            Notebook {
                id: 1,
                name: "School".into(),
                color: [0; 3],
                sections: vec![
                    sec(10, "Maths", vec![page("Algebra"), page("Sets")]),
                    sec(11, "Physics", vec![page("Optics")]),
                ],
            },
            Notebook {
                id: 2,
                name: "Private".into(),
                color: [0; 3],
                sections: vec![sec(20, "Diary", vec![page("Today")])],
            },
        ];
        s.notebooks[1].sections[0].lock = Some(crate::model::Lock {
            v: 1,
            salt: String::new(),
            nonce: String::new(),
            data: String::new(),
            kdf: None,
        });
        s.notebooks[1].sections[0].pages[0].kind = PageKind::Locked;
        s.notebooks[0].sections[1].pages.push(Page {
            kind: PageKind::Deck,
            ..Page::new("Cards")
        });
        s
    }

    fn id_of(s: &Store, nb: usize, sec: usize, pg: usize) -> u64 {
        s.notebooks[nb].sections[sec].pages[pg].id
    }

    #[test]
    fn the_last_destination_is_preselected_while_it_exists() {
        let s = store();
        let open = Dest {
            nb: 1,
            sec: 10,
            page: Some(id_of(&s, 0, 0, 0)),
        };
        let last = Dest {
            nb: 1,
            sec: 11,
            page: Some(id_of(&s, 0, 1, 0)),
        };
        assert_eq!(resolve(&s, Some(last), open), Some(last));
        let new_page = Dest {
            nb: 1,
            sec: 11,
            page: None,
        };
        assert_eq!(
            resolve(&s, Some(new_page), open),
            Some(new_page),
            "\"new page here\" is remembered as such"
        );
        assert_eq!(
            resolve(&s, None, open),
            Some(open),
            "the first time: the page that is open"
        );
    }

    #[test]
    fn a_destination_that_is_gone_falls_back_one_step_at_a_time() {
        let s = store();
        let open = Dest {
            nb: 1,
            sec: 10,
            page: Some(id_of(&s, 0, 0, 1)),
        };
        // the page was deleted: a new page in the same section
        assert_eq!(
            resolve(
                &s,
                Some(Dest {
                    nb: 1,
                    sec: 11,
                    page: Some(99)
                }),
                open
            ),
            Some(Dest {
                nb: 1,
                sec: 11,
                page: None
            })
        );
        // the section was deleted: the notebook's first writable section
        assert_eq!(
            resolve(
                &s,
                Some(Dest {
                    nb: 1,
                    sec: 99,
                    page: Some(99)
                }),
                open
            ),
            Some(Dest {
                nb: 1,
                sec: 10,
                page: None
            })
        );
        // the notebook was deleted: the open page
        assert_eq!(
            resolve(
                &s,
                Some(Dest {
                    nb: 99,
                    sec: 10,
                    page: None
                }),
                open
            ),
            Some(open)
        );
        // a page of a deck is no target either
        let deck = id_of(&s, 0, 1, 1);
        assert_eq!(
            resolve(
                &s,
                Some(Dest {
                    nb: 1,
                    sec: 11,
                    page: Some(deck)
                }),
                open
            ),
            Some(Dest {
                nb: 1,
                sec: 11,
                page: None
            })
        );
    }

    #[test]
    fn a_closed_locked_section_is_never_a_destination() {
        let s = store();
        let locked = Dest {
            nb: 2,
            sec: 20,
            page: None,
        };
        let open = Dest {
            nb: 1,
            sec: 10,
            page: None,
        };
        assert_eq!(locate(&s, locked), None);
        assert_eq!(resolve(&s, Some(locked), open), Some(open));
        // the locked section is all there is
        let mut only = s.clone();
        only.notebooks.remove(0);
        assert_eq!(resolve(&only, Some(locked), locked), None);
    }

    #[test]
    fn locating_gives_the_indices_a_page_has_now() {
        let mut s = store();
        let want = Dest {
            nb: 1,
            sec: 10,
            page: Some(id_of(&s, 0, 0, 1)),
        };
        assert_eq!(locate(&s, want), Some((0, 0, Some(1))));
        s.notebooks[0].sections[0].pages.remove(0); // a sync or a delete moved it
        assert_eq!(locate(&s, want), Some((0, 0, Some(0))));
    }

    #[test]
    fn a_new_page_goes_to_the_end_of_the_section_and_an_existing_one_is_left_alone() {
        let mut s = store();
        let d = Dest {
            nb: 1,
            sec: 10,
            page: None,
        };
        let at = add_page(&mut s, d, "From Chrome", Paper::Dots);
        assert_eq!(at, Some((0, 0, 2)));
        let p = &s.notebooks[0].sections[0].pages[2];
        assert_eq!(
            (
                p.title.as_str(),
                p.level,
                p.blocks.len(),
                p.paper == Paper::Dots
            ),
            ("From Chrome", 0, 0, true)
        );
        let existing = Dest {
            nb: 1,
            sec: 10,
            page: Some(id_of(&s, 0, 0, 0)),
        };
        assert_eq!(
            add_page(&mut s, existing, "ignored", Paper::Plain),
            Some((0, 0, 0))
        );
        assert_eq!(s.notebooks[0].sections[0].pages.len(), 3);
        assert_eq!(
            add_page(
                &mut s,
                Dest {
                    nb: 2,
                    sec: 20,
                    page: None
                },
                "no",
                Paper::Plain
            ),
            None,
            "not into a closed locked section"
        );
    }

    #[test]
    fn leaving_the_dialog_removes_the_temporary_copies() {
        let dir = std::env::temp_dir().join(format!("ln-share-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.png"), dir.join("b.pdf"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "x").unwrap();
        let d = ShareDraft::new(
            vec![
                classify_file("a.png", &a),
                classify_file("b.pdf", &b),
                link("https://example.com/", ""),
            ],
            None,
        );
        assert!(a.exists() && b.exists());
        drop(d);
        assert!(
            !a.exists() && !b.exists(),
            "cancel leaves nothing in the cache"
        );
        // items that were taken (and copied into the notes) are not deleted a second time under someone else
        std::fs::write(&a, "x").unwrap();
        let mut d = ShareDraft::new(vec![classify_file("a.png", &a)], None);
        let taken = d.take_items();
        drop(d);
        assert!(a.exists() && taken.len() == 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_share_joins_the_open_dialog_and_keeps_a_typed_title() {
        let mut d = ShareDraft::new(vec![link("https://example.com/", "First")], None);
        assert_eq!(d.title, "First");
        d.add(vec![link("https://b.example/", "Second")]);
        assert_eq!((d.items.len(), d.title.as_str()), (2, "First"));
        d.title = "Mine".into();
        d.title_edited = true;
        d.add(vec![Item::Text("third".into())]);
        assert_eq!((d.items.len(), d.title.as_str()), (3, "Mine"));
    }
}
