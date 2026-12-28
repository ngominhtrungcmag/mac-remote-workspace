#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
  echo "This script requires macOS." >&2
  exit 1
fi

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
target_dir="$root/target"
app_root="$root/.build/NativeApp"
app="$app_root/Mac Remote Workspace.app"
bin="$target_dir/release/workspace-desktop"
helper="$target_dir/release/rdp-helper"

if [ -L "$target_dir" ]; then
  echo "Refusing to use a symlink as the Rust build directory: $target_dir" >&2
  exit 1
fi

version=${MRW_VERSION:-$(git -C "$root" describe --tags --abbrev=0 2>/dev/null || printf 0.1.0)}
version=${version#v}
build_number=$(git -C "$root" rev-list --count HEAD)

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
	<string>Mac Remote Workspace</string>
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
	<key>CFBundleName</key>
	<string>Mac Remote Workspace</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$build_number</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
EOF

codesign --force --sign - "$app/Contents/MacOS/rdp-helper"
codesign --force --sign - "$app/Contents/MacOS/workspace-desktop"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

if [ "${1:-}" = "--install" ] || [ "${1:-}" = "-i" ]; then
  destination="/Applications/Mac Remote Workspace.app"
  if [ -d "$destination" ]; then
    backup="$destination.backup-$(date +%Y%m%d%H%M%S)"
    echo "==> Backing up existing $destination to $backup..."
    mv "$destination" "$backup"
  fi
  echo "==> Installing Rust app to $destination..."
  cp -R "$app" "$destination"
fi

echo "==> Rust application bundle available at $app"
