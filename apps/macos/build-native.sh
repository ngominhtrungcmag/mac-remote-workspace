#!/bin/sh
set -eu

sdk_path=$(xcrun --sdk macosx --show-sdk-path)
sdk_version=$(xcrun --sdk macosx --show-sdk-version)
package_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

swift build --package-path "$package_dir" --sdk "$sdk_path" \
  -Xlinker -platform_version -Xlinker macos -Xlinker 14.0 -Xlinker "$sdk_version" "$@"
