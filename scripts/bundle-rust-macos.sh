#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
  echo "This script requires macOS." >&2
  exit 1
fi

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
target_dir="$root/target"
app_root="$root/.build/NativeApp"
app="$app_root/Remote Workspace.app"
bin="$target_dir/release/workspace-desktop"
helper="$target_dir/release/rdp-helper"

if [ -L "$target_dir" ]; then
  echo "Refusing to use a symlink as the Rust build directory: $target_dir" >&2
  exit 1
fi

version=${MRW_VERSION:-$(git -C "$root" describe --tags --abbrev=0 2>/dev/null || printf 0.1.0)}
version=${version#v}
build_number=$(git -C "$root" rev-list --count HEAD)

# Pin the signed helper's code identity in this specific desktop build. Older
# SDKs and Intel builds still package the complete non-AI application.
unset MRW_AI_CDHASH
sdk=$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || echo 0)
if [ "$(uname -m)" = arm64 ] && [ "${sdk%%.*}" -ge 26 ]; then
  ai_tmp=$(mktemp -d "${TMPDIR:-/tmp}/mrw-ai.XXXXXXXX")
  trap 'rm -f "$ai_tmp/ai-helper"; rmdir "$ai_tmp"' EXIT
  xcrun --sdk macosx swiftc -parse-as-library -O -target arm64-apple-macos26.0 \
    "$root/crates/workspace-core/src/ai/FoundationModelsHelper.swift" -o "$ai_tmp/ai-helper"
  if [ "${1:-}" = "--release-helper" ]; then
    : "${DEVELOPER_ID:?Set DEVELOPER_ID to sign the release helper}"
    codesign --force --timestamp --options runtime --identifier org.macremoteworkspace.ai-helper \
      --entitlements "$root/scripts/MacRemoteWorkspace.entitlements" --sign "$DEVELOPER_ID" "$ai_tmp/ai-helper"
  else
    codesign --force --options runtime --identifier org.macremoteworkspace.ai-helper --sign - "$ai_tmp/ai-helper"
  fi
  MRW_AI_CDHASH=$(codesign -dvvv "$ai_tmp/ai-helper" 2>&1 | sed -n 's/^CDHash=//p')
  [ "${#MRW_AI_CDHASH}" = 40 ] || exit 1
  export MRW_AI_CDHASH
fi

echo "==> Building Rust workspace (release)..."
cargo build --locked --release --workspace --target-dir "$target_dir"

for binary in "$bin" "$helper"; do
  if [ ! -x "$binary" ]; then
    echo "Missing Rust release executable: $binary" >&2
    exit 1
  fi
done

mkdir -p "$app_root"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/workspace-desktop"
cp "$helper" "$app/Contents/MacOS/rdp-helper"
if [ -n "${MRW_AI_CDHASH:-}" ]; then
  cp "$ai_tmp/ai-helper" "$app/Contents/MacOS/ai-helper"
fi
cp "$root/LICENSE" "$root/THIRD_PARTY_NOTICES.md" "$app/Contents/Resources/"
if [ -f "$root/Resources/AppIcon.icns" ]; then
  cp "$root/Resources/AppIcon.icns" "$app/Contents/Resources/icon.icns"
fi
if [ -d "$root/Resources/AppIcon.icon" ]; then
  echo "==> Compiling Liquid Glass AppIcon.icon..."
  xcrun actool --compile "$app/Contents/Resources" \
    --platform macosx \
    --minimum-deployment-target 14.0 \
    --app-icon AppIcon \
    --output-partial-info-plist "$app_root/icon-partial.plist" \
    "$root/Resources/AppIcon.icon"
  rm -f "$app_root/icon-partial.plist"
fi

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>Remote Workspace</string>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>workspace-desktop</string>
	<key>CFBundleIconFile</key>
	<string>icon.icns</string>
	<key>CFBundleIconName</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>org.macremoteworkspace.desktop</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleLocalizations</key>
	<array>
		<string>en</string>
		<string>vi</string>
	</array>
	<key>CFBundleName</key>
	<string>Remote Workspace</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$build_number</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSMicrophoneUsageDescription</key>
	<string>Share your microphone with the remote PC only when you enable it for an RDP session.</string>
</dict>
</plist>
EOF

codesign --force --options runtime --entitlements "$root/scripts/RdpAudio.entitlements" --sign - "$app/Contents/MacOS/rdp-helper"
codesign --force --sign - "$app/Contents/MacOS/workspace-desktop"
codesign --force --entitlements "$root/scripts/RdpAudio.entitlements" --sign - "$app"
codesign --verify --deep --strict "$app"

if [ "${1:-}" = "--install" ] || [ "${1:-}" = "-i" ]; then
  destination="/Applications/Remote Workspace.app"
  if [ -d "$destination" ]; then
    backup="$destination.backup-$(date +%Y%m%d%H%M%S)"
    echo "==> Backing up existing $destination to $backup..."
    mv "$destination" "$backup"
  fi
  echo "==> Installing Rust app to $destination..."
  cp -R "$app" "$destination"
fi

echo "==> Rust application bundle available at $app"
