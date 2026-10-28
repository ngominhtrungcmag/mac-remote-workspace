#!/bin/sh
set -eu

if [ "$#" -eq 0 ]; then
    printf 'usage: %s command ...\n' "$0" >&2
    exit 2
fi

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
host_target="$(rustc -vV | sed -n 's/^host: //p')"
target="$host_target"
if [ "${MRW_FIXED_OPENSSL_READY:-}" = 1 ]; then
    target="${MRW_OPENSSL_TARGET:-$host_target}"
fi
openssl_dir="$repo_root/target/openssl-source-3.5.9/$target/prefix"
metadata="$openssl_dir/mrw-openssl-source.txt"
metadata_value() {
    sed -n "s/^$1=//p" "$metadata" | sed -n '1p'
}
ready=0
if [ "${MRW_FIXED_OPENSSL_READY:-}" = 1 ] \
    && [ "${MRW_OPENSSL_TARGET:-}" = "$target" ] \
    && [ "${OPENSSL_DIR:-}" = "$openssl_dir" ] \
    && [ "${OPENSSL_STATIC:-}" = 1 ] \
    && [ "${CARGO_TARGET_DIR:-}" = "$repo_root/target/openssl-cargo-$target" ] \
    && [ -s "$openssl_dir/lib/libssl.a" ] \
    && [ -s "$openssl_dir/lib/libcrypto.a" ] \
    && grep -Fq 'OPENSSL_VERSION_TEXT "OpenSSL 3.5.9 ' "$openssl_dir/include/openssl/opensslv.h" \
    && grep -Fq 'version=3.5.9' "$metadata" \
    && grep -Fq "target=$target" "$metadata" \
    && grep -Fq 'sha256=603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a' "$metadata" \
    && grep -Fxq 'cpath=' "$metadata" \
    && grep -Fxq 'c_include_path=' "$metadata" \
    && grep -Fxq 'cplus_include_path=' "$metadata" \
    && grep -Fxq 'objc_include_path=' "$metadata" \
    && grep -Fxq 'objcplus_include_path=' "$metadata" \
    && grep -Fxq 'library_path=' "$metadata" \
    && [ "${CC:-}" = "$(metadata_value cc)" ] \
    && [ "${AR:-}" = "$(metadata_value ar)" ] \
    && [ "${RANLIB:-}" = "$(metadata_value ranlib)" ] \
    && [ "${PERL:-}" = "$(metadata_value perl)" ] \
    && [ "${HASHBANGPERL:-}" = "$(metadata_value hashbangperl)" ] \
    && [ "${CROSS_COMPILE:-}" = "$(metadata_value cross_compile)" ] \
    && [ "${CFLAGS:-}" = "$(metadata_value cflags)" ] \
    && [ "${CXXFLAGS:-}" = "$(metadata_value cxxflags)" ] \
    && [ "${CPPFLAGS:-}" = "$(metadata_value cppflags)" ] \
    && [ "${LDFLAGS:-}" = "$(metadata_value ldflags)" ] \
    && [ "${LDLIBS:-}" = "$(metadata_value ldlibs)" ] \
    && [ "${RCFLAGS:-}" = "$(metadata_value rcflags)" ]; then
    ready=1
    target_env_prefix="$(printf '%s' "$target" | tr '[:lower:]' '[:upper:]' | tr '-' '_')"
    for name in OPENSSL_DIR OPENSSL_LIB_DIR OPENSSL_INCLUDE_DIR OPENSSL_LIBS OPENSSL_STATIC OPENSSL_NO_VENDOR OPENSSL_CONFIG_DIR; do
        for candidate in "${target_env_prefix}_$name" "${name}_${target}" "${name}_${target_env_prefix}"; do
            if [ -n "$(printenv "$candidate" 2>/dev/null || true)" ]; then
                ready=0
                break 2
            fi
        done
        if [ "$name" != OPENSSL_DIR ] && [ "$name" != OPENSSL_STATIC ] \
            && [ -n "$(printenv "$name" 2>/dev/null || true)" ]; then
            ready=0
            break
        fi
    done
    for name in CXX CPP LD AS KERNEL_BITS NM LIBRARY_PATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH CPATH OBJC_INCLUDE_PATH OBJCPLUS_INCLUDE_PATH \
        ARFLAGS ASFLAGS CPPDEFINES CPPINCLUDES MT MTFLAGS OBJCOPY RC RM WINDRES \
        OPENSSL_LOCAL_CONFIG_DIR BUILDFILE CONFIGURE_CHECKER_WARN \
        __CNF_CPPDEFINES __CNF_CPPINCLUDES __CNF_CPPFLAGS __CNF_CFLAGS __CNF_CXXFLAGS \
        __CNF_LDFLAGS __CNF_LDLIBS PERL5LIB PERL5OPT PERLLIB CONFIGURE_DEBUG_BUILDINFO \
        CONFIGURE_DEBUG_VARIABLE_EXPAND CONFIGURE_DEBUG_TOKENIZE CONFIGURE_EXTRA_CHECKS \
        CONFIGURE_INSIST BUILDFILE_DEBUG_DEPENDS BUILDFILE_DEBUG_RULES MAKEFLAGS MFLAGS; do
        for candidate in "$name" "${target_env_prefix}_$name" "${name}_${target}" "${name}_${target_env_prefix}"; do
            if [ -n "$(printenv "$candidate" 2>/dev/null || true)" ]; then
                ready=0
                break 2
            fi
        done
    done
fi
if [ "$ready" = 1 ] && [ "${MRW_FIXED_OPENSSL_READY:-}" = 1 ]; then
    exec "$@"
fi

exec "$repo_root/scripts/build-fixed-openssl.sh" "$target" exec "$@"
