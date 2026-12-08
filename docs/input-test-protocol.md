# Input test protocol (pen, palm, touch, keyboard, paste)

The input code that is hardest to get right lives in the vendored winit Android backend
(`vendor/winit/src/platform_impl/android/`) and in Android itself. This is how it is tested, and the checklist
that has to be run on a real device before an input-related card gets Quality sign-off.

## 1. What CI covers (no device needed)

| Layer | Where | Run |
|---|---|---|
| Palm-guard rules (hover, grace, pen down, held finger-downs, rejected ids) | `vendor/winit/src/platform_impl/android/palm.rs`, `mod tests` | `cargo test --release palm_guard` |
| Whole `MotionEvent` sequences through `PalmGuard::motion`, the same function the Android event loop calls | `src/palm_fixtures/*.motion`, replayed by `src/palm_replay_tests.rs` | `cargo test --release palm_replay` |
| Finger touches through the app (pan, pinch, two-finger undo) | `src/headless.rs` | `cargo test --release` |

CI runs all of these in the `appimage` and `msi` jobs. The `.motion` format and how to add a sequence are in
`src/palm_fixtures/README.md`. **Every palm/pen bug fix needs a new `.motion` file reproducing it first.**

What the fixtures do not cover: Android's real `MotionEvent` values (is the S Pen reported as `TOOL_TYPE_STYLUS`,
how large is a real palm's `touch_major`, does the hover stream really end with `HOVER_EXIT`). That is what section 3
checks on the tablet, and what the result is fed back into the fixtures with.

## 2. Setup for a device run

* Build: the APK from the PR's CI run (`apk` job), or `sh tools/android-build.sh`. Note the version and commit in the result.
* Devices (note which ones were used):
  * **A: Galaxy Tab S11 + S Pen** (EMR, no battery, reports hover; density about 2.0 so 110 dp is about 220 px).
  * **B: a phone or tablet with an active stylus** (USI / Bluetooth / capacitive-active; may not report hover) if one is at hand. If not, say "B: not tested".
  * **C: finger only** (any phone), for the no-pen regression items.
* Developer options on: **Pointer location** (shows `HOVER` vs touch, pressure, size) and **Show taps**.
* In the app: Settings, palm-rejection grace time at its default (500 ms), pen detection on.
* A page with some text and a few strokes already on it, so nothing is a blank canvas that hides damage.

## 3. Pen and palm checklist

Mark each row Pass / Fail / n.a. Rest the side of the hand on the screen like writing, unless the row says otherwise.
"Fixture" is the automated twin; if the row fails on the device but the fixture passes, the device behaves
differently from the recorded sequence: capture it (section 5).

| ID | Steps | Expected | Fixture | A | B | C |
|---|---|---|---|---|---|---|
| P-01 | Hold the S Pen 1 cm above the glass, move it, take it away. Pointer location shows the hover. | Hover is reported as stylus (`HOVER` with a stylus tool, not mouse). The hover enter/move/exit stream arrives and stops. | `hover_tools`, `stale_hover` | | | n.a. |
| P-02 | Pen tool selected. Write a full page of text with the hand resting on the glass the whole time. | No stray marks, no pan, no zoom, no undo from the hand. | `pen_then_palm` | | | n.a. |
| P-03 | Rest the palm on the glass first, then bring the pen in and write. | The palm never draws or pans. A mark or jump in the first 300 ms before the hover is reported is acceptable (known tradeoff); it must be cancelled, not left behind. | `palm_then_pen`, `armed_palm_before_pen` | | | n.a. |
| P-04 | Write a word, lift the pen, put the hand down within half a second, move it, lift it. | Hand is ignored. | `palm_after_lift` | | | n.a. |
| P-05 | Lift the pen away from the screen, wait longer than the grace time, then pan with one finger. | Pan works again (no permanent block). Wait 3 s with the pen parked at hover height without moving: fingers must work again after 2 s even if the hover is stuck. | `palm_then_pen`, `stale_hover` | | | n.a. |
| P-06 | Put a whole fist / flat hand on the screen with no pen anywhere. | Nothing happens (large contact is a palm). Note the `touch_major` shown or measured. Threshold: 110 dp, about 220 px at density 2.0. A normal fingertip must stay below it. | `large_contact`, `palm_tool_type` | | | |
| P-07 | Normal fingertip taps, drags, two-finger pinch, with no pen near. | All work as before the palm guard. | `two_finger_tap` | n.a. | n.a. | |
| P-08 | Setting "Tap to undo and redo" on, no pen near: two fingers land together on the page (undo), then three (redo). Negative: same taps over a dialog/menu, or while editing a text field. | Undo / redo fire on the page only; nothing fires over a dialog or while typing. | `two_finger_tap` | | | |
| P-09 | Write, lift, then within 500 ms tap with two fingers. | No undo fires. | `two_finger_tap_after_pen` | | | n.a. |
| P-10 | Pen tool armed: tap quickly with one finger on a note link / button. | The tap still works (a 40 ms hold must not swallow quick taps). Pan with one finger starts without noticeable lag. | `armed_quick_tap`, `two_finger_tap_pen_armed` | | | |
| P-11 | Settings: drag the grace slider to 0, then repeat P-04. Put it back to 500 ms afterwards. | At 0 the hand is no longer ignored after the lift (guard off), but a hand on the glass while the pen touches is still ignored. | `grace_off` | | | n.a. |
| P-12 | Settings: slider to a long value (1500 ms), repeat P-04 and P-05. | Palm ignored for longer; fingers still come back afterwards. Report how the 500 ms default feels: too short, right, too long. | n.a. | | | n.a. |
| P-13 | Eraser end of the S Pen (flip it) hovering and touching. | Erases, and counts as the pen for palm rejection. Hover with the eraser end blocks fingers like the tip does. | `hover_tools` | | | n.a. |
| P-14 | Hold the S Pen side button while drawing. | Button state still reaches the app (side-button behaviour as before). | n.a. | | | n.a. |
| P-15 | Start a stroke, pull the notification shade down (or switch apps) mid-stroke, come back. | No finger stays "stuck" blocked or held. Pan works right away. | `focus_lost` | | | |
| P-16 | Hover the pen, then pinch with the other hand. | Pinch is blocked while the pen hovers (by design). It works again after the pen leaves. | `pen_then_palm` | | | n.a. |
| P-17 | Fast scribble across the page, then a very fast circle. | Stroke follows the pen without straight-line segments (history samples are sent). No dropped start of strokes. | n.a. | | | n.a. |
| P-18 | Active stylus only (device B): does the stylus show as `TOOL_TYPE_STYLUS` in Pointer location? Does it send hover? | If no hover: palm rejection relies on the grace time after the first pen contact; the first palm touch before the first pen touch cannot be ignored. Note exactly what is reported. | n.a. | n.a. | | n.a. |

### What to record for the numbers the guard relies on
* Largest `touch_major` seen for a resting palm and for a firm fingertip (Pointer location "Size").
* Whether a palm is ever reported as `TOOL_TYPE_PALM` or with `FLAG_CANCELED` (Android 13+ may cancel it itself).
* Delay between a palm landing and the first pen hover/touch event, when writing normally (is 40 ms enough?).

## 4. IME, typing and paste

Automated driver (needs adb, a device or emulator with the app installed):

```sh
sh tools/adb-ime-paste.sh -s <serial> -o out/ime-run
```

It opens the go-to-page palette (default tap target is the phone layout's search icon; on the tablet pass
`-t X,Y`), checks the soft keyboard shows and hides, types text, tries Ctrl+A / Ctrl+V and `KEYCODE_PASTE` against a
clipboard seeded from Android's own Settings search, rotates the screen, sends a text share into the app and fails if
the process restarts or a crash/ANR is logged. Text inside the GL canvas cannot be read back, so every `LOOK` line
printed must be settled by someone looking at the screenshot named above it. Attach the output folder to the card.

Manual extras on the Tab S11, in addition to the script:

| ID | Steps | Expected | Result |
|---|---|---|---|
| I-01 | Tap a text block, type with Samsung Keyboard, then with Gboard (if installed). | Keyboard appears, text lands in the block, no doubled or dropped characters, autocorrect / suggestion strip commits correctly. | |
| I-02 | Keyboard open: rotate, split-screen, floating keyboard. | Layout re-fits, caret stays visible, no restart. | |
| I-03 | Copy text in another app, tap a text block in Leaf Notes, use the keyboard's clipboard chip or long-press paste. | Text is pasted (clipboard bridge, t_ab2c2c37 / PR #7; a failure is a regression). | |
| I-04 | Select text in Leaf Notes, copy, paste into another app. | Text arrives (clipboard bridge, t_ab2c2c37 / PR #7; a failure is a regression). | |
| I-05 | Hardware keyboard (Book Cover): Ctrl+Z, Ctrl+C, Ctrl+V, Ctrl+K, Shift+arrows. | Act as shortcuts. (Known failing until `t_ef443f80`, see Known issues.) | |
| I-06 | Share text and a picture from another app into Leaf Notes. | Arrives as a new note / on the page; app stays usable. | |
| I-07 | S Pen handwriting-to-text field (Samsung "Scribble") if offered over text fields. | Note behaviour; not a pass/fail until a card covers it. | |
| I-08 | Settings ▸ AI (or Sync ▸ WebDAV): tap Server address, then Model, then API key, then back to Server address, quickly. | The keyboard stays up the whole time (no hide/show flicker); each field keeps focus when the page re-fits. | |
| I-09 | Open the keyboard in a note, press Back (keyboard goes), tap the same text again. Repeat with the keyboard floating and with a split keyboard (Samsung/Gboard settings). | Back hides it and nothing brings it back by itself; the next tap shows it once. Layout re-fits in the same frame the keyboard opens; a floating keyboard leaves the layout alone. | |
| I-10 | Dark and light app theme, portrait and landscape, with a camera cutout / 3-button navigation if available. | Status and navigation bar icons are readable on both themes, nothing is hidden under a bar or the cutout, content draws edge to edge. | |
| I-11 | Tap into a note (keyboard up), then tap empty paper (and, separately, just under the note). Then tap empty paper again. Repeat in Settings ▸ AI: tap Server address, then a blank spot in the dialog. (Samsung Keyboard.) | The first tap outside drops the cursor and hides the keyboard; it starts no new note and the keyboard doesn't flicker back. The second tap on empty paper does nothing either (starting a note by tapping paper is off by default on touch, see I-13). | |
| I-12 | Keyboard open in a note, press Back, then tap empty paper. Then tap the note again. | The tap on empty paper drops the cursor and the keyboard stays down; a tap on the note shows it once. | |
| I-13 | Fresh install (or never touched Settings ▸ Notes & pages ▸ Click empty paper to type): tap empty paper with a finger, on a blank page and on a page with notes. Then Insert ▸ Text (¶). Then, with the S Pen, tap empty paper (Draw with a finger off, the default). | Finger tap on empty paper: nothing opens (no note, no keyboard, the toggle in Settings reads off). Insert ▸ Text creates a note with the cursor in it and the keyboard up. S Pen tap on empty paper: by default it picks up the pen (Draw tab, pen tool) and starts no note, as before. Only with "Draw with a finger" on does a stylus tap start a note. | |
| I-14 | Switch "Click empty paper to type" on in Settings, tap empty paper with a finger, force-stop and reopen the app, tap empty paper again. Then switch it off, restart, tap. Upgrading from the previous build: if it was switched off in that build, it is still off. | On: a tap starts a note, also after the restart. Off: it stays off after a restart. Your choice survives upgrading. | |
| I-15 | Tab S11, S Pen, Settings ▸ Appearance ▸ "Fold the toolbar while writing" **on**. Open the toolbar with its handle and write a few lines the way you take notes: words, a lift to start the next line, a short look at the page. Then stop writing and watch the toolbar. Repeat with it **off**. Also: open the toolbar, write one line, open any menu or dialog from the toolbar right away and leave it open for 5 s. | The toolbar never goes at the moment the pen lifts and never while you are writing on (no fold under the pen between words or lines). About 1.5 s after the last stroke it folds; a stroke started before that cancels the fold. The page and ink do not move when it folds. With a menu or dialog open it stays; it folds about 1.5 s after you close it. With the setting off it never folds by itself. Say if 1.5 s feels too short or too long (`RIBBON_FOLD_IDLE_SECS` in `src/lib.rs`). | |

## 5. Capturing a real sequence for a new fixture

1. Reproduce the problem with Pointer location on and screen recording running (`adb shell screenrecord /sdcard/pg.mp4`).
2. From the recording and the overlay, write the events down in the `.motion` format (`src/palm_fixtures/README.md`): time, action, tool, position, `touch_major`. The overlay shows tool and size per pointer.
3. Add the file, list it in `FIXTURES` in `src/palm_replay_tests.rs`, run `cargo test --release palm_replay`. It must fail before the fix and pass after.

## 6. Known issues found while writing this protocol

* Hardware-keyboard modifiers never reach the app on Android (winit emits no `ModifiersChanged`): Kanban `t_ef443f80`.
* Ctrl+V and every other chord depend on that modifier bug, so they stay known-failing until `t_ef443f80` lands.
  Script step 07 and I-05 are expected to fail until then.

The modifier bug was reproduced on an API 34 emulator with the installed build 0.3.2 and confirmed in the source of
main; the Tab S11 run should confirm it on 0.4.x.

Fixed, kept as regression checks: the missing Android system clipboard bridge (`t_ab2c2c37`, PR #7, duplicate
`t_7c6160d0`). `KEYCODE_PASTE` (script step 06), I-03 and I-04 must now pass.

## 7. Result template (paste into the Kanban card)

```
Build: <version / commit / apk job>   Date: <>   Tester: murphy
Devices: A <model, Android, density>   B <model or "not tested">   C <model>
Palm/pen: P-01 pass, P-02 FAIL (<what happened>), ...
IME/paste: script output attached (<folder>), I-01 pass, ...
Numbers: palm touch_major max <>, fingertip max <>, palm-to-pen delay <> ms
New fixtures added: <files or none>
Verdict: sign-off / blocked by <cards>
```
