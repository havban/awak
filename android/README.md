# awak for Android

A Trusted Web Activity: the web app (`awak serve`) full screen in Chrome's
engine, with its own icon. Every web feature works as on the web, sign-in
and web push included (Chrome shows awak's notifications as this app's).

Build it on a Linux machine (JDK 17, Android SDK 34 and Gradle 8.7 in `~/opt`):

```sh
android/build.sh        # → android/build-out/awak-<version>.apk and assetlinks.json
```

The release key is `~/.config/awak/android-release.keystore` (its password
next to it), made once with keytool; it is not in the repository. A new key
means a new app for Android: keep it.

The server must say the app is its own, or Chrome shows an address bar.
Copy both files into the server's data folder:

```sh
cp android/build-out/assetlinks.json ~/.local/share/awak/android/
cp android/build-out/awak-<version>.apk ~/.local/share/awak/android/awak.apk
```

`awak serve` then serves `/.well-known/assetlinks.json` and the app at
`/download/awak.apk` (both public: nothing secret in either). Another
server: `AWAK_HOST=awak.example.com android/build.sh`.
