#!/bin/sh
# Developer ID sign (Hardened Runtime) + notarize + staple the Rust/GPUI app bundle (US-016, NFR-011, TC-020).
# Usage: ./scripts/release-macos.sh [--stable-candidate | --sign-only] [path/to/App.app]
# Build first: ./bundle-app.sh --release-helper
# Env:   DEVELOPER_ID    e.g. "Developer ID Application: Name (TEAMID)"  (unset => dry-run)
#        NOTARY_PROFILE  notarytool keychain profile; required for real notarization
#        MRW_STABLE_TEAM_ID, MRW_ARCH, MRW_VERSION required in --stable-candidate mode
#        DRY_RUN=1       force dry-run (print commands only)
# Dry-run never calls codesign/notarytool/stapler and never contacts Apple.
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
mode=notarize
case "${1:-}" in
  --stable-candidate) mode=stable; shift ;;
  --sign-only) mode=sign-only; shift ;;
esac
[ "$#" -le 1 ] || { echo "error: expected one app path" >&2; exit 1; }
app=${1:-"$root/.build/NativeApp/Remote Workspace.app"}
ent="$root/scripts/MacRemoteWorkspace.entitlements"
zip="${app%.app}.notarize.zip"

dry=0
[ "${DRY_RUN:-}" = 1 ] && dry=1
[ -z "${DEVELOPER_ID:-}" ] && dry=1
[ "$dry" = 1 ] && echo "==> DRY-RUN: DEVELOPER_ID unset or DRY_RUN=1; nothing is signed or submitted."

# Strict candidate mode must never silently exit as a dry run or signature-only.
if [ "$mode" = stable ]; then
  [ "$dry" = 0 ] && [ -n "${NOTARY_PROFILE:-}" ] || {
    echo 'error: stable candidate requires real Developer ID and notary profile; no dry-run.' >&2; exit 1;
  }
  [ "$(uname -s)" = Darwin ] || { echo 'error: native macOS is required.' >&2; exit 1; }
  printf '%s\n' "${MRW_STABLE_TEAM_ID:-}" | grep -Eq '^[A-Z0-9]{10}$' || { echo 'error: expected signing team.' >&2; exit 1; }
  case "${MRW_ARCH:-}" in arm64|x86_64) ;; *) echo 'error: expected architecture.' >&2; exit 1 ;; esac
  printf '%s\n' "${MRW_VERSION:-}" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo 'error: expected release version.' >&2; exit 1; }
fi
if [ "$dry" = 0 ] && [ "$mode" != sign-only ] && [ -z "${NOTARY_PROFILE:-}" ]; then
  echo 'error: notarization requires NOTARY_PROFILE; use --sign-only for an explicitly non-release signature.' >&2
  exit 1
fi
if [ "$dry" = 0 ] && [ "$(uname -s)" != Darwin ]; then
  echo 'error: native macOS is required.' >&2; exit 1
fi
run() { if [ "$dry" = 1 ]; then echo "+ $*"; else "$@"; fi; }
id=${DEVELOPER_ID:-"<DEVELOPER_ID>"}
[ "$dry" = 1 ] && id='<DEVELOPER_ID>'


[ -d "$app" ] || { echo "error: app bundle not found: $app" >&2; exit 1; }
[ -f "$ent" ] || { echo "error: entitlements missing: $ent" >&2; exit 1; }

sign() { run codesign --force --timestamp --options runtime --entitlements "${2:-$ent}" -s "$id" "$1"; }

# Inside-out order; never --deep for the release signature.
echo "==> Signing nested code"
ai="$app/Contents/MacOS/ai-helper"
if [ -e "$ai" ]; then
  # Re-signing changes the CDHash pinned in the Rust executable.
  echo "==> Verify pinned ai-helper (build with ./bundle-app.sh --release-helper)"
  run codesign --verify --strict -R '=anchor apple generic and identifier "org.macremoteworkspace.ai-helper" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$ai"
fi
find "$app/Contents/Frameworks" "$app/Contents/Resources" -type f \( -name '*.dylib' -o -name '*.so' \) 2>/dev/null |
  while IFS= read -r f; do sign "$f"; done
find "$app/Contents/Frameworks" -maxdepth 1 -name '*.framework' 2>/dev/null |
  while IFS= read -r f; do sign "$f"; done
if [ -e "$app/Contents/MacOS/rdp-helper" ]; then
  sign "$app/Contents/MacOS/rdp-helper" "$root/scripts/RdpAudio.entitlements"
else
  echo "note: rdp-helper not present in bundle; skipped"
fi
sign "$app/Contents/MacOS/workspace-desktop" "$root/scripts/RdpAudio.entitlements"
if [ -e "$ai" ] && [ "$dry" = 0 ]; then
  team() { codesign -dv "$1" 2>&1 | sed -n 's/^TeamIdentifier=//p'; }
  helper_team=$(team "$ai")
  [ -n "$helper_team" ] && [ "$helper_team" = "$(team "$app/Contents/MacOS/workspace-desktop")" ] || {
    echo 'error: AI helper and desktop signing teams differ.' >&2
    exit 1
  }
fi
echo "==> Signing bundle"
sign "$app" "$root/scripts/RdpAudio.entitlements"

echo "==> Verifying signature"
run codesign --verify --deep --strict --verbose=2 "$app"

if [ "$mode" = sign-only ] || [ -z "${NOTARY_PROFILE:-}" ]; then
  echo "==> NOTARY_PROFILE unset or --sign-only: skipping notarization/staple (TC-020 evidence NOT produced; NOT a stable candidate)."
  exit 0
fi

echo "==> Notarizing"
run ditto -c -k --keepParent "$app" "$zip"
if [ "$dry" = 1 ]; then
  run xcrun notarytool submit "$zip" --keychain-profile '<NOTARY_PROFILE>' --wait --output-format json
else
  # Do not print submission details. A completed request must explicitly be Accepted.
  notary_result=$(xcrun notarytool submit "$zip" --keychain-profile "$NOTARY_PROFILE" --wait --output-format json 2>/dev/null) || {
    echo 'error: notarization submission failed.' >&2; exit 1;
  }
  printf '%s' "$notary_result" | python3 -c 'import json, sys; sys.exit(0 if json.load(sys.stdin).get("status") == "Accepted" else 1)' 2>/dev/null || {
    echo 'error: Apple notarization did not return Accepted; do not distribute.' >&2; exit 1;
  }
  unset notary_result
fi
run xcrun stapler staple "$app"
run xcrun stapler validate "$app"
run spctl --assess --type execute --verbose=4 "$app"
if [ "$mode" = stable ]; then
  python3 "$root/scripts/verify-macos-release.py" "$app" --channel stable-candidate \
    --arch "$MRW_ARCH" --version "$MRW_VERSION" --team-id "$MRW_STABLE_TEAM_ID"
fi
echo "==> Still required: clean-Mac Finder launch, updater and release acceptance (TC-020). NOT stable approval."
