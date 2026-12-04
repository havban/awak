# Notes for agents (awak)

- **Build:** `cd web && bun install && bun run build` (the web app is embedded in the binary), then
  `cargo build --release -p awak`. The server only (no window): `cargo build --release -p awak --no-default-features`.
- **Tests:** `cargo test --profile deploy`, then the browser checks: `cd web && bun run e2e` (the web app against a
  real `awak serve`) and `bun run e2e:ext` (the Teams extension against a fake Teams). Run all three before a release.
- **macOS** builds need a Mac (AppKit, Metal); `.github/workflows/mac.yml` builds the app on a macOS runner.
  Linux aarch64 cross-compiles with `cargo zigbuild --target aarch64-unknown-linux-gnu`.
- **Keep it company-agnostic:** no real people, companies, repositories, ticket keys, hosts or addresses in code,
  tests, docs or prompts. Use acme / PROJ / example.com and made-up names.
