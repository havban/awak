<p align="center">
  <img src="assets/icon.svg" width="112" alt="awak">
</p>

<h1 align="center">awak</h1>

<p align="center">
  <a href="https://github.com/havban/awak/actions/workflows/release.yml"><img alt="Build" src="https://github.com/havban/awak/actions/workflows/release.yml/badge.svg"></a>
  <a href="https://github.com/havban/awak/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/havban/awak"></a>
  <a href="https://github.com/havban/awak/attestations"><img alt="SLSA Build Level 2: signed build provenance" src="https://img.shields.io/badge/SLSA-Build%20L2-4c1"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0-or-later" src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue"></a>
</p>

A native desktop app (macOS and Linux, pure Rust with
[iced](https://iced.rs)) for running a crew of Claude Code, Codex and Antigravity
agents: hire crew members, give them jobs, and let awak review pull requests and answer Slack
and Teams for you. Ideas taken from cmux (sidebar with status, notification
rings, a CLI that every agent can use to drive the others) and Hermes Agent
(scheduled prompts).

**The name.** *Awak* is Indonesian for crew, as in *awak kapal*, a ship's
crew: the people who run the ship together. awak is where your crew of
agents works.

**Builds you can check.** Every release binary is built by GitHub Actions
from its tagged commit, in public, and carries a signed build provenance
(SLSA Build Level 2, signed through Sigstore): proof of the workflow, the
commit and the binary's hash. Check one with
`gh attestation verify awak-<version>-<platform> --repo havban/awak`, or see
them all on the [attestations page](https://github.com/havban/awak/attestations).
More in [Checking a download](#checking-a-download). Before a release is
built, every check must pass: clippy (warnings fail), the Rust tests, the
browser tests, cargo-deny, bun audit, Trivy, Gitleaks, Semgrep and CodeQL
(`.github/workflows/security.yml`, also weekly).

**Multiple Claude accounts, out of the box.** Sign in to several Claude
accounts at once (Pro or Max logins, each with its own `CLAUDE_CONFIG_DIR`)
and give each chat or crew job one: an account switcher on every chat, each
account's 5-hour and weekly usage in the sidebar, a 5-hour cap and a week cap
per account, and chats that move to the account with the most plan left when
one hits its usage limit, conversation and all. See
[docs/multiple-accounts.md](docs/multiple-accounts.md) or
[awak.sh/docs/accounts](https://awak.sh/docs/accounts/).

**Claude Code, Codex and Antigravity.** A chat runs on Claude Code, on OpenAI's
Codex or on Google's Antigravity, whichever account it is on: add Codex accounts (ChatGPT logins, each with its
own `CODEX_HOME`) in Settings → Accounts, and pick one in a chat's account
menu. Codex chats get the same approvals, awak's tools and instructions, usage
and caps (any plan window, such as the Free plan's 30 days). Antigravity runs
through Google's own `agy`, on one account. Switching a chat between agents carries the conversation over: its messages, and the
commands and tools that ran with their output. When an account runs out, its
chats wait, or move to another agent if you say so. See
[docs/codex.md](docs/codex.md) or [awak.sh/docs/codex](https://awak.sh/docs/codex/).

One binary: `awak` opens the window; `awak install` adds it to
Applications or the app menu; `awak <command>` talks to the running
app through its control socket.

## Features

- **Crew mode**: hire crew members with a name, gender and personality.
  The personality (presets, or sliders for verbosity, formality, warmth,
  directness, humor and how often they update you) only changes how they
  talk to you: every crew member works to the same standard
  (thorough, verified, the best solution they can find). Talk to them in their chat; work you give them
  becomes jobs on their board (`awak job add`), each run in a chat of its
  own (3 at a time by default, Settings), so they stay available. Finished
  jobs land in Done with their result: send one back and say what should
  change. Each crew member has a report, and their own memory file they
  keep up to date and that the others can read.
  - **Hire from a description**: describe the role ("someone careful who
    reviews our payment code; patient with juniors") and Pick personality
    lets Claude choose the personality, gender and name; the description
    becomes their role.
  - **See the work**: the sidebar lists each crew member's running
    jobs; their page shows Working now (job, current action, latest step).
    Open any job's chat to talk to it directly.
  - **Team board**: every crew member's jobs on one board, filterable.
  - **A worktree per job**: each job in a git repository gets its own branch
    (`awak/<job>-<title>`) and git worktree, so agents working in parallel
    never step on each other or on your checkout. The card shows the branch
    and what is uncommitted or unpushed; clean, merged or pushed worktrees
    go when the job is done, ones with unsaved work stay until you remove
    them. On by default (Settings → General), per crew member and per job. See
    [docs/job-worktrees.md](docs/job-worktrees.md).
  - **Letting go**: unfinished jobs are handed over to another crew member or
    stopped; the crew member is archived with their past jobs, chats and
    memory, read-only.

- **The Concierge** (the inbox chat): always in the sidebar. Ask it about any
  chat or job, or have it pass a message on, and it reaches the right one for
  you. It greets you with what waits (replies to approve, reviews, running
  jobs, the next Slack and Teams check) and answers at once, both written by
  awak itself, without AI tokens. While it checks Slack and Teams, it runs on
  Remote Control by default, so you can talk to it from the Claude app on your
  phone.
- **Slack and Teams**: every few minutes awak looks for messages that
  mention you (Slack through its connector, Teams through awak's Chrome
  extension, from the site or **Get the extension**). Direct messages are
  answered; the rest wait on **Replies** for your OK, your own answer, or
  Discard. A request for work becomes a job for the crew member you pick,
  pinned and with a Jira ticket. **Replies → Posted** lists everything
  agents posted (`awak posts`).
- **Code reviews** that approve once the author has fixed the findings,
  re-review on request or when an approval is dismissed, and hold anything
  complex, suspicious or security-related for your OK. They run on your
  Jenkins once you set a job (waiting for it uses no tokens), or here. See
  [docs/reviews-and-jira.md](docs/reviews-and-jira.md).
- **Usage and savings**: every chat and job shows its tokens and what they
  would cost at API prices (under the message box, on job cards, in each
  crew member's report). The **Usage** page (and `awak usage`) adds them up,
  counts the checks awak did without AI as the Claude turns they replaced,
  and compares the total with bare Claude CLI sessions; the search tool,
  compaction and the cheaper job model are shown as estimates of their own. How it is counted:
  [docs/usage-and-tokens.md](docs/usage-and-tokens.md).
- **Model and effort**: Settings → Speed and tokens has the model and how
  hard Claude thinks (low to max) for new work, and their own for crew jobs;
  reviews have theirs under Accounts. Any chat (⋯) or new job can have its
  own effort. Effort is for Claude and Antigravity; Codex keeps its own config.
- **Budgets and forecasts**: a budget per job, per crew member (per job and
  per day) and for all of awak's day, in dollars at API prices or in tokens.
  Reached, work pauses instead of going over, with Raise by, Continue once and
  Stop. Each plan window gets a forecast at the current pace ("at this pace
  your week runs out Thu 14:00"), in the sidebar when it runs out before it
  resets, in Settings → Accounts, on the Usage page and in `awak usage`.
- **Playbooks** (Knowledge → Playbooks): saved multi-step workflows such
  as release, upgrade dependencies or add a feature flag (those three come
  with awak), run on one repository or on many at once. Each repository
  becomes a crew job; its steps go to the job's chat one at a time. A step
  can be a command awak runs itself (no tokens when it works), wait for
  your OK, or use another model. A run shows each repository × step and
  its cost; a pilot runs a few repositories first and waits for you before
  the rest. Playbooks are folders of plain files (`playbook.md`, scripts, a
  skill), so they can be edited and shared (`awak playbook export` /
  `import`).
  - **Learning from repetitive work**: when the same objective comes back in
    several repositories ("upgrade the HTTP client to 1.x" for the third
    time), awak says so on the Team board and the Playbooks tab, with what
    it cost each time and how many similar repositories are left. **Learn
    it** (one agent turn, its price shown first) reads what the finished
    runs did, from awak's own records, and drafts a playbook, scripts for
    the mechanical part and a skill. You review and save it; the run dialog
    then offers the repositories left on the crew worker model, and the run
    shows the cost per repository against the cost by hand. See
    [docs/playbooks.md](docs/playbooks.md).
- **Search tool** (Knowledge): agents search their folder, crew memory and
  your knowledge folders through a local index instead of reading whole
  files.
- **Project map**: awak maps each repository its chats work in, without AI
  (tree-sitter for Rust, TypeScript/JavaScript, Svelte, Python, Go and Java;
  git; the project's own manifests, CI and notes), in one SQLite file per
  repository, kept up to date as files change. Agents get it as tools of
  awak's MCP server: `find_symbol` (where a name is defined: file, lines,
  signature, doc), `outline` (a file's symbols with their lines),
  `who_uses` (callers and importers) and `project_map` (the folders and
  files with what each is for), so they read only the lines they need. Each
  chat also starts with a short brief of the repository (its commands, main
  folders, recent hot spots), the same bytes in every chat so Claude's prompt
  cache reuses it; Settings turns it off. The Usage page compares a
  repository's input tokens per turn before and after it was mapped.
- **Plugins**: small programs that add pages, a sidebar section, settings,
  timers and tools for agents, such as the Jenkins example. See
  [docs/plugins.md](docs/plugins.md).
- **Backup and restore**: chats, crew memory, settings and the Claude
  sessions in one `.tar.gz` (`awak backup`, `awak restore`), by hand or on a
  schedule, to move to another computer.

- **The sidebar**: crew members and their jobs, reviews, replies and awak's
  inbox, each with a status dot (idle, working, needs you, error), unread
  count and what Claude is doing now. One that needs you gets an orange ring.
  Settings → General sets the order of its sections (for example the
  Concierge and Replies above Reviews).
- **Chats** run `claude -p` in stream-json mode and stay running between
  turns: streaming text (Markdown), tool calls with diffs and output, cost
  per turn, queued messages, Stop, permission mode per chat.
  They end when awak quits, with what they were running; a chat cut off
  says so and goes on with your next message. Permission prompts are
  **Allow / Always allow / Deny** buttons (Ctrl/Cmd+Enter allows);
  `AskUserQuestion` shows its options and `ExitPlanMode` shows the plan.
- **Remote Control chats** (the inbox, or any chat moved to the phone) run
  Claude Code's own interface in awak's own terminal host (`awak pty-host`,
  a background process on a private socket in awak's data folder) inside a
  native terminal widget (alacritty's terminal core). They keep running
  when awak quits; nothing else (no tmux) is needed. Claude Code hooks
  report status back, so the sidebar and notifications work there too.
  A session is named with the chat and the time it started ("awak · inbox ·
  17 Dec 11:50"). Phone again on the same conversation comes back to it by
  that name; when Claude starts a new one instead, awak names the earlier
  ones to archive in the Claude app.
- **Agents talk to each other.** Every Claude started by awak gets `awak` on
  its PATH, `AWAK_WORKSPACE` and `AWAK_SOCKET` in its environment and a
  short system prompt that explains the commands below.
- **Notifications**: in-window toasts, and system notifications while the
  window is in the background, when an agent finishes or needs permission.
- **Scheduled prompts**: cron expressions send a prompt to a chat.
- **Claude's questions**: pick options (several where Claude allows it), or
  type your own answer. Tickets named in a question or its options show as
  chips under it.
- **Pull requests, issues and tickets beside the chat**: a click on a GitHub
  pull request or issue link, a Jira link or a bare ticket key ("PROJ-5761
  and 5774") opens it in a tab of the side panel: a PR's checks and diff; an
  issue's or ticket's state, people, labels, linked tickets and PRs,
  description and comments. Jira is read with your own `JIRA_TOKEN`,
  `JIRA_USER` and `JIRA_URL` from the environment; awak stores no Jira
  secret. See [docs/reviews-and-jira.md](docs/reviews-and-jira.md).
- **Settings**: accounts and their caps, speed and tokens, Slack and Teams,
  Jira, backup. Ctrl/Cmd+, opens the page.
- **Copy and select**: right-click a message for Copy text, Select text and
  Copy link; double-click a message to select its text.
- **Updates itself** from https://awak.sh: an Update button appears
  when a new version is out (`awak update` from a terminal).
- Conversations resume (`--resume`) after Claude or awak restarts. After a
  restart, only jobs whose turn the quit cut off are told to carry on.
- Keyboard: Alt+↑/↓ switch chat, Alt+U jump to the one that needs you,
  Ctrl/Cmd+N the team board (new jobs), Enter sends (Shift+Enter new line).

## iPad, iPhone and other browsers (`awak serve`)

`awak serve` runs awak without a window and serves it as a web app. The
agents run on that machine (an always-on Linux box, a Mac mini, …); the
iPad is a remote control with the same features: chats with permission
buttons and Claude's questions, crew members, their boards,
reviews, replies, schedules and settings.

```
awak serve --bind 127.0.0.1:3200,100.x.y.z:3200   # localhost and the Tailscale address
awak token                                         # the access token to sign in with
```

**From the desktop app.** **Start web app** in the *Web app* strip at the foot of the
sidebar (or Settings → General) does the same while the window runs, on the
window's own data. The strip turns green and shows the address while it
serves, with **Copy token** and **Stop web app**:
the phone and the desktop show the same chats, crew and reviews. It listens on
`127.0.0.1:3200` (this computer only) unless you add a private address in
Settings → General. It stops when you quit the window, and `awak serve`
cannot run beside it (one awak per data folder).

Keep it private: it can run anything on that machine. Listen only on
localhost and a Tailscale address, never on a public one. A systemd user
service (`systemctl --user enable --now awak`) keeps it running; see the
example in `deploy/awak.service`.

Behind a reverse proxy, pass the visitor's `Host` on (or set
`X-Forwarded-Host`) and set `X-Forwarded-Proto: https`. awak refuses browser
requests whose `Origin` is not its own address, because a page on another
subdomain of the same domain counts as the same site and would otherwise get
the sign-in cookie sent along. If your proxy rewrites the Host, list the
address you open awak at in `AWAK_ORIGINS` (comma separated, e.g.
`AWAK_ORIGINS=https://awak.example.com`); refused requests are logged with
the origin and host seen.

On the iPad, open `http://<machine>:3200` in Safari, sign in with the token,
then Share → **Add to Home Screen**. It opens full screen with its own icon.

**Notifications** (an agent finished, needs permission or asks something)
need HTTPS. With Tailscale: turn on HTTPS certificates and Serve for the
tailnet, run `tailscale serve --bg --https=443 http://127.0.0.1:3200`, and
open `https://<machine>.<tailnet>.ts.net` instead. Add that to the Home
Screen and turn on notifications in Settings. `--ntfy <topic URL>` also
sends them to an ntfy topic.

A server-only binary (no window, no GUI libraries) builds with
`cargo build --release --no-default-features`. Build the web app first
(`cd web && bun install && bun run build`); it is embedded in the binary.

## CLI

```
awak                               # open the app (returns to the terminal at once)
awak status                        # what needs you, runs and waits (--json, --all)
awak list                          # chats, status, last reply
awak ask "why does the build fail?" # one-time prompt here, prints the reply
awak new --cwd ~/proj --name fix-test "fix the failing test"   # a job for the least busy crew member
awak new --crew Haruka "update the changelog"                  # on Haruka's board
awak send api "also update the changelog"
awak send reviewer --wait "review the diff in ~/proj"   # prints the reply
awak read api -n 3                 # last 3 replies
awak read api --screen             # a terminal chat's screen
awak notify "deploy finished"
awak crew                          # the crew and their boards
awak job add "title" "instructions" --crew Rina   # crew members use it without --crew
awak job add --no-worktree "title" "..."          # in the folder itself, not a worktree of its own
awak job add "title" --budget '$5'                 # or 2M tokens: it pauses there
awak job list --crew Rina
awak playbook list                 # the playbooks (also show, export, import)
awak playbook run upgrade-dependencies --repo ~/src/a --repo ~/src/b --param package=all
awak playbook status <run>         # each repository's steps and cost (also runs, ok, continue, stop)
awak interrupt api
awak usage                         # tokens used (at API prices) and what awak saved
awak usage --why                   # the costliest chats, by what woke them (a watch, a schedule, you…)
awak map find hold                 # where a name is defined (the project map; also outline, uses, tree, brief, build, stats)
awak backup                        # chats, memory and sessions in one .tar.gz
awak update [--check]              # install the latest release
awak update --beta                 # the newest beta, this once (--channel beta|stable: from now on)
```

Inside a chat, `awak send` marks the message as coming from that
chat (`[from api] …`), so one agent can hand work to another and wait
for the answer. The CLI needs the app to be running, except `awak map`,
which reads and updates the map file itself (`--folder` picks the
repository; default: the current folder), and `awak playbook list`, `show`,
`export` and `import`, which work on the playbook files.

**From agents outside awak.** The [awak skill](skills/awak/SKILL.md) teaches
any Claude Code session (or another agent that reads skills) to use these
commands: "give this to Rina", "have awak review this PR", "what is my crew
doing". Copy it to your skills folder:

```
mkdir -p ~/.claude/skills/awak
curl -fsSL https://raw.githubusercontent.com/havban/awak/main/skills/awak/SKILL.md -o ~/.claude/skills/awak/SKILL.md
```

Agents also get awak's MCP server (`awak mcp`, added to every chat): `search`
(keywords over the folder and knowledge folders), `find_symbol`, `outline`,
`who_uses` and `project_map` (the project map), plus the Teams tools and
plugins' tools when those are on.

## Install

Website and downloads: https://awak.sh

```
curl -fsSL https://awak.sh/install.sh | sh
```

Each platform gets one self-contained binary: `awak-<version>-macos`
(Apple Silicon) or `awak-<version>-linux-x86_64` / `-linux-aarch64`. There
is no prebuilt binary for Intel Macs; build from source (below).

```
chmod +x awak-*-macos
xattr -d com.apple.quarantine awak-*-macos   # macOS, if it came from a browser
./awak-*-macos install    # copies itself to ~/.local/bin/awak and adds awak.app to ~/Applications
awak                      # or open awak from Launchpad / Spotlight
```

`awak install` is optional: the binary runs from anywhere. On Linux it adds
a menu entry instead of the app. The macOS binary is ad-hoc signed, not
notarized, so a copy downloaded with a browser needs the `xattr` line above
(or right-click → Open on the app) the first time.

Requirements:

- Claude Code (`claude`) installed and logged in. awak looks for it on your
  login shell's PATH, `~/.local/bin` and Homebrew; set `AWAK_CLAUDE` to
  override.
- awak runs Claude on your Claude plan (the login of `claude` itself). It
  removes `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` from Claude's
  environment so an API key in your shell is never billed by accident; set
  `AWAK_USE_API_KEY=1` to use an API key on purpose. The sidebar shows how
  much of the plan's 5-hour and weekly limits is used.

### Beta versions

New features can come out first as betas (versions like `0.4.0-beta.1`):
early versions that may have bugs. Betas reach only people who opt in;
everyone else, and the install script, gets stable versions only.

- Opt in: Settings → General → Updates → Release channel: **Beta**, or
  `awak update --channel beta`. The Update button then also offers betas
  (it says "beta"), and moves you on to the stable release when it is out.
- Try one beta without opting in: `awak update --beta`, or install it with
  `curl -fsSL https://awak.sh/install.sh | sh -s -- --beta`.
- Opt out: the channel back to **Stable** (`awak update --channel stable`).
  Nothing is downgraded: you stay on your beta until a newer stable version
  is out, then the Update button offers it.

`awak --version` and the sidebar say "(beta)" on a beta. Each beta's notes
are on its GitHub release (marked Pre-release).

## Download statistics

`awak install` (which the install script runs) and `awak update` (also the
app's Update button) each send one event: the versions, the OS and
architecture and a random install id; the server records the address and
country. Nothing else is ever sent. `AWAK_NO_TRACKING=1` turns it off.

## Build from source

Needed on Intel Macs; works anywhere with Rust (stable) installed:

```
git clone <this repository> && cd awak
cargo build --release
./target/release/awak install    # optional: ~/.local/bin and Applications
```

The Update button cannot fetch builds for Intel Macs; pull and rebuild
instead.

Linux needs the usual windowing libraries at run time (Wayland or X11,
libxkbcommon). GitHub Actions (`.github/workflows/release.yml`) runs the
tests and the security checks (`security.yml`) on every push; an annotated
tag `v*` also builds the Apple Silicon macOS binary and the Linux binaries,
with build provenance, and publishes them as a GitHub release (a tag like
`v0.4.0-beta.1` as a pre-release). Then publish the website and the update
feed (needs `gh` and the `ployin` CLI, logged in):

```
deploy/site/build.sh
```

It lays out https://awak.sh (page, `install.sh`, `latest.json`,
`beta.json`, `v<version>/` binaries and `SHA256SUMS`) for the newest stable
release and, if newer, the newest beta, and deploys it as the Ployin
project `awak`. How to cut a beta and promote it: [docs/releasing.md](docs/releasing.md). Running apps see the new version within the hour, or at
their next start.

`cargo test --profile deploy` renders the main screens headlessly into
`/tmp/awak-snapshots/*.png` (or `$AWAK_SNAPSHOTS`), handy for checking the
layout without a display. `cargo test --profile deploy -- --ignored` also
runs a round trip through the control socket with a real `claude` (haiku).

## Data

`~/Library/Application Support/awak` on macOS, `~/.local/share/awak` on
Linux (`AWAK_DATA` overrides): `workspaces.json`, `schedules.json`,
`logs/<id>.jsonl` transcripts, `ui.json`, `maps/<repository>-<hash>.db`
(the project maps, one SQLite file per repository; safe to delete, they are
built again), `playbooks/<name>/` (playbooks), `playbook-runs.json`, and the control socket `awak.sock` (mode 600).

## Checking a download

Each release lists `SHA256SUMS` for its files (`awak update` checks them
itself). Every binary is built by GitHub Actions from the tagged commit, with
a signed build provenance you can check:

```sh
shasum -a 256 -c SHA256SUMS --ignore-missing
gh attestation verify awak-<version>-<platform> --repo havban/awak
```

## License

awak is free software under the [GNU General Public License v3.0 or later](LICENSE).
You may use, study, share and change it; if you distribute it, changed or not, you
pass on the same freedoms with its source. Bundled third-party code keeps its own
license (`vendor/iced_term` and `vendor/iced_winit`: MIT).

The plugin library (`crates/awak-plugin`) and the example plugins
(`examples/plugins/`) are under the MIT license (their `LICENSE` files), so
plugins can be written and shared under any license.

`awak install` and `awak update` send one anonymous download event (versions, OS,
a random install id); `AWAK_NO_TRACKING=1` turns that off. Nothing else is sent.
