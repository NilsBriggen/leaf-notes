//! Vector icons. They live in `assets/leaf-icons.ttf` (Phosphor, MIT), one character each, so they go
//! into labels like text and take its size and colour. `tools/build-icons.py` makes the font and
//! `crates/leafnotes-core/src/icons.rs`; add an icon there. Never type an icon as a Unicode symbol or emoji: they look
//! different on every system.

use std::fmt::Display;

pub(crate) use leafnotes_core::icons::*;

/// The icon font, to register as a fallback of the UI fonts.
pub(crate) const FONT: &[u8] = include_bytes!("../assets/leaf-icons.ttf");

/// An icon and a translated label: `ti(icons::TRASH, "Delete page")`.
pub(crate) fn ti(icon: &str, label: &str) -> String {
    format!("{icon}  {}", crate::tr(label))
}

/// A warning text for the status line (the icon doubles as the mark `is_warned` looks for).
pub(crate) fn warned(msg: impl Display) -> String {
    format!("{WARNING}  {msg}")
}

/// Whether a status text is a warning.
pub(crate) fn is_warned(text: &str) -> bool {
    text.starts_with(WARNING)
}

/// Make the icons part of every text font.
pub(crate) fn install(defs: &mut egui::FontDefinitions) {
    defs.font_data.insert("icons".into(), std::sync::Arc::new(egui::FontData::from_static(FONT)));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        defs.families.entry(family).or_default().push("icons".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_icon_is_in_the_font_and_drawn() {
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        install(&mut defs);
        ctx.set_fonts(defs);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let id = egui::FontId::proportional(14.0);
        let mut seen = HashSet::new();
        ctx.fonts_mut(|f| {
            assert!(!f.has_glyph(&id, '\u{ffffd}'), "an unused private-use character has no glyph (no other font answers for plane 15)");
            for (name, icon) in ALL {
                let mut chars = icon.chars();
                let c = chars.next().unwrap();
                assert!(chars.next().is_none(), "{name} is one character");
                assert!(('\u{f0000}'..='\u{ffffd}').contains(&c), "{name} is a private-use character of plane 15");
                assert!(f.has_glyph(&id, c), "{name} has a glyph in the UI font");
                assert!(f.glyph_width(&id, c) > 4.0, "{name} has a width");
                seen.insert(c);
            }
        });
        assert!(ALL.len() >= 100 && seen.len() >= 90, "the set is the whole UI's icons");
    }

    /// Draws every icon in light and dark (`LEAFNOTES_SHOTS=dir cargo test icon_sheet -- --ignored`) to look
    /// them over: each must read as what its name says, crisp and centred.
    #[test]
    #[ignore]
    fn icon_sheet() {
        let Some(dir) = std::env::var_os("LEAFNOTES_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        for dark in [false, true] {
            let path = dir.join(format!("icons-{}.png", if dark { "dark" } else { "light" }));
            crate::headless::paint_ui(&path, egui::vec2(1000.0, 800.0), 2.0, dark, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, icon) in ALL {
                        ui.allocate_ui(egui::vec2(100.0, 62.0), |ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space(6.0);
                                ui.label(egui::RichText::new(*icon).size(28.0));
                                ui.label(egui::RichText::new(name.to_lowercase()).size(9.0).weak());
                            });
                        });
                    }
                });
            });
        }
    }

    /// Texts that reach the screen through a variable (so the scan in the core crate cannot see them) are in the table.
    #[test]
    fn texts_chosen_in_code_are_translated() {
        let mut missing: Vec<&str> = crate::chrome::ink_dock::indirect_texts()
            .into_iter()
            .chain(crate::canvas::paper::indirect_texts())
            .chain(crate::canvas::ruler::indirect_texts())
            .chain(crate::chrome::capsules::indirect_texts())
            .chain(crate::page_history::indirect_texts())
            .filter(|t| !leafnotes_core::i18n::has_key(t))
            .collect();
        missing.extend(crate::model::PenKind::ALL.iter().map(|k| k.name()).filter(|t| !leafnotes_core::i18n::has_key(t)));
        assert!(missing.is_empty(), "add these to i18n_table.rs: {missing:?}");
    }

    #[test]
    fn labels_and_warnings() {
        let _turn = crate::i18n::LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::i18n::set("en");
        assert_eq!(ti(TRASH, "Delete page"), format!("{TRASH}  Delete page"));
        let w = warned("No disk");
        assert!(is_warned(&w) && w.ends_with("No disk"));
        assert!(!is_warned("Saved"));
    }

    /// No symbol or emoji stands in for an icon anywhere in the interface text. Arrows and maths
    /// symbols that are plain typography (← → ↑ ↓ ↔ ⇒ ⇔ and the like) are fine; maths tables are skipped.
    #[test]
    fn no_unicode_symbols_in_the_interface() {
        fn forbidden(c: char) -> bool {
            match c as u32 {
                0x2190..=0x21ff => {
                    !matches!(c, '←' | '↑' | '→' | '↓' | '↔' | '↦' | '⇐' | '⇒' | '⇔')
                }
                0x2300..=0x23ff
                | 0x2460..=0x27bf
                // supplemental arrows and brackets (⟲ ⟳ ...), the sum sign and the vertical
                // ellipses that stood in for icons
                | 0x27c0..=0x27ff
                | 0x2211
                | 0x22ee..=0x22ef
                | 0x2900..=0x297f
                | 0x2b00..=0x2bff
                | 0x1f000..=0x1ffff
                | 0xfe0f => true,
                _ => false,
            }
        }
        fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rs_files(&p, out)
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p)
                }
            }
        }
        let mut files = vec![];
        rs_files(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut files);
        let mut found = vec![];
        for p in files {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            // maths symbol tables, the PDF text encoder and this very list
            if matches!(name.as_str(), "math.rs" | "hw.rs" | "export.rs" | "icons.rs" | "search_tasks.rs" | "backup_tests.rs") {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&p).unwrap().lines().enumerate() {
                // the unit tests at the end of a file are not interface
                if line.trim_start().starts_with("#[cfg(test)]") {
                    break;
                }
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if let Some(c) = line.chars().find(|c| forbidden(*c)) {
                    found.push(format!("{name}:{}: {c} (U+{:04X})", n + 1, c as u32));
                }
            }
        }
        assert!(found.is_empty(), "use an icon from icons.rs instead:\n{}", found.join("\n"));
    }
}
