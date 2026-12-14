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
and compares attachment sizes with this device's copies. It changes nothing. Possible results:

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
versions) are removed by the clean-up, by itself once a day after a sync or with **Clean up**. It is
built to be safe to ignore:

- it only removes what it saw unused in two clean-ups **at least a week apart**, so a device that
  uploaded something and went offline before naming it has a week to come back (and even after that
  its next sync simply uploads again whatever is missing);
- it removes nothing when the shared copy has a missing or unreadable page, a damaged `library.json`,
  a locked section from an older version (before per-file lists), or when another device synced in between;
- it never removes more than half of everything at once. If you see "More than half of the shared
  copy looks unused", something is off (settings pointing at an old or wrong folder, a provider that
  lost `library.json`'s contents): run **Check**, compare with §1, and don't delete anything by hand.

Removing files by hand from `LeafNotes/files` or `LeafNotes/pages` is never needed. If you did, run
**Verify & repair** on each device.

## 6. Sync health says something else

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
- `sync-gc.json` — when the clean-up first saw each unused blob in the shared copy.
- `sync-health.json`, `logs/sync.log` — what the Sync health panel and the report show.
- `sync-uploads.json` — big uploads that stopped part way and will resume.

Deleting `sync-base.json` is safe but makes the next round merge everything again (possibly with
conflict copies). Deleting `sync-gc.json` only restarts the clean-up's week.
