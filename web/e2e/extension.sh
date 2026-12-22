#!/bin/bash
# Runs e2e/extension.ts: a real `awak serve` (target/deploy/awak) on a
# throwaway data folder, and Chromium with the extension loaded.
set -e
cd "$(dirname "$0")/../.."
bin=${AWAK_BIN:-$PWD/target/deploy/awak}
# Short: the socket path must fit in SUN_LEN.
data=$(mktemp -d /tmp/awx.XXXX)
# The terminal host outlives awak by design: this run's own is ended too.
trap 'kill $pid 2>/dev/null; pkill -f -- "pty-host --dir $data" || true; rm -rf "$data"' EXIT
echo '{"background_browser":true,"review_inbox":true}' > "$data/settings.json"
AWAK_DATA=$data AWAK_EXT_PORT=3219 "$bin" serve --bind 127.0.0.1:3399 > "$data/serve.log" 2>&1 &
pid=$!
sleep 3
export AWAK_E2E_CHROME=${AWAK_E2E_CHROME:-$(ls -d "$HOME"/.cache/ms-playwright/chromium-*/chrome-linux64/chrome | sort -V | tail -1)}
cd web
bun e2e/extension.ts "$PWD/../crates/awak/extension" "$data" "$bin"
