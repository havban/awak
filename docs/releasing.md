# Releasing awak

Releases build on GitHub Actions (`.github/workflows/release.yml`) from an
annotated tag; the site, https://awak.sh, is deployed by hand afterwards
with `deploy/site/build.sh`. Before tagging, run `deploy/precheck.sh` (it
must pass).

## Branches

- `main` is the stable line: stable versions (`v0.3.20`) are tagged on it.
- `beta` is the next version: betas (`v0.4.0-beta.1`) are tagged on it.

A fix for both goes on `main` (and a stable patch release if it is urgent),
then `main` is merged into `beta`:

```
git switch main && git commit …          # the fix
git switch beta && git merge main        # beta gets it too
```

Deploy the site (`deploy/site/build.sh`) from a `main` checkout, also after
a beta: the page and `install.sh` must match the stable version.

A fix only the beta needs goes on `beta` alone. Never merge `beta` into
`main` except to promote it (below).

## A stable release

1. Bump `version` in `crates/awak/Cargo.toml` (e.g. `0.3.19`), commit.
2. Tag and push the tag; the message is the release notes:

   ```
   git tag -a v0.3.19 -m "awak 0.3.19

   - What changed, one line each."
   git push origin v0.3.19
   ```

3. When the release workflow has passed and published the release, deploy
   the site:

   ```
   deploy/site/build.sh
   ```

`latest.json` now names 0.3.19; running apps offer it within the hour.

## A beta

A beta is a version with a `-` part, like `0.4.0-beta.1`. It reaches only
people on the beta channel (Settings → General → Updates, or
`awak update --channel beta`) and those who ask for it once
(`awak update --beta`, `install.sh --beta`).

1. Set `version = "0.4.0-beta.1"` in `crates/awak/Cargo.toml`, commit.
2. Tag and push:

   ```
   git tag -a v0.4.0-beta.1 -m "awak 0.4.0-beta.1

   - What is new and worth trying."
   git push origin v0.4.0-beta.1
   ```

   The workflow publishes a GitHub **pre-release**, not marked Latest
   (`--prerelease --latest=false`), so the repository's latest release
   stays the stable one. Its files are `awak-0.4.0-beta.1-macos` and so on.
3. Deploy the site, with no argument:

   ```
   deploy/site/build.sh
   ```

   It finds the newest stable release and the newest pre-release, builds
   `v<stable>/` (the beta's files stay on its GitHub release: two versions'
   files are too large for one site upload), and writes `latest.json` (the
   stable one: existing users, older apps and `install.sh` read only that)
   and `beta.json` (the beta, pointing at its GitHub release). The page keeps offering the stable version, with
   a small "Beta: …" link.

The next beta is the same with `0.4.0-beta.2`. A stable fix meanwhile
(`v0.3.20`) is released as usual; `build.sh` keeps the beta beside it.

## Promoting a beta

Merge `beta` into `main` (`git switch main && git merge beta`), set
`version = "0.4.0"`, tag `v0.4.0` on `main`, push both, then run
`deploy/site/build.sh`. `beta` then starts the next version from `main`. Now both `latest.json`
and `beta.json` name 0.4.0 (a pre-release is only offered while it is newer
than the stable release), so beta users move to it as well.

## build.sh

- `deploy/site/build.sh`: the newest stable release, and the newest beta if
  newer. A tag pins one: `build.sh v0.3.19` (stable) or
  `build.sh v0.4.0-beta.1` (beta, with the newest stable).
- `--no-deploy` builds `deploy/site/out/` only; `--plan` prints the versions
  and the two JSON files without downloading anything.
- `--releases FILE` reads `<tag> <true|false>` lines (true: a pre-release)
  instead of asking gh; `deploy/site/test-build.sh` checks the choice of
  versions with it (precheck runs it).

Versions are ordered as semver, in `build.sh` and in the app
(`update::compare`): 0.4.0-beta.1 < 0.4.0-beta.2 < 0.4.0 < 0.4.1. Apps from
before the beta channel compare only the numbers, which is why betas are
never in `latest.json`.

## The website's pictures

`deploy/site/img/` holds pictures of the app with made-up data. After a visible
change, make them again:

- Desktop: `AWAK_SNAPSHOTS=<dir> AWAK_CODEX_SNAPSHOTS=<dir>/codex cargo test
  --profile deploy -p awak -- gui::tests::snapshots`, then the same with
  `panel_snapshots codex_snapshots` (the first one empties `<dir>`).
- Phone: `bun deploy/site/phone-shots.ts <awak binary> <dir>`.

Save them with 256 colours (Pillow's `quantize`) and the sizes in `index.html`.
Leave out the "Agents compared" sample: its numbers are made up.
