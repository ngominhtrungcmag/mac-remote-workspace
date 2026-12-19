#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$(mktemp)"
trap 'rm -f "$out"' EXIT
"$root/scripts/sbom-macos.sh" "$out"

/usr/bin/python3 -I - "$root/Cargo.lock" "$out" <<'PY'
import re
import sys
from pathlib import Path

lock = Path(sys.argv[1]).read_text()
sbom = Path(sys.argv[2]).read_text()
for block in re.split(r"\n\[\[package\]\]\n", lock)[1:]:
    name = re.search(r'^name = "([^"]+)"$', block, re.M)
    version = re.search(r'^version = "([^"]+)"$', block, re.M)
    if name and version:
        assert f"| {name.group(1)} | {version.group(1)} |" in sbom
PY
echo 'Cargo SBOM package checks passed'
