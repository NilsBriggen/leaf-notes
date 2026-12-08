# Leaf Notes visual audit (V0)

Kanban `t_55783c81` · audited commit `11c162d` (main after #21; line numbers re-anchored to `04a2fe4`, the Share dialog #23 is not audited, see ICON_INVENTORY.md) · 2026-12-08 · by @murphy · input for the V1 design system (`t_0a7267f7`).

Nils's complaint, in his words: “A lot of stuff is not aligned, not centered, icons are mixed between professional looking and improvised unicode characters.” This audit finds the concrete places, with the file and line that draws each one.

**Result: 109 defects in 14 areas, 108 icon rows (`ICON_INVENTORY.md`).** Counts by type: alignment / centring 21, icon style 40, size / spacing / radius / colour 42, text clipped / cramped 6.

| Area | Defects | A align | I icon | S size/spacing | T text |
|:--|--:|--:|--:|--:|--:|
| [TB](#tb) Title bar, touch layout (Tab S11 both ways, phone) | 12 | 2 | 5 | 4 | 1 |
| [DB](#db) Title bar, desktop layout (mouse, 1440x900) | 6 | 0 | 3 | 3 | 0 |
| [TO](#to) Toolbar / ribbon (tablet and desktop) | 12 | 3 | 4 | 4 | 1 |
| [PH](#ph) Phone tool strip and More sheet (411x891) | 4 | 1 | 1 | 2 | 0 |
| [PG](#pg) Page header and page card | 9 | 4 | 3 | 1 | 1 |
| [NV](#nv) Navigation panels (notebook switcher, sections, page list) | 8 | 2 | 3 | 2 | 1 |
| [ST](#st) Status bar, mini-player and focus timer (desktop) | 5 | 0 | 3 | 2 | 0 |
| [AU](#au) Audio: recording pill, playback pill, classic bar | 8 | 2 | 4 | 2 | 0 |
| [DL](#dl) Dialogs, sheets and Settings | 13 | 2 | 4 | 6 | 1 |
| [AI](#ai) Assistant pane | 7 | 2 | 1 | 3 | 1 |
| [SR](#sr) Search, tasks and tag filter panels | 3 | 0 | 2 | 1 | 0 |
| [MN](#mn) Menus and popups | 8 | 2 | 2 | 4 | 0 |
| [BK](#bk) Canvas: note bar, ink selection, deck, tables, checklists | 8 | 0 | 4 | 4 | 0 |
| [SY](#sy) Cross-cutting (the root causes behind the lists above) | 6 | 1 | 1 | 4 | 0 |
| **Total** | **109** | 21 | 40 | 42 | 6 |

## Top findings (what to fix first)

1. **Centring is by luck of the font.** Every icon is a text glyph painted with `CENTER_CENTER` at a hand-computed offset (SY-5). On the Tab S11 title row the icon centres range from 24 to 29.5 dp on a 26-dp centre line (TB-1), the page title sits 6 dp above its own ☆ / ⋯ (PG-1), and the title is 16 dp left of the first note (PG-2). An *icon button* helper (fixed square, icon centred by geometry, not by font metrics) removes the whole class.
2. **One meaning, many glyphs; one glyph, many meanings.** Delete is 🗑 ×9 and ✕ drawn once; Copy is ⧉ and ⎘ (a “next page” symbol); ☰ is both “notebooks” and “outline”; ⋯ exists in five sizes; fold/unfold has four chevron styles (TB-6). The inventory is organised by meaning so each row becomes one named icon.
3. **The icon set is the font stack.** Four font sources decide size, weight and whether the glyph exists at all (SY-1). The stock CI render already shows missing-glyph boxes; Nils's tablet shows the Android font's version. A single embedded icon font fixes this, and also lets the translation keys lose their glyphs (SY-2: 171 table lines).
4. **Sizes and colours have no tokens** (SY-3, SY-4): 20 corner radii, 16 text sizes, five reds, four golds. The design system card needs a size scale and colour roles before any screen is touched.
5. **Hidden controls.** On the Tab S11 in landscape, the last 3 of 8 pen colours, the shape tools and ink-to-text are off-screen in the Draw tab; in portrait the whole second half of View is (TO-5). Not a bug of alignment, but the toolbar can't be redesigned without deciding what stays visible.

## How this was made (reproducible)

- **Renderer:** the headless path of #6 (`--size`, `--ppp`, `--touch`) draws one default screen. The audit needs every dialog, menu and popup, so it drives the real app through the click-through harness of `src/headless.rs` (`Harness`, accessibility-tree clicks) with `harness/au_shots.rs`: **88 scenes × 4 devices = 352 pictures** (`shots/<device>/<scene>.png`). The harness is not part of the app; to re-run it `include!` `harness/au_all.rs` at the top of `mod clickthrough` in `src/headless.rs` (see `README.md`). No product code is changed by this PR.
- **Devices:** `tab-land` 1280×800 dp touch, `tab-port` 800×1280 dp touch, `phone` 411×891 dp touch, `desktop` 1440×900 dp mouse. The committed pictures are 1 px per dp, palette-quantised (about 14 MB for all of them); `shots/hires/` has twelve key screens at the real density (2.0 / 2.625).
- **Fonts:** the committed pictures use this machine's fonts (Noto Sans, DejaVu), which is how the desktop app runs; the Android build uses the device's fonts. The stock `--screenshot` run uses only egui's bundled fonts (`shots/stock-headless-*.png`, same screen) and shows how much the glyphs depend on the font. Check any “renders as a box” finding on the tablet before relying on it.
- **Measurements** (centres, edges) are pixel measurements on the 1x / 2x pictures; findings without a picture say `code` as evidence: found by reading the code, not yet seen.
- **Not captured:** the note's “More” menu (`block_menu`, blocks.rs:239-340) could not be opened headless (the press on the floating bar drops the editor's focus first); it was audited from the code and from the page menu, which shares its pattern. Sync status variants were drawn with `persist = true` against a scratch data dir (`LEAFNOTES_DATA`), never the real one. Light mode only except the `dark-*` scenes.

Legend: **A** alignment / centring · **I** icon style · **S** size, spacing, radius, colour consistency · **T** text clipped / cramped. Evidence: `tab-land/home` = `shots/tab-land/home.png`; `hires/…` = `shots/hires/….png`.


## TB

### Title bar, touch layout (Tab S11 both ways, phone)

Screens: `tab-land/home-nav-hidden`, `tab-land/home`, `tab-port/home`, `phone/home`, `phone/overflow`, `tab-land/tab-chip`, `tab-land/toast-warn`, `hires/tab-land-home-nav-hidden`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| TB-1 | A | Icons are not centred on the row. Measured on the 1x tab-land picture (row centre y = 26): ☰ ⚙ ⛶ at 26.0, ? 26.5, 🔍 25.5, but ↶ ↷ at 24.0 (2 dp high) and the ⌄ chevron at 29.5 (3.5 dp low). | `src/chrome/compact.rs:89`, `src/chrome/compact.rs:90`, `src/chrome/title_bar.rs:237` | `tab-land/home-nav-hidden` |
| TB-2 | S | Six different glyph sizes in one row of identical 44-dp targets: ☰ 18, ⚙ ⛶ ? 17, ✦ 🔍 ⬆ 16, ↶ ↷ 20, 🎙 19, ⋯ 22 pt. The painted glyph heights measure 8 dp (↶) to 14 dp (⚙ ⛶), so the visual weight is uneven. | `src/chrome/compact.rs:49`, `src/chrome/compact.rs:76-80`, `src/chrome/compact.rs:87-93`, `src/chrome/compact.rs:142`, `src/chrome/compact.rs:251` | `hires/tab-land-home-nav-hidden` |
| TB-3 | I | Four looks side by side: heavy grey filled glyphs (☰ ⚙ ⛶), hairline outlines (🔍 ↶ ↷ ?), a teal ✦ on a white disc, and a red-outlined “● Rec” pill. The disc around ✦ is the only icon with a container. | `src/chrome/compact.rs:80-84`, `src/chrome/compact.rs:136-140` | `hires/tab-land-home-nav-hidden` |
| TB-4 | I | ⋯ is drawn in full text colour while ☰ ⚙ ⛶ ? 🔍 use the weak grey, so on a phone the overflow glyph is the darkest and biggest thing in the row. | `src/chrome/compact.rs:251 (vs :49`, `:76-78`, `:87)` | `phone/home` |
| TB-5 | S | The save/sync state is a bare 10-dp dot with a hairline ring, 16 dp to the left of Record. When it is red (not saved / sync error) it is the same red family as the Record button's ● and reads as a recording light; Nils's own screenshot shows the teal ring variant floating alone in the same gap. | `src/chrome/compact.rs:162-163`, `src/chrome/compact.rs:97` | `tab-land/home-nav-hidden` |
| TB-6 | I | Three chevron styles (plus a fourth drawn one) for one action, fold/unfold the toolbar: ⌄ in the title bar, ⌃ in three places, a solid ▾ in the handle that hangs from the page, and a drawn 2-dp chevron line on the writing-mode handle. | `src/chrome/title_bar.rs:237`, `src/chrome/ribbon.rs:111`, `src/chrome/ribbon_compact.rs:79`, `src/chrome/ribbon_compact.rs:140`, `src/chrome/writing.rs:100` | `tab-land/home-nav-hidden` |
| TB-7 | S | The ⌄ is about 3 dp tall and 8 dp wide in grey on grey inside its 44-dp target: practically invisible, while the handle under it (a second control for the same action) is the visible one. | `src/chrome/title_bar.rs:237` | `hires/tab-land-home-nav-hidden` |
| TB-8 | T | On a phone the page title is clipped mid-word with no ellipsis or fade (“Signals & Syst”): the field gets whatever the chip, dot, mic and ⋯ leave over. | `src/chrome/compact.rs:204-223` | `phone/home` |
| TB-9 | I | Phone Record is a red 🎙 next to the red save dot (two red things). On this host's font the 🎙 renders as an outlined rectangle that looks like a handset, not a microphone. | `src/chrome/compact.rs:142`, `src/chrome/compact.rs:162` | `phone/home` |
| TB-10 | I | Record is drawn three ways: a framed pill “● Rec” (tablet), an icon-only 🎙 (phone), and an unframed red “●  Record” (desktop, see DB). The ● is a text glyph followed by spaces, so its gap to the word depends on the font. | `src/chrome/compact.rs:136-142` | `tab-land/home-nav-hidden` |
| TB-11 | S | Severity of a toast is a text prefix: the toast colours itself by `starts_with('⚠')` and 52 lines put “⚠ ” into the message. The icon cannot be swapped without touching every message. | `src/chrome/compact.rs:301`, `src/chrome/compact.rs:335` | `tab-land/toast-warn` |
| TB-12 | A | Two controls for the same action about 150 dp apart: the ⌄ in the title bar and the handle at the top of the page both unfold the toolbar; neither lines up with the other or with the tab pill. | `src/chrome/title_bar.rs:237`, `src/chrome/ribbon_compact.rs:69-79` | `tab-land/home-nav-hidden` |

## DB

### Title bar, desktop layout (mouse, 1440x900)

Screens: `desktop/home`, `desktop/tab-draw`, `desktop/lecture-classic-bar`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| DB-1 | S | The row has three heights: Record 32, Assistant 34, search pill 34, logo tile 34, and icon buttons at the 26-dp default, all centred on one line. | `src/chrome/title_bar.rs:162`, `src/chrome/title_bar.rs:84`, `src/chrome/title_bar.rs:108`, `src/chrome/title_bar.rs:54` | `desktop/home` |
| DB-2 | S | The magnifier is 13 pt inside the search pill and 15 pt when the pill collapses to a button. | `src/chrome/title_bar.rs:113`, `src/chrome/title_bar.rs:103` | code |
| DB-3 | I | ↶ ↷ are hairline arrows at 16 pt next to heavy filled ⚙ ? ☰ at 16/17 pt. | `src/chrome/title_bar.rs:140-143`, `src/chrome/title_bar.rs:73-76`, `src/chrome/title_bar.rs:48` | `desktop/home` |
| DB-4 | I | “●  Record” is plain red text without a frame on desktop (framed pill on a tablet), next to the outlined “✦  Assistant” pill: the two right-hand actions use different button styles. | `src/chrome/title_bar.rs:156-163`, `src/chrome/title_bar.rs:80-84` | `desktop/home` |
| DB-5 | S | Three nested radii in one control: search pill 17, its “Ctrl F” keycap 5, and the Assistant pill 17; the toolbar's buttons below use 6. | `src/chrome/title_bar.rs:111`, `src/chrome/title_bar.rs:117`, `src/chrome/title_bar.rs:83` | `desktop/home` |
| DB-6 | I | “✦  Assistant” is a glyph plus two spaces typed into the label, so the icon/label gap follows the font's space width. | `src/chrome/title_bar.rs:30`, `src/chrome/title_bar.rs:80` | `desktop/home` |

## TO

### Toolbar / ribbon (tablet and desktop)

Screens: `tab-land/home`, `tab-land/tab-insert`, `tab-land/tab-draw`, `tab-land/tab-ai`, `tab-land/tab-study`, `tab-land/tab-view`, `tab-land/tab-eraser`, `tab-land/tab-highlighter`, `tab-land/tab-selection`, `tab-land/tab-shape`, `tab-port/tab-draw`, `tab-port/tab-view`, `desktop/tab-draw`, `hires/tab-land-tab-draw`, `hires/tab-land-tab-insert`, `hires/tab-land-tab-view`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| TO-1 | I | `rbtn` paints every icon at a fixed y with an 18-pt font, so the glyph's own font decides its size: the View tab has ☾ (Dark mode) at about half the size of ⛶ (Focus) and ☰ (Notebooks) beside it. | `src/chrome/mod.rs:49-71`, `src/chrome/ribbon.rs:601`, `src/chrome/ribbon.rs:608`, `src/chrome/ribbon.rs:612` | `hires/tab-land-tab-view` |
| TO-2 | I | Text pretending to be icons sits in the same rows as glyph icons: “Aa”, “[⋮]”, “{≡”, “✎→A”, “✎→∑”, “−”, “+”, “100%”, “?”, “B I S H </> $x$ • 1. ❝ ¶ H1 H2”. The tab-insert Equation / Matrix / Cases trio are three different styles (∑ glyph, bracket text, brace text). | `src/chrome/ribbon.rs:157`, `src/chrome/ribbon.rs:172-192`, `src/chrome/ribbon.rs:234-235`, `src/chrome/ribbon.rs:455-456`, `src/chrome/ribbon.rs:581-596` | `hires/tab-land-tab-insert` |
| TO-3 | I | Draw tab mixes four icon sources in one strip: “Aa” text, ➰ and ⌫ font glyphs, and six hand-drawn pen illustrations (the only icons with colour and detail). | `src/chrome/ribbon.rs:157`, `src/chrome/ribbon.rs:269`, `src/chrome/mod.rs:438-493` | `hires/tab-land-tab-draw` |
| TO-4 | S | Two icon+label button implementations with different metrics: `rbtn` 18 pt icon at +17 / 11 pt label at -10 / radius 6, and the phone `strip_btn` 19 pt at +15 / 10.5 pt at -8 / radius 8; `sbtn` (the 12 text-format buttons) is a third, 28x22. | `src/chrome/mod.rs:49-71`, `src/chrome/ribbon_compact.rs:23-39`, `src/chrome/mod.rs:150-153` | code |
| TO-5 | A | Hidden content: on a 1280-dp Tab S11 the Draw tab's controls reach x = 1891 dp, so the last 3 of 8 colours, the delete-pen button, Line / Arrow / Box / Circle and Ink-to-text / Ink-to-math are behind a faded edge; on the 800-dp portrait View tab everything after “Smaller” is hidden (Reset, Larger, Dark mode, Focus, Notebooks, Assistant, Shortcuts, Deleted). Compact chrome hides the scroll bar, so the fade is the only hint. | `src/chrome/ribbon.rs:52-100` | `tab-land/tab-draw` |
| TO-6 | A | The fold ⌃ sits at the top edge of the toolbar card (y ≈ 68 dp) while the buttons' centre line is at y ≈ 97 dp; it is not centred on the card. | `src/chrome/ribbon.rs:111`, `src/chrome/ribbon.rs:45` | `tab-land/tab-insert` |
| TO-7 | S | The colour well is a 44x44 rounded square (egui's colour button) beside 18-dp round swatches; the current-colour square is darker and a different shape from the swatches it sits among. | `src/chrome/ribbon.rs:340`, `src/chrome/ribbon.rs:374`, `src/chrome/mod.rs:117-131` | `tab-land/tab-draw` |
| TO-8 | S | Sliders (Size, Smooth) are egui defaults grown to a 44-dp interact size: a tall rounded-rectangle knob on an 8-dp track, unlike every other control. Same widget in Settings ▸ Interface size and in the audio pill scrubber. | `src/chrome/mod.rs:140-147`, `src/chrome/ribbon.rs:325`, `src/chrome/ribbon.rs:348`, `src/canvas/audio_pill.rs:178-180` | `hires/tab-land-tab-draw` |
| TO-9 | A | AI tab: the prompt field and the “Σ Insert equation” button are stacked at 44 dp each, so the group is about 90 dp tall next to 52-dp icon groups and its button touches the bottom edge of the card. | `src/chrome/ribbon.rs:526` | `tab-land/tab-ai` |
| TO-10 | T | AI tab status “○ No key yet” and the model name are 11.5 / 10 pt, top-aligned beside the ⚙ Settings button, not aligned with the 11-pt labels of the buttons around them. | `src/chrome/ribbon.rs:534-538` | `tab-land/tab-ai` |
| TO-11 | S | Group dividers are 9 dp wide and `h + 12` tall on desktop but `h` on touch (no captions), so the same divider has two lengths; captions are 10.5 pt, touch has none. | `src/chrome/mod.rs:156-173` | code |
| TO-12 | I | Overflow chevrons ‹ › are 17-pt text in 28-dp pills (toolbar) and 15-pt text in 20x26 pills (tab pill): two sizes for the same cue. | `src/chrome/ribbon.rs:63`, `src/chrome/ribbon.rs:98`, `src/chrome/title_bar.rs:222`, `src/chrome/title_bar.rs:229` | code |

## PH

### Phone tool strip and More sheet (411x891)

Screens: `phone/tab-draw`, `phone/tab-insert`, `phone/insert-menu`, `phone/ribbon-sheet`, `hires/phone-tab-draw`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| PH-1 | I | The six strip cells are “Aa” (text), ✏ (heavy), ⌫ (outlined), ↶ (hairline), “+” (ASCII) and “⋯” (text dots) at 19 pt: three very different stroke weights in one row. | `src/chrome/ribbon_compact.rs:119-137` | `hires/phone-tab-draw` |
| PH-2 | A | The ⌃ fold button is a bare 16-pt glyph without a label at the far right, not a cell: its centre is 22 dp from the card edge while the cells are centred on one-sixth widths. | `src/chrome/ribbon_compact.rs:138-142` | `phone/tab-draw` |
| PH-3 | S | The Insert popup uses a fixed icon column (labels line up), but the overflow, page-actions and navigation menus use “glyph  label” strings (labels do not line up): two menu styles in one app. | `src/chrome/ribbon_compact.rs:149-170`, `src/chrome/compact.rs:258-294` | `phone/insert-menu` |
| PH-4 | S | The Insert popup has no icon for “Code” other than the ASCII `{}`, and “Printout” (📄) and “Picture” (🖼) render at different sizes in the same column. | `src/chrome/ribbon_compact.rs:152-169` | `phone/insert-menu` |

## PG

### Page header and page card

Screens: `tab-land/home`, `tab-land/home-nav-hidden`, `tab-land/locked-page`, `hires/tab-land-home-nav-hidden`, `tab-land/note-bar`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| PG-1 | A | The page title is not centred with its own header: ink centre 113 dp vs ☆ and ⋯ centres at 119 dp (measured, tab-land 2x), 6 dp higher; the title field and the right-to-left button row do not share a centre line. | `src/canvas/mod.rs:211-223`, `src/canvas/mod.rs:252-268` | `hires/tab-land-home-nav-hidden` |
| PG-2 | A | The title's left edge is 16 dp right of the first note's left edge (x = 56 vs 40 on the 1x picture): the header uses a 40-dp margin for the ruled margin line, notes start at +24. | `src/canvas/mod.rs:162`, `src/canvas/mod.rs:247 (block x = 24)` | `tab-land/home-nav-hidden` |
| PG-3 | I | The three header actions have three weights: ☆ is a thin weak-grey outline at 18 pt, ⋯ is bold text-colour dots at 18 pt, ☰ (outline, only when the page has headings) is 16 pt. | `src/canvas/mod.rs:253-262` | `tab-land/home` |
| PG-4 | S | One icon, five sizes: ⋯ is 18 pt in the page header, 22 pt in the phone title row, 17 pt in the recording bar, a drawn 1.9-dp-radius dot row in the pill and a 1.7-dp one in the note bar. | `src/canvas/mod.rs:253`, `src/chrome/compact.rs:251`, `src/canvas/audio_bar.rs:165`, `src/canvas/audio_pill.rs:98`, `src/canvas/blocks.rs:38` | code |
| PG-5 | I | Desktop-only ◂ ▸ page-history arrows are 12-pt text triangles, yet another chevron family next to ⌄ ⌃ ▾ ‹ ›. | `src/canvas/mod.rs:174`, `src/canvas/mod.rs:179` | code |
| PG-6 | A | In the locked view the password field is left-aligned while the heading and the Unlock button are centred: the field's centre is about 65 dp left of theirs (the field + eye row is a plain `horizontal` inside `vertical_centered`). | `src/canvas/mod.rs:852-863`, `src/canvas/mod.rs:844` | `tab-land/locked-page` |
| PG-7 | I | The locked view's 🔒 is requested at 46 pt (its drawn size follows the emoji font) and the show/hide 👁 / 🙈 is a tiny frameless glyph about 32 dp right of the field's edge, detached from it. | `src/canvas/mod.rs:846`, `src/canvas/mod.rs:858` | `tab-land/locked-page` |
| PG-8 | A | The gold ★ of an “Important” note hangs in the left margin 16 pt, hard-coded gold, roughly 14 dp above the vertical centre of the equation it belongs to. | `src/canvas/blocks.rs:207` | `tab-land/home` |
| PG-9 | T | Breadcrumb “STUDY · LECTURES · date” is 10.5 pt with 1.2-dp letter spacing above a 20-24 pt title; it is the smallest, widest-tracked text on the page and disappears in compact layouts. | `src/canvas/mod.rs:184-189` | `tab-land/home` |

## NV

### Navigation panels (notebook switcher, sections, page list)

Screens: `tab-land/home`, `tab-land/nav`, `tab-land/menu-notebook`, `tab-land/menu-newpage-nav`, `tab-land/ctx-page`, `tab-land/ctx-section`, `phone/nav`, `hires/tab-land-home-nav-hidden`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| NV-1 | A | Three left edges in the section column (1x): “SECTIONS” caption at x = 14, “All tasks” icon at 22, section dots at 26; the selected section card spans 14-194 so its content is inset 12 dp while the caption is inset 0. | `src/chrome/nav.rs:45`, `src/chrome/mod.rs:396-416` | `hires/tab-land-home-nav-hidden` |
| NV-2 | A | Three right edges: the “+” after SECTIONS at 171, the “· 4” task count at 186 (rect.right - 8), the card edge at 194. | `src/chrome/nav.rs:45-55` | `hires/tab-land-home-nav-hidden` |
| NV-3 | T | The page-list header is built right-to-left, so “Lectures” gets what “+ Page” and ▾ (44-dp targets) leave and truncates to “Lect…” in a 236-dp column with room to spare. | `src/chrome/nav.rs:243-263` | `tab-land/home` |
| NV-4 | S | Three row styles stacked in 120 dp: a framed combo (notebook, 40 dp), an unframed text button (“↗ Jump to a page…”, 30 dp, weak text) and a painted hover row (“☑ All tasks”, 30 dp): different heights, fills and radii (8 / none / 8). | `src/chrome/nav.rs:19-60`, `src/chrome/nav.rs:300-312` | `tab-land/home` |
| NV-5 | I | Three colour markers for one concept: a 24-dp rounded-square initial badge (notebook), a 10-dp circle (section row) and a 10-dp circle in the page-list header, plus a 4-dp rounded square in the notebook palette. | `src/chrome/nav.rs:300-306`, `src/chrome/mod.rs:418`, `src/chrome/nav.rs:248`, `src/chrome/nav.rs:329` | `tab-land/menu-notebook` |
| NV-6 | I | Dropdown indicators: ⏷ in the notebook switcher, ▾ for new page, ▾ in the tab chip, ▴ in the status bar and egui's own triangle in combo boxes and submenus. | `src/chrome/nav.rs:306`, `src/chrome/nav.rs:250`, `src/chrome/compact.rs:180`, `src/chrome/status_bar.rs:149` | `tab-land/menu-newpage-nav` |
| NV-7 | S | Two selection styles: the selected section is a white raised card with a drop shadow (offset 1.5, alpha 14), the selected page is a flat tinted fill, both radius 10. The shadow shows as a ragged hairline under the card at 2x. | `src/chrome/mod.rs:405-413` | `hires/tab-land-home-nav-hidden` |
| NV-8 | I | The page-list header has the section's colour dot, a serif 18-pt name, an accent “+ Page” text button and a ▾ text button: icon-less text buttons that read as labels. | `src/chrome/nav.rs:243-263` | `tab-land/home` |

## ST

### Status bar, mini-player and focus timer (desktop)

Screens: `desktop/home`, `desktop/lecture-classic-bar`, `tab-land/status-focus-timer`, `tab-land/status-sync-err`, `tab-land/status-sync-ok`, `tab-land/status-update`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| ST-1 | I | The desktop mini-player draws ▶ ⏸ ✕ 🔊 as text; the playback pill that replaces it on touch draws the same controls as vector shapes. | `src/chrome/status_bar.rs:14-50`, `src/canvas/audio_pill.rs:80-99` | `desktop/lecture-classic-bar` |
| ST-2 | I | A third set of tool glyphs in the status-bar tool menu: ▮ Highlighter, → Arrow, ✏ Pen, ◯ Circle (the toolbar uses pen art, ↗ for Arrow). | `src/chrome/status_bar.rs:149-154`, `src/chrome/ribbon.rs:446` | code |
| ST-3 | S | All status text is 11.5 pt weak; the sync pill (🔄 ⚠ + text) and “⚠ Not saved” are text with a glyph prefix, so their colour (accent / warn / danger) is the only state cue. | `src/chrome/status_bar.rs:94-123` | `tab-land/status-sync-err` |
| ST-4 | I | Undo/redo chips and the focus timer are glyph + word in accent text: “↶ Undo”, “↷ Redo”, “↶ Undo delete”, “⏱ Focus 24:59 ■”, “☕ Break”. | `src/chrome/status_bar.rs:179`, `src/chrome/status_bar.rs:189`, `src/chrome/status_bar.rs:234-239` | `tab-land/status-focus-timer` |
| ST-5 | S | Phone counters use a different unit style: “98w · 9n · 3✎” instead of words/notes/strokes. | `src/chrome/status_bar.rs:84` | code |

## AU

### Audio: recording pill, playback pill, classic bar

Screens: `tab-land/lecture-recorded`, `tab-land/lecture-playback`, `tab-land/lecture-playback-open`, `tab-land/lecture-recording-live`, `tab-land/lecture-classic-bar`, `tab-land/writing-mode-playback`, `hires/tab-land-lecture-playback-open`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| AU-1 | I | Two vector icon sets with different strokes: the pill's `Glyph` (2.0-px lines, dot radius 1.9, ✕ half-size 4.5) and the note bar's `BarIcon` (1.6-px lines, dot radius 1.7 / 1.5, ✕ half-size 4.5). | `src/canvas/audio_pill.rs:82-99`, `src/canvas/blocks.rs:26-53` | code |
| AU-2 | I | The recording pill mixes a text ●/○ and monospace time, a font glyph ⚑ at 17 pt and a drawn ■ rectangle 11x11. | `src/canvas/audio_pill.rs:54-61` | `tab-land/lecture-recording-live` |
| AU-3 | I | Skip 10 s is spelled three ways: “-10 / +10” words in the pill, “⟲10 / 10⟳” in the classic bar, arrows “(←)(→)” in the tooltips. | `src/canvas/audio_pill.rs:187-188`, `src/canvas/audio_bar.rs:199`, `src/canvas/audio_bar.rs:203` | `tab-land/lecture-playback-open` |
| AU-4 | I | The “tap notes to jump” toggle is an 👆 emoji inside a pill of vector icons. | `src/canvas/audio_pill.rs:193-195`, `src/canvas/audio_bar.rs:193` | `tab-land/lecture-playback-open` |
| AU-5 | A | Three left insets in the open pill: scrubber 16 dp, its “/ 01:35” caption +10, skip row 6 dp, main row 0. | `src/canvas/audio_pill.rs:174-186` | `hires/tab-land-lecture-playback-open` |
| AU-6 | S | One container, three radii: pill 16, open card 20, “jump on” highlight 12 (and the hover wash 16). | `src/canvas/audio_pill.rs:107`, `src/canvas/audio_pill.rs:194`, `src/canvas/audio_pill.rs:244` | `tab-land/lecture-playback-open` |
| AU-7 | A | The running time is centred in an 88-dp box and then pushed 4 dp right, so it is not centred between the pill's left end and ⚑. | `src/canvas/audio_pill.rs:55` | `tab-land/lecture-recording-live` |
| AU-8 | S | Three reds for “recording”: (220,50,47) on the Record button, (200,40,38) in the recording pill, the theme's `danger_color` (200,55,45 / 240,105,95) in the save dot and warnings. | `src/chrome/compact.rs:120`, `src/chrome/title_bar.rs:147`, `src/canvas/audio_pill.rs:44`, `src/chrome/mod.rs:27-36` | `tab-land/lecture-recording-live` |

## DL

### Dialogs, sheets and Settings

Screens: `tab-land/set0` … `set5`, `tab-land/help`, `tab-land/history`, `tab-land/compare`, `tab-land/study`, `tab-land/study-answer`, `tab-land/lock-prompt`, `tab-land/tour0` … `tour4`, `tab-land/news`, `tab-land/bin`, `tab-land/shortcuts`, `tab-land/restore`, `tab-land/drop-pdf`, `tab-land/ink-review`, `tab-land/mic`, `tab-land/transcribe`, `tab-land/sync-ask`, `tab-land/crash`, `tab-land/switcher`, `tab-land/commands`, `phone/set0`, `phone/study`, `hires/tab-land-set0`, `hires/phone-set0`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| DL-1 | S | Three corner radii for dialogs (sheet default 18, 16 for Switcher / Commands / Ink review, 20 for the tour) and six inner margins (12, 14, 16, 20, 22, 24). | `src/chrome/sheet.rs:40`, `src/chrome/dialogs.rs:444`, `src/chrome/dialogs.rs:505`, `src/welcome.rs:96`, `src/settings.rs:22`, `src/safety.rs:21`, `src/chrome/dialogs.rs:191` | `tab-land/set0` |
| DL-2 | I | Eight copy-pasted ✕ buttons (15 pt text, 44-dp) close dialogs; the same glyph means Clear in a field and Close in a panel. | `src/chrome/dialogs.rs:250`, `src/chrome/dialogs.rs:574`, `src/chrome/dialogs.rs:650`, `src/settings.rs:34`, `src/welcome.rs:229`, `src/welcome.rs:272`, `src/safety.rs:27`, `src/safety.rs:276`, `src/fields.rs:165` | `tab-land/help` |
| DL-3 | A | Close ✕ is not on the title's margin: in Settings the ✕ glyph ends about 41 dp from the dialog's right edge while the title starts about 23 dp from the left (1x measurement on set0). | `src/settings.rs:31-35` | `tab-land/set0` |
| DL-4 | I | Settings tab icons are text painted at 14 pt (🎨 ✏ ¶ ✦ 💾 🔄): six glyph families, ink widths 9-14 dp, centred on a fixed x so optical centres wobble down the column. | `src/settings.rs:49-57` | `hires/tab-land-set0` |
| DL-5 | S | Three swatch forms: Settings accent circles 26 dp (radius 11, ring 13), toolbar swatches 18 dp (radius 7, ring 8.5), notebook palette 16-dp rounded squares (radius 4). | `src/settings.rs:96-98`, `src/chrome/mod.rs:117-126`, `src/chrome/nav.rs:316-332` | `tab-land/set0` |
| DL-6 | I | Orphan 🎨 (13 pt) label in front of the colour button, which is a 42-dp square among 26-dp circles. | `src/settings.rs:103` | `tab-land/set0` |
| DL-7 | S | Two segmented controls: Settings uses `selectable_value` text options with an inline fill, the toolbar and paper picker use the `segmented` pill (3-dp inset, fully rounded). | `src/settings.rs:99-102`, `src/chrome/mod.rs:82-114` | `tab-land/set0` |
| DL-8 | S | The Interface-size row has a 36-dp-tall knob and a “100%” box inside a 65-dp card; its height differs from the other rows (about 120 dp) so the slider row looks squeezed. | `src/settings.rs:107` | `hires/tab-land-set0` |
| DL-9 | I | Button icons are inconsistent: Help has “✉ Send feedback” beside two icon-less buttons, History has “↺ Restore this version” beside an icon-less one, Lock has “🔒 Lock” beside a plain Cancel. | `src/welcome.rs:307`, `src/safety.rs:73`, `src/locks.rs:425` | `tab-land/help` |
| DL-10 | S | Study rating buttons use painted rects with hard-coded fills: Again (214,82,62), Good = accent, Easy (21,128,61): none is a theme token (the theme's danger is 200,55,45). | `src/chrome/dialogs.rs:329-331` | `tab-land/study-answer` |
| DL-11 | S | Fields in Settings ▸ AI / Sync show 📋 Paste, ✕ Clear, 👁 Show side by side: emoji + word buttons at default size, with ✕ meaning Clear here and Close elsewhere. | `src/fields.rs:157-170` | `tab-land/set3` |
| DL-12 | T | Help is a 600-dp wall of 12-pt text with sub-headings in a different weight; the three buttons at the bottom are the same size as the body text. | `src/welcome.rs:253-262` | `tab-land/help` |
| DL-13 | A | Dialog heights differ wildly with no shared minimum: “Recently deleted” and “Make a transcript?” are short boxes in the middle of a dimmed screen, Settings is a fixed 560-dp panel; vertical position uses `top()` for some (52-80 dp) and centring for others. | `src/chrome/sheet.rs:40-60`, `src/welcome.rs:96`, `src/welcome.rs:222` | `tab-land/bin` |

## AI

### Assistant pane

Screens: `tab-land/ai-pane`, `tab-land/ai-pane-chat`, `phone/ai-pane`, `hires/tab-land-ai-pane-chat`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| AI-1 | I | Header: ✦ (17 pt, accent) is a bare glyph while the top bar's ✦ for the same feature sits in a circle; 🗑 ⚙ ✕ are three different families at three weights. | `src/chrome/ai_pane.rs:23-33` | `hires/tab-land-ai-pane-chat` |
| AI-2 | A | Chat bubbles: the teal user bubble shows raw markdown (“- A periodic signal…”, hyphens kept) with right-aligned lines, while the grey reply bubbles are left-aligned; the reply buttons are text-glyph pills (“↧ Insert”, “⧉ Copy”, small size), unlike any other button in the app. | `src/chrome/ai_pane.rs:107-126` | `hires/tab-land-ai-pane-chat` |
| AI-3 | S | Radii: “Bring your own key” card 8, prompt chips 10, message bubbles 10. | `src/chrome/ai_pane.rs:45`, `src/chrome/ai_pane.rs:61`, `src/chrome/ai_pane.rs:107`, `src/chrome/ai_pane.rs:126` | `hires/tab-land-ai-pane-chat` |
| AI-4 | A | Send is a content-width button left-aligned under a full-width input; the “Shift+Enter” hint is absent on touch, so the footer looks unbalanced. | `src/chrome/ai_pane.rs:158-162` | `tab-land/ai-pane-chat` |
| AI-5 | T | The message list is clipped hard at the bottom edge of the prompt chips: the first visible line is cut through its middle (no fade, no padding). | `src/chrome/ai_pane.rs:45-70` | `hires/tab-land-ai-pane-chat` |
| AI-6 | S | The grey reply bubble that carries Insert / Copy has an empty band of about 30 dp above its text (“Explain Gibbs like I'm five.”), and the first message (“Summarize this page in a few bullet points.”) is cut through its middle at the chips: two different spacing problems in one list. The ⚠ error bubble is a third bubble style (teal pill). | `src/chrome/ai_pane.rs:107-135` | `hires/tab-land-ai-pane-chat` |
| AI-7 | S | The key card and four chips take about 330 dp of an 800-dp pane before the first message. | `src/chrome/ai_pane.rs:40-70` | `tab-land/ai-pane-chat` |

## SR

### Search, tasks and tag filter panels

Screens: `tab-land/search`, `tab-land/tasks`, `tab-land/tag-filter`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| SR-1 | I | ✕ as a text button closes both panels; the empty state is a 🎉 emoji in the text; completion feedback is “Done ✓” in a toast. | `src/chrome/search_tasks.rs:108`, `src/chrome/search_tasks.rs:121`, `src/chrome/search_tasks.rs:157`, `src/chrome/search_tasks.rs:169` | `tab-land/tasks` |
| SR-2 | I | Tag filter chips are “☐ To Do”, “★ Important” text with a glyph prefix, while the ribbon's tag buttons are icon-over-label for the same three tags. | `src/chrome/search_tasks.rs:192-193`, `src/chrome/ribbon.rs:202` | `tab-land/tag-filter` |
| SR-3 | S | The Important ★ is hard-coded gold (234,179,8) here, on the notes and on the favourite star: four copies of one colour that is not a theme token. | `src/chrome/search_tasks.rs:268`, `src/canvas/blocks.rs:207`, `src/canvas/mod.rs:264` | code |

## MN

### Menus and popups

Screens: `tab-land/menu-page-actions`, `tab-land/menu-outline`, `tab-land/menu-notebook`, `tab-land/menu-newpage-nav`, `tab-land/ctx-page`, `tab-land/ctx-section`, `tab-land/paper-menu`, `tab-land/tab-chip`, `tab-land/popup-slash`, `tab-land/popup-link`, `phone/overflow`, `phone/popup-slash`, `hires/tab-land-menu-page-actions`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| MN-1 | A | Menu labels do not line up: with “glyph + two spaces” the label's x depends on the glyph's advance (label starts at 2216 / 2218 / 2220 px on three rows of the 2x page-actions menu, a 1-2 dp stagger down one column). | `src/canvas/mod.rs:86-105`, `src/chrome/compact.rs:258-294` | `hires/tab-land-menu-page-actions` |
| MN-2 | I | Glyphs with the wrong meaning: ⎘ (Unicode “next page”) for every Copy, ⎗ (“previous page”) for Paste, ⇩ / ⇪ for Export (⇩ renders as a missing-glyph box on this host), ⧉ for both Duplicate and Copy. | `src/canvas/mod.rs:88`, `src/canvas/mod.rs:90-102`, `src/canvas/blocks.rs:286-295`, `src/chrome/ribbon.rs:478`, `src/chrome/ribbon.rs:500`, `src/chrome/ai_pane.rs:120` | `hires/tab-land-menu-page-actions` |
| MN-3 | S | Two menu systems in one app: the phone Insert popup has a fixed icon column, every other menu uses glyph-in-the-string; row heights are 44 dp in some (touch sheet) and the egui default in others. | `src/chrome/ribbon_compact.rs:149-170`, `src/canvas/mod.rs:76-110` | `phone/insert-menu` |
| MN-4 | I | Inconsistent icon use inside “page actions”: the ⋯ menu has glyphs on 6 of 9 rows, the right-click page menu on the sidebar has none, the section menu has only 🔒 and 🗑. | `src/canvas/mod.rs:86-105`, `src/chrome/nav.rs:124-150` | `tab-land/ctx-page` |
| MN-5 | S | The slash popup's icon column is text of different widths (H1, •, 1., ☐, ❝, ↗, 🕓, ∑, ▦, ☑): the label x ranges over about 13 dp (405-439 px at 2.625x on the phone). | `src/canvas/popup.rs:47-54` | `phone/popup-slash` |
| MN-6 | A | Tag submenu uses one space after the glyph (“☐ To Do”, “★ Important”) where the rest of the menu uses two. | `src/canvas/blocks.rs:305-306` | code |
| MN-7 | S | Submenu arrows are egui's built-in triangle, a fourth caret style next to ⏷ ▾ ▴ in the same menus. | `src/canvas/blocks.rs:305-312`, `src/chrome/compact.rs:272-276` | `phone/overflow` |
| MN-8 | S | Notebook menu mixes a nav-style list (radius-10 rows), plain buttons with text glyphs and a swatch row of 16-dp rounded squares in one popup. | `src/chrome/nav.rs:314-340` | `tab-land/menu-notebook` |

## BK

### Canvas: note bar, ink selection, deck, tables, checklists

Screens: `tab-land/note-bar`, `tab-land/eq-edit`, `tab-land/table`, `tab-land/checklist`, `tab-land/tab-selection`, `tab-land/deck`, `tab-land/home`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| BK-1 | I | The note bar draws its own vector icons (grip, resize, ⋯, ✕), but the same actions elsewhere are glyphs: delete is ✕ in the bar, 🗑 in the menu, the ink handles and the ribbon. | `src/canvas/blocks.rs:26-53`, `src/canvas/blocks.rs:338`, `src/canvas/ink.rs:41`, `src/chrome/ribbon.rs:479` | `tab-land/note-bar` |
| BK-2 | S | Note bar: slots 30x26 on desktop, 44x48 on touch, bar radius 9, slot hover radius 6, drawn 4 dp inside; the bar is 2 dp taller than a slot at each edge. | `src/canvas/blocks.rs:61`, `src/canvas/blocks.rs:99-103` | `tab-land/note-bar` |
| BK-3 | I | Ink-selection handles are 15-pt 🗑 ⧉ emoji in 8-radius painted squares plus a drawn rotate knob (circle r = 6, 1.2-dp stem). | `src/canvas/ink.rs:41-49` | `tab-land/tab-selection` |
| BK-4 | I | File and link blocks use 📄 at 24 pt and 🔗 at 18 pt, two emoji sizes for “a thing on the page”. | `src/canvas/blocks.rs:913`, `src/canvas/blocks.rs:951` | code |
| BK-5 | S | Table editor: “− row” / “− column” are small_buttons with a text “−”, smaller than the 44-dp touch controls around them. | `src/canvas/blocks.rs:798-799` | `tab-land/table` |
| BK-6 | I | Two checkbox looks: egui's drawn checkbox in checklist blocks and ☐ / ☑ text glyphs in rendered notes and in the To-do tag. | `src/rich.rs:264`, `src/canvas/blocks.rs:306` | code |
| BK-7 | S | Deck page: Study button radius 18 / 15 pt, chips radius 12 / 12.5 pt, 24-dp ↑ ↓ 🗑 buttons (grown to 44 on touch): three radii and two size systems on one header row. | `src/canvas/deck.rs:36-50`, `src/canvas/deck.rs:100-102` | `tab-land/deck` |
| BK-8 | S | Due chip colour (214,120,40) is hard-coded in three places and is a fifth orange/red alongside the warn colour. | `src/canvas/deck.rs:18`, `src/canvas/deck.rs:57`, `src/canvas/deck.rs:67` | `tab-land/deck` |

## SY

### Cross-cutting (the root causes behind the lists above)

Screens: all; compare `stock-headless-tab-land-home` with `tab-land/home`

| ID | Type | Defect | Drawn at | Evidence |
|:--|:-:|:--|:--|:--|
| SY-1 | I | Icons come from four font sources: egui's bundled Ubuntu-Light + emoji icon font, the NotoEmoji monochrome font (`monochrome_emoji_fonts` feature), the OS UI font and DejaVu / Noto Math fallbacks. A glyph's size, weight and even existence changes per device (the stock headless render shows missing-glyph boxes for → ← ⇒; the host-font render shows ⇩ as a box). | `Cargo.toml (`monochrome_emoji_fonts`)`, `src/lib.rs:261-302` | `stock-headless-tab-land-home` |
| SY-2 | S | Icons are in the translation keys: 171 lines of `src/i18n_table.rs` contain a symbol glyph and `tr("✦  Assistant")`-style labels are looked up by their English text, as are the click-through tests (`h.click("⚙")`, `"⋯"`, `"Home ▾"`). | `src/i18n_table.rs`, `src/headless.rs` | code |
| SY-3 | S | No size tokens: about 20 distinct corner radii (0, 1.5, 2, 3, 4, 5, 6, 8 (23 uses), 9, 10 (22 uses), 12, 13, 14, 16, 17, 18, 22, 24, 30, 36 …) and 16 distinct text sizes (10.5, 11, 11.5, 12, 12.5, 13, 13.5, 14, 15, 16, 17, 18, 19, 20, 24, 46 pt). | `src/chrome/*.rs`, `src/canvas/*.rs`, `src/settings.rs`, `src/welcome.rs` | code |
| SY-4 | S | No colour roles for state: reds (220,50,47), (200,40,38), (214,82,62), danger (200,55,45), gold (234,179,8) ×4, orange (214,120,40) ×3 are literals; only accent / danger / warn go through a function. | `src/chrome/compact.rs:120`, `src/canvas/audio_pill.rs:44`, `src/chrome/dialogs.rs:329`, `src/canvas/deck.rs:18`, `src/canvas/mod.rs:264` | code |
| SY-5 | A | No shared “icon in a fixed square” or “toolbar row” helper: every site centres a text glyph with `Align2::CENTER_CENTER` on a rect it computed itself (+17, +15, +18, left+18 …), so centring is by luck of the glyph's metrics. | `src/chrome/mod.rs:49-71`, `src/chrome/ribbon_compact.rs:35`, `src/settings.rs:57`, `src/canvas/audio_pill.rs:58` | `hires/tab-land-home-nav-hidden` |
| SY-6 | S | Hit area vs. painted size is solved per control (`touch::tap`, `min_tap`, `hit()`), so painted icons stay 8-14 dp while targets are 44 dp: correct for touch but it means every icon's *drawn* size is a separate decision. | `src/touch.rs:24-67` | code |

## Icon inventory

See [`ICON_INVENTORY.md`](ICON_INVENTORY.md): 108 rows (one per icon meaning), 356 source locations, with kind, file:line and a suggested Phosphor name. The inventory script re-checks every cited line (`python3 docs/visual-audit/harness/inventory.py --check`), and `glyph_scan.py` lists every symbol glyph still in `src/` (at `04a2fe4`: 369 lines in 36 files, 114 distinct glyphs, 468 uses, of which 9 lines in the new Share dialog are not audited) — the gate for “text glyphs are forbidden”.

