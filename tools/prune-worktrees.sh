#!/bin/sh
# Every task works in its own git worktree under .worktrees/, and every worktree builds its own target/
# (3–11 GB each: the debug build of egui, hayro and friends). Left alone they grow into tens of GB.
#
#   tools/prune-worktrees.sh              list worktrees and the size of their target/ (changes nothing)
#   tools/prune-worktrees.sh --clean      `cargo clean` the target/ of every worktree nobody is building in
#   tools/prune-worktrees.sh --remove     also `git worktree remove` clean worktrees whose commits are all in origin/main
#
# Sources, branches and uncommitted work are never touched by --clean. --remove skips a worktree with
# uncommitted changes or commits that aren't in origin/main yet.
set -eu

mode=${1:-list}
case "$mode" in list|--clean|--remove) ;; *) echo "usage: $0 [--clean|--remove]" >&2; exit 2;; esac

root=$(git rev-parse --show-toplevel)
# run from the main checkout even when started inside a worktree
main=$(git -C "$root" worktree list --porcelain | sed -n '1s/^worktree //p')
cd "$main"
here=$(cd "$root" && pwd -P)
total_kb=0

for wt in "$main"/.worktrees/*/; do
    [ -d "$wt" ] || continue
    wt=${wt%/}
    name=$(basename "$wt")
    size=$(du -sk "$wt/target" 2>/dev/null | cut -f1 || true)
    size=${size:-0}
    busy=""
    # a build in progress (cargo, rustc, or a test binary from this target dir) keeps the worktree
    if pgrep -f "$wt/target" >/dev/null 2>&1 || { [ "$(cd "$wt" && pwd -P)" = "$here" ] && [ "$mode" != list ]; }; then busy=" (in use, skipped)"; fi
    printf '%-14s %8s MB%s\n' "$name" "$((size / 1024))" "$busy"
    [ -n "$busy" ] && continue
    case "$mode" in
        --clean|--remove)
            if [ "$size" -gt 0 ] && (cd "$wt" && cargo clean >/dev/null 2>&1); then total_kb=$((total_kb + size)); fi
            ;;
    esac
    if [ "$mode" = "--remove" ]; then
        if [ -n "$(git -C "$wt" status --porcelain)" ]; then echo "  keeps $name: uncommitted changes"; continue; fi
        if [ -n "$(git -C "$wt" rev-list HEAD --not origin/main 2>/dev/null | head -1)" ]; then echo "  keeps $name: commits not in origin/main"; continue; fi
        git worktree remove "$wt" && echo "  removed $name"
    fi
done

[ "$mode" = list ] || echo "freed about $((total_kb / 1024)) MB"
