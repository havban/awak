# Notes for agents (awak)

- **Build:** `cd web && bun install && bun run build` (the web app is embedded in the binary), then
  `cargo build --release -p awak`. The server only (no window): `cargo build --release -p awak --no-default-features`.
- **Tests:** `cargo test --profile deploy`, then the browser checks: `cd web && bun run e2e` (the web app against a
  real `awak serve`) and `bun run e2e:ext` (the Teams extension against a fake Teams). Run all three before a release.
- **Releases** build on GitHub Actions (`.github/workflows/release.yml`, free for this public repository): an
  annotated tag `git tag -a v0.2.56 -m "<notes>"` pushed builds macOS, Linux x86_64 and ARM64 with build
  provenance and publishes the release; then deploy the site with `deploy/site/build.sh` (no argument: the
  newest stable release and the newest beta). Betas (`v0.4.0-beta.1`) are prereleases: see docs/releasing.md.
- **Keep it company-agnostic:** no real people, companies, repositories, ticket keys, hosts or addresses in code,
  tests, docs or prompts. Use acme / PROJ / example.com and made-up names.
