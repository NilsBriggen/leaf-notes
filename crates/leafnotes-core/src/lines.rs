//! Markdown-ish line prefixes (headings, bullets, check boxes) shared by the editor and the page index.

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum LineKind {
    Heading(u8),
    Bullet,
    Number,
    Check(bool),
    Quote,
    Plain,
}

/// Returns the kind of line and the byte length of its prefix (including leading spaces).
pub fn classify(line: &str) -> (LineKind, usize) {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    for (p, k) in [
        ("### ", LineKind::Heading(3)),
        ("## ", LineKind::Heading(2)),
        ("# ", LineKind::Heading(1)),
        ("- [ ] ", LineKind::Check(false)),
        ("- [x] ", LineKind::Check(true)),
        ("- [X] ", LineKind::Check(true)),
        ("[ ] ", LineKind::Check(false)),
        ("[x] ", LineKind::Check(true)),
        ("[X] ", LineKind::Check(true)),
        ("- ", LineKind::Bullet),
        ("* ", LineKind::Bullet),
        ("• ", LineKind::Bullet),
        ("> ", LineKind::Quote),
    ] {
        if t.starts_with(p) {
            return (k, lead + p.len());
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && t[digits..].starts_with(". ") {
        return (LineKind::Number, lead + digits + 2);
    }
    (LineKind::Plain, 0)
}
