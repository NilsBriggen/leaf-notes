#!/bin/sh
# Pictures of the app at the sizes we ship to, drawn without a window (same on every machine, no display needed).
#   sh tools/layout-shots.sh [OUT_DIR] [PREFIX]     (default: shots/, no prefix)
# Uses target/release/leafnotes if it is there, otherwise builds it. For a mobile-layout card: run it on main
# (PREFIX=before-), again on your branch (PREFIX=after-), and attach both sets to the PR.
#   tab-land   Galaxy Tab S11, landscape   1280x800 dp @2     (2560x1600 px)
#   tab-port   Galaxy Tab S11, portrait     800x1280 dp @2     (1600x2560 px)
#   phone-port phone, portrait              411x891 dp @2.625  (1079x2339 px)
#   phone-land phone, landscape             891x411 dp @2.625  (2339x1079 px)
#   laptop     desktop layout, no touch     1280x800 dp @1.5
# The size/scale/touch options are the app's own: leafnotes --screenshot out.png --size 411x891 --ppp 2.625 --touch
set -e
cd "$(dirname "$0")/.."
OUT=${1:-shots}
PREFIX=${2:-}
BIN=target/release/leafnotes
[ -x "$BIN" ] || cargo build --release
mkdir -p "$OUT"
shot() { # name size ppp [--touch]
  name=$1; size=$2; ppp=$3; shift 3
  "$BIN" --screenshot "$OUT/$PREFIX$name.png" --size "$size" --ppp "$ppp" "$@"
  echo "$OUT/$PREFIX$name.png  ($size dp @$ppp)"
}
shot tab-land 1280x800 2 --touch
shot tab-port 800x1280 2 --touch
shot phone-port 411x891 2.625 --touch
shot phone-land 891x411 2.625 --touch
shot laptop 1280x800 1.5
