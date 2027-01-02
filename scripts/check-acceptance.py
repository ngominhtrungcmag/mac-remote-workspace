#!/usr/bin/env python3
"""Validate a synthetic-only daily-driver acceptance evidence manifest (no network)."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

TARGETS = ("macos-arm64", "macos-x86_64")
GATES = {
    "signed-install": "Developer ID, notarization, clean standard-user Finder launch",
    "onboarding-import": "Fresh inventory, preview/import, no implicit connection",
    "ssh-trust": "Unknown key requires approval; changed key blocks authentication",
    "ssh-sessions": "Parallel sessions, account/route isolation, PTY, disconnect",
    "sftp-integrity": "Verified upload/download, cancellation and collision preservation",
    "tunnel-teardown": "Approved loopback listener, teardown, no orphan children",
    "reconnect-recovery": "Network loss, sleep/wake, explicit reconnect, no command replay",
    "mixed-workload-2h": "120-minute mixed workload, responsiveness and resource budget",
    "migration-rollback": "Prior released build, credential references, failure/rollback",
    "rdp-interoperability": "Actual disposable Windows endpoint; certificate, channels, cleanup",
    "agent-approval": "Scope, cancellation, stale approval, no unintended execution",
    "accessibility": "Keyboard and VoiceOver, scaling, light/dark, localization",
    "dependency-review": "Artifact SBOM, license/notice and advisory disposition",
    "crash-recovery": "Recover from an interrupted operation without corruption",
}
HEX = re.compile(r"^[0-9a-f]{64}$")
COMMIT = re.compile(r"^[0-9a-f]{40}$")
TAG = re.compile(r"^v[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?$")
SAFE_PATH = re.compile(r"^[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*$")


def need(condition, message):
    if not condition:
        raise ValueError(message)


def keys(value, expected, label):
    need(isinstance(value, dict) and set(value) == set(expected), f"{label}: unexpected or missing fields")


def is_digest(value):
    return isinstance(value, str) and bool(HEX.fullmatch(value))


def template(tag, commit):
    need(isinstance(tag, str) and TAG.fullmatch(tag), "Invalid release tag")
    need(isinstance(commit, str) and COMMIT.fullmatch(commit), "Invalid source commit")
    return {
        "schema": 1, "tag": tag, "commit": commit, "synthetic_only": True,
        "targets": {
            target: {
                "artifact_sha256": None, "scope": "not-tested",
                "checks": {gate: {"status": "not-tested", "evidence": None} for gate in GATES}
            } for target in TARGETS
        },
    }


def evidence(root, entry, label):
    keys(entry, ("path", "sha256"), label)
    rel = entry["path"]
    need(isinstance(rel, str) and SAFE_PATH.fullmatch(rel) and
         all(part not in (".", "..") for part in rel.split("/")), f"{label}: unsafe evidence path")
    need(is_digest(entry["sha256"]), f"{label}: invalid evidence digest")
    # Resolve strictly under the explicitly chosen evidence directory; reject symlinks
    # in each path component rather than reading arbitrary local files.
    path = root
    for part in rel.split("/"):
        path = path / part
        need(not path.is_symlink(), f"{label}: symlink evidence is not allowed")
    need(path.is_file(), f"{label}: evidence file missing")
    with path.open("rb") as file:
        actual = hashlib.file_digest(file, "sha256").hexdigest()
    need(actual == entry["sha256"], f"{label}: evidence digest mismatch")


def validate(report, root):
    keys(report, ("schema", "tag", "commit", "synthetic_only", "targets"), "report")
    need(type(report["schema"]) is int and report["schema"] == 1, "Unsupported schema")
    template(report["tag"], report["commit"])
    need(report["synthetic_only"] is True, "Synthetic-only attestation required")
    keys(report["targets"], TARGETS, "targets")
    blockers = []
    results = []
    for target in TARGETS:
        data = report["targets"][target]
        keys(data, ("artifact_sha256", "scope", "checks"), target)
        artifact = data["artifact_sha256"]
        scope = data["scope"]
        need(artifact is None or is_digest(artifact), f"{target}: invalid artifact digest")
        need(scope in ("not-tested", "synthetic-fixture", "native-review"), f"{target}: invalid scope")
        if artifact is None:
            blockers.append(f"{target}: no artifact digest")
        if scope != "native-review":
            blockers.append(f"{target}: no native evidence attestation")
        keys(data["checks"], GATES, target + " checks")
        for gate in GATES:
            label = f"{target}/{gate}"
            row = data["checks"][gate]
            keys(row, ("status", "evidence"), label)
            status = row["status"]
            need(status in ("pass", "fail", "not-tested"), f"{label}: invalid status")
            if status == "not-tested":
                need(row["evidence"] is None, f"{label}: not-tested cannot claim evidence")
            else:
                need(scope != "not-tested", f"{label}: executed row needs an evidence scope")
                need(artifact is not None, f"{label}: executed row needs artifact digest")
                evidence(root, row["evidence"], label)
            if status != "pass":
                blockers.append(f"{label}: {status}")
            results.append((target, gate, status))
    return blockers, results


def unique_pairs(pairs):
    result = {}
    for name, value in pairs:
        need(name not in result, "Duplicate JSON key")
        result[name] = value
    return result


def render(report, blockers, rows):
    result = "BLOCKED" if blockers else "EVIDENCE-COMPLETE (human review required)"
    out = [f"# Daily-driver evidence: {report['tag']}", "", f"Source: `{report['commit']}`",
           f"Evidence gate: **{result}**", "",
           "This checks evidence metadata and integrity, not the truth of manual observations or release approval.", "",
           "| Target | Gate | Status |", "| --- | --- | --- |"]
    out += [f"| {target} | {gate} | {status} |" for target, gate, status in rows]
    out += ["", "## Blockers", ""]
    out += [f"- {blocker}" for blocker in blockers] or ["- None in the supplied manifest. Native reviewer and release approval remain required."]
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    create = sub.add_parser("template", help="print a fresh, all-not-tested report")
    create.add_argument("--tag", required=True)
    create.add_argument("--commit", required=True)
    check = sub.add_parser("check", help="validate and print the readiness scorecard")
    check.add_argument("report", type=Path)
    check.add_argument("--evidence-dir", type=Path, required=True)
    check.add_argument("--require-ready", action="store_true", help="exit nonzero if any required evidence is absent or failed")
    args = parser.parse_args()
    try:
        if args.action == "template":
            print(json.dumps(template(args.tag, args.commit), indent=2))
            return 0
        need(args.evidence_dir.is_dir() and not args.evidence_dir.is_symlink(), "Invalid evidence directory")
        report = json.loads(args.report.read_text(encoding="utf-8"), object_pairs_hook=unique_pairs)
        blockers, rows = validate(report, args.evidence_dir.resolve())
        print(render(report, blockers, rows), end="")
        return 1 if args.require_ready and blockers else 0
    except (ValueError, OSError, TypeError) as error:
        # Never print report or evidence contents/path from system errors.
        print(f"Invalid report: {error if isinstance(error, ValueError) else 'invalid field or unreadable file'}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
