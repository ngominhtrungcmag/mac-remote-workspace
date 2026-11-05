#!/bin/sh
set -eu

package_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$package_dir/../.." && pwd)

echo "==> Building native MacRemoteWorkspace (Release)..."
"$package_dir/build-native.sh" -c release

target_app_dir="$package_dir/.build/NativeApp"
mkdir -p "$target_app_dir"
app_bundle="$target_app_dir/Mac Remote Workspace.app"

rm -rf "$app_bundle"
mkdir -p "$app_bundle/Contents/MacOS"
mkdir -p "$app_bundle/Contents/Resources"

cp "$package_dir/.build/release/MacRemoteWorkspace" "$app_bundle/Contents/MacOS/MacRemoteWorkspace"
cp "$package_dir/.build/release/RdpSessionHelper" "$app_bundle/Contents/MacOS/RdpSessionHelper"
cp -R "$package_dir/.build/release/MacRemoteWorkspace_AppCore.bundle" "$app_bundle/Contents/Resources/"
cp -R "$package_dir/.build/release/MacRemoteWorkspace_MacRemoteWorkspace.bundle" "$app_bundle/Contents/Resources/"

# Regenerate with: swift scripts/make-app-icon.swift <dir>/AppIcon.iconset && iconutil -c icns ...
cp "$package_dir/Resources/AppIcon.icns" "$app_bundle/Contents/Resources/icon.icns"

cat << 'EOF' > "$app_bundle/Contents/Info.plist"
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>Mac Remote Workspace</string>
	<key>CFBundleExecutable</key>
	<string>MacRemoteWorkspace</string>
	<key>CFBundleIconFile</key>
	<string>icon.icns</string>
	<key>CFBundleIdentifier</key>
	<string>org.macremoteworkspace.desktop</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Mac Remote Workspace</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>CFBundleVersion</key>
	<string>1</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
EOF

codesign --force --deep -s - "$app_bundle"
echo "==> Application bundle successfully built at: $app_bundle"

if [ "${1:-}" = "--install" ] || [ "${1:-}" = "-i" ]; then
  dest="/Applications/Mac Remote Workspace.app"
  if [ -d "$dest" ]; then
    backup="/Applications/Mac Remote Workspace.app.backup-$(date +%Y%m%d%H%M%S)"
    echo "==> Backing up existing $dest to $backup..."
    mv "$dest" "$backup"
  fi
  echo "==> Installing to $dest..."
  cp -R "$app_bundle" "$dest"
  codesign --force --deep -s - "$dest"
  echo "==> Installed successfully to $dest"
fi
