"""Tests for tools/provenance.py:  python3 -m unittest discover -s tools -p 'test_*.py'"""

import hashlib
import importlib.util
import json
import os
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location("provenance", os.path.join(os.path.dirname(__file__), "provenance.py"))
assert _spec is not None and _spec.loader is not None
prov = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(prov)

ENV = {
    "GITHUB_SERVER_URL": "https://github.com",
    "GITHUB_REPOSITORY": "NilsBriggen/leaf-notes",
    "GITHUB_SHA": "0123456789abcdef0123456789abcdef01234567",
    "GITHUB_REF": "refs/tags/v0.9.0",
    "GITHUB_WORKFLOW_REF": "NilsBriggen/leaf-notes/.github/workflows/build.yml@refs/tags/v0.9.0",
    "GITHUB_RUN_ID": "42",
    "GITHUB_RUN_ATTEMPT": "2",
    "GITHUB_EVENT_NAME": "push",
    "RUSTC_VERSION": "rustc 1.92.0 (ded5c06cf 2025-12-08)",
}
FILES = {"LeafNotes-0.9.0-arm64.apk": b"apk bytes", "LeafNotes-0.9.0-x86_64.AppImage": b"\x7fELF", "LeafNotes-0.9.0.cdx.json": b"{}"}


class Provenance(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="ln-prov-")
        for name, data in FILES.items():
            with open(os.path.join(self.dir, name), "wb") as f:
                f.write(data)
        # never subjects
        for name in ("SHA256SUMS", "SHA256SUMS.sigstore.json"):
            with open(os.path.join(self.dir, name), "w") as f:
                f.write("x")
        os.mkdir(os.path.join(self.dir, "a-folder"))
        self.lock = os.path.join(self.dir, "..", os.path.basename(self.dir) + "-Cargo.lock")
        with open(self.lock, "wb") as f:
            f.write(b"# lock")

    def build(self, out="LeafNotes-0.9.0.provenance.json"):
        return prov.statement(self.dir, out, ENV, self.lock)

    def test_every_built_file_is_a_subject_with_its_sha256_sorted(self):
        st = self.build()
        self.assertEqual([s["name"] for s in st["subject"]], sorted(FILES))
        for s in st["subject"]:
            self.assertEqual(s["digest"]["sha256"], hashlib.sha256(FILES[s["name"]]).hexdigest())

    def test_checksums_signatures_folders_and_the_output_itself_are_left_out(self):
        with open(os.path.join(self.dir, "LeafNotes-0.9.0.provenance.json"), "w") as f:
            f.write("{}")
        names = [s["name"] for s in self.build()["subject"]]
        for skipped in ("SHA256SUMS", "SHA256SUMS.sigstore.json", "a-folder", "LeafNotes-0.9.0.provenance.json"):
            self.assertNotIn(skipped, names)

    def test_it_is_an_in_toto_statement_with_a_slsa_v1_predicate(self):
        st = self.build()
        self.assertEqual(st["_type"], "https://in-toto.io/Statement/v1")
        self.assertEqual(st["predicateType"], "https://slsa.dev/provenance/v1")
        bd, rd = st["predicate"]["buildDefinition"], st["predicate"]["runDetails"]
        self.assertTrue(bd["buildType"])
        self.assertEqual(bd["externalParameters"]["workflowRef"], ENV["GITHUB_WORKFLOW_REF"])
        self.assertEqual(bd["internalParameters"]["rustc"], ENV["RUSTC_VERSION"])
        self.assertEqual(bd["resolvedDependencies"][0], {"uri": "git+https://github.com/NilsBriggen/leaf-notes@refs/tags/v0.9.0", "digest": {"gitCommit": ENV["GITHUB_SHA"]}})
        self.assertEqual(bd["resolvedDependencies"][1]["digest"]["sha256"], hashlib.sha256(b"# lock").hexdigest())
        self.assertEqual(rd["builder"]["id"], "https://github.com/NilsBriggen/leaf-notes/.github/workflows/build.yml")
        self.assertEqual(rd["metadata"]["invocationId"], "https://github.com/NilsBriggen/leaf-notes/actions/runs/42/attempts/2")

    def test_main_writes_json_and_fails_on_an_empty_folder(self):
        out = os.path.join(self.dir, "LeafNotes-0.9.0.provenance.json")
        self.assertEqual(prov.main(["provenance.py", self.dir, out], ENV), 0)
        with open(out, encoding="utf-8") as f:
            self.assertEqual(len(json.load(f)["subject"]), len(FILES))
        empty = tempfile.mkdtemp(prefix="ln-prov-empty-")
        self.assertEqual(prov.main(["provenance.py", empty, os.path.join(empty, "p.json")], ENV), 1)
        self.assertEqual(prov.main(["provenance.py"], ENV), 2)


if __name__ == "__main__":
    unittest.main()
