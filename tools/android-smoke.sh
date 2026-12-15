#!/bin/sh
# Android smoke test: install an APK on the running emulator (or the one connected device), start Leaf Notes,
# use it for a moment, and fail on a startup crash, a native crash, an ANR, or the app not staying in front.
#   sh tools/android-smoke.sh LeafNotes.apk [out-dir]
# Used by .github/workflows/android-smoke.yml (nightly); works the same against a local emulator.
# Leaves logcat.txt, screenshot.png, am-start.txt and verdict.txt in out-dir (default target/android-smoke).
# Knobs: SMOKE_PACKAGE (org.leafnotes.app), SMOKE_SECS (how long it must stay up after the taps, 30),
#        SMOKE_OVERLAY (a font overlay to switch on and off again mid-run, default com.android.theme.font.notoserifsource;
#        empty = skip that part).
# The overlay toggle makes Android relaunch the activity (Config changes=80000000, CONFIG_ASSETS_PATHS: the same thing
# a wallpaper / Material You change or a package update does). Before the fix the native side never answered onDestroy
# and the app ANRed; now the process must live on, the activity must come back (LeafActivity logs onCreate/onDestroy
# under the tag LeafNotes) and the app must stay in front and responsive. The overlay is always put back, even on failure.
set -u
APK=${1:?usage: sh tools/android-smoke.sh LeafNotes.apk [out-dir]}
OUT=${2:-target/android-smoke}
PKG=${SMOKE_PACKAGE:-org.leafnotes.app}
SECS=${SMOKE_SECS:-30}
OVERLAY=${SMOKE_OVERLAY-com.android.theme.font.notoserifsource}
ADB=adb
command -v adb > /dev/null 2>&1 || ADB="${ANDROID_HOME:?put adb on PATH or set ANDROID_HOME}/platform-tools/adb"
mkdir -p "$OUT"
FAILED=0
START_AT=$(date +%s)
fail() { echo "::error::smoke: $*"; echo "FAIL: $*" >> "$OUT/verdict.txt"; FAILED=1; }
sh_() { "$ADB" shell "$@" < /dev/null | tr -d '\r'; }
: > "$OUT/verdict.txt"
note() { echo "$*" | tee -a "$OUT/verdict.txt"; }

# overlay helpers: `cmd overlay list` prints "[x] package" (enabled) or "[ ] package"
overlay_state() { sh_ cmd overlay list | sed -n "s/^\[\(.\)\] $OVERLAY\$/\1/p" | head -1; }
OVERLAY_WAS=""
OVERLAY_TOUCHED=0
overlay_set() { # overlay_set enable|disable
    OVERLAY_TOUCHED=1
    sh_ cmd overlay "$1" "$OVERLAY" | tee -a "$OUT/overlay.txt"
}
overlay_restore() {
    [ "$OVERLAY_TOUCHED" = 1 ] || return 0
    if [ "$OVERLAY_WAS" = x ]; then sh_ cmd overlay enable "$OVERLAY" > /dev/null 2>&1; else sh_ cmd overlay disable "$OVERLAY" > /dev/null 2>&1; fi
}
trap overlay_restore EXIT

# 1. a booted device with the screen on
"$ADB" wait-for-device
i=0
until [ "$(sh_ getprop sys.boot_completed)" = 1 ]; do
    i=$((i + 1)); [ "$i" -gt 180 ] && { fail "device didn't finish booting in 6 minutes"; exit 1; }
    sleep 2
done
sh_ input keyevent KEYCODE_WAKEUP > /dev/null
sh_ wm dismiss-keyguard > /dev/null 2>&1
sh_ svc power stayon true > /dev/null 2>&1
SDK=$(sh_ getprop ro.build.version.sdk)
ABI=$(sh_ getprop ro.product.cpu.abi)
echo "device: API $SDK, $ABI"

# 2. a clean install (-g: runtime permissions granted up front, so no permission dialog covers the app;
#    --no-incremental: the whole APK is on the device before it starts, not streamed in while it runs)
"$ADB" uninstall "$PKG" > /dev/null 2>&1
if ! "$ADB" install -r -g --no-incremental "$APK"; then fail "install failed"; exit 1; fi
# let the package manager settle (post-install broadcasts, overlay/asset updates) before the launch
sleep 5
"$ADB" logcat -c

# 3. start it the way the launcher does and wait for the first frame
COMP=$(sh_ cmd package resolve-activity --brief -c android.intent.category.LAUNCHER "$PKG" | tail -1)
case "$COMP" in */*) ;; *) fail "no launcher activity in $PKG ($COMP)"; exit 1 ;; esac
sh_ am start -W -n "$COMP" | tee "$OUT/am-start.txt"
grep -q "Status: ok" "$OUT/am-start.txt" || fail "the activity didn't start (am start -W)"
sleep 8
PID=$(sh_ pidof "$PKG")
[ -n "$PID" ] || fail "not running 8 s after the start"

# 4. use it a little: taps and a scroll go through the main thread's input queue, so a hung UI becomes an ANR
#    (5 s input dispatch timeout) instead of passing quietly
SIZE=$(sh_ wm size | sed -n 's/.*: *\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | tail -1)
W=${SIZE% *}; H=${SIZE#* }
[ -n "$W" ] && [ -n "$H" ] || { W=1080; H=1920; }
for xy in "50 50" "50 25" "50 75" "25 50" "75 50"; do
    sh_ input tap $((W * ${xy% *} / 100)) $((H * ${xy#* } / 100))
    sleep 1
done
sh_ input swipe $((W / 2)) $((H * 3 / 4)) $((W / 2)) $((H / 4)) 300
sleep "$SECS"

# 4b. the activity relaunch: flip the overlay on, then off again (the second flip is a relaunch too).
#     Each flip: wait for the relaunch, then tap (a hung main thread turns into an ANR within 5 s) and check the
#     process is the same one, the activity was recreated and it is in front again.
: > "$OUT/overlay.txt"
relaunches() { "$ADB" logcat -d -s LeafNotes:I < /dev/null | tr -d '\r' | grep -c "onCreate"; }
flip() { # flip enable|disable
    FLIP_OK=1
    BEFORE=$(relaunches)
    overlay_set "$1"
    sleep 10
    sh_ input tap $((W / 2)) $((H / 2))
    sleep 7
    AFTER=$(relaunches)
    [ "$AFTER" -gt "$BEFORE" ] || { fail "overlay $1: the activity was not recreated (LeafNotes onCreate count $BEFORE -> $AFTER), the test didn't exercise a relaunch"; FLIP_OK=0; }
    NOW=$(sh_ pidof "$PKG")
    [ "$NOW" = "$PID" ] || { fail "overlay $1: the app process changed (pid $PID -> ${NOW:-none}): it died during the relaunch"; FLIP_OK=0; }
    sh_ dumpsys activity activities | grep -E "mResumedActivity|topResumedActivity|ResumedActivity:" | grep -q "$PKG/" \
        || { fail "overlay $1: Leaf Notes isn't in front after the relaunch"; FLIP_OK=0; }
    [ "$FLIP_OK" = 1 ] && note "overlay $1: relaunched (onCreate $BEFORE -> $AFTER), same process $NOW"
}
if [ -n "$OVERLAY" ]; then
    OVERLAY_WAS=$(overlay_state)
    if [ -z "$OVERLAY_WAS" ]; then
        note "NOTE: overlay $OVERLAY isn't on this image (API $SDK), the relaunch part was skipped"
    elif [ "$OVERLAY_WAS" = x ]; then
        flip disable
        flip enable
    else
        flip enable
        flip disable
    fi
fi

# a last input event: a main thread that hung during the wait (e.g. on an activity restart) shows up as an ANR now
sh_ input tap $((W / 2)) $((H / 2))
sleep 7

# 5. the verdict
NOW=$(sh_ pidof "$PKG")
[ -n "$NOW" ] || fail "the app died (it was pid ${PID:-?})"
[ -n "$PID" ] && [ -n "$NOW" ] && [ "$PID" != "$NOW" ] && fail "the app was restarted (pid $PID, now $NOW): it crashed in between"
sh_ dumpsys activity activities > "$OUT/activities.txt"
grep -E "mResumedActivity|topResumedActivity|ResumedActivity:" "$OUT/activities.txt" | grep -q "$PKG/" \
    || fail "Leaf Notes isn't the app in front (finished, crashed or covered by a dialog)"
sh_ dumpsys window > "$OUT/window.txt"
grep -qE "Application (Not Responding|Error).*$PKG|$PKG.*(isn't responding|keeps stopping|has stopped)" "$OUT/window.txt" \
    && fail "an ANR or crash dialog is on screen"
"$ADB" exec-out screencap -p > "$OUT/screenshot.png" 2> /dev/null
"$ADB" logcat -d -v threadtime > "$OUT/logcat.txt"
L="$OUT/logcat.txt"
# Java/Kotlin crash: AndroidRuntime prints "FATAL EXCEPTION" then "Process: <pkg>, PID: n"
grep -A2 "FATAL EXCEPTION" "$L" | grep -q "Process: $PKG" && fail "Java crash (FATAL EXCEPTION) in $PKG"
# native crash (a Rust panic aborts: SIGABRT; a bad pointer: SIGSEGV): libc logs "Fatal signal", debuggerd ">>> pkg <<<"
grep -q ">>> $PKG <<<" "$L" && fail "native crash (tombstone) in $PKG"
grep "Fatal signal" "$L" | grep -qE "pid ${PID:-none} \(|$PKG" && fail "native crash (Fatal signal) in $PKG"
grep -q "ANR in $PKG" "$L" && fail "ANR: $PKG stopped responding"
grep -qE "Process $PKG \(pid [0-9]+\) has died" "$L" && fail "the process died"
grep -q "panicked at" "$L" && fail "a Rust panic was logged"

if [ "$FAILED" = 0 ]; then
    echo "PASS: $PKG started on API $SDK ($ABI) and stayed up and responsive for $(( $(date +%s) - START_AT )) s$( [ -n "$OVERLAY_WAS" ] && echo ", incl. two activity relaunches (overlay $OVERLAY on/off)")" | tee -a "$OUT/verdict.txt"
else
    echo "--- crash/ANR lines from logcat ---"
    grep -nE "FATAL EXCEPTION|Fatal signal|>>> $PKG <<<|ANR in|has died|panicked at|backtrace:|#[0-9]+ pc " "$L" | head -60
fi
exit "$FAILED"
