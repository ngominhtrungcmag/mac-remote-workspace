#!/bin/sh
# Run after ./build-native.sh. Pass the installed helper path to test a bundle.
set -eu
cd "$(dirname "$0")/../../.."
out=$(find target/release/build -path '*/out/prefix/lib/libfreerdp3.a' -print -quit)
test -n "$out" || { echo 'Build the native release first.' >&2; exit 1; }
out=${out%/prefix/lib/libfreerdp3.a}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/rw-peer.XXXXXXXX")
trap 'rm -f "$tmp/peer" "$tmp/video" "$tmp/printer"; rmdir "$tmp"' EXIT
compile() {
    clang -std=c11 "$1" \
    -I"$out/prefix/include/freerdp3" -I"$out/prefix/include/winpr3" -I"$out/ssl/include" \
    "$out/prefix/lib/libfreerdp3.a" "$out/prefix/lib/libwinpr3.a" \
    "$out/ssl/lib/libssl.a" "$out/ssl/lib/libcrypto.a" -lz \
    -framework Security -framework CoreFoundation -framework SystemConfiguration -framework Cocoa \
    -framework VideoToolbox -framework CoreMedia -framework CoreVideo \
    -o "$2"
}
compile crates/rdp-helper/tests/printer.c "$tmp/printer"
"$tmp/printer"
compile crates/rdp-helper/tests/video.c "$tmp/video"
"$tmp/video"
compile crates/rdp-helper/tests/loopback.c "$tmp/peer"
python3 crates/rdp-helper/tests/loopback.py "${1:-target/release/rdp-helper}" "$tmp/peer"
