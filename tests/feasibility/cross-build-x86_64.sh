#!/bin/sh
set -eu

script_dir="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
exec "$script_dir/build-fixed-openssl.sh" x86_64-apple-darwin verify
