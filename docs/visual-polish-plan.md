# LeafNotes Visual Polish & Redesign Plan

**Inspiration:** Apple iPadOS design language (**Liquid Glass** — translucent frosted floating glass pills & sidebars with subtle 1px specular rim highlights, soft elevation shadows, and calm generous whitespace) + iPad note apps (Goodnotes movable pill pen toolbar & favorite pens, Notability integrated audio & continuous scroll, Apple Notes calm minimalism) + OneNote's clean notebook/section/page hierarchy & floating search.  
**Identity:** Preserve LeafNotes' leaf-green identity with a refined Apple iPadOS / Liquid Glass aesthetic.

## 1. Unified Design Tokens (`settings.rs` / theme struct)
- **Corner radii:** `6px` controls, `12px` cards & panels, `pill` floating toolbar (replaces scattered `4/8/10/16/17/18px`).
- **Type scale:** 4 steps — `11, 13, 15, 18` (replaces ~12 ad-hoc sizes).
- **Spacing:** Strict `4px` grid.
- **Colors & Dark Mode:** Leaf-green as the single primary accent (amber reserved for highlights). Layered dark surfaces (`canvas` → `panel` → `raised`, no pure black, WCAG AA contrast). Replace all hardcoded RGBs. Subtle unread/changed dot indicator.

## 2. Toolbar Hierarchy (`ribbon.rs`)
- **Fixed top bar:** Navigation, Export, AI, and a OneNote-style **simplified/compact ribbon toggle**.
- **Floating search overlay:** Floats over the canvas (removes the dead gap under the ribbon).
- **Floating pill ink toolbar:** Dockable to any screen edge (Goodnotes-style), showing 3–5 favorite pens up front with remaining tools nested in a clean popover.

## 3. Consistent Vector Icons (Strict Zero-Unicode Rule)
- **ZERO improvised Unicode/emoji icons** anywhere in the UI (no `"⇩"`, `"✍"`, `"🗑"`, `"⏸"`, etc.).
- Use one consistent vector icon pack (e.g., Lucide / Phosphor-style `1.5px` stroke weight, `20px` size, filled only for active state).
- For any custom/missing icon, author clean SVG/vector paths and **visually inspect rendered screenshots** (double/triple-check alignment, stroke weight, and legibility in both light and dark modes).
- Real square checkboxes for to-do tags.

## 4. Touch & S Pen Ergonomics (Galaxy Tab S11)
- Minimum touch targets: `44px` desktop / `48px` Android.
- Palm rejection (pen draws, finger pans/zooms), barrel-button temporary eraser, eraser-end stroke eraser.
- S Pen hover brush-size preview, reachable corner toolbar placement, and two-finger tap to undo.

## 5. Rollout Order
1. Design tokens (radii, type scale, 4px grid, theme colors) — low risk, immediate visual cohesion.
2. Vector icons + floating pill toolbar + simplified ribbon + floating search overlay.
3. Layered dark-mode surfaces + non-destructive dark-mode ink inversion.
4. S Pen ergonomics + quick wins (ink-to-shape, ruler, floatable sidebar, 120–180ms motion).
