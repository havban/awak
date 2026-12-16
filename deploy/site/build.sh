#!/bin/sh
# Builds the awak.sh site from the GitHub releases and deploys it:
#   deploy/site/build.sh                  the newest stable release, and the
#                                         newest beta if it is newer
#   deploy/site/build.sh v0.3.19          pins the stable version (the newest
#                                         beta still comes along if newer)
#   deploy/site/build.sh v0.4.0-beta.1    pins the beta (with the newest stable)
#   … --no-deploy                         builds out/ only
#   … --plan                              prints the versions and the two JSON
#                                         files, downloads and builds nothing
#   … --releases FILE                     reads "<tag> <true|false>" lines (true:
#                                         a prerelease) instead of asking gh
# Needs gh and the ployin CLI (logged in); run inside the repository.
# Layout: index.html, install.sh, latest.json, beta.json, icon.svg, img/,
#         v<stable>/awak-<stable>-{macos,linux-x86_64,linux-aarch64}, SHA256SUMS
#         (a beta's files stay on its GitHub release: beta.json points there)
# latest.json is the newest stable version: what existing users, older apps
# and install.sh read, so they never get a beta. beta.json is the newest
# prerelease when it is newer than that, else the same as latest.json (so
# beta users move on to the next stable release). A deploy replaces the whole
# site, so only these one or two versions are kept (the updater falls back
# to the GitHub release for older ones). See docs/releasing.md.
set -eu
HERE=$(pwd)
cd "$(dirname "$0")"
OUT=out
PLOYIN=${PLOYIN:-ployin}
TAG= DEPLOY=1 PLAN= RELEASES=
while [ $# -gt 0 ]; do
  case "$1" in
    --no-deploy) DEPLOY= ;;
    --plan) PLAN=1 ;;
    --releases) RELEASES=$(cd "$HERE" && realpath "$2"); shift ;;
    v*) TAG=$1 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

# newer A B: A is a later version than B, as semver orders them (and the
# updater, update.rs): 0.4.0-beta.1 < 0.4.0-beta.2 < 0.4.0 < 0.4.1.
newer() {
  awk -v a="${1#v}" -v b="${2#v}" '
    function id(x, y,  xn, yn) {
      xn = x ~ /^[0-9]+$/; yn = y ~ /^[0-9]+$/
      if (xn && yn) return (x + 0 > y + 0) - (x + 0 < y + 0)
      if (xn != yn) return xn ? -1 : 1
      return (x > y) - (x < y)
    }
    function cmp(a, b,  ac, ap, bc, bp, i, n, na, nb, x, y, c) {
      sub(/\+.*/, "", a); sub(/\+.*/, "", b)
      ac = a; ap = ""; if ((i = index(a, "-"))) { ac = substr(a, 1, i - 1); ap = substr(a, i + 1) }
      bc = b; bp = ""; if ((i = index(b, "-"))) { bc = substr(b, 1, i - 1); bp = substr(b, i + 1) }
      na = split(ac, x, "."); nb = split(bc, y, "."); n = na > nb ? na : nb
      for (i = 1; i <= n; i++) if (x[i] + 0 != y[i] + 0) return x[i] + 0 > y[i] + 0 ? 1 : -1
      if (ap == "" || bp == "") return (ap == "") - (bp == "")
      na = split(ap, x, "."); nb = split(bp, y, "."); n = na > nb ? na : nb
      for (i = 1; i <= n; i++) {
        if (i > na) return -1
        if (i > nb) return 1
        if ((c = id(x[i], y[i]))) return c
      }
      return 0
    }
    BEGIN { exit !(cmp(a, b) > 0) }'
}

# The releases, "<tag> <prerelease>" per line (drafts left out).
if [ -n "$RELEASES" ]; then
  list=$(cat "$RELEASES")
else
  list=$(gh release list --exclude-drafts --limit 100 --json tagName,isPrerelease -q '.[] | "\(.tagName) \(.isPrerelease)"')
fi
# The newest of the stable (false) or prerelease (true) tags.
newest() {
  best=
  for t in $(printf '%s\n' "$list" | awk -v p="$1" '$2 == p { print $1 }'); do
    if [ -z "$best" ] || newer "$t" "$best"; then best=$t; fi
  done
  printf '%s' "$best"
}
listed() { printf '%s\n' "$list" | awk -v t="$1" -v p="$2" '$1 == t && $2 == p { f = 1 } END { exit !f }'; }

case "$TAG" in
  "") STABLE=$(newest false) BETA=$(newest true) ;;
  *-*) listed "$TAG" true || { echo "$TAG is not a prerelease on GitHub" >&2; exit 1; }
       STABLE=$(newest false) BETA=$TAG ;;
  *) listed "$TAG" false || { echo "$TAG is not a (stable) release on GitHub" >&2; exit 1; }
     STABLE=$TAG BETA=$(newest true) ;;
esac
[ -n "$STABLE" ] || { echo "no stable release found" >&2; exit 1; }
VERSION=${STABLE#v}
# The beta only when it is newer than the stable release.
if [ -n "$BETA" ] && newer "$BETA" "$STABLE"; then BETA_VERSION=${BETA#v}; else BETA_VERSION=; fi

# The stable version's files are on the site; a beta's stay on its GitHub
# release (both would be too large for one site upload).
json() {
  case $1 in
    *-*) printf '{"version":"%s","url":"https://github.com/havban/awak/releases/download/v%s"}\n' "$1" "$1" ;;
    *) printf '{"version":"%s","url":"https://awak.sh/v%s"}\n' "$1" "$1" ;;
  esac
}
if [ -n "$PLAN" ]; then
  echo "stable: $VERSION"
  echo "beta: ${BETA_VERSION:-none newer}"
  printf 'latest.json: %s' "$(json "$VERSION")"
  echo
  printf 'beta.json: %s' "$(json "${BETA_VERSION:-$VERSION}")"
  echo
  exit 0
fi

rm -rf "$OUT"
mkdir -p "$OUT/img"
for v in $VERSION; do
  mkdir -p "$OUT/v$v"
  gh release download "v$v" --dir "$OUT/v$v" --pattern 'awak-*'
  (cd "$OUT/v$v" && chmod +x awak-$v-* && sha256sum awak-* > SHA256SUMS && cat SHA256SUMS)
done
# The Teams extension (the stable one): also at a link that stays the same.
[ -f "$OUT/v$VERSION/awak-teams-extension.zip" ] && cp "$OUT/v$VERSION/awak-teams-extension.zip" "$OUT/"
cp install.sh icon.svg privacy.html robots.txt sitemap.xml llms.txt 7c51aed54104a3ef2b8d9e62c4ccf214.txt "$OUT/"
cp img/*.png "$OUT/img/"
# Docs pages (made by docs.py from docs/*.md), without their templates.
cp -r docs "$OUT/" && find "$OUT/docs" -name '*.template.html' -delete
# The page offers the stable version; a newer beta gets one small link.
BETA_LINK=
[ -z "$BETA_VERSION" ] || BETA_LINK=" · Beta: <a href=\"https://github.com/havban/awak/releases/tag/v$BETA_VERSION\">$BETA_VERSION (what's new)</a>"
sed -e "s/__VERSION__/$VERSION/g" -e "s|__BETA__|$BETA_LINK|" index.html > "$OUT/index.html"
# Images are cached for hours: each link gets its content's hash, so a new
# screenshot loads at once and an unchanged one stays cached.
for f in img/*.png; do
  h=$(sha256sum "$f" | cut -c1-10)
  sed -i "s|/$f\"|/$f?h=$h\"|g" "$OUT/index.html"
done
# Page views, counted by GoatCounter (no cookies, no personal data): its
# script in every page's head.
GC='<script data-goatcounter="https://awak.goatcounter.com/count" async src="//gc.zgo.at/count.js"></script>'
find "$OUT" -name '*.html' | while read -r f; do
  grep -q 'data-goatcounter' "$f" || sed -i "s|</head>|$GC\n</head>|" "$f"
done
json "$VERSION" > "$OUT/latest.json"
json "${BETA_VERSION:-$VERSION}" > "$OUT/beta.json"
echo "built $OUT for v$VERSION${BETA_VERSION:+ and the beta v$BETA_VERSION}"
[ -z "$DEPLOY" ] || "$PLOYIN" deploy "$OUT" --project awak
