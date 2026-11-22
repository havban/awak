# Notes for agents (awak)

The server (`awak serve`) and the Linux builds are built locally: `deploy/build-host/deploy.sh` builds and restarts the server on build-host. The macOS desktop build needs the user's Mac, or GitHub Actions only when the Mac is offline.

## Where to build (the user's rule, 2026-11-22)

Build on our own machines. Use GitHub Actions only for what cannot be built on them.

- **Linux binaries:** build locally. x86_64 natively on **build-host** (`havban@build-host`, Ubuntu, 16 GB). aarch64 natively on the Orange Pi build board, or cross-compiled with `cargo zigbuild`. Static musl builds with `cargo zigbuild --target x86_64-unknown-linux-musl`.
- **Android apps:** build on **build-host**. It has JDK 17, the Android SDK (platform 34, build-tools 34) and Gradle 8.7 in `~/opt`, plus the tilupina release key in `~/.config/tilupina`. The Orange Pi cannot run Google's `aapt2`. For tilupina, run `deploy/android-build.sh <version-code>`, then `deploy/ns1/publish-apk.sh --file <apk>`. Emulator tests need `havban` in build-host's `kvm` group (needs sudo), so until then they run only in CI.
- **macOS apps that use Apple frameworks** (AppKit, Metal, …, such as the awak desktop app) **cannot be built on Linux**: the frameworks come only with Xcode, and Apple's license limits them to Apple hardware. Build them on the user's Mac (`dev` on Tailscale) when it is online. Otherwise, and only then, use GitHub Actions (macOS runner). Pure-Rust command-line tools without Apple frameworks (such as the ployin CLI) can be cross-compiled for macOS locally with `cargo zigbuild`.
- **Windows command-line tools:** cross-compile locally (`cargo zigbuild --target x86_64-pc-windows-gnu`).
- **GitHub Actions is paused** in the private repos (out of credit since 2026-11-22). Do not trigger or re-enable workflows until the user says the credit is back.
- **Build caches:** keep large `target/` caches off the Orange Pi's small disk. Use `buildcache stash|restore <dir>` there; the caches live on build-host under `~/shared/build-cache/`.
