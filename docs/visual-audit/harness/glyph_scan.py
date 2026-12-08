#!/usr/bin/env python3
"""Lists every symbol/emoji glyph typed into the UI source (the icon-swap gate: the goal is an empty list).

    python3 docs/visual-audit/harness/glyph_scan.py            # summary per file
    python3 docs/visual-audit/harness/glyph_scan.py --lines    # every file:line with its glyphs

Skipped on purpose: math.rs / hw.rs (maths symbols are content), i18n_table.rs (translation table, see ICON_INVENTORY.md),
headless.rs and *tests* (they click controls by label), comments, and typography (… • € ™ ⁄).
"""
import collections, glob, os, sys, unicodedata

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
SKIP = ("src/math.rs", "src/hw.rs", "src/i18n_table.rs", "src/headless.rs", "src/export.rs", "tests", "palm_")
TYPO = set("…•€™⁄ℝ")

def is_icon(c):
    o = ord(c)
    if o < 0x2000 or c in TYPO:
        return False
    return unicodedata.category(c).startswith("S") or 0x2190 <= o <= 0x2BFF or o >= 0x1F000

def main():
    per_file = collections.Counter(); lines = []; glyphs = collections.Counter()
    for f in sorted(glob.glob(os.path.join(ROOT, "src/**/*.rs"), recursive=True)):
        rel = os.path.relpath(f, ROOT)
        if any(s in rel for s in SKIP):
            continue
        in_test = False
        for i, l in enumerate(open(f, encoding="utf8"), 1):
            if l.strip().startswith("#[cfg(test)]"):
                in_test = True
            if in_test or l.strip().startswith("//"):
                continue
            g = [c for c in l if is_icon(c)]
            if g:
                per_file[rel] += 1; glyphs.update(g); lines.append((rel, i, "".join(dict.fromkeys(g))))
    if "--lines" in sys.argv:
        for rel, i, g in lines:
            print(f"{rel}:{i}  {g}")
    else:
        for rel, n in per_file.most_common():
            print(f"{n:4d}  {rel}")
    print(f"\n{len(lines)} lines in {len(per_file)} files, {len(glyphs)} distinct glyphs, {sum(glyphs.values())} glyph uses")
    sys.exit(1 if lines else 0)

main()
