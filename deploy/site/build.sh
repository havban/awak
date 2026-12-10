#!/bin/sh
# Builds the awak.sh site for a release and deploys it:
#   deploy/site/build.sh v0.2.4            (needs gh and the ployin CLI;
#                                          run inside the repository)
#   deploy/site/build.sh v0.2.4 --no-deploy
# Layout: index.html, install.sh, latest.json, icon.svg, img/,
#         v<version>/awak-<version>-{macos,linux-x86_64,linux-aarch64}, SHA256SUMS
# Binaries come from the GitHub release; a deploy replaces the whole site,
# so only the latest version is kept (the updater only needs that one).
set -eu
cd "$(dirname "$0")"
TAG=$1
VERSION=${TAG#v}
OUT=out
PLOYIN=${PLOYIN:-ployin}

rm -rf "$OUT"
mkdir -p "$OUT/v$VERSION" "$OUT/img"
gh release download "$TAG" --dir "$OUT/v$VERSION" --pattern 'awak-*'
# The Teams extension: also at a link that stays the same.
[ -f "$OUT/v$VERSION/awak-teams-extension.zip" ] && cp "$OUT/v$VERSION/awak-teams-extension.zip" "$OUT/"
(cd "$OUT/v$VERSION" && chmod +x awak-$VERSION-* && sha256sum awak-* > SHA256SUMS && cat SHA256SUMS)
cp install.sh icon.svg privacy.html robots.txt sitemap.xml llms.txt 7c51aed54104a3ef2b8d9e62c4ccf214.txt "$OUT/"
cp img/*.png "$OUT/img/"
# Docs pages (made by docs.py from docs/*.md), without their templates.
cp -r docs "$OUT/" && find "$OUT/docs" -name '*.template.html' -delete
sed "s/__VERSION__/$VERSION/g" index.html > "$OUT/index.html"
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
printf '{"version":"%s","url":"https://awak.sh/v%s"}\n' "$VERSION" "$VERSION" > "$OUT/latest.json"
echo "built $OUT for v$VERSION"
[ "${2:-}" = "--no-deploy" ] || "$PLOYIN" deploy "$OUT" --project awak
