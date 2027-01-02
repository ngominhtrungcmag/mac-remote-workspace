#!/usr/bin/env python3
"""Opt-in native performance collection and baseline comparison; no release approval."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import selectors
import signal
import subprocess
import sys
import tempfile
import time

# Fixed workloads and minimum sample counts, not performance targets.
# Units are part of each metric key: ms, MiB, %, or count.
SCENARIOS = {
    "sqlite-1k": ("source-fixture", 0, {"load_ms": 30, "filter_ms": 30, "rank_ms": 30}),
    "sqlite-10k": ("source-fixture", 0, {"load_ms": 30, "filter_ms": 30, "rank_ms": 30}),
    "replay-paint": ("native-replay-fixture", 0, {"spawn_to_paint_ack_ms": 5, "sampled_peak_rss_mib": 5, "sampled_cpu_pct": 5}),
    "inventory-1k": ("native-review", 0, {
        "interactive_ms": 30, "idle_rss_mib": 30, "idle_cpu_pct": 30, "filter_visible_ms": 30, "frame_interval_ms": 30,
    }),
    "inventory-10k": ("native-review", 0, {
        "interactive_ms": 30, "idle_rss_mib": 30, "idle_cpu_pct": 30, "filter_visible_ms": 30, "frame_interval_ms": 30,
    }),
    "local-terminal-tabs": ("native-review", 0, {
        "input_visible_ms": 30, "switch_visible_ms": 30, "frame_interval_ms": 30,
        "peak_rss_mib": 5, "post_close_rss_mib": 5, "orphan_children": 5,
    }),
    "ssh-10-output": ("native-review", 0, {
        "idle_rss_mib": 30, "idle_cpu_pct": 30,
        "input_visible_ms": 30, "active_rss_mib": 30, "active_cpu_pct": 30,
        "post_close_rss_mib": 5, "orphan_children": 5,
    }),
    "sftp-concurrent": ("native-review", 0, {
        "idle_rss_mib": 30, "idle_cpu_pct": 30, "batch_elapsed_ms": 5,
        "active_rss_mib": 30, "active_cpu_pct": 30, "post_close_rss_mib": 5, "orphan_children": 5,
    }),
    "rdp-disposable": ("native-review", 1800, {
        "idle_rss_mib": 30, "idle_cpu_pct": 30,
        "input_visible_ms": 30, "active_rss_mib": 30, "active_cpu_pct": 30,
        "post_close_rss_mib": 5, "orphan_children": 5,
    }),
    "mixed-2h": ("native-review", 7200, {
        "input_visible_ms": 30, "active_rss_mib": 30, "active_cpu_pct": 30,
        "descriptor_count": 30, "post_close_rss_mib": 5, "orphan_children": 5,
    }),
}
METHODS = {
    "source-fixture": ("rust-debug", "rust-release"),
    "native-replay-fixture": ("spawn-paint-ps",),
    "native-review": ("native-profiler-ps", "synchronized-frame-capture-ps"),
}
NATIVE = tuple(name for name, (scope, _, _) in SCENARIOS.items() if scope == "native-review")
MARKER = b"MRW_BENCH_GUI_REPLAY_PAINTED"
REPORT_FIELDS = {"schema", "synthetic_only", "target", "observations"}
TARGET_FIELDS = {
    "tag", "commit", "artifact_sha256", "binary_sha256", "os", "os_release",
    "architecture", "machine_class", "ram_mib", "display", "scale", "viewport", "launch_cache",
}
MATCH_FIELDS = TARGET_FIELDS - {"tag", "commit", "artifact_sha256", "binary_sha256"}
DIGEST = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?")
SLUG = re.compile(r"[A-Za-z0-9._+-]{1,80}")
VIEWPORT = re.compile(r"[1-9][0-9]{2,3}x[1-9][0-9]{2,3}")
MAX_INPUT = 1 << 20
MAX_SAMPLES = 1000


def need(condition, message):
    if not condition:
        raise ValueError(message)


def exact_keys(value, expected, label):
    need(isinstance(value, dict) and set(value) == set(expected), f"{label}: missing/unexpected fields")


def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        need(key not in result, "Duplicate JSON key")
        result[key] = value
    return result


def read_bounded(path):
    with path.open("rb") as stream:
        data = stream.read(MAX_INPUT + 1)
    need(len(data) <= MAX_INPUT, "Input exceeds 1 MiB")
    return data


def read_json(path):
    try:
        return json.loads(read_bounded(path), object_pairs_hook=unique_pairs)
    except (UnicodeError, json.JSONDecodeError) as error:
        raise ValueError("Invalid JSON") from error


def match(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def number(value):
    # Bound representation, not workload speed. bool is never accepted as a sample.
    return type(value) in (int, float) and 0 <= value <= 1e12 and math.isfinite(value)


def target_valid(target):
    exact_keys(target, TARGET_FIELDS, "Target")
    need(target["tag"] == "source" or match(TAG, target["tag"]), "Expected release tag or source")
    need(match(COMMIT, target["commit"]), "Invalid commit")
    for field in ("artifact_sha256", "binary_sha256"):
        need(target[field] is None or match(DIGEST, target[field]), f"Invalid {field}")
    need(target["os"] in ("macos", "linux", "windows"), "Invalid OS")
    for field in ("os_release", "architecture", "machine_class"):
        need(match(SLUG, target[field]), f"Invalid {field}")
    need(type(target["ram_mib"]) is int and 0 < target["ram_mib"] <= 10_000_000, "Invalid RAM")
    need(target["display"] in ("appkit", "x11", "wayland", "win32", "none"), "Invalid display")
    need(target["scale"] in ("1x", "2x", "other", "none"), "Invalid scale")
    if target["display"] == "none":
        need(target["scale"] == "none" and target["viewport"] == "none",
             "Headless source evidence cannot claim a display scale or viewport")
    else:
        need(target["scale"] != "none" and match(VIEWPORT, target["viewport"]), "Invalid native display geometry")
    need(target["launch_cache"] in ("cold", "warm", "uncontrolled"), "Invalid launch cache condition")


def template(target):
    target_valid(target)
    return {
        "schema": 1, "synthetic_only": True, "target": target,
        "observations": {scenario: None for scenario in SCENARIOS},
    }


def observation_valid(scenario, row):
    scope, min_seconds, metrics = SCENARIOS[scenario]
    exact_keys(row, {"scope", "method", "duration_s", "samples"}, scenario)
    need(row["scope"] == scope, f"{scenario}: wrong evidence scope")
    need(row["method"] in METHODS[scope], f"{scenario}: unrecognized capture method")
    need(number(row["duration_s"]) and row["duration_s"] >= min_seconds, f"{scenario}: insufficient/invalid duration")
    if scope != "source-fixture":
        need(row["duration_s"] > 0, f"{scenario}: native capture duration must be positive")
    exact_keys(row["samples"], metrics, scenario + "/samples")
    for metric, minimum in metrics.items():
        samples = row["samples"][metric]
        need(isinstance(samples, list) and minimum <= len(samples) <= MAX_SAMPLES,
             f"{scenario}/{metric}: insufficient/excess samples")
        need(all(number(value) for value in samples), f"{scenario}/{metric}: non-finite/negative samples")
        if metric in ("orphan_children", "descriptor_count"):
            need(all(type(value) is int for value in samples), f"{scenario}/{metric}: count must be integral")


def validate(report):
    exact_keys(report, REPORT_FIELDS, "Report")
    need(type(report["schema"]) is int and report["schema"] == 1, "Unsupported schema")
    need(report["synthetic_only"] is True, "Synthetic-only attestation required")
    target = report["target"]
    target_valid(target)
    exact_keys(report["observations"], SCENARIOS, "Observations")
    for scenario, row in report["observations"].items():
        if row is not None:
            observation_valid(scenario, row)
            if row["scope"] != "source-fixture":
                need(target["artifact_sha256"] is not None and target["binary_sha256"] is not None,
                     f"{scenario}: native observation requires both artifact and binary hashes")
                need(target["display"] != "none" and target["scale"] != "none",
                     f"{scenario}: native observation requires a display and scale")
    return report


def percentile(samples, p):
    ordered = sorted(samples)
    return ordered[math.ceil(p * len(ordered)) - 1]


def stats(samples):
    return {"p50": percentile(samples, .5), "p95": percentile(samples, .95), "max": max(samples)}


def summarize(report, baseline=None, budgets=None):
    """Return deterministic table rows and blockers. Budgets are owner-chosen deltas in metric units."""
    validate(report)
    blockers = []
    regressions = []
    table = []
    target = report["target"]
    native_target = (target["os"] == "macos" and target["architecture"] in ("arm64", "x86_64")
                     and target["display"] == "appkit")
    if target["tag"] == "source":
        blockers.append("Untagged source build, not a release candidate")
    if not native_target:
        blockers.append("Target is not a native Mac release target")
    if target["launch_cache"] != "cold":
        blockers.append("No cold-cache inventory launch report (keep warm runs separate)")
    if baseline is not None:
        validate(baseline)
        need(report != baseline, "Baseline must be an independent observation")
        need(all(target[field] == baseline["target"][field] for field in MATCH_FIELDS),
             "Baseline device / OS / RAM / display / viewport / cache differs")
        need(isinstance(budgets, dict) and set(budgets) <= set(SCENARIOS), "Invalid budgets")
        for scenario, limits in budgets.items():
            need(isinstance(limits, dict) and set(limits) <= set(SCENARIOS[scenario][2]),
                 "Invalid budget metric")
            for limit in limits.values():
                exact_keys(limit, {"statistic", "max_increase"}, "Budget")
                need(limit["statistic"] in ("p50", "p95", "max") and number(limit["max_increase"]),
                     "Invalid reviewed budget")
    else:
        blockers.append("No comparable baseline and reviewed metric budgets")
    for scenario, row in report["observations"].items():
        if row is None:
            if scenario in NATIVE:
                blockers.append(f"{scenario}: no native observation")
            continue
        old = baseline["observations"][scenario] if baseline else None
        for metric, samples in row["samples"].items():
            summary = stats(samples)
            table.append((scenario, row["scope"], metric, len(samples), summary))
            if metric == "orphan_children" and summary["max"] != 0:
                regressions.append(f"{scenario}: owned test child survived closure")
            limit = (budgets or {}).get(scenario, {}).get(metric)
            if baseline is None or old is None or limit is None:
                if baseline is not None and scenario in NATIVE:
                    blockers.append(f"{scenario}/{metric}: baseline or reviewed budget missing")
                continue
            if row["method"] != old["method"]:
                blockers.append(f"{scenario}/{metric}: capture method differs")
                continue
            # The extended workloads must have the same measured duration. Do not
            # compare a short stress run to a longer soak or padded fixture run.
            if SCENARIOS[scenario][1] and row["duration_s"] != old["duration_s"]:
                blockers.append(f"{scenario}/{metric}: soak duration differs")
                continue
            if len(samples) != len(old["samples"][metric]):
                blockers.append(f"{scenario}/{metric}: sample count differs")
                continue
            stat = limit["statistic"]
            allowed = stats(old["samples"][metric])[stat] + limit["max_increase"]
            if summary[stat] > allowed:
                regressions.append(f"{scenario}/{metric}: {stat} {summary[stat]:.3f} exceeds {allowed:.3f}")
    # The gate checks evidence completeness, never the truth of a native observation.
    return table, blockers, regressions


def render(report, table, blockers, regressions):
    target = report["target"]
    status = "BLOCKED" if blockers or regressions else "NATIVE METRICS COMPLETE (human review required)"
    out = [
        f"# Performance evidence: {target['tag']}",
        f"Commit: `{target['commit']}` · Artifact: `{target['artifact_sha256'] or 'none'}`",
        f"Target: {target['os']} {target['os_release']} {target['architecture']} · "
        f"{target['machine_class']} · {target['ram_mib']} MiB · {target['display']}/{target['scale']} · {target['viewport']} · cache: {target['launch_cache']}",
        f"**{status}**",
        "",
        "These are fixture/native observations and reviewed baseline deltas, not release approval.",
        "",
        "| Scenario | Scope | Metric | Samples | p50 | p95 | max |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: |",
    ]
    for scenario, scope, metric, count, summary in table:
        out.append(f"| {scenario} | {scope} | {metric} | {count} | {summary['p50']:.3f} | {summary['p95']:.3f} | {summary['max']:.3f} |")
    out += ["", "## Blockers and regressions"]
    out += [f"- {item}" for item in blockers + regressions] or ["- None in supplied metrics. Native reviewer and #39 still required."]
    return "\n".join(out) + "\n"


def inventory_fixture(count):
    """Exact metadata-only import schema; never write into a real app profile."""
    need(type(count) is int and count in (1000, 10000), "Choose 1k or 10k fixture")
    return {
        "format": "mac-remote-workspace-rust-inventory", "schema_version": 1,
        "hosts": [
            {
                "id": f"00000000-0000-4000-8000-{index:012x}", "name": f"fixture-{index:05}",
                "address": f"fixture-{index}.invalid", "port": 22, "protocol": "SSH",
                "environment": "Production" if index % 4 == 0 else "Development",
                "tags": "benchmark, selected" if index % 2 == 0 else "benchmark, other",
                "favorite": index % 8 == 0,
            } for index in range(count)
        ],
    }


def import_sqlite(report, data, profile="debug"):
    need(profile in ("debug", "release"), "Choose explicit fixture build profile")
    found = set()
    for line in data.splitlines():
        _, sep, payload = line.partition(b"MRW_BENCH_SQLITE ")
        if not sep:
            continue
        try:
            row = json.loads(payload, object_pairs_hook=unique_pairs)
        except (UnicodeError, json.JSONDecodeError) as error:
            raise ValueError("Invalid SQLite fixture marker") from error
        exact_keys(row, {"count", "load_ms", "filter_ms", "rank_ms"}, "SQLite fixture")
        count = row.pop("count")
        need(type(count) is int and count in (1000, 10000) and count not in found,
             "Unexpected/duplicate SQLite fixture size")
        found.add(count)
        scenario = "sqlite-1k" if count == 1000 else "sqlite-10k"
        report["observations"][scenario] = {"scope": "source-fixture", "method": "rust-" + profile, "duration_s": 0, "samples": row}
    need(found == {1000, 10000}, "Both SQLite fixture sizes must have completed")
    return validate(report)


def parse_ps(sample):
    # BSD and GNU ps report KiB RSS and cumulative user+system CPU time.
    fields = sample.strip().split()
    if len(fields) != 2 or not fields[0].isdigit():
        return None
    try:
        days, sep, clock = fields[1].rpartition("-")
        cpu = int(days) * 86400 if sep else 0
        pieces = clock.split(":")
        if not 2 <= len(pieces) <= 3 or cpu < 0:
            return None
        for power, piece in enumerate(reversed(pieces)):
            if power == 0:
                if not re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", piece):
                    return None
                value = float(piece)
            else:
                if not piece.isdigit():
                    return None
                value = int(piece)
            if (power == 0 or (power == 1 and len(pieces) == 3)) and value >= 60:
                return None
            cpu += value * (60 ** power)
        rss = int(fields[0]) / 1024
        return (rss, cpu) if number(rss) and number(cpu) and rss > 0 else None
    except ValueError:
        return None


def sample_process(pid):
    try:
        result = subprocess.run(
            ["/bin/ps", "-p", str(pid), "-o", "rss=", "-o", "time="],
            check=False, capture_output=True, text=True, timeout=1,
        )
        return parse_ps(result.stdout) if result.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def process_identity(pid):
    try:
        result = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "lstart="],
                                check=False, capture_output=True, timeout=1,
                                env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"})
        return result.stdout.strip() if result.returncode == 0 else b""
    except (OSError, subprocess.TimeoutExpired):
        return b""


def sample_pid(pid, count, interval):
    """Read-only numeric observations of one explicitly selected fixture process."""
    need(os.name == "posix" and type(pid) is int and pid > 1, "Invalid POSIX fixture PID")
    need(type(count) is int and 2 <= count <= MAX_SAMPLES and number(interval)
         and .2 <= interval <= 60 and count * interval <= 7200,
         "Choose 2–1000 samples, 0.2–60 second interval and ≤2 hours")
    identity = process_identity(pid)
    need(identity, "Fixture process unavailable")
    observations = []
    start = time.monotonic()
    for index in range(count + 1):
        remaining = start + index * interval - time.monotonic()
        if remaining > 0:
            time.sleep(remaining)
        need(process_identity(pid) == identity, "Fixture process changed or exited")
        sample = sample_process(pid)
        now = time.monotonic()
        need(sample is not None and process_identity(pid) == identity, "Fixture process changed or unavailable")
        observations.append((now, *sample))
    cpu = []
    for previous, following in zip(observations, observations[1:]):
        delta = following[2] - previous[2]
        duration = following[0] - previous[0]
        need(delta >= 0 and duration > 0, "Invalid fixture CPU counter")
        cpu.append(100 * delta / duration)
    # No PID, process name, command line, username, files or raw shell output.
    return {"duration_s": observations[-1][0] - observations[0][0],
            "rss_mib": [sample[1] for sample in observations[1:]], "cpu_pct": cpu}


@contextmanager
def replay_environment(display):
    # Preserve only explicit display connection variables, not tokens/agent sockets.
    with tempfile.TemporaryDirectory(prefix="mrw-perf-") as root:
        env = {name: os.environ[name] for name in (
            "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XAUTHORITY"
        ) if name in os.environ}
        if display == "x11":
            env.pop("WAYLAND_DISPLAY", None)
            need(bool(env.get("DISPLAY")), "X11 display unavailable")
        elif display == "wayland":
            env.pop("DISPLAY", None)
            env.pop("XAUTHORITY", None)
            need(bool(env.get("WAYLAND_DISPLAY") and env.get("XDG_RUNTIME_DIR")), "Wayland display unavailable")
        env.update({"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": root, "TMPDIR": root,
                    "XDG_CONFIG_HOME": root + "/config", "XDG_DATA_HOME": root + "/data"})
        yield env


def observe_replay(binary, display, timeout=25):
    samples = []
    marker_ms = None
    total_bytes = 0
    pending = b""
    with replay_environment(display) as env:
        # Start immediately before spawn, not during private profile preparation.
        # This is parent receipt of a paint acknowledgement, NOT first display vsync.
        start = time.monotonic()
        with subprocess.Popen(
            [str(binary), "--benchmark-replay"], env=env, cwd=env["HOME"], stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True,
        ) as child, selectors.DefaultSelector() as selector:
            try:
                selector.register(child.stdout, selectors.EVENT_READ)
                next_sample = start
                while child.poll() is None or selector.get_map():
                    now = time.monotonic()
                    need(now - start < timeout, "Replay timed out")
                    if now >= next_sample and child.poll() is None:
                        sample = sample_process(child.pid)
                        if sample is not None:
                            samples.append((time.monotonic(), *sample))
                        next_sample = time.monotonic() + .1
                    for key, _ in selector.select(timeout=.05):
                        data = os.read(key.fd, 4096)
                        if not data:
                            selector.unregister(key.fileobj)
                            continue
                        total_bytes += len(data)
                        need(total_bytes <= 16384, "Unexpected replay output")
                        pending += data
                        while b"\n" in pending:
                            line, pending = pending.split(b"\n", 1)
                            if line == MARKER:
                                need(marker_ms is None, "Duplicate replay marker")
                                marker_ms = (time.monotonic() - start) * 1000
                    if child.poll() is not None and not selector.get_map():
                        break
                need(child.wait(timeout=1) == 0, "Replay fixture failed")
                need(marker_ms is not None, "No actual replay paint acknowledgement")
                need(len(samples) >= 2, "Insufficient sampled process RSS/CPU")
                elapsed = samples[-1][0] - samples[0][0]
                cpu = samples[-1][2] - samples[0][2]
                need(elapsed > 0 and cpu >= 0, "Invalid sampled CPU counter")
                return {"spawn_to_paint_ack_ms": marker_ms, "sampled_peak_rss_mib": max(s[1] for s in samples),
                        "sampled_cpu_pct": 100 * cpu / elapsed}
            finally:
                # If the child is still alive or a descendant still holds its
                # pipe, the new process group has not completed. Never kill by
                # process name or signal another user's running app.
                if child.poll() is None or selector.get_map():
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    child.wait(timeout=2)


def current_machine():
    system = platform.system()
    os_name = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}.get(system)
    need(os_name is not None, "Unsupported collector platform")
    version = platform.mac_ver()[0] if os_name == "macos" else platform.release()
    # Do not include hostname, user, absolute paths or full uname output.
    need(match(SLUG, version), "Unsupported OS version format")
    return {"os": os_name, "os_release": version, "architecture": platform.machine()}


def record_replay(report, binary, trials):
    target = report["target"]
    need(os.name == "posix" and target["os"] in ("macos", "linux"), "Replay collector requires macOS/Linux")
    need(all(target[key] == value for key, value in current_machine().items()),
         "Report target differs from actual collector OS/architecture")
    need(type(trials) is int and 5 <= trials <= 30, "Choose 5–30 trials")
    need(target["artifact_sha256"] is not None, "Native collector requires an artifact SHA-256")
    supported_display = ("appkit",) if target["os"] == "macos" else ("x11", "wayland")
    need(target["display"] in supported_display and target["scale"] != "none", "Matching native display required")
    need(binary.is_file() and not binary.is_symlink(), "Executable must be a regular file")
    with binary.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    need(target["binary_sha256"] in (None, actual), "Desktop executable digest differs")
    target["binary_sha256"] = actual
    samples = {metric: [] for metric in SCENARIOS["replay-paint"][2]}
    start = time.monotonic()
    for _ in range(trials):
        result = observe_replay(binary.resolve(), target["display"])
        for metric, value in result.items():
            samples[metric].append(value)
    report["observations"]["replay-paint"] = {
        "scope": "native-replay-fixture", "method": "spawn-paint-ps",
        "duration_s": time.monotonic() - start, "samples": samples,
    }
    return validate(report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    create = sub.add_parser("template", help="print a fresh unmeasured report for this machine")
    create.add_argument("--tag", required=True, help="actual candidate tag, or source for an untagged checkout")
    create.add_argument("--commit", required=True)
    create.add_argument("--artifact-sha256")
    create.add_argument("--binary-sha256")
    create.add_argument("--machine-class", required=True, help="generic hardware class, never hostname")
    create.add_argument("--ram-mib", required=True, type=int)
    create.add_argument("--display", required=True)
    create.add_argument("--scale", required=True)
    create.add_argument("--viewport", help="observed logical window dimensions; omit for headless source fixtures")
    create.add_argument("--launch-cache", choices=("cold", "warm", "uncontrolled"), default="uncontrolled",
                        help="native inventory launch cache; separate cold/warm reports")
    fixture = sub.add_parser("inventory-fixture", help="print deterministic metadata-only import JSON")
    fixture.add_argument("--count", type=int, choices=(1000, 10000), required=True)
    sample = sub.add_parser("sample-pid", help="sample numeric RSS/CPU of a disposable fixture app process")
    sample.add_argument("--pid", type=int, required=True)
    sample.add_argument("--samples", type=int, default=30)
    sample.add_argument("--interval", type=float, default=5.)
    sample.add_argument("--attest-fixtures", action="store_true")
    sqlite = sub.add_parser("import-sqlite", help="import only the synthetic SQLite marker rows")
    sqlite.add_argument("report", type=Path)
    sqlite.add_argument("log", type=Path)
    sqlite.add_argument("--profile", choices=("debug", "release"), required=True)
    replay = sub.add_parser("record-replay", help="launch only isolated replay fixture, not a real remote session")
    replay.add_argument("report", type=Path)
    replay.add_argument("--binary", type=Path, required=True)
    replay.add_argument("--trials", type=int, default=5)
    replay.add_argument("--attest-fixtures", action="store_true", help="trusted build, disposable OS account/display")
    check = sub.add_parser("check", help="summarize raw observations and reviewed baseline deltas")
    check.add_argument("report", type=Path)
    check.add_argument("--baseline", type=Path)
    check.add_argument("--budgets", type=Path)
    check.add_argument("--require-native", action="store_true")
    args = parser.parse_args()
    try:
        if args.action == "template":
            target = current_machine() | {
                "tag": args.tag, "commit": args.commit, "artifact_sha256": args.artifact_sha256,
                "binary_sha256": args.binary_sha256, "machine_class": args.machine_class,
                "ram_mib": args.ram_mib, "display": args.display, "scale": args.scale, "viewport": args.viewport or "none",
                "launch_cache": args.launch_cache,
            }
            print(json.dumps(template(target), indent=2, allow_nan=False))
            return 0
        if args.action == "inventory-fixture":
            print(json.dumps(inventory_fixture(args.count), separators=(",", ":")))
            return 0
        if args.action == "sample-pid":
            need(args.attest_fixtures, "Attest disposable fixture process first")
            print(json.dumps(sample_pid(args.pid, args.samples, args.interval), indent=2, allow_nan=False))
            return 0
        report = validate(read_json(args.report))
        if args.action == "import-sqlite":
            print(json.dumps(import_sqlite(report, read_bounded(args.log), args.profile), indent=2, allow_nan=False))
            return 0
        if args.action == "record-replay":
            need(args.attest_fixtures, "Attest trusted build and disposable fixture OS account/display first")
            print(json.dumps(record_replay(report, args.binary, args.trials), indent=2, allow_nan=False))
            return 0
        need(bool(args.baseline) == bool(args.budgets), "Provide baseline and reviewed budgets together")
        baseline = read_json(args.baseline) if args.baseline else None
        budgets = read_json(args.budgets) if args.budgets else None
        table, blockers, regressions = summarize(report, baseline, budgets)
        print(render(report, table, blockers, regressions), end="")
        return 1 if regressions or (args.require_native and blockers) else 0
    except (ValueError, TypeError, OSError, subprocess.SubprocessError, RecursionError) as error:
        # No raw application output, filesystem path or report contents.
        print(f"Invalid/incomplete evidence: {error if isinstance(error, ValueError) else 'unavailable input or fixture process'}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
