//! awak: a desktop app that runs Claude Code agents in workspaces, shows
//! what each one is doing, and lets them message each other.
//!
//! `awak` with no arguments opens the window. `awak serve` runs the same
//! app without a window and serves it as a web app (for the iPad, phones and
//! other computers). The other subcommands talk to the running app through
//! its control socket; Claude processes started by awak use them to
//! coordinate.

#![cfg_attr(not(feature = "gui"), allow(dead_code))]

mod agent;
mod app;
mod avatar;
mod backup;
mod browser;
mod compare;
mod budget;
mod chat;
mod agy_store;
mod antigravity;
mod codex;
mod concierge;
mod status;
mod complete;
mod control;
mod cost;
mod crew;
mod ext;
#[cfg(feature = "gui")]
mod gui;
mod icon;
mod install;
mod follow;
mod ipc;
mod items;
mod jenkins;
mod jenkins_page;
mod jira;
mod learn;
mod leak;
mod map;
mod models;
mod ops;
mod pagewatch;
mod playbooks;
mod outputs;
mod ownpr;
mod plugin_git;
mod plugin_sync;
mod plugins;
mod posts;
mod privacy;
mod prs;
mod publish;
mod pty;
mod push;
mod rag;
mod savings;
mod skills;
mod readonly;
mod replies;
mod review;
mod review_run;
mod run_log;
mod sched;
mod stats;
mod term;
mod trust;
mod transfer;
mod update;
mod usage_db;
mod uploads;
mod web;
mod why;
mod worktree;

/// Where tests keep their throwaway folders (each test names its own).
#[cfg(test)]
pub fn test_dir() -> std::path::PathBuf {
    std::env::temp_dir() // nosemgrep: rust.lang.security.temp-dir.temp-dir
}

use std::io::{IsTerminal, Read};
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "awak", version = update::LABEL, about = "A crew of Claude Code agents: jobs, code reviews, Slack and Teams")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the app window (the default). From a terminal, the window
    /// starts in the background and the command returns at once.
    Open {
        /// Stay attached to the terminal until the window closes.
        #[arg(long)]
        foreground: bool,
    },
    /// Run awak without a window and serve it as a web app, for the iPad,
    /// phones and other computers. Agents run on this machine.
    Serve {
        /// Address to listen on. Keep it private: 127.0.0.1 behind
        /// `tailscale serve`, or this machine's Tailscale address.
        /// Repeat or separate with commas to listen on several addresses.
        #[arg(long, env = "AWAK_BIND", default_value = "127.0.0.1:3200", value_delimiter = ',')]
        bind: Vec<String>,
        /// Also send notifications to this ntfy topic URL.
        #[arg(long, env = "AWAK_NTFY")]
        ntfy: Option<String>,
    },
    /// Print the web app's access token (made by `awak serve`).
    Token,
    /// Back up awak (chats, crew memory, settings) and the Claude accounts'
    /// sessions and memory to a .tar.gz, to move to another computer.
    Backup {
        /// Folder to write it to (default: Settings' backup folder, else ~/Downloads).
        #[arg(long)]
        to: Option<String>,
    },
    /// What agents posted in Slack and Teams lately (Replies → Posted).
    Posts {
        /// slack or teams (default: both).
        #[arg(long)]
        app: Option<String>,
        /// The last this many hours (default 24).
        #[arg(long, default_value_t = 24)]
        hours: u32,
    },
    /// Tokens used (with what they would cost at API prices, to compare)
    /// and what awak saved by checking things without AI.
    Usage {
        /// The chats that cost most, each with its spend by what woke it
        /// (the user, a watch, a schedule, a plugin, a restart…).
        #[arg(long)]
        why: bool,
        /// With --why: the last this many days.
        #[arg(long, default_value_t = 7)]
        days: u32,
        /// With --why: only this chat (a name or id).
        #[arg(long)]
        chat: Option<String>,
    },
    /// A repository's project map (built without AI, kept up to date by
    /// awak): build it, or ask it what agents ask with awak's MCP tools.
    /// Works without the app running.
    Map {
        /// A folder of the repository (default: this one).
        #[arg(long, default_value = ".")]
        folder: PathBuf,
        #[command(subcommand)]
        cmd: MapCmd,
    },
    /// Restore a backup made with `awak backup` (quit awak first).
    Restore { file: String },
    /// List workspaces.
    List,
    /// What needs you, what runs and what waits, in short (finished work
    /// left out).
    Status {
        #[arg(long)]
        json: bool,
        /// Also chats that stopped or waited over a week ago.
        #[arg(long)]
        all: bool,
    },
    /// Send a message to a workspace.
    Send {
        target: String,
        text: Vec<String>,
        /// Wait for the agent to finish and print its reply.
        #[arg(long)]
        wait: bool,
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Print a workspace's latest replies.
    Read {
        target: String,
        #[arg(short, default_value_t = 1)]
        n: usize,
        /// Print the terminal screen instead (terminal workspaces).
        #[arg(long)]
        screen: bool,
    },
    /// Add a job to a crew member's board (the same as `awak job add`): the
    /// one named with --crew, else the calling crew member, else the least
    /// busy one. Plain chats are started in the awak window.
    New {
        /// The job's title.
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = ".")]
        cwd: String,
        /// The crew member whose board gets the job.
        #[arg(long)]
        crew: Option<String>,
        /// Pin it to the sidebar (it stays there when done).
        #[arg(long)]
        pin: bool,
        /// Its own branch and git worktree (the default in Settings).
        #[arg(long, conflicts_with = "no_worktree")]
        worktree: bool,
        /// Work in the folder itself, not a worktree of its own.
        #[arg(long)]
        no_worktree: bool,
        prompt: Vec<String>,
    },
    /// Run a one-time prompt and print the reply (no workspace is kept open).
    Ask {
        #[arg(long, default_value = ".")]
        cwd: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long)]
        timeout: Option<u64>,
        prompt: Vec<String>,
    },
    /// List the crew.
    Crew,
    /// A crew member's jobs: `awak job add "title" "instructions"`, `awak job list`.
    Job {
        #[command(subcommand)]
        cmd: JobCmd,
    },
    /// Code reviews that approve once the author fixes the findings (used by
    /// review chats): start, result, list, report, logged.
    Review {
        #[command(subcommand)]
        cmd: ReviewCmd,
    },
    /// Replies to mentions in Slack and Teams (used by the inbox chat):
    /// draft, sent, list.
    Reply {
        #[command(subcommand)]
        cmd: ReplyCmd,
    },
    /// Plugins: `awak plugin install <folder>` (or `--git <url>`), `find`,
    /// `update`, `source`, `list`, `restart`, `remove`.
    Plugin {
        #[command(subcommand)]
        cmd: PluginCmd,
    },
    /// Before ending your turn: you wait for something that will message
    /// you (a build, a review, another agent). You show as waiting for it,
    /// not done, until a message arrives. Run by agents.
    Wait {
        what: Vec<String>,
        /// No longer waiting (it came another way, or is not needed).
        #[arg(long)]
        done: bool,
    },
    /// Publish an HTML page (a deck, a report) as a private claude.ai
    /// Artifact, through Claude on the web; you approve it there.
    Publish {
        file: std::path::PathBuf,
        #[arg(long)]
        title: Option<String>,
    },
    /// Check something again every few minutes (a PR, a build, a thread):
    /// awak sends you the check each time, even after your Claude stops.
    /// `--stop` ends your watches. Run by agents.
    Watch {
        /// Minutes between checks.
        #[arg(long, default_value_t = 10)]
        every: u32,
        #[arg(long)]
        stop: bool,
        /// Watch this page (a Slack or Teams thread, a web page) without AI:
        /// awak reads it and wakes you only when it has new lines.
        #[arg(long)]
        page: Option<String>,
        /// Watch this GitHub pull request without AI: awak checks it with gh
        /// and wakes you only when it changed (state, commits, reviews,
        /// comments).
        #[arg(long)]
        pr: Option<String>,
        /// Run this read-only command without AI (a CI's status: `gh run
        /// view …`, a curl GET of Jenkins' API) and wake you when its output
        /// has new lines, or once it contains --until.
        #[arg(long)]
        cmd: Option<String>,
        /// With --cmd: wake once its output contains this (e.g. "SUCCESS"
        /// or "\"result\""), then the watch ends.
        #[arg(long)]
        until: Option<String>,
        /// What to check.
        what: Vec<String>,
    },
    /// Keep working until a check says it is done: `awak goal --check "gh run
    /// list --branch fix --limit 1 --json conclusion" --done success --failed
    /// failure "CI on branch fix is green"`. awak runs the check without AI
    /// while you are not working, wakes you with each new failing result (up
    /// to --rounds), and once with the success.
    Goal {
        /// A read-only command showing where it stands.
        #[arg(long, default_value = "")]
        check: String,
        /// Text its output shows when the goal is met.
        #[arg(long, default_value = "")]
        done: String,
        /// Text its output shows when it is not (default: any new output
        /// without --done).
        #[arg(long, default_value = "")]
        failed: String,
        /// Wake-ups to work on it, then the user is told.
        #[arg(long, default_value_t = 5)]
        rounds: u32,
        /// Minutes between checks.
        #[arg(long, default_value_t = 3)]
        every: u32,
        /// End the goal.
        #[arg(long)]
        stop: bool,
        /// What done looks like.
        what: Vec<String>,
    },
    /// Hand a drafted skill (a SKILL.md) to the user: `awak skill --file
    /// /tmp/x/SKILL.md`. It waits on awak's Skills page until they save it
    /// (for all projects or this project) or discard it.
    Skill {
        /// The SKILL.md (default: read from stdin).
        #[arg(long)]
        file: Option<std::path::PathBuf>,
    },
    /// Playbooks: saved multi-step workflows (release, upgrade
    /// dependencies, add a feature flag…) run on one repository or many at
    /// once, each as a crew job: list, show, run, runs, status, ok,
    /// continue, stop, export, import, suggestions.
    Playbook {
        #[command(subcommand)]
        cmd: PlaybookCmd,
    },
    /// Show a desktop notification.
    Notify {
        #[arg(long)]
        title: Option<String>,
        text: Vec<String>,
    },
    /// Interrupt a workspace's current turn.
    Interrupt { target: String },
    /// Copy this binary to ~/.local/bin and add awak to Applications (macOS)
    /// or the app menu (Linux).
    Install {
        /// Only install the command, no app entry.
        #[arg(long)]
        no_app: bool,
    },
    /// Update awak to the latest release from awak.sh.
    Update {
        /// Only report whether an update is available.
        #[arg(long)]
        check: bool,
        /// Reinstall even if this is the latest version (never an older one).
        #[arg(long)]
        force: bool,
        /// Take the newest beta this once, whatever the release channel.
        #[arg(long, conflicts_with = "channel")]
        beta: bool,
        /// Set the release channel updates use from now on (Settings →
        /// General → Updates): stable, or beta (early versions, may have bugs).
        #[arg(long, value_parser = ["stable", "beta"])]
        channel: Option<String>,
    },
    /// Called by Claude Code hooks (internal).
    #[command(hide = true)]
    Hook { event: String },
    /// MCP server (stdio) that lets an agent drive the running app: test a
    /// plugin (install, restart, logs, pages, buttons), look at and use the
    /// window (state, pages, screenshots), run workspaces and the crew.
    /// Add it to Claude Code: `claude mcp add awak -- awak mcp-control`.
    McpControl {
        /// Offer only these tool groups: plugins, window, workspaces, crew
        /// (comma-separated; default all).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// MCP server (stdio) with the `search` tool, started by Claude (internal).
    #[command(hide = true)]
    Mcp,
    /// The terminal host: owns terminal workspaces' terminals, so they keep
    /// running when awak quits (started by awak, internal).
    #[command(hide = true)]
    PtyHost {
        /// Its folder (default: awak's data folder).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Take the sessions of the running host over.
        #[arg(long)]
        takeover: bool,
    },
    /// Terminal workspaces' terminals, in the terminal host.
    #[command(hide = true)]
    Pty {
        #[command(subcommand)]
        cmd: PtyCmd,
        /// The host's folder (default: awak's data folder).
        #[arg(long, global = true)]
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum PtyCmd {
    /// Show a session in this terminal and type into it (ctrl-b d, or
    /// closing the terminal, leaves it running).
    Attach {
        id: String,
        /// No "ctrl-b d detaches" line (awak's own terminal widget).
        #[arg(long)]
        quiet: bool,
    },
    /// The sessions.
    List,
    /// A session's screen as text, with this many lines of scrollback.
    Capture {
        id: String,
        #[arg(long, default_value_t = 0)]
        lines: u64,
    },
    /// End a session.
    Kill { id: String },
}

#[derive(Subcommand)]
enum MapCmd {
    /// Build or update the map now, and say what it did.
    Build,
    /// Its numbers: files, symbols, imports, size.
    Stats,
    /// The brief chats start with.
    Brief,
    /// The repository at a glance, or one folder's files.
    Tree { path: Option<String> },
    /// Where a name is defined.
    Find {
        name: String,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 8)]
        limit: u64,
    },
    /// A file's symbols with their lines.
    Outline { file: String },
    /// Who uses a name or a file.
    Uses { target: String },
}

#[derive(Subcommand)]
enum PluginCmd {
    /// Install a plugin from a folder with a plugin.json, or from a git
    /// repo (--git). A Rust project (Cargo.toml) is built first, which runs
    /// its build script. The running awak starts it.
    Install {
        /// The plugin's folder (not with --git).
        #[arg(required_unless_present = "git", conflicts_with = "git")]
        folder: Option<PathBuf>,
        /// Don't copy: run it from the project (a debug build), for
        /// developing it; rebuild, then `awak plugin restart <name>`.
        #[arg(long, conflicts_with = "git")]
        link: bool,
        /// A git repo: https://…, git@host:owner/repo, ssh://… or a folder.
        /// git uses your own credentials (ssh keys, credential helper).
        #[arg(long)]
        git: Option<String>,
        /// Branch, tag or commit (default: the repo's default branch).
        #[arg(long = "ref", requires = "git")]
        git_ref: Option<String>,
        /// The plugin's folder in the repo; repeat for several (default:
        /// the repo's only plugin). `awak plugin find` lists them.
        #[arg(long, requires = "git")]
        path: Vec<String>,
        /// Don't update it when its branch gets new commits.
        #[arg(long, requires = "git")]
        no_auto_update: bool,
    },
    /// The plugin folders in a git repo (name, folder, description).
    Find {
        #[arg(long)]
        git: String,
        /// Branch, tag or commit (default: the repo's default branch).
        #[arg(long = "ref")]
        git_ref: Option<String>,
    },
    /// Fetch a plugin's repo and reinstall it if its ref moved on.
    Update {
        /// The plugin (not with --all).
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        name: Option<String>,
        /// Every plugin installed from git.
        #[arg(long)]
        all: bool,
        /// Reinstall (rebuild) even at the same commit.
        #[arg(long)]
        force: bool,
    },
    /// Change a git plugin's ref (branch, tag or commit) or auto update.
    Source {
        name: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long, value_parser = ["on", "off"])]
        auto_update: Option<String>,
    },
    /// The plugins and their state.
    List,
    /// Restart a plugin (after a new build).
    Restart { name: String },
    /// Stop and delete a plugin.
    Remove { name: String },
}

#[derive(Subcommand)]
enum ReviewCmd {
    /// Register a pull request being reviewed by this chat.
    Start { url: String },
    /// Record a round: approved, changes (awak then watches the blocking
    /// review comments and approves once the author resolves them all),
    /// waiting (not ready for another reason, e.g. CI; awak looks again on a
    /// new push or when the checks pass), commented, own.
    Result {
        url: String,
        #[arg(long)]
        verdict: String,
        #[arg(long, default_value_t = 0)]
        findings: u32,
        #[arg(long, default_value = "")]
        summary: String,
        /// With --verdict waiting: what it waits for ("CI green", "#9 merged").
        #[arg(long)]
        until: Option<String>,
    },
    /// Start reviewing a PR someone asked you to review, like "+ Review"
    /// (skipped if awak already has it). --reply-to: the Slack or Teams
    /// message or thread to answer in.
    Request {
        url: String,
        #[arg(long)]
        reply_to: Option<String>,
        /// The message asks to look again at a PR reviewed before
        /// (re-review): reviewed again, once per message.
        #[arg(long)]
        again: bool,
    },
    /// The reviews and their state.
    List {
        #[arg(long)]
        json: bool,
    },
    /// The rounds not logged in Jira yet, as a report (ends with their ids).
    Report,
    /// The day's other work, since the last daily log: crew jobs, replies,
    /// posts, chats (for the daily work log).
    Work,
    /// Approving waits for the user's OK (complex, suspicious, sensitive
    /// data, security): `awak review hold <PR> --reason "<what and where>"`.
    Hold {
        url: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Take back an offer to approve: the review no longer waits for the user's OK.
    Unhold { url: String },
    /// Stop reviews for good (ones the user does not want): their chats stop,
    /// nothing more is done, and they go to History. One or more PR links.
    Stop { urls: Vec<String> },
    /// Pause reviews: their chats stop, the PRs are not watched until resumed.
    Pause { urls: Vec<String> },
    /// Resume paused reviews.
    Resume { urls: Vec<String> },
    /// Review it here, in its chat, after Jenkins could not.
    Local { url: String },
    /// Try Jenkins again, after it could not review.
    Jenkins { url: String },
    /// Mark rounds as logged in a Jira ticket: `awak review logged PROJ-1 id1,id2`.
    Logged {
        ticket: String,
        #[arg(value_delimiter = ',')]
        ids: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ReplyCmd {
    /// A reply to a message that mentions you, or a new post of your own
    /// in a thread or channel. Answering a message: pass --from and
    /// --message; a new post: --place. Prints SEND <id> (post it now), WAIT
    /// <id> (the user approves it first) or HAD <id> (answered or waiting
    /// already).
    Draft {
        /// The message's permalink (or the channel's link, for a new post).
        #[arg(long)]
        link: String,
        /// slack or teams.
        #[arg(long, default_value = "")]
        app: String,
        /// The channel, group or person ("Team / channel"); taken from the
        /// link when it says. Always give it for a new post.
        #[arg(long, default_value = "")]
        place: String,
        /// dm or channel.
        #[arg(long, default_value = "channel")]
        kind: String,
        /// Who wrote the message you answer.
        #[arg(long, default_value = "")]
        from: String,
        /// What they wrote, shortened.
        #[arg(long, default_value = "")]
        message: String,
        #[arg(long)]
        text: String,
        /// The user has written in that thread before.
        #[arg(long)]
        replied_before: bool,
        /// A request for work: the job's short title (the user approves it
        /// and picks who does it).
        #[arg(long)]
        job: Option<String>,
        /// What the job is to do, with every detail from the message.
        #[arg(long)]
        job_prompt: Option<String>,
    },
    /// The reply was posted (or not: --error).
    Sent {
        id: String,
        #[arg(long)]
        error: Option<String>,
        /// The posted message's own link, when the post's answer gave one.
        #[arg(long)]
        link: Option<String>,
    },
    /// Not posted after SEND, because the user should see it first: it
    /// waits for their approval on the Replies page.
    Hold { id: String },
    /// The replies, newest first; posted_link: where one was posted.
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PlaybookCmd {
    /// The playbooks (works without the app running).
    List,
    /// A playbook's file.
    Show { name: String },
    /// Run a playbook on repositories: one crew job each, its steps in order.
    Run {
        name: String,
        /// A repository's folder; repeat for several.
        #[arg(long = "repo", required = true)]
        repos: Vec<String>,
        /// A parameter: --param version=1.4.0 (repeat for several).
        #[arg(long = "param")]
        params: Vec<String>,
        /// The crew member whose board gets the jobs (default: the least busy, per job).
        #[arg(long)]
        crew: Option<String>,
        /// The model the jobs use (default: the playbook's, else the crew worker model).
        #[arg(long)]
        model: Option<String>,
        /// The account the jobs use (an id, or "auto").
        #[arg(long)]
        account: Option<String>,
        /// Repositories at work at once.
        #[arg(long)]
        concurrency: Option<u8>,
        /// Run this many repositories first, then wait for `awak playbook continue`.
        #[arg(long)]
        pilot: Option<u8>,
    },
    /// The runs and how far each got.
    Runs,
    /// One run: each repository's steps and cost.
    Status { run: String },
    /// OK the gate a run waits at (every repository's, or --repo's).
    Ok {
        run: String,
        #[arg(long)]
        repo: Option<String>,
    },
    /// After a pilot: run the other repositories.
    Continue { run: String },
    /// Stop a run.
    Stop { run: String },
    /// Write a playbook (with its scripts and skill) to a .tar.gz to share.
    Export {
        name: String,
        /// A file or folder (default: this folder).
        #[arg(long, default_value = ".")]
        to: PathBuf,
    },
    /// Add a playbook from a .tar.gz, a folder or a playbook.md.
    Import {
        file: PathBuf,
        /// Replace a playbook of the same name.
        #[arg(long)]
        replace: bool,
    },
    /// Repetitive work awak noticed, worth learning as a playbook.
    Suggestions,
    /// Hand a drafted playbook to the user (run by the agent learning one):
    /// a folder with playbook.md, scripts/ and optionally SKILL.md.
    Draft {
        #[arg(long)]
        dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum JobCmd {
    /// Add a job to a crew member's backlog (yours, when run by a crew member).
    Add {
        title: String,
        /// Full instructions (default: the title).
        prompt: Vec<String>,
        #[arg(long)]
        crew: Option<String>,
        /// Pin it to the sidebar (it stays there when done).
        #[arg(long)]
        pin: bool,
        /// Its own branch and git worktree (the default in Settings).
        #[arg(long, conflicts_with = "no_worktree")]
        worktree: bool,
        /// Work in the folder itself, not a worktree of its own.
        #[arg(long)]
        no_worktree: bool,
        /// Its budget: dollars at API prices ("$5") or tokens ("2M",
        /// "500k"); reached, the job pauses instead of going over.
        #[arg(long)]
        budget: Option<String>,
    },
    /// Pin a job to the sidebar, or unpin it with --off. The job: its id, or
    /// its title (the newest job of that title).
    Pin {
        job: String,
        #[arg(long)]
        off: bool,
    },
    /// Show a crew member's board.
    List {
        #[arg(long)]
        crew: Option<String>,
    },
    /// Make an existing chat a crew member's job (one started as a plain
    /// chat by mistake): on their board, keeping its conversation.
    Adopt {
        /// The chat (its name or id, as `awak list` shows it).
        chat: String,
        #[arg(long)]
        crew: Option<String>,
        /// The job's title (default: the chat's name).
        #[arg(long)]
        title: Option<String>,
    },
}

/// `--worktree` / `--no-worktree`: Some(choice), or None (the crew
/// member's, else Settings).
fn worktree_flag(on: bool, off: bool) -> Option<bool> {
    (on || off).then_some(on)
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AWAK_DATA") {
        return PathBuf::from(d);
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/awak")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("awak")
    }
}

fn socket() -> PathBuf {
    std::env::var_os("AWAK_SOCKET").map(PathBuf::from).unwrap_or_else(|| ipc::socket_path(&data_dir()))
}

/// PATH of the user's login shell. Apps started from Finder or a desktop
/// launcher get a bare PATH without ~/.local/bin or Homebrew.
fn login_path() -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let out = std::process::Command::new(shell)
        .args(["-lc", "printf %s \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let login = out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut parts: Vec<String> = vec![];
    for p in login.split(':').chain(current.split(':')).map(str::to_string).chain([
        format!("{home}/.local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
    ]) {
        if !p.is_empty() && !parts.contains(&p) {
            parts.push(p);
        }
    }
    parts.join(":")
}

fn find_claude(path: &str) -> String {
    if let Ok(c) = std::env::var("AWAK_CLAUDE") {
        return c;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    path.split(':')
        .map(|d| PathBuf::from(d).join("claude"))
        .chain([PathBuf::from(format!("{home}/.claude/local/claude"))])
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "claude".into())
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let rt = tokio::runtime::Runtime::new()?;
    // Typed in a terminal: start the window as its own process and give the
    // terminal back. Launches from the Dock, Finder or an app menu have no
    // terminal and run directly.
    let foreground = matches!(cli.cmd, Some(Cmd::Open { foreground: true }));
    if cfg!(feature = "gui") && matches!(cli.cmd, None | Some(Cmd::Open { .. })) && !foreground && std::io::stdin().is_terminal() {
        return detach();
    }
    match cli.cmd {
        Some(Cmd::Serve { bind, ntfy }) => {
            init_tracing();
            rt.block_on(serve(bind, ntfy))
        }
        Some(Cmd::Mcp) => rt.block_on(mcp()),
        Some(Cmd::PtyHost { dir, takeover }) => {
            unsafe { libc::umask(0o077) };
            let r = pty::host::run(&dir.unwrap_or_else(data_dir), takeover);
            if let Err(e) = &r {
                eprintln!("awak pty-host: {e:#}");
            }
            // Its sessions' waiting threads end with it.
            std::process::exit(r.is_err() as i32)
        }
        Some(Cmd::Pty { cmd, dir }) => {
            let dir = dir.unwrap_or_else(data_dir);
            match cmd {
                PtyCmd::Attach { id, quiet } => std::process::exit(pty::attach_cli(&dir, &id, !quiet)?),
                PtyCmd::List => {
                    let v = pty::call_running(&dir, json!({"op": "list"})).unwrap_or_else(|| json!({"sessions": []}));
                    for s in v["sessions"].as_array().into_iter().flatten() {
                        println!("{}\tpid {}\t{}x{}\t{} viewer(s)", s["id"].as_str().unwrap_or(""), s["pid"], s["cols"], s["rows"], s["viewers"]);
                    }
                }
                PtyCmd::Capture { id, lines } => {
                    let v = pty::Client::connect(&dir)?.call(&json!({"op": "capture", "id": id, "lines": lines}))?;
                    println!("{}", v["text"].as_str().unwrap_or("").trim_end());
                }
                PtyCmd::Kill { id } => {
                    pty::call_running(&dir, json!({"op": "kill", "id": id}));
                }
            }
            Ok(())
        }
        Some(Cmd::McpControl { only }) => rt.block_on(control::serve(&socket(), &only)),
        Some(Cmd::Token) => {
            println!("{}", web::token(&data_dir())?);
            Ok(())
        }
        Some(Cmd::Map { folder, cmd }) => map_cli(&folder, cmd),
        Some(Cmd::Backup { to }) => rt.block_on(async {
            // awak running: it makes it; else straight from its files.
            let file = match call(json!({"op": "backup", "to": to})).await {
                Ok(v) => v.as_str().unwrap_or("").to_string(),
                Err(_) => {
                    let app = std::sync::Arc::new(app::App::load(data_dir(), find_claude(&login_path()), login_path())?);
                    backup::make(&app, &backup::folder(&app, to.as_deref()))?.display().to_string()
                }
            };
            println!("Backed up to {file}\nOn the other computer: awak restore {file}  (or Settings → Backup → Restore…)");
            anyhow::Ok(())
        }),
        Some(Cmd::Restore { file }) => {
            if std::os::unix::net::UnixStream::connect(socket()).is_ok() {
                anyhow::bail!("awak is running: quit it first, or use Settings → Backup → Restore… (it restarts awak)");
            }
            let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()));
            let aside = backup::restore(&data_dir(), std::path::Path::new(&file), &home)?;
            println!("Restored {file}. What was here before is in {}.", aside.display());
            Ok(())
        }
        #[cfg(not(feature = "gui"))]
        None | Some(Cmd::Open { .. }) => {
            anyhow::bail!("this awak was built without the window; run `awak serve` and open it in a browser")
        }
        #[cfg(feature = "gui")]
        None | Some(Cmd::Open { .. }) => {
            init_tracing();
            // Let code called from the GUI thread spawn tokio tasks.
            let _guard = rt.enter();
            let path = login_path();
            term::init(&path, &data_dir());
            backup::apply_pending(&data_dir());
            let app = std::sync::Arc::new(app::App::load(data_dir(), find_claude(&path), path)?);
            let listener = rt.block_on(ipc::bind(&app.socket))?;
            // Agents an earlier awak left running end first, so the notes are true.
            chat::sweep(&app);
            chat::end_at_exit(&app);
            chat::note_started(&app);
            chat::note_cut_off(&app);
            rt.spawn(ipc::serve(app.clone(), listener));
            rt.spawn(sched::run(app.clone()));
            rt.spawn(crew::run(app.clone()));
            rt.spawn(learn::run(app.clone()));
            rt.spawn(ops::check_signins(app.clone()));
            rt.spawn(ops::watch_connectors(app.clone()));
            rt.spawn(chat::redeliver_all(app.clone()));
            rt.spawn(update::whats_new(app.clone()));
            rt.spawn(plugin_sync::run(app.clone()));
            rt.spawn_blocking({ let a = app.clone(); move || usage_db::migrate(&a) });
            rt.spawn_blocking({ let a = app.clone(); move || jira::fill_settings(&a) });
            rt.spawn_blocking(|| jenkins::env(false));
            rt.spawn(review::run(app.clone()));
            rt.spawn(review_run::run(app.clone()));
            rt.spawn(pagewatch::run(app.clone()));
            rt.spawn(ext::serve(app.clone()));
            rt.spawn(follow::run(app.clone()));
            rt.spawn(plugins::start_all(app.clone()));
            rt.spawn(plugins::run_events(app.clone()));
            rt.spawn(plugin_git::run(app.clone()));
            rt.spawn(ops::idle_reaper(app.clone()));
            // Settings → General: the web app from this window too.
            let s = app.settings();
            if s.serve_web {
                let a = app.clone();
                rt.spawn(async move {
                    if let Err(e) = web::serve_window(a, s.serve_bind).await {
                        tracing::warn!("web app from the window: {e:#}");
                    }
                });
            }
            let socket = app.socket.clone();
            let res = gui::run(app.clone());
            // Its chats' Claudes end with it (not left running unseen).
            chat::end_all(&app);
            web::stop_window();
            let _ = std::fs::remove_file(socket);
            res.map_err(|e| anyhow::anyhow!("{e}"))
        }
        Some(Cmd::Install { no_app }) => {
            install::run(no_app)?;
            rt.block_on(stats::report("install", update::CURRENT, None));
            Ok(())
        }
        // The channel: through a running awak (it would write its own settings
        // over the file), else in the file.
        Some(Cmd::Update { channel: Some(c), .. }) => {
            if std::os::unix::net::UnixStream::connect(socket()).is_ok() {
                rt.block_on(call(json!({"op": "update_channel", "channel": c})))?;
            } else {
                update::save_channel(&data_dir(), &c)?;
            }
            println!("Release channel: {c}. {}", if c == "beta" { "Updates now offer beta versions (early versions, may have bugs)." } else { "Updates offer stable versions only; a beta you run stays until a newer stable version is out." });
            Ok(())
        }
        Some(Cmd::Update { check, force, beta, .. }) => rt.block_on(update::cli(check, force, beta || update::saved_beta(&data_dir()))),
        // Installing works without a running awak (it starts the plugin when
        // it starts); with one, it starts it now.
        Some(Cmd::Plugin { cmd: PluginCmd::Install { folder, link, git, git_ref, path, no_auto_update } }) => {
            let done = match (git, folder) {
                (Some(url), _) => {
                    println!("Installing from {url}… (a Rust plugin is built, which runs its build script)");
                    plugin_git::install(&data_dir(), &git_url(&url), git_ref.as_deref().unwrap_or(""), &path, !no_auto_update)?
                }
                (None, Some(folder)) => vec![plugins::install(&data_dir(), &folder, link)?],
                (None, None) => unreachable!("clap asks for one"),
            };
            for (name, dest) in done {
                let from = plugin_git::load(&dest).map(|s| format!(" ({})", source_line(&s))).unwrap_or_default();
                println!("Installed {name} in {}{from}", dest.display());
                match rt.block_on(call(json!({"op": "plugin", "do": "restart", "name": name}))) {
                    Ok(_) => println!("Started it in the running awak."),
                    Err(_) => println!("awak is not running; it starts the plugin when it starts."),
                }
            }
            Ok(())
        }
        Some(Cmd::Plugin { cmd: PluginCmd::Find { git, git_ref } }) => {
            let l = plugin_git::find(&data_dir(), &git_url(&git), git_ref.as_deref().unwrap_or(""))?;
            let at = if l.git_ref.is_empty() { "the default branch".to_string() } else { format!("{} {}", l.kind, l.git_ref) };
            println!("{} at {at} ({}):", l.url, &l.commit[..l.commit.len().min(10)]);
            if l.plugins.is_empty() {
                println!("  no plugin.json in the repo");
            }
            for f in &l.plugins {
                let folder = if f.path.is_empty() { "." } else { &f.path };
                println!("  {:<24} {:<16} {}", folder, f.name, f.description);
            }
            Ok(())
        }
        // Without a running awak: updated here, started when awak starts.
        Some(Cmd::Plugin { cmd: PluginCmd::Update { name, all, force } }) if rt.block_on(call(json!({"op": "plugin", "do": "list"}))).is_err() => {
            let names = if all { plugin_git::sources(&data_dir()).into_iter().map(|(n, _)| n).collect() } else { name.into_iter().collect::<Vec<_>>() };
            let mut fetched = Default::default();
            for n in names {
                print_outcome(&serde_json::to_value(plugin_git::update_one(&data_dir(), &n, force, &mut fetched)?)?);
            }
            Ok(())
        }
        Some(Cmd::Plugin { cmd: PluginCmd::Source { name, git_ref, auto_update } }) if rt.block_on(call(json!({"op": "plugin", "do": "list"}))).is_err() => {
            let o = plugin_git::set_source(&data_dir(), &name, git_ref.as_deref(), auto_update.map(|a| a == "on"))?;
            print_outcome(&serde_json::to_value(o)?);
            Ok(())
        }
        Some(Cmd::Playbook { cmd: PlaybookCmd::List }) => {
            let (list, bad) = playbooks::list_all(&data_dir());
            for p in list {
                let params: Vec<String> = p.params.iter().map(|x| format!("{{{}}}", x.name)).collect();
                println!("{:<24} {} step{}{}\n    {}", p.name, p.steps.len(), if p.steps.len() == 1 { "" } else { "s" }, if params.is_empty() { String::new() } else { format!(", {}", params.join(" ")) }, p.description);
            }
            for (name, why) in bad {
                println!("{name:<24} (has problems: {})", why.replace('\n', "; "));
            }
            Ok(())
        }
        Some(Cmd::Playbook { cmd: PlaybookCmd::Show { name } }) => {
            print!("{}", playbooks::text(&data_dir(), &name)?);
            Ok(())
        }
        Some(Cmd::Playbook { cmd: PlaybookCmd::Export { name, to } }) => {
            let file = playbooks::export(&data_dir(), &name, &to)?;
            println!("Exported {name} to {}", file.display());
            Ok(())
        }
        Some(Cmd::Playbook { cmd: PlaybookCmd::Import { file, replace } }) => {
            let p = playbooks::import(&data_dir(), &file, replace)?;
            println!("Imported {} ({} steps{}).", p.name, p.steps.len(), if p.scripts.is_empty() { String::new() } else { format!(", scripts: {}", p.scripts.join(", ")) });
            Ok(())
        }
        Some(cmd) => rt.block_on(client(cmd)),
    }
}

/// A git URL from the command line: a local folder becomes its full path.
fn git_url(url: &str) -> String {
    let p = std::path::Path::new(url);
    if !url.contains("://") && p.exists() { std::fs::canonicalize(p).map(|p| p.display().to_string()).unwrap_or_else(|_| url.to_string()) } else { url.to_string() }
}

/// "git <url> · <ref> · <commit> · auto update", for list and install.
fn source_line(s: &plugin_git::Source) -> String {
    let r = if s.git_ref.is_empty() { "default branch" } else { &s.git_ref };
    let path = if s.path.is_empty() { String::new() } else { format!(" ({})", s.path) };
    let mode = if s.pinned() { "pinned" } else if s.auto() { "auto update" } else { "no auto update" };
    let err = if s.error.is_empty() { String::new() } else { format!(" · last update failed: {}", s.error) };
    format!("git {}{path} · {r} · {} · {mode}{err}", s.url, &s.commit[..s.commit.len().min(10)])
}

/// One plugin's update, as `awak plugin update` prints it.
fn print_outcome(o: &Value) {
    let short = |k: &str| o[k].as_str().map(|c| c[..c.len().min(10)].to_string()).unwrap_or_default();
    let name = o["name"].as_str().unwrap_or("");
    if let Some(e) = o["error"].as_str().filter(|e| !e.is_empty()) {
        println!("{name}: not updated: {e}");
    } else if o["changed"] == true {
        println!("{name}: installed {} (was {})", short("to"), short("from"));
    } else {
        println!("{name}: up to date ({})", short("to"));
    }
}

fn init_tracing() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "awak=info".into()))
        .init();
}

/// `awak serve`: the app without a window, served over HTTP.
async fn serve(bind: Vec<String>, ntfy: Option<String>) -> anyhow::Result<()> {
    let path = login_path();
    let data = data_dir();
    term::init(&path, &data);
    backup::apply_pending(&data);
    let app = std::sync::Arc::new(app::App::load(data.clone(), find_claude(&path), path)?);
    let listener = ipc::bind(&app.socket).await?;
    // Agents an earlier awak left running end first, so the notes are true.
    chat::sweep(&app);
    chat::end_at_exit(&app);
    chat::note_started(&app);
    chat::note_cut_off(&app);
    tokio::spawn(ipc::serve(app.clone(), listener));
    tokio::spawn(sched::run(app.clone()));
    tokio::spawn(crew::run(app.clone()));
    tokio::spawn(learn::run(app.clone()));
    tokio::spawn(ops::check_signins(app.clone()));
    tokio::spawn(ops::watch_connectors(app.clone()));
    tokio::spawn(chat::redeliver_all(app.clone()));
    tokio::spawn(update::whats_new(app.clone()));
    tokio::spawn(plugin_sync::run(app.clone()));
    tokio::task::spawn_blocking({ let a = app.clone(); move || usage_db::migrate(&a) });
    tokio::task::spawn_blocking({ let a = app.clone(); move || jira::fill_settings(&a) });
    tokio::task::spawn_blocking(|| jenkins::env(false));
    tokio::spawn(review::run(app.clone()));
    tokio::spawn(review_run::run(app.clone()));
    tokio::spawn(pagewatch::run(app.clone()));
    tokio::spawn(ext::serve(app.clone()));
    tokio::spawn(follow::run(app.clone()));
    tokio::spawn(plugins::start_all(app.clone()));
    tokio::spawn(plugins::run_events(app.clone()));
    tokio::spawn(plugin_git::run(app.clone()));
    tokio::spawn(ops::idle_reaper(app.clone()));
    let push = std::sync::Arc::new(push::Push::load(&data, ntfy)?);
    tokio::spawn(push::run(app.clone(), push.clone()));
    let token = web::token(&data)?;
    let router = web::router(web::Web { app: app.clone(), token: std::sync::Arc::new(token), push, failures: Default::default() });
    let mut listeners = vec![];
    for addr in &bind {
        let tcp = tokio::net::TcpListener::bind(addr).await.map_err(|e| anyhow::anyhow!("listen on {addr}: {e}"))?;
        tracing::info!("awak {} serving http://{addr} (claude: {})", update::CURRENT, app.claude);
        listeners.push(tcp);
    }
    tracing::info!("sign in with the token from `awak token`");
    let socket = app.socket.clone();
    let stop = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending().await } } => {}
        }
    };
    let (tx, _) = tokio::sync::broadcast::channel::<()>(1);
    let mut servers = tokio::task::JoinSet::new();
    for tcp in listeners {
        let (router, mut rx) = (router.clone(), tx.subscribe());
        servers.spawn(async move {
            axum::serve(tcp, router)
                .with_graceful_shutdown(async move {
                    let _ = rx.recv().await;
                })
                .await
        });
    }
    let res = tokio::select! {
        _ = stop => Ok(()),
        r = servers.join_next() => match r {
            Some(Ok(r)) => r,
            Some(Err(e)) => Err(std::io::Error::other(e)),
            None => Ok(()),
        },
    };
    let _ = tx.send(());
    while servers.join_next().await.is_some() {}
    let _ = std::fs::remove_file(socket);
    res.map_err(Into::into)
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
/// Starts `awak open --foreground` in a new session (so closing the terminal
/// does not end it), with its output in awak.log, and returns.
fn detach() -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    let socket = socket();
    if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
        println!("awak is already running.");
        return Ok(());
    }
    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("awak.log"))?;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(["open", "--foreground"])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    // SAFETY: setsid is async-signal-safe; it only detaches the child from
    // this terminal's session.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    println!("awak started (pid {}). Log: {}", child.id(), dir.join("awak.log").display());
    Ok(())
}

fn me() -> Option<String> {
    std::env::var("AWAK_WORKSPACE").ok()
}

async fn call(req: Value) -> anyhow::Result<Value> {
    ipc::call(&socket(), req).await
}

async fn client(cmd: Cmd) -> anyhow::Result<()> {
    match cmd {
        Cmd::Plugin { cmd } => match cmd {
            PluginCmd::Install { .. } | PluginCmd::Find { .. } => unreachable!("handled before"),
            PluginCmd::Update { name, all, force } => {
                let r = call(json!({"op": "plugin", "do": "update", "name": name, "all": all, "force": force})).await?;
                if r.as_array().is_none_or(|a| a.is_empty()) {
                    println!("No plugins from git.");
                }
                for o in r.as_array().into_iter().flatten() {
                    print_outcome(o);
                }
            }
            PluginCmd::Source { name, git_ref, auto_update } => {
                let r = call(json!({"op": "plugin", "do": "source", "name": name, "ref": git_ref, "auto_update": auto_update.map(|a| a == "on")})).await?;
                print_outcome(&r);
            }
            PluginCmd::List => {
                let list = call(json!({"op": "plugin", "do": "list"})).await?;
                if list.as_array().is_none_or(|a| a.is_empty()) {
                    println!("No plugins. Install one: awak plugin install <folder>");
                }
                for p in list.as_array().into_iter().flatten() {
                    let err = p["error"].as_str().filter(|e| !e.is_empty()).map(|e| format!("  ({e})")).unwrap_or_default();
                    println!("{:<16} {:<8} {}{err}", p["name"].as_str().unwrap_or(""), p["info"]["version"].as_str().unwrap_or(""), p["status"].as_str().unwrap_or(""));
                    if let Ok(src) = serde_json::from_value::<plugin_git::Source>(p["source"].clone()) {
                        println!("{:<16} {}", "", source_line(&src));
                    }
                }
            }
            PluginCmd::Restart { name } => {
                call(json!({"op": "plugin", "do": "restart", "name": name})).await?;
                println!("Restarted {name}.");
            }
            PluginCmd::Remove { name } => {
                call(json!({"op": "plugin", "do": "remove", "name": name})).await?;
                println!("Removed {name}.");
            }
        },
        Cmd::List => {
            let list = call(json!({"op": "list"})).await?;
            let mine = me();
            for w in list.as_array().into_iter().flatten() {
                let you = if mine.as_deref() == w["id"].as_str() { " (you)" } else { "" };
                let activity = w["activity"].as_str().unwrap_or("");
                let preview = w["preview"].as_str().unwrap_or("").replace('\n', " ");
                println!(
                    "{:<20} {:<8} {:<8} {}{}\n    {}",
                    w["name"].as_str().unwrap_or(""),
                    w["status"].as_str().unwrap_or(""),
                    w["kind"].as_str().unwrap_or(""),
                    w["cwd"].as_str().unwrap_or(""),
                    you,
                    if activity.is_empty() { preview } else { activity.to_string() },
                );
            }
        }
        Cmd::Status { json, all } => {
            let r = call(json!({"op": "status", "workspace": me(), "all": all})).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r["report"])?);
            } else {
                println!("{}", r["text"].as_str().unwrap_or(""));
            }
        }
        Cmd::Send { target, text, wait, timeout } => {
            let text = joined_or_stdin(text)?;
            let r = call(json!({"op": "send", "target": target, "text": text, "from": me(),
                                "wait": wait, "timeout": timeout}))
            .await?;
            match r["reply"].as_str() {
                Some(reply) => println!("{reply}"),
                None => println!("sent to {}", r["workspace"].as_str().unwrap_or(&target)),
            }
        }
        Cmd::Read { target, n, screen } => {
            let r = call(json!({"op": "read", "target": target, "n": n, "screen": screen})).await?;
            if let Some(s) = r["screen"].as_str() {
                println!("{s}");
            } else {
                for t in r["replies"].as_array().into_iter().flatten() {
                    println!("{}\n", t.as_str().unwrap_or(""));
                }
                eprintln!("({} is {})", r["workspace"].as_str().unwrap_or(""), r["status"].as_str().unwrap_or(""));
            }
        }
        Cmd::New { name, cwd, crew, pin, worktree, no_worktree, prompt } => {
            let cwd = std::fs::canonicalize(&cwd).map(|p| p.display().to_string()).unwrap_or(cwd);
            let r = call(json!({"op": "new_job", "name": name, "cwd": cwd, "crew": crew, "prompt": prompt.join(" "), "from": me(), "pin": pin, "worktree": worktree_flag(worktree, no_worktree)})).await?;
            println!("Job {} \"{}\" on {}'s board{}", r["id"].as_str().unwrap_or(""), r["title"].as_str().unwrap_or(""), r["board"].as_str().unwrap_or(""), if pin { ", pinned to the sidebar" } else { "" });
        }
        Cmd::Ask { cwd, model, mode, timeout, prompt } => {
            let cwd = std::fs::canonicalize(&cwd).map(|p| p.display().to_string()).unwrap_or(cwd);
            let prompt = joined_or_stdin(prompt)?;
            let r = call(json!({"op": "ask", "cwd": cwd, "model": model, "mode": mode, "prompt": prompt,
                                "timeout": timeout, "from": me()}))
            .await?;
            println!("{}", r["reply"].as_str().unwrap_or(""));
        }
        Cmd::Crew => {
            let list = call(json!({"op": "crew"})).await?;
            let rows = list.as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                println!("No crew yet. Hire someone in the awak window.");
            }
            for c in rows {
                println!(
                    "{:<12} {:<18} doing {}, backlog {}, review {}\n    memory: {}",
                    c["name"].as_str().unwrap_or(""),
                    c["character"].as_str().unwrap_or(""),
                    c["doing"],
                    c["backlog"],
                    c["review"],
                    c["memory"].as_str().unwrap_or(""),
                );
            }
        }
        Cmd::Job { cmd: JobCmd::Adopt { chat, crew, title } } => {
            let j = call(json!({"op": "job_adopt", "crew": crew, "from": me(), "chat": chat, "title": title})).await?;
            println!("{} is now job {} ({}) on the crew board", chat, j["id"].as_str().unwrap_or(""), j["column"].as_str().unwrap_or(""));
        }
        Cmd::Job { cmd: JobCmd::Add { title, prompt, crew, pin, worktree, no_worktree, budget } } => {
            let j = call(json!({"op": "job_add", "crew": crew, "from": me(), "title": title, "prompt": prompt.join(" "), "pin": pin, "worktree": worktree_flag(worktree, no_worktree), "budget": budget})).await?;
            let b = j["budget"].as_f64().map(|b| format!(", budget {}", crate::budget::usd(b))).unwrap_or_default();
            println!("added job {} to the backlog{}{b}", j["id"].as_str().unwrap_or(""), if pin { ", pinned to the sidebar" } else { "" });
        }
        Cmd::Job { cmd: JobCmd::Pin { job, off } } => {
            let j = call(json!({"op": "job_pin", "job": job, "pinned": !off})).await?;
            println!("{} \"{}\" {}", j["id"].as_str().unwrap_or(""), j["title"].as_str().unwrap_or(""), if off { "is no longer pinned" } else { "is pinned to the sidebar" });
        }
        Cmd::Usage { why: true, days, chat } => {
            let r = call(json!({"op": "usage_why", "days": days, "chat": chat})).await?;
            println!("Spend by what woke each chat, the last {} days (API prices; share of weighted tokens):", r["days"]);
            let chats = r["chats"].as_array().cloned().unwrap_or_default();
            if chats.is_empty() {
                println!("  no turns in that time");
            }
            for c in chats.iter().take(if chat.is_some() { 1 } else { 10 }) {
                println!("  {}: ${:.2}, {} turns", c["name"].as_str().unwrap_or(""), c["usd"].as_f64().unwrap_or(0.0), c["turns"]);
                for x in c["reasons"].as_array().into_iter().flatten() {
                    let unpriced = x["unpriced"].as_u64().unwrap_or(0);
                    let note = if unpriced > 0 { format!("  ({unpriced} without token data)") } else { String::new() };
                    println!(
                        "    {:<28} {:>4} turns  {:>9}  {:>4.0}%{note}",
                        x["reason"].as_str().unwrap_or(""),
                        x["turns"],
                        format!("${:.2}", x["usd"].as_f64().unwrap_or(0.0)),
                        x["share"].as_f64().unwrap_or(0.0) * 100.0
                    );
                }
            }
        }
        Cmd::Usage { .. } => {
            let r = call(json!({"op": "usage"})).await?;
            let k = |v: &Value| crate::savings::k_tokens(v.as_u64().unwrap_or(0));
            let usd = |v: &Value| format!("${:.2}", v.as_f64().unwrap_or(0.0));
            let u = &r["used"];
            // Dollars and savings are counted from the same day; tokens from the first run.
            let since = r["compare"]["since"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| format!(" since {}", t.with_timezone(&chrono::Local).format("%-d %b"))).unwrap_or_default();
            println!("Used: {} at API prices{since}; {} tokens all time ({} in, {} out, {} read from cache)", usd(&u["usd"]), k(&u["tokens"]), k(&u["tokens_in"]), k(&u["tokens_out"]), k(&u["tokens_cached"]));
            let (cli, mine) = (r["compare"]["cli_usd"].as_f64().unwrap_or(0.0), r["compare"]["awak_usd"].as_f64().unwrap_or(0.0));
            if cli > 0.0 {
                println!("Compared with the bare Claude CLI{since}: ${mine:.2} with awak, about ${cli:.2} without ({:.0}% less, at API prices)", 100.0 * (1.0 - mine / cli));
            }
            for c in r["crew"].as_array().into_iter().flatten() {
                println!("  {:<16} {:>8} tokens  {:>9}", c["name"].as_str().unwrap_or(""), k(&c["tokens"]), usd(&c["usd"]));
            }
            let s = &r["saved"];
            println!("Saved: {} checks done without AI, about {} tokens, {} at API prices", s["checks"], k(&s["tokens"]), usd(&s["usd"]));
            for x in s["kinds"].as_array().into_iter().flatten() {
                println!("  {:<28} {:>6} checks  {:>8} tokens  {:>9}", x["label"].as_str().unwrap_or(""), x["checks"], k(&x["tokens"]), usd(&x["usd"]));
            }
            let est: Vec<&Value> = s["estimates"].as_array().into_iter().flatten().filter(|e| e["usd"].as_f64().unwrap_or(0.0) > 0.0).collect();
            if !est.is_empty() {
                println!("Other savings (estimates, not in the comparison):");
                for x in est {
                    let t = if x["tokens"].as_u64().unwrap_or(0) > 0 { k(&x["tokens"]) } else { "—".into() };
                    println!("  {:<36} {:>8} tokens  {:>9}", x["label"].as_str().unwrap_or(""), t, usd(&x["usd"]));
                }
            }
            if let Some(m) = r["maps"].as_array().filter(|m| !m.is_empty()) {
                println!("Project map: input tokens per turn (new + from cache) before the map was built and since:");
                for x in m {
                    let change = x["change_pct"].as_f64().map(|c| format!(" ({c:+.0}%)")).unwrap_or_default();
                    println!(
                        "  {:<20} {:>8} → {:<8}{change}  {} turns before, {} since {}",
                        x["name"].as_str().unwrap_or(""),
                        k(&x["before"]["input_per_turn"]),
                        k(&x["after"]["input_per_turn"]),
                        x["before"]["turns"],
                        x["after"]["turns"],
                        x["built"].as_str().unwrap_or("")
                    );
                }
            }
            if let Some(j) = r["jobs"].as_array().filter(|j| !j.is_empty()) {
                println!("Recent jobs:");
                for x in j.iter().take(10) {
                    println!("  {:>8} tokens  {:>9}  {} ({})", k(&x["tokens"]), usd(&x["usd"]), x["title"].as_str().unwrap_or(""), x["crew"].as_str().unwrap_or(""));
                }
            }
            // Where each plan window is headed, and the budgets.
            let wins: Vec<(String, &Value)> = r["forecasts"]["accounts"].as_array().into_iter().flatten().flat_map(|a| a["windows"].as_array().into_iter().flatten().map(move |w| (a["name"].as_str().unwrap_or("").to_string(), w))).collect();
            if !wins.is_empty() {
                println!("Forecast (at the current pace):");
                for (name, w) in wins {
                    let said = w["text"].as_str().filter(|t| !t.is_empty()).unwrap_or("no use lately");
                    println!("  {:<16} {:<8} {:>4.0}%  {said}", name, w["tag"].as_str().unwrap_or(""), w["used"].as_f64().unwrap_or(0.0) * 100.0);
                }
            }
            let b = &r["budgets"];
            let money = |v: &Value| crate::budget::usd(v.as_f64().unwrap_or(0.0));
            if let Some(d) = r["forecasts"]["day"].as_object() {
                println!("Day budget: {}", d.get("text").and_then(|t| t.as_str()).unwrap_or(""));
            }
            for c in b["crew"].as_array().into_iter().flatten() {
                let job = if c["job"].is_null() { String::new() } else { format!("{} per job", money(&c["job"])) };
                let day = if c["day"].is_null() { String::new() } else { format!("{} of {} today", money(&c["day_used"]), money(&c["day"])) };
                println!("  {:<16} {}", c["name"].as_str().unwrap_or(""), [job, day].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "));
            }
            for j in b["jobs"].as_array().into_iter().flatten() {
                let state = j["paused"].as_str().map(|p| format!("  {p}")).unwrap_or_default();
                println!("  job {:<40} {} of {}{state}", crate::app::shorten(j["title"].as_str().unwrap_or(""), 40), money(&j["used"]), money(&j["limit"]));
            }
            for p in b["paused"].as_array().into_iter().flatten() {
                println!("  {}: {}", p["name"].as_str().unwrap_or(""), p["text"].as_str().unwrap_or(""));
            }
        }
        Cmd::Posts { app, hours } => {
            let list = call(json!({"op": "posts", "app": app, "hours": hours})).await?;
            if list.as_array().is_none_or(|a| a.is_empty()) {
                println!("Nothing posted in the last {hours} hours.");
            }
            for p in list.as_array().into_iter().flatten() {
                let at = p["at"].as_str().unwrap_or("").get(..16).unwrap_or("").replace('T', " ");
                let text: String = p["text"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect();
                println!("{at} UTC  {:<6} {:<9} {}  —  {text}", p["app"].as_str().unwrap_or(""), p["state"].as_str().unwrap_or(""), p["place"].as_str().unwrap_or(""));
            }
        }
        Cmd::Job { cmd: JobCmd::List { crew } } => {
            let r = call(json!({"op": "job_list", "crew": crew, "from": me()})).await?;
            for b in r["boards"].as_array().into_iter().flatten() {
                println!("{}'s board", b["crew"]["name"].as_str().unwrap_or(""));
                for col in ["backlog", "doing", "review", "done"] {
                    let jobs: Vec<&Value> = b["jobs"].as_array().into_iter().flatten().filter(|j| j["column"] == col).collect();
                    println!("\n{} ({})", col.to_uppercase(), jobs.len());
                    for j in jobs {
                        let failed = if j["failed"] == true { " [failed]" } else { "" };
                        let pin = if j["pinned"] == true { " [pinned]" } else { "" };
                        // Its own branch, and a worktree kept with unsaved work.
                        let tree = &j["tree"];
                        let branch = tree["branch"].as_str().map(|b| format!(" [⎇ {b}]")).unwrap_or_default();
                        let kept = tree["kept"].as_str().filter(|_| tree["removed"] != true).map(|k| format!(" [worktree kept: {k}: {}]", tree["path"].as_str().unwrap_or(""))).unwrap_or_default();
                        println!("  - {}{failed}{pin}{branch}{kept}", j["title"].as_str().unwrap_or(""));
                    }
                }
                println!();
            }
        }
        Cmd::Reply { cmd } => match cmd {
            ReplyCmd::Draft { link, app, place, kind, from, message, text, replied_before, job, job_prompt } => {
                let answers = !from.trim().is_empty() || !message.trim().is_empty();
                let r = call(json!({"op": "reply", "do": "draft", "link": link, "app": app, "place": place, "kind": kind,
                    "from": from, "message": message, "text": text, "replied_before": replied_before, "job": job, "job_prompt": job_prompt, "by": me()}))
                .await?;
                let id = r["reply"]["id"].as_str().unwrap_or("");
                // Neither what it answers nor where it goes: the user cannot
                // tell on the Replies page.
                if !answers && r["reply"]["place"].as_str().is_none_or(|p| p.is_empty()) {
                    eprintln!("Warning: no --from/--message (the message it answers) and no --place (where a new post goes), and the link does not say: the user sees only the link. Pass them next time.");
                }
                match (r["had"] == true, r["send"] == true) {
                    (true, _) => println!("HAD {id}: this message is answered or waiting already ({}); do nothing.", r["reply"]["state"].as_str().unwrap_or("")),
                    (_, true) if r["job_for"].is_string() => println!("SEND {id}: a job for {} is made; post the acknowledgement now, then run `awak reply sent {id}`.", r["job_for"].as_str().unwrap_or("")),
                    (_, true) => println!("SEND {id}: post it now, then run `awak reply sent {id}`. If the user should see it first, do not post it: run `awak reply hold {id}`."),
                    _ => println!("WAIT {id}: the user approves it in awak first; do not post it. Once it is posted, `awak reply list --json` has its own link (posted_link)."),
                }
            }
            ReplyCmd::Sent { id, error, link } => {
                call(json!({"op": "reply", "do": "sent", "id": id, "error": error, "link": link, "by": me()})).await?;
                println!("Recorded.");
            }
            ReplyCmd::Hold { id } => {
                call(json!({"op": "reply", "do": "hold", "id": id})).await?;
                println!("WAIT {id}: the user approves it in awak first; do not post it.");
            }
            ReplyCmd::List { json } => {
                let list = call(json!({"op": "reply", "do": "list"})).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else {
                    for r in list.as_array().into_iter().flatten() {
                        println!("{} {} {} {}", r["id"].as_str().unwrap_or(""), r["state"].as_str().unwrap_or(""), r["link"].as_str().unwrap_or(""), r["from"].as_str().unwrap_or(""));
                    }
                }
            }
        },
        Cmd::Review { cmd } => match cmd {
            ReviewCmd::Start { url } => {
                let r = call(json!({"op": "review", "do": "start", "url": url, "workspace": me()})).await?;
                println!("Reviewing {} ({}, by {}).", r["url"].as_str().unwrap_or(""), r["title"].as_str().unwrap_or(""), r["author"].as_str().unwrap_or("?"));
            }
            ReviewCmd::Result { url, verdict, findings, summary, until } => {
                let r = call(json!({"op": "review", "do": "result", "url": url, "verdict": verdict, "findings": findings, "summary": summary, "until": until})).await?;
                match r["state"].as_str() {
                    Some("waiting") => println!("Recorded. {} stays on the list, waiting for {}; awak tells you when the author pushes or the checks pass. Do not watch or wait yourself.", r["url"].as_str().unwrap_or(""), r["waiting_for"].as_str().unwrap_or("CI")),
                    Some("waiting_fix") => println!("Recorded. awak watches the blocking comments on {} and approves the PR once the author has resolved them all; no review again.", r["url"].as_str().unwrap_or("")),
                    _ => println!("Recorded."),
                }
            }
            ReviewCmd::Request { url, reply_to, again } => {
                let r = call(json!({"op": "review", "do": "request", "url": url, "reply_to": reply_to, "again": again})).await?;
                match (r.as_str(), again) {
                    (Some(chat), true) => println!("Reviewing again: {url} is back in Reviews ({chat})."),
                    (Some(chat), false) => println!("Started: {url} is in Reviews ({chat})."),
                    (None, true) => println!("Not again: that message was acted on already, or {url} is being reviewed now."),
                    (None, false) => println!("Already there: awak has {url} (in Reviews or its history). If this message asks for a re-review, pass --again."),
                }
            }
            ReviewCmd::List { json } => {
                let list = call(json!({"op": "review", "do": "list"})).await?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else {
                    for r in list.as_array().into_iter().flatten() {
                        println!(
                            "{:<11} {}  {}  ({} rounds, last {} UTC)",
                            r["state"].as_str().unwrap_or(""),
                            r["url"].as_str().unwrap_or(""),
                            r["title"].as_str().unwrap_or(""),
                            r["rounds"].as_array().map_or(0, |a| a.len()),
                            r["updated_at"].as_str().unwrap_or("").get(..16).unwrap_or("").replace('T', " ")
                        );
                        if r["run"]["on"] == "jenkins" {
                            println!("            on Jenkins: {} {}", r["run"]["phase"].as_str().unwrap_or(""), r["run"]["link"].as_str().unwrap_or(""));
                        }
                        if r["run"]["phase"] == "failed" {
                            println!("            {}: `awak review local` or `awak review jenkins` with its link (the user's choice)", r["run"]["note"].as_str().unwrap_or("no review came of it"));
                        }
                        if let Some(w) = r["waiting_for"].as_str().filter(|_| r["state"] == "waiting") {
                            println!("            waiting for: {w} (checks: {})", r["checks"].as_str().unwrap_or("?"));
                        }
                        if let Some(h) = r["hold"].as_str() {
                            println!("            needs the user's OK to approve: {h}");
                        }
                        if r["paused"] == true || r["dismissed"] == true {
                            println!("            {}", if r["dismissed"] == true { "taken off the list" } else { "paused" });
                        }
                    }
                }
            }
            ReviewCmd::Hold { url, reason } => {
                call(json!({"op": "review", "do": "hold", "url": url, "reason": reason})).await?;
                println!("Held: {url} waits for the user's OK before it is approved. Tell the user what needs their look, then stop.");
            }
            ReviewCmd::Unhold { url } => {
                call(json!({"op": "review", "do": "unhold", "url": url})).await?;
                println!("No longer waiting for the user's OK: {url}.");
            }
            ReviewCmd::Report => {
                let r = call(json!({"op": "review", "do": "report"})).await?;
                println!("{}", r.as_str().unwrap_or("Nothing to log: every review round is already in a Jira ticket."));
            }
            ReviewCmd::Work => {
                let r = call(json!({"op": "review", "do": "work"})).await?;
                println!("{}", r.as_str().unwrap_or("Nothing since the last log: no jobs, replies, posts or chats."));
            }
            ReviewCmd::Stop { urls } | ReviewCmd::Pause { urls } | ReviewCmd::Resume { urls } if urls.is_empty() => {
                anyhow::bail!("give the pull request links (as `awak review list` shows them)");
            }
            ReviewCmd::Stop { urls } => {
                for u in urls {
                    call(json!({"op": "review", "do": "stop", "url": u})).await?;
                    println!("Stopped: {u} (to History; nothing more is done for it).");
                }
            }
            ReviewCmd::Pause { urls } => {
                for u in urls {
                    call(json!({"op": "review", "do": "pause", "url": u})).await?;
                    println!("Paused: {u} (not watched until resumed).");
                }
            }
            ReviewCmd::Resume { urls } => {
                for u in urls {
                    call(json!({"op": "review", "do": "resume", "url": u})).await?;
                    println!("Resumed: {u}.");
                }
            }
            ReviewCmd::Local { url } => {
                call(json!({"op": "review", "do": "local", "url": url})).await?;
                println!("Reviewing {url} here, in its chat.");
            }
            ReviewCmd::Jenkins { url } => {
                call(json!({"op": "review", "do": "jenkins", "url": url})).await?;
                println!("Trying Jenkins again for {url}.");
            }
            ReviewCmd::Logged { ticket, ids } => {
                let n = call(json!({"op": "review", "do": "logged", "ticket": ticket, "ids": ids})).await?;
                println!("{} rounds marked as logged in {ticket}.", n);
            }
        },
        Cmd::Wait { what, done } => {
            let ws = me().ok_or_else(|| anyhow::anyhow!("awak wait is for agents running in awak (AWAK_WORKSPACE is not set)"))?;
            if done {
                call(json!({"op": "wait", "workspace": ws, "what": "", "done": true})).await?;
                println!("Not waiting any more.");
                return Ok(());
            }
            let what = what.join(" ");
            call(json!({"op": "wait", "workspace": ws, "what": what})).await?;
            println!("Waiting for {}: end your turn now; a message wakes you.", if what.trim().is_empty() { "a message" } else { what.trim() });
        }
        Cmd::Publish { file, title } => {
            let file = std::fs::canonicalize(&file).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
            println!("Sending {} to Claude on the web…", file.display());
            let r = call(json!({"op": "publish", "file": file, "title": title, "workspace": me()})).await?;
            let url = r.as_str().unwrap_or("");
            println!("Sent. Claude on the web publishes it as a private Artifact once the user approves it at {url}; the link shows there and in their artifacts at claude.ai. Tell the user to approve it there.");
        }
        Cmd::Watch { every, stop, page, pr, cmd, until, what } => {
            let ws = me().ok_or_else(|| anyhow::anyhow!("awak watch is for agents running in awak (AWAK_WORKSPACE is not set)"))?;
            let r = call(json!({"op": "watch", "workspace": ws, "every": every, "what": what.join(" "), "stop": stop, "page": page, "pr": pr, "cmd": cmd, "until": until})).await?;
            println!("{}", r.as_str().unwrap_or(""));
        }
        Cmd::Goal { check, done, failed, rounds, every, stop, what } => {
            let ws = me().ok_or_else(|| anyhow::anyhow!("awak goal is for agents running in awak (AWAK_WORKSPACE is not set)"))?;
            let r = call(json!({"op": "goal", "workspace": ws, "what": what.join(" "), "check": check, "done": done, "failed": failed, "rounds": rounds, "every": every, "stop": stop})).await?;
            println!("{}", r.as_str().unwrap_or(""));
        }
        Cmd::Skill { file } => {
            let ws = me().ok_or_else(|| anyhow::anyhow!("awak skill is for agents running in awak (AWAK_WORKSPACE is not set)"))?;
            let text = match file {
                Some(f) => std::fs::read_to_string(&f).map_err(|e| anyhow::anyhow!("reading {}: {e}", f.display()))?,
                None => joined_or_stdin(vec![])?,
            };
            let r = call(json!({"op": "skill", "workspace": ws, "text": text})).await?;
            println!("{}", r.as_str().unwrap_or(""));
        }
        Cmd::Playbook { cmd } => match cmd {
            PlaybookCmd::List | PlaybookCmd::Show { .. } | PlaybookCmd::Export { .. } | PlaybookCmd::Import { .. } => unreachable!("handled before"),
            PlaybookCmd::Run { name, repos, params, crew, model, account, concurrency, pilot } => {
                let mut map = serde_json::Map::new();
                for p in params {
                    let (k, v) = p.split_once('=').ok_or_else(|| anyhow::anyhow!("--param takes name=value (got {p})"))?;
                    map.insert(k.trim().to_string(), json!(v));
                }
                let repos: Vec<String> = repos.into_iter().map(|r| std::fs::canonicalize(&r).map(|p| p.display().to_string()).unwrap_or(r)).collect();
                let r = call(json!({"op": "playbook", "do": "run", "playbook": name, "repos": repos, "params": map, "crew": crew,
                    "model": model, "account": account, "concurrency": concurrency, "pilot": pilot})).await?;
                let n = r["lanes"].as_array().map_or(0, |l| l.len());
                println!("Run {} of {name} on {n} repositor{}: one crew job each, {} at a time{}. `awak playbook status {}` shows how far it got.",
                    r["id"].as_str().unwrap_or(""), if n == 1 { "y" } else { "ies" }, r["concurrency"],
                    if r["pilot"].as_u64().unwrap_or(0) > 0 { format!(", the first {} as a pilot", r["pilot"]) } else { String::new() }, r["id"].as_str().unwrap_or(""));
            }
            PlaybookCmd::Runs => {
                let list: Vec<playbooks::Run> = serde_json::from_value(call(json!({"op": "playbook", "do": "runs"})).await?)?;
                if list.is_empty() {
                    println!("No playbook runs yet.");
                }
                for r in list.iter().rev() {
                    println!("{}  {:<24} {}  {}", r.id, r.playbook.name, r.created_at.with_timezone(&chrono::Local).format("%d %b %H:%M"), r.summary());
                }
            }
            PlaybookCmd::Status { run } => {
                let r: playbooks::Run = serde_json::from_value(call(json!({"op": "playbook", "do": "status", "run": run})).await?)?;
                println!("{} ({}): {}", r.playbook.name, r.id, r.summary());
                if r.pilot_waiting() {
                    println!("The pilot is done: `awak playbook continue {}` runs the rest.", r.id);
                }
                for l in &r.lanes {
                    let marks: String = l.steps.iter().map(|s| match s.state {
                        playbooks::StepState::Done => '✓',
                        playbooks::StepState::Scripted => '⚙',
                        playbooks::StepState::Running => '…',
                        playbooks::StepState::Failed => '✗',
                        playbooks::StepState::Pending => '·',
                    }).collect();
                    let cost = playbooks::cost_line(l.steps.iter().map(|s| s.usd).sum::<f64>().max(l.usd), l.tokens.max(l.steps.iter().map(|s| s.tokens).sum()), r.playbook.learned.as_ref());
                    println!("  {marks}  {:<8} {}  {cost}", format!("{:?}", l.state).to_lowercase(), l.repo);
                }
            }
            PlaybookCmd::Ok { run, repo } => {
                let r = call(json!({"op": "playbook", "do": "ok", "run": run, "repo": repo})).await?;
                println!("{} repositor{} go on.", r["approved"], if r["approved"] == 1 { "y" } else { "ies" });
            }
            PlaybookCmd::Continue { run } => {
                let r = call(json!({"op": "playbook", "do": "continue", "run": run})).await?;
                println!("The other {} repositories go, as the run has room.", r["started"]);
            }
            PlaybookCmd::Stop { run } => {
                call(json!({"op": "playbook", "do": "stop", "run": run})).await?;
                println!("Stopped.");
            }
            PlaybookCmd::Suggestions => {
                let list = call(json!({"op": "playbook", "do": "suggestions"})).await?;
                if list.as_array().is_none_or(|a| a.is_empty()) {
                    println!("No repetitive work noticed yet.");
                }
                for s in list.as_array().into_iter().flatten() {
                    println!("{}\n    learn it in the awak window: Knowledge → Playbooks", s["line"].as_str().unwrap_or(""));
                }
            }
            PlaybookCmd::Draft { dir } => {
                let ws = me().ok_or_else(|| anyhow::anyhow!("awak playbook draft is for agents running in awak (AWAK_WORKSPACE is not set)"))?;
                let dir = std::fs::canonicalize(&dir).map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?;
                let r = call(json!({"op": "playbook", "do": "draft", "workspace": ws, "dir": dir})).await?;
                println!("{}", r.as_str().unwrap_or(""));
            }
        },
        Cmd::Notify { title, text } => {
            let text = joined_or_stdin(text)?;
            call(json!({"op": "notify", "title": title, "text": text, "workspace": me()})).await?;
        }
        Cmd::Interrupt { target } => {
            call(json!({"op": "interrupt", "target": target})).await?;
        }
        Cmd::Hook { event } => {
            // Never fail or block Claude Code: report and exit 0.
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            // Except the guard: a refused call exits 2 with why (Claude sees it).
            if event == "guard" || event == "guard-chat" {
                let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
                let (tool, input) = (payload["tool_name"].as_str().unwrap_or(""), &payload["tool_input"]);
                let why = leak::guard(tool, input, payload["cwd"].as_str().unwrap_or(""))
                    .or_else(|| privacy::guard(tool, input, payload["cwd"].as_str().unwrap_or(""), &privacy::home()))
                    .or_else(|| (event == "guard-chat").then(|| browser::guard(tool, input)).flatten());
                if let Some(why) = why {
                    eprintln!("{why}");
                    std::process::exit(2);
                }
                return Ok(());
            }
            if let Some(ws) = me() {
                let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
                let answer = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    call(json!({"op": "hook", "workspace": ws, "event": event, "payload": payload})),
                )
                .await;
                // Printed on a prompt, Claude reads it with the prompt.
                if let ("prompt", Ok(Ok(v))) = (event.as_str(), answer)
                    && let Some(t) = v["context"].as_str()
                {
                    println!("{t}");
                }
            }
        }
        Cmd::Open { .. } | Cmd::Install { .. } | Cmd::Update { .. } | Cmd::Serve { .. } | Cmd::Token | Cmd::Backup { .. } | Cmd::Restore { .. } | Cmd::Mcp | Cmd::McpControl { .. } | Cmd::Map { .. } | Cmd::PtyHost { .. } | Cmd::Pty { .. } => {
            unreachable!()
        }
    }
    Ok(())
}

/// `awak mcp`: a minimal MCP server over stdio (JSON-RPC, one message per
/// line): `search`, the project map's tools, the background browser's and
/// plugins' tools, answered by the running app.
async fn mcp() -> anyhow::Result<()> {
    mcp_loop(&socket(), me(), tokio::io::stdin(), tokio::io::stdout()).await
}

/// The MCP server's loop, over any reader and writer (tests drive it
/// without a process), asking the app at `sock` for workspace `ws`.
async fn mcp_loop(
    sock: &std::path::Path,
    ws: Option<String>,
    input: impl tokio::io::AsyncRead + Unpin,
    mut out: impl tokio::io::AsyncWrite + Unpin,
) -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut lines = BufReader::new(input).lines();
    let call = |req: Value| ipc::call(sock, req);
    let me = || ws.clone();
    let tool = json!({
        "name": "search",
        "description": "Keyword search over this workspace's folder, the user's knowledge folders and crew memory. \
Returns the best matching file chunks with line numbers. Use it before broad grep/glob or reading many files; \
query with identifiers, error messages, file names or a few distinctive words.",
        "inputSchema": {"type": "object", "properties": {
            "query": {"type": "string", "description": "Words to look for"},
            "limit": {"type": "integer", "description": "How many chunks (default 8, at most 30)"},
            "scope": {"type": "string", "enum": ["all", "workspace", "knowledge"],
                      "description": "workspace: this folder only; knowledge: the user's knowledge folders; all (default)"}
        }, "required": ["query"]}
    });
    while let Some(line) = lines.next_line().await? {
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = req.get("id").cloned() else { continue }; // notifications
        let result = match req["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "awak", "version": update::CURRENT},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                // The app says which: search (if on) and plugins' tools.
                let mut tools = vec![];
                match call(json!({"op": "mcp_tools"})).await {
                    Ok(v) => {
                        for t in v["tools"].as_array().into_iter().flatten() {
                            if t["name"] == "search" {
                                tools.push(tool.clone());
                            } else if let Some(d) = map::tool_defs().into_iter().find(|d| d["name"] == t["name"]) {
                                tools.push(d);
                            } else {
                                tools.push(t.clone());
                            }
                        }
                    }
                    Err(_) => tools.push(tool.clone()),
                }
                Ok(json!({"tools": tools}))
            }
            "tools/call" if matches!(req["params"]["name"].as_str(), Some("browser_open" | "browser_run" | "browser_type" | "browser_click" | "browser_reset" | "browser_attach" | "browser_post" | "browser_screenshot")) => {
                let a = &req["params"]["arguments"];
                let r = call(json!({"op": req["params"]["name"], "url": a["url"], "js": a["js"], "text": a["text"], "send": a["send"], "target": a["target"], "path": a["path"], "wait": a["wait_seconds"], "workspace": me()})).await;
                Ok(match r {
                    Ok(v) => json!({"content": [{"type": "text", "text": v.as_str().unwrap_or("")}]}),
                    Err(e) => json!({"content": [{"type": "text", "text": format!("background browser: {e}")}], "isError": true}),
                })
            }
            "tools/call" if req["params"]["name"].as_str().is_some_and(|n| map::TOOLS.contains(&n)) => {
                let r = call(json!({"op": "map", "workspace": me(), "tool": req["params"]["name"], "arguments": req["params"]["arguments"]})).await;
                Ok(match r {
                    Ok(v) => json!({"content": [{"type": "text", "text": v["text"].as_str().unwrap_or("")}]}),
                    Err(e) => json!({"content": [{"type": "text", "text": format!("project map: {e}")}], "isError": true}),
                })
            }
            "tools/call" if req["params"]["name"].as_str().is_some_and(|n| n.contains("__")) => {
                let r = call(json!({"op": "plugin_call", "tool": req["params"]["name"], "arguments": req["params"]["arguments"], "workspace": me()})).await;
                Ok(r.unwrap_or_else(|e| json!({"content": [{"type": "text", "text": format!("plugin tool failed: {e}")}], "isError": true})))
            }
            "tools/call" => {
                let a = &req["params"]["arguments"];
                let r = call(json!({"op": "rag_search", "workspace": me(), "query": a["query"].as_str().unwrap_or(""),
                                    "k": a["limit"].as_u64().unwrap_or(8), "scope": a["scope"].as_str().unwrap_or("all")}))
                .await;
                Ok(match r {
                    Ok(v) => json!({"content": [{"type": "text", "text": v["text"].as_str().unwrap_or("")}]}),
                    Err(e) => json!({"content": [{"type": "text", "text": format!("search failed: {e}")}], "isError": true}),
                })
            }
            m => Err(json!({"code": -32601, "message": format!("unknown method {m}")})),
        };
        let reply = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        out.write_all(format!("{reply}\n").as_bytes()).await?;
        out.flush().await?;
    }
    Ok(())
}

/// `awak map`: the project map from the terminal, straight from its file.
fn map_cli(folder: &std::path::Path, cmd: MapCmd) -> anyhow::Result<()> {
    let data = data_dir();
    let root = map::root_of(folder).ok_or_else(|| anyhow::anyhow!("{}: not a folder awak maps (the home folder is too broad)", folder.display()))?;
    let cwd = folder.display().to_string();
    let ask = |tool: &str, args: Value| -> anyhow::Result<()> {
        println!("{}", map::call(&data, &cwd, tool, &args)?.trim_end());
        Ok(())
    };
    match cmd {
        MapCmd::Build => println!("{}", serde_json::to_string_pretty(&map::update(&data, &root)?)?),
        MapCmd::Stats => {
            map::fresh(&data, &root)?;
            println!("{}", serde_json::to_string_pretty(&map::stats(&data, &root)?)?);
        }
        MapCmd::Brief => {
            map::fresh(&data, &root)?;
            let c = map::open(&map::db_path(&data, &root))?;
            println!("{}", map::meta(&c, "brief").unwrap_or_default().trim_end());
        }
        MapCmd::Tree { path } => ask("project_map", json!({"path": path}))?,
        MapCmd::Find { name, kind, limit } => ask("find_symbol", json!({"name": name, "kind": kind, "limit": limit}))?,
        MapCmd::Outline { file } => ask("outline", json!({"file": file}))?,
        MapCmd::Uses { target } => ask("who_uses", json!({"target": target}))?,
    }
    Ok(())
}

fn joined_or_stdin(words: Vec<String>) -> anyhow::Result<String> {
    if words.is_empty() || words == ["-"] {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(words.join(" "))
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn update_takes_beta_and_channel() {
        let parse = |a: &[&str]| Cli::try_parse_from([&["awak", "update"], a].concat());
        assert!(matches!(parse(&["--beta"]).unwrap().cmd, Some(Cmd::Update { beta: true, channel: None, .. })));
        assert!(matches!(parse(&["--channel", "beta"]).unwrap().cmd, Some(Cmd::Update { beta: false, channel: Some(c), .. }) if c == "beta"));
        assert!(matches!(parse(&["--channel", "stable"]).unwrap().cmd, Some(Cmd::Update { channel: Some(c), .. }) if c == "stable"));
        assert!(parse(&["--channel", "nightly"]).is_err());
        assert!(parse(&["--beta", "--channel", "stable"]).is_err());
        assert!(matches!(parse(&[]).unwrap().cmd, Some(Cmd::Update { beta: false, channel: None, check: false, force: false })));
    }
}
