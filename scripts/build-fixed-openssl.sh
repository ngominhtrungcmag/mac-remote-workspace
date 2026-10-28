#!/bin/bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
mode="${2:-bundle}"
case "$target" in
    aarch64-apple-darwin) openssl_target=darwin64-arm64-cc ;;
    x86_64-apple-darwin) openssl_target=darwin64-x86_64-cc ;;
    *)
        printf 'usage: %s [aarch64-apple-darwin|x86_64-apple-darwin]\n' "$0" >&2
        exit 2
        ;;
esac
if [[ "$mode" != "bundle" && "$mode" != "verify" && "$mode" != "exec" ]]; then
    printf 'usage: %s [target] [bundle|verify|exec command ...]\n' "$0" >&2
    exit 2
fi
if [[ "$mode" == "exec" && $# -lt 3 ]]; then
    printf 'usage: %s [target] exec command ...\n' "$0" >&2
    exit 2
fi

target_env_prefix="$(printf '%s' "$target" | tr '[:lower:]' '[:upper:]' | tr '-' '_')"
configure_env=(
    AR ARFLAGS AS ASFLAGS C_INCLUDE_PATH CPLUS_INCLUDE_PATH CC CFLAGS CPP CPPFLAGS CPPDEFINES CPPINCLUDES CPATH
    CROSS_COMPILE CXX CXXFLAGS HASHBANGPERL LD LDLIBS LDFLAGS MT MTFLAGS
    KERNEL_BITS LIBRARY_PATH NM OBJC_INCLUDE_PATH OBJCPLUS_INCLUDE_PATH OBJCOPY OPENSSL_LOCAL_CONFIG_DIR PERL PERL5LIB PERL5OPT PERLLIB RANLIB RC RCFLAGS RM WINDRES
    BUILDFILE CONFIGURE_CHECKER_WARN
    __CNF_CPPDEFINES __CNF_CPPINCLUDES __CNF_CPPFLAGS __CNF_CFLAGS
    __CNF_CXXFLAGS __CNF_LDFLAGS __CNF_LDLIBS
    CONFIGURE_DEBUG_BUILDINFO CONFIGURE_DEBUG_VARIABLE_EXPAND CONFIGURE_DEBUG_TOKENIZE
    CONFIGURE_EXTRA_CHECKS CONFIGURE_INSIST
    BUILDFILE_DEBUG_DEPENDS BUILDFILE_DEBUG_RULES MAKEFLAGS MFLAGS
)
openssl_env=(OPENSSL_DIR OPENSSL_LIB_DIR OPENSSL_INCLUDE_DIR OPENSSL_LIBS OPENSSL_STATIC OPENSSL_NO_VENDOR OPENSSL_CONFIG_DIR)
scoped_env_args=()
for name in "${configure_env[@]}"; do
    for candidate in "$name" "${target_env_prefix}_$name" "${name}_${target}" "${name}_${target_env_prefix}"; do
        if [[ -n "$(printenv "$candidate" 2>/dev/null || true)" ]]; then
            printf 'refusing non-empty build override %s; unset it before building\n' "$candidate" >&2
            exit 2
        fi
        if [[ "$candidate" != "$name" ]]; then
            scoped_env_args+=( -u "$candidate" )
        fi
    done
done
for name in "${openssl_env[@]}"; do
    for candidate in "${target_env_prefix}_$name" "${name}_${target}" "${name}_${target_env_prefix}"; do
        scoped_env_args+=( -u "$candidate" )
    done
done

openssl_version=3.5.9
openssl_sha256=603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a
work_root="$repo_root/target/openssl-source-$openssl_version"
archive="$work_root/openssl-$openssl_version.tar.gz"
build_root="$work_root/$target"
source_dir="$build_root/source"
install_dir="$build_root/prefix"
cargo_target_dir="$repo_root/target/openssl-cargo-$target"
temp_archive=''
temp_metadata=''
caller_dir="$PWD"

cleanup() {
    if [[ -n "$temp_archive" ]]; then
        rm -f -- "$temp_archive"
    fi
    if [[ -n "$temp_metadata" ]]; then
        rm -f -- "$temp_metadata"
    fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$work_root"
for name in "${configure_env[@]}"; do
    unset "$name"
done
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
export CC="$(xcrun --sdk macosx --find clang)"
export AR="$(xcrun --sdk macosx --find ar)"
export RANLIB="$(xcrun --sdk macosx --find ranlib)"
make_path="$(xcrun --find make)"
perl_path="$(command -v perl)"
export PERL="$perl_path"
export HASHBANGPERL="$PERL"
export CROSS_COMPILE=''
export CFLAGS=''
export CXXFLAGS=''
export CPPFLAGS=''
export LDFLAGS=''
export LDLIBS=''
export RCFLAGS=''
export MACOSX_DEPLOYMENT_TARGET=13.0

# openssl-sys gives target-scoped variables precedence over the generic values.
for name in "${openssl_env[@]}"; do
    unset "$name" "${target_env_prefix}_$name"
done

sdk_version="$(xcrun --sdk macosx --show-sdk-version)"
clang_version="$("$CC" --version | sed -n '1p')"
make_version="$("$make_path" --version | sed -n '1p')"
perl_version="$("$PERL" -e 'print "$^V\n"')"
rustc_version="$(rustc --version)"
cargo_version="$(cargo --version)"
expected_metadata() {
    cat <<EOF_META
version=$openssl_version
sha256=$openssl_sha256
source=https://github.com/openssl/openssl/releases/download/openssl-$openssl_version/openssl-$openssl_version.tar.gz
license=Apache-2.0
target=$target
configure=$openssl_target,no-shared,no-module,no-tests,no-comp,no-zlib,no-zlib-dynamic
macos_deployment_target=13.0
macos_sdk_path=$SDKROOT
macos_sdk_version=$sdk_version
cc=$CC
clang_version=$clang_version
ar=$AR
ranlib=$RANLIB
make=$make_path
make_version=$make_version
perl=$PERL
hashbangperl=$HASHBANGPERL
perl_version=$perl_version
perl5lib=<unset>
perl5opt=<unset>
perllib=<unset>
kernel_bits=<unset>
nm=<unset>
openssl_local_config_dir=<unset>
buildfile=<unset>
configure_checker_warn=<unset>
cxx=
cpp=
ld=
as=
arflags=<configure-default>
asflags=<configure-default>
cppdefines=
cppincludes=
cross_compile=
cflags=
cxxflags=
cppflags=
ldflags=
ldlibs=
rcflags=
cpath=
c_include_path=
cplus_include_path=
objc_include_path=
objcplus_include_path=
library_path=
rm=<unset>
mt=
mtflags=<configure-default>
objcopy=
rc=
windres=
cnf_cppdefines=
cnf_cppincludes=
cnf_cppflags=
cnf_cflags=
cnf_cxxflags=
cnf_ldflags=
cnf_ldlibs=
configure_debug_buildinfo=<unset>
configure_debug_variable_expand=<unset>
configure_debug_tokenize=<unset>
configure_extra_checks=<unset>
configure_insist=<unset>
buildfile_debug_depends=<unset>
buildfile_debug_rules=<unset>
makeflags=<unset>
mflags=<unset>
rustc_version=$rustc_version
cargo_version=$cargo_version
EOF_META
}
temp_metadata="$(mktemp "$work_root/metadata-$target.XXXXXX")"
expected_metadata > "$temp_metadata"
metadata_file="$install_dir/mrw-openssl-source.txt"
prefix_valid() {
    [[ -s "$install_dir/lib/libssl.a" && -s "$install_dir/lib/libcrypto.a" ]] && \
        grep -Fq 'OPENSSL_VERSION_TEXT "OpenSSL 3.5.9 ' "$install_dir/include/openssl/opensslv.h" && \
        cmp -s "$temp_metadata" "$metadata_file"
}
cache_reused=0
if [[ "$mode" == "exec" ]] && prefix_valid; then
    cache_reused=1
    printf 'Reusing OpenSSL %s prefix for %s\n' "$openssl_version" "$target"
else
    if [[ -f "$archive" ]] && ! printf '%s  %s\n' "$openssl_sha256" "$archive" | shasum -a 256 -c - >/dev/null; then
        rm -f -- "$archive"
    fi
    if [[ ! -f "$archive" ]]; then
        temp_archive="$(mktemp "$work_root/openssl-$openssl_version.XXXXXX")"
        curl --silent --show-error --fail --location \
            "https://github.com/openssl/openssl/releases/download/openssl-$openssl_version/openssl-$openssl_version.tar.gz" \
            -o "$temp_archive"
        printf '%s  %s\n' "$openssl_sha256" "$temp_archive" | shasum -a 256 -c -
        mv -- "$temp_archive" "$archive"
        temp_archive=''
    fi
    printf '%s  %s\n' "$openssl_sha256" "$archive" | shasum -a 256 -c -

    printf 'Building OpenSSL %s for %s\n' "$openssl_version" "$target"
    rm -rf -- "$build_root"
    mkdir -p "$source_dir"
    tar -xzf "$archive" --strip-components=1 -C "$source_dir"
    (
        cd "$source_dir"
        env "${scoped_env_args[@]}" "$PERL" ./Configure "$openssl_target" no-shared no-module no-tests no-comp no-zlib no-zlib-dynamic \
            --libdir=lib --prefix="$install_dir" --openssldir=/usr/local/ssl
        if ! env "${scoped_env_args[@]}" "$make_path" -j"$(/usr/sbin/sysctl -n hw.ncpu)" build_libs > "$build_root/build.log" 2>&1; then
            tail -80 "$build_root/build.log" >&2
            exit 1
        fi
        if ! env "${scoped_env_args[@]}" "$make_path" install_dev >> "$build_root/build.log" 2>&1; then
            tail -80 "$build_root/build.log" >&2
            exit 1
        fi
    )
    cp "$temp_metadata" "$metadata_file"
fi

export OPENSSL_DIR="$install_dir"
export OPENSSL_STATIC=1
export CARGO_TARGET_DIR="$cargo_target_dir"
export CARGO_BUILD_JOBS="$(/usr/sbin/sysctl -n hw.ncpu)"
export MRW_OPENSSL_TARGET="$target"
export MRW_FIXED_OPENSSL_READY=1

if [[ "$mode" == "exec" ]]; then
    if [[ "$cache_reused" == "0" ]]; then
        for manifest in "$repo_root/apps/desktop/src-tauri/Cargo.toml" "$repo_root/tests/feasibility/Cargo.toml"; do
            env "${scoped_env_args[@]}" cargo clean --manifest-path "$manifest" --target "$target" -p openssl-sys >/dev/null
        done
    fi
    cd "$caller_dir"
    shift 2
    exec env "${scoped_env_args[@]}" "$@"
fi

assert_openssl_search() {
    local log="$1"
    if ! grep -Fq "cargo:rustc-link-search=native=$install_dir/lib" "$log" || \
        ! grep -Fq "cargo:include=$install_dir/include" "$log"; then
        printf 'openssl-sys did not report the pinned prefix in %s\n' "$log" >&2
        tail -80 "$log" >&2
        exit 1
    fi
}
run_cargo() {
    local log="$1"
    shift
    if ! env "${scoped_env_args[@]}" "$@" > "$log" 2>&1; then
        tail -100 "$log" >&2
        exit 1
    fi
    assert_openssl_search "$log"
}

cd "$repo_root"
if [[ "$mode" == "verify" ]]; then
    printf 'Checking locked harness and app OpenSSL selection\n'
    for crate in tests/feasibility apps/desktop/src-tauri; do
        manifest="$repo_root/$crate/Cargo.toml"
        log="$build_root/$(basename "$crate")-openssl-test.log"
        env "${scoped_env_args[@]}" cargo clean --manifest-path "$manifest" --target "$target" -p openssl-sys
        if [[ "$target" == "$(rustc -vV | sed -n 's/^host: //p')" ]]; then
            run_cargo "$log" cargo test -vv --manifest-path "$manifest" --locked --target "$target" \
                --features fixed-openssl-source --test openssl_source -- --nocapture
        else
            run_cargo "$log" cargo test -vv --manifest-path "$manifest" --locked --target "$target" \
                --features fixed-openssl-source --no-run
        fi
    done
    if [[ "$target" == "$(rustc -vV | sed -n 's/^host: //p')" ]]; then
        printf 'Running disposable loopback SSH/SFTP fixture\n'
        env "${scoped_env_args[@]}" tests/integration/ssh-sftp/run-local.sh
    fi
fi

printf 'Building pinned OpenSSL and Tauri app for %s\n' "$target"
app_manifest="$repo_root/apps/desktop/src-tauri/Cargo.toml"
app_log="$build_root/app-release-build.log"
env "${scoped_env_args[@]}" cargo clean --manifest-path "$app_manifest" --target "$target" -p openssl-sys
run_cargo "$app_log" cargo build -vv --manifest-path "$app_manifest" --locked --target "$target" --release
printf 'Building Tauri app bundle for %s\n' "$target"
env "${scoped_env_args[@]}" pnpm tauri build --target "$target" --bundles app
bundle="$CARGO_TARGET_DIR/$target/release/bundle/macos/Mac Remote Workspace.app"
if [[ ! -d "$bundle" ]]; then
    printf 'Tauri app bundle not found: %s\n' "$bundle" >&2
    exit 1
fi
app_binary="$(find "$bundle/Contents/MacOS" -maxdepth 1 -type f -print -quit)"
if [[ -z "$app_binary" ]]; then
    printf 'Tauri app executable not found in %s\n' "$bundle/Contents/MacOS" >&2
    exit 1
fi

expected_arch=arm64
[[ "$target" == "x86_64-apple-darwin" ]] && expected_arch=x86_64
if ! lipo -archs "$app_binary" | grep -qw "$expected_arch"; then
    printf 'unexpected app architecture for %s: ' "$target" >&2
    lipo -archs "$app_binary" >&2
    exit 1
fi
macho_count=0
while IFS= read -r -d '' binary; do
    if file "$binary" | grep -q 'Mach-O'; then
        macho_count=$((macho_count + 1))
        if otool -L "$binary" | sed '1d' | grep -Eiq 'lib(ssl|crypto)([.]|/)|openssl[.]framework|/opt/homebrew/|/usr/local/opt/openssl'; then
            printf 'unexpected OpenSSL/Homebrew dynamic dependency in %s\n' "$binary" >&2
            otool -L "$binary" >&2
            exit 1
        fi
    fi
done < <(find "$bundle" -type f -print0)
if [[ "$macho_count" -eq 0 ]]; then
    printf 'no Mach-O files found in %s\n' "$bundle" >&2
    exit 1
fi
for notice in THIRD-PARTY-NOTICES.txt OpenSSL-LICENSE.txt; do
    [[ -f "$bundle/Contents/Resources/resources/$notice" ]] || {
        printf 'third-party notice missing from app bundle: %s\n' "$notice" >&2
        exit 1
    }
done
printf 'Verified %s (%s): %s Mach-O files; static OpenSSL %s; source SHA-256 %s\n' \
    "$bundle" "$expected_arch" "$macho_count" "$openssl_version" "$openssl_sha256"
otool -L "$app_binary"
lipo -info "$app_binary"
