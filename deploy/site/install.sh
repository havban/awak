#!/bin/sh
# Installs the latest awak: curl -fsSL https://awak.ployin.dev/install.sh | sh
# Downloads the binary for this machine, checks its SHA-256, then runs
# `awak install` (binary in ~/.local/bin, plus the app on macOS / a menu
# entry on Linux).
set -eu
SITE=https://awak.ployin.dev

case "$(uname -s)" in
  Darwin)
    case "$(uname -m)" in
      arm64) platform=macos ;;
      *) echo "Prebuilt awak is for Apple Silicon Macs. On an Intel Mac, build it from source:" >&2
         echo "  git clone <the awak repository> && cd awak && cargo build --release && ./target/release/awak install" >&2
         exit 1 ;;
    esac ;;
  Linux)
    case "$(uname -m)" in
      x86_64 | amd64) platform=linux-x86_64 ;;
      aarch64 | arm64) platform=linux-aarch64 ;;
      *) echo "awak has no build for $(uname -m)" >&2; exit 1 ;;
    esac ;;
  *) echo "awak runs on macOS and Linux" >&2; exit 1 ;;
esac

latest=$(curl -fsSL "$SITE/latest.json?t=$(date +%s)")
version=$(printf '%s' "$latest" | sed -n 's/.*"version"[^"]*"\([^"]*\)".*/\1/p')
[ -n "$version" ] || { echo "could not read the latest version" >&2; exit 1; }
name="awak-$version-$platform"

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
echo "Downloading awak $version ($platform)…"
curl -fsSL "$SITE/v$version/$name" -o "$dir/awak"
curl -fsSL "$SITE/v$version/SHA256SUMS" -o "$dir/SHA256SUMS"
want=$(awk -v n="$name" '$2 == n { print $1 }' "$dir/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$dir/awak" | awk '{ print $1 }')
else
  got=$(shasum -a 256 "$dir/awak" | awk '{ print $1 }')
fi
[ -n "$want" ] && [ "$got" = "$want" ] || { echo "checksum mismatch for $name; not installed" >&2; exit 1; }
chmod +x "$dir/awak"
"$dir/awak" install
