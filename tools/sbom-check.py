#!/usr/bin/env python3
"""Check the CycloneDX SBOM that CI publishes with a release (cargo cyclonedx, see build.yml).

    python3 tools/sbom-check.py leafnotes.cdx.json Cargo.lock Cargo.toml

Fails (exit 1, one ::error:: line per problem) unless the file is a CycloneDX JSON BOM that:
- describes this app at the version in Cargo.toml,
- lists components that all exist in Cargo.lock at exactly that version, each with a matching
  `pkg:cargo/<name>@<version>` purl (nothing invented, nothing from another lock file),
- includes the crates the locked-section encryption rests on (an SBOM without them would
  answer "are we affected by advisory X?" wrongly for the code that matters most),
- covers at least 90 % of Cargo.lock (it is made with `--target all`, so the Windows and Android
  crates are in it too; a few build-only crates may be missing).
"""

import json
import sys
import tomllib

# encryption, key derivation, key scrubbing, and the parser every saved note goes through
MUST_LIST = ("ring", "argon2", "zeroize", "sha2", "serde_json")
SPECS = ("1.4", "1.5", "1.6")
MIN_COVERAGE = 0.9


def check(bom, lock, manifest):
    """The list of problems (empty: fine)."""
    errors = []
    if bom.get("bomFormat") != "CycloneDX":
        errors.append(f"bomFormat is {bom.get('bomFormat')!r}, not 'CycloneDX'")
    if bom.get("specVersion") not in SPECS:
        errors.append(f"specVersion {bom.get('specVersion')!r} is not one of {', '.join(SPECS)}")
    app = manifest["package"]
    root = (bom.get("metadata") or {}).get("component") or {}
    if root.get("name") != app["name"] or root.get("version") != app["version"]:
        errors.append(f"describes {root.get('name')} {root.get('version')}, not {app['name']} {app['version']}")

    locked = {}
    for p in lock.get("package", []):
        locked.setdefault(p["name"], set()).add(p["version"])
    listed = {}
    components = bom.get("components") or []
    if not components:
        errors.append("no components")
    for c in components:
        name, version, purl = c.get("name"), c.get("version"), c.get("purl", "")
        if not name or not version:
            errors.append(f"component without name/version: {c.get('bom-ref')}")
            continue
        if version not in locked.get(name, ()):
            errors.append(f"{name} {version} is not in Cargo.lock")
        if not purl.startswith(f"pkg:cargo/{name}@{version}"):
            errors.append(f"{name} {version}: purl {purl!r} doesn't match")
        listed.setdefault(name, set()).add(version)
    for name in MUST_LIST:
        if name not in locked:
            errors.append(f"{name} is not in Cargo.lock any more: update MUST_LIST in tools/sbom-check.py")
        elif listed.get(name) != locked[name]:
            errors.append(f"{name}: SBOM lists {sorted(listed.get(name, ()))}, Cargo.lock has {sorted(locked[name])}")
    deps = sum(len(v) for n, v in locked.items() if n != app["name"])
    have = sum(len(v) for v in listed.values())
    if deps and have / deps < MIN_COVERAGE:
        errors.append(f"only {have} of {deps} locked crates are listed")
    return errors


def main(argv):
    if len(argv) != 4:
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    with open(argv[1], encoding="utf-8") as f:
        bom = json.load(f)
    with open(argv[2], "rb") as f:
        lock = tomllib.load(f)
    with open(argv[3], "rb") as f:
        manifest = tomllib.load(f)
    errors = check(bom, lock, manifest)
    for e in errors:
        print(f"::error::SBOM: {e}")
    if not errors:
        n = len(bom.get("components") or [])
        print(f"SBOM ok: {manifest['package']['name']} {manifest['package']['version']}, {n} components, CycloneDX {bom['specVersion']}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
