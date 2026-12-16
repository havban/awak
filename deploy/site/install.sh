#!/bin/sh
# Installs the latest awak: curl -fsSL https://awak.sh/install.sh | sh
# The newest beta instead (early versions, may have bugs):
#   curl -fsSL https://awak.sh/install.sh | sh -s -- --beta
# (only this install; the app's release channel stays as it is, Stable
# unless set in Settings or with `awak update --channel beta`).
# Downloads the binary for this machine, checks its SHA-256, then runs
# `awak install` (binary in ~/.local/bin, plus the app on macOS / a menu
# entry on Linux).
set -eu
SITE=https://awak.sh
feed=latest.json
for a in "$@"; do
  case "$a" in
    --beta) feed=beta.json ;;
    *) echo "unknown option: $a (the only one is --beta)" >&2; exit 2 ;;
  esac
done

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

# beta.json: the newest beta, or the stable version when none is newer; a
# site without it falls back to latest.json.
latest=$(curl -fsSL "$SITE/$feed?t=$(date +%s)" 2>/dev/null || curl -fsSL "$SITE/latest.json?t=$(date +%s)")
version=$(printf '%s' "$latest" | sed -n 's/.*"version"[^"]*"\([^"]*\)".*/\1/p')
[ -n "$version" ] || { echo "could not read the latest version" >&2; exit 1; }
name="awak-$version-$platform"
# Where its files are: the site for a stable version, GitHub for a beta.
url=$(printf '%s' "$latest" | sed -n 's/.*"url"[^"]*"\([^"]*\)".*/\1/p')
[ -n "$url" ] || url="$SITE/v$version"

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
echo "Downloading awak $version ($platform)…"
curl -fsSL "$url/$name" -o "$dir/awak"
curl -fsSL "$url/SHA256SUMS" -o "$dir/SHA256SUMS"
want=$(awk -v n="$name" '$2 == n { print $1 }' "$dir/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$dir/awak" | awk '{ print $1 }')
else
  got=$(shasum -a 256 "$dir/awak" | awk '{ print $1 }')
fi
[ -n "$want" ] && [ "$got" = "$want" ] || { echo "checksum mismatch for $name; not installed" >&2; exit 1; }
chmod +x "$dir/awak"
"$dir/awak" install

# tmux: for Remote Control (a chat or the Concierge from the Claude app on
# your phone) and terminal workspaces. With Homebrew it is installed here;
# otherwise this says how (nothing is run with sudo).
has_tmux() { command -v tmux >/dev/null 2>&1 || [ -x /opt/homebrew/bin/tmux ] || [ -x /usr/local/bin/tmux ]; }
if ! has_tmux; then
  brew=$(command -v brew 2>/dev/null || { [ -x /opt/homebrew/bin/brew ] && echo /opt/homebrew/bin/brew; } || { [ -x /usr/local/bin/brew ] && echo /usr/local/bin/brew; } || true)
  if [ -n "$brew" ]; then
    echo "Installing tmux (for Remote Control from your phone)…"
    "$brew" install tmux >/dev/null || echo "tmux was not installed; for Remote Control: brew install tmux" >&2
  else
    echo
    echo "Optional: tmux, for Remote Control (your chats from the Claude app on your phone)."
    case "$(uname -s)" in
      Darwin) echo "  Install Homebrew (https://brew.sh), then: brew install tmux" ;;
      *) echo "  sudo apt install tmux   (or your system's package manager)" ;;
    esac
  fi
fi
