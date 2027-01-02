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
app="$tmp/Remote Workspace.app"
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

# Strict mode refuses a dry run even with populated placeholders.
if DRY_RUN=1 DEVELOPER_ID=fixture-only NOTARY_PROFILE=fixture-only "$script" --stable-candidate "$app" >"$tmp/strict.log" 2>&1; then
    echo "strict mode unexpectedly accepted a dry run" >&2; exit 1
fi
grep -Fq "no dry-run" "$tmp/strict.log"
# A real signing request without notarization is refused before native commands.
if DRY_RUN=0 DEVELOPER_ID=fixture-only NOTARY_PROFILE= "$script" "$app" >"$tmp/no-notary.log" 2>&1; then
    echo "missing notary profile unexpectedly accepted" >&2; exit 1
fi
grep -Fq "notarization requires NOTARY_PROFILE" "$tmp/no-notary.log"
# Dry run must not reveal signing identity or notary profile values.
output="$(DRY_RUN=1 DEVELOPER_ID=synthetic-sensitive-id NOTARY_PROFILE=synthetic-sensitive-profile "$script" "$app")"
if grep -Eq 'synthetic-sensitive-(id|profile)' <<<"$output"; then
    echo "dry run leaked signing metadata" >&2; exit 1
fi
grep -Fq '<NOTARY_PROFILE>' <<<"$output"
echo "Release script dry-run and fail-closed checks passed"
