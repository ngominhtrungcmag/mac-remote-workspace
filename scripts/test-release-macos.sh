#!/usr/bin/env bash
set -euo pipefail

# Validate the release wrapper without signing, contacting Apple, or requiring
# a Developer ID identity. This covers the bundle layout and dry-run command
# path used before a real release candidate is available.
root="$(cd "$(dirname "$0")/.." && pwd)"
script="$root/scripts/release-macos.sh"

sh -n "$script"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
app="$tmp/Mac Remote Workspace.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
touch "$app/Contents/MacOS/workspace-desktop" "$app/Contents/MacOS/rdp-helper"

DRY_RUN=1 "$script" "$app" >/dev/null
touch "$app/Contents/MacOS/ai-helper"
output="$(DRY_RUN=1 "$script" "$app")"
for expected in \
    "DRY-RUN" \
    "Verify pinned ai-helper" \
    "Signing nested code" \
    "Signing bundle" \
    "Verifying signature" \
    "NOTARY_PROFILE unset"; do
    grep -Fq "$expected" <<<"$output"
done

echo "Release script dry-run checks passed"
