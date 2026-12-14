#!/usr/bin/env python3
"""Checks AUDIT.md: every cited file:line exists, every evidence picture exists.

    python3 docs/visual-audit/harness/check_audit.py
"""
import os, re, sys
ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
md = open(os.path.join(ROOT, "docs/visual-audit/AUDIT.md"), encoding="utf8").read()
bad = []
n_loc = n_ev = 0
for m in re.finditer(r"`((?:src/)[\w/]+\.rs):~?(\d+)(?:-(\d+))?`", md):
    f, a, b = m.group(1), int(m.group(2)), int(m.group(3) or m.group(2))
    p = os.path.join(ROOT, f)
    n_loc += 1
    if not os.path.exists(p): bad.append(f"missing file {f}"); continue
    n = len(open(p, encoding="utf8").read().split("\n"))
    if b > n: bad.append(f"{f}:{a}-{b} beyond EOF ({n})")
for m in re.finditer(r"^\| \w+-\d+ \| \w \| .* \| `([\w\-/]+)` \|$", md, re.M):
    ev = m.group(1); n_ev += 1
    cand = [os.path.join(ROOT, "docs/visual-audit/shots", ev.split("/")[0], ev.split("/", 1)[1] + ".png")] if "/" in ev else []
    if ev.startswith("hires/"): cand = [os.path.join(ROOT, "docs/visual-audit/shots/hires", ev[6:] + ".png")]
    if ev.startswith("stock-"): cand = [os.path.join(ROOT, "docs/visual-audit/shots", ev + ".png")]
    if not any(os.path.exists(c) for c in cand): bad.append(f"missing picture {ev}")
# screens lists
for m in re.finditer(r"`((?:tab-land|tab-port|phone|desktop|hires)/[\w\-]+)`", md):
    ev = m.group(1); d, s = ev.split("/", 1)
    p = os.path.join(ROOT, "docs/visual-audit/shots", d, (s if d != "hires" else s) + ".png")
    if not os.path.exists(p): bad.append(f"missing picture in screens list: {ev}")
print(f"checked {n_loc} locations, {n_ev} evidence refs")
for b in sorted(set(bad)): print("BAD:", b)
sys.exit(1 if bad else 0)
