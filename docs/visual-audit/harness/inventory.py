#!/usr/bin/env python3
"""Icon inventory of Leaf Notes (audit V0, Kanban t_55783c81).

Every row is one icon *meaning* drawn with one glyph; `locs` are the file:line places that draw it. The script checks
that every cited line still contains the glyph (so the table cannot silently rot) and writes ICON_INVENTORY.md.

    python3 docs/visual-audit/harness/inventory.py            # check + rewrite docs/visual-audit/ICON_INVENTORY.md
    python3 docs/visual-audit/harness/inventory.py --check    # only check (exit 1 on a stale line)

kind: S = Unicode symbol typed as text, E = emoji typed as text (egui draws it from the monochrome emoji font),
      T = plain ASCII/Latin used as an icon ("Aa", "?", "+"), D = drawn with the painter (vector shapes).
"""
import os, sys, collections

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))

C = "src/chrome/"
V = "src/canvas/"
# (area, glyph, needle(s) checked in the line, meaning, kind, [file:line ...], suggested Phosphor name)
R = [
 # ---------------------------------------------------------------- top bar
 ("Top bar", "☰", ["☰"], "Show/hide the notebook panels (also View ▸ Notebooks)", "S", [C+"title_bar.rs:48", C+"compact.rs:49", C+"ribbon.rs:612"], "sidebar-simple"),
 ("Top bar", "☰", ["☰"], "Outline: jump to a heading (same glyph, other meaning)", "S", [V+"mod.rs:256", C+"compact.rs:272"], "list-bullets / text-align-left"),
 ("Top bar", "⚙", ["⚙"], "Settings (and AI settings)", "S", [C+"title_bar.rs:73", C+"compact.rs:76", C+"compact.rs:294", C+"ribbon.rs:534", C+"ai_pane.rs:30"], "gear-six"),
 ("Top bar", "?", ["\"?\"", "?  Help"], "Help", "T", [C+"title_bar.rs:76", C+"compact.rs:77", C+"compact.rs:293"], "question"),
 ("Top bar", "⛶", ["⛶"], "Writing mode (hide every bar)", "S", [C+"compact.rs:78", C+"compact.rs:279", C+"ribbon.rs:608"], "corners-out"),
 ("Top bar", "✦", ["✦"], "AI assistant (button, menu item, ribbon, pane header)", "S", [C+"title_bar.rs:30", C+"title_bar.rs:80", C+"compact.rs:80", C+"compact.rs:259", C+"ribbon.rs:507", C+"ribbon.rs:562", C+"ribbon.rs:617", C+"ai_pane.rs:23"], "sparkle"),
 ("Top bar", "🔍", ["🔍"], "Search all notes", "E", [C+"title_bar.rs:103", C+"title_bar.rs:113", C+"compact.rs:87", C+"compact.rs:258"], "magnifying-glass"),
 ("Top bar", "🔎", ["🔎"], "Find tags", "E", [C+"ribbon.rs:218"], "tag"),
 ("Top bar", "↶", ["↶"], "Undo", "S", [C+"title_bar.rs:143", C+"compact.rs:90", C+"compact.rs:260", C+"ribbon_compact.rs:129", C+"status_bar.rs:179", C+"status_bar.rs:189", C+"dialogs.rs:251"], "arrow-u-up-left"),
 ("Top bar", "↷", ["↷"], "Redo", "S", [C+"title_bar.rs:140", C+"compact.rs:89", C+"compact.rs:261", C+"status_bar.rs:179"], "arrow-u-up-right"),
 ("Top bar", "●", ["●"], "Record audio (dot before “Rec/Record”, pulse while recording)", "S", [C+"title_bar.rs:156", C+"title_bar.rs:151", C+"title_bar.rs:29", C+"title_bar.rs:37", C+"compact.rs:136", C+"compact.rs:125", C+"ribbon.rs:153", V+"audio_pill.rs:54"], "record"),
 ("Top bar", "○", ["○"], "Recording pulse (off phase) / “No key yet”", "S", [C+"title_bar.rs:151", C+"compact.rs:125", C+"ribbon.rs:538", V+"audio_pill.rs:54"], "record (regular)"),
 ("Top bar", "■", ["■"], "Stop recording", "S", [C+"title_bar.rs:151", C+"title_bar.rs:29", C+"title_bar.rs:37", C+"compact.rs:125"], "stop"),
 ("Top bar", "🎙", ["🎙"], "Record button on a phone (microphone)", "E", [C+"compact.rs:142"], "microphone"),
 ("Top bar", "⚑", ["⚑"], "Mark this moment while recording", "S", [C+"title_bar.rs:168", C+"compact.rs:130", V+"audio_pill.rs:58", C+"title_bar.rs:309"], "flag"),
 ("Top bar", "⌄", ["⌄"], "Show the toolbar (unfold)", "S", [C+"title_bar.rs:237", C+"compact.rs:195"], "caret-down"),
 ("Top bar", "⌃", ["⌃"], "Hide/fold the toolbar", "S", [C+"ribbon.rs:111", C+"ribbon_compact.rs:140", C+"compact.rs:195"], "caret-up"),
 ("Top bar", "▾", ["▾"], "Fold handle of the toolbar / tab chip / pen-kind chevron / new-page menu / speed menu", "S", [C+"ribbon_compact.rs:79", C+"compact.rs:180", C+"nav.rs:250", C+"ribbon.rs:253", V+"audio_bar.rs:189"], "caret-down"),
 ("Top bar", "▴", ["▴"], "Status-bar tool menu chevron (“Pen ▴”)", "S", [C+"status_bar.rs:149"], "caret-up"),
 ("Top bar", "‹ ›", ["‹", "›"], "Scroll the tab pill / the toolbar left or right", "S", [C+"title_bar.rs:222", C+"title_bar.rs:229", C+"ribbon.rs:63", C+"ribbon.rs:98"], "caret-left / caret-right"),
 ("Top bar", "⬆", ["⬆"], "An update is available", "S", [C+"compact.rs:93", C+"compact.rs:288", C+"status_bar.rs:99"], "arrow-circle-up"),
 ("Top bar", "⋯", ["⋯"], "More / overflow menu on a phone; page actions; recording menu", "S", [C+"compact.rs:251", C+"compact.rs:276", C+"ribbon_compact.rs:137", V+"mod.rs:253", V+"audio_bar.rs:165", V+"audio_pill.rs:197"], "dots-three"),
 ("Top bar", "(dot)", ["circle_filled"], "Save / sync indicator (a bare painted dot with a ring)", "D", [C+"compact.rs:162"], "cloud-check / cloud-slash / cloud-arrow-up (replace the dot)"),
 ("Top bar", "Aa", ["\"Aa\"", "Aa  Type"], "Type tool", "T", [C+"ribbon.rs:157", C+"ribbon.rs:268", C+"ribbon_compact.rs:121", C+"status_bar.rs:151"], "text-aa"),
 # ---------------------------------------------------------------- toolbar groups
 ("Toolbar", "🎓", ["🎓"], "New lecture", "E", [C+"ribbon.rs:152"], "graduation-cap"),
 ("Toolbar", "✏ ✎", ["✏", "✎"], "Pen tool; “ink to …”", "S", [C+"ribbon.rs:157", C+"ribbon_compact.rs:122", C+"status_bar.rs:84", C+"status_bar.rs:142", C+"status_bar.rs:151", C+"nav.rs:324", V+"mod.rs:590"], "pencil-simple"),
 ("Toolbar", "⌫", ["⌫"], "Eraser", "S", [C+"ribbon.rs:269", C+"ribbon_compact.rs:123", C+"status_bar.rs:152"], "eraser"),
 ("Toolbar", "➰", ["➰"], "Select ink (lasso)", "E", [C+"ribbon.rs:157", C+"ribbon.rs:268", C+"status_bar.rs:152"], "lasso"),
 ("Toolbar", "▮", ["▮"], "Highlighter (status-bar tool menu)", "S", [C+"status_bar.rs:151"], "highlighter"),
 ("Toolbar", "(pens)", ["draw_pen"], "Pen case: fountain pen, ballpoint, pencil, calligraphy, marker, highlighter illustrations", "D", [C+"mod.rs:451"], "keep as illustrations, or Phosphor pen-nib / pencil-simple / marker-circle / highlighter-circle"),
 ("Toolbar", "B I S H </> $x$", ["\"B\"", "\"I\"", "\"S\"", "\"H\"", "</>", "$x$"], "Bold, italic, strikethrough, highlight, code, inline math (ASCII letters styled as icons)", "T", [C+"ribbon.rs:172", C+"ribbon.rs:173", C+"ribbon.rs:174", C+"ribbon.rs:175", C+"ribbon.rs:176", C+"ribbon.rs:177"], "text-b, text-italic, text-strikethrough, highlighter, code, function"),
 ("Toolbar", "• 1.", ["\"•\"", "\"1.\""], "Bulleted / numbered list", "T", [C+"ribbon.rs:184", C+"ribbon.rs:185"], "list-bullets, list-numbers"),
 ("Toolbar", "☐", ["☐"], "Checkbox list / To-do tag / unchecked box in text", "S", [C+"ribbon.rs:186", C+"ribbon.rs:202", C+"search_tasks.rs:192", V+"blocks.rs:306", V+"popup.rs:47", "src/rich.rs:264", "src/model.rs:189"], "square"),
 ("Toolbar", "☑", ["☑"], "Checklist / all tasks / action items / done box in text", "S", [C+"ribbon.rs:214", C+"ribbon.rs:228", C+"ribbon.rs:509", C+"ribbon_compact.rs:153", C+"nav.rs:45", V+"popup.rs:54", "src/rich.rs:264", "src/model.rs:189"], "check-square"),
 ("Toolbar", "❝", ["❝"], "Quote", "S", [C+"ribbon.rs:187", V+"popup.rs:48"], "quotes"),
 ("Toolbar", "¶", ["¶"], "Normal text / “Notes & pages” settings tab", "S", [C+"ribbon.rs:192", "src/settings.rs:49"], "paragraph"),
 ("Toolbar", "H1 H2", ["\"H1\"", "H2"], "Heading 1 / 2", "T", [C+"ribbon.rs:192"], "text-h-one, text-h-two"),
 ("Toolbar", "?", ["\"?\"", "? Question"], "Question tag", "T", [C+"ribbon.rs:202", V+"blocks.rs:306", C+"ribbon.rs:510"], "question"),
 ("Toolbar", "★", ["★"], "Important tag; favourite page; gold star overlay on a note", "S", [C+"ribbon.rs:202", C+"search_tasks.rs:193", C+"search_tasks.rs:268", C+"nav.rs:62", C+"compact.rs:266", V+"mod.rs:262", V+"blocks.rs:207", V+"blocks.rs:306", "src/model.rs:189"], "star (fill)"),
 ("Toolbar", "☆", ["☆"], "Not a favourite yet", "S", [C+"compact.rs:266", V+"mod.rs:262"], "star (regular)"),
 ("Toolbar", "▦", ["▦"], "Table / paper background / template", "S", [C+"ribbon.rs:229", C+"ribbon.rs:253", C+"ribbon.rs:260", C+"ribbon_compact.rs:154", C+"nav.rs:257", V+"popup.rs:53", "src/model.rs:100"], "table / grid-four"),
 ("Toolbar", "▤", ["▤"], "Flashcards / deck", "S", [C+"ribbon.rs:508", C+"ribbon.rs:561", C+"nav.rs:260", C+"nav.rs:403", C+"nav.rs:404", V+"blocks.rs:251", V+"deck.rs:56", V+"deck.rs:66"], "cards"),
 ("Toolbar", "∑", ["∑"], "Equation", "S", [C+"ribbon.rs:233", C+"ribbon.rs:526", C+"ribbon_compact.rs:156", V+"blocks.rs:513", V+"popup.rs:52"], "sigma"),
 ("Toolbar", "[⋮] {≡", ["[⋮]", "{≡"], "Matrix / cases equation templates (text drawn as a picture)", "T", [C+"ribbon.rs:234", C+"ribbon.rs:235", V+"blocks.rs:346"], "brackets-square / brackets-curly"),
 ("Toolbar", "✎→A ✎→∑", ["✎→A", "✎→∑"], "Ink to text / ink to math", "T", [C+"ribbon.rs:455", C+"ribbon.rs:456", C+"ribbon.rs:530", C+"ribbon.rs:531"], "no single icon: compose pencil-simple + arrow-right + text-aa / sigma (or scribble)"),
 ("Toolbar", "🖼", ["🖼"], "Picture", "E", [C+"ribbon.rs:238", C+"ribbon_compact.rs:158"], "image"),
 ("Toolbar", "📷", ["📷"], "Photo from the camera", "E", [C+"ribbon.rs:240", C+"ribbon_compact.rs:160"], "camera"),
 ("Toolbar", "📄", ["📄"], "Printout (PDF) / file block", "E", [C+"ribbon.rs:244", C+"ribbon_compact.rs:165", V+"blocks.rs:913"], "file-pdf / file"),
 ("Toolbar", "📎", ["📎"], "Attach file", "E", [C+"ribbon.rs:245", C+"ribbon_compact.rs:166"], "paperclip"),
 ("Toolbar", "🔗", ["🔗"], "Link (block, insert menu, link block)", "E", [C+"ribbon.rs:246", C+"ribbon_compact.rs:167", V+"blocks.rs:951"], "link"),
 ("Toolbar", "🕓", ["🕓"], "Date & time / recent page / page history", "E", [C+"ribbon.rs:249", C+"ribbon_compact.rs:169", C+"nav.rs:95", V+"mod.rs:87", V+"popup.rs:51"], "clock"),
 ("Toolbar", "╱ ↗ ▭ ◯", ["╱", "↗", "▭", "◯"], "Shape tools: line, arrow, box, circle", "S", [C+"ribbon.rs:446", C+"status_bar.rs:153", C+"status_bar.rs:154"], "line-segment, arrow-up-right, rectangle, circle"),
 ("Toolbar", "→", ["\"→\"", "→  Arrow"], "Arrow shape (status-bar menu; the ribbon uses ↗ for the same tool)", "S", [C+"status_bar.rs:153"], "arrow-up-right"),
 ("Toolbar", "🎨", ["🎨"], "Recolour / Appearance settings tab / accent colour picker", "E", [C+"ribbon.rs:461", "src/settings.rs:49", "src/settings.rs:103"], "palette"),
 ("Toolbar", "⧉", ["⧉"], "Duplicate / Copy (button, menu items, selection handle)", "S", [C+"ribbon.rs:468", C+"ai_pane.rs:120", V+"blocks.rs:250", V+"blocks.rs:832", V+"mod.rs:86", V+"ink.rs:41"], "copy"),
 ("Toolbar", "⎘", ["⎘"], "Copy (ink, address, LaTeX, text, Markdown) – ⎘ is “next page” in Unicode", "S", [C+"ribbon.rs:478", V+"blocks.rs:286", V+"blocks.rs:289", V+"blocks.rs:292", V+"blocks.rs:295", V+"mod.rs:88"], "copy"),
 ("Toolbar", "⎗", ["⎗"], "Paste ink – ⎗ is “previous page” in Unicode", "S", [C+"ribbon.rs:500"], "clipboard"),
 ("Toolbar", "💡", ["💡"], "AI: explain", "E", [C+"ribbon.rs:511"], "lightbulb"),
 ("Toolbar", "✓", ["✓"], "AI: fix spelling; “Saved”; field check OK; “Done”", "S", [C+"ribbon.rs:516", C+"compact.rs:153", C+"status_bar.rs:94", C+"search_tasks.rs:157", "src/fields.rs:96", "src/fields.rs:98", "src/fields.rs:106", "src/fields.rs:107", "src/settings.rs:240", "src/settings.rs:347"], "check"),
 ("Toolbar", "✂", ["✂"], "AI: shorter", "S", [C+"ribbon.rs:517"], "scissors"),
 ("Toolbar", "➜", ["➜"], "AI: continue writing", "S", [C+"ribbon.rs:518"], "arrow-right"),
 ("Toolbar", "⏰", ["⏰"], "Review due cards", "E", [C+"ribbon.rs:549"], "alarm"),
 ("Toolbar", "▶", ["▶"], "Play / Study deck / Export-play menu", "S", [C+"ribbon.rs:556", C+"status_bar.rs:24", V+"audio_bar.rs:139", V+"deck.rs:44", V+"mod.rs:103", "src/app/recording.rs:32"], "play"),
 ("Toolbar", "− +", ["\"−\"", "\"+\"", "− row", "− column"], "Zoom out / in, interface smaller / larger, − row, − column, Insert, New deck", "T", [C+"ribbon.rs:581", C+"ribbon.rs:595", C+"ribbon_compact.rs:130", V+"blocks.rs:798", V+"blocks.rs:799"], "minus, plus"),
 ("Toolbar", "⇔", ["⇔"], "Fit width", "S", [C+"ribbon.rs:584"], "arrows-horizontal"),
 ("Toolbar", "☀ ☾", ["☀", "☾"], "Light / dark mode", "S", [C+"ribbon.rs:601"], "sun, moon"),
 ("Toolbar", "⌨", ["⌨"], "Keyboard shortcuts", "S", [C+"ribbon.rs:624"], "keyboard"),
 ("Toolbar", "🗑", ["🗑"], "Delete (pen, ink, deck card, deleted pages, conversation, page, block menu, recording)", "E", [C+"ribbon.rs:384", C+"ribbon.rs:479", C+"ribbon.rs:625", C+"ai_pane.rs:33", C+"nav.rs:325", V+"deck.rs:100", V+"ink.rs:41", V+"mod.rs:105", V+"blocks.rs:338", V+"audio_bar.rs:99"], "trash"),
 ("Toolbar", "✍", ["✍"], "Turn recording into text", "S", [V+"audio_bar.rs:94"], "text-t / note-pencil"),
 ("Toolbar", "👆", ["👆"], "Tap notes to jump to the audio", "E", [V+"audio_bar.rs:193", V+"audio_pill.rs:193", V+"audio_pill.rs:195"], "hand-pointing"),
 # ---------------------------------------------------------------- navigation
 ("Navigation", "↗", ["↗"], "Jump to a page / link to a page / open picture or file / page-link prefix", "S", [C+"nav.rs:22", V+"popup.rs:50", V+"popup.rs:65", V+"blocks.rs:257", V+"blocks.rs:283", "src/rich.rs:249"], "arrow-up-right"),
 ("Navigation", "🔒", ["🔒"], "Locked section / locked page / lock action", "E", [C+"nav.rs:148", C+"nav.rs:150", C+"compact.rs:209", V+"mod.rs:846", "src/locks.rs:425", "src/model.rs:91"], "lock"),
 ("Navigation", "⏷", ["⏷"], "Notebook switcher chevron", "S", [C+"nav.rs:306"], "caret-down"),
 ("Navigation", "(dots)", ["circle_filled"], "Section colour dot, page-list colour dot, tour progress dots", "D", [C+"nav.rs:248", C+"mod.rs:418", "src/welcome.rs:189"], "keep (colour markers) or use Phosphor circle fill"),
 ("Navigation", "◂ ▸", ["◂", "▸"], "Back / forward between pages (desktop)", "S", [V+"mod.rs:174", V+"mod.rs:179"], "caret-left, caret-right"),
 ("Navigation", "↩", ["↩"], "Linked from (backlinks)", "S", [V+"mod.rs:79", V+"mod.rs:193"], "arrow-bend-up-left"),
 ("Navigation", "▢ ☰ ▦ ⁘ ◫ ♫", ["▢", "⁘", "◫", "♫"], "Paper kinds: plain, ruled, grid, dots, Cornell, music", "S", ["src/model.rs:100"], "file, rows, grid-four, dots-nine, layout, music-notes"),
 ("Navigation", "✎", ["✎"], "Rename this notebook", "S", [C+"nav.rs:324"], "pencil-simple"),
 # ---------------------------------------------------------------- menus / blocks
 ("Menus & blocks", "↻", ["↻"], "Rotate a quarter turn", "S", [V+"blocks.rs:259"], "arrow-clockwise"),
 ("Menus & blocks", "✥", ["✥"], "Move or resize this page", "S", [V+"blocks.rs:277"], "arrows-out-cardinal"),
 ("Menus & blocks", "🏷", ["🏷"], "Tag (submenu)", "E", [V+"blocks.rs:305"], "tag"),
 ("Menus & blocks", "⇄", ["⇄"], "Turn into (submenu)", "S", [V+"blocks.rs:312"], "arrows-left-right"),
 ("Menus & blocks", "⇩ ⇪", ["⇩", "⇪"], "Export as PDF / Markdown", "S", [V+"mod.rs:90", V+"mod.rs:94", V+"mod.rs:98", V+"mod.rs:102"], "export / download-simple"),
 ("Menus & blocks", "↺", ["↺"], "Restore this version", "S", ["src/safety.rs:73"], "clock-counter-clockwise"),
 ("Menus & blocks", "↧", ["↧"], "Insert an AI answer", "S", [C+"ai_pane.rs:112"], "arrow-line-down"),
 ("Menus & blocks", "➤", ["➤"], "Send (AI chat)", "S", [C+"ai_pane.rs:158"], "paper-plane-right"),
 ("Menus & blocks", "↑ ↓", ["↑", "↓"], "Move card up/down; keys hint in popups", "S", [V+"deck.rs:101", V+"deck.rs:102", C+"dialogs.rs:473", V+"popup.rs:226"], "arrow-up, arrow-down"),
 ("Menus & blocks", "(note bar)", ["BarIcon"], "Note bar: grip, resize, more, delete – drawn, 1.6 px strokes", "D", [V+"blocks.rs:26", V+"blocks.rs:41"], "dots-six-vertical, arrows-horizontal, dots-three, trash (or x)"),
 ("Menus & blocks", "(lasso knob)", ["line_segment"], "Ink selection: rotate knob + corner handle", "D", [V+"ink.rs:46"], "keep (manipulation handles)"),
 # ---------------------------------------------------------------- recording / status
 ("Audio & status", "⏸", ["⏸"], "Pause", "S", [C+"status_bar.rs:24", V+"audio_bar.rs:139"], "pause"),
 ("Audio & status", "(play/pause/up/down/×/⋯)", ["enum Glyph", "Glyph::Play"], "Playback pill icons – drawn, 2 px strokes", "D", [V+"audio_pill.rs:80", V+"audio_pill.rs:88"], "play, pause, caret-up, caret-down, x, dots-three"),
 ("Audio & status", "⟲10 10⟳ -10 +10", ["⟲10", "10⟳", "\"-10\"", "\"+10\""], "Skip back / ahead 10 s (two different spellings)", "T", [V+"audio_bar.rs:199", V+"audio_bar.rs:203", V+"audio_pill.rs:187", V+"audio_pill.rs:188"], "skip-back / arrow-counter-clockwise"),
 ("Audio & status", "×", ["×"], "Playback speed suffix (1×)", "T", [V+"audio_bar.rs:189"], "keep as text"),
 ("Audio & status", "🔊", ["🔊"], "Mini-player: open the page that is playing", "E", [C+"status_bar.rs:43"], "speaker-high"),
 ("Audio & status", "✕", ["✕"], "Close (dialogs, panels, mini-player, Clear button of a field)", "S", [C+"status_bar.rs:39", C+"search_tasks.rs:108", C+"search_tasks.rs:169", C+"ai_pane.rs:26", C+"dialogs.rs:250", C+"dialogs.rs:574", C+"dialogs.rs:650", "src/settings.rs:34", "src/settings.rs:48", "src/welcome.rs:229", "src/welcome.rs:272", "src/safety.rs:27", "src/safety.rs:276", "src/fields.rs:165"], "x"),
 ("Audio & status", "🔄", ["🔄"], "Sync status / Sync settings tab", "E", [C+"compact.rs:154", C+"compact.rs:156", C+"compact.rs:157", C+"compact.rs:158", C+"status_bar.rs:115", C+"status_bar.rs:119", C+"status_bar.rs:121", C+"status_bar.rs:123", "src/settings.rs:49"], "arrows-clockwise / cloud-arrow-up"),
 ("Audio & status", "⚠", ["⚠"], "Warning / error prefix of toasts, status messages and labels (59 lines in 22 files, `glyph_scan.py --lines` lists them; a dozen sample sites here)", "S", [C+"compact.rs:153", C+"compact.rs:155", C+"status_bar.rs:94", C+"status_bar.rs:117", C+"nav.rs:78", V+"blocks.rs:883", V+"blocks.rs:905", "src/fields.rs:99", "src/settings.rs:241", "src/safety.rs:256", "src/app/frame.rs:319", "src/lib.rs:428"], "warning"),
 ("Audio & status", "⏱ ☕", ["⏱", "☕"], "Focus timer / break", "S", [C+"status_bar.rs:234", C+"status_bar.rs:239", C+"compact.rs:281", C+"compact.rs:282"], "timer, coffee"),
 ("Audio & status", "🎉", ["🎉"], "Empty-state celebration (no tasks / all cards done)", "E", [C+"search_tasks.rs:121", C+"dialogs.rs:264"], "confetti"),
 ("Audio & status", "(mic badge)", ["circle_filled", "line_segment"], "Microphone dialog illustration: circle + mic body + arc", "D", [C+"dialogs.rs:195", C+"dialogs.rs:200"], "microphone (large)"),
 ("Audio & status", "(grabber, chevron)", ["rect_filled", "chevron"], "Phone sheet grab bar; writing-mode handle chevron", "D", [C+"ribbon_compact.rs:193", C+"writing.rs:100"], "keep / caret-down"),
 # ---------------------------------------------------------------- fields / dialogs
 ("Dialogs & fields", "📋", ["📋"], "Paste (secret/URL fields)", "E", ["src/fields.rs:157"], "clipboard-text"),
 ("Dialogs & fields", "👁 🙈", ["👁", "🙈"], "Show / hide a password or key", "E", ["src/fields.rs:170", V+"mod.rs:858"], "eye, eye-slash"),
 ("Dialogs & fields", "💾", ["💾"], "“Your data” settings tab", "E", ["src/settings.rs:49"], "floppy-disk / database"),
 ("Dialogs & fields", "✉", ["✉"], "Send feedback", "S", ["src/welcome.rs:307"], "envelope-simple"),
 ("Dialogs & fields", "📋 … (tab icons)", ["🎨"], "Settings tab icons are painted text at 14 pt (🎨 ✏ ¶ ✦ 💾 🔄)", "E", ["src/settings.rs:49"], "palette, pencil-simple, paragraph, sparkle, database, arrows-clockwise"),
 ("Dialogs & fields", "• (bullet)", ["•"], "Bullet in rendered notes / AI answers (text glyph + two spaces)", "T", ["src/rich.rs:262"], "keep text, but draw it as a shape aligned to the first line"),
 ("Dialogs & fields", "…", ["…"], "Ellipsis in labels (“Add a key…”, “Page history…”)", "T", [], "keep (typography, not an icon)"),
]

def main():
    check = "--check" in sys.argv
    bad = []
    for area, glyph, needles, meaning, kind, locs, ph in R:
        for loc in locs:
            f, n = loc.rsplit(":", 1)
            try:
                line = open(os.path.join(ROOT, f), encoding="utf8").read().split("\n")[int(n) - 1]
            except (FileNotFoundError, IndexError):
                bad.append(f"{loc}: no such line"); continue
            if not any(nd in line for nd in needles):
                bad.append(f"{loc}: expected one of {needles} in: {line.strip()[:110]}")
    if bad:
        print("STALE inventory lines:"); print("\n".join(bad))
        if check: sys.exit(1)
    elif check:
        print(f"inventory ok: {len(R)} rows, {sum(len(r[5]) for r in R)} locations"); return
    kinds = collections.Counter(r[4] for r in R)
    out = []
    out.append("# Leaf Notes icon inventory (V0 audit)\n")
    out.append("Every glyph or drawn shape that works as an icon in the UI today, grouped by where it is used. This is the to-do list for the icon swap: one row = one icon *meaning*; replace every `file:line` in the row with the same named icon constant.\n")
    out.append("**Kind:** `S` Unicode symbol typed as text · `E` emoji typed as text (egui draws it from its monochrome emoji font, so it is a flat, font-dependent glyph, not a colour emoji) · `T` plain ASCII/Latin used as an icon (`Aa`, `?`, `+`, `B`) · `D` drawn with the painter (vector shapes in code).\n")
    out.append(f"**Totals:** {len(R)} rows · {sum(len(r[5]) for r in R)} source locations · kinds: " + ", ".join(f"{k}={v}" for k, v in sorted(kinds.items())) + ".\n")
    out.append("**Suggested Phosphor name** is a starting point for @pixel (regular weight); check each name exists in the crate version that gets pinned. Rows with no single matching icon say so.\n")
    out.append("**Verify:** `python3 docs/visual-audit/harness/inventory.py --check` fails if a cited line no longer holds its glyph. `python3 docs/visual-audit/harness/glyph_scan.py` lists every remaining symbol glyph in `src/` (the “text glyphs are forbidden” gate for the swap).\n")
    area = None
    n = 0
    for a, glyph, needles, meaning, kind, locs, ph in R:
        if a != area:
            area = a
            out.append(f"\n## {a}\n")
            out.append("| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |")
            out.append("|--:|:--|:--|:-:|:--|:--|")
        n += 1
        g = glyph.replace("|", "\\|")
        out.append(f"| {n} | {g} | {meaning} | {kind} | {', '.join('`'+l+'`' for l in locs) or '—'} | {ph} |")
    out.append("\n## Added after the audited commit (not in the totals, not screenshotted)\n")
    out.append("The Share dialog (#23, `04a2fe4`) landed while the audit was running. It uses the same glyph habits and must be part of the swap: `✕` close (`src/chrome/share.rs:42`, the same text-button pattern as the dialogs), `🔒` (`src/chrome/share.rs:84`, locked section), `＋` full-width plus (`src/chrome/share.rs:99`), `↳` sub-page marker (`src/chrome/share.rs:101`), `→` path separator (`src/chrome/share.rs:119`), and the item-kind glyphs `🔗` link, `🖼` image, `🖨` printout, `📎` file, `¶` text (`src/share.rs:43-47`). `python3 docs/visual-audit/harness/glyph_scan.py` lists them.")
    out.append("\n## Not icons (left alone)\n")
    out.append("- `src/math.rs`, `src/hw.rs`, the LaTeX symbol palette in `src/canvas/blocks.rs:345-350` and the preview table in `src/chrome/search_tasks.rs:36-41` hold maths symbols (∑ ∫ ≤ → …): these are *content* (equation palette and recogniser output), keep them as text in a maths-capable font.")
    out.append("- `src/i18n_table.rs` has 171 table lines that contain a symbol glyph: English UI strings are the translation **keys**, so `\"✦  Assistant\"`, `\"⚠ Not saved\"`, `\"⋯  Page actions\"` are keys in en/de/fr. Moving a glyph out of a label means changing the key in the table, in the call site and in the click-through tests that find controls by label (`src/headless.rs`: `h.click(\"⚙\")`, `\"⋯\"`, `\"Home ▾\"`, …).")
    out.append("- `src/export.rs` (PDF text: `•`, `€`, `™`) and `README`/`CHANGELOG`/What's-new text (`▸`, `⋯`, `⌃` inside sentences) are prose.")
    out.append("- `▸` as a breadcrumb separator in help text and error messages (“Settings ▸ AI”, 25 lines) and `…` (67 lines) are typography; swap `▸` only if the icon set gets a chevron that fits inline.")
    open(os.path.join(ROOT, "docs/visual-audit/ICON_INVENTORY.md"), "w", encoding="utf8").write("\n".join(out) + "\n")
    print(f"wrote ICON_INVENTORY.md: {len(R)} rows, {sum(len(r[5]) for r in R)} locations")

main()
