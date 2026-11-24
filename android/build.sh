#!/bin/sh
# Builds the signed awak Android app on build-host (JDK 17, Android SDK and
# Gradle 8.7 in ~/opt; the release key in ~/.config/awak, made once by
# keytool, never in the repository).
#   android/build.sh            version from crates/awak/Cargo.toml
# Writes android/build-out/awak-<version>.apk and assetlinks.json (the key's
# fingerprint, for the server's /.well-known/assetlinks.json).
set -eu
cd "$(dirname "$0")"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' ../crates/awak/Cargo.toml | head -1)
export JAVA_HOME=$HOME/opt/jdk-17 ANDROID_HOME=$HOME/opt/android-sdk
export PATH=$JAVA_HOME/bin:$HOME/opt/gradle-8.7/bin:$PATH
export AWAK_KEYSTORE=$HOME/.config/awak/android-release.keystore
AWAK_KEYSTORE_PASSWORD=$(cat "$HOME/.config/awak/android-keystore-password")
export AWAK_KEYSTORE_PASSWORD AWAK_VERSION_NAME=$VERSION
gradle assembleRelease --no-daemon -q
apk=app/build/outputs/apk/release/app-release.apk
tools=$ANDROID_HOME/build-tools/$(ls "$ANDROID_HOME/build-tools" | sort -V | tail -1)
sha=$("$tools/apksigner" verify --print-certs "$apk" | sed -n 's/.*SHA-256 digest: //p' | head -1 | sed 's/../&:/g; s/:$//' | tr a-f A-F)
mkdir -p build-out
cp "$apk" "build-out/awak-$VERSION.apk"
printf '[{"relation": ["delegate_permission/common.handle_all_urls"], "target": {"namespace": "android_app", "package_name": "dev.ployin.awak", "sha256_cert_fingerprints": ["%s"]}}]\n' "$sha" > build-out/assetlinks.json
echo "android/build-out/awak-$VERSION.apk"
echo "key SHA-256: $sha"
