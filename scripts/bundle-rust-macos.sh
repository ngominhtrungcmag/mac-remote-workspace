#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
  echo "This script requires macOS." >&2
  exit 1
fi

repo_root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"
target_dir="$repo_root/target"
app_bundle="$target_dir/Remote Workspace Rust.app"
executable="$target_dir/release/workspace-desktop"
helper="$target_dir/release/rdp-helper"

if [ -L "$target_dir" ]; then
  echo "Refusing to use a symlink as the build directory: $target_dir" >&2
  exit 1
fi
if [ -e "$app_bundle" ] || [ -L "$app_bundle" ]; then
  echo "Refusing to overwrite: $app_bundle" >&2
  exit 1
fi

cargo build --locked --release --workspace --target-dir "$target_dir"
for binary in "$executable" "$helper"; do
  if [ ! -f "$binary" ] || [ ! -x "$binary" ]; then
    echo "Missing release executable: $binary" >&2
    exit 1
  fi
done

# Claim the destination exclusively before writing any bundle contents.
mkdir "$app_bundle"
trap 'rm -rf "$app_bundle"' EXIT
trap 'exit 1' HUP INT TERM
mkdir -p "$app_bundle/Contents/MacOS"
cp "$executable" "$helper" "$app_bundle/Contents/MacOS/"

cat > "$app_bundle/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>Remote Workspace Rust</string>
	<key>CFBundleExecutable</key>
	<string>workspace-desktop</string>
	<key>CFBundleIdentifier</key>
	<string>org.macremoteworkspace.rustpreview</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Remote Workspace Rust</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>0.1.0</string>
	<key>CFBundleVersion</key>
	<string>0.1.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
EOF

codesign --force --sign - "$app_bundle/Contents/MacOS/rdp-helper"
codesign --verify --strict "$app_bundle/Contents/MacOS/rdp-helper"
codesign --force --sign - "$app_bundle"
codesign --verify --strict "$app_bundle"
trap - EXIT HUP INT TERM
printf 'Built %s\n' "$app_bundle"
