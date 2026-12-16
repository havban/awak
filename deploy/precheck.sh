#!/usr/bin/env bash
# The release's checks, run here before a tag, so a release does not fail
# on GitHub for something a local run would have caught: the web app
# (svelte-check, build), the site build's choice of versions, clippy, the
# Rust tests, the browser tests and Semgrep with the rules CI uses (read
# from security.yml). CodeQL runs on GitHub only. Needs cargo, bun and
# semgrep (uv tool install semgrep).
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$HOME/.bun/bin:$HOME/.local/bin:$PATH"
step() { printf '\n== %s\n' "$1"; }

step "site build: which versions latest.json and beta.json name"
deploy/site/test-build.sh
step "web app"
(cd web && bun run check && bun run build)
step "clippy"
cargo clippy --profile deploy -p awak --all-targets -- -D warnings
step "tests"
cargo test --profile deploy -p awak
step "browser tests"
cargo build --profile deploy -p awak
(cd web && bun run e2e)
step "semgrep (security.yml's rules)"
# The scan's arguments as security.yml has them: from "semgrep scan" to the line ".".
args=$(sed -n '/semgrep scan/,/^ *\.$/p' .github/workflows/security.yml | sed 's/^ *semgrep scan//' | tr '\n' ' ')
# shellcheck disable=SC2086
semgrep scan $args
step "all passed"
