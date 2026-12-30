#!/bin/sh
set -eu

app=$1
arch=$2
expected_version=${3:-}
plist="$app/Contents/Info.plist"
plist_value() { /usr/libexec/PlistBuddy -c "Print :$1" "$plist"; }

plutil -lint "$plist"
test "$(plist_value CFBundleDevelopmentRegion)" = en
test "$(plist_value CFBundleDisplayName)" = "Remote Workspace"
test "$(plist_value CFBundleName)" = "Remote Workspace"
test "$(plist_value CFBundleIdentifier)" = "org.macremoteworkspace.desktop"
test "$(plist_value CFBundleLocalizations:0)" = en
test "$(plist_value CFBundleLocalizations:1)" = vi
version=$(plist_value CFBundleShortVersionString)
test -n "$version"
test -n "$(plist_value CFBundleVersion)"
if [ -n "$expected_version" ]; then
    test "$version" = "$expected_version"
fi
test -f "$app/Contents/Resources/LICENSE"
test -f "$app/Contents/Resources/THIRD_PARTY_NOTICES.md"
for binary in workspace-desktop rdp-helper; do
    executable="$app/Contents/MacOS/$binary"
    test -x "$executable"
    test "$(lipo -archs "$executable")" = "$arch"
done
codesign --verify --deep --strict "$app"
