#!/usr/bin/env python3
"""Fake command responses for the verifier, never actual signature evidence."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

script = Path(__file__).with_name("verify-macos-release.py")
spec = importlib.util.spec_from_file_location("verification", script)
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)
TEAM = "A1B2C3D4E5"
SIGNED = f"TeamIdentifier={TEAM}\nTimestamp=Jan 1, 2027\nCodeDirectory flags=0x10000(runtime)\n"
PREVIEW = "Signature=adhoc\nTeamIdentifier=not set\n"


class Fixture(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.app = Path(temp.name) / "Remote Workspace.app"
        self.macos = self.app / "Contents" / "MacOS"
        self.macos.mkdir(parents=True)
        for name in ("workspace-desktop", "rdp-helper", "ai-helper"):
            (self.macos / name).write_bytes(bytes.fromhex("feedfacf"))
        self.framework = self.app / "Contents" / "Frameworks" / "Example.framework"
        self.framework.mkdir(parents=True)
        (self.framework / "Example").write_bytes(bytes.fromhex("feedfacf"))
        self.calls = []
        self.default = SIGNED
        self.override = {}
        self.fail = None

    def run_fake(self, args):
        self.calls.append(args)
        if self.fail and self.fail(args):
            raise gate.ValidationError("fixture command rejected")
        if args[:2] == [gate.CODESIGN, "-dvvv"]:
            return self.override.get(args[-1], self.default)
        if args == [gate.SPCTL, "--status"]:
            return self.override.get("gatekeeper-status", "assessments enabled")
        if args[:2] == [gate.SPCTL, "--assess"]:
            return self.override.get("gatekeeper-assessment", "source=Notarized Developer ID")
        return ""

    def verify(self, channel="stable-candidate", team=TEAM):
        return gate.verify(self.app, "arm64", "1.2.0", channel, team, self.run_fake)

    def test_positive_candidate_verifies_each_nested_item_and_ticket(self):
        self.assertEqual(self.verify(), 6)
        requirements = [args for args in self.calls if "-R" in args]
        self.assertEqual(len(requirements), 6)
        self.assertTrue(all("1.2.840.113635.100.6.1.13" in args[-2] for args in requirements))
        self.assertIn([gate.XCRUN, "stapler", "validate", str(self.app)], self.calls)
        self.assertTrue(any(args[0] == gate.SPCTL for args in self.calls))

    def test_preview_not_a_stable_candidate(self):
        self.default = PREVIEW
        self.assertEqual(self.verify("preview", None), 6)
        self.assertFalse(any(args[0] in (gate.SPCTL, gate.XCRUN) for args in self.calls))
        with self.assertRaises(gate.ValidationError):
            self.verify()

    def test_preview_rejects_mixed_signatures(self):
        self.default = PREVIEW
        self.override[str(self.macos / "ai-helper")] = SIGNED
        with self.assertRaises(gate.ValidationError):
            self.verify("preview", None)

    def test_nested_wrong_team_runtime_timestamp_or_adhoc_rejected(self):
        for details in (SIGNED.replace(TEAM, "ZZZZZZZZZZ"), SIGNED.replace("(runtime)", "(adhoc)"),
                        SIGNED.replace("Timestamp=Jan 1, 2027", "Timestamp=none"), PREVIEW):
            self.override[str(self.macos / "ai-helper")] = details
            with self.assertRaises(gate.ValidationError):
                self.verify()

    def test_any_native_failure_blocks(self):
        for predicate in (
            lambda a: "-R" in a,
            lambda a: a[0] == gate.XCRUN,
            lambda a: a[0] == gate.SPCTL,
            lambda a: a[0] == "/bin/sh",
        ):
            self.fail = predicate
            with self.assertRaises(gate.ValidationError):
                self.verify()

    def test_disabled_or_unnotarized_gatekeeper_rejected(self):
        self.override["gatekeeper-status"] = "assessments disabled"
        with self.assertRaises(gate.ValidationError):
            self.verify()
        self.override["gatekeeper-status"] = "assessments enabled"
        self.override["gatekeeper-assessment"] = "source=Developer ID"
        with self.assertRaises(gate.ValidationError):
            self.verify()

    def test_missing_required_macho_or_external_link_rejected(self):
        (self.macos / "rdp-helper").write_text("not Mach-O")
        with self.assertRaises(gate.ValidationError):
            self.verify()
        (self.macos / "rdp-helper").write_bytes(bytes.fromhex("feedfacf"))
        try:
            (self.macos / "outside").symlink_to(self.app.parent)
        except OSError:
            self.skipTest("Symlink creation unavailable")
        with self.assertRaises(gate.ValidationError):
            self.verify()

    def test_invalid_or_missing_team_never_reaches_native_tools(self):
        for team in (None, "x", 'A1B2C3D4E"'):
            with self.assertRaises(gate.ValidationError):
                self.verify(team=team)
        self.assertFalse(self.calls)


if __name__ == "__main__":
    unittest.main()
