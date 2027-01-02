#!/usr/bin/env python3
"""Synthetic tests of manifest validation, not native product acceptance."""
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("check-acceptance.py")
spec = importlib.util.spec_from_file_location("acceptance", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class Acceptance(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.report = gate.template("v1.2.0", "a" * 40)

    def all_rows(self, scope):
        # A fake native-review attestation in test memory exercises the validator.
        # It is never saved as release evidence, and no app/native test runs here.
        content = b"synthetic validator fixture, not product evidence\n"
        (self.root / "observation.txt").write_bytes(content)
        for data in self.report["targets"].values():
            data["artifact_sha256"] = "b" * 64
            data["scope"] = scope
            for row in data["checks"].values():
                row.update(status="pass", evidence={"path": "observation.txt", "sha256": hashlib.sha256(content).hexdigest()})

    def validate(self):
        return gate.validate(self.report, self.root)

    def test_blank_is_blocked_on_every_target(self):
        blockers, rows = self.validate()
        self.assertEqual(len(rows), len(gate.GATES) * 2)
        self.assertTrue(all(row[2] == "not-tested" for row in rows))
        self.assertTrue(blockers)

    def test_fixture_pass_is_never_native_ready(self):
        self.all_rows("synthetic-fixture")
        blockers, _ = self.validate()
        self.assertEqual(len(blockers), 2)

    def test_all_required_native_metadata_is_complete_not_certified(self):
        self.all_rows("native-review")
        blockers, rows = self.validate()
        self.assertEqual(blockers, [])
        self.assertIn("human review required", gate.render(self.report, blockers, rows))

    def test_failure_and_missing_native_gate_block(self):
        self.all_rows("native-review")
        self.report["targets"]["macos-arm64"]["checks"]["ssh-trust"]["status"] = "fail"
        self.report["targets"]["macos-x86_64"]["checks"]["rdp-interoperability"] = {"status": "not-tested", "evidence": None}
        blockers, _ = self.validate()
        self.assertEqual(len(blockers), 2)

    def test_missing_target_or_row_and_unknown_status_rejected(self):
        self.report["targets"]["macos-arm64"]["checks"].pop("ssh-trust")
        with self.assertRaises(ValueError):
            self.validate()
        self.report = gate.template("v1.2.0", "a" * 40)
        self.report["targets"]["macos-arm64"]["checks"]["ssh-trust"]["status"] = "skip"
        with self.assertRaises(ValueError):
            self.validate()
        self.report["targets"].pop("macos-x86_64")
        with self.assertRaises(ValueError):
            self.validate()

    def test_missing_tampered_or_traversal_evidence_rejected(self):
        self.all_rows("native-review")
        row = self.report["targets"]["macos-arm64"]["checks"]["ssh-trust"]["evidence"]
        for path in ("../observation.txt", "missing.txt", "/observation.txt"):
            row["path"] = path
            with self.assertRaises(ValueError):
                self.validate()
        row["path"] = "observation.txt"
        (self.root / "observation.txt").write_text("changed")
        with self.assertRaises(ValueError):
            self.validate()

    def test_symlink_evidence_rejected(self):
        self.all_rows("native-review")
        try:
            (self.root / "alias.txt").symlink_to(self.root / "observation.txt")
        except OSError:
            self.skipTest("Symlinks not available on test platform")
        self.report["targets"]["macos-arm64"]["checks"]["ssh-trust"]["evidence"]["path"] = "alias.txt"
        with self.assertRaises(ValueError):
            self.validate()

    def test_privacy_attestation_and_duplicate_fields_rejected(self):
        self.report["synthetic_only"] = False
        with self.assertRaises(ValueError):
            self.validate()
        with self.assertRaises(ValueError):
            json.loads('{"schema":1,"schema":1}', object_pairs_hook=gate.unique_pairs)

    def test_cli_blocked_report_and_strict_exit(self):
        path = self.root / "report.json"
        path.write_text(json.dumps(self.report))
        command = [sys.executable, str(SCRIPT), "check", str(path), "--evidence-dir", str(self.root)]
        normal = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(normal.returncode, 0)
        self.assertIn("BLOCKED", normal.stdout)
        strict = subprocess.run(command + ["--require-ready"], capture_output=True, text=True)
        self.assertEqual(strict.returncode, 1)


if __name__ == "__main__":
    unittest.main()
