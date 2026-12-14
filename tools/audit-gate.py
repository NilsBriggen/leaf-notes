#!/usr/bin/env python3
"""Decide whether a `cargo audit --json` report blocks CI.

    cargo audit --json > audit.json || true
    python3 tools/audit-gate.py audit.json

cargo-audit itself fails on any vulnerability, whatever its severity. This gate blocks on
  * vulnerabilities with a CVSS v3 base score >= 7.0 (high, critical),
  * vulnerabilities without a usable CVSS v3 score (we can't show they're below high),
  * a missing or unreadable report (the audit didn't run, so nothing was checked),
and reports low/medium vulnerabilities and informational warnings (unmaintained, yanked, unsound) as
GitHub warnings without failing. Exit code 1 = blocked, 0 = pass. Standard library only.
"""

import json
import math
import sys

BLOCK_AT = 7.0

# CVSS v3.0 / v3.1 base metric weights (FIRST specification, section 7.4)
AV = {"N": 0.85, "A": 0.62, "L": 0.55, "P": 0.2}
AC = {"L": 0.77, "H": 0.44}
PR_U = {"N": 0.85, "L": 0.62, "H": 0.27}
PR_C = {"N": 0.85, "L": 0.68, "H": 0.5}
UI = {"N": 0.85, "R": 0.62}
CIA = {"H": 0.56, "L": 0.22, "N": 0.0}


def roundup(x):
    """CVSS v3.1 Roundup: smallest one-decimal number >= x, without float artefacts."""
    i = round(x * 100000)
    return i / 100000.0 if i % 10000 == 0 else (math.floor(i / 10000) + 1) / 10.0


def cvss3_base(vector):
    """Base score of a CVSS:3.x vector string, or None if it isn't a valid v3 vector."""
    if not isinstance(vector, str) or not vector.startswith(("CVSS:3.0/", "CVSS:3.1/")):
        return None
    try:
        m = dict(part.split(":", 1) for part in vector.split("/")[1:])
        scope_changed = m["S"] == "C"
        if m["S"] not in ("U", "C"):
            return None
        iss = 1 - (1 - CIA[m["C"]]) * (1 - CIA[m["I"]]) * (1 - CIA[m["A"]])
        if scope_changed:
            impact = 7.52 * (iss - 0.029) - 3.25 * (iss - 0.02) ** 15
        else:
            impact = 6.42 * iss
        pr = (PR_C if scope_changed else PR_U)[m["PR"]]
        exploitability = 8.22 * AV[m["AV"]] * AC[m["AC"]] * pr * UI[m["UI"]]
    except (KeyError, ValueError):
        return None
    if impact <= 0:
        return 0.0
    if scope_changed:
        return roundup(min(1.08 * (impact + exploitability), 10))
    return roundup(min(impact + exploitability, 10))


def describe(v):
    adv = v.get("advisory") or {}
    pkg = v.get("package") or {}
    what = f"{pkg.get('name', '?')} {pkg.get('version', '?')}"
    if not adv:  # yanked crates come without an advisory
        return what
    return f"{adv.get('id', '?')} in {what}: {adv.get('title', '')}"


def gate(report):
    """(blocking, warnings) lists of human-readable lines for a parsed cargo-audit report."""
    vulns = report.get("vulnerabilities")
    if not isinstance(vulns, dict) or not isinstance(vulns.get("list"), list):
        return ["report has no vulnerabilities list: the audit did not complete"], []
    blocking, warnings = [], []
    for v in vulns["list"]:
        score = cvss3_base((v.get("advisory") or {}).get("cvss"))
        if score is None:
            blocking.append(f"{describe(v)} (no CVSS v3 score: treated as high)")
        elif score >= BLOCK_AT:
            blocking.append(f"{describe(v)} (CVSS {score})")
        else:
            warnings.append(f"{describe(v)} (CVSS {score})")
    for kind, items in (report.get("warnings") or {}).items():
        for w in items or []:
            warnings.append(f"{kind}: {describe(w)}")
    return blocking, warnings


def main(argv):
    if len(argv) != 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    try:
        with open(argv[1], encoding="utf-8") as f:
            report = json.load(f)
    except (OSError, ValueError) as e:
        print(f"::error::cargo audit report unreadable ({e}): the audit did not run")
        return 1
    blocking, warnings = gate(report)
    for w in warnings:
        print(f"::warning::{w}")
    for b in blocking:
        print(f"::error::{b}")
    print(f"cargo audit: {len(blocking)} blocking, {len(warnings)} warning(s)")
    return 1 if blocking else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
