# Visual audit (V0) — how to read and re-run it

Kanban `t_55783c81`, audited commit `11c162d`, lines re-anchored to `04a2fe4`. Docs only; no product code is changed by this folder.

| File | What |
|:--|:--|
| `AUDIT.md` | Defect list per area (A alignment / I icon style / S size-spacing-radius-colour / T text), each with the drawing `file:line` and a picture. Generated. |
| `ICON_INVENTORY.md` | Every icon / glyph in the UI, one row per meaning, with locations and a suggested Phosphor name. Generated. |
| `shots/<device>/<scene>.png` | 88 scenes × `tab-land` 1280×800 dp, `tab-port` 800×1280 dp, `phone` 411×891 dp (all touch) and `desktop` 1440×900 dp (mouse). 1 px per dp, palette-quantised. |
| `shots/hires/` | 12 key screens at the real density (2.0 / 2.625) for measuring. |
| `shots/stock-headless-*.png` | The stock `--screenshot` render (egui's bundled fonts only) of the same screen, to show font dependence. |
| `harness/` | The generators and the screenshot harness (below). |

## Re-generate the documents (no Rust needed)

```fish
python3 docs/visual-audit/harness/inventory.py          # checks every cited line, writes ICON_INVENTORY.md
python3 docs/visual-audit/harness/build_audit.py        # writes AUDIT.md (defects live in that script)
python3 docs/visual-audit/harness/check_audit.py        # every file:line and picture cited in AUDIT.md exists
python3 docs/visual-audit/harness/glyph_scan.py         # every symbol glyph still in src/ (gate for the icon swap)
```

Line numbers refer to `04a2fe4` (audited at `11c162d`, re-anchored after #23). After the V1 work moves code, `inventory.py --check` shows which rows went stale.

## Re-take the pictures

`harness/au_all.rs` is a test module part (`au_dump.rs`, `au_shots.rs`, `au_probe.rs`) that reuses the click-through `Harness` of `src/headless.rs`. It is not compiled by default. To run it, add this as the first line inside `mod clickthrough { … }` in `src/headless.rs` (do not commit it):

```rust
include!("../docs/visual-audit/harness/au_all.rs");
```

then

```fish
set -x LEAFNOTES_DATA (mktemp -d)       # scratch data dir; never your real notes
set -x AUDIT_OUT /tmp/au
cargo test --release --offline --lib au_shots -- --ignored --nocapture
```

| Variable | Meaning |
|:--|:--|
| `AUDIT_DEV` | comma list of `tab-land` · `tab-port` · `phone` · `desktop` (default: all) |
| `AUDIT_ONLY` | comma list: only scenes with these names |
| `AUDIT_SCALE=hi` | save at the real density instead of 1 px per dp |
| `AUDIT_FONTS=host` | use this machine's fonts (as in the committed pictures) |
| `AUDIT_OUT` | output folder (default `/tmp/au-shots`) |

`au_dump` (env `AUDIT_DEV`, `AUDIT_SCENE`) lists the accessibility-tree controls of a scene (to find a label to click). Not captured: the note's “More” menu (see AUDIT.md, “How this was made”).
