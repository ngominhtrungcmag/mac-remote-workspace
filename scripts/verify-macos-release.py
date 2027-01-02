#!/usr/bin/env python3
"""Read-only signature evidence check; never signs, submits, installs or publishes."""
import argparse
import os
from pathlib import Path
import platform
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
CODESIGN = "/usr/bin/codesign"
SPCTL = "/usr/sbin/spctl"
XCRUN = "/usr/bin/xcrun"
TEAM = re.compile(r"[A-Z0-9]{10}")
MACHO = {
    bytes.fromhex(magic) for magic in (
        "feedface", "cefaedfe", "feedfacf", "cffaedfe", "cafebabe", "bebafeca",
        "cafebabf", "bfbafeca",
    )
}
CODE_BUNDLES = {".framework", ".app", ".xpc", ".appex"}
DEVELOPER_ID_REQUIREMENT = (
    'anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
)


class ValidationError(Exception):
    pass


def require(condition, message):
    if not condition:
        raise ValidationError(message)


def run(argv):
    # Do not include raw codesign output, certificate identities or paths in the
    # public summary. This script does not accept signing credentials.
    try:
        process = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                 timeout=120, check=False,
                                 env={**os.environ, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "LC_ALL": "C"})
    except (OSError, subprocess.TimeoutExpired):
        raise ValidationError("Native verification tool unavailable or timed out") from None
    require(process.returncode == 0, f"Native verification failed ({Path(argv[0]).name})")
    return process.stdout + "\n" + process.stderr


def code_items(app):
    require(app.is_dir() and not app.is_symlink(), "Expected an extracted app bundle")
    # Verify outer app, recognized nested bundles and every regular Mach-O.
    # Deep codesign alone does not establish identity/runtime for each helper.
    items = [app]
    for path in sorted(app.rglob("*")):
        if path.is_symlink():
            require(path.resolve().is_relative_to(app.resolve()) and path.exists(),
                    "Bundle contains a dangling or external symlink")
            continue
        if path.is_dir() and path.suffix in CODE_BUNDLES:
            items.append(path)
        elif path.is_file():
            with path.open("rb") as file:
                if file.read(4) in MACHO:
                    items.append(path)
    for name in ("workspace-desktop", "rdp-helper"):
        binary = app / "Contents" / "MacOS" / name
        require(binary in items and binary.is_file(), "Required executable is not Mach-O")
    return items


def details(output):
    return dict(re.findall(r"^(TeamIdentifier|Signature|Timestamp)=(.*)$", output, re.M))


def has_runtime(output):
    match = re.search(r"\bflags=0x[0-9a-fA-F]+\(([^)]*)\)", output)
    return bool(match and "runtime" in match[1].split(","))


def verify(app, arch, version, channel, team, runner=run):
    require(arch in ("arm64", "x86_64"), "Unknown architecture")
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version), "Expected numeric release version")
    require(channel in ("preview", "stable-candidate"), "Unknown channel")
    if channel == "stable-candidate":
        require(isinstance(team, str) and TEAM.fullmatch(team), "Expected explicit Developer ID team")
    else:
        require(team is None, "Preview verification cannot claim a Developer ID team")

    items = code_items(app)
    # Keep the existing app identity/architecture/version/resource gate.
    runner(["/bin/sh", str(ROOT / "verify-macos-bundle.sh"), str(app), arch, version])
    for item in items:
        runner([CODESIGN, "--verify", "--strict", str(item)])
        output = runner([CODESIGN, "-dvvv", str(item)])
        info = details(output)
        if channel == "preview":
            require(info.get("Signature") == "adhoc" and info.get("TeamIdentifier") in (None, "not set"),
                    "Preview contains code that is not explicitly ad-hoc signed")
            continue
        require(info.get("Signature") != "adhoc", "Stable candidate contains ad-hoc code")
        require(info.get("TeamIdentifier") == team, "Stable candidate signing team mismatch")
        require(bool(info.get("Timestamp", "").strip()) and info.get("Timestamp") != "none",
                "Stable candidate lacks secure timestamp evidence")
        require(has_runtime(output), "Stable candidate lacks hardened runtime flag")
        # Check the actual certificate chain and Developer ID Application leaf,
        # not a cosmetic Authority= text or a successful ad-hoc verify.
        requirement = f'{DEVELOPER_ID_REQUIREMENT} and certificate leaf[subject.OU] = "{team}"'
        runner([CODESIGN, "--verify", "--strict", "-R", "=" + requirement, str(item)])

    if channel == "stable-candidate":
        runner([XCRUN, "stapler", "validate", str(app)])
        status = runner([SPCTL, "--status"])
        require("assessments enabled" in status, "Gatekeeper assessment is not enabled")
        assessment = runner([SPCTL, "--assess", "--type", "execute", "--verbose=4", str(app)])
        require("source=Notarized Developer ID" in assessment, "Gatekeeper did not report Notarized Developer ID")
    return len(items)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--channel", choices=("preview", "stable-candidate"), required=True)
    parser.add_argument("--team-id")
    args = parser.parse_args()
    try:
        require(platform.system() == "Darwin", "Native macOS verification is required")
        count = verify(args.app, args.arch, args.version, args.channel, args.team_id)
        if args.channel == "preview":
            print(f"PREVIEW: {count} code items verified as ad-hoc; notarization and stable readiness NOT established.")
        else:
            print(f"CANDIDATE SIGNATURE EVIDENCE: {count} code items verified; stapling and Gatekeeper assessment passed.")
            print("Clean-machine Finder launch, update/rollback and complete release acceptance remain required. NOT stable approval.")
    except (ValidationError, OSError, RuntimeError):
        # Details from the verifier are fixed strings; never print raw native tool output.
        error = sys.exc_info()[1]
        print(f"BLOCKED: {error if isinstance(error, ValidationError) else 'bundle could not be inspected'}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
