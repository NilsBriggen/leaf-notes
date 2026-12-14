"""Tests for tools/sbom-check.py:  python3 -m unittest discover -s tools -p 'test_*.py'"""

import copy
import importlib.util
import os
import unittest

_spec = importlib.util.spec_from_file_location("sbom_check", os.path.join(os.path.dirname(__file__), "sbom-check.py"))
assert _spec is not None and _spec.loader is not None
sbom = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sbom)

CRATES = {"ring": "0.17.14", "argon2": "0.5.3", "zeroize": "1.8.1", "sha2": "0.11.0", "serde_json": "1.0.140", "base64": "0.22.1"}
MANIFEST = {"package": {"name": "leafnotes", "version": "0.5.0"}}
LOCK = {"package": [{"name": "leafnotes", "version": "0.5.0"}] + [{"name": n, "version": v} for n, v in CRATES.items()]}


def comp(name, version):
    return {"type": "library", "bom-ref": f"{name}@{version}", "name": name, "version": version, "purl": f"pkg:cargo/{name}@{version}"}


def good():
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "metadata": {"component": {"name": "leafnotes", "version": "0.5.0"}},
        "components": [comp(n, v) for n, v in CRATES.items()],
    }


class SbomCheck(unittest.TestCase):
    def test_a_faithful_sbom_passes(self):
        self.assertEqual(sbom.check(good(), LOCK, MANIFEST), [])

    def test_wrong_format_spec_or_app(self):
        for key, value in (("bomFormat", "SPDX"), ("specVersion", "1.2")):
            b = good()
            b[key] = value
            self.assertTrue(sbom.check(b, LOCK, MANIFEST), key)
        b = good()
        b["metadata"]["component"]["version"] = "0.4.1"
        self.assertTrue(any("describes" in e for e in sbom.check(b, LOCK, MANIFEST)))

    def test_versions_must_match_the_lock_file(self):
        b = good()
        b["components"][0] = comp("ring", "0.16.20")
        errs = sbom.check(b, LOCK, MANIFEST)
        self.assertTrue(any("ring 0.16.20 is not in Cargo.lock" in e for e in errs), errs)
        self.assertTrue(any(e.startswith("ring: SBOM lists") for e in errs), errs)

    def test_invented_component_or_bad_purl(self):
        b = good()
        b["components"].append(comp("left-pad", "1.0.0"))
        self.assertTrue(any("left-pad" in e for e in sbom.check(b, LOCK, MANIFEST)))
        b = good()
        b["components"][1]["purl"] = "pkg:cargo/argon2@0.4.0"
        self.assertTrue(any("purl" in e for e in sbom.check(b, LOCK, MANIFEST)))

    def test_crypto_crates_must_be_listed(self):
        for missing in sbom.MUST_LIST:
            b = good()
            b["components"] = [c for c in b["components"] if c["name"] != missing]
            self.assertTrue(any(e.startswith(f"{missing}:") for e in sbom.check(b, LOCK, MANIFEST)), missing)

    def test_coverage_and_empty(self):
        b = good()
        b["components"] = []
        errs = sbom.check(b, LOCK, MANIFEST)
        self.assertIn("no components", errs)
        lock = copy.deepcopy(LOCK)
        lock["package"] += [{"name": f"x{i}", "version": "1.0.0"} for i in range(50)]
        self.assertTrue(any("locked crates are listed" in e for e in sbom.check(good(), lock, MANIFEST)))


if __name__ == "__main__":
    unittest.main()
