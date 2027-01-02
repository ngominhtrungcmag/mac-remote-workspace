#!/usr/bin/env python3
"""Synthetic validator fixtures only, never native RDP evidence."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("check-rdp-interop.py")
spec = importlib.util.spec_from_file_location("interop", SCRIPT)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class MatrixTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.matrix = gate.fresh_matrix("a" * 40)
        (self.root / "replay.txt").write_text("synthetic validator fixture")

    def fixture_complete(self):
        for row in self.matrix["fixtures"].values():
            row.update(status="pass", evidence="replay.txt")

    def populate_case(self, arch, family):
        # Fabricated test-memory metadata only; not written as actual evidence.
        case = self.matrix["native"][arch][family]
        ref = f"native/{arch}/{family}/fixture.txt"
        path = self.root / ref
        path.parent.mkdir(parents=True)
        path.write_text("synthetic validator fixture, not native observation")
        case.update(artifact_sha256="b" * 64, macos_version="14.7", windows_version="fixture 1",
                    evidence=ref, metrics={metric: 1 for metric in gate.METRICS})
        case["metrics"].update(duration_minutes=60, orphan_children=0)
        case["checks"] = {name: "pass" for name in gate.CHECKS}

    def validate(self):
        return gate.validate(self.matrix, self.root)

    def test_offline_or_loopback_pass_does_not_qualify_native(self):
        self.fixture_complete()
        blockers = self.validate()
        self.assertEqual(len(blockers), len(gate.ARCHES) * len(gate.WINDOWS) * len(gate.CHECKS))
        self.assertIn("BLOCKED", gate.markdown(self.matrix, blockers))

    def test_native_pass_cannot_cite_offline_evidence(self):
        self.fixture_complete()
        self.populate_case("arm64", "windows-11")
        self.matrix["native"]["arm64"]["windows-11"]["evidence"] = "replay.txt"
        with self.assertRaises(ValueError):
            self.validate()

    def test_missing_matrix_fields_unknown_status_and_duplicate_json(self):
        self.matrix["native"]["arm64"].pop("windows-10")
        with self.assertRaises(ValueError):
            self.validate()
        self.matrix = gate.fresh_matrix("a" * 40)
        self.matrix["native"]["arm64"]["windows-10"]["checks"]["nla-tls"] = "unknown"
        with self.assertRaises(ValueError):
            self.validate()
        with self.assertRaises(ValueError):
            json.loads('{"schema": 1, "schema": 1}', object_pairs_hook=gate.unique_pairs)

    def test_performance_and_cleanup_require_real_measured_shape(self):
        self.populate_case("arm64", "windows-11")
        metrics = self.matrix["native"]["arm64"]["windows-11"]["metrics"]
        for field, invalid in (("duration_minutes", 59), ("orphan_children", 1),
                               ("rss_peak_mib", 0), ("network_rx_bytes", 0.5)):
            original = metrics[field]
            metrics[field] = invalid
            with self.assertRaises(ValueError):
                self.validate()
            metrics[field] = original

    def test_mixed_artifacts_and_wrong_platform_rejected(self):
        self.populate_case("arm64", "windows-10")
        self.populate_case("arm64", "windows-11")
        case = self.matrix["native"]["arm64"]["windows-11"]
        case["artifact_sha256"] = "c" * 64
        with self.assertRaises(ValueError):
            self.validate()
        case["artifact_sha256"] = "b" * 64
        case["macos_version"] = "13.6"
        with self.assertRaises(ValueError):
            self.validate()

    def test_complete_fake_manifest_only_reports_evidence_complete(self):
        self.fixture_complete()
        for arch in gate.ARCHES:
            for family in gate.WINDOWS:
                self.populate_case(arch, family)
        blockers = self.validate()
        self.assertEqual(blockers, [])
        self.assertIn("review still required", gate.markdown(self.matrix, blockers))
        self.matrix["native"]["x86_64"]["windows-server"]["checks"]["nla-tls"] = "fail"
        self.assertTrue(self.validate())

    def test_checked_in_report_valid_but_strict_gate_remains_blocked(self):
        command = [sys.executable, str(SCRIPT)]
        normal = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(normal.returncode, 0)
        self.assertIn("BLOCKED", normal.stdout)
        self.assertEqual(normal.stdout, gate.BASE_REPORT.with_suffix(".md").read_text(encoding="utf-8"))
        self.assertEqual(subprocess.run(command + ["--require-embedded"], capture_output=True).returncode, 1)

    def test_rejects_unsafe_evidence_path(self):
        row = self.matrix["fixtures"]["offline-replay"]
        row.update(status="pass", evidence="../outside.txt")
        with self.assertRaises(ValueError):
            self.validate()


if __name__ == "__main__":
    unittest.main()
