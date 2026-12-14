# Share into Leaf Notes: test protocol

What it is: another app (Chrome, Gallery, Files) shares a link, text, a picture or a PDF into Leaf Notes. Leaf Notes
asks where it goes (notebook, section, page or a new page) and puts it there as a block. Kanban: t_e07ce59e.

Chrome shares only the address and the page title, so "just the link" is expected. Fetching a page's content is a
separate idea and is not part of this.

## 1. What CI covers (no device needed)

| What | Where | Run |
|---|---|---|
| Reading what arrives: Chrome's title + address, "Title – address", lists of addresses, text that only contains one, non-web addresses (`javascript:`, `file:`, `intent:`) refused, pictures vs PDFs vs other files | `src/share.rs`, `mod tests` | `cargo test --release share::` |
| Where it may go: last destination preselected, fallbacks when the page / section / notebook is gone, closed locked sections and decks never offered, new page at the end of a section | `src/share.rs`, `mod tests` | `cargo test --release share::` |
| The picker through the real app: link block with title and address, new page with a title, image block, text blocks, cancel / ✕ / Esc leave nothing and delete the copies, nothing is remembered on cancel, a second share joins the open picker, a stale destination asks again, setting survives a restart | `src/headless.rs`, tests named `…picker…`, `…share…` | `cargo test --release` |
| Layout: fits the room on the 4 devices with and without the keyboard, 44 dp finger targets, 48 dp on phones, buttons do not move while choosing, title field above the keyboard | `src/headless.rs` (`dialogs()` and `scenes()` hold `share`) | `cargo test --release` |

Not covered: Android's intent delivery itself (`LeafActivity.takeShared`), cold start, the system share sheet.
That is what section 3 checks.

## 2. Setup

* APK from the PR's CI run (`apk` job). Note version and commit.
* Tab S11 with S Pen; a phone if at hand.
* A library with at least two notebooks, a section with several pages, and one locked section.
* Optional, for step S-04: `adb shell run-as org.leafnotes.app ls cache/incoming` (debug builds only).

## 3. Checklist for the test build

Mark Pass / Fail / n.a. Finger and S Pen both, where it says so.

| ID | Steps | Expected |
|---|---|---|
| S-01 | In Chrome, open a documentation page. Share ▸ Leaf Notes. | Leaf Notes opens with the **Add to a page** sheet. It shows the page title and address at the top. The first time, notebook, section and page of the page you had open are selected. Nothing is on the page yet. |
| S-02 | Tap **Add**. | You land on that page. A link block shows the page title (tap opens the browser); the address is not typed over; **no keyboard** comes up. A message says "Added to …". |
| S-03 | Share another page. The picker starts where the last one went. Pick another notebook, another section, **New page here**. The title field holds the page title; change it; Add. | A new page, last in that section, with that title and the link. Back (arrow / Android Back) returns to where you were. |
| S-04 | Share, then tap **Cancel**. Repeat with ✕ and with Android Back. | The picker closes, nothing is added anywhere, you are still where you were. (Debug build: `cache/incoming` is empty.) Next share still starts at the last place that was really used. |
| S-05 | Tap on the dimmed page beside the sheet. | Nothing happens; the sheet stays. |
| S-06 | Force-stop Leaf Notes (recents ▸ swipe away, or Settings ▸ Apps ▸ Stop). Share from Chrome. | **Cold start**: the app opens and the picker shows. Add works. |
| S-07 | Leave Leaf Notes in the background (Home). Share from Chrome. | **Already running**: the app comes to the front with the picker. Add works. |
| S-08 | Gallery: share one picture. | Picker shows the file name. Add ▸ an image block on the chosen page. |
| S-09 | Gallery: select 3 pictures, share. | One picker with all three (preview shows "+ n more" beyond 3). Add ▸ three image blocks. |
| S-10 | Files: share a PDF. | Picker; Add ▸ its pages are printed onto the page as before. |
| S-11 | Chrome: select a few words, Share (or share from Keep). | Picker; Add ▸ text on the page as note blocks (not a link). |
| S-12 | Open the picker. Look for the locked section. | It shows with 🔒 and cannot be picked. |
| S-13 | With the picker open, share something else. | It joins the same picker (the preview lists both) and both are added. |
| S-14 | Rotate the tablet with the picker open, portrait and landscape. | The picker stays, centred, share not lost. Add still works. |
| S-15 | New page here: tap the title field. | The keyboard comes up, the sheet stands above it, the field is in view, Cancel and Add stay reachable (scroll the sheet if needed). Portrait and landscape. |
| S-16 | Pick with a finger, then with the S Pen: notebook chips, section chips, page rows, scroll the page list, Add, Cancel. | Every one is easy to hit (44 dp). The sheet does not jump while you choose. |
| S-17 | Phone (if at hand): the same, portrait and landscape with the keyboard up. | Bottom sheet on the keyboard; landscape scrolls as a whole. |

Report: version, device, Pass / Fail per row, and for a Fail what the sheet showed. For S-06 / S-07 say what the
app showed when it opened (the last page, or the picker straight away).
