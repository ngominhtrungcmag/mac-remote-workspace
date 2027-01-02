#!/usr/bin/env python3
"""Check RDP-specific evidence coverage; offline fixtures never qualify as Windows interoperability."""
import argparse
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
BASE_REPORT = ROOT / "evidence/rdp-interop/matrix.json"
ARCHES = ("arm64", "x86_64")
WINDOWS = ("windows-10", "windows-11", "windows-server")
FIXTURES = ("offline-replay", "offline-malformed-stream", "macos-private-pipe", "macos-loopback-freerdp")
CHECKS = (
    "nla-tls",
    "first-trust-changed-certificate",
    "failed-auth",
    "disconnect-reconnect",
    "external-client-fallback",
    "keyboard-mouse-ime",
    "resize-retina-fullscreen",
    "clipboard-consent",
    "audio-microphone",
    "read-only-drive-sharing",
    "multidisplay",
    "gateway",
    "extended-session-performance",
    "disconnect-cleanup",
)
METRICS = (
    "duration_minutes", "cpu_peak_percent", "rss_peak_mib", "frame_latency_p95_ms",
    "input_latency_p95_ms", "network_rx_bytes", "network_tx_bytes",
    "resize_recovery_ms", "orphan_children",
)
STATUSES = ("pass", "fail", "not-tested")
HEX = re.compile(r"[0-9a-f]{64}")
SHA = re.compile(r"[0-9a-f]{40}")
SAFE_PATH = re.compile(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*")


def need(condition, message):
    if not condition:
        raise ValueError(message)


def keys(value, expected, label):
    need(isinstance(value, dict) and set(value) == set(expected), label + ": invalid fields")


def status(value, label):
    need(value in STATUSES, label + ": invalid status")


def evidence(root, value, label):
    need(isinstance(value, str) and SAFE_PATH.fullmatch(value) and
         all(part not in (".", "..") for part in value.split("/")), label + ": invalid evidence reference")
    path = root
    for part in value.split("/"):
        path = path / part
        need(not path.is_symlink(), label + ": symlink evidence is not allowed")
    need(path.is_file(), label + ": evidence file missing")


def valid_version(value):
    return isinstance(value, str) and len(value) <= 40 and bool(re.fullmatch(r"[a-zA-Z0-9. -]+", value))


def fresh_matrix(commit):
    need(isinstance(commit, str) and SHA.fullmatch(commit), "Invalid source commit")
    return {
        "schema": 1,
        "source_commit": commit,
        "synthetic_only": True,
        "fixtures": {name: {"status": "not-tested", "evidence": None} for name in FIXTURES},
        "native": {
            arch: {
                family: {
                    "artifact_sha256": None,
                    "macos_version": None,
                    "windows_version": None,
                    "checks": {name: "not-tested" for name in CHECKS},
                    "metrics": None,
                    "evidence": None,
                } for family in WINDOWS
            } for arch in ARCHES
        },
    }


def validate(matrix, root):
    keys(matrix, ("schema", "source_commit", "synthetic_only", "fixtures", "native"), "matrix")
    need(type(matrix["schema"]) is int and matrix["schema"] == 1, "Unsupported schema")
    fresh_matrix(matrix["source_commit"])
    need(matrix["synthetic_only"] is True, "Synthetic-only attestation required")
    keys(matrix["fixtures"], FIXTURES, "fixtures")
    keys(matrix["native"], ARCHES, "native architectures")
    blockers = []
    for name, entry in matrix["fixtures"].items():
        keys(entry, ("status", "evidence"), name)
        status(entry["status"], name)
        if entry["status"] == "not-tested":
            need(entry["evidence"] is None, name + ": untested fixture cannot claim evidence")
        else:
            evidence(root, entry["evidence"], name)
        if entry["status"] != "pass":
            blockers.append("fixture/" + name + ": " + entry["status"])
    for arch in ARCHES:
        keys(matrix["native"][arch], WINDOWS, arch)
        for family in WINDOWS:
            label = arch + "/" + family
            case = matrix["native"][arch][family]
            keys(case, ("artifact_sha256", "macos_version", "windows_version", "checks", "metrics", "evidence"), label)
            keys(case["checks"], CHECKS, label + " checks")
            for name, result in case["checks"].items():
                status(result, label + "/" + name)
                if result != "pass":
                    blockers.append(label + "/" + name + ": " + result)
            digest = case["artifact_sha256"]
            need(digest is None or (isinstance(digest, str) and HEX.fullmatch(digest)),
                 label + ": invalid artifact digest")
            executed = any(result != "not-tested" for result in case["checks"].values())
            if executed:
                need(digest is not None, label + ": actual candidate artifact digest required")
                macos = case["macos_version"]
                need(isinstance(macos, str) and re.fullmatch(r"[0-9]+\.[0-9]+(?:\.[0-9]+)?", macos)
                     and int(macos.split(".")[0]) >= 14 and valid_version(case["windows_version"]),
                     label + ": actual macOS 14+ and Windows build versions required")
                # Keep real Windows observations separate from any offline or
                # simulated peer evidence, including another target pair.
                ref = case["evidence"]
                need(isinstance(ref, str) and ref.startswith("native/" + label + "/"),
                     label + ": native target-specific evidence required")
                need(ref not in {entry["evidence"] for entry in matrix["fixtures"].values()},
                     label + ": fixture evidence cannot qualify as native")
                evidence(root, ref, label)
            else:
                need(case["metrics"] is None and case["evidence"] is None,
                     label + ": untested native case cannot claim evidence")
            if case["metrics"] is not None:
                keys(case["metrics"], METRICS, label + " metrics")
                for metric, value in case["metrics"].items():
                    need(type(value) in (int, float) and 0 <= value < 1e15,
                         label + "/" + metric + ": invalid measurement")
                # Counts are actual counts, not estimated fractions.
                for name in ("network_rx_bytes", "network_tx_bytes", "orphan_children"):
                    need(type(case["metrics"][name]) is int, label + "/" + name + ": count must be integer")
            if case["checks"]["extended-session-performance"] == "pass":
                need(case["metrics"] is not None and case["metrics"]["duration_minutes"] >= 60,
                     label + ": extended session needs at least 60 measured minutes and metrics")
                need(all(case["metrics"][metric] > 0 for metric in METRICS
                         if metric not in ("orphan_children", "duration_minutes")),
                     label + ": performance pass requires recorded activity and measurements")
            if case["checks"]["disconnect-cleanup"] == "pass":
                need(case["metrics"] is not None and case["metrics"]["orphan_children"] == 0,
                     label + ": cleanup needs zero observed orphan children")
    # One reviewed release artifact per architecture; do not combine different
    # builds to make a native capability appear covered.
    for arch in ARCHES:
        digests = {case["artifact_sha256"] for case in matrix["native"][arch].values()
                   if case["artifact_sha256"] is not None}
        need(len(digests) <= 1, arch + ": mixed candidate artifacts")
    return blockers


def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        need(key not in result, "Duplicate JSON key")
        result[key] = value
    return result


def markdown(matrix, blockers):
    result = "BLOCKED" if blockers else "EVIDENCE-COMPLETE (review still required)"
    out = ["# RDP interoperability evidence", "", f"Source: `{matrix['source_commit']}`",
           f"Embedded stable default: **{result}**", "",
           "Offline fixture and live Windows outcomes are separate scopes. No stable designation is emitted.", "",
           "| Synthetic check | Status | Evidence |", "| --- | --- | --- |"]
    for name in FIXTURES:
        row = matrix["fixtures"][name]
        out.append(f"| {name} | {row['status']} | {row['evidence'] or '—'} |")
    out += ["", "| Capability | " + " | ".join(f"{a}/{w}" for a in ARCHES for w in WINDOWS) + " |",
            "| --- | " + " | ".join("---" for _ in range(len(ARCHES) * len(WINDOWS))) + " |"]
    for name in CHECKS:
        out.append("| " + name + " | " + " | ".join(matrix["native"][a][w]["checks"][name]
                   for a in ARCHES for w in WINDOWS) + " |")
    out += ["", f"Outstanding non-pass rows: {len(blockers)}.",
            "Review the actual candidate artifact, native observations and performance constraints before any promotion."]
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, nargs="?", default=BASE_REPORT)
    parser.add_argument("--require-embedded", action="store_true", help="nonzero for incomplete evidence")
    args = parser.parse_args()
    try:
        matrix = json.loads(args.report.read_text(encoding="utf-8"), object_pairs_hook=unique_pairs)
        blockers = validate(matrix, args.report.parent)
        print(markdown(matrix, blockers), end="")
        return 1 if args.require_embedded and blockers else 0
    except (OSError, ValueError, TypeError):
        print("Invalid RDP evidence report (schema, evidence or measurement).", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
