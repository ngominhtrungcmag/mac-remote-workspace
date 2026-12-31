#!/bin/sh
# Build-time dependencies only. Do not load libraries from Homebrew at runtime.
set -eu
cd "$1"
fetch() {
    if [ ! -f "$1" ]; then
        curl -fsSL --proto '=https' --proto-redir '=https' --retry 2 "$2" -o "$1.part"
        mv "$1.part" "$1"
    fi
    echo "$3  $1" | shasum -a 256 -c -
}
# CredSSP needs the legacy provider for NTLM. Compile it in, never search for
# an external module or rely on a machine-specific openssl.cnf at runtime.
if [ ! -f "$2/.built-3.5.10-$3" ]; then
    fetch openssl-3.5.10.tar.gz https://github.com/openssl/openssl/releases/download/openssl-3.5.10/openssl-3.5.10.tar.gz 809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03
    tar xzf openssl-3.5.10.tar.gz
    (
        cd openssl-3.5.10
        ./Configure "darwin64-$3-cc" no-shared no-module no-dso no-tests no-apps no-autoload-config --prefix="$2" --libdir=lib
        make -j 5 build_libs
        make install_dev
    )
    touch "$2/.built-3.5.10-$3"
fi
version=3.35.1
archive="freerdp-$version.tar.gz"
fetch "$archive" "https://github.com/FreeRDP/FreeRDP/releases/download/$version/$archive" c9d237918f6ddb0823710ecb9e1e4ff3a4ccf6d0125a444dbf4dac7f0f20fbdb
tar xzf "$archive"
# The upstream first-use callback captures an unowned AudinMacDevice. Only
# microphone.m may request permission; a late TCC change must fail closed.
mac="freerdp-$version/channels/audin/client/mac/audin_mac.m"
sed -i '' '/case AVAuthorizationStatusNotDetermined:/,/case AVAuthorizationStatusRestricted:/{/case AVAuthorizationStatusNotDetermined:/p; /case AVAuthorizationStatusRestricted:/!d;}' "$mac"
if grep -q requestAccessForMediaType "$mac"; then exit 1; fi
run_cmake() {
    if command -v cmake >/dev/null; then cmake "$@"; else uv tool run --from 'cmake==3.31.10' cmake "$@"; fi
}
# Compile only the allowlisted channels. Explicitly
# override cached defaults too, including on upgrades from a channel-free build.
ssl=$2
arch=$3
set -- -DCHANNEL_DRDYNVC=ON -DCHANNEL_DISP=ON -DCHANNEL_RDPSND=ON -DCHANNEL_AUDIN=ON -DCHANNEL_RDPGFX=ON -DCHANNEL_CLIPRDR=ON -DCHANNEL_RDPDR=ON
for options in "freerdp-$version"/channels/*/ChannelOptions.cmake; do
    channel=${options%/*}
    channel=$(echo "${channel##*/}" | tr '[:lower:]' '[:upper:]')
    case "$channel" in
        DRDYNVC|DISP|RDPSND|AUDIN|RDPGFX|CLIPRDR|RDPDR) set -- "$@" "-DCHANNEL_${channel}_CLIENT=ON" "-DCHANNEL_${channel}_SERVER=OFF" ;;
        *) set -- "$@" "-DCHANNEL_${channel}=OFF" ;;
    esac
done
run_cmake -S "freerdp-$version" -B build -DCMAKE_INSTALL_PREFIX="$PWD/prefix" "$@" \
    -DCMAKE_OSX_ARCHITECTURES="$arch" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
    -DOPENSSL_ROOT_DIR="$ssl" -DOPENSSL_USE_STATIC_LIBS=ON -DWITH_UNICODE_BUILTIN=ON \
    -DOPENSSL_INCLUDE_DIR="$ssl/include" -DOPENSSL_SSL_LIBRARY="$ssl/lib/libssl.a" -DOPENSSL_CRYPTO_LIBRARY="$ssl/lib/libcrypto.a" \
    -DWITH_CLIENT=OFF -DWITH_CLIENT_COMMON=ON -DWITH_SERVER=OFF -DWITH_SERVER_INTERFACE=OFF \
    -DWITH_SAMPLE=OFF -DWITH_CHANNELS=ON -DWITH_CLIENT_CHANNELS=ON -DWITH_FFMPEG=OFF -DWITH_X11=OFF -DWITH_WAYLAND=OFF \
    -DWITH_CUPS=OFF -DWITH_PCSC=OFF -DWITH_OPENH264=OFF -DWITH_KRB5=OFF -DWITH_FUSE=OFF \
    -DWITH_MANPAGES=OFF -DWITH_URIPARSER=OFF -DWITH_JPEG=OFF -DWITH_WEBVIEW=OFF \
    -DWITH_SWSCALE=OFF -DWITH_CAIRO=OFF -DWITH_AAD=OFF -DWITH_SMARTCARD_EMULATE=OFF \
    -DWITH_PKCS11=OFF -DWITH_LIBUSB=OFF -DWITH_FIDO2=OFF -DWITH_OPUS=OFF -DWITH_CCACHE=OFF \
    -DWITH_APPLE_VIDEOTOOLBOX=ON -DWITH_WINPR_TOOLS=OFF -DWITH_SMARTCARD_PCSC=OFF \
    -DWITH_MACAUDIO=ON -DWITH_CLIPRDR_FILE_APPLE=OFF -DWITH_JSON_DISABLED=ON
run_cmake --build build --target install -j 4
