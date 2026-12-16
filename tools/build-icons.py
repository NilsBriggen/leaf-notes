#!/usr/bin/env python3
"""Build assets/leaf-icons.ttf and crates/leafnotes-core/src/icons.rs from the Phosphor icon font (MIT, https://phosphoricons.com).

The font holds only the icons listed in ICONS, at private-use code points, so a label can mix an icon and
text in one string. Run it again after adding an icon:

    uv run --with fonttools python tools/build-icons.py PHOSPHOR_DIR

PHOSPHOR_DIR holds Phosphor.ttf and Fill.ttf plus style.css and fill.css from @phosphor-icons/web 2.1.1
(src/regular and src/fill).
"""
import re
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._c_m_a_p import CmapSubtable

# (Rust constant, Phosphor name, "fill" for the filled weight)
ICONS = [
    ("WARNING", "warning", ""), ("CLOSE", "x", ""), ("TRASH", "trash", ""),
    ("PLAY", "play", "fill"), ("PAUSE", "pause", "fill"), ("STOP", "stop", "fill"),
    ("RECORD", "circle", "fill"), ("CIRCLE", "circle", ""),
    ("PENCIL", "pencil-simple", ""), ("PEN", "pen-nib", ""), ("TEXT_AA", "text-aa", ""),
    ("TAP", "hand-tap", ""),
    ("SKIP_FWD", "clock-clockwise", ""), ("SKIP_BACK", "clock-counter-clockwise", ""),
    ("STAR", "star", ""), ("STAR_FILL", "star", "fill"),
    ("CARDS", "cards", ""), ("COPY", "copy", ""), ("ROTATE", "arrow-clockwise", ""),
    ("OPEN", "arrow-square-out", ""), ("MOVE", "arrows-out-cardinal", ""), ("TAG", "tag", ""),
    ("CHECK_SQUARE", "check-square", ""), ("SQUARE", "square", ""), ("SWAP", "swap", ""),
    ("TABLE", "table", ""), ("QUOTE", "quotes", ""), ("LIST_BULLETS", "list-bullets", ""),
    ("CLOCK", "clock", ""), ("LINK", "link", ""), ("PAGE", "file-text", ""),
    ("ARROW_DOWN", "arrow-down", ""), ("ARROW_UP", "arrow-up", ""), ("ARROW_RIGHT", "arrow-right", ""),
    ("ARROW_LEFT", "arrow-left", ""),
    ("LOCK", "lock", ""), ("EYE", "eye", ""), ("EYE_SLASH", "eye-slash", ""),
    ("CARET_LEFT", "caret-left", ""), ("CARET_RIGHT", "caret-right", ""),
    ("CARET_DOWN", "caret-down", ""), ("CARET_UP", "caret-up", ""),
    ("MENU", "list", ""), ("DOWNLOAD", "download-simple", ""), ("EXPORT", "export", ""),
    ("SPARKLE", "sparkle", ""), ("SETTINGS", "gear-six", ""), ("SEARCH", "magnifying-glass", ""),
    ("UNDO", "arrow-u-up-left", ""), ("REDO", "arrow-u-up-right", ""),
    ("FLAG", "flag", ""), ("GRADUATION", "graduation-cap", ""), ("IMAGE", "image", ""),
    ("CAMERA", "camera", ""), ("PAPERCLIP", "paperclip", ""), ("PASTE", "clipboard-text", ""),
    ("LIGHTBULB", "lightbulb", ""), ("CHECK", "check", ""), ("SCISSORS", "scissors", ""),
    ("ALARM", "alarm", ""), ("FIT_WIDTH", "arrows-horizontal", ""), ("SUN", "sun", ""), ("MOON", "moon", ""),
    ("FOCUS", "corners-out", ""), ("KEYBOARD", "keyboard", ""), ("ERASER", "eraser", ""),
    ("LASSO", "lasso", ""), ("LINE", "line-segment", ""), ("RECTANGLE", "rectangle", ""),
    ("HIGHLIGHTER", "highlighter", ""), ("COLOUR", "palette", ""), ("SAVE", "floppy-disk", ""),
    ("SYNC", "arrows-clockwise", ""), ("PARAGRAPH", "paragraph", ""), ("SPEAKER", "speaker-high", ""),
    ("COFFEE", "coffee", ""), ("TIMER", "timer", ""), ("UPDATE", "arrow-circle-up", ""),
    ("MAIL", "envelope-simple", ""), ("RESTORE", "arrow-counter-clockwise", ""),
    ("INSERT", "arrow-line-down", ""), ("SEND", "paper-plane-right", ""), ("CONFETTI", "confetti", ""),
    ("QUESTION", "question", ""), ("GRID", "grid-four", ""), ("DOTS_GRID", "dots-nine", ""),
    ("LAYOUT", "layout", ""), ("MUSIC", "music-notes", ""), ("SIGMA", "sigma", ""),
    ("MORE", "dots-three", ""), ("ARROW_UP_RIGHT", "arrow-up-right", ""),
    ("JUMP", "arrow-bend-down-right", ""), ("ROWS", "rows", ""), ("FILE", "file", ""),
    ("NOTEBOOK", "notebook", ""), ("SIDEBAR", "sidebar-simple", ""), ("PLUS", "plus", ""),
    ("CHECK_CIRCLE", "check-circle", "fill"), ("CIRCLE_FILL", "circle", "fill"),
    ("PEN_LINE", "note-pencil", ""), ("BOOK", "book-open", ""), ("TEXT_T", "text-t", ""),
    ("FOLDER", "folder", ""), ("CLOCK_HISTORY", "clock-counter-clockwise", ""),
    ("LIST_NUMBERS", "list-numbers", ""), ("BRACES", "brackets-curly", ""),
    ("SELECTION", "selection-plus", ""), ("INFO", "info", ""), ("MINUS", "minus", ""),
    ("CODE", "code", ""), ("BRACKETS_SQUARE", "brackets-square", ""),
    ("RULER", "ruler", ""), ("SQUARES_FOUR", "squares-four", ""),
    ("MIC", "microphone", ""), ("SHAPES", "shapes", ""), ("TEXT_B", "text-b", ""),
    ("TEXT_ITALIC", "text-italic", ""), ("TEXT_H", "text-h", ""), ("LIST_CHECKS", "list-checks", ""),
    ("BOLT", "lightning", ""), ("BOOK_CLOSED", "book", ""), ("FILE_PDF", "file-pdf", ""),
    ("COLUMNS", "columns", ""), ("WAVEFORM", "waveform", ""), ("GRIP", "dots-six-vertical", ""),
    ("STACK", "stack", ""),
]
FILL_SHIFT = 0x1000
BASE = 0xF0000  # code points of the icons: plane 15, private use


def codes(css: Path, prefix: str) -> dict:
    out = {}
    for name, code in re.findall(r"\.%s\.ph-([a-z0-9-]+):before\s*\{\s*content:\s*\"\\([0-9a-f]+)\"" % prefix, css.read_text()):
        out[name] = int(code, 16)
    return out


def main(src: Path) -> None:
    root = Path(__file__).resolve().parent.parent
    reg, fil = codes(src / "style.css", "ph"), codes(src / "fill.css", "ph-fill")
    want_reg, want_fill, entries = set(), set(), []
    for const, name, weight in ICONS:
        table = fil if weight == "fill" else reg
        if name not in table:
            sys.exit(f"no such icon: {name} ({weight or 'regular'})")
        cp = table[name]
        if weight == "fill":
            want_fill.add(cp)
            entries.append((const, name, weight, BASE + cp + FILL_SHIFT))
        else:
            want_reg.add(cp)
            entries.append((const, name, weight, BASE + cp))
    assert not (want_reg & {c + FILL_SHIFT for c in want_fill}), "code point clash"
    assert max(c + FILL_SHIFT for c in want_fill) < 0xF8FF

    def cut(path, cps):
        opts = subset.Options()
        opts.layout_features = []
        opts.glyph_names = False
        opts.notdef_outline = True
        opts.hinting = False
        opts.name_IDs = [1, 2, 3, 4, 6]
        f = TTFont(path)
        s = subset.Subsetter(opts)
        s.populate(unicodes=list(cps))
        s.subset(f)
        return f

    font = cut(src / "Phosphor.ttf", want_reg)
    fillf = cut(src / "Fill.ttf", want_fill)
    glyf, hmtx = font["glyf"], font["hmtx"]
    order = list(font.getGlyphOrder())
    # code points: plane 15 private use, where no other font (egui's emoji-icon-font has icons at U+E000 and up)
    # can answer for them
    cmap = {BASE + cp: g for cp, g in font.getBestCmap().items() if cp >= 0xE000}
    fcm = fillf.getBestCmap()
    for cp in sorted(want_fill):
        g = fcm[cp]
        new = f"uni{cp + FILL_SHIFT:04X}"
        glyph = fillf["glyf"][g]
        assert not glyph.isComposite(), g
        glyf.glyphs[new] = glyph
        hmtx.metrics[new] = fillf["hmtx"].metrics[g]
        order.append(new)
        cmap[BASE + cp + FILL_SHIFT] = new
    table = CmapSubtable.newSubtable(12)
    table.platformID, table.platEncID, table.language = 3, 10, 0
    table.cmap = cmap
    font["cmap"].tables = [table]
    font["cmap"].tableVersion = 0
    font.setGlyphOrder(order)
    glyf.glyphOrder = order
    font["post"].formatType = 3.0
    font["maxp"].numGlyphs = len(order)
    # The left side bearing must equal the outline's xMin (the TrueType rule). Phosphor ships 0 for every
    # glyph; renderers that place outlines by their phantom points (egui 0.37's skrifa, FreeType) then
    # draw each icon shifted left by its xMin, up to a quarter of its width: icons off centre in buttons.
    for name in order:
        g = glyf[name]
        if g.numberOfContours != 0:
            g.recalcBounds(glyf)
            hmtx.metrics[name] = (hmtx.metrics[name][0], g.xMin)
    font.recalcTimestamp = False  # same input, same bytes
    out = root / "assets" / "leaf-icons.ttf"
    font.save(out)
    (root / "assets" / "PHOSPHOR-LICENSE.txt").write_text((src / "LICENSE").read_text())
    lines = [
        "//! Vector icons: Phosphor (MIT, see assets/PHOSPHOR-LICENSE.txt) in `assets/leaf-icons.ttf`.",
        "//! Generated by tools/build-icons.py. Each icon is a character of that font, so it goes into labels",
        "//! like any text and scales and tints with it. Never type an icon as a Unicode symbol or emoji.",
        "#![allow(dead_code)]",
        "",
    ]
    seen = set()
    for const, name, weight, cp in entries:
        assert const not in seen, const
        seen.add(const)
        lines.append(f"/// Phosphor `{name}`{' (filled)' if weight == 'fill' else ''}.")
        lines.append(f'pub const {const}: &str = "\\u{{{cp:x}}}";')
    lines += ["", "/// Every icon with its name.", "pub const ALL: &[(&str, &str)] = &["]
    lines += [f'    ("{c}", {c}),' for c, *_ in entries]
    lines.append("];")
    (root / "crates" / "leafnotes-core" / "src" / "icons.rs").write_text("\n".join(lines) + "\n")
    print(f"{len(entries)} icons, {out.stat().st_size} bytes")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
