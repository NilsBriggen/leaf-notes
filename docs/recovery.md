# Recovery runbook: when the shared copy needs help

This is for the moments sync stops or complains, and for anyone helping someone whose sync does.
Your notes on each device are **never** changed by any of the steps below unless a step says so:
each device keeps its own full copy, plus daily backups in its `backups/` folder (restore one from
Settings ▸ Your data ▸ Restore a backup).

Everything here happens in **Settings ▸ Sync ▸ Sync health ▸ Shared copy upkeep**.

## 0. First: export the sync report

Settings ▸ Sync ▸ Sync health ▸ **Export report…**. It has no passwords, sign-ins, addresses or note
text. It shows what each round did, which is what you (or whoever helps you) need to tell the cases
below apart. Do this before changing anything.

## 1. Find out what is wrong: Check

Press **Check**. It reads the shared `library.json`, every page it names and the list of attachments,
and compares attachment sizes with this device's copies. It changes nothing, with one exception: a
page or attachment that is named but sits in the clean-up's trash is moved back (§5). Possible results:

| Result | What it means | Go to |
| --- | --- | --- |
| All pages and files are there and read fine | The shared copy is healthy | §6 if sync still fails |
| `page N is missing` / `page N can't be read` | A page file is gone or cut off (a provider without atomic writes, a sync tool that lost it, someone deleting files by hand) | §2 |
| `NAME is missing` / `NAME is damaged` | An attachment is gone, cut off, or (deep check) has different bytes | §3 |
| `library.json can't be read` | The file that lists everything is damaged: **no device can sync** until it is fixed | §4 |
| There is no shared copy yet | Nothing synced to this place yet, or the settings point somewhere else | check the address/folder |
| "N page(s) are newer than the shared library says" | Another device was in the middle of a round. Not a problem: the next sync sorts it out | — |

"The synced notes come from a newer Leaf Notes" is not damage: update the app on this device.

## 2. Missing or unreadable pages

Press **Verify & repair** on a device that has the page. For each page it reports one of:

- **put back** — this device had exactly the version the shared copy names (in its notes or in its
  last synced state) and uploaded it. Done.
- **put back with this device's version** — the exact version isn't on this device, so its own
  version was uploaded so other devices can sync again. `library.json` is not rewritten, so a device
  that has the newer version keeps it. To get the newest version back into the shared copy, run
  **Verify & repair** on *that* device too, or simply edit the page there (any change uploads it).
- **not on this device** — repair from a device that has the page.

Which device to use: the one that synced most recently (Sync health ▸ "Last synced"). If unsure, run
Verify & repair on each device in turn; repairing never removes anything.

## 3. Missing or damaged attachments

**Verify & repair** downloads every attachment, compares it byte for byte with this device's copy and
uploads this device's copy where the shared one is missing, shorter, or different. Attachments never
change once written (a new picture or recording gets a new name), so this device's copy is the right
one. "Not on this device" means: run it on the device that added the picture, PDF or recording.

Recordings over the size limit in Settings ▸ Sync stay on the device that made them by design; they
are not reported as missing.

## 4. `library.json` is damaged (sync stopped everywhere)

This is the one problem that stops every device, and sync deliberately never overwrites it by itself.

1. Pick the device with the **newest notes**: the one that synced last before the problem started
   (compare "Last synced" in Sync health on each device, or look at the newest edits).
2. On a **shared folder**, look first whether `LeafNotes/notes.prev.json` exists and is recent: it is
   the previous `library.json`. Copying it over `LeafNotes/library.json` by hand restores the last
   good state with nothing rebuilt (then run **Check**).
3. Otherwise, on the device from step 1: **Check** ▸ **Rebuild from this device…** ▸ **Rebuild**.
   It uploads this device's pages and attachments, then writes a new `library.json` from this
   device's notes (only if nobody replaced the damaged one meanwhile). On a shared folder the damaged
   file is kept as `notes.prev.json`.
4. Sync the other devices. Each merges its own notes with the rebuilt copy, the same way it merges
   after being offline. Edits that only existed in the damaged `library.json` and on no device are
   gone; edits on other devices made since their last sync are kept (both versions, if two devices
   changed the same page: see Sync conflicts in the sidebar).

Why the newest device: the other devices treat the rebuilt copy like any shared change. If it came
from a device that was behind, the others may take its older version of pages they had not changed
themselves since.

## 5. The clean-up

Unused pages and attachments (from rounds that broke off before naming them, failed deletes, older
versions) are cleaned up by themselves once a day after a sync, or with **Clean up**. It is built to
be safe to ignore, and it works in **two phases** so that a blob is never deleted in the same moment a
device starts using it again:

1. **Into the trash.** A blob that nothing refers to, seen unused in two clean-ups **at least a week
   apart**, is *moved* to `LeafNotes/trash/` under the same relative path (`trash/files/NAME`,
   `trash/pages/ID.json`; on a server without move it is copied there, and only then deleted from its
   place). Nothing is deleted yet. A device that was away for weeks and names such a blob right then
   (it uploads it, then writes `library.json`) does not lose it: right after the moves the clean-up
   reads `library.json` again and puts back at once whatever it names now.
2. **For good.** A *later* clean-up deletes a trashed blob only if it is still unused by what
   `library.json`, this device's notes and this device's last synced state name at that moment. If
   something refers to it again it is moved back to its place instead.

Whenever a page or attachment that `library.json` names is missing from its place but sits in the
trash, **Check**, **Verify & repair** and every sync round's download move it back by themselves and
carry on as if it had never moved. It is not reported as missing (the sync report's `verify` line says how
many it put back: `restored=N`).

Other rules, unchanged:

- a device that uploaded something and went offline before naming it has a week to come back (and
  even after that its next sync simply uploads again whatever is missing);
- the clean-up removes nothing when the shared copy has a missing or unreadable page, a damaged
  `library.json`, a locked section from an older version (before per-file lists), or when another
  device synced in between;
- it never moves more than half of everything at once. If you see "More than half of the shared copy
  looks unused", something is off (settings pointing at an old or wrong folder, a provider that lost
  `library.json`'s contents): run **Check**, compare with §1, and don't delete anything by hand;
- the `trash/` folder is not part of the shared copy as far as the clean-up and **Check** go: its
  contents are never counted as unused or as live, and names this app never writes are left alone
  there too;
- a place that can't keep a trash folder is never cleaned up ("This place can't keep a trash folder,
  so nothing was removed").

If you ever need something back by hand (for example after deleting from the app's side by mistake):
copy it from `LeafNotes/trash/files/` or `LeafNotes/trash/pages/` into the folder of the same name
beside it, then run **Check**. The trash is emptied only by the second phase above; emptying it by
hand is safe once no device is behind on syncing.

Removing files by hand from `LeafNotes/files` or `LeafNotes/pages` is never needed. If you did, run
**Verify & repair** on each device.

## 6. Sync Doctor: the history logs (0.9)

Since 0.9 every device keeps a history log of each page it writes, `LeafNotes/logs/{page}.{device}.json`,
and `library.json` names each with a hash. Two devices that changed the same page offline are merged
paragraph by paragraph from these logs (a paragraph changed on both is kept twice on the page, not as an
"(other device)" page). A page title changed on both: the change with the later clock stays the title,
the other title is kept as a heading block at the bottom of the same page, so search finds both. A
flashcard deck shows only its cards, so there the other title becomes a card at the end of the deck
(the title on the front, the back empty: it isn't studied until you give it an answer). The
next sync turns that heading or card into an ordinary one you can edit or delete. The page's other fields
(paper, page or subpage, kind) are settings, not text, and the later change wins. **Check** and
**Verify & repair** look after them too:

| Finding | Meaning | Repair |
| --- | --- | --- |
| the history of page N from device D is missing / can't be read | a log went missing or was cut off | put back from this device's copy of D's changes (if this device has none: run it on D) |
| the shared copy lost changes this device made to page N | this device's log there is an older version (a folder sync tool rolled it back) | this device's log is sent again |
| the history of page N doesn't match the page | an older Leaf Notes wrote the page, or a log is gone | the page as the shared copy holds it is recorded from this device, so every device merges from the same start |

Not problems: pages whose history another device is writing right now (checked next time), paragraphs or
titles kept twice (the next sync settles them), and an older Leaf Notes having written `library.json` last (the next
sync from 0.9 names the logs again). A device that hasn't synced for two months is listed: until it does,
the other devices keep the old history uncompacted (a device's log is compacted into a snapshot only once
every device that keeps a log of the page has acknowledged it).

Pages gone for good (Recently deleted emptied, or moved into a locked section) take their history along,
here and in the shared copy. Deleting `LeafNotes/logs` by hand loses history, never notes: where a log
is missing devices merge with the three-way merge as before, and **Verify & repair** puts back what the
devices still hold in their own copies.

## 7. Point-in-time restore

`sync::history(home, page)` lists the moments a page changed (from this device's log; exact back to its
last compaction, `earliest_ms`); `sync::page_at` / `sync::shared_page_at` give the page as it was at any
of them (the second reads every device's log in the shared copy as well), and `sync::restore_at` /
`sync::insert_restored` put it back as a new page "… (restored)" next to the page, or into the section it
was deleted from. Nothing is overwritten. A page the clean-up already moved to the shared copy's trash
(§5) comes back the same way with `sync::shared_trash` and `sync::from_shared_trash`, until the second
phase deletes it.

## 8. Sync health says something else

| Status | What to do |
| --- | --- |
| Can't reach the shared copy | Network or server down; it retries by itself (30 s, doubling up to 15 min) |
| Another device is syncing | Wait; it retries by itself |
| Sign-in needed | Settings ▸ Sync: sign in to Google again, or fix the WebDAV user/password |
| The shared copy is full | Free space on the server/Drive, or raise the recording size limit |
| Check the settings above | The folder/address is wrong or doesn't exist |
| The shared copy can't be read | §4 |

If none of this helps, open an issue with the exported sync report attached:
<https://github.com/NilsBriggen/leaf-notes/issues/new>.

## Files on each device (for whoever helps)

In the app's data folder (Settings ▸ Your data shows how much is stored there):

- `sync-base.json` — the last state this device and the shared copy agreed on (used to merge).
- `sync-gc.json` — when the clean-up first saw each unused blob in the shared copy, and which blobs it moved to the trash and when.
- `sync-health.json`, `logs/sync.log` — what the Sync health panel and the report show.
- `sync-uploads.json` — big uploads that stopped part way and will resume.
- `oplog/{page}.json` — this device's history log of each page (0.9); `oplog/index.json` — which logs
  in the shared copy it has read, and its clock.

Deleting `sync-base.json` is safe but makes the next round merge everything again (possibly with
conflict copies). Deleting `sync-gc.json` only restarts the clean-up's week (and the trash's wait for the final delete).
Deleting `oplog/` loses this device's history (restore points) but no notes: the next round reads the
shared copy's logs again.
