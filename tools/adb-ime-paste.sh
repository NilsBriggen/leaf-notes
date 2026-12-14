#!/bin/sh
# Drives the soft-keyboard (IME), typing, hardware-keyboard shortcut and paste flows of the installed Leaf Notes
# app over adb and checks what can be checked from outside the app. The page is a GL canvas, so text on it can't
# be read back: the script asserts keyboard state, that the process never died or restarted and that no
# crash/ANR was logged, and leaves a screenshot of every step in the output folder with a "LOOK:" line saying what
# a human (or a vision model) must see in it. LOOK lines are the actual paste / shortcut verdicts.
#
#   sh tools/adb-ime-paste.sh [-s SERIAL] [-o OUTDIR] [-p PACKAGE] [-t X,Y] [--no-rotate]
#
#   -t X,Y   where to tap to open a text field, in screen pixels. Default: the search icon of the phone layout
#            (74% across, 5.5% down), which opens the go-to-page palette. On a tablet, pass the icon's position.
#
# Needs: adb, one device or emulator with the app installed, Android 13+ for the Ctrl+key chords (older versions
# skip those steps). Exit 0 = every automated assertion held, 1 = one failed, 2 = setup problem.
set -u
PKG=org.leafnotes.app
SERIAL=
OUT=
ROTATE=1
TAP=
while [ $# -gt 0 ]; do
  case "$1" in
    -s) SERIAL=$2; shift 2 ;;
    -o) OUT=$2; shift 2 ;;
    -p) PKG=$2; shift 2 ;;
    -t) TAP=$2; shift 2 ;;
    --no-rotate) ROTATE=0; shift ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1 (see --help)"; exit 2 ;;
  esac
done
ADB="adb"
[ -n "$SERIAL" ] && ADB="adb -s $SERIAL"
[ -n "$OUT" ] || OUT="input-check-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$OUT"

FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
note() { echo "      $1"; }
look() { echo "LOOK  $1"; }
shot() { $ADB exec-out screencap -p > "$OUT/$1.png" 2>/dev/null && note "screenshot: $OUT/$1.png"; }
ime_shown() { $ADB shell dumpsys input_method 2>/dev/null | grep -q 'mInputShown=true'; }
pid() { $ADB shell pidof "$PKG" 2>/dev/null | tr -d '\r' | awk '{print $1}'; }
wait_ime() { # wait_ime true|false : the keyboard needs a moment to slide in or out
  i=0
  while [ $i -lt 20 ]; do
    if [ "$1" = true ]; then ime_shown && return 0; else ime_shown || return 0; fi
    sleep 0.25; i=$((i + 1))
  done
  return 1
}
foreground() { $ADB shell dumpsys activity activities 2>/dev/null | grep -E 'topResumedActivity' | grep -q "$PKG"; }
launch() { $ADB shell monkey -p "$PKG" -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; sleep 3; }

$ADB get-state >/dev/null 2>&1 || { echo "no adb device (adb devices)"; exit 2; }
$ADB shell pm list packages 2>/dev/null | grep -q "package:$PKG\$" || { echo "$PKG is not installed on the device"; exit 2; }
SDK=$($ADB shell getprop ro.build.version.sdk | tr -d '\r')
MODEL=$($ADB shell getprop ro.product.model | tr -d '\r')
VER=$($ADB shell dumpsys package "$PKG" | grep -m1 versionName | tr -d '\r ')
SIZE=$($ADB shell wm size | tr -d '\r' | awk -F': ' '/Override/ {o=$2} /Physical/ {p=$2} END {print (o != "" ? o : p)}')
W=${SIZE%x*}; H=${SIZE#*x}
if [ -z "$TAP" ]; then TAP="$((W * 74 / 100)),$((H * 55 / 1000))"; fi
TX=${TAP%,*}; TY=${TAP#*,}
echo "device: $MODEL, API $SDK, screen ${W}x${H}; app $VER; text field tap at $TX,$TY; output: $OUT"
combo() { # combo KEY KEY ... : a chord (Android 13+)
  if [ "$SDK" -ge 33 ]; then $ADB shell input keycombination "$@"; return 0; fi
  note "skipped chord $* (needs Android 13+)"; return 1
}

# ---- 0. fresh start ---------------------------------------------------------------------------------------
$ADB logcat -c
$ADB shell am force-stop "$PKG"
launch; sleep 2
P0=$(pid)
if [ -n "$P0" ]; then pass "app is running (pid $P0)"; else fail "app did not start"; exit 1; fi
foreground && pass "app is in the foreground" || fail "app is not in the foreground"
ime_shown && fail "keyboard is up before anything was tapped" || pass "keyboard is hidden at start"
shot 01-start

# ---- 1. the keyboard opens for a text field --------------------------------------------------------------
$ADB shell input tap "$TX" "$TY"
if wait_ime true; then pass "keyboard shows when a text field opens"; else fail "keyboard did not show (is -t X,Y on the search icon? see 02-field-open.png)"; fi
sleep 1
shot 02-field-open
look "the go-to-page palette is open and its field has the cursor"

# ---- 2. typing -------------------------------------------------------------------------------------------
$ADB shell input text 'leaf%snotes%stest'
sleep 0.8
shot 03-typed
look "the field reads 'leaf notes test': no dropped or doubled letters, the spaces are kept"

# ---- 3. hardware-keyboard shortcuts (Book Cover Keyboard, DeX) ------------------------------------------
if combo KEYCODE_CTRL_LEFT KEYCODE_A; then
  combo KEYCODE_CTRL_LEFT KEYCODE_V
  sleep 0.6
  shot 04-ctrl-chords
  look "Ctrl+A selected the text and Ctrl+V replaced it with the (empty or old) clipboard. BUG if the field now ends in a literal 'a' / 'v' letter instead: the modifier was lost (winit Android sends no ModifiersChanged)"
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25; do $ADB shell input keyevent KEYCODE_DEL; done
  sleep 0.4
fi

# ---- 4. paste text that really is on the system clipboard -----------------------------------------------
# Seed the clipboard from a native Android field (Settings search), so it doesn't depend on the app under test.
$ADB shell am start -a android.settings.APP_SEARCH_SETTINGS >/dev/null 2>&1
sleep 2
SEED=PASTE-$(date +%H%M%S)
$ADB shell input text "$SEED"
sleep 0.4
$ADB shell input keycombination KEYCODE_CTRL_LEFT KEYCODE_A 2>/dev/null
$ADB shell input keyevent KEYCODE_COPY
sleep 0.5
shot 05-clipboard-seed
note "clipboard seeded with '$SEED' from the Settings search field (screenshot shows it selected)"
$ADB shell input keyevent KEYCODE_BACK; sleep 0.5
$ADB shell input keyevent KEYCODE_BACK; sleep 0.5
launch
foreground && pass "back in Leaf Notes" || fail "could not return to Leaf Notes"
$ADB shell input tap "$TX" "$TY"; wait_ime true >/dev/null; sleep 1
$ADB shell input keyevent KEYCODE_PASTE
sleep 1
shot 06-paste-key
look "KEYCODE_PASTE put '$SEED' into the field. BUG if the field is still empty: clipboard bridge regressed (t_ab2c2c37)"
$ADB shell input keyevent KEYCODE_DEL
combo KEYCODE_CTRL_LEFT KEYCODE_V
sleep 1
shot 07-paste-ctrl-v
look "Ctrl+V put '$SEED' into the field. Known failing until t_ef443f80 (modifiers never reach the app): a literal 'v' or nothing is expected for now"

# ---- 5. keyboard state survives a rotation (the activity must not restart) ----------------------------
if [ "$ROTATE" = 1 ]; then
  OLD_ACC=$($ADB shell settings get system accelerometer_rotation | tr -d '\r')
  OLD_ROT=$($ADB shell settings get system user_rotation | tr -d '\r')
  $ADB shell settings put system accelerometer_rotation 0
  $ADB shell settings put system user_rotation 1
  sleep 2.5
  shot 08-rotated
  [ "$(pid)" = "$P0" ] && pass "same process after rotating (no restart)" || fail "process changed on rotation (app restarted or crashed)"
  look "the palette is still open, still shows what was typed, and the layout fits the landscape screen"
  $ADB shell settings put system user_rotation "${OLD_ROT:-0}"
  $ADB shell settings put system accelerometer_rotation "${OLD_ACC:-1}"
  sleep 2
fi

# ---- 6. the keyboard goes away again ---------------------------------------------------------------------
$ADB shell input keyevent KEYCODE_BACK
if wait_ime false; then pass "BACK hides the keyboard"; else fail "keyboard still up after BACK"; fi
shot 09-after-back
foreground && pass "app still in the foreground after the first BACK" || fail "first BACK left the app instead of only closing the keyboard"

# ---- 7. text shared from another app (Share to Leaf Notes) ---------------------------------------------
$ADB shell am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT 'shared from adb: leaf notes paste test' \
  -n "$PKG/.LeafActivity" >/dev/null 2>&1
sleep 3
foreground && pass "app in the foreground after a text share" || fail "app not in the foreground after a text share"
shot 10-shared-text
look "the shared text landed on a page or in the inbox as a new note, and the page below it is intact"
$ADB shell am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT 'second share while the app is open' \
  -n "$PKG/.LeafActivity" >/dev/null 2>&1
sleep 2
shot 11-shared-twice

# ---- 8. nothing died along the way ---------------------------------------------------------------------
P1=$(pid)
if [ -n "$P1" ] && [ "$P1" = "$P0" ]; then pass "one process for the whole run (pid $P1)"; else fail "process id changed ($P0 -> ${P1:-none}): the app crashed or was restarted"; fi
$ADB logcat -d -b crash > "$OUT/crash.log" 2>/dev/null
$ADB logcat -d > "$OUT/logcat.log" 2>/dev/null
if grep -q "$PKG" "$OUT/crash.log"; then fail "crash buffer mentions $PKG (see $OUT/crash.log)"; else pass "no crash logged for $PKG"; fi
if grep -E "ANR in $PKG" "$OUT/logcat.log" >/dev/null; then fail "ANR logged (see $OUT/logcat.log)"; else pass "no ANR logged"; fi

echo
if [ "$FAILS" -eq 0 ]; then echo "automated checks passed; now settle every LOOK line with the screenshots in $OUT"; else echo "$FAILS automated check(s) failed"; fi
[ "$FAILS" -eq 0 ]
