#!/usr/bin/env bash
# Puts one ready-to-run binary per platform in dist/:
#   awak-<version>-macos            universal (Apple Silicon + Intel)
#   awak-<version>-linux-<arch>
# Usage: package.sh macos | package.sh linux <rust-target>
set -euo pipefail
version=$(grep -m1 '^version' crates/awak/Cargo.toml | cut -d'"' -f2)
rm -rf dist && mkdir -p dist
case "$1" in
macos)
  lipo -create -output "dist/awak-$version-macos" \
    target/aarch64-apple-darwin/release/awak \
    target/x86_64-apple-darwin/release/awak
  # Ad-hoc signature (Apple Silicon refuses unsigned code); not notarized.
  codesign --force --sign - "dist/awak-$version-macos"
  lipo -info "dist/awak-$version-macos"
  ;;
linux)
  arch=${2%%-*}
  cp "target/$2/release/awak" "dist/awak-$version-linux-$arch"
  ;;
esac
ls -la dist
