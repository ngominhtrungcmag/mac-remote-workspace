#!/usr/bin/env python3
"""Headless contract tests. No invented visual evidence."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("visual", Path(__file__).with_name("capture-visual-qa.py"))
visual = importlib.util.module_from_spec(spec)
spec.loader.exec_module(visual)


class VisualContract(unittest.TestCase):
    def test_matrix_names_are_unique_and_cover_both_locales_and_themes(self):
        rows = list(visual.cases(visual.ROUTES, visual.SIZES, ("light", "dark"), ("en", "vi")))
        self.assertEqual(len(rows), 160)
        self.assertEqual(len({row["id"] for row in rows}), 160)
        self.assertEqual({row["width"] for row in rows}, {720, 960, 1280, 1440})
        self.assertEqual({row["theme"] for row in rows}, {"light", "dark"})
        self.assertEqual({row["locale"] for row in rows}, {"en", "vi"})

    def test_marker_requires_real_geometry_and_a_single_ack(self):
        line = b"MRW_VISUAL_QA_READY 1280 800 2.000\n"
        self.assertEqual(visual.marker(line, 1280, 800), 2)
        self.assertIsNone(visual.marker(b"not ready", 1280, 800))
        for data, reason in (
            (line * 2, "ambiguous"),
            (b"MRW_VISUAL_QA_READY 960 800 2\n", "viewport"),
            (b"MRW_VISUAL_QA_READY 1280 800 0\n", "invalid"),
            (b"x" * (visual.MAX_LOG + 1), "excess"),
        ):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                visual.marker(data, 1280, 800)

    def test_private_profile_does_not_forward_secret_env(self):
        with tempfile.TemporaryDirectory() as name, patch.dict("os.environ", {
            "HOME": "/daily-use", "SSH_AUTH_SOCK": "/real-agent", "GH_TOKEN": "canary",
            "OPENAI_API_KEY": "canary", "MRW_PROFILE_DIR": "/daily-use"}):
            root = Path(name)
            environment = visual.private_environment(root)
            self.assertEqual(environment["HOME"], name)
            self.assertEqual(environment["TMPDIR"], name)
            self.assertEqual(environment["MRW_VISUAL_QA"], "1")
            self.assertFalse({"SSH_AUTH_SOCK", "GH_TOKEN", "OPENAI_API_KEY", "MRW_PROFILE_DIR"} & environment.keys())
            for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
                self.assertEqual(Path(environment[key]).parent, root)

    def test_uncaptured_rows_do_not_refer_to_fake_images(self):
        report = {"commit": "a" * 40, "platform": "Linux", "cases": [
            {"id": "hosts", "status": "not-tested", "reason": "no-display"}]}
        page = visual.html_report(report)
        self.assertNotIn("<img", page)
        self.assertIn("Not tested: no-display", page)
        self.assertIn("captured 0 of 1", page)

    def test_invalid_png_rejected(self):
        with tempfile.TemporaryDirectory() as name:
            file = Path(name) / "bad.png"
            file.write_bytes(b"not really a screenshot")
            with self.assertRaisesRegex(ValueError, "invalid-png"):
                visual.png_dimensions(file)


if __name__ == "__main__":
    unittest.main()
