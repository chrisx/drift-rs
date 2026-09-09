"""Exercise a compiled build.rs against isolated copies of the real IDL.

Set DRIFT_BUILD_SCRIPT to the compiled build-script executable. No Cargo cache,
repository IDL, generated source, or network endpoint is modified by these tests.
"""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class BuildTrackingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.binary = str(Path(os.environ["DRIFT_BUILD_SCRIPT"]).resolve(strict=True))
        repo = Path(__file__).resolve().parents[1]
        cls.idl = (repo / "res/drift.json").read_bytes()
        cls.generated = (repo / "crates/src/drift_idl.rs").read_bytes()

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="drift-build-tracking-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.input = self.root / "res/drift.json"
        self.input.parent.mkdir()
        self.input.write_bytes(self.idl)
        self.output = self.root / "crates/src/drift_idl.rs"
        self.output.parent.mkdir(parents=True)

    def run_builder(self, *, succeeds=True, docs=False):
        env = os.environ.copy()
        env.pop("DOCS_RS", None)
        if docs:
            env["DOCS_RS"] = "1"
        result = subprocess.run(
            [self.binary], cwd=self.root, env=env, capture_output=True, text=True, timeout=60
        )
        if succeeds:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0)
        return result

    def test_generation_is_exact_and_unchanged_output_is_not_rewritten(self):
        self.run_builder()
        self.assertEqual(self.output.read_bytes(), self.generated)
        # A controlled fixture timestamp makes a rewrite observable without sleep.
        os.utime(self.output, ns=(1_000_000_000, 1_000_000_000))
        before = self.output.stat()
        self.run_builder()
        after = self.output.stat()
        self.assertEqual(after.st_mtime_ns, before.st_mtime_ns)
        self.assertEqual(after.st_ino, before.st_ino)
        self.assertEqual(self.output.read_bytes(), self.generated)

    def test_manual_output_change_is_repaired(self):
        self.output.write_bytes(self.generated + b"\n// manual alteration\n")
        self.run_builder()
        self.assertEqual(self.output.read_bytes(), self.generated)

    def test_changed_idl_regenerates_and_restoring_input_restores_output(self):
        changed = json.loads(self.idl)
        changed["instructions"][0]["name"] += "_build_tracking_probe"
        self.input.write_text(json.dumps(changed))
        self.run_builder()
        self.assertNotEqual(self.output.read_bytes(), self.generated)
        self.input.write_bytes(self.idl)
        self.run_builder()
        self.assertEqual(self.output.read_bytes(), self.generated)

    def test_invalid_idl_preserves_previous_output(self):
        self.output.write_bytes(self.generated)
        self.input.write_bytes(b"invalid JSON")
        self.run_builder(succeeds=False)
        self.assertEqual(self.output.read_bytes(), self.generated)

    def test_unreadable_output_fails_without_replacing_it(self):
        self.output.mkdir()
        marker = self.output / "retained"
        marker.write_bytes(b"retained")
        self.run_builder(succeeds=False)
        self.assertEqual(marker.read_bytes(), b"retained")

    def test_missing_output_directory_is_an_error(self):
        self.output.parent.rmdir()
        self.run_builder(succeeds=False)
        self.assertFalse(self.output.exists())

    def test_docs_mode_preserves_its_existing_output(self):
        self.output.write_bytes(b"pre-existing docs output")
        self.run_builder(docs=True)
        self.assertEqual(self.output.read_bytes(), b"pre-existing docs output")


if __name__ == "__main__":
    unittest.main()
