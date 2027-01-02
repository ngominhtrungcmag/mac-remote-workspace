#!/usr/bin/env python3
"""One local quality gate. Use --architecture-only for the fast CI stage."""
import argparse
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--architecture-only", action="store_true",
                       help="run static checks and dependency-free Rust policy fixtures; no dependency builds")
    modes.add_argument("--native-ssh", action="store_true",
                       help="also run the existing disposable loopback SSH/SFTP fixture (macOS/Linux)")
    args = parser.parse_args()
    if args.native_ssh and sys.platform not in {"darwin", "linux"}:
        parser.error("the native loopback SSH fixture needs macOS or Linux")
    commands = [
        [sys.executable, "scripts/check-architecture.py"],
        [sys.executable, "scripts/test-architecture.py"],
        [sys.executable, "scripts/test-rdp-interop.py"],
        [sys.executable, "scripts/test-verify-macos-release.py"],
        [sys.executable, "scripts/test-acceptance.py"],
        [sys.executable, "scripts/test-benchmark-native.py"],
        [sys.executable, "scripts/test-capture-visual-qa.py"],
    ]
    if not args.architecture_only:
        commands += [
            ["cargo", "fmt", "--all", "--", "--check"],
            ["cargo", "check", "--locked", "--workspace"],
            ["cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"],
            ["cargo", "test", "--locked", "--workspace"],
        ]
        if args.native_ssh:
            commands.append(["./run-ssh-fixture.sh"])
    for command in commands:
        print("+", " ".join(command), flush=True)
        result = subprocess.run(command, cwd=ROOT)
        if result.returncode:
            return result.returncode
    if args.architecture_only:
        print("Fast architecture gate passed, including the dependency-free draft scope fixture. Full Cargo and native acceptance tests have not run.")
    else:
        print("Quality gate passed. Live GUI/protocol/signing acceptance remains separate.")
        if not args.native_ssh:
            print("Native SSH/SFTP fixture not requested; run --native-ssh on a supported disposable test host.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
