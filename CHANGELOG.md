# Changes

Each release on GitHub shows its section from this file. Downloads are on the [releases page](https://github.com/NilsBriggen/leaf-notes/releases): `.AppImage` for Linux, `.msi` for Windows, `.apk` for Android.

## 0.9.0 — 2026-12-15 "Lecture Flow"

"Lecture Flow": the pens you use most one tap away, two pages side by side, the lecture replayed with its ink, flashcards that bring the lecture with them, and a notes folder that merges between your devices. Everything stays on your devices and in your own sync (WebDAV, folder or Drive), with no relay. The continuous scroller, PDF deck update, unified search and group commit are engine pieces in `leafnotes-core` in this release (tested, not yet on a screen); the rest is in the app.

### Ink that remembers the lecture
- While a recording runs, every stroke is stamped with the **audio clock**: which recording and how many milliseconds into it the pen went down, counted from the samples that reached the file (not from the wall clock, which jumps and drifts). Tapping a stroke seeks the player to exactly that sample. Ink from before 0.9.0 still seeks, by its wall-clock time, with the old two seconds of lead-in. Older apps ignore the new `audio` field.

### Solid ink and centred icons (feedback from the Galaxy Tab S11)
- **Pens write solid ink again.** The anti-aliased edge of a pen line was one *page* unit wide, so the page zoom and the tablet's density turned it into several pixels of half-transparent fringe on each side: every pen looked like watercolour. The edge is now one screen pixel at any zoom, and the body of the line is fully opaque, with the same pressure and taper as before.
- **The pencil is no longer see-through.** Its grain used to make the ink 10 to 50 % transparent (grey and blotchy); it is now opaque graphite whose tone varies a little along the line. The default pencil is a darker slate and the default marker fully opaque: only the highlighter shows the page through. On a dark page, grey and slate ink (the pencil, old and new default) is lightened to a light graphite that reads at 4.5:1 instead of vanishing into the page.
- **Icons sit in the middle of their buttons.** The icon font gave every icon a left side bearing of 0, and egui 0.37 places a glyph by it, so each icon was drawn shifted left by its own margin (a plus 2.5 points, a caret 6 points on a 48 dp button). The font now carries the real bearings (`tools/build-icons.py` sets them), and the drawn icons on the bars, panes, dock, pen ring, search pill, notebook picker, section and row carets and the audio pill are centred by their ink to the screen pixel.

### Security
- **SQLite updated** (rusqlite 0.41, bundled SQLite 3.54.1 via libsqlite3-sys 0.39.1) for RUSTSEC-2026-0459; `cargo deny check` is clean again.

### Continuous scroll engine (`leafnotes_core::scroll`)
- Pages stacked into one canvas with a gap, found by binary search (thousands of pages cost nothing per frame). A stroke that runs over a seam is cut in the middle of the gap, each piece in its own page's coordinates and meeting at the exact crossing point. A page measured late no longer moves what you are reading. Prefetch follows your scroll speed: visible tiles first, then as far ahead as the next 0.6 s of scrolling, then a thin margin behind; tiles you flicked past are cancelled.

### PDF deck re-import (`leafnotes_core::reimport`)
- Each PDF page gets a fingerprint (its content, images and size, plus hashed runs of three words). A new version of the deck is matched page by page: same, moved, changed (edited text, added picture) or removed. Notes follow their slide; ink on a removed slide comes back as its own page, never dropped, and every moved or changed slide with ink is listed for a look. A property test checks that no edit to a deck ever loses or duplicates a stroke.

### One search (`leafnotes_core::search`)
- Typed notes, formulas, checklists, tables, code, links, flashcards, PDF text, transcripts and recognised handwriting in one index that follows the journal: a saved page replaces its own entries, a deleted page drops them, nothing is rescanned. Accents and case don't matter, the last word can be unfinished, titles count double. Every hit has a deep link (`leafnotes://page/…`): the block on the page, the page of the PDF, or the moment in the recording. Locked sections are never indexed.

### Faster, calmer saving
- **Group commit** (`GroupCommit`, about 8 ms): saves that arrive together are written as one journal transaction and one flush; every caller still returns only when its data is on the disk. A refused change can't spoil anyone else's.
- **The tile cache gives memory back by distance × age** when the system asks (`SharedTiles::apply_pressure`, with Android's `onTrimMemory` levels), and never touches the tiles in view or the ring around them, nor goes below a floor, so scrolling never stalls.


### Encrypted backup of everything

- **Settings › Your data › Encrypted backup** saves the whole notes folder as one `.leafbak` file under a password of its own (at least 10 characters): every notebook, page history, picture, PDF and recording, which the JSON backup leaves out. Settings and sign-ins are not in it. **Restore an encrypted backup…** checks the whole file before anything changes, then replaces your notes; the notes from before are kept in `before-restore-<time>.json`.
- The file: Argon2id (64 MiB, 3 passes) turns the password into a key; the contents are encrypted with AES-256-GCM in 64 KiB chunks, each bound to its place and to the file's header, so a chunk that is changed, moved, dropped or cut off is refused. A wrong password is told apart from a damaged file. Only encrypted bytes are written while saving (no plain temporary file), and a restore that fails half way leaves nothing behind.

### Locked sections on Android

- **Unlock with your fingerprint** (or face; Android 11 and later, strong biometrics only): open a locked section with its password once, then choose *Unlock with fingerprint next time* in its menu. Its key is kept wrapped by a key in Android's key store that only works right after a fingerprint check and is destroyed when fingerprints or faces are added or removed (the password is then needed again). Changing the password or taking the lock off forgets it.
- **Leaving the app locks it**: when Leaf Notes goes to the background, opened locked sections close (their latest changes sealed first), a half-typed password and the dialogs holding one are wiped, an unlock still working is dropped, and decoded pictures of encrypted files leave memory. The one exception, as with the idle timeout: while a recording runs, its section stays open so the recording can be saved into it.

### Samsung DeX and multi-window

- Moving between the tablet and a DeX monitor (another density, a mouse instead of a finger, another display panel) and resizing the window freely no longer restart the app: the note being typed keeps its text and focus, a stroke under the pen stays one stroke, undo and opened sections stay.

### Releases

- Every release now carries a signed **SLSA build provenance** attestation (check a download with `gh attestation verify FILE --repo NilsBriggen/leaf-notes`) and `LeafNotes-<version>.provenance.json`, which names the commit, workflow run, Rust toolchain and `Cargo.lock` the files were built from. Every CI build (not only releases) also publishes `SHA256SUMS` and the provenance of its files.

### Under the hood

- The background job runner tells time through a `Clock`; its tests run on a fake clock that only moves when the test says so. Two tests that failed now and then on a busy machine (about 4 runs in 100) no longer can: 400 runs side by side, no failure. A job result taken once now reads "taken" at once, instead of "pending" for a moment.


### Favourite pens

- **Five favourite pens in the tool bar**, before the colours: each shows its colour, kind and width. **Tap** to write with it, **hold** to keep the pen in hand there, **drag** one onto another place to reorder (the others close up); tap an empty one to fill it, right-click one to keep the pen there or empty it. They sync with your other settings.
- **The radial quick palette**: a tap with the S Pen's side button held (still and short, so the eraser it gives when you rub stays as it was), a middle click on the page, or **Q** opens the same five pens in a ring where the pen is. Pick one and it closes; Esc or a tap beside it closes it too.

### Split view

- **Two pages side by side** (Ctrl+\\ or the columns button in the top bar): a PDF next to the notes on it, or two notes. The page in front stays the one you write on; the second one scrolls and zooms on its own.
- **The divider** drags from 30 % to 75 % and snaps to **50/50** and **70/30**; a double tap swaps between them, and the second page's header has both as buttons, a page picker, **Swap** and **Close**.
- **Linked snippets**: drag any note, equation, table or picture from the second page onto the page in front. It lands as a copy with a `[[link]]` back to where it came from.
- **Backlinks**: the link button by the page title counts the pages that link here and lists each with where it lives and the line that links; the columns button beside each opens it in split view.

### Ink replay

- **A strip under recorded pages** shows when the ink was written (bars), where the recordings run (a band) and the page's **star flags** (Important notes and "Mark this moment").
- **Tap or drag** it to see the page as it was then: what came later fades out, and the recording plays from that moment. A star jumps to its note and its moment. **Show all** brings the page back.

### Study pack and Anki

- **Study pack** (page menu or the Study button's menu) proposes flashcards from the page: each star flag becomes a card with **the ink written around it** (45 s before, 15 s after) as a picture and **the recording around it** as a clip; `term :: meaning` notes and starred notes become text cards. Untick any you don't want.
- **Make deck** keeps them next to the page; the card shows the ink and plays the clip. Rating now follows **SM-2** (1 day, 6 days, then about 2.5 times longer, adjusted by how hard you found it).
- **Export to Anki (.apkg)** writes a package for Anki or AnkiDroid with the pictures, the clips and your progress; maths shows in Anki's MathJax. Exporting again updates the same notes instead of adding copies.

### Sync & local recovery

- **Pages merge paragraph by paragraph.** Every device keeps an append-only history log of each page it writes (`LeafNotes/logs/{page}.{device}.json` in the shared folder, on the WebDAV server or in Drive; no server of our own). Each change is an op `{deviceId, hlc, opType, payload}` stamped with a hybrid logical clock, and what a page shows is a pure function of the set of ops: two devices that wrote in the same page offline both keep their words, in any order of syncing, however often a log is read. A paragraph or stroke changed on both is kept twice on the page instead of as an "(other device)" page; a page title changed on both keeps one as the title and the other as a heading at the bottom of the page (on a flashcard deck, as a card at the end of the deck with an empty back, so it isn't studied until you give it one; nothing either device typed is lost); a delete only wins over what it saw. Each device only ever writes its own log, so devices never wait for each other's logs.
- Logs are compacted into a snapshot once every device that keeps a log of the page has acknowledged it, and compacting never changes the page (property-tested). Notes synced before 0.9 migrate on the first round without a change or a conflict; a page an older version writes is folded in.
- **Sync Doctor.** Check and Verify & repair now also check every history log `library.json` names, that this device's log in the shared copy holds all its changes, and that each page's logs show exactly the page the shared copy holds (log divergence), and repair what they can from this device's copies. The panel lists devices that haven't synced for two months and paragraphs or titles still kept twice. After a sync that kept two versions of something, the message says where each kind is (a page as "… (other device)", a paragraph, stroke or title on its page).
- **Point-in-time restore.** A page as it was at any moment its history covers, or a page from the shared copy's trash, comes back as a new page "… (restored)"; nothing is overwritten (core API, see docs/recovery.md §6–7).
- **Page history › Timeline.** Page menu › Page history now has two tabs: the saved versions as before, and a timeline of every change to the page (relative time, how many changes, on how many devices). It shows this device's history at once and adds the other devices' from the shared copy in the background. Pick a moment to see the page as it was, then **Restore as copy**. Recently deleted has a history button on each page, so a deleted page's earlier states come back too (into the section it was in). Pages in a locked section show "No history for this page" and nothing about them is fetched. The timeline is recorded in sync rounds, so it needs syncing to be on; without it, the tab says so and points to Saved versions.
- **Settings › Sync › Sync health › Pages in the shared copy's trash** lists what the clean-up moved out of the way (with the title where this device still knows it) and brings a page back as a copy with **Restore**. The list scrolls, so every page in it can be restored, however many a clean-up moved there. No sync round or upkeep starts while it talks to the shared copy.
- Pages gone for good, or moved into a locked section, take their history along, here and in the shared copy.

## 0.8.0 — 2026-12-15

A new layout for tablets and computers, after Goodnotes 6 with Apple's glass: two bars over a soft green ground, the notebooks, the page list and the page side by side under them. Phones keep their one-row layout.

### Two bars instead of six tabs

- **The top bar** holds the button that shows or hides the notebooks (hidden, the page gets the window), `Notebook / Section` (shown whole or not at all, never cut off), the **Pen | Type** switch, the microphone (it grows into a red pill with the time and a flag while it records), search, the assistant, Study (with the number of cards due) and Settings.
- **The tool bar under it** changes with the mode. Pen: undo, redo, pen, highlighter, eraser, shapes, lasso, ruler and Insert, then **three colours and three widths right in the bar**. Highlighter, eraser and lasso bring their own (colours and widths, partial or whole-stroke erasing, recolour, copy, duplicate, to text, delete). A second tap on the tool in hand opens everything else under it: My pens, every colour, the pen kind and pressure. Type: undo, redo, Heading, Bold, Italic, List, Checkbox, Math, Table and PDF / Image, and a menu with the other styles, tags, code, links, the date and ink to text or maths.
- Colours and widths no longer float over the paper: the floating pen toolbar and the six-tab ribbon are gone from tablets and computers. (A second tap on the tool in hand and the Insert, Shapes and PDF menus still open small menus.)
- **Settings › Appearance › Pen toolbar position** puts the tool bar at the bottom of the window (centred, like Apple Notes) instead of under the top bar.
- Every control in the bars is 48 dp (44 dp where a portrait tablet is short of room).

### The panes

- One top edge and 12 dp gutters for the sidebar (232 dp), the page list (276 dp) and the paper; 22 dp clear of the bottom edge (Android's gesture bar).
- The sidebar lists each notebook (tap to fold) with its sections and their page counts (no `0`), favourites, sync conflicts, and **All tasks** and **Recently deleted** at the foot. Long names wrap instead of ending in `…`.
- The page list shows each page's title over when it was made (`Today · 09:14`, `Yesterday`, then the date); the open page has a 3 px accent bar. A deck says what is due or new, without `0 due`.
- Narrower than about 1130 dp (a tablet in portrait, or with the assistant open) the sidebar folds into the page list's title: tap the section's name for the notebooks.
- The page: the title in the serif face on the 620 dp reading measure, when it was made, what links here, the star and the page menu on one row. The page menu has the page background, zoom and **Writing mode**.
- **Search** opens over the middle of the window (Spotlight); **the assistant** slides in from the right with the old AI tab's tools in its menu (flashcards, fix spelling, shorter, continue, ink to text or maths, an equation from words).
- Help and the keyboard shortcuts are buttons in the Settings sheet.

### Look

- Light: a green-grey ground, panes a step lighter, bars and paper white. Dark: four distinct steps from the ground to the paper. Secondary text is at least 4.5:1 against every surface.
- On a dark page, mid-tone ink is brightened until it reads like text (at least 4.5:1): the accent teal shows as a bright aqua, blue and red as softer tints. The stored colour never changes. The colour dots in the bar show the same.
- Settings: an off switch has an outline you can see (3:1), choices such as the theme and the language sit in one segmented track, and the list fades out at the bottom instead of cutting a row in half.
- Icons only from the bundled vector font: nine new ones (microphone, shapes, bold, italic, heading, checklist, bolt, book, PDF file).
- Screenshots of the gallery (`render_gallery`) now draw the icons too, and `LEAFNOTES_SYSTEM_FONTS=1` renders them with the system fonts; `LEAFNOTES_SHOTS_SCENES` picks scenes.

## 0.7.0 — 2026-12-15

Everything since 0.4.1, in one release (the 0.5.0 and 0.6.0 development lines are part of it): a crash-safe notes store and versioned file formats, a split core crate and a bounded job runner, hardened sync with encrypted attachments in locked sections, vector PDF export, a OneNote-style rail with smooth ink and a floating pen toolbar, shapes, a ruler and page backgrounds, touch and S Pen handling, and an SBOM with signed checksums.

### Notes, storage and background work

**A crash, a dead battery or an Android kill can no longer leave a save half done**
- Saving now goes through a **write-ahead journal** (`journal.wal`). Everything one save changes (the pages that changed, the library, the files of deleted pages) is first written to the journal as one unit and flushed to the disk; only then are the note files written, and the journal is emptied. If the app is stopped anywhere in between, the next start **replays** the journal and finishes the save, or, if the unit never got completely onto the disk, drops it. Your notes are then exactly as before that save or exactly as after it, never half of each.
- If a start had to put back changes, a notice says how many. Leftover temporary files of cut-off writes are cleaned up. Bytes of a journal that couldn't be used are kept in `journal.wal.discarded`.
- Only the window that owns the notes folder replays the journal. A second window (Leaf Notes is already open) only reads.
- A save that fails is now tried again in full by the next one: the saver no longer believes a page is on disk before it is.
- A number a pen driver sends that isn't a number (NaN, infinity) used to make the whole page unreadable on the next start (JSON can't hold it). Such points are now left out when saving, and the page stays readable.

**Every file format names its version**
- `library.json` and the page files carry a `schema` (now 2; files without one are version 1 and are brought forward when read, then saved in the new format). Older apps ignore the key and keep reading new files.
- A file from a **newer** Leaf Notes is refused with a message instead of being loaded: loading it would drop what it holds, and the next save would overwrite it. Your files stay untouched.
- Locked sections get the same care: the header of a lock (version, salt, nonce, key-derivation settings) is checked before any key is made, so a damaged or tampered header is refused cheaply.
- The version of every format is listed in one place (`migrate.rs`), with a test that fails if a version is raised without a migration step.

**Fuzz and property tests**
- New tests (`cargo test -p leafnotes-core --test fuzz`) cut, flip, zero, splice and repeat bytes of journals, pages, libraries and lock headers, and check that nothing panics, that a journal always gives a whole number of saves, that a page that doesn't read is an error and not a partial page, that a damaged page file is kept for repair, and that no header can ask for more memory than the vault allows. `PROPTEST_CASES=20000` runs them harder.
- Crash tests stop a real save at every point (before, during and after the files are written; the journal cut at 100+ places) and check the notes that load.

**Background work no longer starts a thread per task**
- Everything that runs in the background (decoding pictures, reading handwriting, printing and exporting, syncing, the AI, transcripts, update checks, locking and unlocking) now goes through one **job runner** with a fixed number of workers, a bounded queue, priorities (a picture on screen beats the search index) and cancellation. Work that waits on the network has its own workers, so a slow sync or AI answer never holds up a picture that is waiting to be decoded.
- Closing the app while a sync is still running now **cancels** it after the usual few seconds instead of leaving it running behind the closing window. A cancelled sync stops before its next file or page and changes nothing: the shared notes and this device's saved state stay as they were, and the notes sync next time.
- A picture that scrolls away before it is decoded is no longer decoded for nobody: its job is cancelled. Pictures on screen are decoded first.
- The decoded pictures are kept in a **memory-capped LRU cache** (64 MiB on a phone, 128 MiB on a computer): the least recently used go first, and a picture that was near the screen in the last second is never dropped.
- New tile engine in the core crate (not shown on screen yet): a byte-capped cache of 256 px tiles, a renderer for tiles of a PDF page (`hayro`) and a rasteriser for the pen strokes of a page. Panning and zooming will ask it for the tiles in view and render only the missing ones.
- A test fails the build if a raw `thread::spawn` is added outside the job runner.

**Locked sections record how their key was made**
- A locked section now stores its key-derivation settings next to the encrypted pages (`kdf`: version, Argon2id memory, passes and lanes), so the cost can be raised in a later release without locking anyone out. New locks use the same settings as before (19 MiB, 2 passes, 1 lane), so apps from before this release still open them.
- Locked sections from earlier versions open as they always did. When you unlock one, it is saved again with the new header; one made with the oldest scheme (PBKDF2) moves to Argon2id as before. Settings in a synced file that ask for absurd amounts of memory or time are refused with a message instead of being run.

**Under the hood**
- The notes model, storage, sync and the vault now live in their own crate, `leafnotes-core`, which builds and tests without the window toolkit (`cargo test -p leafnotes-core`). The app looks the same.
- Saving, syncing and locking no longer contain calls that can abort the app (`unwrap`, `expect`, `panic!`): a failure is a typed error with the same message as before. This is enforced by the build (`clippy` denies them outside tests).
- New tests for who may hold the sync folder and in which order, for one lock or unlock at a time, and for opening locks written by 0.4.1.
- `tools/prune-worktrees.sh` clears the build folders of finished task worktrees, and `.worktrees/` is no longer picked up by git.

### Security, crypto and releases

**Locked sections: fewer traces in memory and on disk** (security review of `vault.rs`, `attach.rs`, key handling and the sync log)
- Pictures, PDFs and recordings of a page that was deleted from a locked section with 0.4.1 or older stayed plain files: the page sits in the bin as its own sealed section that is never opened again, so nothing encrypted them. They are now encrypted the first time the section they came from is opened, and the plain copies go with the next save.
- A section key keeps a single copy of itself in memory, scrubbed when it's dropped: keys used to be copied (and the copies left unscrubbed) whenever the list of open sections or the attachment key ring grew, or a key crossed threads. Keys are derived straight into that copy, never through a temporary.
- Argon2id runs in working memory that is scrubbed afterwards (19 MiB derived from the password; its last block is one hash away from the key), and the `argon2` crate's own temporaries are scrubbed too (its `zeroize` feature).
- The plain text of a locked section is turned into JSON for encryption in a buffer of the right size from the start; it used to grow by doubling, leaving unscrubbed partial copies of the text behind. Decrypted attachments read whole (recordings for transcription, PDFs for printing and export) are scrubbed when done with.
- Sync diagnostics redact more: every `key=value` pair of a query or form string (`grant_type=…&refresh_token=…`), a secret written as `token: value` or `password = value`, text in backticks (how serde quotes what it couldn't read) and the WebDAV sign-in in its `Basic` header form.
- The AES-256-GCM and HKDF-SHA256 behind locked sections and encrypted attachments now come from RustCrypto (`aes-gcm`, `hkdf`, `sha2`, all with `zeroize`) instead of `ring`, so the AES round keys, the hash key and the keyed HMAC state are scrubbed when they are dropped (`ring` kept them). Nothing on disk changes: every earlier notes folder opens as before, checked against locks and files written by the `ring` build and against the published test vectors.
- egui kept a plain copy of everything typed into a password box (the lock prompt's two boxes, the unlock box of a closed section, the API key, WebDAV password and address boxes) in the text box's undo history, for as long as the app ran, after the app had scrubbed its own copy. The history is now dropped after every frame, and the boxes are forgotten when the prompt closes. Ctrl+Z no longer works inside those boxes.
- Crash reports pass the panic message through the same redaction as the sync log: tokens, e-mail addresses and the path and query of web addresses are removed, on top of quoted text.

**Upgrades are tested against real old notes folders**
- `src/fixtures/` holds notes folders written by 0.4.1 and 0.5.0 themselves (`tools/fixtures/freeze.sh` runs the old release's code): locked sections with attachments, a legacy PBKDF2 lock, the bin, page history, flashcard progress and a backup file. The tests open each with this version, check every page, block, stroke and attachment byte against what the old version had, upgrade it, reload it, and check that nothing of a locked section is readable anywhere in the folder afterwards.

**Releases come with an SBOM and signed checksums**
- Each release has `LeafNotes-<version>.cdx.json`, a CycloneDX bill of materials of every crate in it (all platforms), checked against `Cargo.lock` before it is published.
- `SHA256SUMS` covers every file of the release and is signed with Sigstore (keyless, from the release workflow itself; `SHA256SUMS.sigstore.json`). The README says how to check a download.
- The release no longer picks up the layout pictures CI keeps for pull requests.

### Sync, shared copy and PDF export

**Pictures, PDFs and recordings in locked sections are encrypted**
- A locked section's attachments are now encrypted on disk with the same password as its pages, one level down the same key hierarchy: password → Argon2id section key → HKDF-SHA256 file key. Locking a section encrypts the attachments it already has; anything added while it is open (pasted or imported pictures, PDFs and their printed pages, finished recordings, turned pictures) is encrypted at the next save. Sections locked with an older version get their attachments encrypted the first time they are opened.
- The format (`LNENC` v1) is AES-256-GCM in 64 KiB chunks, each bound to its place in the file, so multi-hour recordings still stream from disk with seeking, and a changed, swapped or cut-off chunk is refused. Encrypted files carry the key's id in their name (`123_e…png`), so a PDF and its printed pages keep their shared stem.
- Encrypted attachments sync as they are: the shared folder, WebDAV server or Google Drive never sees their contents. Plain copies left from before the lock are removed once the notes naming the encrypted copies are saved, on every device.
- While the section is open, pictures show, recordings play and transcribe, PDFs print and export as before. "Open file" hands other apps a decrypted copy in a temporary folder that is emptied when the last locked section closes and at start (on Android, where other apps only get files through a copy in Downloads, Open stays greyed out for them). Taking the lock off a section turns its attachments back into plain files.

**A safe lock for shared-folder sync (Dropbox, Syncthing, SMB)**
- The `.sync.lock` file, judged stale by its modification time (which on a synced folder comes from another machine's clock), is replaced by a lease: `.sync.lease` with a device id, a random token, a heartbeat counter and a time-to-live. Taking it is an atomic rename followed by a read-back; the holder renews it every 10 s; a waiting device only takes over a lease it has itself watched stay unchanged for the whole 30 s, measured on its own monotonic clock. Clock differences between devices can no longer let two syncs write at once or block syncing for good. The lease is checked again right before `library.json` is written, which stays a compare-and-swap.
- Update every device that syncs through the same folder: older versions don't know the lease.

**Sync diagnostics**
- `Settings ▸ Sync ▸ Sync diagnostics` keeps a small log of what each sync round did (provider, files up and down, retries, conflict copies, lease waits and take-overs, errors, timings) and exports it as a report to send along with a question. It rotates at 128 KB (three files at most), and every line is redacted twice: passwords, sign-ins, user names, e-mail addresses, server and folder paths, tokens and anything in quotes are replaced; note titles and text are never written to it.

**Tests**
- Property tests (`proptest`) of the merge and the sync round: random edits and syncs on two and three devices converge, merging is idempotent, which side is "this device" changes nothing about what survives, and no word anyone wrote is lost — through the merge alone and through real rounds over a shared folder.
- The code base is formatted with `rustfmt` (`rustfmt.toml`: 160 columns), so `cargo fmt --check` can run in CI.

**WebDAV sync connects again**
- The network library (`ureq` 3.5) refuses request methods outside HTTP's own list unless told otherwise, and WebDAV needs `MKCOL`, `PROPFIND` and `MOVE`: connecting to a WebDAV server (Nextcloud, ownCloud, a NAS…) failed before anything was sent with "MKCOL not valid for HTTP version HTTP/1.1". The sync connection now allows them. Found by the new WebDAV tests, which run the real client against a small WebDAV server.

**Retries with backoff, and failures told apart**
- Every request to the WebDAV server or Google Drive, and every file operation on a shared folder, is tried again when it fails for a passing reason: a dropped connection, a timeout, `408`/`425`/`429`/`5xx` answers, Drive's `rateLimitExceeded`, a file another program holds for a moment. The waits double each time (0.5 s up to 20 s, five tries; two short ones when closing the app) with jitter, and a server's `Retry-After` is honoured, capped.
- A refused password or sign-in, a full server (`507`, Drive's `storageQuotaExceeded`, a full disk) or a missing folder is reported at once instead of retried. Each failure now has a kind (offline, busy, sign-in, full, damaged, settings), and the app waits accordingly between rounds: 30 s, 1, 2, 4… up to 15 min for passing ones, 15 min straight away for ones that need you ("Sync now" always tries at once).
- When the connection goes away during a file, the remaining files wait for the next round instead of each going through its own retries; the notes themselves still get their chance.

**Big attachments go up in chunks and resume**
- Google Drive: files of 8 MB and more use a resumable upload in 8 MB chunks. The session's address is kept (in `sync-uploads.json`, private to this device), so an upload that broke off asks Drive how much arrived and sends only the rest, in the same round or a later one; a chunk cut off half way is sent again from where Drive stands; an expired session starts over.
- Nextcloud and ownCloud: files of 10 MB and more use their chunked upload (v2). The upload folder is named after the file, so the next round lists the chunks that already arrived and sends only the missing ones; one `MOVE` puts the file in place. Other WebDAV servers get big files streamed from disk under a temporary name and moved into place when complete. Big files are no longer read into memory whole.
- Shared folders: attachments are copied through a `.part` file that a later round carries on from (after checking that its end still matches), checked for their full size and flushed before they are moved into place. A cut-off copy an older version left under the real name is replaced.
- Downloads are checked against the size the server announced; a short one is an error and never lands under the real name.

**Clock skew**
- Nothing in sync compares this device's clock with another machine's (the folder lease already measured with the local monotonic clock). A `Retry-After` date is read against the server's own `Date` header, not this device's clock. The difference between the server's clock and this device's is measured and shown in Sync health when it is over 2 minutes, never used for a decision.

**Interrupted rounds can't make devices disagree**
- A round that wrote a page and lost the connection before `library.json` leaves a page newer than the manifest that names it. A device that fetches such a page now takes it under its real hash and writes the manifest again, so every device agrees on what the page is (before, a device that already had the page could keep the older version while a new one got the newer).

**Sync health panel** (Settings ▸ Sync)
- Status at a glance (working, syncing, offline and when it tries again, another device syncing, sign-in needed, full, can't be read, check the settings), the provider, when you last synced, how the last try went (time taken, network retries, files sent and fetched).
- What is waiting to go out from this device: pages, attachments and their size, big uploads that will resume, recordings that stay here over the size limit, files that failed last time. Worked out off the window's thread from the last synced state; no network.
- Sync conflicts: every page kept twice with a Compare button (the side-by-side view where you keep one version), and sections kept twice. After a round that made conflict copies, a message says how many and where to find them.
- The diagnostics export and clear moved in here, with the last log lines; the exported report also carries the health summary (redacted like the log).

**Fault-injection tests**
- `src/sync/faults.rs` replays a realistic round (an edit, a new picture and a deleted page on one device, an edit and a picture already synced from the other) once for every call it makes to the shared copy, with that call failing: the connection dropping before it, the answer being lost after it did its work, a write cut off half way under the real name, a full server. After each: a failed round left this device's synced state and files untouched and reported the right kind of failure; no device holds a cut-off attachment; the shared copy still reads; and ordinary rounds afterwards bring both devices to the same notes with every edit, picture and deletion. It runs against an in-memory shared copy without atomic writes and against a real shared folder with its lease, and a whole round goes through a WebDAV server that drops every third request.
- WebDAV and Drive are tested against small local servers: retries, `Retry-After`, chunked uploads that resume after an outage, a chunk cut off half way, expired sessions, full and refused accounts, a server whose clock is 30 years off.
- A `library.json` cut off by a provider without atomic writes is still refused by every device and never overwritten (as before): your notes stay safe, but such a shared copy needs a person to put it right.

**Clean-up of the shared copy: no more delete-versus-re-upload race**
- A device that had been away for more than a week could upload an unused-looking attachment or page and write `library.json` naming it in the instant between the clean-up's last check of `library.json` and its delete. The blob was gone while `library.json` named it, later rounds never uploaded it again (the manifest said it was there) and other devices skipped it as missing.
- The clean-up now deletes in two phases: due blobs are moved to `LeafNotes/trash/` (same relative path; copy then delete where a server has no move). Right after the moves it reads `library.json` again and puts back at once whatever it names. A later clean-up deletes a trashed blob for good only if it is still unused then; if it is used again it goes back.
- Check, Verify & repair and every download move a named blob that is missing from its place but sits in the trash back, instead of reporting it missing. The trash is never counted as live or unused (not in the "unknown names are left alone" rule, not in the half-of-everything check). A place that can't keep a trash folder is not cleaned up.
- `docs/recovery.md` §5 describes the trash phase.

**Vector PDF export**
- "Export as PDF" / "Export whole page as PDF" no longer take a screenshot of the page. Ink is written as real PDF paths: each stroke is split into runs of nearly the same width (pressure, calligraphy angle) and each run is one smooth curve through the pen's samples (Catmull-Rom, written as cubic Béziers), with round caps and joins. Highlighters blend with Multiply, so text underneath stays sharp. Typed notes are real, selectable and searchable PDF text; pictures are embedded once. The page is cut onto A4 pages at rows where as little as possible crosses the cut; whatever does cross is drawn on both pages, each clipped to its part.
- Imported PDFs keep their text layer: each printed page goes into the export as a Form XObject built from its own content streams and resources (fonts, images, vector drawings), placed with its rotation, instead of its PNG preview. The source PDF's own page tree is dropped from the result.
- "Export printout with notes" (the original PDF, page for page) now draws ink with the same smooth paths instead of one straight `m … l S` per pen sample.
- "Export as picture (PDF)…" keeps the old screenshot export for notes that can't be written with the built-in PDF font (Greek, rendered maths); the export says when that is the case.

**Clean-up of the shared copy** (orphan GC)
- Sync already removes an attachment in the round that stops using it. The clean-up catches what that can't: pages and files written by a round that broke off before `library.json` named them, deletes that failed, leftovers of older versions. It lists `pages/` and `files/` (shared folder, WebDAV `PROPFIND`, Drive listing) and removes what nothing refers to: not `library.json`, not this device's notes, not this device's last synced state.
- Safety: a blob is removed only after it was seen unused in two clean-ups at least a week apart (first sightings are kept in `sync-gc.json` on this device; a clock that went back restarts the week), only if `library.json` is still the same version right before the removal, never when the shared copy has a missing or unreadable page, a damaged or newer `library.json`, or an old-style locked section, and never when it would remove more than half of everything. Names this app never writes (`.part` files, anything else) are left alone. A device that uploaded something and stays offline longer than the week is still safe: its next round uploads whatever the shared copy lacks.
- It runs by itself at most once a day after a successful round (not when closing the app), and from Settings ▸ Sync ▸ Sync health ▸ Clean up.

**Verify & repair** (Settings ▸ Sync ▸ Sync health)
- "Check" reads `library.json`, every page it names, and the listing of attachments (sizes against this device's copies); it changes nothing. "Verify & repair" also downloads every attachment and compares it byte for byte, then puts back what is missing or damaged from this device: a page in exactly the version `library.json` names (from the notes here or this device's last synced state), otherwise this device's version of it, which unblocks sync without rewriting `library.json` (a device that has the newer version keeps it); attachments from the files folder. What this device doesn't have is reported, to be repaired from a device that has it.
- A damaged `library.json` (the one thing that stops every device) can be rebuilt from this device's notes after a confirmation; on a shared folder the damaged one is kept as `notes.prev.json`.
- New runbook: [`docs/recovery.md`](docs/recovery.md) — what each finding means, which device to repair from, and what to do by hand when the app can't.

### Touch, sharing and writing mode

**Share into Leaf Notes: you choose where it goes**
- Sharing a link, text, a picture or a file from another app (Chrome, Gallery, Files, …) now opens an **Add to a page** sheet instead of dropping it onto the open page: pick the notebook, then the section, then a page or **New page here**, and tap Add. It starts where your last share went (the first time: the page you have open); Cancel, ✕, Back and Esc add nothing and delete the copy that was made for it.
- A link arrives as a link block with the page title and address (Chrome sends only those, so that is all there is: the page's content is not fetched). Text that is only one address, or a title and an address, becomes a link; any other text becomes note blocks as before. Only `http` and `https` addresses become links. Pictures become image blocks; PDFs are still printed onto the page.
- A new page goes last in its section and is named after what was shared (you can change the name in the sheet). Locked sections are shown with 🔒 and can't be picked; flashcard decks are not offered.
- Works when the share starts the app and when it is already running. Several shares in a row (a few pictures) join one sheet. The sheet has 44 dp targets, doesn't move while you choose, and keeps Cancel and Add above the keyboard (on a short screen the whole sheet scrolls).
- Test steps for the device: `docs/share-test-protocol.md`.

**A tap outside a text field drops focus**
- On a touch screen, a finger tap on empty paper no longer starts a note or opens the keyboard: "Click empty paper to type" now starts **off** on touch layouts (Android, touch screens). New notes come from the Insert tab's Text button. Switch it on in Settings ▸ Notes & pages if you like it; once you have chosen, your choice stays. With a mouse it stays on.
- On a touch screen, tapping empty paper (or just beside a note) while you are typing now ends the typing: the cursor goes and the keyboard hides. It no longer starts a new note under your finger and keeps the keyboard up. With a mouse nothing changes.
- After Back has hidden the keyboard, only a tap on the field itself brings it back. A tap anywhere else drops the cursor and the keyboard stays down.
- Tests drive the real app and the keyboard rules together (tap outside, Back, tap into a field, Server → Key switching).

**The toolbar no longer moves the page under the pen**
- On touch screens the open toolbar floats over the top of the page instead of pushing it down, so when it folds after a pause in your writing (or the first key typed), or opens again from its handle, the page and the ink stay exactly where they were. Before, the page slid up by the height of the toolbar (about 2 cm on the Tab S11) the moment the pen lifted.
- While it is open the toolbar covers the top of the page; scroll the page or let it fold (it does when your writing pauses). The room above the page for the toolbar's handle is the same open or folded, and leaving writing mode puts the page back where it was.
- New tests: a point on the page, and every pixel under the toolbar, keep their place when the toolbar folds, unfolds, or the keyboard hides it, on the Tab S11 and a phone in both orientations, at the top of the page and scrolled; and ink stays under the pen when the toolbar folds after a real stroke.
- With `Settings ▸ Appearance ▸ Fold the toolbar while writing` on, the toolbar now waits for a pause: it folds 1.5 s after the last stroke ended or the last key was typed, not at the moment the pen lifts. A new stroke inside that time cancels the fold, and it never folds during a stroke, while a dialog or menu is open, or while the keyboard is up (the 1.5 s then count from when that is over).

**Dialogs and Settings fit phones and tablets, with the keyboard open**
- Every dialog (Settings, page jump, lock, history, bin, help, tour, study, restore, and the rest) now takes the room that is really left: the screen minus the status bar, the navigation bar and the keyboard, minus 16 dp. If its content is taller it scrolls inside the dialog instead of running off the screen.
- On phones a dialog is a full-width sheet standing on top of the keyboard (rounded at the top), with 48 dp buttons, tabs and list rows. On a tablet, like the Galaxy Tab S11 in either orientation, it stays a centred card in what the keyboard leaves. A phone on its side with the keyboard up drops Settings' title row so the page keeps its height.
- A text field in a dialog or in Settings that you tap (or that the keyboard slides over) scrolls to the middle of its page when it isn't fully in view, so the API key, server address and password boxes are never under the keyboard.
- The assistant pane is at most half the width of a tablet in portrait.
- New layout tests: every dialog on the phone and tablet sizes, portrait and landscape, with and without the keyboard.

**Writing mode**
- `⛶ Focus` (View tab), the `⛶` button in the tablet title bar, `⋯ ▸ Writing mode` on phones and `F11` now hide every bar: title bar, toolbar, status bar, notebook and assistant panes, the page's breadcrumb row and the audio bar. The page fills the screen; on Android the system status and navigation bars go too (swipe from the screen's edge to see them for a moment).
- A translucent 40 dp handle hangs at the top of the page. Tap it, or swipe down from it or from the top edge of the page, to bring everything back (the toolbar opens too on touch screens). `Esc`, Android's Back and `F11` do the same, as does anything that asks for a notebook pane (search, `Ctrl+B`).
- Lecture audio stays as the floating pill. While a recording runs the pill is red with the running time, ⚑ (mark this moment) and ■ (stop), since the title bar's timer is hidden. Only warnings (⚠) still float over the page.
- `Settings ▸ Appearance ▸ Writing mode by itself` starts it after 30 s, 1, 2 or 5 minutes of writing (strokes or typing; pauses under 20 s count as writing; never mid-stroke). Writing mode is remembered between sessions.
- Turning the tablet keeps writing mode on and the handle centred on the page.

**Lecture audio on touch screens**
- Playing a recording is one small pill (32 dp: play/pause, the time and a chevron) floating over the bottom-left of the page instead of a full-width bar under the title, so it takes no room from the page. The chevron opens the scrubber, ±10 s, speed, tap-to-jump and the recording menu upwards, over the page.
- Audio still playing from another page is the same pill with that page's title (tap it to go there) and a ✕: the mini-player bar is gone on touch screens. While recording, the one indicator is the red timer in the title bar.
- The desktop layout is unchanged.

**Toolbar on phones and tablets**
- On touch screens the toolbar starts folded away, so the page gets the whole screen. A small ▾ handle floats at the top of the page: tap it, or swipe down from it, to bring the toolbar back (the tab chip in the title bar still works too).
- It folds away again when your writing pauses (1.5 s after the last stroke or keystroke, never in the middle of a stroke). `Settings ▸ Appearance ▸ Fold the toolbar while writing` turns that off.
- Phones get a one-row strip of the tools you use most: type, pen, eraser, undo, insert and more. Insert lists notes, tables, pictures and equations; More slides up a sheet with every toolbar tab, and picking a tab from the title bar's chip opens that sheet too.
- Tablets keep the full toolbar, now with a faded edge instead of sideways chevrons and a scroll bar; drag it with a finger.
- The folded state is never saved as your desktop choice, and a keyboard opening or closing no longer opens or folds the toolbar.
- Screenshots: `leafnotes --screenshot out.png --size 411x891 --ppp 2.625 --touch --toolbar draw --sheet` draws the unfolded toolbar and the phone sheet.

**Pen & palm rejection (Android)**
- Your resting hand no longer draws, pans, zooms or undoes: while the S Pen hovers over the screen, touches it, or did so in the last 500 ms, finger and palm touches are ignored, and fingers already down are cancelled. Contacts the system flags as palms, or that are far wider than a fingertip, are ignored too, and a new finger-down waits 40 ms while a pen tool is armed.
- New setting `Settings ▸ Pen & input ▸ Palm rejection time` (0–1500 ms, default 500; 0 = only while the pen touches).
- A two-finger tap right after the pen no longer counts as Undo.

**Keyboard and window insets (Android)**
- The app now draws edge to edge and gets the status bar, navigation bar, display cutout and keyboard sizes pushed by Android the moment they change, instead of asking every 0.3–1 s. The page re-fits in the same frame the keyboard opens; a keyboard that floats takes no room, and a short or split keyboard is recognised too (there is no 150 dp rule any more).
- The keyboard is shown when a text field gets focus and hidden shortly after the last one loses it. Tapping from one field to the next, or into the field you are already typing in, no longer makes it flicker; tapping the field again after pressing Back brings it back.
- Settings fields keep their focus when the layout around them changes.

### Drawing, ink and navigation

**Navigation**
- Notebook → section tabs → page list: the left rail keeps the notebook, jump, tasks, favourites and recent pages; the sections are tabs above the pages (a vertical list inside the phone drawer). The rail folds down to a 64 px strip of icons and remembers it; windows under 1000 px fold it by themselves.
- Floating frosted-glass look for the toolbar, rail and pages column: translucent sheets with a 1 px bright rim over a soft accent wash (high contrast keeps solid sheets).

**Ink**
- Strokes are centripetal Catmull-Rom curves drawn as one tapered ribbon with round ends, while you write. Nothing is re-smoothed at pen-up, so the stroke never jumps when the stylus lifts. Pressure is evened out; pencil grain is smooth instead of beaded. PDF export uses the same curve and widths.

**S Pen**
- Palm rejection: while the pen is on or just left the screen, finger touches never reach the page; fingers already down when the pen lands are cancelled. A finger pans and zooms, the stylus draws.
- The barrel button is a temporary eraser in your eraser mode, the eraser end removes whole strokes; the tool comes back when the pen lifts.

**Icons: Phosphor vector set**
- Every symbol in the interface is a Phosphor vector icon (assets/leaf-icons.ttf, built by tools/build-icons.py), tinted and scaled with the text. A test keeps Unicode symbols and emoji out of the interface text.

**Pen toolbar**
- A glass pill on the page edge (bottom by default; left, top or right from its options) with three quick pens, the highlighter, eraser, lasso and a flyout for colour, size and pressure feel. While you write it slides away; a tap on the thin bar at the edge brings it back. Turn auto-hide or the toolbar off in Settings › Pen & input. On a phone held upright it stands on the right edge instead of a row that would not fit.

**Dark pages**
- Black and dark-grey ink is painted light on a dark page (white and light-grey ink dark on a light one), and dark colours keep their hue but are lifted until they can be read. Only the painting changes: the stored colour of every stroke stays as it was drawn, so the same note reads right in both themes. Ink on a picture keeps its own colour.

**Lasso**
- Selection is by the path inside the loop, not by point count, so a long line drawn with two points no longer jumps into a small loop. Moving a selection now marks the page as changed so it is saved.

**Pen feel**
- Soft, Medium and Firm pressure curves (the slider in the ribbon still sets any value in between). A tilted highlighter lays a broader band, on pens that report their tilt.

**Translations**
- A test checks the German and French table for blanks, duplicates, copies of the English and lost placeholders.

**Ink to shape**
- Hold the pen still at the end of a stroke and it snaps to a crisp line, arrow, box, circle, ellipse or triangle (also pentagon and hexagon). Arrows are new: a straight shaft with a head drawn at its tip. The hold time is still in Settings › Pen & input. The recognition lives in `canvas/shapes.rs` and is covered by unit tests.

**Ruler**
- A glass ruler on the page, from the toolbar or the Draw tab. Move it with a finger or the mouse, turn it with the knob at its end (it clicks into place at every 15 degrees), put it away with the cross. A pen that starts against either long edge draws a dead-straight line along it. Centimetres on the top edge, inches on the bottom edge, the angle in the middle.

**Page backgrounds**
- A frosted-glass sheet from the pen toolbar shows a sample of each background: blank, ruled, square grid, dot grid, Cornell notes and music staff. One tap puts it on the page; Undo takes it off. The rules and dots are blended from the page surface, so they follow light, dark and high contrast. Pages saved before this keep their paper (the names in the saved file are unchanged).

**Low-latency S Pen**
- Predicted ink: the line is drawn a few milliseconds ahead of the pen, along where it is heading, and the newest points are drawn in the same frame they arrive. Only the display is ahead; the saved stroke is exactly what the pen reported. Off switch in Settings › Pen & input.
- Hover ring: a pen held above the page shows a ring the size of its line (and the light-touch width inside it for pens that vary with pressure). On Android the vendored winit now forwards the stylus hover events.
- Two-finger tap undoes and three-finger tap redoes (as before), now through a tested tracker; four or more fingers are a hand resting and do nothing.

**Icons: ruler and page background**
- Two new Phosphor icons (ruler, page background); no Unicode symbols anywhere in the new interface. The icon test still scans every source file.

### Android

- Fixed an ANR ("Leaf Notes isn't responding", then killed) whenever Android recreated the activity: a wallpaper or Material You change, a theme/font overlay, other `CONFIG_ASSETS_PATHS` changes. The event loop never ended on `onDestroy`, so Android waited for it forever. Now the app saves, shuts down and starts again in the same process, and notes are also written as soon as the app goes to the background.
- The nightly smoke test switches a font overlay on and off mid-run and fails if the app doesn't survive both relaunches.

## 0.4.1 — 2026-11-27

A comprehensive UI, drawing, responsiveness, dark-mode, and localization polish pass resolving 33 visual and interaction quirks across desktop and mobile.

**Drawing, pen & navigation**
- First-attempt pen drawing now works reliably over text, checklists, tables, and code blocks; right-click no longer drops stray ink dots, and a stylus grace window prevents synthetic mouse events from overriding pen input.
- Switching to the `Draw` tab from `Type` now arms the pen automatically, while relaunches stay ready for typing.
- Tightened scribble-to-erase geometry (kept enabled by default) so shading, zig-zags, and spirals aren't accidentally erased while deliberate scratches still work.
- `Esc` and Android Back now dismiss one layer at a time (popups, then dialogs, then panels, then selections), and switching pages clears stale stroke selections.

**Toolbar, search & responsive layouts**
- Centered the title-bar search pill, wired the narrow `🔍` icon and `Ctrl+F` directly to full-text search (with an inline search field on phones), added tab overflow arrows for narrow French/German screens, and added a folded-toolbar expand button.
- Ribbon overflow chevrons now sit in dedicated slots outside the scroll area without covering tool buttons; renamed `"Page on… ▾"` to `"Paper ▾"`.
- Unified the `600 px` drawer breakpoint (eliminating narrow canvas slivers), slimmed mid-width docked sidebars with automatic canvas zoom fit/restore, locked the Notebooks dropdown width, restored the phone breadcrumb, and fixed `All tasks` count badge truncation.
- Landscape AI panes (`860×412`) now scroll the banner and prompt chips so the composer and `Send` button stay reachable.

**Canvas, tables, flashcards & modals**
- Equation editing now opens in a screen-clamped floating editor with zero sibling overlap; tables gain shaded headers, continuous full-width row/column dividers, legible borders, and descender-safe cell padding.
- Flashcard editors render rich Markdown previews, uniform card actions, and keycap-styled review controls; math fractions/integrals, list bullets, and external links are cleaner.
- Fixed Phone Settings width and `Language` wrapping, centered the Google Drive sign-in spinner, added solid scrollbars and viewport-clamped scrolling to all dialogs, localized German shortcut keycaps (`Strg`/`Umschalt`/`Entf`), auto-focused Lock prompts, and navigated directly to newly imported Markdown pages.

**Dark mode, High Contrast & localization**
- Dark-mode pen previews render on dark paper with chalk-adjusted ink, stronger borders/swatch rings, and warmer amber highlights; High Contrast paper rulings and danger buttons are sharper.
- Search snippets translate LaTeX tokens into readable symbols (`∑`, `∞`, …) and clean up structural markup; fixed German `"Alle Tags"` and added missing DE/FR translations.

## 0.4.0 — 2026-11-27

A major upgrade to reliability, performance, encryption, sync, AI, audio, PDF export, and the interface across desktop and Android.

**Interface & writing**
- Single-row scrolling toolbar with soft edge fades and clickable overflow chevrons, plus a scrollable tab bar on phones.
- Tables now fill their full width proportionally with wrapping multi-line cells (`Tab` / `Shift+Tab` navigates and appends rows).
- Audio keeps playing across page switches with a compact global mini-player bar (play/pause, scrubber, jump back to the recording's page, close).
- Unified modal stack: dialogs opened from Settings stack cleanly, `Esc` / Android Back pops one layer at a time, and global shortcuts pause while any dialog is open.
- Fixed dark-mode contrast and chalk-ink previews, viewport-clamped `/` and `[[` popups, inline math & Markdown rendering (`[X]`, quotes, lists, primes, wide formulas), and phone drawers.

**Encryption, storage & performance**
- Locked sections upgraded to Argon2id key derivation (run off the UI thread) + AES-256-GCM with AAD binding and automatic memory zeroization; older PBKDF2 sections unlock and migrate transparently.
- Background autosave writer thread, background image/PDF-page decoding with bounded VRAM LRU caching, debounced offline handwriting OCR, cached CNN probabilities, and dirty-flagged library stats.
- Safe local and remote attachment garbage collection preserving closed locked sections and page history, `0o600` private file permissions, and a visible read-only warning banner when another window holds the data lock.

**Sync & security**
- Incremental per-page sync (`library.json` + `pages/{id}.json`) across Folder, WebDAV, and Google Drive with automatic one-time migration from legacy `notes.json`, batched Drive folder listings, $O(N)$ ID merging, and Folder lockfile protection.
- Enforced `https://` for remote AI and WebDAV servers (loopback `http://` stays auto-allowed; private LAN / `.local` `http://` requires an explicit opt-in toggle in Settings).

**AI, audio & PDF export**
- Live SSE streaming and real cancellation (`Stop`) for both Anthropic and OpenAI-compatible AI chat, structured multi-turn history, and chunk progress + cancellation for speech-to-text transcription.
- Disk-streaming WAV playback (< 1 MB RAM for multi-hour lectures) with race-free seeking, 24-bit device support, and crash-safe recording flushes.
- PDF printout export now clones indirect resource dictionaries safely, uses Multiply blend mode for highlighters, handles rotated pages (`/Rotate 90/180/270`), exports full code blocks and tables, and runs off the UI thread; whole-page PDF export streams directly from tiles without giant stitched image allocations.

**Android**
- Preserved clean attachment display names, fixed `.docx` and Markdown picker MIME types, guarded Android 11+ foreground microphone service & Android 13+ notification permissions, updated `WindowInsets` for cutouts and keyboard, and cleaned up lifecycle background wakeups.

## 0.3.2 — 2026-11-11

A big round of fixes for safety and reliability, and many smaller improvements.

**New since the third release candidate**
- Creating a new notebook no longer crashes the app.

**New since the second release candidate**
- Locking a section on one device while another still had unsynced changes in it no longer loses those changes: they're kept in "… (other device)" next to it.
- A lock that arrives through sync also clears the old plain text from this device's page history, search and backups; locking does the same for older backups. Flashcards written inside notes no longer keep their questions readable in the library.
- Notes are as tall on a phone as on a laptop, so pages written on one no longer overlap on the other.
- Undo: a recording you just stopped stays when you undo; typing in checklists, tables, code, maths and flashcards can be undone; Ctrl+Z skips steps that changed nothing. A recording whose Stop fails is recovered.
- Ctrl+C, Ctrl+X and Ctrl+V work on selected ink. Clicking into a note puts the cursor where you clicked.
- Formatting: list buttons keep sub-points and skip blank lines, italics inside bold work, numbered lists start at the number you typed, and ticking a box only ticks the box at the start of the line.
- Phones and small windows: the tour, the Home toolbar, the shortcuts list and the side panel fit; Android Back closes the password and microphone prompts; the crash report can wait ("Not now").
- "Delete forever" in Recently deleted asks twice; studying has an Undo button; the status bar says "Not saved" when nothing is saved; AI quick actions ask in your language.
- Fixed: half-copied pictures being synced, closing the app hanging on a slow connection, microphones below 16 kHz recording gaps of silence, and long AI answers being cut off.

**New since the first release candidate**
- The Draw toolbar keeps one height whatever is in hand: switching to the eraser with a pen's button no longer makes the page jump.
- Google Drive sign-in on Android finishes once you're back in Leaf Notes (it failed with "No address associated with hostname"). If the browser can't get back to the app, paste its address into Settings.
- Phones: page titles wrap, the page list uses the screen's width, Settings controls sit under their text, Ctrl+K stays above the keyboard, and the toolbar fits the screen.
- Names that don't fit end in "…"; dark ink and highlighted words are readable in dark mode; all windows look alike.
- Fixed: the eraser at low zoom erasing strokes it never touched; undo after nudging a note or adding a table row; Ctrl+Z while studying; Ctrl+K opening the wrong page; sync stopping after closing Settings with Esc; pages deleted before locking a section staying readable; memory growing with long PDFs.
- Android: the camera works on Android 8 and 9, a photo survives the app being stopped, and sharing big files no longer freezes the app.

**Your notes are safer**
- Closing the app while a locked section was open could overwrite that section with its lock screen. Fixed.
- Reopening the welcome tour from Help and choosing "Start with an empty notebook" no longer removes your notebooks (and on a first start the sample goes to Recently deleted).
- A missing or damaged notes file no longer leads to pages being deleted: the app uses its backup and gathers loose pages into "Recovered pages".
- Pages of locked sections stay encrypted in Recently deleted, in the safety copy made before joining sync, and in the search index.
- Only one Leaf Notes window saves at a time; a second one shows your notes without saving.
- A recording cut off by a crash or a flat battery is finished and put back on its page at the next start.
- Daily backups (the last 7) in the backups folder; Recently deleted asks before emptying, and restored items go back to their old place.
- Sync: one file that won't transfer no longer stops your notes from syncing, and the sync state is only saved once the notes are.

**Fixes**
- The eraser catches straight lines, boxes and fast strokes anywhere along them.
- Undo stays on the page you're looking at; moving, resizing, ticking and retagging notes can be undone.
- Highlighting works on top of printed PDF pages.
- Dates and times are in your time zone; Esc closes windows; the theme stays when the system switches between light and dark.
- Renaming a page keeps the links to it working; a copied deck has its own study progress; "$5 and $6" is no longer read as maths.
- Many smaller fixes to checklists, headings, two-finger taps, scribble-to-erase and shape snapping.

**Writing**
- Tap a printed PDF page to type on it; tick boxes in a note without opening it.
- Colour presets and recent colours, a pressure setting, and a tool menu in the status bar.
- Lasso: copy, cut and paste ink, also onto another page.
- Handwriting turned into text is shown first, so you can correct it.
- Lines snap level, Tab indents lists, maths previews as you type, and unknown LaTeX commands are marked.

**Organising and studying**
- Back and forward between pages; Ctrl+K also runs commands; pages reopen where you left them.
- Search can stay in one notebook or section and scrolls to the match.
- The task list shows notes tagged To Do and sorts by @dates.
- Review includes new cards, can undo a rating, shuffles, and says when cards come back.
- Make flashcards from any note, add many cards from text, and use page templates.
- Drag pages to reorder them or onto another section; recent pages in the side panel.

**Around the page**
- The assistant reads your handwriting, can be stopped, and can put answers below the note you're writing.
- Sync settings wait for "Connect"; the status bar says when changes are waiting.
- Locked sections close again after a while without use.
- Update notices show what's new and link the download directly.
- Android: recording keeps going with the screen off, and export works on Android 8 and 9.

## 0.3.1 — 2026-11-05

- The eraser has its own settings while it's in hand: a size slider, and "Part of a stroke" or "Whole stroke" as one clear switch (no more clicking it twice to switch).
- The highlighter has a size slider and can take any colour.
- Pens can be removed with a visible button in Pen settings, not only by right-click or long-press.
- Recording speed is picked from a short menu instead of tapping through the speeds.
- A visible ⌃ button hides the toolbar (clicking the open tab still works too).
- View ▸ Dark mode now sticks when the theme was set to follow the system.

## 0.3.0 — 2026-11-05

A big round for phones and tablets, plus new pen and recording features.

**Phones and tablets**
- Every screen fits a phone: Settings, the welcome tour, Study, the page finder and Help. The AI assistant fills the phone screen.
- Android's Back button closes whatever is open, then leaves the app.
- Pages zoom to fit the screen width when you first open them on a phone, and new notes are never wider than the paper.
- On a phone turned sideways the toolbar folds away, so the page gets the room.
- Palm rejection: a hand resting on the screen no longer stops the pen from drawing.
- Help explains the gestures and says "long-press" instead of "right-click" on touch screens.

**New**
- Tap with two fingers to undo, three to redo.
- Scribble back and forth over ink to erase it (can be turned off in Settings ▸ Pen & input).
- Take a photo straight onto the page (Android). Pictures are stored upright and at a sensible size.
- Selected ink has its own Delete and Duplicate buttons, so it works without a keyboard.
- Recordings play at 0.75× to 2× speed.
- Search and the page finder forgive typos, and search also finds words in your handwriting.
- Tapping just above or below a note edits it instead of putting a new note on top.

**Fixes**
- Saving is safer if the device switches off suddenly. If an earlier version left an empty notes file behind, the app starts normally again and brings back the pages it still finds.
- Exports (PDF, Markdown, backups) open the share menu on Android, and a copy is kept in Downloads/Leaf Notes.
- Smaller title bar, toolbar and page header on touch screens.

## 0.2.3 — 2026-11-05

- The title bar shows the same, more detailed logo as the app icon.

## 0.2.2 — 2026-11-05

- The paper fills the whole page card, and panning stops at its edge instead of showing a blank border.

## 0.2.1 — 2026-11-05

- More room to write: a slimmer page header with a clear edge where the paper starts.
- One set of pens: your pens, a highlighter group and the pen's settings, clearly labelled.
- Recordings can always be removed from their ⋯ menu, however narrow the window.
- Android: no more freezing when the screen rotates or dark mode switches.
- Typing with the on-screen keyboard keeps your note in view; tapping a page with a recording starts a note again.
- Many smaller layout, dark mode and wording fixes.

## 0.2.0 — 2026-11-04

- A short welcome tour, a help page and a feedback button.
- Page history: bring back an earlier version of any page (⋯ ▸ Page history).
- Lock a section with a password; its pages are encrypted.
- Restore a backup and import Markdown files and folders (Settings ▸ Your data).
- Pages changed on two devices can be compared side by side.
- Notes are stored one file per page: faster with big notebooks and safer.
- Search finds words in handwriting and PDF printouts.
- Recordings can be turned into text with your AI key.
- On phones the side panels fold away; better pen handling and accessibility.
- Android: pick files, "Share to Leaf Notes" from other apps, open attachments, and follow the system language.

## 0.1.2 — 2026-11-04

- The interface is available in English, German and French.
- Android: the app has its launcher icon, and the top of the app no longer sits under the status bar.

## 0.1.1 — 2026-11-04

- Android: the app keeps clear of the system bars.
- With finger drawing off, touching the page with a stylus picks up the pen by itself.

## 0.1.0 — 2026-11-04

The first beta.

- Notebooks, sections and pages, with favourites, tags, a task list, search and a quick page finder.
- Type anywhere on a page, or write with a pen: pressure, smoothing, highlighters, shapes that snap into place, and paper backgrounds.
- Handwriting to text and to LaTeX, offline.
- PDF printouts to write on, and PDF export.
- Audio recordings linked to what you wrote.
- Flashcard decks with spaced repetition.
- AI with your own key, and sync through Google Drive, a synced folder or WebDAV.
