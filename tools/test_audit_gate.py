"""Tests for tools/audit-gate.py:  python3 -m unittest discover -s tools -p 'test_*.py'"""

import importlib.util
import json
import os
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location("audit_gate", os.path.join(os.path.dirname(__file__), "audit-gate.py"))
assert _spec is not None and _spec.loader is not None
gate_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gate_mod)


def vuln(cvss, rid="RUSTSEC-2099-0001"):
    return {"advisory": {"id": rid, "title": "t", "cvss": cvss}, "package": {"name": "p", "version": "1.0.0"}}


def report(*vulns, warnings=None):
    return {"vulnerabilities": {"found": bool(vulns), "count": len(vulns), "list": list(vulns)}, "warnings": warnings or {}}


class Cvss(unittest.TestCase):
    def test_reference_scores(self):
        # scores from the FIRST CVSS v3.1 calculator
        cases = {
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H": 9.8,
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H": 10.0,
            "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:H": 7.5,
            "CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:N/A:H": 5.9,
            "CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:H/I:N/A:N": 5.5,
            "CVSS:3.1/AV:N/AC:L/PR:L/UI:R/S:C/C:L/I:L/A:N": 5.4,
            "CVSS:3.0/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N": 0.0,
        }
        for vector, score in cases.items():
            self.assertEqual(gate_mod.cvss3_base(vector), score, vector)

    def test_unusable_vectors(self):
        for vector in (None, "", "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N", "CVSS:3.1/AV:X", "garbage"):
            self.assertIsNone(gate_mod.cvss3_base(vector), vector)


class Gate(unittest.TestCase):
    def test_clean_report_passes(self):
        self.assertEqual(gate_mod.gate(report()), ([], []))

    def test_high_and_critical_block(self):
        blocking, _ = gate_mod.gate(report(vuln("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:H")))
        self.assertEqual(len(blocking), 1)

    def test_medium_warns_only(self):
        blocking, warnings = gate_mod.gate(report(vuln("CVSS:3.1/AV:N/AC:H/PR:N/UI:N/S:U/C:N/I:N/A:H")))
        self.assertEqual((len(blocking), len(warnings)), (0, 1))

    def test_unscored_blocks(self):
        blocking, _ = gate_mod.gate(report(vuln(None)))
        self.assertEqual(len(blocking), 1)

    def test_informational_warnings_do_not_block(self):
        blocking, warnings = gate_mod.gate(report(warnings={"unmaintained": [vuln(None)], "yanked": [vuln(None)]}))
        self.assertEqual((len(blocking), len(warnings)), (0, 2))

    def test_incomplete_report_blocks(self):
        for r in ({}, {"vulnerabilities": None}, {"vulnerabilities": {"found": False}}):
            blocking, _ = gate_mod.gate(r)
            self.assertEqual(len(blocking), 1, r)

    def test_main_fails_closed_on_missing_or_broken_file(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(gate_mod.main(["x", os.path.join(d, "missing.json")]), 1)
            broken = os.path.join(d, "broken.json")
            with open(broken, "w") as f:
                f.write('{"vulnerabilities": {')
            self.assertEqual(gate_mod.main(["x", broken]), 1)
            ok = os.path.join(d, "ok.json")
            with open(ok, "w") as f:
                json.dump(report(), f)
            self.assertEqual(gate_mod.main(["x", ok]), 0)


if __name__ == "__main__":
    unittest.main()
