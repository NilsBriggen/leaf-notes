//! Export flashcards to Anki: an `.apkg` file (a zip holding `collection.anki2`, an SQLite database in Anki's
//! schema 11, plus the media files and the `media` map naming them). Anki 2.1 and AnkiDroid import it, keeping
//! the pictures (`<img src="…">`) and the sound (`[sound:…]`) of every card, and the scheduling state when a
//! card has one. Nothing leaves the device: the file is written where the person chooses.

use crate::model::CardState;
use std::io::Write;
use std::path::Path;

/// One card to export. `front`/`back` are HTML (escape text with [`html`]); `key` is stable across exports so a
/// second import updates the notes instead of adding them twice.
#[derive(Clone, Debug, PartialEq)]
pub struct AnkiCard {
    pub key: String,
    pub front: String,
    pub back: String,
    pub state: Option<CardState>,
}

/// A file the cards refer to by `name`.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Text made safe for an Anki field (line breaks kept), with `$maths$` and `$$maths$$` turned into the MathJax
/// delimiters Anki renders (`\(…\)` and `\[…\]`).
pub fn html(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    let mut open: Option<bool> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' => {
                let display = chars.peek() == Some(&'$');
                if display {
                    chars.next();
                }
                match open {
                    None => {
                        s.push_str(if display { "\\[" } else { "\\(" });
                        open = Some(display);
                    }
                    Some(d) => {
                        s.push_str(if d { "\\]" } else { "\\)" });
                        open = None;
                    }
                }
            }
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\n' => s.push_str("<br>"),
            c => s.push(c),
        }
    }
    // an unpaired `$` was a dollar sign after all
    if let Some(d) = open {
        let mark = if d { "\\[" } else { "\\(" };
        if let Some(at) = s.rfind(mark) {
            s.replace_range(at..at + mark.len(), if d { "$$" } else { "$" });
        }
    }
    s
}

/// The field markup of a picture.
pub fn img_tag(name: &str) -> String {
    format!("<img src=\"{}\">", html(name))
}

/// The field markup of a sound.
pub fn sound_tag(name: &str) -> String {
    format!("[sound:{name}]")
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, x| (h ^ x as u64).wrapping_mul(0x100000001b3))
}

/// SHA-1, for the checksum Anki keeps of each note's first field (it finds duplicates with it).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

/// A field as Anki compares it (its `strip_html_preserving_media_filenames`): a picture becomes ` name `, other
/// markup goes, and the entities [`html`] writes are read back. Two cards that differ only by their ink picture
/// therefore differ here too.
fn plain(field: &str) -> String {
    let mut out = String::new();
    let mut rest = field;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at..];
        let end = tag.find('>').map_or(tag.len(), |e| e + 1);
        if tag.get(..4).is_some_and(|t| t.eq_ignore_ascii_case("<img")) {
            if let Some(src) = tag[..end].split("src=\"").nth(1).and_then(|s| s.split('"').next()) {
                out.push(' ');
                out.push_str(src);
                out.push(' ');
            }
        }
        rest = &tag[end..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&nbsp;", " ").replace("&amp;", "&")
}

/// Anki's note checksum: the first 8 hex digits of the SHA-1 of the first field as Anki compares it ([`plain`]).
fn csum(field: &str) -> i64 {
    let d = sha1(plain(field).as_bytes());
    u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as i64
}

const SCHEMA: &str = "
CREATE TABLE col (id integer primary key, crt integer not null, mod integer not null, scm integer not null, ver integer not null,
  dty integer not null, usn integer not null, ls integer not null, conf text not null, models text not null, decks text not null,
  dconf text not null, tags text not null);
CREATE TABLE notes (id integer primary key, guid text not null, mid integer not null, mod integer not null, usn integer not null,
  tags text not null, flds text not null, sfld integer not null, csum integer not null, flags integer not null, data text not null);
CREATE TABLE cards (id integer primary key, nid integer not null, did integer not null, ord integer not null, mod integer not null,
  usn integer not null, type integer not null, queue integer not null, due integer not null, ivl integer not null,
  factor integer not null, reps integer not null, lapses integer not null, left integer not null, odue integer not null,
  odid integer not null, flags integer not null, data text not null);
CREATE TABLE revlog (id integer primary key, cid integer not null, usn integer not null, ease integer not null,
  ivl integer not null, lastIvl integer not null, factor integer not null, time integer not null, type integer not null);
CREATE TABLE graves (usn integer not null, oid integer not null, type integer not null);
CREATE INDEX ix_notes_usn on notes (usn);
CREATE INDEX ix_cards_usn on cards (usn);
CREATE INDEX ix_revlog_usn on revlog (usn);
CREATE INDEX ix_cards_nid on cards (nid);
CREATE INDEX ix_cards_sched on cards (did, queue, due);
CREATE INDEX ix_revlog_cid on revlog (cid);
CREATE INDEX ix_notes_csum on notes (csum);
";

/// The model (note type) every exported card uses: Front and Back, one card each.
const MODEL_ID: i64 = 1_734_000_000_001;
const CSS: &str = ".card { font-family: -apple-system, 'Segoe UI', Roboto, sans-serif; font-size: 20px; text-align: left; color: #1e293b; background: #ffffff; line-height: 1.5; }\nimg { max-width: 100%; border-radius: 8px; }\n.nightMode.card { color: #e2e8f0; background: #18201c; }";

/// The deck's id, the same for the same name on every export (so a second import lands in the same deck).
pub fn deck_id(name: &str) -> i64 {
    1_000_000_000_000 + (fnv(name) % 900_000_000_000) as i64
}

fn collection(db: &rusqlite::Connection, deck: &str, cards: &[AnkiCard], now: u64) -> Result<(), String> {
    let e = |x: rusqlite::Error| x.to_string();
    db.execute_batch(SCHEMA).map_err(e)?;
    let now_s = now as i64;
    let now_ms = now_s * 1000;
    // the collection was "created" at the start of today: card due days count from here
    let crt = now_s - now_s.rem_euclid(86_400);
    let did = deck_id(deck);
    let models = serde_json::json!({ MODEL_ID.to_string(): {
        "id": MODEL_ID, "name": "Leaf Notes (front/back)", "type": 0, "mod": now_s, "usn": -1, "sortf": 0, "did": did,
        "tmpls": [{ "name": "Card 1", "ord": 0, "qfmt": "{{Front}}", "afmt": "{{FrontSide}}<hr id=answer>{{Back}}",
                    "did": null, "bqfmt": "", "bafmt": "" }],
        "flds": [
            { "name": "Front", "ord": 0, "sticky": false, "rtl": false, "font": "Arial", "size": 20, "media": [] },
            { "name": "Back", "ord": 1, "sticky": false, "rtl": false, "font": "Arial", "size": 20, "media": [] }
        ],
        "css": CSS,
        "latexPre": "\\documentclass[12pt]{article}\n\\special{papersize=3in,5in}\n\\usepackage[utf8]{inputenc}\n\\usepackage{amssymb,amsmath}\n\\pagestyle{empty}\n\\setlength{\\parindent}{0in}\n\\begin{document}\n",
        "latexPost": "\\end{document}", "latexsvg": false, "req": [[0, "any", [0]]], "tags": [], "vers": []
    }});
    let deck_obj = |id: i64, name: &str| {
        serde_json::json!({ "id": id, "name": name, "mod": now_s, "usn": -1, "lrnToday": [0, 0], "revToday": [0, 0],
            "newToday": [0, 0], "timeToday": [0, 0], "collapsed": false, "browserCollapsed": false, "desc": "", "dyn": 0,
            "conf": 1, "extendNew": 10, "extendRev": 50 })
    };
    let decks = serde_json::json!({ "1": deck_obj(1, "Default"), did.to_string(): deck_obj(did, deck) });
    let dconf = serde_json::json!({ "1": {
        "id": 1, "name": "Default", "mod": 0, "usn": 0, "maxTaken": 60, "autoplay": true, "timer": 0, "replayq": true, "dyn": false,
        "new": { "delays": [1, 10], "ints": [1, 4, 7], "initialFactor": 2500, "order": 1, "perDay": 20, "bury": false, "separate": true },
        "rev": { "perDay": 200, "ease4": 1.3, "fuzz": 0.05, "ivlFct": 1, "maxIvl": 36500, "bury": false, "minSpace": 1 },
        "lapse": { "delays": [10], "mult": 0, "minInt": 1, "leechFails": 8, "leechAction": 0 }
    }});
    let conf = serde_json::json!({ "nextPos": cards.len() + 1, "estTimes": true, "activeDecks": [did], "sortType": "noteFld",
        "timeLim": 0, "sortBackwards": false, "addToCur": true, "curDeck": did, "newBury": true, "newSpread": 0,
        "dueCounts": true, "curModel": MODEL_ID.to_string(), "collapseTime": 1200 });
    db.execute(
        "INSERT INTO col VALUES (1, ?1, ?2, ?2, 11, 0, 0, 0, ?3, ?4, ?5, ?6, '{}')",
        rusqlite::params![crt, now_ms, conf.to_string(), models.to_string(), decks.to_string(), dconf.to_string()],
    )
    .map_err(e)?;
    for (i, c) in cards.iter().enumerate() {
        let id = now_ms + i as i64;
        let flds = format!("{}\u{1f}{}", c.front, c.back);
        let guid = format!("ln{:016x}", fnv(&c.key));
        db.execute(
            "INSERT INTO notes VALUES (?1, ?2, ?3, ?4, -1, ' leafnotes ', ?5, ?6, ?7, 0, '')",
            rusqlite::params![id, guid, MODEL_ID, now_s, flds, plain(&c.front), csum(&c.front)],
        )
        .map_err(e)?;
        // reviewed in Leaf Notes: a review card due on the same day; otherwise a new card in this order
        let (kind, queue, due, ivl, factor, reps) = match c.state.filter(|s| s.reps > 0 || s.bx > 0) {
            Some(s) => {
                let ivl = if s.ivl > 0 { s.ivl as i64 } else { crate::model::STUDY_DAYS[(s.bx as usize).min(5)].max(1) as i64 };
                let due_day = ((s.due as i64 - crt).max(0)) / 86_400;
                (2, 2, due_day, ivl, (s.ease() * 1000.0).round() as i64, s.reps.max(s.bx as u32) as i64)
            }
            None => (0, 0, i as i64 + 1, 0, 0, 0),
        };
        db.execute(
            "INSERT INTO cards VALUES (?1, ?2, ?3, 0, ?4, -1, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0, 0, 0, 0, '')",
            rusqlite::params![id, id, did, now_s, kind, queue, due, ivl, factor, reps],
        )
        .map_err(e)?;
    }
    Ok(())
}

/// A zip of stored (uncompressed) entries: Anki and every unzip tool read it.
pub fn zip_stored(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = vec![];
    let mut central: Vec<u8> = vec![];
    let too_big = || "the export is too large for a zip file".to_string();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let crc = crc32fast::hash(data);
        let n = name.as_bytes();
        let nlen = u16::try_from(n.len()).map_err(|_| too_big())?;
        // local header: version 2.0, UTF-8 names (bit 11), stored, 1980-01-01 00:00
        let mut head = vec![];
        head.extend_from_slice(&0x04034b50u32.to_le_bytes());
        head.extend_from_slice(&20u16.to_le_bytes());
        head.extend_from_slice(&0x0800u16.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(&0x21u16.to_le_bytes());
        head.extend_from_slice(&crc.to_le_bytes());
        head.extend_from_slice(&size.to_le_bytes());
        head.extend_from_slice(&size.to_le_bytes());
        head.extend_from_slice(&nlen.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&head);
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&head[4..]);
        // comment length, disk, internal and external attributes, offset
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(n);
    }
    let count = u16::try_from(entries.len()).map_err(|_| too_big())?;
    let cd_at = u32::try_from(out.len()).map_err(|_| too_big())?;
    let cd_len = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// The `.apkg` bytes of a deck called `deck` (Anki's `::` makes subdecks).
pub fn apkg(deck: &str, cards: &[AnkiCard], media: &[Media], now: u64, scratch: &Path) -> Result<Vec<u8>, String> {
    // rusqlite writes a file: a private scratch file next to the export, removed again
    let db_path = scratch.join(format!(".leafnotes-anki-{}.anki2", crate::model::new_id()));
    let _ = std::fs::remove_file(&db_path);
    let built = (|| {
        let db = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
        collection(&db, deck, cards, now)?;
        db.close().map_err(|(_, e)| e.to_string())?;
        std::fs::read(&db_path).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_file(&db_path);
    let db = built?;
    let map: serde_json::Map<String, serde_json::Value> =
        media.iter().enumerate().map(|(i, m)| (i.to_string(), serde_json::Value::String(m.name.clone()))).collect();
    let map = serde_json::Value::Object(map).to_string();
    let names: Vec<String> = (0..media.len()).map(|i| i.to_string()).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![("collection.anki2", &db), ("media", map.as_bytes())];
    for (n, m) in names.iter().zip(media) {
        entries.push((n, &m.bytes));
    }
    zip_stored(&entries)
}

/// Write the `.apkg` to `path` (all or nothing). Returns how many cards it holds.
pub fn write_apkg(path: &Path, deck: &str, cards: &[AnkiCard], media: &[Media], now: u64) -> Result<usize, String> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let bytes = apkg(deck, cards, media, now, dir)?;
    let part = path.with_extension("apkg.part");
    let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    f.write_all(&bytes).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&part, path).map_err(|e| e.to_string())?;
    Ok(cards.len())
}

/// The entries of a zip of stored files (what [`zip_stored`] writes), for tests and checks.
pub fn unzip_stored(zip: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let rd16 = |at: usize| -> Result<usize, String> { zip.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or("short".to_string()) };
    let rd32 =
        |at: usize| -> Result<usize, String> { zip.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("short".to_string()) };
    let mut out = vec![];
    let mut at = 0;
    while rd32(at).ok() == Some(0x04034b50) {
        if rd16(at + 8)? != 0 {
            return Err("compressed entry".into());
        }
        let size = rd32(at + 18)?;
        let (nlen, xlen) = (rd16(at + 26)?, rd16(at + 28)?);
        let name = String::from_utf8_lossy(zip.get(at + 30..at + 30 + nlen).ok_or("short")?).to_string();
        let start = at + 30 + nlen + xlen;
        let data = zip.get(start..start + size).ok_or("short")?.to_vec();
        if crc32fast::hash(&data) as usize != rd32(at + 14)? {
            return Err(format!("{name}: bad checksum"));
        }
        out.push((name, data));
        at = start + size;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: &[u8]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_matches_the_standard_vectors() {
        assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(&sha1(&[b'a'; 1000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn a_field_is_escaped_and_the_checksum_ignores_markup() {
        assert_eq!(html("a < b & \"c\"\nd"), "a &lt; b &amp; &quot;c&quot;<br>d");
        assert_eq!(html("area $\\pi r^2$ and $$e^x$$"), "area \\(\\pi r^2\\) and \\[e^x\\]", "maths for Anki's MathJax");
        assert_eq!(html("costs $5"), "costs $5", "a lone dollar stays a dollar");
        assert_eq!(csum("<b>abc</b>"), csum("abc"));
        assert_eq!(csum("abc"), 0xa9993e36);
        // as Anki's strip_html_preserving_media_filenames: a picture counts by its file name
        assert_eq!(plain("Explain<br><img src=\"a.png\">"), "Explain a.png ");
        assert_ne!(csum("Explain<br><img src=\"a.png\">"), csum("Explain<br><img src=\"b.png\">"));
        assert_eq!(plain("a &lt; b &amp; &quot;c&quot;"), "a < b & \"c\"");
        assert_eq!(plain("<ü>x"), "x", "no panic on a non-ASCII tag");
    }

    #[test]
    fn cards_that_read_the_same_stay_two_notes_and_keep_their_guids() {
        let dir = std::env::temp_dir().join(format!("leafnotes-anki-twins-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let card = |key: &str| AnkiCard {
            key: key.into(),
            front: format!("Explain what you wrote here.<br>{}", img_tag(&format!("leafnotes-{key}-ink.png"))),
            back: "Your flagged note.".into(),
            state: None,
        };
        let cards = vec![card("qaaaaaaaaaaaaaaaa"), card("qbbbbbbbbbbbbbbbb")];
        let notes = |now: u64| -> Vec<(String, i64)> {
            let path = dir.join(format!("p{now}.apkg"));
            write_apkg(&path, "Leaf Notes::x", &cards, &[], now).expect("written");
            let entries = unzip_stored(&std::fs::read(&path).expect("read")).expect("zip");
            let db_file = dir.join(format!("c{now}.anki2"));
            std::fs::write(&db_file, &entries[0].1).expect("db");
            let db = rusqlite::Connection::open(&db_file).expect("sqlite");
            let v = db
                .prepare("SELECT guid, csum FROM notes ORDER BY id")
                .expect("q")
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .expect("rows")
                .flatten()
                .collect();
            v
        };
        let first = notes(1_800_000_000);
        assert_eq!(first.len(), 2);
        assert_ne!(first[0].0, first[1].0, "a GUID each");
        assert_ne!(first[0].1, first[1].1, "and not duplicates to Anki: the pictures differ");
        assert_eq!(notes(1_800_086_400), first, "a later export names the same notes");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_apkg_holds_an_anki_collection_with_the_cards_and_their_media() {
        let dir = std::env::temp_dir().join(format!("leafnotes-anki-{}", crate::model::new_id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let reviewed = CardState { bx: 2, due: 1_800_000_000 + 6 * 86_400, ef: 2.6, ivl: 6, reps: 2 };
        let cards = vec![
            AnkiCard {
                key: "q1".into(),
                front: format!("Explain this{}", img_tag("ink-1.png")),
                back: format!("Nyquist{}", sound_tag("clip-1.wav")),
                state: None,
            },
            AnkiCard { key: "q2".into(), front: "aliasing".into(), back: "frequencies folding over".into(), state: Some(reviewed) },
        ];
        let media = vec![Media { name: "ink-1.png".into(), bytes: vec![1, 2, 3] }, Media { name: "clip-1.wav".into(), bytes: vec![4; 40] }];
        let path = dir.join("Signals.apkg");
        assert_eq!(write_apkg(&path, "Leaf Notes::Signals", &cards, &media, 1_800_000_000).expect("written"), 2);
        let entries = unzip_stored(&std::fs::read(&path).expect("read")).expect("a zip");
        let names: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(names, ["collection.anki2", "media", "0", "1"]);
        let map: serde_json::Value = serde_json::from_slice(&entries[1].1).expect("json");
        assert_eq!(map, serde_json::json!({ "0": "ink-1.png", "1": "clip-1.wav" }));
        assert_eq!(entries[3].1, vec![4; 40]);
        let db_file = dir.join("c.anki2");
        std::fs::write(&db_file, &entries[0].1).expect("db");
        let db = rusqlite::Connection::open(&db_file).expect("sqlite");
        let ver: i64 = db.query_row("SELECT ver FROM col", [], |r| r.get(0)).expect("col");
        assert_eq!(ver, 11);
        let decks: String = db.query_row("SELECT decks FROM col", [], |r| r.get(0)).expect("decks");
        assert!(decks.contains("Leaf Notes::Signals"));
        let flds: Vec<String> = db.prepare("SELECT flds FROM notes ORDER BY id").expect("q").query_map([], |r| r.get(0)).expect("rows").flatten().collect();
        assert_eq!(flds[0], "Explain this<img src=\"ink-1.png\">\u{1f}Nyquist[sound:clip-1.wav]");
        let rows: Vec<(i64, i64, i64, i64, i64)> = db
            .prepare("SELECT type, queue, due, ivl, factor FROM cards ORDER BY id")
            .expect("q")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .expect("rows")
            .flatten()
            .collect();
        assert_eq!(rows[0], (0, 0, 1, 0, 0), "a new card");
        assert_eq!(rows[1], (2, 2, 6, 6, 2600), "reviewed: due in 6 days, ease 2.6");
        let did: i64 = db.query_row("SELECT did FROM cards LIMIT 1", [], |r| r.get(0)).expect("did");
        assert_eq!(did, deck_id("Leaf Notes::Signals"));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }
}
