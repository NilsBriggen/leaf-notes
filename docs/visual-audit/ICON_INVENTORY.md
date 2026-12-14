# Leaf Notes icon inventory (V0 audit)

Every glyph or drawn shape that works as an icon in the UI today, grouped by where it is used. This is the to-do list for the icon swap: one row = one icon *meaning*; replace every `file:line` in the row with the same named icon constant.

**Kind:** `S` Unicode symbol typed as text · `E` emoji typed as text (egui draws it from its monochrome emoji font, so it is a flat, font-dependent glyph, not a colour emoji) · `T` plain ASCII/Latin used as an icon (`Aa`, `?`, `+`, `B`) · `D` drawn with the painter (vector shapes in code).

**Totals:** 108 rows · 356 source locations · kinds: D=8, E=25, S=62, T=13.

**Suggested Phosphor name** is a starting point for @pixel (regular weight); check each name exists in the crate version that gets pinned. Rows with no single matching icon say so.

**Verify:** `python3 docs/visual-audit/harness/inventory.py --check` fails if a cited line no longer holds its glyph. `python3 docs/visual-audit/harness/glyph_scan.py` lists every remaining symbol glyph in `src/` (the “text glyphs are forbidden” gate for the swap).


## Top bar

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 1 | ☰ | Show/hide the notebook panels (also View ▸ Notebooks) | S | `src/chrome/title_bar.rs:48`, `src/chrome/compact.rs:49`, `src/chrome/ribbon.rs:612` | sidebar-simple |
| 2 | ☰ | Outline: jump to a heading (same glyph, other meaning) | S | `src/canvas/mod.rs:256`, `src/chrome/compact.rs:272` | list-bullets / text-align-left |
| 3 | ⚙ | Settings (and AI settings) | S | `src/chrome/title_bar.rs:73`, `src/chrome/compact.rs:76`, `src/chrome/compact.rs:294`, `src/chrome/ribbon.rs:534`, `src/chrome/ai_pane.rs:30` | gear-six |
| 4 | ? | Help | T | `src/chrome/title_bar.rs:76`, `src/chrome/compact.rs:77`, `src/chrome/compact.rs:293` | question |
| 5 | ⛶ | Writing mode (hide every bar) | S | `src/chrome/compact.rs:78`, `src/chrome/compact.rs:279`, `src/chrome/ribbon.rs:608` | corners-out |
| 6 | ✦ | AI assistant (button, menu item, ribbon, pane header) | S | `src/chrome/title_bar.rs:30`, `src/chrome/title_bar.rs:80`, `src/chrome/compact.rs:80`, `src/chrome/compact.rs:259`, `src/chrome/ribbon.rs:507`, `src/chrome/ribbon.rs:562`, `src/chrome/ribbon.rs:617`, `src/chrome/ai_pane.rs:23` | sparkle |
| 7 | 🔍 | Search all notes | E | `src/chrome/title_bar.rs:103`, `src/chrome/title_bar.rs:113`, `src/chrome/compact.rs:87`, `src/chrome/compact.rs:258` | magnifying-glass |
| 8 | 🔎 | Find tags | E | `src/chrome/ribbon.rs:218` | tag |
| 9 | ↶ | Undo | S | `src/chrome/title_bar.rs:143`, `src/chrome/compact.rs:90`, `src/chrome/compact.rs:260`, `src/chrome/ribbon_compact.rs:129`, `src/chrome/status_bar.rs:179`, `src/chrome/status_bar.rs:189`, `src/chrome/dialogs.rs:251` | arrow-u-up-left |
| 10 | ↷ | Redo | S | `src/chrome/title_bar.rs:140`, `src/chrome/compact.rs:89`, `src/chrome/compact.rs:261`, `src/chrome/status_bar.rs:179` | arrow-u-up-right |
| 11 | ● | Record audio (dot before “Rec/Record”, pulse while recording) | S | `src/chrome/title_bar.rs:156`, `src/chrome/title_bar.rs:151`, `src/chrome/title_bar.rs:29`, `src/chrome/title_bar.rs:37`, `src/chrome/compact.rs:136`, `src/chrome/compact.rs:125`, `src/chrome/ribbon.rs:153`, `src/canvas/audio_pill.rs:54` | record |
| 12 | ○ | Recording pulse (off phase) / “No key yet” | S | `src/chrome/title_bar.rs:151`, `src/chrome/compact.rs:125`, `src/chrome/ribbon.rs:538`, `src/canvas/audio_pill.rs:54` | record (regular) |
| 13 | ■ | Stop recording | S | `src/chrome/title_bar.rs:151`, `src/chrome/title_bar.rs:29`, `src/chrome/title_bar.rs:37`, `src/chrome/compact.rs:125` | stop |
| 14 | 🎙 | Record button on a phone (microphone) | E | `src/chrome/compact.rs:142` | microphone |
| 15 | ⚑ | Mark this moment while recording | S | `src/chrome/title_bar.rs:168`, `src/chrome/compact.rs:130`, `src/canvas/audio_pill.rs:58`, `src/chrome/title_bar.rs:309` | flag |
| 16 | ⌄ | Show the toolbar (unfold) | S | `src/chrome/title_bar.rs:237`, `src/chrome/compact.rs:195` | caret-down |
| 17 | ⌃ | Hide/fold the toolbar | S | `src/chrome/ribbon.rs:111`, `src/chrome/ribbon_compact.rs:140`, `src/chrome/compact.rs:195` | caret-up |
| 18 | ▾ | Fold handle of the toolbar / tab chip / pen-kind chevron / new-page menu / speed menu | S | `src/chrome/ribbon_compact.rs:79`, `src/chrome/compact.rs:180`, `src/chrome/nav.rs:250`, `src/chrome/ribbon.rs:253`, `src/canvas/audio_bar.rs:189` | caret-down |
| 19 | ▴ | Status-bar tool menu chevron (“Pen ▴”) | S | `src/chrome/status_bar.rs:149` | caret-up |
| 20 | ‹ › | Scroll the tab pill / the toolbar left or right | S | `src/chrome/title_bar.rs:222`, `src/chrome/title_bar.rs:229`, `src/chrome/ribbon.rs:63`, `src/chrome/ribbon.rs:98` | caret-left / caret-right |
| 21 | ⬆ | An update is available | S | `src/chrome/compact.rs:93`, `src/chrome/compact.rs:288`, `src/chrome/status_bar.rs:99` | arrow-circle-up |
| 22 | ⋯ | More / overflow menu on a phone; page actions; recording menu | S | `src/chrome/compact.rs:251`, `src/chrome/compact.rs:276`, `src/chrome/ribbon_compact.rs:137`, `src/canvas/mod.rs:253`, `src/canvas/audio_bar.rs:165`, `src/canvas/audio_pill.rs:197` | dots-three |
| 23 | (dot) | Save / sync indicator (a bare painted dot with a ring) | D | `src/chrome/compact.rs:162` | cloud-check / cloud-slash / cloud-arrow-up (replace the dot) |
| 24 | Aa | Type tool | T | `src/chrome/ribbon.rs:157`, `src/chrome/ribbon.rs:268`, `src/chrome/ribbon_compact.rs:121`, `src/chrome/status_bar.rs:151` | text-aa |

## Toolbar

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 25 | 🎓 | New lecture | E | `src/chrome/ribbon.rs:152` | graduation-cap |
| 26 | ✏ ✎ | Pen tool; “ink to …” | S | `src/chrome/ribbon.rs:157`, `src/chrome/ribbon_compact.rs:122`, `src/chrome/status_bar.rs:84`, `src/chrome/status_bar.rs:142`, `src/chrome/status_bar.rs:151`, `src/chrome/nav.rs:324`, `src/canvas/mod.rs:590` | pencil-simple |
| 27 | ⌫ | Eraser | S | `src/chrome/ribbon.rs:269`, `src/chrome/ribbon_compact.rs:123`, `src/chrome/status_bar.rs:152` | eraser |
| 28 | ➰ | Select ink (lasso) | E | `src/chrome/ribbon.rs:157`, `src/chrome/ribbon.rs:268`, `src/chrome/status_bar.rs:152` | lasso |
| 29 | ▮ | Highlighter (status-bar tool menu) | S | `src/chrome/status_bar.rs:151` | highlighter |
| 30 | (pens) | Pen case: fountain pen, ballpoint, pencil, calligraphy, marker, highlighter illustrations | D | `src/chrome/mod.rs:451` | keep as illustrations, or Phosphor pen-nib / pencil-simple / marker-circle / highlighter-circle |
| 31 | B I S H </> $x$ | Bold, italic, strikethrough, highlight, code, inline math (ASCII letters styled as icons) | T | `src/chrome/ribbon.rs:172`, `src/chrome/ribbon.rs:173`, `src/chrome/ribbon.rs:174`, `src/chrome/ribbon.rs:175`, `src/chrome/ribbon.rs:176`, `src/chrome/ribbon.rs:177` | text-b, text-italic, text-strikethrough, highlighter, code, function |
| 32 | • 1. | Bulleted / numbered list | T | `src/chrome/ribbon.rs:184`, `src/chrome/ribbon.rs:185` | list-bullets, list-numbers |
| 33 | ☐ | Checkbox list / To-do tag / unchecked box in text | S | `src/chrome/ribbon.rs:186`, `src/chrome/ribbon.rs:202`, `src/chrome/search_tasks.rs:192`, `src/canvas/blocks.rs:306`, `src/canvas/popup.rs:47`, `src/rich.rs:264`, `src/model.rs:189` | square |
| 34 | ☑ | Checklist / all tasks / action items / done box in text | S | `src/chrome/ribbon.rs:214`, `src/chrome/ribbon.rs:228`, `src/chrome/ribbon.rs:509`, `src/chrome/ribbon_compact.rs:153`, `src/chrome/nav.rs:45`, `src/canvas/popup.rs:54`, `src/rich.rs:264`, `src/model.rs:189` | check-square |
| 35 | ❝ | Quote | S | `src/chrome/ribbon.rs:187`, `src/canvas/popup.rs:48` | quotes |
| 36 | ¶ | Normal text / “Notes & pages” settings tab | S | `src/chrome/ribbon.rs:192`, `src/settings.rs:49` | paragraph |
| 37 | H1 H2 | Heading 1 / 2 | T | `src/chrome/ribbon.rs:192` | text-h-one, text-h-two |
| 38 | ? | Question tag | T | `src/chrome/ribbon.rs:202`, `src/canvas/blocks.rs:306`, `src/chrome/ribbon.rs:510` | question |
| 39 | ★ | Important tag; favourite page; gold star overlay on a note | S | `src/chrome/ribbon.rs:202`, `src/chrome/search_tasks.rs:193`, `src/chrome/search_tasks.rs:268`, `src/chrome/nav.rs:62`, `src/chrome/compact.rs:266`, `src/canvas/mod.rs:262`, `src/canvas/blocks.rs:207`, `src/canvas/blocks.rs:306`, `src/model.rs:189` | star (fill) |
| 40 | ☆ | Not a favourite yet | S | `src/chrome/compact.rs:266`, `src/canvas/mod.rs:262` | star (regular) |
| 41 | ▦ | Table / paper background / template | S | `src/chrome/ribbon.rs:229`, `src/chrome/ribbon.rs:253`, `src/chrome/ribbon.rs:260`, `src/chrome/ribbon_compact.rs:154`, `src/chrome/nav.rs:257`, `src/canvas/popup.rs:53`, `src/model.rs:100` | table / grid-four |
| 42 | ▤ | Flashcards / deck | S | `src/chrome/ribbon.rs:508`, `src/chrome/ribbon.rs:561`, `src/chrome/nav.rs:260`, `src/chrome/nav.rs:403`, `src/chrome/nav.rs:404`, `src/canvas/blocks.rs:251`, `src/canvas/deck.rs:56`, `src/canvas/deck.rs:66` | cards |
| 43 | ∑ | Equation | S | `src/chrome/ribbon.rs:233`, `src/chrome/ribbon.rs:526`, `src/chrome/ribbon_compact.rs:156`, `src/canvas/blocks.rs:513`, `src/canvas/popup.rs:52` | sigma |
| 44 | [⋮] {≡ | Matrix / cases equation templates (text drawn as a picture) | T | `src/chrome/ribbon.rs:234`, `src/chrome/ribbon.rs:235`, `src/canvas/blocks.rs:346` | brackets-square / brackets-curly |
| 45 | ✎→A ✎→∑ | Ink to text / ink to math | T | `src/chrome/ribbon.rs:455`, `src/chrome/ribbon.rs:456`, `src/chrome/ribbon.rs:530`, `src/chrome/ribbon.rs:531` | no single icon: compose pencil-simple + arrow-right + text-aa / sigma (or scribble) |
| 46 | 🖼 | Picture | E | `src/chrome/ribbon.rs:238`, `src/chrome/ribbon_compact.rs:158` | image |
| 47 | 📷 | Photo from the camera | E | `src/chrome/ribbon.rs:240`, `src/chrome/ribbon_compact.rs:160` | camera |
| 48 | 📄 | Printout (PDF) / file block | E | `src/chrome/ribbon.rs:244`, `src/chrome/ribbon_compact.rs:165`, `src/canvas/blocks.rs:913` | file-pdf / file |
| 49 | 📎 | Attach file | E | `src/chrome/ribbon.rs:245`, `src/chrome/ribbon_compact.rs:166` | paperclip |
| 50 | 🔗 | Link (block, insert menu, link block) | E | `src/chrome/ribbon.rs:246`, `src/chrome/ribbon_compact.rs:167`, `src/canvas/blocks.rs:951` | link |
| 51 | 🕓 | Date & time / recent page / page history | E | `src/chrome/ribbon.rs:249`, `src/chrome/ribbon_compact.rs:169`, `src/chrome/nav.rs:95`, `src/canvas/mod.rs:87`, `src/canvas/popup.rs:51` | clock |
| 52 | ╱ ↗ ▭ ◯ | Shape tools: line, arrow, box, circle | S | `src/chrome/ribbon.rs:446`, `src/chrome/status_bar.rs:153`, `src/chrome/status_bar.rs:154` | line-segment, arrow-up-right, rectangle, circle |
| 53 | → | Arrow shape (status-bar menu; the ribbon uses ↗ for the same tool) | S | `src/chrome/status_bar.rs:153` | arrow-up-right |
| 54 | 🎨 | Recolour / Appearance settings tab / accent colour picker | E | `src/chrome/ribbon.rs:461`, `src/settings.rs:49`, `src/settings.rs:103` | palette |
| 55 | ⧉ | Duplicate / Copy (button, menu items, selection handle) | S | `src/chrome/ribbon.rs:468`, `src/chrome/ai_pane.rs:120`, `src/canvas/blocks.rs:250`, `src/canvas/blocks.rs:832`, `src/canvas/mod.rs:86`, `src/canvas/ink.rs:41` | copy |
| 56 | ⎘ | Copy (ink, address, LaTeX, text, Markdown) – ⎘ is “next page” in Unicode | S | `src/chrome/ribbon.rs:478`, `src/canvas/blocks.rs:286`, `src/canvas/blocks.rs:289`, `src/canvas/blocks.rs:292`, `src/canvas/blocks.rs:295`, `src/canvas/mod.rs:88` | copy |
| 57 | ⎗ | Paste ink – ⎗ is “previous page” in Unicode | S | `src/chrome/ribbon.rs:500` | clipboard |
| 58 | 💡 | AI: explain | E | `src/chrome/ribbon.rs:511` | lightbulb |
| 59 | ✓ | AI: fix spelling; “Saved”; field check OK; “Done” | S | `src/chrome/ribbon.rs:516`, `src/chrome/compact.rs:153`, `src/chrome/status_bar.rs:94`, `src/chrome/search_tasks.rs:157`, `src/fields.rs:96`, `src/fields.rs:98`, `src/fields.rs:106`, `src/fields.rs:107`, `src/settings.rs:240`, `src/settings.rs:347` | check |
| 60 | ✂ | AI: shorter | S | `src/chrome/ribbon.rs:517` | scissors |
| 61 | ➜ | AI: continue writing | S | `src/chrome/ribbon.rs:518` | arrow-right |
| 62 | ⏰ | Review due cards | E | `src/chrome/ribbon.rs:549` | alarm |
| 63 | ▶ | Play / Study deck / Export-play menu | S | `src/chrome/ribbon.rs:556`, `src/chrome/status_bar.rs:24`, `src/canvas/audio_bar.rs:139`, `src/canvas/deck.rs:44`, `src/canvas/mod.rs:103`, `src/app/recording.rs:32` | play |
| 64 | − + | Zoom out / in, interface smaller / larger, − row, − column, Insert, New deck | T | `src/chrome/ribbon.rs:581`, `src/chrome/ribbon.rs:595`, `src/chrome/ribbon_compact.rs:130`, `src/canvas/blocks.rs:798`, `src/canvas/blocks.rs:799` | minus, plus |
| 65 | ⇔ | Fit width | S | `src/chrome/ribbon.rs:584` | arrows-horizontal |
| 66 | ☀ ☾ | Light / dark mode | S | `src/chrome/ribbon.rs:601` | sun, moon |
| 67 | ⌨ | Keyboard shortcuts | S | `src/chrome/ribbon.rs:624` | keyboard |
| 68 | 🗑 | Delete (pen, ink, deck card, deleted pages, conversation, page, block menu, recording) | E | `src/chrome/ribbon.rs:384`, `src/chrome/ribbon.rs:479`, `src/chrome/ribbon.rs:625`, `src/chrome/ai_pane.rs:33`, `src/chrome/nav.rs:325`, `src/canvas/deck.rs:100`, `src/canvas/ink.rs:41`, `src/canvas/mod.rs:105`, `src/canvas/blocks.rs:338`, `src/canvas/audio_bar.rs:99` | trash |
| 69 | ✍ | Turn recording into text | S | `src/canvas/audio_bar.rs:94` | text-t / note-pencil |
| 70 | 👆 | Tap notes to jump to the audio | E | `src/canvas/audio_bar.rs:193`, `src/canvas/audio_pill.rs:193`, `src/canvas/audio_pill.rs:195` | hand-pointing |

## Navigation

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 71 | ↗ | Jump to a page / link to a page / open picture or file / page-link prefix | S | `src/chrome/nav.rs:22`, `src/canvas/popup.rs:50`, `src/canvas/popup.rs:65`, `src/canvas/blocks.rs:257`, `src/canvas/blocks.rs:283`, `src/rich.rs:249` | arrow-up-right |
| 72 | 🔒 | Locked section / locked page / lock action | E | `src/chrome/nav.rs:148`, `src/chrome/nav.rs:150`, `src/chrome/compact.rs:209`, `src/canvas/mod.rs:846`, `src/locks.rs:425`, `src/model.rs:91` | lock |
| 73 | ⏷ | Notebook switcher chevron | S | `src/chrome/nav.rs:306` | caret-down |
| 74 | (dots) | Section colour dot, page-list colour dot, tour progress dots | D | `src/chrome/nav.rs:248`, `src/chrome/mod.rs:418`, `src/welcome.rs:189` | keep (colour markers) or use Phosphor circle fill |
| 75 | ◂ ▸ | Back / forward between pages (desktop) | S | `src/canvas/mod.rs:174`, `src/canvas/mod.rs:179` | caret-left, caret-right |
| 76 | ↩ | Linked from (backlinks) | S | `src/canvas/mod.rs:79`, `src/canvas/mod.rs:193` | arrow-bend-up-left |
| 77 | ▢ ☰ ▦ ⁘ ◫ ♫ | Paper kinds: plain, ruled, grid, dots, Cornell, music | S | `src/model.rs:100` | file, rows, grid-four, dots-nine, layout, music-notes |
| 78 | ✎ | Rename this notebook | S | `src/chrome/nav.rs:324` | pencil-simple |

## Menus & blocks

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 79 | ↻ | Rotate a quarter turn | S | `src/canvas/blocks.rs:259` | arrow-clockwise |
| 80 | ✥ | Move or resize this page | S | `src/canvas/blocks.rs:277` | arrows-out-cardinal |
| 81 | 🏷 | Tag (submenu) | E | `src/canvas/blocks.rs:305` | tag |
| 82 | ⇄ | Turn into (submenu) | S | `src/canvas/blocks.rs:312` | arrows-left-right |
| 83 | ⇩ ⇪ | Export as PDF / Markdown | S | `src/canvas/mod.rs:90`, `src/canvas/mod.rs:94`, `src/canvas/mod.rs:98`, `src/canvas/mod.rs:102` | export / download-simple |
| 84 | ↺ | Restore this version | S | `src/safety.rs:73` | clock-counter-clockwise |
| 85 | ↧ | Insert an AI answer | S | `src/chrome/ai_pane.rs:112` | arrow-line-down |
| 86 | ➤ | Send (AI chat) | S | `src/chrome/ai_pane.rs:158` | paper-plane-right |
| 87 | ↑ ↓ | Move card up/down; keys hint in popups | S | `src/canvas/deck.rs:101`, `src/canvas/deck.rs:102`, `src/chrome/dialogs.rs:473`, `src/canvas/popup.rs:226` | arrow-up, arrow-down |
| 88 | (note bar) | Note bar: grip, resize, more, delete – drawn, 1.6 px strokes | D | `src/canvas/blocks.rs:26`, `src/canvas/blocks.rs:41` | dots-six-vertical, arrows-horizontal, dots-three, trash (or x) |
| 89 | (lasso knob) | Ink selection: rotate knob + corner handle | D | `src/canvas/ink.rs:46` | keep (manipulation handles) |

## Audio & status

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 90 | ⏸ | Pause | S | `src/chrome/status_bar.rs:24`, `src/canvas/audio_bar.rs:139` | pause |
| 91 | (play/pause/up/down/×/⋯) | Playback pill icons – drawn, 2 px strokes | D | `src/canvas/audio_pill.rs:80`, `src/canvas/audio_pill.rs:88` | play, pause, caret-up, caret-down, x, dots-three |
| 92 | ⟲10 10⟳ -10 +10 | Skip back / ahead 10 s (two different spellings) | T | `src/canvas/audio_bar.rs:199`, `src/canvas/audio_bar.rs:203`, `src/canvas/audio_pill.rs:187`, `src/canvas/audio_pill.rs:188` | skip-back / arrow-counter-clockwise |
| 93 | × | Playback speed suffix (1×) | T | `src/canvas/audio_bar.rs:189` | keep as text |
| 94 | 🔊 | Mini-player: open the page that is playing | E | `src/chrome/status_bar.rs:43` | speaker-high |
| 95 | ✕ | Close (dialogs, panels, mini-player, Clear button of a field) | S | `src/chrome/status_bar.rs:39`, `src/chrome/search_tasks.rs:108`, `src/chrome/search_tasks.rs:169`, `src/chrome/ai_pane.rs:26`, `src/chrome/dialogs.rs:250`, `src/chrome/dialogs.rs:574`, `src/chrome/dialogs.rs:650`, `src/settings.rs:34`, `src/settings.rs:48`, `src/welcome.rs:229`, `src/welcome.rs:272`, `src/safety.rs:27`, `src/safety.rs:276`, `src/fields.rs:165` | x |
| 96 | 🔄 | Sync status / Sync settings tab | E | `src/chrome/compact.rs:154`, `src/chrome/compact.rs:156`, `src/chrome/compact.rs:157`, `src/chrome/compact.rs:158`, `src/chrome/status_bar.rs:115`, `src/chrome/status_bar.rs:119`, `src/chrome/status_bar.rs:121`, `src/chrome/status_bar.rs:123`, `src/settings.rs:49` | arrows-clockwise / cloud-arrow-up |
| 97 | ⚠ | Warning / error prefix of toasts, status messages and labels (59 lines in 22 files, `glyph_scan.py --lines` lists them; a dozen sample sites here) | S | `src/chrome/compact.rs:153`, `src/chrome/compact.rs:155`, `src/chrome/status_bar.rs:94`, `src/chrome/status_bar.rs:117`, `src/chrome/nav.rs:78`, `src/canvas/blocks.rs:883`, `src/canvas/blocks.rs:905`, `src/fields.rs:99`, `src/settings.rs:241`, `src/safety.rs:256`, `src/app/frame.rs:319`, `src/lib.rs:428` | warning |
| 98 | ⏱ ☕ | Focus timer / break | S | `src/chrome/status_bar.rs:234`, `src/chrome/status_bar.rs:239`, `src/chrome/compact.rs:281`, `src/chrome/compact.rs:282` | timer, coffee |
| 99 | 🎉 | Empty-state celebration (no tasks / all cards done) | E | `src/chrome/search_tasks.rs:121`, `src/chrome/dialogs.rs:264` | confetti |
| 100 | (mic badge) | Microphone dialog illustration: circle + mic body + arc | D | `src/chrome/dialogs.rs:195`, `src/chrome/dialogs.rs:200` | microphone (large) |
| 101 | (grabber, chevron) | Phone sheet grab bar; writing-mode handle chevron | D | `src/chrome/ribbon_compact.rs:193`, `src/chrome/writing.rs:100` | keep / caret-down |

## Dialogs & fields

| # | Glyph | Meaning | Kind | Where (file:line) | Suggested Phosphor |
|--:|:--|:--|:-:|:--|:--|
| 102 | 📋 | Paste (secret/URL fields) | E | `src/fields.rs:157` | clipboard-text |
| 103 | 👁 🙈 | Show / hide a password or key | E | `src/fields.rs:170`, `src/canvas/mod.rs:858` | eye, eye-slash |
| 104 | 💾 | “Your data” settings tab | E | `src/settings.rs:49` | floppy-disk / database |
| 105 | ✉ | Send feedback | S | `src/welcome.rs:307` | envelope-simple |
| 106 | 📋 … (tab icons) | Settings tab icons are painted text at 14 pt (🎨 ✏ ¶ ✦ 💾 🔄) | E | `src/settings.rs:49` | palette, pencil-simple, paragraph, sparkle, database, arrows-clockwise |
| 107 | • (bullet) | Bullet in rendered notes / AI answers (text glyph + two spaces) | T | `src/rich.rs:262` | keep text, but draw it as a shape aligned to the first line |
| 108 | … | Ellipsis in labels (“Add a key…”, “Page history…”) | T | — | keep (typography, not an icon) |

## Added after the audited commit (not in the totals, not screenshotted)

The Share dialog (#23, `04a2fe4`) landed while the audit was running. It uses the same glyph habits and must be part of the swap: `✕` close (`src/chrome/share.rs:42`, the same text-button pattern as the dialogs), `🔒` (`src/chrome/share.rs:84`, locked section), `＋` full-width plus (`src/chrome/share.rs:99`), `↳` sub-page marker (`src/chrome/share.rs:101`), `→` path separator (`src/chrome/share.rs:119`), and the item-kind glyphs `🔗` link, `🖼` image, `🖨` printout, `📎` file, `¶` text (`src/share.rs:43-47`). `python3 docs/visual-audit/harness/glyph_scan.py` lists them.

## Not icons (left alone)

- `src/math.rs`, `src/hw.rs`, the LaTeX symbol palette in `src/canvas/blocks.rs:345-350` and the preview table in `src/chrome/search_tasks.rs:36-41` hold maths symbols (∑ ∫ ≤ → …): these are *content* (equation palette and recogniser output), keep them as text in a maths-capable font.
- `src/i18n_table.rs` has 171 table lines that contain a symbol glyph: English UI strings are the translation **keys**, so `"✦  Assistant"`, `"⚠ Not saved"`, `"⋯  Page actions"` are keys in en/de/fr. Moving a glyph out of a label means changing the key in the table, in the call site and in the click-through tests that find controls by label (`src/headless.rs`: `h.click("⚙")`, `"⋯"`, `"Home ▾"`, …).
- `src/export.rs` (PDF text: `•`, `€`, `™`) and `README`/`CHANGELOG`/What's-new text (`▸`, `⋯`, `⌃` inside sentences) are prose.
- `▸` as a breadcrumb separator in help text and error messages (“Settings ▸ AI”, 25 lines) and `…` (67 lines) are typography; swap `▸` only if the icon set gets a chevron that fits inline.
