//! Shared state: workspaces, live processes, the event bus and persistence.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::agent::Agent;
use crate::chat::ChatProc;
use crate::sched::Schedule;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Claude in stream-json mode, rendered as a chat.
    #[default]
    Chat,
    /// Claude's own TUI in awak's terminal host, rendered with xterm.js.
    Terminal,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// No process running.
    Stopped,
    /// Process running, waiting for a prompt.
    Idle,
    /// Claude is working on a turn.
    Working,
    /// Claude needs the human (permission prompt, question).
    Waiting,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub kind: Kind,
    #[serde(default)]
    pub model: Option<String>,
    /// How hard Claude thinks (ops::EFFORTS); None: the setting for this
    /// kind of chat (effort_of).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub permission_mode: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub unread: u32,
    /// Last reply, shortened, shown in the sidebar.
    #[serde(default)]
    pub preview: String,
    /// What Claude is doing right now ("Writing hello.txt").
    #[serde(default)]
    pub activity: String,
    /// Open permission requests (chat workspaces).
    #[serde(default)]
    pub pending: Vec<Value>,
    #[serde(default)]
    pub branch: Option<String>,
    /// A one-time prompt: Claude exits after replying, and the sidebar lists
    /// it under "Quick prompts" instead of with the workspaces.
    #[serde(default)]
    pub oneshot: bool,
    /// Extra system prompt (crew members and their workers).
    #[serde(default)]
    pub persona: String,
    /// Crew member this workspace belongs to (their desk or a job worker).
    #[serde(default)]
    pub crew: Option<String>,
    /// The job this worker runs.
    #[serde(default)]
    pub job: Option<String>,
    /// Claude account (see `Account`); None: the default login (~/.claude).
    #[serde(default)]
    pub account: Option<String>,
    /// Tokens in Claude's context after the last reply (prompt, history,
    /// cache), to see when a fresh conversation would be cheaper.
    #[serde(default)]
    pub context_tokens: u64,
    /// Hidden from the lists (folded under "Archived"); not deleted.
    #[serde(default)]
    pub archived: bool,
    /// A code review's chat (or the daily review log): listed under
    /// Reviews, not with the workspaces.
    #[serde(default)]
    pub review: bool,
    /// Its folder has its own Claude settings that its account has not
    /// trusted (Claude ignores them): the chat asks (trust.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask_trust: bool,
    /// Moving to this account (compacting first): its account can not be
    /// changed meanwhile, and the chat shows the steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving_to: Option<String>,
    /// The chat's recent messages as awak has them, for the fresh
    /// conversation it goes on in after an account move found only an
    /// older copy of its own: sent with its next message, then cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    /// Claude in Chrome for this chat (`claude --chrome`): review chats, to
    /// post where no Slack/Teams tool is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chrome: bool,
    /// A terminal workspace shown as a chat (follow.rs): Remote Control
    /// with the chat view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat_view: bool,
    /// The crew's shared memory (TEAM.md) changed since this crew chat last
    /// heard: it is told before its next message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub team_stale: bool,
    /// The agent ended its turn waiting for something that will message it
    /// (`awak wait`): not done (a job stays in progress) until a message comes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// It checks something again later (`awak watch`, or a timer of
    /// Claude's own): when, e.g. "next 14:13". Not done meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watching: Option<String>,
    /// Stopped by a usage limit, to carry on by itself once an account has
    /// room (ops::resume_after_limit). Its own flag: the status line it
    /// shows is rewritten by other things (a watch's next check).
    #[serde(default)]
    pub limit_paused: bool,
    /// awak chose its account ("auto", or a move at a limit or cap): the
    /// one it was on first, or "auto". With accounts_in_order it goes back
    /// up the order once there is plan again (App::back_to). None: the user
    /// chose, it stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roams: Option<String>,
    /// The model it had on each agent it left ("Claude", "Codex"…): taken
    /// up again when it goes back to that agent.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub models_left: HashMap<String, Option<String>>,
    /// Paused at a budget (budget.rs): it starts no new turn until the user
    /// raises it, lets it go on once, or stops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_pause: Option<crate::budget::Pause>,
    /// MCP servers this chat's Claude could not use when it started: (name,
    /// "needs-auth" | "failed" | "missing"); the chat says how to connect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_issues: Vec<(String, String)>,
    /// MCP servers the user said "Not now" to here: not shown again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_dismissed: Vec<String>,
    /// Why Claude could not go on (the usage limit, sign-in, billing, an API
    /// error, a crash), for the sidebar; cleared by the next message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Started with Claude's Remote Control (terminal workspaces): it shows
    /// in the Claude app and at claude.ai/code.
    #[serde(default)]
    pub remote_control: bool,
    /// The session's Remote Control address, as Claude printed it.
    #[serde(default)]
    pub remote_url: Option<String>,
    /// Its name in the Claude app: unique, with the date and time it started
    /// ("awak · inbox · 17 Dec 11:50"). Claude cannot reattach to one, so
    /// each start makes a new session there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_name: Option<String>,
    /// Earlier sessions of this chat still in the Claude app, to be named to
    /// the user (to archive there) when the next one is up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_old: Vec<String>,
    /// The user trusts this workspace: awak allows every action without
    /// asking (Claude's questions and plan approvals still wait).
    #[serde(default)]
    pub trusted: bool,
    /// What the user allowed here for good ("Always allow … here"): see
    /// readonly::allowed_by.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Tokens used, summed over every turn (from Claude's own reports):
    /// input (including newly cached), output, and input read from cache
    /// (much cheaper).
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub tokens_cached: u64,
    /// Of tokens_in, those newly written to the cache (priced higher).
    #[serde(default)]
    pub tokens_cache_write: u64,
    /// What those tokens would cost at Anthropic's API prices (cost.rs),
    /// summed over every turn: for comparison, the plan is not billed so.
    #[serde(default)]
    pub api_usd: f64,
    /// The model Claude last reported for this chat (its init).
    #[serde(default)]
    pub last_model: String,
    /// Tokens this chat's compactions removed: each later turn would have
    /// read them again (savings.rs, an estimate).
    #[serde(default)]
    pub compacted_away: u64,
    #[serde(default)]
    pub saved_compact: u64,
    #[serde(default)]
    pub saved_compact_usd: f64,
    /// A job on the cheaper sub-agent model: what its turns would have cost
    /// more on its crew member's model.
    #[serde(default)]
    pub saved_model_usd: f64,
    /// How often this agent used the awak search tool, and grep-style
    /// searches (grep, rg, find, Grep, Glob): is the search tool used?
    #[serde(default)]
    pub search_calls: u32,
    #[serde(default)]
    pub grep_calls: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// How much of a plan's limits is used, as the agent reports it after each
/// turn. Only subscription logins (Claude Pro/Max, a ChatGPT plan for
/// Codex) report this.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Share of the short window used, 0.0 to 1.0, and when it resets (Unix
    /// seconds): Claude's 5 hours.
    pub five_hour: Option<(f64, i64)>,
    /// The same for the long window: Claude's week.
    pub seven_day: Option<(f64, i64)>,
    /// The windows' lengths in minutes when they are not 5 hours and a week
    /// (other plans: Codex's Free plan has one 30-day window, the long one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_mins: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_mins: Option<u32>,
}

impl Usage {
    /// The short window's name, e.g. "5-hour window".
    pub fn short_name(&self) -> String {
        window_name(self.short_mins.unwrap_or(300))
    }

    /// The short window's tag, e.g. "5 h".
    pub fn short_tag(&self) -> String {
        window_tag(self.short_mins.unwrap_or(300))
    }

    /// The long window's tag, e.g. "week" or "30 days".
    pub fn long_tag(&self) -> String {
        window_tag(self.long_mins.unwrap_or(7 * 24 * 60))
    }

    /// The long window's name, e.g. "week" or "30-day window".
    pub fn long_name(&self) -> String {
        window_name(self.long_mins.unwrap_or(7 * 24 * 60))
    }
}

/// A plan window, short, by its length: "5 h", "week", "30 days".
pub fn window_tag(mins: u32) -> String {
    match mins {
        10_080 => "week".into(),
        1440 => "day".into(),
        m if m >= 1440 && m % 1440 == 0 => format!("{} days", m / 1440),
        m if m >= 60 && m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

/// A plan window by its length: "5-hour window", "week", "30-day window".
pub fn window_name(mins: u32) -> String {
    match mins {
        10_080 => "week".into(),
        m if m >= 1440 && m % 1440 == 0 => format!("{}-day window", m / 1440),
        m if m >= 60 && m % 60 == 0 => format!("{}-hour window", m / 60),
        m => format!("{m}-minute window"),
    }
}

/// A Claude or Codex login. Each account has its own config folder
/// (`CLAUDE_CONFIG_DIR`, or `CODEX_HOME` for Codex), so several plans can
/// be used side by side.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Account {
    pub id: String,
    pub name: String,
    /// Config folder, e.g. ~/.claude-work. Empty: the default (~/.claude,
    /// or ~/.codex for Codex).
    pub config_dir: String,
    /// The agent this is a login of: a chat on this account runs on it.
    #[serde(skip_serializing_if = "Agent::is_claude")]
    pub agent: Agent,
}

/// An MCP server's name as people know it: "plugin:slack:slack" is Slack,
/// "claude.ai Slack" (a claude.ai connector) too.
pub fn mcp_name(name: &str) -> String {
    let base = name.strip_prefix("claude.ai ").unwrap_or(name);
    let base = base.rsplit(':').next().unwrap_or(base);
    if base.contains("chrome") {
        return "Claude in Chrome".into();
    }
    let mut c = base.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// What a chat is about, lower case: its last prompts and its review's
/// post-to link (to tell which MCP servers matter to it).
pub fn chat_topics(app: &App, id: &str) -> String {
    let mut t: String = app.prompts(id).iter().rev().take(3).map(|p| p.0.to_lowercase()).collect::<Vec<_>>().join(" ");
    for r in crate::review::load_from(&app.data).into_iter().filter(|r| r.workspace.as_deref() == Some(id)) {
        t.push(' ');
        t.push_str(&r.reply_to.unwrap_or_default().to_lowercase());
    }
    t
}

/// A server matters to a chat about `about`: its name (or a word of it, as
/// "drive" of Google Drive) is in it.
pub fn mcp_relevant(name: &str, about: &str) -> bool {
    let n = mcp_name(name).to_lowercase();
    // Whole words, and not the generic ones ("docs" of Google Docs is any
    // documentation).
    let said: std::collections::HashSet<&str> = about.split(|c: char| !c.is_alphanumeric()).collect();
    let words: Vec<&str> = n.split_whitespace().filter(|w| w.len() >= 4 && !["claude", "google", "docs", "sheets", "slides", "mail", "chat"].contains(w)).collect();
    about.contains(&n) || words.iter().any(|w| said.contains(w)) || (n == "teams" && said.contains("microsoft"))
}

/// What is wrong with an MCP server in a chat, and how to connect it:
/// (headline, steps). A claude.ai connector is connected at claude.ai.
pub fn mcp_guidance(server: &str, status: &str, account: &str) -> (String, String) {
    let name = mcp_name(server);
    if server.starts_with("claude.ai ") {
        return (
            format!("{name} (a claude.ai connector) is not connected for {account}"),
            format!("Open claude.ai's connector settings signed in as the {account} account, connect {name} there, then send your message again."),
        );
    }
    match status {
        "needs-auth" => (
            format!("{name} is not signed in on {account}"),
            format!("Connect opens Claude for {account} and types /mcp: choose {name}, press Authenticate, and finish the sign-in in the browser. Then send your message again; this chat picks it up from its next start."),
        ),
        "missing" => (
            format!("{name} is not connected"),
            "In Chrome: install the Claude in Chrome extension (Get Claude in Chrome), sign in to it with the same Claude account, and keep Chrome open. Then send your message again.".into(),
        ),
        _ => (
            format!("{name} could not start on {account}"),
            format!("Connect opens Claude for {account} and types /mcp, where {name} shows why (often a sign-in to renew: choose it and Authenticate)."),
        ),
    }
}

/// Messages awak sends a chat by itself (not the user's prompts).
const AWAK_NUDGES: &[&str] = &["Your last account hit its usage limit", "The last account hit its usage limit", "Go on with the task where you stopped"];

/// The default login (~/.claude), always available.
pub const DEFAULT_ACCOUNT: &str = "default";
/// Pick the account with the most plan left when a workspace is created.
pub const AUTO_ACCOUNT: &str = "auto";

/// Defaults for new workspaces and quick prompts (Settings page).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Folder the "New workspace" form starts in; empty: the last one used.
    pub folder: String,
    /// Model; empty: Claude Code's default.
    pub model: String,
    /// Effort for every chat without its own; empty: Claude Code's default.
    pub effort: String,
    pub permission_mode: String,
    pub kind: Kind,
    pub quick_folder: String,
    pub quick_model: String,
    pub quick_permission_mode: String,
    /// Jobs each crew member runs at once.
    pub crew_max_subagents: u8,
    /// Minutes between reminders about jobs waiting for review (0: never).
    pub crew_reminder_minutes: u32,
    /// Extra Claude logins besides the default one.
    pub accounts: Vec<Account>,
    /// Account for new workspaces and crew: an account id, "default" or
    /// "auto". Quick prompts have their own.
    pub account: String,
    pub quick_account: String,
    /// Model for crew members' sub-agents (jobs); empty: the crew member's.
    /// A cheaper model here saves plan usage on routine jobs.
    pub crew_worker_model: String,
    /// Effort for crew jobs; empty: `effort`.
    pub crew_worker_effort: String,
    /// Each crew job in a git repository gets its own branch and worktree
    /// (worktree.rs); crew members and jobs can say otherwise.
    pub job_worktrees: bool,
    /// Stop chat processes idle this long (they resume when used); 0: never.
    pub idle_stop_minutes: u32,
    /// The sidebar's sections, top to bottom (sidebar_order() fills gaps).
    pub sidebar_order: Vec<String>,
    /// Agents whose accounts are folded away under the sidebar ("Codex"…).
    pub plan_groups_closed: Vec<String>,
    /// Plugins in the sidebar and Settings, top to bottom, by name (the
    /// rest after them, by name).
    pub plugin_order: Vec<String>,
    /// The desktop app also serves the web app (as `awak serve` does), on
    /// `serve_bind` (addresses, comma separated).
    pub serve_web: bool,
    pub serve_bind: String,
    /// Give agents the awak `search` tool over the indexed folders, and
    /// the project map's tools (find_symbol, outline, who_uses, project_map).
    pub rag: bool,
    /// Start each chat with a short brief of its repository, made from the
    /// project map without AI (map/answer.rs).
    pub project_brief: bool,
    /// Folders indexed for every agent, besides its own workspace folder.
    pub knowledge: Vec<String>,
    /// A chat whose context is above this many tokens is compacted
    /// (Claude's /compact) before the next message goes in; 0: never.
    pub compact_at_tokens: u64,
    /// Compact a chat (on its old account) before it moves to another one,
    /// so the new account starts from the summary.
    pub compact_on_switch: bool,
    /// Allow read-only actions without asking (readonly.rs): for accounts
    /// that ask before every command. Off unless turned on.
    pub auto_approve_readonly: bool,
    /// Start every terminal workspace with Claude's Remote Control.
    pub remote_control: bool,
    /// Ask agents to run long or possibly hanging shell work in the
    /// background (or in a sub-agent), so they stay free to answer.
    pub keep_free: bool,
    /// When a chat's account hits its usage limit, move the chat to the
    /// account with the most plan left and carry on.
    pub auto_switch_account: bool,
    /// How much of its 5-hour window each account may use, in percent, by
    /// account id (none: 100). Past it, awak moves chats off it (compacting
    /// on it first) and picks it for nothing new: a buffer to compact with,
    /// or plan kept for other work (scheduled jobs).
    pub account_caps: std::collections::HashMap<String, u8>,
    /// The accounts' ids in the order they are listed (the sidebar's plan
    /// bars, menus); ones not named come after, as they were added.
    pub account_order: Vec<String>,
    /// "auto", and a chat moving off an account, take the first account in
    /// that order with plan left, not the one with the most: to spend one
    /// plan (work's) before another.
    pub accounts_in_order: bool,
    /// Antigravity's conversations in memory instead of on disk (Linux; agy_store.rs).
    pub agy_in_memory: bool,
    /// Where an account's chats go when it runs out and no other account of
    /// its agent has room, by account id: another account's id, or "auto"
    /// (the one with the most plan left, of any agent). Not there: they wait.
    pub account_fallback: std::collections::HashMap<String, String>,
    /// The same for each account's week (none: 100). Not set yet (settings
    /// from before it): the 5-hour caps count for the week too, as they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_week_caps: Option<std::collections::HashMap<String, u8>>,
    /// The model an account's new chats start with, by account id; none:
    /// `model` for Claude's, the agent's own default for the others.
    pub account_models: std::collections::HashMap<String, String>,
    /// Their effort; none: `effort`.
    pub account_efforts: std::collections::HashMap<String, String>,
    /// Jira project key used by default (crew jobs' tickets, the review
    /// log); empty: none.
    pub jira_project: String,
    /// Every new crew job finds (or creates) its Jira ticket, unless the
    /// job says otherwise.
    pub jira_for_jobs: bool,
    /// The Jira site tickets are read from when JIRA_URL is not set
    /// ("https://acme.atlassian.net"); empty: the one a chat's links name
    /// (Atlassian Cloud only). The credentials are environment variables
    /// (jira.rs), never settings. Filled in from them at start when empty.
    pub jira_site: String,
    /// The Jira login email (Cloud), when no variable gives it; filled in
    /// from the variables at start when empty.
    pub jira_user: String,
    /// Log the day's code reviews in a Jira ticket (in `jira_project`).
    pub review_log: bool,
    /// When the daily review log runs on weekdays (HH:MM, local).
    pub review_log_time: String,
    /// Labels on the daily work log's ticket (comma separated), to find them.
    pub review_log_labels: String,
    /// Account review chats start on (an id or "auto"); empty: the one for
    /// new workspaces. Pin it to the account where Slack or Teams is signed in.
    pub review_account: String,
    /// The model review chats use (e.g. "opus", "sonnet"); empty: the one
    /// for new work (Model), else Claude Code's default for the account.
    pub review_model: String,
    /// Effort for review chats; empty: `effort`.
    pub review_effort: String,
    /// Where code reviews run: "jenkins" (`jenkins_review_job`; while none
    /// is set, locally) or "local".
    pub review_runner: String,
    /// The address of the Jenkins job that reviews a pull request; empty:
    /// JENKINS_REVIEW_JOB.
    pub jenkins_review_job: String,
    /// The Jenkins user to sign in as; empty: JENKINS_USER. The token is an
    /// environment variable (jenkins.rs), never a setting.
    pub jenkins_user: String,
    /// What it is started with: "NAME=value; …" (jenkins::params).
    pub jenkins_review_params: String,
    /// Where each run is logged: "<repository> <branch>" (run_log.rs);
    /// empty: nowhere.
    pub jenkins_run_log: String,
    /// The model and effort (low, medium, high) of reviews on Jenkins;
    /// empty: Jenkins' own.
    pub jenkins_review_model: String,
    pub jenkins_review_effort: String,
    /// How many places (pages, chats) the window's back and forward buttons
    /// remember; 0: no buttons.
    pub nav_history: u8,
    /// While a review waits for fixes, its chat reads the review's Slack or
    /// Teams thread this often (minutes) and acts on what is new; 0: never.
    pub review_thread_minutes: u32,
    /// A click on a pull request, issue or ticket link in a chat opens it
    /// in the browser; off: in awak, beside the chat. Right-click offers
    /// both either way. (Was `pr_links_in_browser`.)
    #[serde(alias = "pr_links_in_browser")]
    pub items_in_browser: bool,
    /// Look in Slack and Teams for PR reviews asked of the user, and start
    /// each as a review (review::ensure_inbox).
    pub review_inbox: bool,
    /// How often (minutes).
    pub review_inbox_minutes: u32,
    /// Where to look (channels, chats), in words; empty: everywhere.
    pub review_inbox_where: String,
    /// Answer messages that mention the user in Slack and Teams (replies).
    pub auto_reply: bool,
    /// Replies that only answer (no job) are posted right away, in channels
    /// too; off: those wait for approval unless a direct message or a thread
    /// the user wrote in.
    pub auto_send_answers: bool,
    /// Apps (slack, teams) where every reply waits for approval, whatever
    /// else would post it right away.
    pub reply_ask_first: Vec<String>,
    /// Requests for work become jobs for this crew member right away;
    /// empty: they wait for the user (Replies page).
    pub auto_job_crew: String,
    /// Slack checked with its connector by the inbox chat every this many
    /// minutes (a Claude turn each time); 0: only when Teams wakes it.
    pub slack_minutes: u32,
    /// Slack checked (its connector, a Claude turn) every time Teams is,
    /// on the same timer; slack_minutes then does not count.
    pub slack_with_teams: bool,
    /// The folder awak writes the awak for Teams extension to and keeps up
    /// to date (the one Chrome loads); None: ~/Downloads/awak-teams-extension
    /// (ext::dir).
    pub teams_extension_dir: Option<String>,
    /// Automatic backups go here (a synced folder, like iCloud Drive, makes
    /// them reach the next computer); empty: none (backup.rs).
    pub backup_folder: String,
    /// Hours between automatic backups (0: none).
    pub backup_hours: u32,
    /// The inbox chat runs with Claude's Remote Control, so the user can
    /// talk to it from the Claude app on their phone.
    pub inbox_remote_control: bool,
    /// Claude in Chrome (browser control) in every chat, not only reviews.
    pub chrome_in_chats: bool,
    /// Agents read Teams (and other sites the user is signed in to) in a
    /// background browser on a copy of the user's Chrome profile (browser.rs).
    pub background_browser: bool,
    /// Budget for all of awak's work in a day, in dollars at API prices
    /// (budget.rs); 0: none.
    pub day_budget: f64,
    /// Work paused by a day budget goes on by itself after midnight.
    pub budget_resume_next_day: bool,
    /// Warn when a plan's long window (its week) will run out this many
    /// hours or more before it resets, at the current pace; 0: never.
    pub forecast_warn_hours: u32,
    /// Which releases updates offer: "stable" or "beta" (prereleases too;
    /// update.rs).
    pub update_channel: String,
}

impl Workspace {
    /// In a turn now, or waiting for the user: a message for it has to
    /// wait. One waiting for something that will message it (`awak wait`)
    /// is not busy: that message is what it waits for.
    pub fn busy(&self) -> bool {
        (self.status == Status::Working && self.waiting_for.is_none()) || self.status == Status::Waiting
    }
}

/// The sidebar's sections: key and name, in their default order.
pub const SIDEBAR_SECTIONS: [(&str, &str); 4] = [("crew", "Crew"), ("reviews", "Reviews"), ("replies", "Replies"), ("chats", "Concierge and review log")];

impl Settings {
    /// The sidebar's sections in the user's order: unknown keys dropped,
    /// missing ones (a new section) added at their default place's end.
    pub fn sidebar_order(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = vec![];
        for k in &self.sidebar_order {
            if let Some((key, _)) = SIDEBAR_SECTIONS.iter().find(|(key, _)| key == k)
                && !out.contains(key)
            {
                out.push(key);
            }
        }
        for (key, _) in SIDEBAR_SECTIONS {
            if !out.contains(&key) {
                out.push(key);
            }
        }
        out
    }

    /// `names` in the user's plugin order: the ones it names first, the rest
    /// after them by name.
    pub fn plugin_rank(&self, names: &[String]) -> Vec<String> {
        let mut rest: Vec<String> = names.iter().filter(|n| !self.plugin_order.contains(n)).cloned().collect();
        rest.sort();
        self.plugin_order.iter().filter(|n| names.contains(n)).cloned().chain(rest).collect()
    }

    /// The plugin order with `name` moved one place up (`up`) or down,
    /// among `names` (the installed plugins).
    pub fn plugin_moved(&self, names: &[String], name: &str, up: bool) -> Vec<String> {
        let mut o = self.plugin_rank(names);
        if let Some(i) = o.iter().position(|n| n == name) {
            let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < o.len()) };
            if let Some(j) = j {
                o.swap(i, j);
            }
        }
        o
    }

    /// The order with section `i` moved one place up (`up`) or down.
    pub fn sidebar_moved(&self, i: usize, up: bool) -> Vec<String> {
        let mut o: Vec<String> = self.sidebar_order().into_iter().map(String::from).collect();
        let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < o.len()) };
        if let Some(j) = j
            && i < o.len()
        {
            o.swap(i, j);
        }
        o
    }
}

/// Accounts in the order set (Settings::account_order).
pub fn in_order(all: &mut [Account], order: &[String]) {
    all.sort_by_key(|a| order.iter().position(|o| *o == a.id).unwrap_or(order.len()));
}

/// The order with the one at `i` moved one up or down.
pub fn moved(all: &[Account], i: usize, up: bool) -> Vec<String> {
    let mut ids: Vec<String> = all.iter().map(|a| a.id.clone()).collect();
    let to = if up { i.checked_sub(1) } else { Some(i + 1) };
    if let Some(to) = to.filter(|t| *t < ids.len() && i < ids.len()) {
        ids.swap(i, to);
    }
    ids
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            folder: String::new(),
            model: String::new(),
            effort: String::new(),
            permission_mode: "default".into(),
            kind: Kind::Chat,
            quick_folder: String::new(),
            quick_model: String::new(),
            quick_permission_mode: "default".into(),
            crew_max_subagents: 3,
            crew_reminder_minutes: 30,
            accounts: vec![],
            account: DEFAULT_ACCOUNT.into(),
            quick_account: DEFAULT_ACCOUNT.into(),
            crew_worker_model: String::new(),
            crew_worker_effort: String::new(),
            job_worktrees: true,
            idle_stop_minutes: 30,
            sidebar_order: vec![],
            plan_groups_closed: vec![],
            plugin_order: vec![],
            serve_web: false,
            serve_bind: "127.0.0.1:3200".into(),
            rag: true,
            project_brief: true,
            knowledge: vec![],
            compact_at_tokens: 150_000,
            compact_on_switch: true,
            auto_approve_readonly: false,
            remote_control: false,
            keep_free: true,
            auto_switch_account: true,
            account_caps: Default::default(),
            account_order: vec![],
            accounts_in_order: false,
            account_fallback: Default::default(),
            agy_in_memory: false,
            account_week_caps: None,
            account_models: Default::default(),
            account_efforts: Default::default(),
            jira_project: String::new(),
            jira_for_jobs: false,
            jira_site: String::new(),
            jira_user: String::new(),
            review_log: false,
            review_log_time: "17:30".into(),
            review_log_labels: "awak-work-log".into(),
            review_account: String::new(),
            review_model: String::new(),
            review_effort: String::new(),
            review_runner: "jenkins".into(),
            jenkins_review_job: String::new(),
            jenkins_user: String::new(),
            jenkins_review_params: "PR_URL={pr_url}; HEAD_SHA={head}; MODEL={model}; EFFORT={effort}".into(),
            jenkins_run_log: String::new(),
            jenkins_review_model: "opus".into(),
            jenkins_review_effort: "medium".into(),
            nav_history: 3,
            chrome_in_chats: false,
            background_browser: false,
            review_thread_minutes: 30,
            items_in_browser: false,
            review_inbox: false,
            review_inbox_minutes: 5,
            review_inbox_where: String::new(),
            auto_reply: false,
            auto_send_answers: false,
            reply_ask_first: vec![],
            auto_job_crew: String::new(),
            slack_minutes: 0,
            slack_with_teams: true,
            teams_extension_dir: None,
            backup_folder: String::new(),
            backup_hours: 24,
            inbox_remote_control: true,
            day_budget: 0.0,
            budget_resume_next_day: true,
            forecast_warn_hours: 12,
            update_channel: "stable".into(),
        }
    }
}

/// Credentials that would make Claude bill an API account instead of the
/// user's Claude plan. awak removes them unless AWAK_USE_API_KEY=1.
pub const API_KEY_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

pub fn use_api_key() -> bool {
    std::env::var("AWAK_USE_API_KEY").is_ok_and(|v| v == "1" || v == "true")
}

/// Messages pushed to every browser over /ws (and used internally).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Out {
    /// A workspace changed.
    Ws { ws: Workspace },
    Del { id: String },
    /// A stored transcript event.
    Ev { id: String, ev: Value },
    /// Streaming text, not stored.
    Delta { id: String, text: String },
    /// `urgent`: the agent waits for the user (a permission, a question).
    Notify { id: Option<String>, title: String, body: String, urgent: bool },
    Scheds { list: Vec<Schedule> },
    /// Plan usage reported by Claude (subscription logins only).
    Usage { usage: Usage },
    /// Plan usage of one account.
    AccountUsage { account: String, usage: Usage },
    /// Crew members and their jobs changed.
    Crews { crews: Vec<crate::crew::Crew>, jobs: Vec<crate::crew::Job> },
    /// A turn finished; `text` is the final reply.
    Done { id: String, text: String },
    /// Plugins changed (started, stopped, sidebar items, settings).
    Plugins { list: Vec<crate::plugins::View> },
    /// Code reviews changed.
    Reviews { list: Vec<crate::review::Review> },
    /// Auto replies changed.
    Replies { list: Vec<crate::replies::Reply> },
    /// Everything posted in Slack and Teams (posts.rs).
    Posts { list: Vec<crate::posts::Post> },
    /// What awak's background browser is doing right now (empty: nothing),
    /// for the inbox line and the Slack/Teams Test.
    BrowserStep { text: String },
    /// Watched pages changed (looked at, a problem, added or removed).
    Watches { list: Vec<crate::pagewatch::PageWatch> },
    /// Skill drafts changed (one handed over, saved or discarded).
    Skills { drafts: Vec<crate::skills::Draft> },
    /// Playbook runs, drafts waiting for review, or the repetitive work
    /// awak noticed changed (playbooks.rs, learn.rs).
    Playbooks { runs: Vec<crate::playbooks::Run>, drafts: Vec<crate::learn::Draft>, suggestions: Vec<crate::learn::Suggestion> },
    /// A chat's log was rewritten (replies filled in at their place): views
    /// load it again.
    Reload { id: String },
    /// A plugin asks for one of its pages to be fetched again.
    PluginPage { plugin: String, page: String },
    /// Where each account's plan windows and the day budget are headed
    /// (budget::forecasts).
    Forecasts { forecasts: Value },
}

pub struct App {
    pub data: PathBuf,
    pub socket: PathBuf,
    pub bin: PathBuf,
    pub claude: String,
    /// The Codex command (codex.rs: find).
    pub codex: String,
    /// The Antigravity command (antigravity::find).
    pub agy: String,
    /// PATH for Claude processes: the login shell's PATH, so a GUI started
    /// from Finder or a desktop launcher finds the same tools as a terminal.
    pub path: String,
    pub tx: broadcast::Sender<Out>,
    pub workspaces: Mutex<Vec<Workspace>>,
    pub procs: Mutex<HashMap<String, ChatProc>>,
    /// Each chat's agent processes that have not exited, oldest first: one,
    /// but for a moment while an older one ends (chat::end_others).
    pub living: Mutex<HashMap<String, Vec<u32>>>,
    pub schedules: Mutex<Vec<Schedule>>,
    pub usage: Mutex<Option<Usage>>,
    /// Plan usage per account id.
    pub usages: Mutex<HashMap<String, Usage>>,
    /// Accounts that hit their usage limit, until when (Unix seconds).
    pub limited: Mutex<HashMap<String, i64>>,
    /// Whether each account is signed in, as last checked (ops::check_signins).
    pub signins: Mutex<HashMap<String, bool>>,
    /// The MCP servers (connectors) each account had when a chat last
    /// started on it: account id → server name → status ("connected",
    /// "needs-auth", "failed"…).
    pub connectors: Mutex<HashMap<String, HashMap<String, String>>>,
    pub rag: crate::rag::Rag,
    pub settings: Mutex<Settings>,
    pub crews: Mutex<Vec<crate::crew::Crew>>,
    pub jobs: Mutex<Vec<crate::crew::Job>>,
    /// Playbook runs (playbooks.rs), newest last.
    pub playbook_runs: Mutex<Vec<crate::playbooks::Run>>,
    /// Slash commands per folder, for completion (complete.rs).
    pub commands: Mutex<crate::complete::Commands>,
    /// The models and efforts Antigravity last said it has (models.rs).
    pub agy_has: Mutex<Option<crate::models::Has>>,
    /// Running plugins (plugins.rs).
    pub plugins: crate::plugins::Plugins,
    /// The background browser (browser.rs).
    pub browser: tokio::sync::Mutex<crate::browser::Browser>,
    /// Last event sequence number (microseconds, kept increasing), so a view
    /// that loaded the log from disk can skip events it already has.
    seq: Mutex<u64>,
    /// The desktop window's control channel (gui/control.rs), while a
    /// window is open: requests from `awak mcp-control` that need the UI.
    pub ui: Mutex<Option<tokio::sync::mpsc::UnboundedSender<UiCall>>>,
    /// Budgets and forecasts: samples, spend, turns under way (budget.rs).
    pub budget: crate::budget::State,
    /// Chats whose turn awak's last quit cut off (load): only these are
    /// told to carry on after a restart.
    pub cut_off: Mutex<std::collections::HashSet<String>>,
}

/// A request for the window and where its answer goes.
pub type UiCall = (Value, tokio::sync::oneshot::Sender<Result<Value, String>>);

pub type Shared = Arc<App>;

/// A chat in a turn when awak quit: shown as working (or asking the user
/// mid-turn), or ended with an error as awak quit (its Claude stopped with
/// awak) while its log has a prompt after the last finished turn. Also one
/// whose last turn ended while sub-agents or background shells still ran
/// (an interim result): they stopped with Claude, so their reports never
/// come, even if it also waits for a message (`awak wait`). A turn that had
/// ended (idle, watching, waiting for a message) is not.
fn was_mid_turn(w: &Workspace, data: &Path) -> bool {
    let log = || {
        let text = std::fs::read_to_string(data.join("logs").join(format!("{}.jsonl", w.id))).unwrap_or_default();
        text.lines().rev().take(500).filter_map(|l| serde_json::from_str(l).ok()).collect::<Vec<Value>>()
    };
    match w.status {
        Status::Working => w.waiting_for.is_none() || turn_open(log().iter()),
        Status::Waiting => true,
        Status::Error => turn_open(log().iter()),
        _ => false,
    }
}

/// Whether a log (newest event first) ends inside a turn: a prompt went to
/// Claude after its last finished turn, or the last turn ended with
/// background work still running (an interim result).
pub fn turn_open<'a>(newest_first: impl Iterator<Item = &'a Value>) -> bool {
    for e in newest_first {
        match e["type"].as_str() {
            Some("result") => return e["subtype"] == "interim",
            Some("awak_user") if e["held"] != true => return true,
            _ => {}
        }
    }
    false
}

impl App {
    pub fn load(data: PathBuf, claude: String, path: String) -> anyhow::Result<Self> {
        std::fs::create_dir_all(data.join("logs"))?;
        let mut workspaces: Vec<Workspace> = read_json(&data.join("workspaces.json")).unwrap_or_default();
        let mut cut_off = std::collections::HashSet::new();
        for w in &mut workspaces {
            // Chat processes died with the old server; terminals live on in the host.
            if w.kind == Kind::Chat || !crate::term::alive(&w.id) {
                if was_mid_turn(w, &data) {
                    cut_off.insert(w.id.clone());
                }
                w.status = Status::Stopped;
            }
            w.pending.clear();
            w.activity.clear();
        }
        let schedules: Vec<Schedule> = read_json(&data.join("schedules.json")).unwrap_or_default();
        let settings: Settings = read_json(&data.join("settings.json")).unwrap_or_default();
        let crews: Vec<crate::crew::Crew> = read_json(&data.join("crews.json")).unwrap_or_default();
        let jobs: Vec<crate::crew::Job> = read_json(&data.join("jobs.json")).unwrap_or_default();
        let playbook_runs: Vec<crate::playbooks::Run> = read_json(&data.join("playbook-runs.json")).unwrap_or_default();
        let usages: HashMap<String, Usage> = read_json(&data.join("usage.json")).unwrap_or_default();
        let connectors = read_json(&data.join("connectors.json")).unwrap_or_default();
        let commands = crate::complete::load(&data);
        let (tx, _) = broadcast::channel(1024);
        Ok(App {
            socket: crate::ipc::socket_path(&data),
            data,
            bin: std::env::current_exe()?,
            codex: crate::codex::find(&path),
            agy: crate::antigravity::find(&path),
            claude,
            path,
            tx,
            workspaces: Mutex::new(workspaces),
            procs: Mutex::new(HashMap::new()),
            living: Default::default(),
            schedules: Mutex::new(schedules),
            usage: Mutex::new(None),
            usages: Mutex::new(usages),
            limited: Mutex::new(HashMap::new()),
            signins: Mutex::new(HashMap::new()),
            connectors: Mutex::new(connectors),
            rag: crate::rag::Rag::default(),
            settings: Mutex::new(settings),
            crews: Mutex::new(crews),
            jobs: Mutex::new(jobs),
            playbook_runs: Mutex::new(playbook_runs),
            commands: Mutex::new(commands),
            agy_has: Mutex::new(None),
            plugins: crate::plugins::Plugins::default(),
            browser: Default::default(),
            seq: Mutex::new(0),
            ui: Mutex::new(None),
            budget: Default::default(),
            cut_off: Mutex::new(cut_off),
        })
    }

    pub fn emit(&self, out: Out) {
        let _ = self.tx.send(out);
    }

    pub fn get(&self, id: &str) -> Option<Workspace> {
        self.workspaces.lock().unwrap().iter().find(|w| w.id == id).cloned()
    }

    /// Finds a workspace by id, id prefix or (case-insensitive) name.
    pub fn resolve(&self, key: &str) -> Option<Workspace> {
        let list = self.workspaces.lock().unwrap();
        list.iter()
            .find(|w| w.id == key)
            .or_else(|| list.iter().find(|w| w.name.eq_ignore_ascii_case(key)))
            .or_else(|| {
                let m: Vec<_> = list.iter().filter(|w| w.id.starts_with(key)).collect();
                if m.len() == 1 { Some(m[0]) } else { None }
            })
            .cloned()
    }

    pub fn list(&self) -> Vec<Workspace> {
        self.workspaces.lock().unwrap().clone()
    }

    pub fn insert(&self, w: Workspace) {
        self.workspaces.lock().unwrap().push(w.clone());
        self.save();
        self.emit(Out::Ws { ws: w });
    }

    pub fn remove(&self, id: &str) {
        self.workspaces.lock().unwrap().retain(|w| w.id != id);
        self.save();
        let _ = std::fs::remove_file(self.log_path(id));
        let _ = std::fs::remove_file(self.prompts_path(id));
        self.emit(Out::Del { id: id.to_string() });
    }

    /// Applies `f` to a workspace, saves and broadcasts it.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Workspace)) -> Option<Workspace> {
        let w = {
            let mut list = self.workspaces.lock().unwrap();
            let w = list.iter_mut().find(|w| w.id == id)?;
            f(w);
            w.updated_at = Utc::now();
            w.clone()
        };
        self.save();
        self.emit(Out::Ws { ws: w.clone() });
        Some(w)
    }

    fn save(&self) {
        let list = self.workspaces.lock().unwrap().clone();
        write_json(&self.data.join("workspaces.json"), &list);
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn save_settings(&self, s: Settings) {
        write_json(&self.data.join("settings.json"), &s);
        *self.settings.lock().unwrap() = s;
    }

    pub fn save_crew(&self) {
        let crews = self.crews.lock().unwrap().clone();
        let jobs = self.jobs.lock().unwrap().clone();
        write_json(&self.data.join("crews.json"), &crews);
        write_json(&self.data.join("jobs.json"), &jobs);
    }

    pub fn save_schedules(&self) {
        let list = self.schedules.lock().unwrap().clone();
        write_json(&self.data.join("schedules.json"), &list);
        self.emit(Out::Scheds { list });
        self.end_stale_watches();
    }

    /// A chat shown as watching with nothing left to watch (a watch removed,
    /// `awak watch --stop` or on the Schedules page; its own timer due or
    /// deleted): that work is done now.
    pub fn end_stale_watches(&self) {
        let ended: Vec<Workspace> = self
            .workspaces
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.watching.is_some() && matches!(w.status, Status::Idle | Status::Stopped) && self.watch_of(&w.id).is_none())
            .cloned()
            .collect();
        for w in ended {
            self.update(&w.id, |x| {
                x.watching = None;
                x.activity.clear();
            });
            self.emit(Out::Done { id: w.id.clone(), text: w.preview.clone() });
        }
    }

    /// When a workspace checks something again: its next `awak watch`, or
    /// a timer of Claude's own in its running process.
    pub fn watch_of(&self, id: &str) -> Option<String> {
        let next = self
            .schedules
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.workspace == id && s.enabled && s.name.starts_with(crate::ops::WATCH))
            .filter_map(|s| s.next_run)
            .min();
        let pages = std::fs::read_to_string(self.data.join("pagewatches.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<crate::pagewatch::PageWatch>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.workspace == id && (p.name.starts_with(crate::ops::WATCH) || p.name.starts_with(crate::ops::GOAL)))
            .map(|p| p.next.unwrap_or_else(Utc::now))
            .min();
        if let Some(t) = [next, pages].into_iter().flatten().min() {
            return Some(format!("next {}", t.with_timezone(&chrono::Local).format("%H:%M")));
        }
        crate::chat::has_timers(self, id).then(|| "on its own timer".to_string())
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.data.join("logs").join(format!("{id}.jsonl"))
    }

    /// Appends an event to the workspace transcript and broadcasts it.
    pub fn record(&self, id: &str, mut ev: Value) {
        // With more than one account: which one a message went to, and which
        // one a turn ran on (by name, as it was then).
        if matches!(ev["type"].as_str(), Some("awak_user" | "result"))
            && let Some(name) = self.account_label(id)
        {
            ev["account"] = json!(name);
        }
        let seq = {
            let mut last = self.seq.lock().unwrap();
            *last = (Utc::now().timestamp_micros().max(0) as u64).max(*last + 1);
            *last
        };
        if let Some(o) = ev.as_object_mut() {
            o.insert("ts".into(), json!(Utc::now().to_rfc3339()));
            o.insert("seq".into(), json!(seq));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path(id)) {
            // In one write: two events at once must not mix in one line.
            let _ = f.write_all(format!("{ev}\n").as_bytes());
        }
        // Your own prompt: kept for the prompts panel too (once its file is
        // made; until then prompts() makes it from the log, this one included).
        if ev["type"] == "awak_user" && ev["from"].is_null() {
            let path = self.prompts_path(id);
            if path.exists()
                && let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&path)
            {
                let _ = f.write_all(format!("{}\n", json!({"text": ev["text"], "seq": seq})).as_bytes());
            }
        }
        self.emit(Out::Ev { id: id.to_string(), ev });
    }

    fn account_label(&self, id: &str) -> Option<String> {
        let account = self.get(id)?.account.unwrap_or_else(|| DEFAULT_ACCOUNT.into());
        let all = self.accounts();
        (all.len() > 1).then(|| all.into_iter().find(|a| a.id == account).map(|a| a.name)).flatten()
    }

    /// The last `limit` transcript events.
    pub fn events(&self, id: &str, limit: usize) -> Vec<Value> {
        let text = std::fs::read_to_string(self.log_path(id)).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Where a chat's own prompts are kept (prompts()).
    fn prompts_path(&self, id: &str) -> PathBuf {
        self.data.join("prompts").join(format!("{id}.jsonl"))
    }

    /// The prompts you sent in a chat, oldest first: (text, the event's seq,
    /// to find it in the log). Kept in their own small file as they are sent,
    /// so the prompts panel never reads the log; one written before that is
    /// made once from the log. Messages from agents and plugins are not yours.
    pub fn prompts(&self, id: &str) -> Vec<(String, u64)> {
        let path = self.prompts_path(id);
        if !path.exists() {
            let text = std::fs::read_to_string(self.log_path(id)).unwrap_or_default();
            let mut out = String::new();
            for v in text.lines().filter(|l| l.contains("\"awak_user\"")).filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                if v["type"] == "awak_user" && v["from"].is_null() {
                    out.push_str(&json!({"text": v["text"], "seq": v["seq"]}).to_string());
                    out.push('\n');
                }
            }
            let _ = std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(&path, out));
        }
        let mut list: Vec<(String, u64)> = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|v| (v["text"].as_str().unwrap_or("").to_string(), v["seq"].as_u64().unwrap_or(0)))
            // awak's own nudges, kept as the user's before they were marked.
            .filter(|(t, _)| !AWAK_NUDGES.iter().any(|n| t.starts_with(n)))
            .collect();
        // In the order they were sent (seq is the time, in microseconds).
        list.sort_by_key(|p| p.1);
        list
    }

    /// When a prompt was sent, from its seq (microseconds since 1970).
    pub fn sent_at(seq: u64) -> Option<chrono::DateTime<Utc>> {
        chrono::DateTime::from_timestamp_micros(seq as i64).filter(|t| t.timestamp() > 1_600_000_000)
    }

    /// The log from the event `seq` (and `before` events ahead of it) to its
    /// end: to show a chat back to an older prompt.
    pub fn events_from(&self, id: &str, seq: u64, before: usize) -> Vec<Value> {
        let text = std::fs::read_to_string(self.log_path(id)).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let key = format!("\"seq\":{seq}");
        let at = lines.iter().position(|l| l.contains(&key)).unwrap_or(0);
        lines[at.saturating_sub(before)..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Asks the GUI to show a notification. The GUI skips it when the user
    /// is already looking at that workspace.
    /// Asks the open window to do something (gui/control.rs).
    pub async fn ui(&self, req: Value) -> anyhow::Result<Value> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = self.ui.lock().unwrap().as_ref().is_some_and(|ui| ui.send((req, tx)).is_ok());
        if !sent {
            anyhow::bail!("no awak window is open: the window tools need the desktop app (awak open), not awak serve");
        }
        match tokio::time::timeout(std::time::Duration::from_secs(30), rx).await {
            Ok(Ok(r)) => r.map_err(|e| anyhow::anyhow!(e)),
            Ok(Err(_)) => anyhow::bail!("the window closed before answering"),
            Err(_) => anyhow::bail!("the window did not answer in 30 s"),
        }
    }

    pub fn notify(&self, id: Option<&str>, title: String, body: String) {
        self.emit(Out::Notify { id: id.map(str::to_string), title, body, urgent: false });
    }

    /// A notification for an agent that waits for the user (a permission, a
    /// question): it should reach them even while they work elsewhere.
    pub fn notify_urgent(&self, id: Option<&str>, title: String, body: String) {
        self.emit(Out::Notify { id: id.map(str::to_string), title, body, urgent: true });
    }

    /// Environment for Claude processes, so they can run `awak` to talk to
    /// other workspaces.
    pub fn child_env(&self, w: &Workspace) -> Vec<(String, String)> {
        let dir = self.bin.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut env = self.account_env(w.account.as_deref());
        env.extend([
            ("AWAK_SOCKET".into(), self.socket.display().to_string()),
            ("AWAK_WORKSPACE".into(), w.id.clone()),
            ("AWAK_WORKSPACE_NAME".into(), w.name.clone()),
            ("PATH".into(), format!("{}:{}", dir.display(), self.path)),
        ]);
        env
    }

    /// The account's config folder for its agent, if it is not the default:
    /// CLAUDE_CONFIG_DIR for Claude, CODEX_HOME for Codex.
    pub fn account_env(&self, account: Option<&str>) -> Vec<(String, String)> {
        match self.account(account) {
            Some(a) if !a.config_dir.trim().is_empty() => {
                let var = match a.agent {
                    Agent::Codex => "CODEX_HOME",
                    Agent::Claude => "CLAUDE_CONFIG_DIR",
                    // One sign-in of its own, kept by agy.
                    Agent::Antigravity => return vec![],
                };
                vec![(var.into(), crate::ops::expand(a.config_dir.trim()))]
            }
            _ => vec![],
        }
    }

    /// The agent an account is a login of (the default account: Claude).
    pub fn agent_of(&self, account: Option<&str>) -> Agent {
        self.account(account).map(|a| a.agent).unwrap_or_default()
    }

    /// The agent a workspace runs on: its account's.
    pub fn agent(&self, w: &Workspace) -> Agent {
        self.agent_of(w.account.as_deref())
    }

    /// The accounts of one agent, the default first (Claude).
    pub fn accounts_of(&self, agent: Agent) -> Vec<Account> {
        self.accounts().into_iter().filter(|a| a.agent == agent).collect()
    }

    pub fn account(&self, id: Option<&str>) -> Option<Account> {
        let id = id.filter(|i| !i.is_empty() && *i != DEFAULT_ACCOUNT)?;
        self.settings.lock().unwrap().accounts.iter().find(|a| a.id == id).cloned()
    }

    /// All accounts, the default first.
    pub fn accounts(&self) -> Vec<Account> {
        let mut all = vec![Account { id: DEFAULT_ACCOUNT.into(), name: "Default".into(), config_dir: String::new(), agent: Agent::Claude }];
        let s = self.settings.lock().unwrap();
        all.extend(s.accounts.iter().cloned());
        in_order(&mut all, &s.account_order);
        all
    }

    /// Resolves "auto" (or an unknown id) to a real account: the one with the
    /// most of its 5-hour window left, then its weekly window. Accounts that
    /// never reported usage count as fresh.
    pub fn resolve_account(&self, wanted: &str) -> String {
        self.resolve_account_for(wanted, &[])
    }

    /// resolve_account for a chat that needs these connectors (needs): with
    /// "auto", only accounts that suit it best (fit) are picked from.
    pub fn resolve_account_for(&self, wanted: &str, needs: &[&str]) -> String {
        self.resolve_account_of(Agent::Claude, wanted, needs)
    }

    /// resolve_account_for among one agent's accounts ("auto" picks from
    /// those, or with accounts_in_order from every agent's; a named account
    /// is kept, whichever agent it is of).
    pub fn resolve_account_of(&self, agent: Agent, wanted: &str, needs: &[&str]) -> String {
        if wanted != AUTO_ACCOUNT {
            return if self.accounts().iter().any(|a| a.id == wanted) { wanted.to_string() } else { DEFAULT_ACCOUNT.into() };
        }
        let mut all = self.in_use();
        if all.is_empty() {
            all = self.accounts_of(agent);
        }
        self.pick_auto(all, needs)
    }

    /// With accounts_in_order: the accounts awak may put chats on, in that
    /// order, whichever agent they are of. Not one that is signed out; one
    /// of another agent than Claude only once it is known to be signed in.
    /// Off: none.
    fn in_use(&self) -> Vec<Account> {
        if !self.settings.lock().unwrap().accounts_in_order {
            return vec![];
        }
        let signins = self.signins.lock().unwrap().clone();
        let used = self.usages.lock().unwrap().clone();
        self.accounts()
            .into_iter()
            .filter(|a| match signins.get(&a.id) {
                Some(yes) => *yes,
                None => a.agent == Agent::Claude || used.contains_key(&a.id),
            })
            .collect()
    }

    /// "auto" among these accounts.
    pub fn pick_auto(&self, mut all: Vec<Account>, needs: &[&str]) -> String {
        if all.is_empty() {
            return DEFAULT_ACCOUNT.into();
        }
        // Not one at its usage limit, while another is not.
        if all.iter().any(|a| !self.is_limited(&a.id)) {
            all.retain(|a| !self.is_limited(&a.id));
        }
        if let Some(best) = all.iter().map(|a| self.fit(&a.id, needs)).max() {
            all.retain(|a| self.fit(&a.id, needs) == best);
        }
        // In the order set (accounts() is in it): the first with plan left,
        // as fresh_account_for counts it.
        if self.settings.lock().unwrap().accounts_in_order
            && let Some(a) = all.iter().find(|a| self.has_plan(&a.id))
        {
            return a.id.clone();
        }
        // The most room left under its cap (then the week); all past their
        // caps: the least used.
        let room: Vec<(String, f64, f64)> = all.iter().map(|a| (a.id.clone(), self.room(&a.id), self.used(&a.id).1)).collect();
        room.iter()
            .filter(|x| x.1 > 0.0)
            .max_by(|x, y| (x.1, -x.2).partial_cmp(&(y.1, -y.2)).unwrap_or(std::cmp::Ordering::Equal))
            .or_else(|| room.iter().max_by(|x, y| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal)))
            .map(|x| x.0.clone())
            .unwrap_or_else(|| all.first().map(|a| a.id.clone()).unwrap_or_else(|| DEFAULT_ACCOUNT.into()))
    }

    /// The account new work starts on (a new chat, job, quick prompt or
    /// review): as resolve_account_for, but one at its cap (Settings) is
    /// passed over for the one with the most room, while another has it
    /// (with "Switch account at a usage limit" on). A move the user makes
    /// by hand goes where they say (resolve_account).
    pub fn account_for_new(&self, wanted: &str, needs: &[&str]) -> String {
        let id = self.resolve_account_for(wanted, needs);
        if self.settings.lock().unwrap().auto_switch_account && (self.at_cap(&id) || self.is_limited(&id)) {
            return self.fresh_account_for(&id, needs).unwrap_or(id);
        }
        id
    }

    /// An account's cap on its 5-hour window, 0.0 to 1.0 (Settings).
    pub fn cap(&self, account: &str) -> f64 {
        self.settings.lock().unwrap().account_caps.get(account).map(|p| (*p).clamp(1, 100) as f64 / 100.0).unwrap_or(1.0)
    }

    /// An account's cap on its week, 0.0 to 1.0 (Settings); before week caps
    /// were set apart, its 5-hour cap.
    pub fn week_cap(&self, account: &str) -> f64 {
        let s = self.settings.lock().unwrap();
        s.account_week_caps.as_ref().unwrap_or(&s.account_caps).get(account).map(|p| (*p).clamp(1, 100) as f64 / 100.0).unwrap_or(1.0)
    }

    /// Share of its 5-hour and weekly windows an account used, as it last
    /// reported (a window that has reset is empty again).
    pub fn used(&self, account: &str) -> (f64, f64) {
        let now = Utc::now().timestamp();
        let u = self.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
        let used = |w: Option<(f64, i64)>| w.filter(|(_, reset)| *reset == 0 || *reset > now).map(|(u, _)| u).unwrap_or(0.0);
        (used(u.five_hour), used(u.seven_day))
    }

    /// How much an account has left under its caps: the less of its room
    /// in the 5-hour window and in the week (an account with a fresh 5-hour
    /// window but its week used up has none).
    pub fn room(&self, account: &str) -> f64 {
        let (five, week) = self.used(account);
        (self.cap(account) - five).min(self.week_cap(account) - week)
    }

    /// Room under its caps, and not nearly used up.
    fn has_plan(&self, account: &str) -> bool {
        let (five, week) = self.used(account);
        self.room(account) > 0.0 && five < 0.97 && week < 0.99
    }

    /// The window nearest its cap, how full it is and its cap, e.g. "its
    /// week (92% of 90%)".
    pub fn cap_window(&self, account: &str) -> String {
        let (five, week) = self.used(account);
        let (c5, cw) = (self.cap(account), self.week_cap(account));
        let pct = |x: f64| format!("{:.0}%", x * 100.0);
        let u = self.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
        if cw - week < c5 - five { format!("its {} ({} of {})", u.long_name(), pct(week), pct(cw)) } else { format!("its {} ({} of {})", u.short_name(), pct(five), pct(c5)) }
    }

    /// The account reached its cap (below 100%): time to move off it.
    pub fn at_cap(&self, account: &str) -> bool {
        let (five, week) = self.used(account);
        let (c5, cw) = (self.cap(account), self.week_cap(account));
        (c5 < 1.0 && five >= c5) || (cw < 1.0 && week >= cw) || week >= 0.99
    }

    /// When an account can take work again (Unix seconds): the end of its
    /// usage limit, or the reset of the window that is over its cap; None:
    /// it can now, or no reset is known.
    pub fn free_at(&self, account: &str) -> Option<i64> {
        let now = Utc::now().timestamp();
        let u = self.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
        let (five, week) = self.used(account);
        let reset = |w: Option<(f64, i64)>| w.map(|(_, r)| r).filter(|r| *r > now);
        let mut at = self.limited.lock().unwrap().get(account).copied().filter(|t| *t > now);
        if week >= 0.99 || week >= self.week_cap(account) {
            at = at.max(reset(u.seven_day));
        } else if five >= self.cap(account) && at.is_none() {
            at = reset(u.five_hour);
        }
        at
    }

    /// What a chat waiting at a usage limit says (its sidebar line and the
    /// chat), e.g. "Usage limit: waiting: Default and Work are at their
    /// limits; goes on at 15:10 (Work resets)".
    pub fn limit_wait(&self, from: &str) -> String {
        let mut accounts = self.accounts_of(self.agent_of(Some(from)));
        accounts.extend(self.fallbacks(from));
        let blocked: Vec<(String, Option<i64>)> = accounts
            .iter()
            .filter(|a| a.id == from || self.is_limited(&a.id) || self.at_cap(&a.id) || self.room(&a.id) <= 0.0)
            .map(|a| (a.name.clone(), self.free_at(&a.id)))
            .collect();
        let names: Vec<&str> = blocked.iter().map(|(n, _)| n.as_str()).collect();
        let who = match names.as_slice() {
            [one] => format!("{one} is at its limit"),
            [rest @ .., last] => format!("{} and {last} are at their limits", rest.join(", ")),
            [] => "the account is at its limit".into(),
        };
        let next = blocked.iter().filter_map(|(n, t)| t.map(|t| (t, n))).min();
        let when = match next {
            Some((t, n)) => {
                let local = chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local));
                let day = local.map(|d| if d.date_naive() == chrono::Local::now().date_naive() { d.format("%H:%M").to_string() } else { d.format("%a %H:%M").to_string() }).unwrap_or_default();
                format!("goes on at {day} ({n} resets)")
            }
            None => "goes on after a reset".into(),
        };
        format!("{}: {who}; {when}, or pick another account", crate::ops::LIMIT_WAIT)
    }

    /// An account hit its usage limit: until its 5-hour window resets (as
    /// it last reported), or an hour.
    /// The account hit its usage limit and has not reset since.
    pub fn is_limited(&self, account: &str) -> bool {
        self.limited.lock().unwrap().get(account).is_some_and(|until| *until > Utc::now().timestamp())
    }

    pub fn mark_limited(&self, account: &str) {
        let now = Utc::now().timestamp();
        let u = self.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
        // A used-up week lasts until the week resets, not the 5 hours.
        let window = if self.used(account).1 >= 0.99 { u.seven_day } else { u.five_hour };
        let reset = window.map(|(_, r)| r).filter(|r| *r > now).unwrap_or(now + 3600);
        self.limited.lock().unwrap().insert(account.to_string(), reset);
    }

    /// The account to move to when `from` hit its limit: the one with the
    /// most of its 5-hour window left (then its week), leaving out `from`,
    /// accounts at their limit and ones nearly used up. None: no other.
    /// For a chat that needs connectors (needs): first the accounts known
    /// to have them all, then those not seen yet, then the rest. With
    /// accounts_in_order: the first in the order, not the most left.
    pub fn fresh_account_for(&self, from: &str, needs: &[&str]) -> Option<String> {
        let now = Utc::now().timestamp();
        let limited = self.limited.lock().unwrap().clone();
        // Another login of the same agent first; to another agent only as
        // the user set for this account (account_fallback).
        let in_order = self.settings.lock().unwrap().accounts_in_order;
        let pick = |all: Vec<Account>| {
            all.into_iter()
            .enumerate()
            .filter(|(_, a)| a.id != from && limited.get(&a.id).is_none_or(|until| *until <= now) && self.has_plan(&a.id))
            .map(|(i, a)| (self.fit(&a.id, needs), if in_order { -(i as f64) } else { self.room(&a.id) }, self.used(&a.id).1, a.id))
            .max_by(|x, y| (x.0, x.1, -x.2).partial_cmp(&(y.0, y.1, -y.2)).unwrap_or(std::cmp::Ordering::Equal))
            .map(|x| x.3)
        };
        if in_order {
            return pick(self.in_use());
        }
        let agent = self.agent_of(Some(from));
        pick(self.accounts_of(agent)).or_else(|| pick(self.fallbacks(from)))
    }

    /// With accounts_in_order: the account before this chat's own in the
    /// order that can take it again. Only a chat whose account awak chose
    /// (roams), and only with a tenth of its plan left: no moving to and
    /// fro at the edge of a limit.
    pub fn back_to(&self, w: &Workspace) -> Option<String> {
        let s = self.settings();
        w.roams.as_ref()?;
        if !s.accounts_in_order || !s.auto_switch_account {
            return None;
        }
        let now = w.account.as_deref().unwrap_or(DEFAULT_ACCOUNT);
        let needs = self.needs(&w.id);
        // Those before its own in the order (its own may be signed out).
        let before: Vec<String> = self.accounts().into_iter().map(|a| a.id).take_while(|a| a != now).collect();
        self.in_use()
            .into_iter()
            .filter(|a| before.contains(&a.id))
            .find(|a| !self.is_limited(&a.id) && self.has_plan(&a.id) && self.room(&a.id) >= 0.1 && self.fit(&a.id, &needs) >= self.fit(now, &needs))
            .map(|a| a.id)
    }

    /// The accounts of other agents `from`'s chats may move to when it runs
    /// out (Settings: account_fallback; with accounts_in_order, all in use).
    fn fallbacks(&self, from: &str) -> Vec<Account> {
        if self.settings.lock().unwrap().accounts_in_order {
            let agent = self.agent_of(Some(from));
            return self.in_use().into_iter().filter(|a| a.agent != agent).collect();
        }
        let to = self.settings.lock().unwrap().account_fallback.get(from).cloned().unwrap_or_default();
        let agent = self.agent_of(Some(from));
        self.accounts().into_iter().filter(|a| a.id != from && a.agent != agent && (to == AUTO_ACCOUNT || a.id == to)).collect()
    }

    /// Whether an account's chats have anywhere to go when it runs out.
    pub fn can_leave(&self, from: &str) -> bool {
        self.accounts_of(self.agent_of(Some(from))).len() > 1 || !self.fallbacks(from).is_empty()
    }

    /// Why no other account can take work off `from` (fresh_account_for
    /// found none), account by account, for the chat to say.
    pub fn why_none_fresh(&self, from: &str) -> String {
        let now = Utc::now().timestamp();
        let limited = self.limited.lock().unwrap().clone();
        let why: Vec<String> = self
            .accounts_of(self.agent_of(Some(from)))
            .into_iter()
            .chain(self.fallbacks(from))
            .filter(|a| a.id != from)
            .map(|a| {
                let (five, week) = self.used(&a.id);
                let pct = |x: f64| format!("{:.0}%", x * 100.0);
                if limited.get(&a.id).is_some_and(|until| *until > now) {
                    format!("{} hit its usage limit", a.name)
                } else if week >= 0.99 {
                    let u = self.usages.lock().unwrap().get(&a.id).cloned().unwrap_or_default();
                    format!("{} has used its {}", a.name, u.long_name())
                } else if self.room(&a.id) <= 0.0 {
                    format!("{} is at its cap in {}", a.name, self.cap_window(&a.id))
                } else if five >= 0.97 {
                    format!("{} is nearly used up ({})", a.name, pct(five))
                } else {
                    format!("{} has room", a.name)
                }
            })
            .collect();
        if why.is_empty() { "there is no other account (add one in Settings → Accounts)".into() } else { why.join("; ") }
    }

    /// Notes the connectors an account had when a chat started on it (the
    /// init message's mcp_servers). Claude says this before all of them are
    /// loaded: one it leaves out stays as known, and a connected one that is
    /// "pending" (still connecting) stays connected.
    pub fn note_connectors(&self, account: Option<&str>, servers: &Value) {
        let id = account.filter(|a| !a.is_empty()).unwrap_or(DEFAULT_ACCOUNT).to_string();
        let mut now = self.connectors.lock().unwrap().get(&id).cloned().unwrap_or_default();
        for m in servers.as_array().into_iter().flatten() {
            if let (Some(name), Some(st)) = (m["name"].as_str(), m["status"].as_str())
                && !(st == "pending" && now.get(name).is_some_and(|was| was == "connected"))
            {
                now.insert(name.to_string(), st.to_string());
            }
        }
        self.set_connectors(&id, now);
    }

    /// All of an account's connectors, as asked for (ops::ask_connectors).
    pub fn set_connectors(&self, account: &str, now: HashMap<String, String>) {
        let id = account.to_string();
        let all = {
            let mut c = self.connectors.lock().unwrap();
            if c.get(&id) == Some(&now) {
                return;
            }
            c.insert(id, now);
            c.clone()
        };
        write_json(&self.data.join("connectors.json"), &all);
    }

    /// Whether an account has a connector (slack, teams): Some(true) if one
    /// by that name was connected when awak last asked or a chat last
    /// started there, None if neither happened yet or it is still connecting.
    pub fn has_connector(&self, account: &str, what: &str) -> Option<bool> {
        let c = self.connectors.lock().unwrap();
        let servers = c.get(account)?;
        let is = |st: &str| servers.iter().any(|(name, status)| status == st && mcp_name(name).to_lowercase().contains(what));
        if is("connected") {
            Some(true)
        } else if is("pending") {
            None
        } else {
            Some(false)
        }
    }

    /// The Slack connector: Some(true) if it was connected on any account
    /// when a chat last started there, Some(false) if seen on none, None if
    /// no chat has started yet.
    pub fn slack_connector(&self) -> Option<bool> {
        let known: Vec<Option<bool>> = self.accounts().iter().map(|a| self.has_connector(&a.id, "slack")).collect();
        if known.contains(&Some(true)) {
            Some(true)
        } else if known.iter().any(Option::is_some) {
            Some(false)
        } else {
            None
        }
    }

    /// How well an account suits a chat that needs `needs`: 2 all known
    /// connected, 1 not known yet, 0 one is missing there.
    fn fit(&self, account: &str, needs: &[&str]) -> u8 {
        let known: Vec<Option<bool>> = needs.iter().map(|n| self.has_connector(account, n)).collect();
        if known.contains(&Some(false)) {
            0
        } else if known.iter().all(|k| *k == Some(true)) {
            2
        } else {
            1
        }
    }

    /// The chat apps (slack, teams) a chat works with: its review's thread,
    /// or named in its last prompts.
    pub fn needs(&self, id: &str) -> Vec<&'static str> {
        let about = chat_topics(self, id);
        let said: std::collections::HashSet<&str> = about.split(|c: char| !c.is_alphanumeric()).collect();
        ["slack", "teams"].into_iter().filter(|n| said.contains(n)).collect()
    }

    /// Stores an account's plan usage as Claude reported it.
    pub fn set_usage(&self, account: Option<&str>, usage: Usage) {
        let id = account.filter(|a| !a.is_empty()).unwrap_or(DEFAULT_ACCOUNT).to_string();
        let all = {
            let mut u = self.usages.lock().unwrap();
            u.insert(id.clone(), usage.clone());
            u.clone()
        };
        write_json(&self.data.join("usage.json"), &all);
        if id == DEFAULT_ACCOUNT || self.usage.lock().unwrap().is_none() {
            *self.usage.lock().unwrap() = Some(usage.clone());
            self.emit(Out::Usage { usage: usage.clone() });
        }
        self.emit(Out::AccountUsage { account: id, usage });
    }

    /// Claude flags that add awak's MCP server (the `search` tool), allowed
    /// without a permission prompt. Stdio MCP servers do not inherit Claude's
    /// environment, so the server is told who is asking.
    pub fn mcp_args(&self, w: &Workspace) -> Vec<String> {
        // awak's MCP server: the search tool, plus plugins' tools.
        let s = self.settings.lock().unwrap().clone();
        if !s.rag && !s.background_browser && crate::plugins::mcp_tools_of(self).is_empty() {
            return vec![];
        }
        let cfg = json!({"mcpServers": {"awak": {
            "type": "stdio",
            "command": self.bin.display().to_string(),
            "args": ["mcp"],
            "env": {"AWAK_SOCKET": self.socket.display().to_string(), "AWAK_WORKSPACE": w.id},
        }}});
        let map = "mcp__awak__search,mcp__awak__project_map,mcp__awak__find_symbol,mcp__awak__outline,mcp__awak__who_uses";
        let allowed = if s.background_browser {
            format!("{map},mcp__awak__browser_open,mcp__awak__browser_run,mcp__awak__browser_type,mcp__awak__browser_click,mcp__awak__browser_reset,mcp__awak__browser_attach,mcp__awak__browser_post,mcp__awak__browser_screenshot")
        } else {
            map.to_string()
        };
        vec!["--mcp-config".into(), cfg.to_string(), "--allowedTools".into(), allowed]
    }

    /// What chats are told besides Claude Code's own prompt. The parts the
    /// same for every chat come first and this chat's name last, so Claude's
    /// prompt cache can reuse the start: the repository's brief, then the
    /// crew member's persona, then awak's rules.
    pub fn system_prompt(&self, w: &Workspace) -> String {
        // Codex has none of Claude Code's background shells or ToolSearch:
        // the parts about those are Claude's only.
        let codex = self.agent(w) != Agent::Claude;
        let s = self.settings.lock().unwrap().clone();
        let brief = if s.project_brief { crate::map::brief_for(&self.data, &w.cwd) } else { None };
        let brief = brief
            .map(|b| {
                let tools = if s.rag {
                    "Before opening files, use find_symbol, outline, who_uses and search (awak's tools, below) and read only the lines they point to.\n"
                } else {
                    ""
                };
                format!("{}\n{tools}\n", b.trim_end())
            })
            .unwrap_or_default();
        let crew = if w.persona.is_empty() { String::new() } else { format!("{}\n\n", w.persona) };
        // The inbox: the user also talks to it from their phone (Remote
        // Control) to run the rest of their work from there.
        let crew = if crate::review::is_inbox(w) {
            crew + "You are the Concierge, the user's front desk at awak: their one place to reach every other chat and job, warm and brief like a good hotel \
concierge. When awak sends you a Slack or Teams check (only with Auto review or Auto reply on), file what comes in \
(reviews, replies, jobs for the crew) and keep them posted. \
The user also talks to you from their phone (Claude's Remote Control). Besides the Slack and Teams \
checks, do what they ask about their other work through awak: when they ask for the status (\"status\", \"what's running\", \"anything pending\"), \
run `awak status` (what needs them, what runs, what waits), unless its answer came with their message, and pass it on briefly, what needs them first, without \
acting on any item; `awak list` (every chat and its state, long), `awak job list` \
(every crew member's board), `awak job add --crew <name> [--pin] \"<title>\" \"<what to do>\"` (a new job; --pin keeps it \
in the sidebar), `awak job pin <job id or title>` (pin one already made; --off unpins), `awak send <chat> \
\"<message>\"` (tell a chat or job what to do next; a stopped one starts again), `awak read <chat>` (its latest replies), `awak posts` (what was \
posted in Slack and Teams).\n\
When they want something from or for another chat or job: find which one (`awak status`, then `awak list` and `awak job list`), and if two could be \
meant, ask. Pass it on in their words, starting \"The user asks:\", and never add wishes of your own as theirs. A short \
question: `awak send --wait` and tell them the answer. Longer work: say who has it, and use `awak read` when they ask how it \
goes. Do not do another chat's work yourself. New work that fits no chat goes to a crew member (`awak job add`). A permission or question \
another chat waits on is for the user to answer: say which chat and what it asks. Answer them briefly, as on a phone.\n\n"
        } else {
            crew
        };
        brief + &crew + crate::leak::RULE + "\n\n" + "Never search the whole home folder (find ~, grep -r ~, ls -R ~, du ~): macOS then asks the user to let \
this app at their Photos, Documents, Desktop and Downloads. Search the workspace folder, or the exact folder you need.\n\n\
When you mention something you created or found that has a web page (a ticket, pull request, build, \
document, deployment), write it as a Markdown link to that page, e.g. [PROJ-5670](https://acme.atlassian.net/browse/PROJ-5670), \
not a bare ID: awak lists the links in its Outputs panel. The same in questions you ask the user (AskUserQuestion): \
each pull request or ticket as a link, so they can open it from the question.\n\n\
You are running inside awak, a workspace manager for Claude Code agents. \
Other agents run in other workspaces (yours is named at the end). \
The `awak` command lets you coordinate with them:\n\
- `awak status` shows in short what needs the user, runs or waits; `awak list` shows all workspaces with status and last reply.\n\
- `awak send <name> \"message\"` sends a message to another agent (it arrives as a user turn). \
Add `--wait` to block until that agent finishes its turn and print its reply.\n\
- `awak read <name>` prints another agent's latest reply.\n\
- `awak job add \"<title>\" \"<full instructions>\"` adds a job: on your own board (a crew member's chat or job), or \
`--crew <name>` for a teammate's. In a git repository each job gets its own branch and worktree; `--no-worktree` (or \
`--worktree`) overrides that for one job. `awak new [--name <title>] [--cwd <dir>] [--crew <name>] \"<prompt>\"` does the same, \
and with no crew member named or calling, it picks the least busy one. It never starts a plain chat. `awak job adopt \
<chat> --crew <name>` puts a chat started outside the crew on that member's board. Asked to pin a job to the sidebar: \
`--pin` on `awak job add` or `awak new`, or `awak job pin <job id or title>` for one already made (`--off` to unpin).\n\
- `awak notify \"text\"` sends a notification to the human.\n\
- `awak reply draft --link <link> --app slack|teams --text \"<text>\"` (when you use it) puts a Slack or Teams post on \
awak's Replies page for the user to approve. Answering a message: add `--from \"<who wrote it>\" --message \"<what they \
wrote, shortened>\"`; a new post of your own (an update in a thread or channel): add `--place \"<team / channel>\"`. \
Without them the user cannot tell what it answers or where it goes. Once posted, `awak reply list --json` has the \
message's own link as posted_link (to follow its thread or add to it).\n\
- Reviews in awak's sidebar: `awak review list` shows them; `awak review stop <PR link>...` takes ones the user does not \
want off for good (their chats stop, nothing more is done); `awak review pause <PR link>...` and `awak review resume \
<PR link>...` pause and resume them. Never edit awak's own files (its data folder: reviews.json, schedules.json, \
workspaces.json and the rest): the running app does not see the change, shows the old state and may write it back; use \
its commands.\n\
- `awak wait \"<what>\"`: run it right before you end a turn to wait for something that will message you (a build a \
plugin reports, a review, another agent's reply), e.g. `awak wait \"PR-423 build #15\"`. Your work then shows as waiting \
for it, not done (a crew job stays in progress), until a message arrives. Do not use it for your own background tasks. \
Not waiting any more (it came another way, or is not needed): `awak wait --done`.\n\
- `awak publish <file.html> --title \"<title>\"`: publishes an HTML page you made (a deck, a report) as a private \
claude.ai Artifact, through Claude on the web (you have no Artifact tool here). Make it one self-contained file; the user \
approves the publish on claude.ai and finds the link there. Say so when you run it.\n\
- `awak skill --file <SKILL.md>`: when the user asks to make or save a skill (a reusable procedure for Claude Code), \
write its SKILL.md in a temporary folder and hand it over with this; never write into a skills folder yourself. The user \
saves it (for all projects or this project) or discards it on awak's Skills page.\n\
- `awak goal --check \"<read-only status command>\" --done \"<text when met>\" --failed \"<text when not>\" \"<what done looks like>\"`: \
when the user asks you to keep at something until it holds (CI green, a deploy healthy, tests passing on main), set a goal \
and end your turn after each step. awak runs the check without AI while you are free and wakes you with each new failing \
result (up to --rounds, default 5), and once when it is met. `awak goal --stop` ends it.\n\
- `awak watch` (`--pr <link>`, `--page <link>`, `--cmd \"<command>\"`, or `--every <minutes> \"<what to check>\"`): ALWAYS use this to check \
something again later or periodically (a PR, a build, a thread, \"keep watching\"), and pick the kind that checks without AI when one fits. awak then sends you that check each time, even after this Claude is stopped for being idle or \
awak restarts, and the user sees it as watching, not done. Never use your own timers instead (CronCreate, \
ScheduleWakeup, a background shell that sleeps), which end with this process. \
`awak watch --stop` ends your watches: when the thing is done, or the user says stop. Checking costs no tokens when \
awak does it: for a GitHub pull request use `--pr <link>` (awak checks it with gh and wakes you when its state, commits, \
reviews or comments change), for a Slack or Teams thread or a web page `--page <link>` (awak reads it and wakes you with \
its new lines), for a build or CI run `--cmd \"<read-only status command>\" --until \"<text it shows when done>\" --every 2` (awak runs \
it, e.g. `gh run view 123 --json status` or a curl GET of Jenkins' lastBuild/api/json, and wakes you once; never a shell loop \
that sleeps, nor an `until … sleep` on a task's output), e.g. `awak watch --pr https://github.com/o/r/pull/7 --every 5 \"re-review when the author pushes\"`. A \
plain `--every` wakes you every time (a Claude turn, tokens): only for what neither covers; when such a check finds \
nothing new, reply only \"Nothing changed.\" (awak then checks less often until something changes).\n\
Messages from other agents start with [from <name>]. Only use these commands when the task calls for coordination." + if self.settings.lock().unwrap().keep_free && !codex {
            "\n\nThe user can write to you while you work, and must not wait on a long command. So: start every shell \
command that may take more than about 5 seconds or might hang (builds, tests, installs, deploys, servers, sleep, polling \
or waiting loops, long scripts, osascript or anything that drives a browser or another app) with the Bash tool's \
run_in_background: true, never in the foreground; check its output later with BashOutput (or by reading its output \
file), and answer the user's messages meanwhile. Give a longer stretch of shell work (many commands, trial and error) \
to a sub-agent. Quick commands (ls, cat, git status, grep) run as usual."
        } else {
            ""
        } + if w.chrome || self.settings.lock().unwrap().chrome_in_chats {
            "\n\nThe user's browser (Claude in Chrome): open what you need in a new tab, and close each tab you opened \
once you are done with it (read it, posted, or gave up), so no idle tabs are left. Never close a tab you did not open. \
Anything you post or send there in the user's name (a chat message, a comment, an email) must say plainly that Claude \
wrote and posted it for the user, e.g. end it with \"🤖 Posted by Claude on my behalf\"."
        } else {
            ""
        } + if self.settings.lock().unwrap().background_browser {
            "\n\nTeams (reading a thread or chat, or posting an update there, whatever the task: a job, a review, a \
question): use awak's Teams tools, which work in a pinned Teams tab of awak's own in the user's Chrome (its \
extension), never other tabs. To read: `mcp__awak__browser_open` (a message's or thread's link, or \
https://teams.microsoft.com/v2/ for the activity feed and chats). To post: `mcp__awak__browser_post` with the link \
the user gave (a message's link posts in its thread; a chat's link in the chat) and your text, plus `path` for a file; \
to mention someone write `@[Full Name]` as their name shows in that thread (a real @mention; names it cannot find stay plain, and it \
says so); in a channel, `@[channel name]` exactly as Teams shows it (e.g. `@[General]`) mentions the channel and `@[team name]` its team \
(`@[channel]` and `@[team]` work too); they can notify everyone there, so only when the user asks for it, else mention the people concerned \
by name; URLs become clickable links. Call it once. It says whether it was posted; if it was not, never post again: tell the user (the text on the \
clipboard with pbcopy). Only if browser_post is missing: browser_click \"Reply\", then browser_type with send: \
true. Never search for a person or chat by name or post anywhere else. Anything you post ends with a line \"🤖 \
Posted by Claude on my behalf\". If Teams is stuck (\"We're setting things up for you\", a page that does not \
load), run `mcp__awak__browser_reset` once and open the link again; `mcp__awak__browser_screenshot` shows what the \
Teams tab really looks like. Slack always goes through its connector (the \
Slack MCP tools), never a browser. If a tool says Teams is not signed in or the extension is not connected, tell the \
user."
        } else {
            ""
        } + if self.settings.lock().unwrap().rag && codex {
            "\n\nSearching code and notes: use the tools of the MCP server named awak first: find_symbol (where a function, \
type or constant is defined), outline (a file's symbols with their lines), who_uses (callers of a name, importers of a \
file), project_map (the repository or a folder, with what each file is for) and search (a keyword index over this \
workspace's folder and the user's knowledge folders). Call them before grep, rg or find, then read only the lines they \
point to."
        } else if self.settings.lock().unwrap().rag {
            "\n\nSearching code and notes: use awak's tools (if they are not loaded yet, load them with ToolSearch \
`select:mcp__awak__search,mcp__awak__find_symbol,mcp__awak__outline,mcp__awak__who_uses,mcp__awak__project_map`). \
`mcp__awak__find_symbol` says where a function, type or constant is defined (file, lines, signature, doc); \
`mcp__awak__outline` lists a file's symbols with their lines without reading it; `mcp__awak__who_uses` lists the \
callers of a name or the importers of a file; `mcp__awak__project_map` shows the repository or one folder with what \
each file is for; `mcp__awak__search` is a keyword index over this workspace's folder and the user's knowledge \
folders that returns the best matching chunks with line numbers. Whenever you need to find where something is \
defined, used or explained, call them first, before grep, rg, find, Glob or reading whole files; then read only the \
lines they point to (Read with offset and limit). Use grep only to check something exact they did not find. This \
keeps the context small and saves the user's plan."
        } else {
            ""
        } + &format!("\n\nThis workspace is named \"{}\" (id {}).", w.name, w.id)
    }
}

pub fn shorten(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}

/// Markdown as plain text, for a notification: no heading, list, bold or
/// code marks, and a link as its words.
pub fn plain(s: &str) -> String {
    let mut out = vec![];
    for l in s.lines().filter(|l| !l.trim_start().starts_with("```")) {
        let l = l.trim();
        let l = if l.starts_with('#') { l.trim_start_matches('#').trim_start() } else { l };
        let l = l.replace("**", "").replace('`', "");
        let (mut t, mut rest) = (String::new(), l.as_str());
        while let Some(i) = rest.find('[') {
            let Some((m, e)) = rest[i..].find("](").and_then(|m| rest[i + m..].find(')').map(|e| (i + m, i + m + e))) else { break };
            t.push_str(&rest[..i]);
            t.push_str(&rest[i + 1..m]);
            rest = &rest[e + 1..];
        }
        t.push_str(rest);
        out.push(t);
    }
    out.join("\n").trim().to_string()
}

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

pub(crate) fn write_json<T: Serialize>(p: &Path, v: &T) {
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

pub fn git_branch(cwd: &str) -> Option<String> {
    let out = std::process::Command::new("git").args(["-C", cwd, "branch", "--show-current"]).output().ok()?;
    let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !b.is_empty()).then_some(b)
}

#[cfg(test)]
mod tests {
    /// Every account at its limit or over its cap: the chat says which, and
    /// when the first of them can take work again.
    #[test]
    fn accounts_in_the_users_order() {
        let a = |id: &str| Account { id: id.into(), ..Account::default() };
        let mut all = vec![a("default"), a("one"), a("two"), a("new")];
        in_order(&mut all, &["two".into(), "gone".into(), "default".into()]);
        assert_eq!(all.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["two", "default", "one", "new"]);
        assert_eq!(moved(&all, 1, true), ["default", "two", "one", "new"]);
        assert_eq!(moved(&all, 3, false), ["two", "default", "one", "new"], "the last stays");
    }

    #[test]
    fn a_chat_waiting_at_limits_says_until_when() {
        let dir = crate::test_dir().join(format!("awak-limitwait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::load(dir.clone(), "claude".into(), String::new()).unwrap();
        let mut s = app.settings();
        s.accounts = vec![Account { id: "work".into(), name: "Work".into(), config_dir: dir.join("w").display().to_string(), ..Default::default() }];
        s.account_caps.insert("work".into(), 90);
        app.save_settings(s);
        let now = Utc::now().timestamp();
        app.set_usage(Some("default"), Usage { five_hour: Some((1.0, now + 7200)), seven_day: Some((0.5, now + 86400)), ..Default::default() });
        app.set_usage(Some("work"), Usage { five_hour: Some((0.95, now + 3600)), seven_day: Some((0.4, now + 86400)), ..Default::default() });
        app.mark_limited("default");
        assert!(app.fresh_account_for("default", &[]).is_none(), "Work is over its cap");
        let t = app.limit_wait("default");
        // In the hour before midnight the reset is tomorrow, and says its day.
        let reset = chrono::DateTime::from_timestamp(now + 3600, 0).unwrap().with_timezone(&chrono::Local);
        let today = reset.date_naive() == chrono::Local::now().date_naive();
        let at = reset.format(if today { "%H:%M" } else { "%a %H:%M" }).to_string();
        assert!(t.starts_with(crate::ops::LIMIT_WAIT), "resume_after_limit still finds it: {t}");
        assert!(t.contains("Default and Work are at their limits") && t.contains(&format!("goes on at {at} (Work resets)")), "{t}");
        assert_eq!(app.free_at("work"), Some(now + 3600));
        let _ = std::fs::remove_dir_all(&dir);
    }


    /// An account that runs out: its own agent's others first, then only
    /// where the user said its chats may go.
    #[test]
    fn a_chat_goes_to_another_agent_only_as_set() {
        let dir = crate::test_dir().join(format!("awak-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = App::load(dir.clone(), "claude".into(), String::new()).unwrap();
        let acct = |id: &str, agent: Agent| Account { id: id.into(), name: id.into(), config_dir: String::new(), agent };
        let set = |to: &[(&str, &str)]| {
            let mut s = app.settings();
            s.accounts = vec![acct("work", Agent::Claude), acct("cx", Agent::Codex), acct("agy", Agent::Antigravity)];
            s.account_fallback = to.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            app.save_settings(s);
        };
        let now = Utc::now().timestamp();
        let used = |id: &str, x: f64| app.set_usage(Some(id), Usage { five_hour: Some((x, now + 3600)), ..Default::default() });
        used("cx", 0.6);
        used("work", 0.8);
        set(&[]);
        assert!(!app.can_leave("agy") && app.fresh_account_for("agy", &[]).is_none(), "not set: it waits");
        assert_eq!(app.fresh_account_for("default", &[]).as_deref(), Some("work"), "Claude's own, however little is left");
        set(&[("agy", "cx"), ("default", "agy")]);
        assert!(app.can_leave("agy"));
        assert_eq!(app.fresh_account_for("agy", &[]).as_deref(), Some("cx"));
        assert_eq!(app.fresh_account_for("default", &[]).as_deref(), Some("work"), "its own agent first");
        app.mark_limited("work");
        assert_eq!(app.fresh_account_for("default", &[]).as_deref(), Some("agy"));
        app.mark_limited("cx");
        assert_eq!(app.fresh_account_for("agy", &[]), None, "the one it may go to is used up too");
        assert!(app.limit_wait("agy").contains("cx"), "{}", app.limit_wait("agy"));
        set(&[("agy", AUTO_ACCOUNT)]);
        assert_eq!(app.fresh_account_for("agy", &[]).as_deref(), Some("default"), "the most plan left, of any other agent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugins_go_in_the_users_order() {
        let names: Vec<String> = ["pr-board", "digest", "jenkins"].iter().map(|s| s.to_string()).collect();
        let mut s = Settings::default();
        assert_eq!(s.plugin_rank(&names), ["digest", "jenkins", "pr-board"], "by name at first");
        s.plugin_order = s.plugin_moved(&names, "pr-board", true);
        assert_eq!(s.plugin_rank(&names), ["digest", "pr-board", "jenkins"]);
        s.plugin_order = s.plugin_moved(&names, "pr-board", true);
        assert_eq!(s.plugin_rank(&names), ["pr-board", "digest", "jenkins"]);
        assert_eq!(s.plugin_moved(&names, "pr-board", true), ["pr-board", "digest", "jenkins"], "the top one stays");
        let more: Vec<String> = ["pr-board", "digest", "jenkins", "alpha"].iter().map(|s| s.to_string()).collect();
        assert_eq!(s.plugin_rank(&more), ["pr-board", "digest", "jenkins", "alpha"], "a new one goes after, removed ones drop out");
    }

    use super::*;

    #[test]
    fn the_sidebar_order_is_the_users_with_gaps_filled() {
        let mut s = Settings::default();
        assert_eq!(s.sidebar_order(), ["crew", "reviews", "replies", "chats"]);
        // The Concierge and Replies above Reviews; an unknown key and a
        // repeat are dropped, a missing section comes last.
        s.sidebar_order = vec!["chats".into(), "replies".into(), "nope".into(), "chats".into(), "reviews".into()];
        assert_eq!(s.sidebar_order(), ["chats", "replies", "reviews", "crew"]);
        assert_eq!(s.sidebar_moved(3, true), ["chats", "replies", "crew", "reviews"]);
        assert_eq!(s.sidebar_moved(0, true), ["chats", "replies", "reviews", "crew"], "the top cannot go higher");
        assert_eq!(s.sidebar_moved(3, false), ["chats", "replies", "reviews", "crew"], "nor the bottom lower");
    }

    #[test]
    fn a_notification_is_plain() {
        assert_eq!(plain("### Haiku\nSaved **it** in [haiku.txt](file:///tmp/haiku.txt), `ok`.\n```\nx[0]\n```"), "Haiku\nSaved it in haiku.txt, ok.\nx[0]");
        assert_eq!(plain("a [b] (c) # d"), "a [b] (c) # d");
    }

    /// Events that come at once each keep a line of their own.
    #[test]
    fn events_at_once_stay_whole() {
        let dir = crate::test_dir().join(format!("awak-log-lines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = App::load(dir.clone(), "claude".into(), String::new()).unwrap();
        std::thread::scope(|s| {
            for t in 0..8 {
                let app = &app;
                s.spawn(move || (0..200).for_each(|n| app.record("w1", json!({"type": "x", "text": "a \"quoted\" text", "t": t, "n": n}))));
            }
        });
        assert_eq!(app.events("w1", 10_000).len(), 1600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
