#!/bin/sh
# Checks build.sh's choice of versions (latest.json, beta.json) against
# made-up release lists, with --plan: no gh, no downloads, no deploy.
#   deploy/site/test-build.sh
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
# expect <name> "<releases>" "<args>" <stable> <beta.json version>
expect() {
  printf '%s\n' "$2" > "$tmp/releases"
  # shellcheck disable=SC2086
  out=$(./build.sh --plan --releases "$tmp/releases" $3 2>&1) || out="failed: $out"
  want="stable: $4"
  got_beta=$(printf '%s\n' "$out" | sed -n 's/^beta.json: {"version":"\([^"]*\)".*/\1/p')
  if printf '%s\n' "$out" | grep -qx "$want" && [ "$got_beta" = "$5" ] && printf '%s\n' "$out" | grep -q "^latest.json: {\"version\":\"$4\","; then
    echo "ok   $1"
  else
    echo "FAIL $1"; printf '%s\n' "$out" | sed 's/^/     /'; fail=1
  fi
}
stable="v0.3.18 false
v0.3.17 false
v0.3.9 false"
expect "no prerelease: beta.json is the stable one" "$stable" "" 0.3.18 0.3.18
expect "the newest by version, not by list order" "v0.3.9 false
v0.3.18 false
v0.3.17 false" "" 0.3.18 0.3.18
beta="v0.4.0-beta.10 true
v0.4.0-beta.9 true
$stable"
expect "a newer beta: beta.json has it" "$beta" "" 0.3.18 0.4.0-beta.10
expect "a stable tag pins the stable version, the beta stays" "$beta" "v0.3.17" 0.3.17 0.4.0-beta.10
expect "a beta tag pins the beta" "$beta" "v0.4.0-beta.9" 0.3.18 0.4.0-beta.9
expect "the release out: beta users move to it" "v0.4.0 false
$beta" "" 0.4.0 0.4.0
expect "an older beta is not offered" "v0.4.1 false
v0.4.0 false
v0.4.0-beta.2 true" "v0.4.0-beta.2" 0.4.1 0.4.1
expect "a release before its beta" "v0.4.0 false
v0.4.0-rc.1 true
v0.4.0-beta.3 true" "" 0.4.0 0.4.0
printf 'v0.3.18 false\n' > "$tmp/releases"
if ./build.sh --plan --releases "$tmp/releases" v0.9.9 >/dev/null 2>&1; then echo "FAIL an unknown tag"; fail=1; else echo "ok   an unknown tag fails"; fi
if ./build.sh --plan --releases "$tmp/releases" v0.3.18-beta.1 >/dev/null 2>&1; then echo "FAIL an unknown beta"; fail=1; else echo "ok   an unknown beta fails"; fi
exit $fail
