#!/usr/bin/env python3
"""Regression tests for performance evidence, not native GPU or release acceptance."""
from copy import deepcopy
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("benchmark", Path(__file__).with_name("benchmark-native.py"))
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)


def target():
    return {
        "tag": "v1.2.0", "commit": "a" * 40, "artifact_sha256": "b" * 64,
        "binary_sha256": "c" * 64, "os": "macos", "os_release": "15.1",
        "architecture": "arm64", "machine_class": "M1-8c", "ram_mib": 8192,
        "display": "appkit", "scale": "2x", "viewport": "1220x780", "launch_cache": "cold",
    }


def complete_native():
    report = bench.template(target())
    for scenario in bench.NATIVE:
        scope, seconds, metrics = bench.SCENARIOS[scenario]
        report["observations"][scenario] = {
            "scope": scope, "method": "native-profiler-ps", "duration_s": seconds or 60,
            "samples": {metric: [0 if metric == "orphan_children" else 10] * minimum
                        for metric, minimum in metrics.items()},
        }
    budgets = {
        scenario: {metric: {"statistic": "p95", "max_increase": 1}
                   for metric in report["observations"][scenario]["samples"]}
        for scenario in bench.NATIVE
    }
    baseline = deepcopy(report)
    baseline["target"].update(tag="v1.1.0", commit="d" * 40, artifact_sha256="e" * 64)
    return report, baseline, budgets


class EvidenceTests(unittest.TestCase):
    def test_percentiles_nearest_rank_and_max(self):
        self.assertEqual(bench.stats(list(reversed(range(1, 21)))),
                         {"p50": 10, "p95": 19, "max": 20})

    def test_template_missing_native_measurements_block(self):
        report = bench.template(target())
        _, blockers, regressions = bench.summarize(report)
        self.assertFalse(regressions)
        self.assertTrue(all(any(scenario in x for x in blockers) for scenario in bench.NATIVE))

    def test_fixture_never_clears_native_gate(self):
        report = bench.template(target())
        scope, _, metrics = bench.SCENARIOS["replay-paint"]
        report["observations"]["replay-paint"] = {
            "scope": scope, "method": "spawn-paint-ps", "duration_s": 10,
            "samples": {name: [5] * count for name, count in metrics.items()},
        }
        table, blockers, _ = bench.summarize(report)
        self.assertTrue(all(r[1] == "native-replay-fixture" for r in table))
        self.assertTrue(blockers)
        report["observations"]["inventory-1k"] = deepcopy(report["observations"]["replay-paint"])
        with self.assertRaisesRegex(ValueError, "scope"):
            bench.validate(report)

    def test_native_review_complete_is_not_release(self):
        report, baseline, budgets = complete_native()
        table, blockers, regressions = bench.summarize(report, baseline, budgets)
        self.assertFalse(blockers or regressions)
        self.assertIn("human review required", bench.render(report, table, blockers, regressions))
        with self.assertRaisesRegex(ValueError, "independent"):
            bench.summarize(report, report, budgets)

    def test_reviewed_threshold_detects_regression_and_orphan(self):
        report, baseline, budgets = complete_native()
        report["observations"]["inventory-1k"]["samples"]["interactive_ms"] = [12] * 30
        report["observations"]["ssh-10-output"]["samples"]["orphan_children"][0] = 1
        _, _, regressions = bench.summarize(report, baseline, budgets)
        self.assertTrue(any("interactive_ms" in text for text in regressions))
        self.assertTrue(any("survived closure" in text for text in regressions))

    def test_baseline_and_soak_comparison_requires_matching_conditions(self):
        report, baseline, budgets = complete_native()
        report["target"]["machine_class"] = "different"
        with self.assertRaisesRegex(ValueError, "Baseline device"):
            bench.summarize(report, baseline, budgets)
        report["target"]["machine_class"] = baseline["target"]["machine_class"]
        report["observations"]["mixed-2h"]["duration_s"] = 7201
        report["observations"]["inventory-1k"]["method"] = "synchronized-frame-capture-ps"
        _, blockers, _ = bench.summarize(report, baseline, budgets)
        self.assertTrue(any("soak duration differs" in text for text in blockers))
        self.assertTrue(any("capture method differs" in text for text in blockers))
        report["observations"]["mixed-2h"]["duration_s"] = 7199
        with self.assertRaisesRegex(ValueError, "duration"):
            bench.validate(report)

    def test_budget_and_baseline_data_absence_blocks(self):
        report, baseline, budgets = complete_native()
        del budgets["inventory-1k"]["interactive_ms"]
        baseline["observations"]["inventory-10k"] = None
        _, blockers, _ = bench.summarize(report, baseline, budgets)
        self.assertTrue(any("inventory-1k/interactive_ms" in x for x in blockers))
        self.assertTrue(any("inventory-10k" in x for x in blockers))

    def test_bad_values_and_unknown_fields_rejected(self):
        for bad in (-1, float("nan"), float("inf"), True, "1", 1e15):
            report, _, _ = complete_native()
            report["observations"]["inventory-1k"]["samples"]["interactive_ms"][0] = bad
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                bench.validate(report)
        report, _, _ = complete_native()
        report["target"]["machine_class"] = "../personal-file"
        with self.assertRaises(ValueError):
            bench.validate(report)
        report, _, _ = complete_native()
        report["observations"]["inventory-1k"]["samples"]["secret"] = [1]
        with self.assertRaises(ValueError):
            bench.validate(report)

    def test_native_requires_hashes_and_sample_counts(self):
        report, _, _ = complete_native()
        report["target"]["artifact_sha256"] = None
        with self.assertRaisesRegex(ValueError, "hashes"):
            bench.validate(report)
        report, _, _ = complete_native()
        report["observations"]["inventory-1k"]["samples"]["interactive_ms"] = [1]
        with self.assertRaisesRegex(ValueError, "samples"):
            bench.validate(report)

    def test_headless_fixture_does_not_invent_a_viewport(self):
        machine = target() | {"display": "none", "scale": "none", "viewport": "none"}
        self.assertEqual(bench.template(machine)["target"]["viewport"], "none")
        with self.assertRaisesRegex(ValueError, "Headless"):
            bench.template(machine | {"viewport": "1220x780"})
        with self.assertRaisesRegex(ValueError, "geometry"):
            bench.template(machine | {"display": "appkit"})

    def test_cache_conditions_cannot_be_mixed(self):
        report, baseline, budgets = complete_native()
        report["target"]["launch_cache"] = "warm"
        with self.assertRaisesRegex(ValueError, "cache"):
            bench.summarize(report, baseline, budgets)
        baseline["target"]["launch_cache"] = "warm"
        _, blockers, _ = bench.summarize(report, baseline, budgets)
        self.assertTrue(any("cold-cache" in text for text in blockers))

    def test_replay_uses_temporary_home_and_no_agent_or_credentials(self):
        with patch.dict(os.environ, {"SSH_AUTH_SOCK": "/no-agent", "GH_TOKEN": "fake-canary",
                                     "HOME": "/daily", "DISPLAY": ":1", "WAYLAND_DISPLAY": "test"}):
            with bench.replay_environment("x11") as env:
                root = Path(env["HOME"])
                self.assertTrue(root.is_dir())
                self.assertNotEqual(env["HOME"], os.environ["HOME"])
                self.assertEqual({env[key] for key in ("HOME", "TMPDIR")}, {str(root)})
                for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME"):
                    self.assertEqual(Path(env[key]).parent, root)
                self.assertFalse({"SSH_AUTH_SOCK", "GH_TOKEN", "WAYLAND_DISPLAY"} & env.keys())
            self.assertFalse(root.exists())

    def test_import_inventory_exact_synthetic_schema(self):
        for count in (1000, 10000):
            document = bench.inventory_fixture(count)
            self.assertEqual(document["format"], "mac-remote-workspace-rust-inventory")
            self.assertEqual(document["schema_version"], 1)
            hosts = document["hosts"]
            self.assertEqual(len({host["id"] for host in hosts}), count)
            for host in hosts:
                self.assertTrue(host["address"].endswith(".invalid"))
                self.assertEqual(set(host), {"id", "name", "address", "port", "protocol",
                                             "environment", "tags", "favorite"})
        with self.assertRaises(ValueError):
            bench.inventory_fixture(10001)

    def test_process_sampler_bounds_and_identity(self):
        for pid, count, interval in ((1, 3, .2), (2, 1001, .2), (2, 2, 0), (2, 1000, 60)):
            with self.assertRaises(ValueError):
                bench.sample_pid(pid, count, interval)
        if os.name == "posix" and Path("/bin/ps").is_file():
            result = bench.sample_pid(os.getpid(), 2, .2)
            self.assertTrue(all(value > 0 for value in result["rss_mib"]))
            self.assertEqual(len(result["cpu_pct"]), 2)
            self.assertEqual(set(result), {"duration_s", "rss_mib", "cpu_pct"})

    def test_import_accepts_exact_two_fixture_markers_no_raw_log(self):
        report = bench.template(target())
        def marker(count):
            return b"test ... MRW_BENCH_SQLITE " + json.dumps({
                "count": count, "load_ms": [1] * 30, "filter_ms": [2] * 30, "rank_ms": [3] * 30,
            }).encode() + b"\n"
        data = b"not retained\n" + marker(1000) + marker(10000)
        result = bench.import_sqlite(report, data)
        self.assertEqual(result["observations"]["sqlite-10k"]["samples"]["rank_ms"], [3] * 30)
        self.assertNotIn("not retained", json.dumps(result))
        for invalid in (marker(1000), marker(1000) * 2, data + marker(1234)):
            with self.assertRaises(ValueError):
                bench.import_sqlite(bench.template(target()), invalid)

    def test_duplicate_json_keys_and_oversize(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "report.json"
            path.write_text('{"schema":1,"schema":1}')
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                bench.read_json(path)
            path.write_bytes(b" " * (bench.MAX_INPUT + 1))
            with self.assertRaisesRegex(ValueError, "exceeds"):
                bench.read_json(path)

    def test_parse_ps_portable_units_and_errors(self):
        self.assertEqual(bench.parse_ps("  2048  0:00.50"), (2.0, .5))
        self.assertEqual(bench.parse_ps("1024 00:00:02"), (1.0, 2.0))
        self.assertEqual(bench.parse_ps("4096 1-01:02:03"), (4.0, 90123))
        for malformed in ("", "bad 0:01", "0 0:01", "1 00:00:99", "1 0:-1", "1 0:NaN"):
            self.assertIsNone(bench.parse_ps(malformed))

    @unittest.skipUnless(os.name == "posix" and Path("/bin/ps").is_file(), "POSIX collector only")
    def test_bounded_collector_requires_real_marker_and_owned_exit(self):
        with tempfile.TemporaryDirectory() as root:
            binary = Path(root) / "fixture"
            def fixture(code):
                binary.write_text(f"#!{sys.executable}\n{code}\n")
                binary.chmod(0o700)
            fixture("import time; time.sleep(.2); print('MRW_BENCH_GUI_REPLAY_PAINTED', flush=True); time.sleep(.5)")
            sample = bench.observe_replay(binary, "none", timeout=3)
            self.assertGreater(sample["spawn_to_paint_ack_ms"], 0)
            self.assertGreater(sample["sampled_peak_rss_mib"], 0)
            fixture("import time; time.sleep(.35)")
            with self.assertRaisesRegex(ValueError, "acknowledgement"):
                bench.observe_replay(binary, "none", timeout=3)
            fixture("import time; time.sleep(5)")
            with self.assertRaisesRegex(ValueError, "timed out"):
                bench.observe_replay(binary, "none", timeout=.2)


if __name__ == "__main__":
    unittest.main()
