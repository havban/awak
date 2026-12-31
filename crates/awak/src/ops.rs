//! Operations on workspaces, shared by the GUI and the CLI socket.

use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::agent::Agent;
use crate::app::{Kind, Out, Shared, Status, Workspace, git_branch, shorten};
use crate::sched::{self, Schedule};
use crate::{chat, term};

pub const MODES: [(&str, &str); 5] = [
    ("default", "Ask before acting"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan only"),
    ("auto", "Auto"),
    ("bypassPermissions", "Bypass all checks"),
];

/// A folder chosen in the system's own picker (Finder's on macOS, zenity's
/// or kdialog's on Linux), starting at `start`; None when cancelled or there
/// is no picker.
#[cfg(feature = "gui")]
pub async fn pick_folder(prompt: String, start: String) -> Option<String> {
    let start = std::path::Path::new(&start).ancestors().find(|p| p.is_dir()).map(|p| p.display().to_string()).unwrap_or_default();
    let out = if cfg!(target_os = "macos") {
        // Shown by the app in front (awak), not behind it.
        let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let at = if start.is_empty() { String::new() } else { format!(" default location POSIX file \"{}\"", q(&start)) };
        let script = format!("tell application (path to frontmost application as text) to POSIX path of (choose folder with prompt \"{}\"{at})", q(&prompt));
        tokio::process::Command::new("osascript").args(["-e", &script]).output().await.ok()?
    } else {
        let zenity = tokio::process::Command::new("zenity").args(["--file-selection", "--directory", "--title", &prompt, "--filename", &format!("{start}/")]).output().await;
        match zenity {
            Ok(o) => o,
            Err(_) => tokio::process::Command::new("kdialog").args(["--getexistingdirectory", &start, "--title", &prompt]).output().await.ok()?,
        }
    };
    let dir = String::from_utf8_lossy(&out.stdout).trim().trim_end_matches('/').to_string();
    (out.status.success() && !dir.is_empty()).then_some(dir)
}

pub fn expand(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    if p == "~" {
        home
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        p.to_string()
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct NewWs {
    pub name: Option<String>,
    pub cwd: String,
    pub kind: Option<Kind>,
    pub model: Option<String>,
    /// Its own effort (EFFORTS); None: the setting.
    #[serde(default)]
    pub effort: Option<String>,
    pub permission_mode: Option<String>,
    pub prompt: Option<String>,
    /// Name of the agent that asked for this workspace.
    pub from: Option<String>,
    #[serde(default)]
    pub oneshot: bool,
    /// Claude account id, "default" or "auto"; None: the setting.
    #[serde(default)]
    pub account: Option<String>,
}

pub async fn create(app: &Shared, mut b: NewWs) -> anyhow::Result<Workspace> {
    // Settings fill in what the caller left out.
    let s = app.settings();
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|x| x.trim().is_empty());
    let mode = if b.oneshot { s.quick_permission_mode.clone() } else { s.permission_mode.clone() };
    if blank(&b.permission_mode) {
        b.permission_mode = Some(mode);
    }
    if b.kind.is_none() && !b.oneshot {
        b.kind = Some(s.kind);
    }
    let wanted = b
        .account
        .clone()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or_else(|| if b.oneshot { s.quick_account.clone() } else { s.account.clone() });
    // At its cap: new work starts where there is room.
    let mut account = app.account_for_new(&wanted, &[]);
    // A terminal is Claude's own interface: Auto picks a Claude account.
    if b.kind == Some(Kind::Terminal) && !b.oneshot && wanted.trim() == crate::app::AUTO_ACCOUNT && app.agent_of(Some(&account)) != Agent::Claude {
        account = app.pick_auto(app.accounts_of(Agent::Claude), &[]);
    }
    let placed = (wanted.trim() == crate::app::AUTO_ACCOUNT || account != wanted.trim()).then(|| wanted.trim().to_string());
    let agent = app.agent_of(Some(&account));
    // The account's own model, else the setting (never a Claude name for
    // another agent), unless the caller named one.
    // A model named for Claude (a crew member's, the reviews') means nothing
    // to another agent awak picked: kept for when the chat is on Claude.
    let mut models_left = std::collections::HashMap::new();
    if placed.is_some() && agent != Agent::Claude && !blank(&b.model) && !crate::models::choices(app, agent).iter().any(|m| Some(m.as_str()) == b.model.as_deref().map(str::trim)) {
        models_left.insert(Agent::Claude.to_string(), b.model.take());
    }
    let ours = if b.oneshot { &s.quick_model } else { &s.model };
    if blank(&b.model) || (agent != Agent::Claude && b.model.as_deref().map(str::trim) == Some(ours.trim())) {
        b.model = crate::models::default_for(&s, agent, &account, b.oneshot);
    }
    let cwd = std::fs::canonicalize(expand(b.cwd.trim()))
        .with_context(|| format!("folder {}", b.cwd))?
        .display()
        .to_string();
    if !std::path::Path::new(&cwd).is_dir() {
        bail!("{cwd} is not a folder");
    }
    let kind = if b.oneshot { Kind::Chat } else { b.kind.unwrap_or(Kind::Chat) };
    if b.oneshot && b.prompt.as_deref().is_none_or(|p| p.trim().is_empty()) {
        bail!("a quick prompt needs a prompt");
    }
    // Antigravity's sign-in (account_login) is its own command in one.
    let signing_in = agent == Agent::Antigravity && b.name.as_deref() == Some(&format!("login-{account}"));
    if kind == Kind::Terminal && agent != Agent::Claude && !signing_in {
        bail!("terminal workspaces run Claude's own interface: pick a Claude account, or make it a chat to use {agent}");
    }
    let mode = b.permission_mode.filter(|m| !m.is_empty()).unwrap_or_else(|| "default".into());
    if !MODES.iter().any(|(m, _)| *m == mode) {
        bail!("unknown permission mode {mode}");
    }
    let base = b.name.filter(|n| !n.trim().is_empty()).or_else(|| b.oneshot.then(|| "quick".to_string())).unwrap_or_else(|| {
        std::path::Path::new(&cwd)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or("home".into())
    });
    let base = base.trim().replace(char::is_whitespace, "-");
    let mut name = base.clone();
    let mut n = 2;
    while app.resolve(&name).is_some_and(|w| w.name.eq_ignore_ascii_case(&name)) {
        name = format!("{base}-{n}");
        n += 1;
    }
    let now = Utc::now();
    let w = Workspace {
        id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
        name,
        branch: git_branch(&cwd),
        cwd,
        kind,
        model: b.model.filter(|m| !m.trim().is_empty()),
        effort: effort(b.effort.as_deref())?,
        permission_mode: mode,
        session_id: None,
        status: Status::Stopped,
        unread: 0,
        preview: String::new(),
        activity: String::new(),
        pending: vec![],
        oneshot: b.oneshot,
        persona: String::new(),
        crew: None,
        job: None,
        account: (account != crate::app::DEFAULT_ACCOUNT).then_some(account),
        context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: placed, models_left, budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
        tokens_in: 0,
        tokens_out: 0,
        tokens_cached: 0,
        tokens_cache_write: 0,
        api_usd: 0.0,
        last_model: String::new(),
        compacted_away: 0,
        saved_compact: 0,
        saved_compact_usd: 0.0,
        saved_model_usd: 0.0,
        search_calls: 0,
        grep_calls: 0,
        created_at: now,
        updated_at: now,
    };
    app.insert(w.clone());
    match b.prompt.filter(|p| !p.trim().is_empty()) {
        Some(p) => {
            deliver(app, &w.id, &p, b.from.as_deref()).await?;
        }
        None if kind == Kind::Terminal => {
            let (a, w2) = (app.clone(), w.clone());
            tokio::task::spawn_blocking(move || term::start(&a, &w2)).await??;
        }
        None => {}
    }
    Ok(app.get(&w.id).unwrap_or(w))
}

/// Runs a one-time prompt and returns the reply.
pub async fn ask(app: &Shared, mut b: NewWs, timeout: Option<u64>) -> anyhow::Result<(Workspace, String)> {
    b.oneshot = true;
    let mut rx = app.tx.subscribe();
    let w = create(app, b).await?;
    let id = w.id.clone();
    let done = async move {
        loop {
            match rx.recv().await {
                Ok(Out::Done { id: d, text }) if d == id => return Some(text),
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    };
    let secs = timeout.unwrap_or(1800);
    match tokio::time::timeout(Duration::from_secs(secs), done).await {
        Ok(Some(text)) => Ok((w, text)),
        _ => bail!("{} did not finish within {secs}s", w.name),
    }
}

/// Turns a quick prompt into a normal workspace.
pub fn keep(app: &Shared, id: &str) {
    app.update(id, |w| w.oneshot = false);
}

/// Sends a prompt to a workspace. `from` is the sending agent's name, if any.
pub async fn deliver(app: &Shared, key: &str, text: &str, from: Option<&str>) -> anyhow::Result<Workspace> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    // A message: it works again (no longer waiting at a limit).
    if w.limit_paused && from != Some("awak") {
        app.update(&w.id, |x| x.limit_paused = false);
    }
    // Paused at a budget: a message from an agent or awak waits with the
    // pause; the user's own goes (and lets it go on once).
    let after = if w.kind == Kind::Chat {
        match crate::budget::gate(app, &w, text, from) {
            Some(after) => after,
            None => return Ok(app.get(&w.id).unwrap_or(w)),
        }
    } else {
        vec![]
    };
    // Its account went past its cap while it was idle: it moves to the one
    // with the most room before it works again (the move then takes this
    // message along).
    let from_acct = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    if between_turns(app, &w) {
        if app.settings().auto_switch_account && app.at_cap(&from_acct) {
            // Moves first (the move then takes this message along), or says why not.
            may_move(app, &w);
            crate::chat::cap_move(app, &w.id, &from_acct);
        } else {
            go_back(app, &w);
        }
    }
    let w = app.get(&w.id).unwrap_or(w);
    // Talking to a finished job's sub-agent: the job is in progress again.
    crate::crew::reopen_for(app, &w.id);
    // The shared memory changed since it last heard: said with this message
    // (not as a turn of its own). Not into an answer to Claude's question.
    let answering = from.is_none() && w.pending.iter().any(|p| p["terminal"] == true || p["tool_name"] == "AskUserQuestion");
    let team = (w.team_stale && !answering).then(|| format!("\n\n[from awak] {}", crate::crew::team_note(app)));
    // Claude's question waits in its terminal: what you type is the answer.
    if from.is_none()
        && let Some(q) = w.pending.iter().find(|p| p["terminal"] == true).cloned()
    {
        let answers: serde_json::Map<String, Value> = q["input"]["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["question"].as_str().map(|t| (t.to_string(), json!(text.trim()))))
            .collect();
        let mut input = q["input"].clone();
        input["answers"] = Value::Object(answers);
        app.record(&w.id, json!({"type": "awak_user", "text": text}));
        chat::answer(app, &w.id, q["request_id"].as_str().unwrap_or(""), "allow", None, Some(input))?;
        return Ok(w);
    }
    let mut body = match from {
        Some(f) => format!("[from {f}] {text}"),
        None => text.to_string(),
    };
    if let Some(t) = &team {
        body.push_str(t);
    }
    match w.kind {
        Kind::Chat => chat::send(app, &w, &body, from)?,
        Kind::Terminal => {
            let (a, w2, b) = (app.clone(), w.clone(), body.clone());
            tokio::task::spawn_blocking(move || term::send(&a, &w2, &b)).await??;
            // Its Claude could not start and it went back to chat mode: the
            // message went there, recorded by the chat.
            if app.get(&w.id).is_some_and(|x| x.kind == Kind::Terminal) {
                app.record(&w.id, json!({"type": "awak_user", "text": body, "from": from}));
                // The message it waited for (`awak wait`) came: no longer waiting,
                // so this turn's end is the end (as chat::send does for chats).
                app.update(&w.id, |w| {
                    w.status = Status::Working;
                    w.waiting_for = None;
                });
            }
        }
    }
    if team.is_some() {
        app.update(&w.id, |x| x.team_stale = false);
    }
    // The user asked the Concierge (the inbox): a word at once, from awak
    // itself (no AI), before Claude answers.
    if from.is_none() && w.crew.is_none() && w.name == crate::review::INBOX_CHAT {
        app.record(&w.id, json!({"type": "awak_concierge", "text": crate::concierge::ack(text)}));
    }
    // What waited at the budget goes after the user's message.
    for (t, f) in after {
        Box::pin(deliver(app, &w.id, &t, f.as_deref())).await?;
    }
    Ok(w)
}

/// Sends a prompt and, with `wait`, returns the reply when the turn ends.
pub async fn send(
    app: &Shared,
    key: &str,
    text: &str,
    from: Option<&str>,
    wait: bool,
    timeout: Option<u64>,
) -> anyhow::Result<(Workspace, Option<String>)> {
    if text.trim().is_empty() {
        bail!("Type a message first.");
    }
    let from = from.map(|f| app.resolve(f).map(|w| w.name).unwrap_or_else(|| f.to_string()));
    let mut rx = app.tx.subscribe();
    let w = deliver(app, key, text, from.as_deref()).await?;
    if !wait {
        return Ok((w, None));
    }
    let id = w.id.clone();
    let done = async move {
        loop {
            match rx.recv().await {
                Ok(Out::Done { id: d, text }) if d == id => return Some(text),
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    };
    let secs = timeout.unwrap_or(1800);
    match tokio::time::timeout(Duration::from_secs(secs), done).await {
        Ok(Some(text)) => Ok((w, Some(text))),
        _ => bail!("{} did not finish within {secs}s", w.name),
    }
}

/// The last `n` replies, or the terminal screen.
pub fn read(app: &Shared, key: &str, n: usize, screen: bool) -> anyhow::Result<Value> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    if screen && w.kind == Kind::Terminal {
        return Ok(json!({"workspace": w.name, "screen": term::capture(&w.id, 200)}));
    }
    let mut replies: Vec<String> = app
        .events(&w.id, 2000)
        .into_iter()
        .rev()
        .filter(|e| e["type"] == "result")
        .filter_map(|e| e["result"].as_str().map(str::to_string))
        .take(n)
        .collect();
    replies.reverse();
    Ok(json!({"workspace": w.name, "status": w.status, "replies": replies}))
}

pub fn set_mode(app: &Shared, id: &str, mode: &str) {
    if let Some(w) = app.get(id) {
        if w.kind == Kind::Chat {
            chat::set_mode(app, id, mode);
        }
        app.update(id, |w| w.permission_mode = mode.to_string());
    }
}

pub fn rename(app: &Shared, id: &str, name: &str) {
    let name = name.trim().replace(char::is_whitespace, "-");
    if !name.is_empty() {
        app.update(id, |w| w.name = name);
    }
}

/// Claude's effort levels, as `claude --effort` takes them.
pub const EFFORTS: [(&str, &str); 5] = [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];

/// An effort as asked for: none when empty, an error when not a level.
pub fn effort(e: Option<&str>) -> anyhow::Result<Option<String>> {
    match e.map(str::trim).filter(|e| !e.is_empty()) {
        None => Ok(None),
        Some(e) if EFFORTS.iter().any(|(x, _)| *x == e) => Ok(Some(e.to_string())),
        Some(e) => bail!("unknown effort {e}: use low, medium, high, xhigh or max"),
    }
}

/// The effort a chat's Claude starts with: its own, else the setting for
/// jobs or reviews, else its account's (when its model takes that one),
/// else the one for all; None: Claude Code's default.
pub fn effort_of(app: &Shared, w: &Workspace) -> Option<String> {
    let s = app.settings();
    let kind = if w.job.is_some() {
        s.crew_worker_effort
    } else if w.review {
        s.review_effort
    } else {
        String::new()
    };
    let account = w.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT);
    let own = s.account_efforts.get(account).cloned().unwrap_or_default();
    let own = if crate::models::efforts(app, app.agent(w), w.model.as_deref().unwrap_or("")).contains(&own.as_str()) { own } else { String::new() };
    [w.effort.clone().unwrap_or_default(), kind, own, s.effort].into_iter().find(|e| !e.is_empty())
}

/// A chat's own effort (empty: the setting); from its Claude's next start.
pub fn set_effort(app: &Shared, id: &str, e: &str) -> anyhow::Result<()> {
    let e = effort(Some(e))?;
    app.update(id, |w| w.effort = e);
    Ok(())
}

pub fn set_model(app: &Shared, id: &str, model: &str) {
    let m = model.trim().to_string();
    app.update(id, |w| w.model = Some(m).filter(|m| !m.is_empty()));
}

/// Moves a chat to another Claude account (an id or "auto"). Claude keeps a
/// conversation in the account's config folder, so it is copied there and
/// the chat goes on where it was; if it cannot be found, the next message
/// starts a new conversation. A running Claude is stopped (it resumes with
/// the next message), unless it is busy.
pub fn set_account(app: &Shared, id: &str, wanted: &str) -> anyhow::Result<()> {
    switch_account(app, id, wanted)?;
    // The user's own choice stays; "auto" leaves it to awak.
    let auto = wanted.trim() == crate::app::AUTO_ACCOUNT;
    app.update(id, |w| w.roams = auto.then(|| crate::app::AUTO_ACCOUNT.into()));
    Ok(())
}

/// awak moved this chat off `from`: it may go back (App::back_to).
pub fn roams(app: &Shared, id: &str, from: &str) {
    app.update(id, |w| {
        w.roams.get_or_insert_with(|| from.to_string());
    });
}

/// A chat awak may move to another account before its next message: no turn,
/// sub-agent or background command under way (a move would stop it), nothing
/// waiting for the user. A crew job too, also while it waits for something
/// (`awak wait`: shown as working, but no turn runs); a quick prompt never.
fn between_turns(app: &Shared, w: &Workspace) -> bool {
    let at_rest = !matches!(w.status, Status::Working | Status::Waiting) || (w.status == Status::Working && w.waiting_for.is_some());
    w.kind == Kind::Chat && (!w.oneshot || w.job.is_some()) && w.moving_to.is_none() && w.pending.is_empty() && at_rest && !chat::is_busy(app, &w.id)
}

/// Right before such a move: a waiting job is not at work (switch_account
/// moves no busy chat). The message that follows sets it working again.
fn may_move(app: &Shared, w: &Workspace) {
    if w.status == Status::Working {
        app.update(&w.id, |x| x.status = Status::Idle);
    }
}

/// Before an idle chat's next message: back to an account earlier in the
/// order, if it has plan again. Not while sub-agents, background commands or
/// its own timers run: moving stops them.
fn go_back(app: &Shared, w: &Workspace) {
    if !between_turns(app, w) || chat::has_timers(app, &w.id) {
        return;
    }
    let Some(to) = app.back_to(w) else { return };
    let name = app.account(Some(&to)).map(|a| a.name).unwrap_or_else(|| "Default".into());
    app.record(&w.id, json!({"type": "awak_note", "text": format!("{name} has plan left again: switching this chat back to it, as it comes first in your order.")}));
    may_move(app, w);
    if let Err(e) = switch_account(app, &w.id, &to) {
        app.record(&w.id, json!({"type": "awak_note", "text": format!("Not moved: {e}")}));
    }
}

/// The move, whoever asked for it (set_account: the user).
pub fn switch_account(app: &Shared, id: &str, wanted: &str) -> anyhow::Result<()> {
    let mut w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    // On Remote Control (a chat shown over a terminal): that ends, and the
    // chat moves as a chat. The phone starts again with 📱 Phone.
    if w.kind == Kind::Terminal && w.chat_view {
        let to = app.resolve_account(wanted.trim());
        if to == w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into()) {
            return Ok(());
        }
        if matches!(w.status, Status::Working | Status::Waiting) {
            bail!("{} is busy; stop it or wait, then change the account", w.name);
        }
        to_chat(app, id)?;
        app.record(id, json!({"type": "awak_note", "text": "Remote Control stopped to change the account: use 📱 Phone to continue on the phone again."}));
        w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    }
    if w.kind != Kind::Chat {
        bail!("only chats can change account; a terminal keeps the one it started with");
    }
    // Auto: the account with the most plan left of the chat's own agent.
    let to = app.resolve_account_of(app.agent(&w), wanted.trim(), &app.needs(id));
    let from = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    if to == from {
        return Ok(());
    }
    if matches!(w.status, Status::Working | Status::Waiting) {
        bail!("{} is busy; stop it or wait, then change the account", w.name);
    }
    // A long conversation is compacted on the old account first, so the new
    // one starts from the summary; the move happens when that is done. Not
    // when it moves to another agent: that one starts from a brief.
    if w.moving_to.is_some() {
        bail!("{} is already switching account", w.name);
    }
    let same_agent = app.agent_of(Some(&to)) == app.agent(&w);
    // An account at its limit cannot compact (Claude refuses): it moves as it is.
    let can_compact = !app.is_limited(&from) && app.used(&from).0 < 0.97 && app.used(&from).1 < 0.99;
    if same_agent && can_compact && app.agent(&w) == Agent::Claude && app.settings().compact_on_switch && w.session_id.is_some() && w.context_tokens > COMPACT_BEFORE_MOVE {
        app.update(id, |x| x.moving_to = Some(to.clone()));
        if let Err(e) = chat::compact(app, &w, Some(to)) {
            app.update(id, |x| x.moving_to = None);
            return Err(e);
        }
        return Ok(());
    }
    // Moved because its account hit the limit: it carries on there.
    let at_limit = w.limit_paused || w.problem.as_deref().is_some_and(|p| {
        let p = p.to_lowercase();
        (p.contains("hit your") && p.contains("limit")) || p.contains("usage limit")
    });
    move_account(app, id, &to)?;
    if at_limit {
        app.update(id, |x| x.limit_paused = false);
    }
    if at_limit && let Some(w) = app.get(id) {
        chat::send(app, &w, "The last account hit its usage limit, so this chat moved to another one. Continue where you left off.", Some("awak"))?;
    }
    Ok(())
}

/// Below this, a conversation moves to another account as it is.
const COMPACT_BEFORE_MOVE: u64 = 20_000;

/// The move itself (see set_account): `to` is a resolved account id. To an
/// account of another agent (Claude ↔ Codex), or between Codex accounts
/// (Codex keeps no conversation awak can copy), the chat goes on in a fresh
/// conversation, told this chat's recent messages.
pub fn move_account(app: &Shared, id: &str, to: &str) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    let to = to.to_string();
    if app.procs.lock().unwrap().contains_key(id) {
        chat::stop(app, id);
    }
    let (from_agent, to_agent) = (app.agent(&w), app.agent_of(Some(&to)));
    let copyable = from_agent == Agent::Claude && to_agent == Agent::Claude;
    // Where Claude on the new account looks for it (fetch_session).
    let file = w.session_id.as_deref().filter(|_| copyable).map(|sid| config_dir(app, &to).join("projects").join(project_slug(&w.cwd)).join(format!("{sid}.jsonl")));
    let found = copyable && (w.session_id.as_deref().is_some_and(|sid| fetch_session(app, &to, sid, &w.cwd).is_some()) || file.as_ref().is_some_and(|f| f.is_file()));
    // Only the conversation awak has: a copy older than the chat's last
    // reply here (one left from an earlier move, the newest on any
    // account) is not resumed. The chat goes on in a fresh conversation,
    // told what was said here.
    let stale = found && file.as_ref().is_some_and(|f| older_than_chat(app, id, f));
    let moved = found && !stale;
    // Another agent: the chat's messages so far, even if it never started
    // (an agent switched right after a message failed).
    let brief = (!moved && (w.session_id.is_some() || from_agent != to_agent)).then(|| brief_of(app, id)).filter(|b| !b.is_empty());
    // To another agent, or another Codex account: the whole conversation
    // carried over (transfer.rs); the brief only if that cannot be done.
    // One left waiting from an earlier move is not this one's.
    let _ = crate::transfer::take(app, id);
    let carried = if !copyable && w.session_id.is_some() { Some(crate::transfer::carry(app, &w, &to, brief.as_deref().unwrap_or(""))) } else { None };
    let (carried, carry_failed) = match carried {
        Some(Ok(m)) => (Some(m), None),
        Some(Err(e)) => {
            tracing::info!("{}: conversation not carried over: {e:#}", w.name);
            (None, Some(e.to_string()))
        }
        None => (None, None),
    };
    let brief = if carried.is_some() { None } else { brief };
    let from = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let s = app.settings();
    let default = |agent, account: &str| crate::models::default_for(&s, agent, account, w.oneshot);
    app.update(id, |x| {
        x.account = (to != crate::app::DEFAULT_ACCOUNT).then(|| to.clone());
        // One agent's model names mean nothing to the other; a chat on its
        // account's default model takes the new account's.
        if from_agent != to_agent || x.model == default(from_agent, &from) {
            if from_agent != to_agent {
                x.models_left.insert(from_agent.to_string(), x.model.clone().filter(|_| x.model != default(from_agent, &from)));
            }
            x.model = x.models_left.remove(&to_agent.to_string()).flatten().or_else(|| default(to_agent, &to));
        }
        // The old account's limit or sign-in is not this one's.
        x.problem = None;
        if !moved {
            x.session_id = carried.as_ref().and_then(|m| m.session.clone());
            x.brief = brief.clone();
        }
    });
    let name = app.accounts().into_iter().find(|a| a.id == to).map(|a| a.name).unwrap_or(to);
    let failed = carry_failed.map(|e| format!(" The conversation could not be carried over ({}), so it is told this chat's recent messages instead.", shorten(&e, 160))).unwrap_or_default();
    let note = if let Some(m) = &carried {
        let what = if from_agent != to_agent { format!("Agent: {to_agent} ({name} account).") } else { format!("Account: {name}.") };
        format!("{what} {}", m.note)
    } else if from_agent != to_agent {
        let told = if brief.is_some() && failed.is_empty() { ", told this chat's recent messages" } else { "" };
        format!("Agent: {to_agent} ({name} account). It starts a new conversation{told}; {from_agent}'s conversation stays here to read.{failed}")
    } else if !copyable && w.session_id.is_some() && !failed.is_empty() {
        format!("Account: {name} (a new conversation).{failed}")
    } else if !copyable && w.session_id.is_some() {
        format!("Account: {name} (a new conversation: {to_agent}'s conversations do not move between accounts; it is told this chat's recent messages)")
    } else if moved || w.session_id.is_none() {
        format!("Account: {name}")
    } else if stale {
        format!("Account: {name} (a new conversation: {name}'s copy of this one is older than this chat, so it is not resumed; the new one is told this chat's recent messages)")
    } else {
        format!("Account: {name} (a new conversation: the old one was not found; it is told this chat's recent messages)")
    };
    app.record(id, json!({"type": "awak_note", "text": note}));
    // A switch (with its compaction) is done.
    if w.moving_to.is_some() {
        app.update(id, |x| x.moving_to = None);
        app.notify(Some(id), format!("{} moved to {name}", w.name), "The account switch is done; the chat carries on there.".into());
    }
    Ok(())
}

/// A message for a chat's fresh conversation after an account move: the
/// chat's recent messages first (once), so it goes on from what awak has
/// and nothing older. Otherwise the message as it is.
pub fn with_brief(app: &Shared, w: &Workspace, text: &str) -> String {
    let Some(brief) = app.get(&w.id).and_then(|x| x.brief) else { return text.to_string() };
    app.update(&w.id, |x| x.brief = None);
    format!(
        "(From awak: this chat moved to another account, on {}, and goes on in a new conversation. Here is what was said in it \
so far, as awak has it; go on from this only, not from anything older you may remember.)\n\n{brief}\n\n---\n\n{text}",
        app.agent(w)
    )
}

/// Whether a conversation file is older than the chat's last reply as awak
/// recorded it (a minute's leeway: Claude writes its file as it goes).
fn older_than_chat(app: &Shared, id: &str, file: &std::path::Path) -> bool {
    let Some(written) = std::fs::metadata(file).and_then(|m| m.modified()).ok().map(chrono::DateTime::<Utc>::from) else { return false };
    let last = app
        .events(id, 400)
        .iter()
        .rev()
        .filter(|e| e["type"] == "assistant" || e["type"] == "result")
        .find_map(|e| e["ts"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()))
        .map(|t| t.with_timezone(&Utc));
    last.is_some_and(|l| written < l - chrono::TimeDelta::minutes(1))
}

/// The chat's recent messages as awak has them (newest last), for a fresh
/// conversation to go on from.
fn brief_of(app: &Shared, id: &str) -> String {
    let mut lines: Vec<String> = app
        .events(id, 600)
        .iter()
        .filter_map(|e| {
            let who = match e["type"].as_str()? {
                "awak_user" => "User",
                "assistant" if e["parent_tool_use_id"].is_null() => "You",
                _ => return None,
            };
            let text = if who == "User" { e["text"].as_str().unwrap_or("").to_string() } else { chat::text_of(&e["message"]["content"]) };
            let text = text.trim();
            (!text.is_empty()).then(|| format!("{who}: {}", shorten(text, 600)))
        })
        .collect();
    let keep = lines.len().saturating_sub(16);
    lines.drain(..keep);
    lines.join("\n\n")
}

/// Claude's config folder for an account: its own, or the default
/// (CLAUDE_CONFIG_DIR if awak was started with one, else ~/.claude).
pub fn config_dir(app: &Shared, account: &str) -> std::path::PathBuf {
    let env: std::collections::HashMap<_, _> = app.account_env(Some(account)).into_iter().collect();
    match env.get("CLAUDE_CONFIG_DIR").cloned().or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok()) {
        Some(d) => d.into(),
        None => std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude"),
    }
}

/// Copies conversation `sid` (projects/<folder>/<sid>.jsonl) between config
/// folders; true if it is there afterwards.
/// Claude's folder for a project's conversations: its path with every
/// character that is not a letter or digit as `-`.
pub fn project_slug(cwd: &str) -> String {
    let real = std::fs::canonicalize(expand(cwd)).map(|p| p.display().to_string()).unwrap_or_else(|_| expand(cwd));
    real.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The conversation `sid` put where Claude looks for it on account `to` (in
/// `cwd`'s project folder), found on any account under any project folder.
/// Some(where it came from), or None when it is nowhere else (or was there
/// already, and Claude still could not use it).
pub fn fetch_session(app: &Shared, to: &str, sid: &str, cwd: &str) -> Option<String> {
    let file = format!("{sid}.jsonl");
    let dest = config_dir(app, to).join("projects").join(project_slug(cwd));
    let here = dest.join(&file);
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    // The newest copy on any account: the conversation as it went on last
    // (one left on this account from an earlier move is older).
    let mut newest: Option<(std::time::SystemTime, String, std::path::PathBuf)> = None;
    for a in app.accounts_of(Agent::Claude).into_iter().map(|a| a.id).filter(|a| a != to) {
        let Ok(dirs) = std::fs::read_dir(config_dir(app, &a).join("projects")) else { continue };
        for d in dirs.flatten() {
            let src = d.path().join(&file);
            if let Some(t) = modified(&src)
                && newest.as_ref().is_none_or(|(n, _, _)| t > *n)
            {
                newest = Some((t, a.clone(), src));
            }
        }
    }
    let (t, a, src) = newest?;
    if modified(&here).is_some_and(|h| h >= t) {
        return None;
    }
    std::fs::create_dir_all(&dest).ok()?;
    // An older copy here is kept beside it, not lost.
    if here.is_file() {
        let _ = std::fs::rename(&here, dest.join(format!("{sid}.jsonl.older")));
    }
    std::fs::copy(&src, &here).ok()?;
    Some(a)
}

/// Back from a terminal workspace (Continue on phone, Remote Control) to a
/// chat: the terminal Claude closes and the same conversation goes on in
/// chat mode. At work: its current step is cut short and Claude is told to
/// go on.
pub fn to_chat(app: &Shared, id: &str) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    if w.kind != Kind::Terminal {
        bail!("{} is a chat already", w.name);
    }
    let busy = matches!(w.status, Status::Working | Status::Waiting);
    term::stop(app, id);
    // What it said there and the chat lacks (a session from before the
    // chat view) is filled in first.
    let filled = crate::follow::backfill(app, &w);
    let left = w.remote_name.clone();
    let w = app
        .update(id, |x| {
            x.kind = Kind::Chat;
            x.remote_control = false;
            x.chat_view = false;
            // Kept with the earlier sessions: the next Phone reattaches to
            // it (same address), and then it keeps its name, unannounced.
            retire_remote(x);
            x.status = Status::Stopped;
            x.activity.clear();
        })
        .ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    let filled = if filled > 0 { format!(" Filled in {filled} replies and steps from the Remote Control session.") } else { String::new() };
    let left = left
        .map(|n| format!(" Its session \"{n}\" stays in the Claude app: Phone uses it again next time. Archive it there if you are done with Remote Control."))
        .unwrap_or_default();
    app.record(id, json!({"type": "awak_note", "text": format!("Back in chat mode: the same conversation goes on here (Remote Control is off).{filled}{left}")}));
    if busy {
        chat::send(app, &w, "Go on with the task where you stopped: you were interrupted so this session could continue in chat mode.", Some("awak"))?;
    }
    Ok(())
}

/// Reopens a chat as a terminal workspace with Remote Control, so it can go
/// on from the Claude app on a phone: the same conversation (resumed), in an
/// interactive Claude, which Remote Control needs.
pub async fn to_phone(app: &Shared, id: &str) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    if app.agent(&w) != Agent::Claude {
        bail!("Remote Control is Claude's: switch this chat's agent to Claude to continue on the phone");
    }
    // At work: a turn cannot move between processes, so it is cut short here
    // and Claude is told to go on there (its conversation has everything so
    // far). Background sub-agents stop with it; Claude starts what it needs.
    let busy = w.kind == Kind::Chat && matches!(w.status, Status::Working | Status::Waiting);
    if busy {
        chat::interrupt(app, id);
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        app.record(id, json!({"type": "awak_note", "text": "Moved to the phone while working: the current step was stopped, and Claude goes on there."}));
    }
    if w.kind == Kind::Chat {
        chat::stop(app, id);
    } else {
        term::stop(app, id);
    }
    // It stays a chat to look at (follow.rs): its replies keep coming in here.
    crate::follow::reset(id);
    // Messages the chat's Claude read without awak hearing so (it stopped
    // first) are not sent again later.
    chat::taken_in_conversation(app, id);
    // Messages wait while Claude starts (term::send), until its input box is up.
    let starting = term::Settling::claim(id).ok_or_else(|| anyhow::anyhow!("{} is starting already", w.name))?;
    let w = app.update(id, |w| {
        w.kind = Kind::Terminal;
        w.remote_control = true;
        w.chat_view = true;
    })
    .ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    let a = app.clone();
    let w2 = w.clone();
    // Claude may ask first (a conversation from another account): answered
    // before anything is typed into it (term::settle).
    let started = tokio::task::spawn_blocking(move || {
        let since = std::time::SystemTime::now();
        term::start(&a, &w2)?;
        // Copied to this account: it goes on in the copy, here and in chat mode.
        if term::settle_started(&w2.id).map_err(|why| anyhow::anyhow!(why))? {
            adopt_copy(&a, &w2.id, since);
        }
        anyhow::Ok(())
    })
    .await?;
    if let Err(e) = started {
        // It could not start there: back to chat mode, and the work it was
        // doing goes on, not left cut short. Messages that waited go there.
        let made = app.get(id).and_then(|w| w.remote_name).map(|n| format!(" If a session \"{n}\" shows in the Claude app, archive it there.")).unwrap_or_default();
        app.record(id, json!({"type": "awak_note", "text": format!("Remote Control could not start ({e:#}); going on here in chat mode.{made}")}));
        app.update(id, |w| {
            w.kind = Kind::Chat;
            w.remote_control = false;
            w.chat_view = false;
            w.remote_url = None;
            w.remote_name = None;
            w.status = Status::Stopped;
        });
        drop(starting);
        if busy && let Some(w) = app.get(id) {
            chat::send(app, &w, "Go on with the task where you stopped: you were interrupted to move to Remote Control, which could not start.", Some("awak"))?;
        }
        return Err(e);
    }
    drop(starting);
    // Messages the chat had not given Claude yet go to its terminal.
    for (u, text, from) in chat::undelivered(app, id) {
        app.record(id, json!({"type": "awak_unqueued", "uuid": u}));
        let (a, w2, t) = (app.clone(), w.clone(), text.clone());
        tokio::task::spawn_blocking(move || term::send(&a, &w2, &t)).await??;
        app.record(id, json!({"type": "awak_user", "text": text, "from": from}));
    }
    if busy {
        let a = app.clone();
        tokio::task::spawn_blocking(move || term::send(&a, &w, "Go on with the task where you stopped: you were interrupted so this session could continue in Remote Control.")).await??;
    }
    Ok(())
}

/// A new Remote Control session's name in the Claude app: the chat's title
/// and when it started, so each one (Claude cannot reattach to an earlier
/// one) is told apart there.
pub fn remote_name(app: &Shared, w: &crate::app::Workspace) -> String {
    format!("awak · {} · {}", crate::crew::title_of(app, w), chrono::Local::now().format("%-d %b %H:%M"))
}

/// The name of the session a start on the same conversation comes back to
/// (Claude reattaches to it): kept, so awak and the Claude app agree.
pub fn remote_kept(w: &crate::app::Workspace) -> Option<String> {
    w.session_id.as_ref()?;
    match (&w.remote_name, &w.remote_url) {
        (Some(n), Some(_)) => Some(n.clone()),
        _ => w.remote_old.iter().rev().map(|s| listed(s)).find(|(_, u)| u.is_some()).map(|(n, _)| n),
    }
}

/// The chat's current Remote Control session, if any, goes on the list of
/// earlier ones (named to the user when the next is up).
pub fn retire_remote(w: &mut crate::app::Workspace) {
    let url = w.remote_url.take();
    if let Some(n) = w.remote_name.take() {
        let s = match url {
            Some(u) => format!("\"{n}\" ({u})"),
            None => format!("\"{n}\""),
        };
        if !w.remote_old.contains(&s) {
            w.remote_old.push(s);
        }
    }
}

/// An earlier session as listed: `"name" (url)`, or `"name"` when its
/// address never showed. (name, url)
fn listed(s: &str) -> (String, Option<String>) {
    match s.rsplit_once(" (").filter(|(_, u)| u.ends_with(')')) {
        Some((n, u)) => (n.trim_matches('"').to_string(), Some(u.trim_end_matches(')').to_string())),
        None => (s.trim_matches('"').to_string(), None),
    }
}

/// A Remote Control session is up at `url`: kept, and the earlier ones
/// still in the Claude app named, to archive there (awak cannot). Claude
/// reattaches to the session it had when it resumes the same conversation:
/// then it is the same session, under the name it already has, and nothing
/// is said.
pub fn remote_started(app: &Shared, id: &str, url: String) {
    let mut old = vec![];
    let w = app.update(id, |w| {
        let taken = std::mem::take(&mut w.remote_old);
        for s in taken {
            match listed(&s) {
                (n, Some(u)) if u == url => w.remote_name = Some(n),
                _ => old.push(s),
            }
        }
        w.remote_url = Some(url);
    });
    if let (Some(w), false) = (w, old.is_empty()) {
        let name = w.remote_name.unwrap_or_default();
        let them = if old.len() == 1 { "the earlier one" } else { "the earlier ones" };
        app.record(id, json!({"type": "awak_note", "text": format!("Remote Control: new session \"{name}\". Archive {them} in the Claude app (awak cannot): {}.", old.join(", "))}));
    }
}


/// Claude copied a resumed conversation to this account as it started
/// ("Copy to … and continue"): a new session, which the workspace goes on
/// in from now on (chat mode, the next Phone), or each start would copy the
/// original again. The copy is the newest conversation in the folder's
/// project written since `since` that has the original's prompts. Its id,
/// if found.
pub fn adopt_copy(app: &Shared, id: &str, since: std::time::SystemTime) -> Option<String> {
    let w = app.get(id)?;
    let account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let dir = config_dir(app, &account).join("projects").join(project_slug(&w.cwd));
    // Without the conversation's first prompt there is nothing to tell its
    // copy from another chat's file in the same folder (review chats share
    // one): nothing is adopted.
    let first = crate::follow::prompts(app, &w).into_iter().next().map(|p| p.1)?;
    let mut found: Vec<(std::time::SystemTime, String, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| {
            let sid = p.file_stem()?.to_str()?.to_string();
            let t = std::fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            (t >= since && w.session_id.as_deref() != Some(sid.as_str())).then_some((t, sid, p))
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let (_, sid, _) = found.into_iter().find(|(_, _, p)| {
        crate::follow::prompts_in(p).iter().any(|(_, t)| same_prompt(t, &first))
    })?;
    app.update(id, |w| w.session_id = Some(sid.clone()));
    app.record(id, json!({"type": "awak_note", "text": format!("Claude copied this conversation to this account; it goes on in the copy ({sid}).")}));
    Some(sid)
}

/// Trusts a workspace (awak allows every action there without asking), or
/// stops trusting it.
pub fn trust(app: &Shared, id: &str, on: bool) {
    app.update(id, |w| w.trusted = on);
    let note = if on { "Trusted: awak now allows every action here without asking (questions and plans still wait for you)." } else { "No longer trusted: actions ask again." };
    app.record(id, json!({"type": "awak_note", "text": note}));
}

/// Forgets one "Always allow … here" rule.
pub fn remove_rule(app: &Shared, id: &str, rule: &str) {
    app.update(id, |w| w.allow.retain(|r| r != rule));
}

/// Archives (hides) a workspace, stopping its Claude, or brings it back.
/// Not the Concierge: it is always there.
pub fn archive(app: &Shared, id: &str, on: bool) {
    if on && app.get(id).is_some_and(|w| crate::review::is_inbox(&w)) {
        return;
    }
    if on {
        stop(app, id);
    }
    app.update(id, |w| w.archived = on);
}

pub fn seen(app: &Shared, id: &str) {
    if app.get(id).is_some_and(|w| w.unread > 0) {
        app.update(id, |w| w.unread = 0);
    }
    crate::crew::error_seen(app, id);
}

pub fn interrupt(app: &Shared, id: &str) {
    // Waiting for a message (`awak wait`): Stop ends the wait, and the turn
    // that ended before it counts as done.
    if app.get(id).is_some_and(|w| w.waiting_for.is_some()) {
        let w = app.update(id, |x| {
            x.waiting_for = None;
            x.status = if crate::chat::running_pub(app, id) { Status::Idle } else { Status::Stopped };
            x.activity.clear();
        });
        app.record(id, json!({"type": "awak_note", "text": "Stopped waiting."}));
        app.emit(Out::Done { id: id.to_string(), text: w.map(|w| w.preview).unwrap_or_default() });
        return;
    }
    match app.get(id).map(|w| w.kind) {
        Some(Kind::Chat) => {
            chat::interrupt(app, id);
        }
        Some(Kind::Terminal) => term::interrupt(id),
        None => {}
    }
}

pub fn stop(app: &Shared, id: &str) {
    match app.get(id).map(|w| w.kind) {
        Some(Kind::Chat) => chat::stop(app, id),
        Some(Kind::Terminal) => term::stop(app, id),
        None => {}
    }
}

/// Starts a new conversation: forgets the Claude session.
pub fn clear(app: &Shared, id: &str) {
    stop(app, id);
    app.update(id, |w| {
        w.session_id = None;
        w.preview.clear();
    });
    app.record(id, json!({"type": "awak_clear"}));
}

pub fn delete(app: &Shared, id: &str) {
    stop(app, id);
    app.remove(id);
}

/// Last assistant text in a Claude Code transcript file.
fn last_reply(transcript: &str) -> Option<String> {
    let text = std::fs::read_to_string(transcript).ok()?;
    text.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|v| {
        if v["type"] != "assistant" {
            return None;
        }
        let t: Vec<&str> = v["message"]["content"]
            .as_array()?
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect();
        (!t.is_empty()).then(|| t.join("\n"))
    })
}

/// Whether Claude's transcript holds the result of tool call `id` (its
/// question was answered).
fn answered_in(transcript: &str, id: &str) -> bool {
    !id.is_empty() && transcript.lines().any(|l| l.contains("\"tool_result\"") && l.contains(&format!("\"tool_use_id\":\"{id}\"")))
}

/// Status reports from Claude Code hooks in terminal workspaces.
pub fn hook(app: &Shared, ws: &str, event: &str, p: &Value) -> anyhow::Result<()> {
    let w = app.get(ws).ok_or_else(|| anyhow!("That chat no longer exists."))?;
    if let Some(sid) = p["session_id"].as_str()
        && w.session_id.as_deref() != Some(sid) {
            let sid = sid.to_string();
            app.update(&w.id, |w| w.session_id = Some(sid));
        }
    // A question in the terminal is answered (here, on the phone or in the
    // terminal) once its answer is in Claude's transcript, or the user
    // wrote, or the turn ended. Not on any other hook: a sub-agent's tool
    // calls go on while the question waits, and cleared it unseen.
    if event != "notification" && w.pending.iter().any(|p| p["terminal"] == true) {
        let transcript = p["transcript_path"].as_str().and_then(|t| std::fs::read_to_string(t).ok()).unwrap_or_default();
        let done = |q: &Value| {
            matches!(event, "prompt" | "stop")
                || q["request_id"].as_str().and_then(|r| r.strip_prefix("term-")).is_some_and(|id| answered_in(&transcript, id))
        };
        let gone: Vec<Value> = w.pending.iter().filter(|q| q["terminal"] == true && done(q)).cloned().collect();
        for q in &gone {
            app.record(&w.id, json!({"type": "awak_perm_answer", "request_id": q["request_id"], "decision": "allow"}));
        }
        if !gone.is_empty() {
            app.update(&w.id, |w| w.pending.retain(|q| !gone.iter().any(|g| g["request_id"] == q["request_id"])));
        }
    }
    match event {
        "start" => {
            app.update(&w.id, |w| w.status = Status::Idle);
        }
        // Claude asks in its terminal: on Remote Control the chat shows the
        // question too, and answers it there (term::answer_question).
        "tool" if w.chat_view && p["tool_name"] == "AskUserQuestion" => {
            let pending = json!({
                "request_id": format!("term-{}", p["tool_use_id"].as_str().unwrap_or("q")),
                "tool_name": "AskUserQuestion",
                "input": p["tool_input"],
                "terminal": true,
            });
            app.record(&w.id, json!({"type": "awak_perm", "request": pending.clone()}));
            app.update(&w.id, |w| {
                w.pending.push(pending);
                w.status = Status::Waiting;
                w.activity = "Claude has a question".into();
            });
            let q = p["tool_input"]["questions"][0]["question"].as_str().unwrap_or("Claude has a question").to_string();
            app.notify_urgent(Some(&w.id), format!("{} — a question", w.name), q);
        }
        "prompt" => {
            if let Some(t) = p["prompt"].as_str() {
                // Prompts sent through awak are already recorded (a long one
                // comes back wrapped in <pasted_content>, so the words count).
                let known = app.events(&w.id, 10).iter().any(|e| e["type"] == "awak_user" && e["text"].as_str().is_some_and(|x| same_prompt(x, t)));
                if !known {
                    app.record(&w.id, json!({"type": "awak_user", "text": t}));
                }
            }
            crate::term::clear_asking(&w.id);
            // A new prompt (typed on the phone, or sent): whatever it waited
            // for (`awak wait`) is over.
            app.update(&w.id, |w| {
                w.status = Status::Working;
                w.activity.clear();
                w.waiting_for = None;
            });
        }
        "tool" => {
            crate::term::clear_asking(&w.id);
            let tool = p["tool_name"].as_str().unwrap_or("a tool").to_string();
            app.update(&w.id, |w| {
                w.status = Status::Working;
                w.activity = format!("Using {tool}");
            });
        }
        "notification" => {
            let msg = p["message"].as_str().unwrap_or("Claude needs your attention").to_string();
            // Claude's reminder that it sits idle ("Claude is waiting for your
            // input"): nothing is asked, so no notification and no unread mark.
            // It does say the turn is over: one that ended without its Stop
            // hook (interrupted, or an API error) no longer shows as working,
            // which held the chat's checks back for good. Waiting for
            // something (`awak wait`) stays as it is.
            if p["notification_type"] == "idle_prompt" || msg.contains("waiting for your input") {
                let stuck = matches!(w.status, Status::Working | Status::Waiting) && w.waiting_for.is_none() && !w.pending.iter().any(|q| q["terminal"] == true);
                if stuck {
                    crate::term::clear_asking(&w.id);
                    app.update(&w.id, |w| {
                        w.status = Status::Idle;
                        w.activity.clear();
                    });
                }
                return Ok(());
            }
            let needs = msg.contains("permission") || msg.contains("approv") || msg.contains("question");
            if needs {
                app.update(&w.id, |w| {
                    w.status = Status::Waiting;
                    if !w.pending.iter().any(|p| p["terminal"] == true) {
                        w.activity = msg.clone();
                    }
                });
                // A permission in the terminal (Remote Control): what it asks,
                // read off the screen once the dialog is drawn, to answer here.
                if w.chat_view && msg.contains("permission") {
                    let (a, id) = (app.clone(), w.id.clone());
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        let id2 = id.clone();
                        let _ = tokio::task::spawn_blocking(move || crate::term::note_asking(&id2)).await;
                        a.update(&id, |_| {});
                    });
                }
            }
            app.notify(Some(&w.id), w.name.clone(), msg);
        }
        "stop" => {
            let text = p["last_assistant_message"]
                .as_str()
                .map(str::to_string)
                .or_else(|| p["transcript_path"].as_str().and_then(last_reply))
                .unwrap_or_default();
            if w.chat_view {
                // Claude ends the turn a moment before it writes its last
                // reply to the file: the reply first, then the turn's end.
                let a = app.clone();
                tokio::spawn(async move {
                    for _ in 0..30 {
                        crate::follow::step(&a, &w);
                        let last = a.events(&w.id, 5).iter().rev().find(|e| e["type"] == "assistant").map(|e| crate::chat::text_of(&e["message"]["content"]));
                        if text.trim().is_empty() || last.is_some_and(|l| l.trim() == text.trim()) {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    end_turn(&a, &w, text);
                });
            } else {
                end_turn(app, &w, text);
            }
        }
        _ => {}
    }
    Ok(())
}

/// A Remote Control chat shown as working whose turn is over by its
/// conversation's file: it ended without the Stop hook (Claude runs none
/// for an interrupted turn or an API error), so it is idle. Only after a few
/// quiet minutes, so a turn under way is never cut short.
pub fn unstick(app: &Shared, w: Workspace) -> Workspace {
    // Shown as working with no Claude at all (its terminal is gone): stopped.
    if w.kind == Kind::Terminal && w.chat_view && w.status == Status::Working && w.waiting_for.is_none() && !term::alive(&w.id) {
        tracing::info!("{}: shown as working, but its terminal is gone: stopped", w.name);
        return app
            .update(&w.id, |x| {
                x.status = Status::Stopped;
                x.activity.clear();
            })
            .unwrap_or(w);
    }
    let quiet = Utc::now() - w.updated_at > chrono::TimeDelta::minutes(3);
    if w.kind != Kind::Terminal || !w.chat_view || w.status != Status::Working || w.waiting_for.is_some() || !quiet || w.pending.iter().any(|q| q["terminal"] == true) {
        return w;
    }
    if !crate::follow::turn_over(app, &w) {
        return w;
    }
    tracing::info!("{}: shown as working, but its turn is over: idle", w.name);
    crate::term::clear_asking(&w.id);
    app.update(&w.id, |x| {
        x.status = Status::Idle;
        x.activity.clear();
    })
    .unwrap_or(w)
}

/// A terminal workspace's turn ended (its Stop hook): the reply recorded
/// as the turn's end, the workspace idle, and its notification.
fn end_turn(app: &Shared, w: &Workspace, text: String) {
    app.record(&w.id, json!({"type": "result", "result": text}));
    // Waiting for something that will message it (`awak wait`): not done.
    if let Some(what) = app.get(&w.id).and_then(|x| x.waiting_for) {
        app.update(&w.id, |x| {
            x.status = Status::Working;
            x.activity = format!("Waiting for {what}");
            x.unread += 1;
            if !text.trim().is_empty() {
                x.preview = shorten(&text, 160);
            }
        });
        return;
    }
    app.update(&w.id, |w| {
        w.status = Status::Idle;
        w.activity.clear();
        w.unread += 1;
        if !text.trim().is_empty() {
            w.preview = shorten(&text, 160);
        }
        w.branch = git_branch(&w.cwd);
    });
    // A job's crew member says it (crew::finish), so not twice.
    if w.job.is_none() {
        app.notify(Some(&w.id), format!("{} finished", w.name), shorten(&text, 200));
    }
    app.emit(Out::Done { id: w.id.clone(), text });
}

pub fn save_schedule(app: &Shared, mut s: Schedule) -> anyhow::Result<Schedule> {
    sched::parse(&s.cron)?;
    let w = app.resolve(&s.workspace).ok_or_else(|| anyhow!("no workspace named {}", s.workspace))?;
    s.workspace = w.id;
    if s.id.is_empty() {
        s.id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    }
    s.next_run = sched::next_after(&s.cron, Utc::now());
    {
        let mut list = app.schedules.lock().unwrap();
        match list.iter_mut().find(|x| x.id == s.id) {
            Some(x) => {
                s.last_run = x.last_run;
                *x = s.clone();
            }
            None => list.push(s.clone()),
        }
    }
    app.save_schedules();
    Ok(s)
}

pub fn delete_schedule(app: &Shared, id: &str) {
    app.schedules.lock().unwrap().retain(|s| s.id != id);
    app.save_schedules();
}

/// Subfolders for the folder picker.
pub fn list_dirs(path: &str) -> anyhow::Result<(String, Option<String>, Vec<String>)> {
    let p = std::fs::canonicalize(expand(path))?;
    let mut dirs: Vec<String> = std::fs::read_dir(&p)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    dirs.sort_by_key(|d| d.to_lowercase());
    Ok((p.display().to_string(), p.parent().map(|x| x.display().to_string()), dirs))
}

/// Folders the `search` tool looks in for a workspace. `scope`: "workspace"
/// (its folder, and crew memory for crew), "knowledge" (the knowledge
/// folders) or "all".
pub fn rag_roots(app: &Shared, ws: Option<&Workspace>, scope: &str) -> Vec<std::path::PathBuf> {
    let mut roots = vec![];
    let home = std::path::PathBuf::from(expand("~"));
    if scope != "knowledge"
        && let Some(w) = ws {
            // The whole home folder is too broad to index; it gets the
            // knowledge folders only.
            if std::path::Path::new(&w.cwd) != home {
                roots.push(std::path::PathBuf::from(&w.cwd));
            }
            if w.crew.is_some() {
                roots.push(crate::crew::memory_dir(app));
            }
        }
    if scope != "workspace" || ws.is_none() || roots.is_empty() {
        for k in app.settings().knowledge {
            if !k.trim().is_empty() {
                roots.push(std::path::PathBuf::from(expand(k.trim())));
            }
        }
    }
    roots
}

/// Searches for an agent (or the web app) without blocking the runtime.
pub async fn rag_search(app: &Shared, ws: Option<&str>, query: &str, k: usize, scope: &str) -> anyhow::Result<Vec<crate::rag::Hit>> {
    let w = ws.and_then(|id| app.resolve(id));
    let roots = rag_roots(app, w.as_ref(), scope);
    if roots.is_empty() {
        bail!("nothing to search: no workspace folder or knowledge folders");
    }
    let (a, q) = (app.clone(), query.to_string());
    Ok(tokio::task::spawn_blocking(move || a.rag.search(&roots, &q, k)).await?)
}

/// Checks again every `every` minutes (`awak watch`): an awak schedule that
/// sends `what` to the workspace, so it lasts when its Claude stops (idle,
/// a restart), unlike Claude's own timers. Replaces its earlier watch of
/// the same thing; `stop` ends all its watches. Returns what changed.
pub fn watch(app: &Shared, key: &str, every: u32, what: &str, stop: bool) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let mine = |s: &Schedule| s.workspace == w.id && s.name.starts_with(WATCH);
    if stop {
        let n = {
            let mut list = app.schedules.lock().unwrap();
            let before = list.len();
            list.retain(|s| !mine(s));
            before - list.len()
        } + crate::pagewatch::remove(app, &w.id, |n| n.starts_with(WATCH));
        app.save_schedules();
        return Ok(format!("Stopped {n} watch{}.", if n == 1 { "" } else { "es" }));
    }
    let what = what.trim();
    if what.is_empty() {
        bail!("say what to check");
    }
    let every = every.max(1);
    let cron = if every < 60 { format!("*/{every} * * * *") } else { format!("0 */{} * * *", (every / 60).clamp(1, 23)) };
    let name = format!("{WATCH}{}", shorten(what, 60));
    let sched = Schedule {
        id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
        name: name.clone(),
        next_run: sched::next_after(&cron, Utc::now()),
        cron: cron.clone(),
        workspace: w.id.clone(),
        prompt: format!("Watch (every {every} min, `awak watch --stop` ends it): {what}"),
        enabled: true,
        last_run: None,
        last_error: None,
        held_since: None,
        held_told: false,
    };
    let next = sched.next_run;
    {
        let mut list = app.schedules.lock().unwrap();
        list.retain(|s| !(mine(s) && s.name == name));
        list.push(sched);
    }
    app.save_schedules();
    let next = next.map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    Ok(format!("Watching every {every} minutes (next at {next}): a message wakes this chat each time, even after Claude stops.{} End your turn now; `awak watch --stop` ends it.", checkable_hint(what)))
}

/// Said when a timed watch names something awak can check without AI:
/// each of its wakes is a Claude turn, a change-detecting watch is not.
fn checkable_hint(what: &str) -> String {
    let link = what.split_whitespace().map(|w| w.trim_matches(|c: char| "()<>\"'.,;".contains(c))).find(|w| w.starts_with("https://") || w.starts_with("http://"));
    match link {
        Some(l) if crate::review::parse_pr(l).is_some() => format!(
            " This names a pull request: each of these wakes costs a Claude turn, so unless the check needs more than the PR itself, \
run `awak watch --stop` and `awak watch --pr {l} \"<what to do when it changes>\"` instead (checked without AI)."
        ),
        Some(l) => format!(
            " This names a link: if it is a thread or page, `awak watch --page {l}`, or for a build `awak watch --cmd \"<read-only status command>\" --until \"<text when done>\"`, \
is checked without AI and wakes you only on a change; use one of those instead unless the check needs more."
        ),
        None => String::new(),
    }
}

/// `awak watch --page`: awak reads the page every `every` minutes (in the
/// background browser, no AI) and wakes the chat with its new lines and
/// `what` (what to do with them).
pub fn watch_page(app: &Shared, key: &str, url: &str, every: u32, what: &str) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    if !app.settings().background_browser {
        bail!("watching a page needs Teams read through the Chrome extension (Settings → Slack and Teams → Read Teams with the Chrome extension); use `awak watch --every <minutes> \"<what to check>\"` instead");
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("a page is a web link (https://…)");
    }
    if let Some(e) = crate::browser::made_up_teams_link(url) {
        bail!(e);
    }
    let every = every.max(2);
    crate::pagewatch::set(app, crate::pagewatch::PageWatch {
        id: crate::pagewatch::new_id(),
        workspace: w.id.clone(),
        name: format!("{WATCH}{}", shorten(url, 80)),
        url: url.to_string(),
        prepare: None,
        prompt: if what.trim().is_empty() { "Act on what is new there, as the task needs.".into() } else { what.trim().to_string() },
        every,
        next: None,
        seen: vec![],
        started: false,
        waiting: vec![],
        problem: None,
        kind: None,
                last: None,
                checking: false,
                fresh: false,
                retrying: false, goal: None,
    });
    Ok(format!("awak reads {url} every {every} minutes without AI and wakes this chat only when it has new lines (the first look only learns the page). End your turn now; `awak watch --stop` ends it."))
}

/// The name a chat's goal goes by (one at a time).
pub const GOAL: &str = "goal: ";

/// `awak goal`: the chat works until a read-only check says the goal is
/// met (`done` in its output), checked by awak without AI while the chat is
/// free; a not-met result (`failed`, or any changed output without `done`)
/// wakes it to work on it, up to `rounds` times. `stop` ends it.
#[derive(Deserialize, Default)]
pub struct GoalAsk {
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub done: String,
    #[serde(default)]
    pub failed: String,
    #[serde(default)]
    pub rounds: Option<u32>,
    #[serde(default)]
    pub every: Option<u32>,
    #[serde(default)]
    pub stop: bool,
}

pub fn goal(app: &Shared, key: &str, ask: GoalAsk) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let GoalAsk { what, check, done, failed, rounds, every, stop } = ask;
    let (what, rounds, every) = (what.as_str(), rounds.unwrap_or(5), every.unwrap_or(3));
    if stop {
        let n = crate::pagewatch::remove(app, &w.id, |n| n.starts_with(GOAL));
        return Ok(if n > 0 { "Goal ended.".into() } else { "No goal to end.".into() });
    }
    let (check, done) = (check.trim(), done.trim());
    if what.trim().is_empty() || check.is_empty() || done.is_empty() {
        bail!("a goal needs what done looks like, --check \"<read-only status command>\" and --done \"<text its output shows when met>\"");
    }
    if !crate::readonly::watchable(check) {
        bail!("awak runs only checks that read (gh … view/list, git log/status, curl GETs, grep, jq …), not {check}");
    }
    let rounds = rounds.clamp(1, 20);
    crate::pagewatch::remove(app, &w.id, |n| n.starts_with(GOAL));
    crate::pagewatch::set(app, crate::pagewatch::PageWatch {
        id: crate::pagewatch::new_id(),
        workspace: w.id.clone(),
        name: format!("{GOAL}{}", shorten(what.trim(), 80)),
        url: check.to_string(),
        prepare: None,
        prompt: what.trim().to_string(),
        every: every.max(1),
        next: None,
        seen: vec![],
        started: true,
        waiting: vec![],
        problem: None,
        kind: Some("goal".into()),
        last: None,
        checking: false,
        fresh: false,
        retrying: false,
        goal: Some(crate::pagewatch::Goal { done: done.to_string(), failed: failed.trim().to_string(), rounds, round: 0, last: String::new() }),
    });
    Ok(format!(
        "Goal set: {}. awak runs `{check}` every {} minutes without AI while you are not working, and wakes you with the result when it is not met yet (up to {rounds} rounds), or once it shows \"{done}\". Do the first step now if there is one, then end your turn; `awak goal --stop` ends it.",
        what.trim(),
        every.max(1)
    ))
}

/// `awak watch --cmd`: awak runs a read-only command (a CI's status: `gh
/// run view`, a curl GET of Jenkins' API) every `every` minutes without AI,
/// and wakes the chat when its output has new lines, or, with `until`, once
/// when the output contains that text (then the watch ends).
pub fn watch_cmd(app: &Shared, key: &str, cmd: &str, until: &str, every: u32, what: &str) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let cmd = cmd.trim();
    if !crate::readonly::watchable(cmd) {
        bail!("awak runs only commands that read (gh … view/list/api GET, git log/status, curl GETs, grep, jq, cat …): nothing that writes, sends data or deploys. {cmd} is not one; check it another way.");
    }
    let every = every.max(1);
    let until = until.trim();
    crate::pagewatch::set(app, crate::pagewatch::PageWatch {
        id: crate::pagewatch::new_id(),
        workspace: w.id.clone(),
        name: format!("{WATCH}{}", shorten(cmd, 80)),
        url: cmd.to_string(),
        prepare: (!until.is_empty()).then(|| until.to_string()),
        prompt: if what.trim().is_empty() { "Act on it, as the task needs.".into() } else { what.trim().to_string() },
        every,
        next: None,
        seen: vec![],
        started: false,
        waiting: vec![],
        problem: None,
        kind: Some("cmd".into()),
        last: None,
        checking: false,
        fresh: false,
        retrying: false, goal: None,
    });
    Ok(if until.is_empty() {
        format!("awak runs `{cmd}` every {every} minutes without AI and wakes this chat when its output has new lines (the first run only learns it). End your turn now; `awak watch --stop` ends it.")
    } else {
        format!("awak runs `{cmd}` every {every} minutes without AI and wakes this chat once its output contains \"{until}\"; then the watch ends. End your turn now (`awak wait` first, to show what you wait for).")
    })
}

/// `awak watch --pr`: awak reads the pull request with gh every `every`
/// minutes (no AI) and wakes the chat when something changed: its state,
/// a new commit, a review or a comment.
pub fn watch_pr(app: &Shared, key: &str, url: &str, every: u32, what: &str) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let (repo, number) = crate::review::parse_pr(url).ok_or_else(|| anyhow!("not a GitHub pull request link: {url}"))?;
    let canonical = format!("https://github.com/{repo}/pull/{number}");
    let every = every.max(2);
    crate::pagewatch::set(app, crate::pagewatch::PageWatch {
        id: crate::pagewatch::new_id(),
        workspace: w.id.clone(),
        name: format!("{WATCH}{canonical}"),
        url: canonical.clone(),
        prepare: None,
        prompt: if what.trim().is_empty() { "Act on what changed, as the task needs.".into() } else { what.trim().to_string() },
        every,
        next: None,
        seen: vec![],
        started: false,
        waiting: vec![],
        problem: None,
        kind: Some("pr".into()),
        last: None,
                checking: false,
                fresh: false,
                retrying: false, goal: None,
    });
    Ok(format!("awak checks {canonical} every {every} minutes with gh, without AI, and wakes this chat only when something changed (state, commits, reviews, comments). End your turn now; `awak watch --stop` ends it."))
}

/// A watching chat's "watching · next 15:42" moves on with each look (it
/// kept the time set when its turn ended, long past).
pub fn refresh_watching(app: &Shared, id: &str) {
    if let Some(ws) = app.get(id).filter(|x| x.watching.is_some() && matches!(x.status, Status::Idle | Status::Stopped))
        && let Some(next) = app.watch_of(&ws.id)
        && ws.watching.as_deref() != Some(next.as_str())
    {
        app.update(&ws.id, |x| {
            x.watching = Some(next.clone());
            x.activity = format!("Watching · {next}");
        });
    }
}

/// Chats stopped by a passing problem (no network overnight, the API
/// overloaded) keep its red line until their next turn, and a chat that
/// only watches has none. Once Claude's API answers again: the line goes,
/// and a chat whose turn was cut off carries on (at most every 10 minutes).
async fn back_online(app: &Shared) {
    let hit: Vec<Workspace> = app.list().into_iter().filter(|w| w.status != Status::Working && w.problem.as_deref().is_some_and(chat::passing)).collect();
    if hit.is_empty() || !api_reachable().await {
        return;
    }
    for w in hit {
        let cut_off = w.status == Status::Error;
        app.update(&w.id, |x| {
            x.problem = None;
            if x.status == Status::Error {
                x.status = Status::Idle;
            }
        });
        if !cut_off {
            continue;
        }
        let due = {
            let mut last = RESUMED.lock().unwrap();
            let now = std::time::Instant::now();
            let due = last.get(&w.id).is_none_or(|t| now.duration_since(*t) > Duration::from_secs(600));
            if due {
                last.insert(w.id.clone(), now);
            }
            due
        };
        if due {
            let note = format!(
                "The connection to Claude dropped during your last turn ({}). It is back now: carry on from where you stopped. \
Do not repeat steps that already went through (posts, comments, messages, approvals): check first.",
                w.problem.clone().unwrap_or_default()
            );
            if let Err(e) = deliver(app, &w.id, &note, Some("awak")).await {
                tracing::warn!("resume after the connection came back {}: {e:#}", w.name);
            }
        }
    }
    refresh_watching_all(app);
}

/// Claude's API answers (any HTTP answer counts; the user's proxy settings apply).
async fn api_reachable() -> bool {
    let Ok(c) = reqwest::Client::builder().timeout(Duration::from_secs(10)).build() else { return false };
    c.get("https://api.anthropic.com/").send().await.is_ok()
}

fn refresh_watching_all(app: &Shared) {
    for w in app.list().into_iter().filter(|w| w.watching.is_some()) {
        refresh_watching(app, &w.id);
    }
}

static RESUMED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);

static BACKING_UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Two prompts with the same words: Claude Code wraps a long paste in
/// <pasted_content …> tags and may change the spacing.
pub fn same_prompt(a: &str, b: &str) -> bool {
    let words = |s: &str| {
        let mut t = s.trim();
        if t.starts_with("<pasted_content") {
            t = t.split_once('>').map_or(t, |x| x.1);
            t = t.rsplit_once("</pasted_content").map_or(t, |x| x.0);
        }
        t.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    words(a) == words(b)
}

/// Schedules made by `awak watch` start with this.
pub const WATCH: &str = "watch: ";

/// Stops chat processes that have been idle for `idle_stop_minutes`. Their
/// conversation resumes (`--resume`) with the next message; meanwhile the
/// memory is free for other agents (small servers run out fast).
pub async fn idle_reaper(app: Shared) {
    loop {
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || crate::agy_store::check(&a)).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        resume_after_limit(&app).await;
        crate::budget::new_day(&app, chrono::Local::now()).await;
        app.end_stale_watches();
        back_online(&app).await;
        // The automatic backup, when due (Settings), off the timer's thread.
        if !BACKING_UP.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let a = app.clone();
            tokio::task::spawn_blocking(move || {
                crate::backup::auto(&a);
                BACKING_UP.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let minutes = app.settings().idle_stop_minutes;
        if minutes == 0 {
            continue;
        }
        let cutoff = Utc::now() - chrono::Duration::minutes(minutes as i64);
        let running: Vec<String> = app.procs.lock().unwrap().keys().cloned().collect();
        for id in running {
            let Some(w) = app.get(&id) else { continue };
            if w.kind == Kind::Chat && w.status == Status::Idle && w.pending.is_empty() && w.session_id.is_some() && w.updated_at < cutoff && !chat::has_timers(&app, &id) {
                tracing::info!("stopping idle {} (resumes with the next message)", w.name);
                chat::stop(&app, &id);
            }
        }
    }
}

/// Chats stopped by a usage limit carry on by themselves, jobs and review
/// chats included: on their own account once it has reset (and is under its
/// cap), else moved to one with room. Every minute; nothing to press.
pub(crate) async fn resume_after_limit(app: &Shared) {
    let stopped_at_limit = |w: &Workspace| {
        w.problem.as_deref().is_some_and(|p| {
            let p = p.to_lowercase();
            (p.contains("hit your") && p.contains("limit")) || p.contains("usage limit")
        })
    };
    let paused: Vec<Workspace> = app
        .list()
        .into_iter()
        .filter(|w| w.kind == Kind::Chat && !matches!(w.status, Status::Working | Status::Waiting) && w.moving_to.is_none() && w.budget_pause.is_none())
        // On its way to another account now (its Claude is there until the
        // move stops it); after a restart it is not, and goes on here.
        .filter(|w| !(w.activity == LIMIT_MOVE && chat::running_pub(app, &w.id)))
        .filter(|w| w.limit_paused || w.activity.starts_with(LIMIT_WAIT) || (w.status == Status::Error && stopped_at_limit(w)))
        .collect();
    for w in paused {
        // Carrying the ones before it on took a moment: still paused?
        if app.get(&w.id).is_none_or(|x| x.limit_paused != w.limit_paused || x.status != w.status || x.account != w.account) {
            continue;
        }
        let from = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
        let free = !app.is_limited(&from) && !app.at_cap(&from);
        let to = if free { None } else if app.settings().auto_switch_account { app.fresh_account_for(&from, &app.needs(&w.id)) } else { None };
        if !free && to.is_none() {
            continue;
        }
        app.update(&w.id, |x| {
            x.activity.clear();
            x.problem = None;
            x.limit_paused = false;
            if x.status == Status::Error {
                x.status = Status::Idle;
            }
        });
        if let Some(to) = &to {
            match switch_account(app, &w.id, to) {
                Ok(()) => roams(app, &w.id, &from),
                Err(e) => tracing::warn!("{}: not moved after the limit: {e:#}", w.name),
            }
        }
        let note = if free { "The usage limit has reset. Continue where you left off." } else { "This chat moved to an account with room after the usage limit. Continue where you left off." };
        if let Err(e) = deliver(app, &w.id, note, Some("awak")).await {
            tracing::warn!("{}: not resumed after the limit: {e:#}", w.name);
        }
    }
}
/// How a chat waiting at a usage limit says so (chat::handle).
pub const LIMIT_WAIT: &str = "Usage limit: waiting";
/// The same while it moves to another account.
pub const LIMIT_MOVE: &str = "usage limit: moving to another account";

/// Checks and completes settings before they are saved (web and desktop):
/// known permission modes, accounts with an id and a config folder of their
/// own (created), account choices that exist, trimmed folder lists.
pub fn normalize_settings(app: &Shared, s: &mut crate::app::Settings) -> anyhow::Result<()> {
    use crate::app::{AUTO_ACCOUNT, DEFAULT_ACCOUNT};
    for m in [&s.permission_mode, &s.quick_permission_mode] {
        if !MODES.iter().any(|(x, _)| x == m) {
            bail!("unknown permission mode {m}");
        }
    }
    for f in [&mut s.folder, &mut s.quick_folder, &mut s.model, &mut s.quick_model, &mut s.crew_worker_model, &mut s.review_model, &mut s.review_runner, &mut s.jenkins_review_job, &mut s.jenkins_user, &mut s.jenkins_run_log, &mut s.jenkins_review_params, &mut s.jenkins_review_model, &mut s.jenkins_review_effort] {
        *f = f.trim().to_string();
    }
    for f in [&mut s.effort, &mut s.crew_worker_effort, &mut s.review_effort] {
        *f = effort(Some(f))?.unwrap_or_default();
    }
    if !matches!(s.review_runner.as_str(), "jenkins" | "local") {
        bail!("reviews run on jenkins or local, not {:?}", s.review_runner);
    }
    crate::jenkins::job_url(&s.jenkins_review_job).map_err(|e| anyhow!("{e}"))?;
    crate::run_log::parse(&s.jenkins_run_log)?;
    let p = crate::jenkins::params(&s.jenkins_review_params, &[]).map_err(|e| anyhow!("Jenkins parameters: {e}"))?;
    if s.review_runner == "jenkins" && !p.iter().any(|(_, v)| v.contains("{pr_url}")) {
        bail!("one of the Jenkins job's parameters must have {{pr_url}}, the pull request to review");
    }
    if !matches!(s.jenkins_review_effort.as_str(), "" | "low" | "medium" | "high") {
        bail!("Jenkins reviews' effort is low, medium or high, not {:?}", s.jenkins_review_effort);
    }
    if s.update_channel != "beta" {
        s.update_channel = "stable".into();
    }
    // The Jira site: its address without a trailing slash, http(s) only.
    s.jira_site = crate::jira::norm_site(&s.jira_site);
    if !s.jira_site.is_empty() && !(s.jira_site.starts_with("https://") || s.jira_site.starts_with("http://")) {
        bail!("the Jira site is an address like https://acme.atlassian.net");
    }
    // The extension's folder: absolute (after ~), and awak's or empty.
    s.teams_extension_dir = s.teams_extension_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string);
    if let Some(d) = &s.teams_extension_dir {
        crate::ext::ours(&crate::ext::dir_from(Some(d), None, &app.data)?)?;
    }
    // Before any account's folder is made.
    if s.accounts.iter().filter(|a| a.agent == Agent::Antigravity).count() > 1 {
        bail!("awak runs one Antigravity account: its command line is signed in to one at a time");
    }
    let mut seen = std::collections::HashSet::new();
    for a in s.accounts.iter_mut() {
        a.name = a.name.trim().to_string();
        if a.name.is_empty() {
            bail!("every account needs a name");
        }
        if a.id.trim().is_empty() {
            let slug: String = a.name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            a.id = slug.trim_matches('-').to_string();
        }
        if a.id.is_empty() || a.id == DEFAULT_ACCOUNT || a.id == AUTO_ACCOUNT || !seen.insert(a.id.clone()) {
            bail!("pick another name than {}", a.name);
        }
        if a.config_dir.trim().is_empty() {
            a.config_dir = match a.agent {
                Agent::Claude => format!("~/.claude-{}", a.id),
                Agent::Codex => format!("~/.codex-{}", a.id),
                Agent::Antigravity => String::new(),
            };
        }
        // agy keeps its own sign-in, one at a time: no folder of awak's.
        if a.agent == Agent::Antigravity {
            a.config_dir = String::new();
            continue;
        }
        let dir = expand(a.config_dir.trim());
        // In the home folder, and nowhere odd: a settings change cannot
        // make awak create folders elsewhere.
        let home = expand("~");
        if home.is_empty() || !std::path::Path::new(&dir).starts_with(&home) || dir.trim_end_matches('/') == home || a.config_dir.split(['/', '\\']).any(|p| p == "..") {
            bail!("{}'s folder must be inside your home folder", a.name);
        }
        if dir == expand("~/.claude") {
            bail!("~/.claude is the default account; give {} its own folder", a.name);
        }
        if a.agent == Agent::Claude && dir == expand("~/.codex") {
            bail!("~/.codex is Codex's folder; give {} its own folder", a.name);
        }
        std::fs::create_dir_all(&dir).with_context(|| a.config_dir.clone())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let ids: Vec<String> = std::iter::once(DEFAULT_ACCOUNT.to_string()).chain(s.accounts.iter().map(|a| a.id.clone())).collect();
    for a in [&mut s.account, &mut s.quick_account] {
        if a.as_str() != AUTO_ACCOUNT && !ids.contains(a) {
            *a = DEFAULT_ACCOUNT.into();
        }
    }
    s.account_models.iter_mut().for_each(|(_, m)| *m = m.trim().to_string());
    s.account_models.retain(|a, m| ids.contains(a) && !m.is_empty());
    // An effort only where the account's model takes it.
    for e in s.account_efforts.values() {
        effort(Some(e))?;
    }
    let agents: std::collections::HashMap<String, Agent> = s.accounts.iter().map(|a| (a.id.clone(), a.agent)).collect();
    let models: Vec<(String, String)> = ids.iter().map(|a| (a.clone(), crate::models::default_for(s, agents.get(a).copied().unwrap_or_default(), a, false).unwrap_or_default())).collect();
    s.account_efforts.retain(|a, e| models.iter().any(|(id, m)| id == a && crate::models::efforts(app, agents.get(a).copied().unwrap_or_default(), m).contains(&e.as_str())));
    s.account_fallback.retain(|from, to| ids.contains(from) && from != to && (to == AUTO_ACCOUNT || ids.contains(to)));
    s.knowledge = s.knowledge.iter().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
    s.crew_max_subagents = s.crew_max_subagents.clamp(1, 10);
    Ok(())
}

/// Whether an account is signed in, from `claude auth status` (no tokens).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct AccountStatus {
    pub logged_in: bool,
    pub email: Option<String>,
    pub expires: Option<String>,
    pub method: Option<String>,
    /// The model and effort its agent uses by itself (models::own).
    pub model: Option<String>,
    pub effort: Option<String>,
    /// A Claude account: whether Slack is connected there (None: not known).
    pub slack: Option<bool>,
}

pub async fn account_status(app: &Shared, id: &str) -> anyhow::Result<AccountStatus> {
    let (st, _) = tokio::join!(signed_in(app, id), check_connectors(app, id));
    note_signin(app, id, &st);
    let mut st = st?;
    if app.agent_of(Some(id)) == Agent::Claude {
        st.slack = app.has_connector(id, "slack");
    }
    (st.model, st.effort) = crate::models::own(app, id);
    Ok(st)
}

/// Keeps what a check said (App::in_use). A Claude account that has
/// reported its usage works, whatever the check says; another agent that
/// cannot be asked (not installed) is not used.
fn note_signin(app: &Shared, id: &str, st: &anyhow::Result<AccountStatus>) {
    let claude = app.agent_of(Some(id)) == Agent::Claude;
    let yes = match st {
        Ok(s) => s.logged_in || (claude && app.usages.lock().unwrap().contains_key(id)),
        Err(_) if claude => return,
        Err(_) => false,
    };
    app.signins.lock().unwrap().insert(id.to_string(), yes);
}

/// With accounts_in_order: which accounts are signed in, asked when the
/// accounts change and every ten minutes, so no chat is put on one that is
/// not.
pub async fn check_signins(app: Shared) {
    let mut last: Option<(Vec<String>, std::time::Instant)> = None;
    loop {
        if app.settings().accounts_in_order {
            let ids: Vec<String> = app.accounts().into_iter().map(|a| a.id).collect();
            if last.as_ref().is_none_or(|(l, at)| *l != ids || at.elapsed() > Duration::from_secs(600)) {
                for id in &ids {
                    let st = signed_in(&app, id).await;
                    note_signin(&app, id, &st);
                }
                last = Some((ids, std::time::Instant::now()));
            }
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

/// Notes which connectors a Claude account has now: one connected since
/// (or signed out of) counts without waiting for a chat to start there.
async fn check_connectors(app: &Shared, id: &str) {
    if app.agent_of(Some(id)) != Agent::Claude || !app.accounts().iter().any(|a| a.id == id) {
        return;
    }
    match ask_connectors(app, id).await {
        Ok(mut now) => {
            // A connected one that is slow this time stays connected.
            for (name, st) in now.iter_mut().filter(|(_, st)| *st == "pending") {
                if app.connectors.lock().unwrap().get(id).and_then(|c| c.get(name)).is_some_and(|was| was == "connected") {
                    *st = "connected".into();
                }
            }
            app.set_connectors(id, now)
        }
        Err(e) => tracing::debug!("connectors of {id}: {e:#}"),
    }
}

/// An account's connectors at awak's start and every hour.
pub async fn watch_connectors(app: Shared) {
    loop {
        for a in app.accounts() {
            check_connectors(&app, &a.id).await;
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// Asks Claude for an account's MCP servers, as a chat of awak's gets them
/// (`claude mcp list` can say otherwise). No message is sent, so no plan is
/// used. A server with tools counts as connected, whatever its status says.
async fn ask_connectors(app: &Shared, id: &str) -> anyhow::Result<std::collections::HashMap<String, String>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let dir = app.data.join("probe");
    std::fs::create_dir_all(&dir)?;
    let mut cmd = tokio::process::Command::new(&app.claude);
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--settings", r#"{"disableAllHooks":true}"#])
        .current_dir(&dir)
        .envs(app.account_env(Some(id)))
        .env("PATH", &app.path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    for k in crate::app::API_KEY_VARS {
        cmd.env_remove(k);
    }
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().context("no stdin")?;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().context("no stdout")?).lines();
    let ask = async {
        let mut last = None;
        // claude.ai's connectors come a few seconds after the others: the
        // list counts once it stays the same, with none still connecting.
        for n in 0..12 {
            stdin.write_all(format!("{}\n", json!({"type": "control_request", "request_id": format!("mcp-{n}"), "request": {"subtype": "mcp_status"}})).as_bytes()).await?;
            stdin.flush().await?;
            let now: std::collections::HashMap<String, String> = loop {
                let l = lines.next_line().await?.context("claude ended")?;
                let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                if v["type"] != "control_response" {
                    continue;
                }
                let list = v["response"]["response"]["mcpServers"].as_array().context("claude does not list its connectors")?;
                break list
                    .iter()
                    .filter_map(|m| {
                        let tools = m["tools"].as_array().is_some_and(|t| !t.is_empty());
                        Some((m["name"].as_str()?.to_string(), if tools { "connected".into() } else { m["status"].as_str()?.to_string() }))
                    })
                    .collect();
            };
            if n >= 3 && last.as_ref() == Some(&now) && !now.values().any(|s| s == "pending") {
                return Ok(now);
            }
            last = Some(now);
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        last.context("no answer")
    };
    let r = tokio::time::timeout(Duration::from_secs(40), ask).await.context("no answer in time")?;
    let _ = child.kill().await;
    r
}

async fn signed_in(app: &Shared, id: &str) -> anyhow::Result<AccountStatus> {
    if !app.accounts().iter().any(|a| a.id == id) {
        bail!("no such account");
    }
    if app.agent_of(Some(id)) == Agent::Codex {
        return crate::codex::status(app, id).await;
    }
    if app.agent_of(Some(id)) == Agent::Antigravity {
        return crate::antigravity::status(app, id).await;
    }
    let mut cmd = tokio::process::Command::new(&app.claude);
    cmd.args(["auth", "status", "--json"]).envs(app.account_env(Some(id))).env("PATH", &app.path).kill_on_drop(true);
    for k in crate::app::API_KEY_VARS {
        cmd.env_remove(k);
    }
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.context("claude auth status timed out")??;
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let s = |k: &str| v[k].as_str().map(str::to_string);
    Ok(AccountStatus { logged_in: v["loggedIn"].as_bool().unwrap_or(false), email: s("email"), expires: s("loginExpiresAt"), method: s("authMethod"), ..Default::default() })
}

/// Connecting an MCP server (signing in to Slack, say) needs Claude's own
/// interface: opens it for the chat's account in its folder, in a terminal
/// workspace, and types `/mcp`, where the server's Authenticate is.
pub async fn connect_mcp(app: &Shared, id: &str) -> anyhow::Result<Workspace> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    let account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let name = format!("connect-{account}");
    if let Some(t) = app.resolve(&name).filter(|t| t.kind == Kind::Terminal) {
        delete(app, &t.id);
    }
    let t = create(app, NewWs { name: Some(name), cwd: w.cwd.clone(), kind: Some(Kind::Terminal), account: Some(account), ..NewWs::default() }).await?;
    let (a, t2) = (app.clone(), t.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let _ = tokio::task::spawn_blocking(move || term::send(&a, &t2, "/mcp")).await;
    });
    app.update(id, |x| x.mcp_issues.clear());
    Ok(t)
}

/// Signing in needs Claude's own interface: opens it in a terminal
/// workspace for the account, where `/login` shows the link and takes the
/// code. Reuses that workspace if it is still there.
pub async fn account_login(app: &Shared, id: &str) -> anyhow::Result<Workspace> {
    if !app.accounts().iter().any(|a| a.id == id) {
        bail!("no such account");
    }
    if app.agent_of(Some(id)) == Agent::Codex {
        bail!("Codex accounts sign in with a code: press Sign in.");
    }
    let name = format!("login-{id}");
    if let Some(w) = app.resolve(&name).filter(|w| w.kind == Kind::Terminal) {
        // Antigravity's ends with the sign-in: another one starts again.
        if app.agent(&w) == Agent::Antigravity {
            crate::term::start(app, &w)?;
        }
        return Ok(w);
    }
    create(app, NewWs { name: Some(name), cwd: "~".into(), kind: Some(Kind::Terminal), account: Some(id.to_string()), ..NewWs::default() }).await
}

#[cfg(test)]
mod tests {

    /// A timed watch that names a PR or a link is pointed at the watch that
    /// checks it without AI.
    #[test]
    fn a_timed_watch_on_something_checkable_is_pointed_elsewhere() {
        let pr = super::checkable_hint("Check https://github.com/acme/api/pull/7 for new reviews");
        assert!(pr.contains("awak watch --pr https://github.com/acme/api/pull/7"), "{pr}");
        assert!(super::checkable_hint("Is the build at (https://ci.example.com/job/api/) green?").contains("--page https://ci.example.com/job/api/`"));
        assert_eq!(super::checkable_hint("Ask Dana again about the release notes"), "");
    }

    /// Antigravity: one account, with no folder of awak's; where chats go
    /// at a limit names accounts that are there.
    #[test]
    fn one_antigravity_account_and_fallbacks_that_exist() {
        let d = crate::test_dir().join(format!("awak-agy-settings-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(d.clone(), "claude".into(), String::new()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: "Google".into(), config_dir: "~/elsewhere".into(), agent: crate::agent::Agent::Antigravity };
        let mut s = crate::app::Settings { accounts: vec![acct("agy")], ..Default::default() };
        for (a, b) in [("agy", "default"), ("default", "auto"), ("gone", "agy"), ("agy2", "agy")] {
            s.account_fallback.insert(a.into(), b.into());
        }
        super::normalize_settings(&app, &mut s).unwrap();
        assert_eq!(s.accounts[0].config_dir, "");
        assert_eq!(s.account_fallback.len(), 2);
        s.accounts.push(acct("agy2"));
        assert!(super::normalize_settings(&app, &mut s).unwrap_err().to_string().contains("one Antigravity account"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_terminal_question_is_answered_only_by_its_own_result() {
        let t = "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_q1\",\"name\":\"AskUserQuestion\"}]}}\n{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_b2\",\"content\":\"hi\"}]}}";
        assert!(!answered_in(t, "toolu_q1"), "a sub-agent's Bash result is not the answer");
        let t2 = format!("{t}\n{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_q1\",\"content\":\"Yes\"}}]}}}}");
        assert!(answered_in(&t2, "toolu_q1"));
        assert!(!answered_in(&t2, ""));
    }

    use super::*;

    /// A chat moving to an account that has an older copy of its
    /// conversation (from an earlier move) takes the newest one; the older
    /// is kept beside it.
    #[test]
    fn a_move_takes_the_newest_conversation() {
        let dir = crate::test_dir().join(format!("awak-fetchsess-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("cfg-a"), dir.join("cfg-b"));
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let acct = |id: &str, d: &std::path::Path| crate::app::Account { id: id.into(), name: id.into(), config_dir: d.display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("a", &a), acct("b", &b)], ..Default::default() });
        let cwd = "/work/shop";
        let (pa, pb) = (a.join("projects").join(project_slug(cwd)), b.join("projects").join(project_slug(cwd)));
        std::fs::create_dir_all(&pa).unwrap();
        std::fs::create_dir_all(&pb).unwrap();
        std::fs::write(pb.join("s1.jsonl"), "old\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(pa.join("s1.jsonl"), "old\nnew\n").unwrap();
        assert_eq!(fetch_session(&app, "b", "s1", cwd).as_deref(), Some("a"));
        assert_eq!(std::fs::read_to_string(pb.join("s1.jsonl")).unwrap(), "old\nnew\n");
        assert_eq!(std::fs::read_to_string(pb.join("s1.jsonl.older")).unwrap(), "old\n");
        // Now the newest is here: nothing to fetch.
        assert_eq!(fetch_session(&app, "b", "s1", cwd), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A move that finds only a copy of the conversation older than the
    /// chat's last reply in awak does not resume it: a new conversation,
    /// told this chat's recent messages with its next message, once.
    #[test]
    fn a_move_does_not_resume_an_older_conversation() {
        let dir = crate::test_dir().join(format!("awak-stalemove-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("cfg-a"), dir.join("cfg-b"));
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let acct = |id: &str, d: &std::path::Path| crate::app::Account { id: id.into(), name: id.into(), config_dir: d.display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("a", &a), acct("b", &b)], ..Default::default() });
        let cwd = dir.join("work");
        std::fs::create_dir_all(&cwd).unwrap();
        let now = Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "inbox", "cwd": cwd.display().to_string(), "kind": "chat", "permission_mode": "default",
            "status": "idle", "account": "a", "session_id": "s1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        app.record("w1", json!({"type": "awak_user", "text": "Check Teams for PR-12"}));
        app.record("w1", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "PR-12 is approved."}]}}));
        // b has a copy of s1 from days ago, and it is the only one.
        let pb = b.join("projects").join(project_slug(&cwd.display().to_string()));
        std::fs::create_dir_all(&pb).unwrap();
        let f = std::fs::File::create(pb.join("s1.jsonl")).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 86_400)).unwrap();
        move_account(&app, "w1", "b").unwrap();
        let w = app.get("w1").unwrap();
        assert_eq!((w.account.as_deref(), w.session_id.as_deref()), (Some("b"), None), "not resumed");
        let msg = with_brief(&app, &w, "Go on.");
        assert!(msg.contains("User: Check Teams for PR-12") && msg.contains("You: PR-12 is approved.") && msg.ends_with("Go on."), "{msg}");
        assert_eq!(with_brief(&app, &app.get("w1").unwrap(), "Next."), "Next.", "told once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// --page needs the background browser; --pr does not (gh). Both are
    /// watches of that chat, show as watching, and end with --stop.
    #[tokio::test]
    async fn page_and_pr_watches() {
        let dir = crate::test_dir().join(format!("awak-pagepr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let w = create(&app, NewWs { name: Some("pr-watch".into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..Default::default() }).await.unwrap();
        assert!(watch_page(&app, "pr-watch", "https://teams.microsoft.com/l/message/1", 5, "reply").is_err(), "no background browser");
        let said = watch_pr(&app, "pr-watch", "https://github.com/o/r/pull/7/files", 5, "re-review when pushed").unwrap();
        assert!(said.contains("https://github.com/o/r/pull/7 every 5 minutes"), "{said}");
        assert!(watch_pr(&app, "pr-watch", "https://github.com/o/r/issues/7", 5, "").is_err(), "a pull request link");
        let mut s = app.settings();
        s.background_browser = true;
        app.save_settings(s);
        watch_page(&app, "pr-watch", "https://teams.microsoft.com/l/message/1", 1, "").unwrap();
        assert!(watch_page(&app, "pr-watch", "file:///etc/passwd", 5, "").is_err(), "web links only");
        let mine: Vec<crate::pagewatch::PageWatch> = crate::pagewatch::load(&app).into_iter().filter(|p| p.workspace == w.id).collect();
        assert_eq!(mine.len(), 2);
        let pr = mine.iter().find(|p| p.kind.as_deref() == Some("pr")).unwrap();
        assert_eq!((pr.url.as_str(), pr.every, pr.prompt.as_str()), ("https://github.com/o/r/pull/7", 5, "re-review when pushed"));
        let page = mine.iter().find(|p| p.kind.is_none()).unwrap();
        assert_eq!((page.every, page.prompt.as_str()), (2, "Act on what is new there, as the task needs."), "at least 2 minutes; a default task");
        assert!(app.watch_of(&w.id).is_some_and(|n| n.starts_with("next ")), "counts as watching");
        assert_eq!(watch(&app, "pr-watch", 0, "", true).unwrap(), "Stopped 2 watches.");
        assert!(crate::pagewatch::load(&app).iter().all(|p| p.workspace != w.id));
        assert_eq!(app.watch_of(&w.id), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat left waiting at a usage limit carries on by itself once its
    /// account has reset.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_chat_at_the_limit_carries_on_after_the_reset() {
        // Why a chat was not carried on (a warning), shown if the test fails.
        let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::WARN).try_init();
        let dir = crate::test_dir().join(format!("awak-resume-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\nwhile IFS= read -r line; do echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}'; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let w = create(&app, NewWs { name: Some("job".into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..Default::default() }).await.unwrap();
        let waiting = format!("{LIMIT_WAIT} for a reset, or pick another account");
        app.update(&w.id, |x| {
            x.status = Status::Idle;
            x.activity = waiting.clone();
        });
        // Still at its limit, no other account: it keeps waiting.
        app.mark_limited(crate::app::DEFAULT_ACCOUNT);
        resume_after_limit(&app).await;
        assert_eq!(app.get(&w.id).unwrap().activity, waiting);
        // The reset: it carries on with a message from awak.
        app.limited.lock().unwrap().clear();
        resume_after_limit(&app).await;
        assert!(app.get(&w.id).unwrap().activity.is_empty());
        // A review chat whose line the watch rewrote, or one that stopped in
        // an error at the limit: still carried on.
        let r = create(&app, NewWs { name: Some("review".into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..Default::default() }).await.unwrap();
        app.update(&r.id, |x| {
            x.status = Status::Idle;
            x.activity = "Watching · next 15:42".into();
            x.limit_paused = true;
        });
        let e = create(&app, NewWs { name: Some("errored".into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..Default::default() }).await.unwrap();
        app.update(&e.id, |x| {
            x.status = Status::Error;
            x.problem = Some("You've hit your 5-hour limit · resets 2:40pm".into());
        });
        resume_after_limit(&app).await;
        for id in [&r.id, &e.id] {
            let x = app.get(id).unwrap();
            assert!(!x.limit_paused && x.problem.is_none(), "{}: resumed", x.name);
            // All its events: the agent's own answer can come after awak's line.
            assert!(app.events(id, 200).iter().any(|ev| ev["type"] == "awak_user" && ev["from"] == "awak"), "{}: told to carry on: {:?}", x.name, app.events(id, 200));
            crate::chat::stop(&app, id);
        }
        assert!(app.events(&w.id, 200).iter().any(|e| e["type"] == "awak_user" && e["from"] == "awak" && e["text"].as_str().is_some_and(|t| t.contains("usage limit has reset"))));
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_watch_outlives_claude() {
        let dir = crate::test_dir().join(format!("awak-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let w = create(&app, NewWs { name: Some("pr-watch".into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..Default::default() }).await.unwrap();
        let said = watch(&app, "pr-watch", 10, "re-check PR #363 and its thread", false).unwrap();
        assert!(said.starts_with("Watching every 10 minutes"), "{said}");
        // Again: replaced, not doubled; another thing: its own.
        watch(&app, "pr-watch", 5, "re-check PR #363 and its thread", false).unwrap();
        watch(&app, "pr-watch", 30, "the nightly build", false).unwrap();
        let mine: Vec<crate::sched::Schedule> = app.schedules.lock().unwrap().iter().filter(|s| s.workspace == w.id).cloned().collect();
        assert_eq!(mine.len(), 2);
        assert!(mine.iter().any(|s| s.cron == "*/5 * * * *" && s.prompt.contains("PR #363") && s.enabled && s.next_run.is_some()));
        assert!(watch(&app, "pr-watch", 10, "  ", false).is_err());
        assert_eq!(watch(&app, "pr-watch", 0, "", true).unwrap(), "Stopped 2 watches.");
        assert!(app.schedules.lock().unwrap().iter().all(|s| s.workspace != w.id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_back_from_the_terminal_is_not_shown_twice() {
        let sent = "[from schedule Slack check] Check Slack.\nThen handle it.";
        assert!(same_prompt(sent, "<pasted_content id=\"5367\">\n[from schedule Slack check] Check Slack.\n Then handle it.\n</pasted_content id=\"5367\">"));
        assert!(!same_prompt(sent, "[from schedule Slack check] Check Teams."));
    }


    /// A chat that went to the phone once already: the conversation file has
    /// its past prompts, and the log has one Claude read without awak
    /// hearing so (it was stopped for the move).
    fn phone_chat(name: &str, question: &str) -> (Shared, std::path::PathBuf) {
        let dir = crate::test_dir().join(format!("awak-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = dir.join("cfg");
        let proj = dir.join("data/proj");
        std::fs::create_dir_all(&proj).unwrap();
        // A fake Claude. `-p`: the chat, which logs what it is given. Else the
        // terminal: a resumed conversation's past prompts, then `question`;
        // Enter on its third option (Copy to …) goes on to the input box,
        // which logs what is typed; any other option quits. With a file
        // `confirm`, Claude then asks "Copy this session to …?" (on Go Back),
        // and on Continue keeps that up for 3 s while it copies the
        // conversation to a new session, copy-1, which it resumes without
        // asking. Each start's --resume and each answer are logged.
        let fake = dir.join("fake-claude");
        let file = cfg.join("projects").join(project_slug(&proj.display().to_string())).join("s1.jsonl");
        let script = format!(
            r#"#!/bin/sh
resume=$(printf '%s' "$*" | grep -o -e '--resume [^ ]*' | cut -d' ' -f2)
keys() {{ IFS= read -r k; printf '%s\n' "$k" >> '{answers}'; d=$(printf '%s' "$k" | grep -o -E '\[B|OB' | wc -l); u=$(printf '%s' "$k" | grep -o -E '\[A|OA' | wc -l); }}
box() {{ printf '╭──────╮\n│ >    │\n╰──────╯\n? for shortcuts\n'; while IFS= read -r l; do printf '%s\n' "$l" >> '{typed}'; done; }}
case " $* " in
  *" -p "*) echo "chat $resume" >> '{launches}'
     echo '{{"type":"system","subtype":"init","session_id":"'"$resume"'","model":"fake"}}'
     while IFS= read -r l; do printf '%s\n' "$l" >> '{chat}'; echo '{{"type":"result","subtype":"success","result":"ok","is_error":false}}'; done ;;
  *) stty -echo
     echo "terminal $resume" >> '{launches}'
     [ "$resume" = copy-1 ] && {{ box; exit 0; }}
     i=0; while [ $i -lt 20 ]; do echo "earlier output $i"; i=$((i+1)); done
     printf '❯ what are you watching at?\n  PR 12 and the deploy.\n❯ check slack\n  Nothing new.\n❯ go on\n  Done.\n\n'
     sleep 1
     printf '{question}'
     keys
     [ $(( ((d - u) % 3 + 3) % 3 )) -eq 2 ] || exit 0
     if [ -e '{confirm}' ]; then
       printf '\033[2J\033[HCopy this session to dana@example.com?\nContinuing this conversation in a new account shares its history.\n  Continue\n❯ Go Back\nenter to confirm · esc to cancel\n'
       keys
       [ $((u - d)) -eq 1 ] || exit 0
       sleep 3
       cp '{orig}' '{copy}'
       printf '\033[2J\033[HCopied to dana@example.com.\n'
     else printf '\033[2J\033[H'
     fi
     box ;;
esac
"#,
            chat = dir.join("chat.log").display(),
            typed = dir.join("typed.log").display(),
            answers = dir.join("answers.log").display(),
            launches = dir.join("launches.log").display(),
            confirm = dir.join("confirm").display(),
            orig = file.display(),
            copy = file.with_file_name("copy-1.jsonl").display(),
        );
        std::fs::write(&fake, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: cfg.display().to_string(), agent: Default::default() }],
            ..Default::default()
        });
        let now = Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": name, "name": "inbox", "cwd": proj.display().to_string(), "kind": "chat", "permission_mode": "default",
            "status": "idle", "account": "work", "session_id": "s1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let t = |m: i64| (now - chrono::TimeDelta::minutes(60 - m)).to_rfc3339();
        let log = [
            json!({"type": "awak_user", "text": "check slack", "uuid": "u0", "held": false, "ts": t(0)}),
            json!({"type": "awak_taken", "uuid": "u0", "ts": t(0)}),
            json!({"type": "result", "result": "Nothing new.", "ts": t(1)}),
            json!({"type": "awak_user", "text": "what are you watching at?", "uuid": "u1", "held": false, "ts": t(10)}),
            json!({"type": "awak_exit", "ok": true, "ts": t(11)}),
        ];
        std::fs::create_dir_all(app.log_path(name).parent().unwrap()).unwrap();
        std::fs::write(app.log_path(name), log.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let prompt = |m: i64, text: &str| json!({"type": "user", "timestamp": t(m), "message": {"role": "user", "content": text}}).to_string();
        std::fs::write(&file, [prompt(0, "check slack"), prompt(10, "what are you watching at?")].join("\n") + "\n").unwrap();
        (app, dir)
    }

    fn count(path: &std::path::Path, what: &str) -> usize {
        std::fs::read_to_string(path).unwrap_or_default().matches(what).count()
    }

    async fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..300 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("timed out waiting for {what}");
    }

    const ACCOUNT_QUESTION: &str = "This session belongs to another account\nStarted as    another account\nLogged in as  dana@example.com\n❯ Exit Claude Code\n  Change login\n  Copy to dana@example.com and continue\nenter to confirm · esc to exit\n";

    /// 📱 Phone on a conversation from another account, past prompts above
    /// its question: the question is answered (Copy to …), and a message
    /// sent while Claude starts waits, then arrives in its input box, once.
    #[tokio::test(flavor = "multi_thread")]
    async fn phone_answers_the_account_question_before_a_message() {
        let id = "phone-copy";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        let phone = tokio::spawn({
            let app = app.clone();
            async move { to_phone(&app, id).await }
        });
        wait_until("a terminal", || app.get(id).is_some_and(|w| w.kind == Kind::Terminal) && term::alive(id)).await;
        deliver(&app, id, "ignore PR 23, let them do the merge", None).await.unwrap();
        phone.await.unwrap().unwrap();
        let typed = dir.join("typed.log");
        // Typed once Claude is ready; the fake logs it a moment later.
        wait_until("it is typed", || count(&typed, "ignore PR 23, let them do the merge") > 0).await;
        assert_eq!(count(&typed, "ignore PR 23, let them do the merge"), 1, "typed into the input box once: {:?}", std::fs::read_to_string(&typed));
        assert_eq!(count(&typed, "what are you watching"), 0, "no old prompt");
        let w = app.get(id).unwrap();
        assert!(w.kind == Kind::Terminal && term::alive(id), "Remote Control goes on");
        let said: Vec<String> = app.events(id, 50).iter().filter(|e| e["type"] == "awak_user").filter_map(|e| e["text"].as_str().map(str::to_string)).collect();
        assert_eq!(said.iter().filter(|t| t.contains("ignore PR 23")).count(), 1, "recorded once: {said:?}");
        assert!(chat::undelivered(&app, id).is_empty(), "the old prompt counts as read");
        term::stop(&app, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 📱 Phone where Claude asks what awak cannot answer: back to chat mode,
    /// and the message sent meanwhile goes there once, no old prompt with it.
    #[tokio::test(flavor = "multi_thread")]
    async fn phone_that_cannot_start_sends_the_message_to_the_chat() {
        let id = "phone-fallback";
        let (app, dir) = phone_chat(id, "This session belongs to another account\n❯ Exit Claude Code\n  Change login\nenter to confirm · esc to exit\n");
        let phone = tokio::spawn({
            let app = app.clone();
            async move { to_phone(&app, id).await }
        });
        wait_until("a terminal", || app.get(id).is_some_and(|w| w.kind == Kind::Terminal) && term::alive(id)).await;
        deliver(&app, id, "ignore PR 23, let them do the merge", None).await.unwrap();
        assert!(phone.await.unwrap().is_err(), "Remote Control could not start");
        let w = app.get(id).unwrap();
        assert!(w.kind == Kind::Chat && !term::alive(id), "back in chat mode");
        let chat_log = dir.join("chat.log");
        wait_until("the chat got it", || count(&chat_log, "ignore PR 23") > 0).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(count(&chat_log, "ignore PR 23, let them do the merge"), 1, "{:?}", std::fs::read_to_string(&chat_log));
        assert_eq!(count(&chat_log, "what are you watching"), 0, "the old prompt is not sent again");
        assert_eq!(count(&dir.join("typed.log"), "ignore"), 0, "nothing typed into the question");
        let said: Vec<String> = app.events(id, 50).iter().filter(|e| e["type"] == "awak_user").filter_map(|e| e["text"].as_str().map(str::to_string)).collect();
        assert_eq!(said.iter().filter(|t| t.contains("ignore PR 23")).count(), 1, "recorded once: {said:?}");
        assert!(app.events(id, 50).iter().any(|e| e["type"] == "awak_note" && e["text"].as_str().is_some_and(|t| t.contains("could not start"))));
        chat::stop(&app, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Back in chat mode, a message Claude read before it stopped (it is in
    /// its conversation, though awak never heard so) is not sent again with
    /// the next one.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_prompt_read_before_a_stop_is_not_sent_again() {
        let id = "phone-stale";
        let (app, dir) = phone_chat(id, "");
        let w = app.get(id).unwrap();
        chat::send(&app, &w, "ignore PR 23", None).unwrap();
        let chat_log = dir.join("chat.log");
        wait_until("the chat got it", || count(&chat_log, "ignore PR 23") > 0).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(count(&chat_log, "what are you watching"), 0, "{:?}", std::fs::read_to_string(&chat_log));
        assert_eq!(count(&chat_log, "ignore PR 23"), 1);
        chat::stop(&app, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lines_of(path: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(path).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Claude keeps "Copy this session to …?" up for a while as it copies:
    /// each question is answered once, and no key lands in the input box
    /// after it (Up there would recall a prompt, Enter would send it).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_slow_copy_is_answered_once() {
        let id = "phone-slowcopy";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        std::fs::write(dir.join("confirm"), "").unwrap();
        to_phone(&app, id).await.unwrap();
        assert_eq!(lines_of(&dir.join("answers.log")).len(), 2, "one answer to each question: {:?}", lines_of(&dir.join("answers.log")));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(lines_of(&dir.join("typed.log")).is_empty(), "nothing typed into the input box: {:?}", lines_of(&dir.join("typed.log")));
        assert!(term::alive(id) && term::capture(id, 0).contains("? for shortcuts"), "at its input box");
        term::stop(&app, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// After Claude copied the conversation to this account, the workspace
    /// goes on in the copy: chat mode and the next Phone resume it, and it
    /// is not copied again.
    /// Each Remote Control session has its own dated name; the next one up
    /// names the earlier ones to archive in the Claude app, once.
    #[test]
    fn earlier_remote_sessions_are_named_to_archive() {
        let id = "phone-names";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        let w = app.get(id).unwrap();
        let name = remote_name(&app, &w);
        assert!(name.starts_with("awak · ") && name.split(" · ").count() == 3, "{name}");
        app.update(id, |w| w.remote_name = Some("awak · inbox · 16 Dec 09:10".into()));
        remote_started(&app, id, "https://claude.ai/code/session_A".into());
        let notes = |app: &Shared| app.events(id, 50).iter().filter(|e| e["type"] == "awak_note").map(|e| e["text"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        assert!(notes(&app).iter().all(|t| !t.contains("Archive")), "the first one: nothing to archive");
        // A new start: the first session goes on the list, the next one up names it.
        app.update(id, |w| {
            retire_remote(w);
            w.remote_name = Some("awak · inbox · 17 Dec 11:50".into());
        });
        remote_started(&app, id, "https://claude.ai/code/session_B".into());
        let w = app.get(id).unwrap();
        assert_eq!(w.remote_url.as_deref(), Some("https://claude.ai/code/session_B"));
        assert!(w.remote_old.is_empty(), "told once");
        let n = notes(&app);
        let last = n.last().unwrap();
        assert!(last.contains("\"awak · inbox · 17 Dec 11:50\"") && last.contains("\"awak · inbox · 16 Dec 09:10\" (https://claude.ai/code/session_A)"), "{last}");
        // Restarted on the same conversation: Claude reattaches to the same
        // session. It keeps its name, and nothing is said.
        let said = n.len();
        app.update(id, |w| {
            retire_remote(w);
            w.remote_name = Some("awak · inbox · 17 Dec 17:37".into());
        });
        assert_eq!(remote_kept(&app.get(id).unwrap()).as_deref(), Some("awak · inbox · 17 Dec 11:50"), "what the next start calls it");
        remote_started(&app, id, "https://claude.ai/code/session_B".into());
        let w = app.get(id).unwrap();
        assert_eq!(w.remote_name.as_deref(), Some("awak · inbox · 17 Dec 11:50"), "the name it has in the app");
        assert!(w.remote_old.is_empty());
        assert_eq!(notes(&app).len(), said, "the live session is never named to archive");
        assert_eq!(listed("\"a · b · 1 Jan 10:00\""), ("a · b · 1 Jan 10:00".to_string(), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stopping Remote Control keeps its session (name and address): the
    /// note says Phone uses it again, and when the next Phone comes back on
    /// the same address it keeps that name and is never named to archive.
    #[test]
    fn a_stopped_remote_session_is_reused_by_name() {
        let id = "phone-reuse";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        let url = "https://claude.ai/code/session_R";
        app.update(id, |w| {
            w.kind = Kind::Terminal;
            w.chat_view = true;
            w.remote_control = true;
            w.remote_name = Some("awak · inbox · 18 Dec 09:10".into());
            w.remote_url = Some(url.into());
            w.status = Status::Idle;
        });
        to_chat(&app, id).unwrap();
        let w = app.get(id).unwrap();
        assert!(w.kind == Kind::Chat && w.remote_name.is_none() && w.remote_url.is_none());
        assert_eq!(w.remote_old, [format!("\"awak · inbox · 18 Dec 09:10\" ({url})")]);
        let notes = |app: &Shared| app.events(id, 50).iter().filter(|e| e["type"] == "awak_note").map(|e| e["text"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        let back = notes(&app).into_iter().find(|t| t.starts_with("Back in chat mode")).unwrap();
        assert!(back.contains("Phone uses it again next time") && back.contains("if you are done with Remote Control"), "{back}");
        // The next Phone (term::start gives a new dated name) reattaches to it.
        let said = notes(&app).len();
        app.update(id, |w| {
            retire_remote(w);
            w.remote_name = Some("awak · inbox · 18 Dec 10:20".into());
        });
        remote_started(&app, id, url.into());
        let w = app.get(id).unwrap();
        assert_eq!(w.remote_name.as_deref(), Some("awak · inbox · 18 Dec 09:10"), "the name it has in the app");
        assert!(w.remote_old.is_empty());
        assert_eq!(notes(&app).len(), said, "nothing to archive");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without the conversation's first prompt, another chat's file in the
    /// same folder (a review chat's, say) is never taken for its copy.
    #[test]
    fn no_first_prompt_adopts_nothing() {
        let id = "phone-nofirst";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        let w = app.get(id).unwrap();
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        let folder = dir.join("cfg/projects").join(project_slug(&w.cwd));
        std::fs::create_dir_all(&folder).unwrap();
        for e in std::fs::read_dir(&folder).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        std::fs::write(folder.join("review-1.jsonl"), "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"[from awak review] look at PR 7\"}}\n").unwrap();
        assert_eq!(adopt_copy(&app, id, since), None);
        assert_eq!(app.get(id).unwrap().session_id, w.session_id, "kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn phone_goes_on_in_the_copy() {
        let id = "phone-copyid";
        let (app, dir) = phone_chat(id, ACCOUNT_QUESTION);
        std::fs::write(dir.join("confirm"), "").unwrap();
        to_phone(&app, id).await.unwrap();
        assert_eq!(app.get(id).unwrap().session_id.as_deref(), Some("copy-1"));
        to_chat(&app, id).unwrap();
        deliver(&app, id, "still there?", None).await.unwrap();
        let chat_log = dir.join("chat.log");
        wait_until("the chat got it", || count(&chat_log, "still there?") > 0).await;
        assert_eq!(app.get(id).unwrap().session_id.as_deref(), Some("copy-1"), "chat mode stays on the copy");
        to_phone(&app, id).await.unwrap();
        assert_eq!(lines_of(&dir.join("launches.log")), ["terminal s1", "chat copy-1", "terminal copy-1"]);
        assert_eq!(lines_of(&dir.join("answers.log")).len(), 2, "copied once");
        assert_eq!(app.get(id).unwrap().session_id.as_deref(), Some("copy-1"));
        term::stop(&app, id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat's own effort wins, then the setting for its kind, then the one
    /// for all; none set: Claude Code's default (no flag).
    #[test]
    fn effort_by_chat_kind_and_setting() {
        let dir = crate::test_dir().join(format!("awak-effort-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let ws = |id: &str| -> Workspace {
            serde_json::from_value(json!({"id": id, "name": id, "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "stopped", "created_at": now, "updated_at": now})).unwrap()
        };
        let (chat, mut job, mut review) = (ws("c"), ws("j"), ws("r"));
        job.job = Some("j1".into());
        review.review = true;
        assert_eq!(effort_of(&app, &chat), None);
        app.save_settings(crate::app::Settings { effort: "high".into(), review_effort: "medium".into(), ..Default::default() });
        assert_eq!([&chat, &job, &review].map(|w| effort_of(&app, w).unwrap()), ["high", "high", "medium"]);
        review.effort = Some("max".into());
        assert_eq!(effort_of(&app, &review).as_deref(), Some("max"));
        // The account's, before the one for all; not on a model without effort.
        let mut s = app.settings();
        s.account_efforts.insert("default".into(), "low".into());
        app.save_settings(s);
        let mut old = ws("o");
        old.model = Some("claude-haiku-4-5".into());
        assert_eq!([&chat, &job, &old].map(|w| effort_of(&app, w).unwrap()), ["low", "low", "high"]);
        app.insert(chat);
        assert!(set_effort(&app, "c", "extreme").is_err());
        set_effort(&app, "c", "low").unwrap();
        assert_eq!(app.get("c").unwrap().effort.as_deref(), Some("low"));
        set_effort(&app, "c", "").unwrap();
        assert_eq!(app.get("c").unwrap().effort, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Accounts used in order: a chat awak moved goes back up the order with
    /// its next message once there is plan again; one the user placed stays.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_moved_chat_goes_back_to_the_first_account() {
        let dir = crate::test_dir().join(format!("awak-back-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        // Stays, reading what it is told (one that exits at once can be gone
        // before the message is written).
        let claude = dir.join("claude");
        std::fs::write(&claude, "#!/bin/sh\nexec cat > /dev/null\n").unwrap();
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude.display().to_string(), "/usr/bin:/bin".into()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(id).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings {
            accounts: vec![acct("office"), acct("own")], account_order: vec!["office".into(), "own".into(), "default".into()],
            accounts_in_order: true, auto_switch_account: true, account: "auto".into(), ..Default::default()
        });
        let later = Utc::now().timestamp() + 3600;
        let use_ = |a: &str, p: f64| app.set_usage(Some(a), crate::app::Usage { five_hour: Some((p, later)), ..Default::default() });
        let new = async |name: &str, account: Option<&str>| {
            create(&app, NewWs { name: Some(name.into()), cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), account: account.map(str::to_string), ..Default::default() }).await.unwrap().id
        };
        let on = |id: &str| app.get(id).unwrap().account.unwrap_or_else(|| "default".into());
        let a = new("a", None).await;
        assert_eq!(on(&a), "office", "first in the order");
        let mine = new("mine", Some("own")).await;
        // The office plan runs out: the next in the order, new chats too.
        app.mark_limited("office");
        chat::switch_after_limit(&app, &a);
        assert_eq!(on(&a), "own");
        let b = new("b", None).await;
        assert_eq!(on(&b), "own");
        let w = |id: &str| app.get(id).unwrap();
        assert_eq!((app.back_to(&w(&a)), app.back_to(&w(&b))), (None, None), "still at its limit");
        // Reset: not for a last few percent, then both go back; not the one
        // the user put on their own account.
        app.limited.lock().unwrap().clear();
        use_("office", 0.95);
        assert_eq!(app.back_to(&w(&b)), None);
        use_("office", 0.0);
        app.update(&b, |w| w.status = Status::Working);
        go_back(&app, &w(&b));
        assert_eq!(on(&b), "own", "not in the middle of a turn");
        app.update(&b, |w| w.status = Status::Idle);
        deliver(&app, &b, "go on", None).await.unwrap();
        assert_eq!(on(&b), "office");
        assert!(app.events(&b, 20).iter().any(|e| e["text"].as_str().is_some_and(|t| t.contains("OFFICE has plan left again"))));
        go_back(&app, &w(&mine));
        assert_eq!(on(&mine), "own");
        // Moved by hand: it stays where the user put it.
        app.update(&b, |w| w.status = Status::Idle);
        set_account(&app, &b, "own").unwrap();
        assert_eq!(app.back_to(&w(&b)), None);
        // Off: chats stay.
        set_account(&app, &mine, "auto").unwrap();
        app.save_settings(crate::app::Settings { accounts_in_order: false, ..app.settings() });
        assert_eq!(app.back_to(&w(&a)), None);
        for id in [&a, &b, &mine] {
            chat::stop(&app, id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An account's connectors are asked for until the late ones are there;
    /// a chat's early list does not take one away, a sign-out does.
    #[tokio::test(flavor = "multi_thread")]
    async fn connectors_are_asked_for() {
        let dir = crate::test_dir().join(format!("awak-connectors-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        // First only a plugin; then claude.ai's Slack, "needs-auth" but with tools.
        std::fs::write(&fake, r#"#!/bin/sh
[ "$1" = auth ] && { echo '{"loggedIn":true}'; exit; }
n=0
while IFS= read -r line; do
  n=$((n+1))
  a='{"name":"plugin:slack:slack","status":"needs-auth"}'
  [ $n -gt 2 ] && a="$a"',{"name":"claude.ai Slack","status":"needs-auth","tools":[{"name":"send"}]}'
  echo '{"type":"system","subtype":"other"}'
  echo '{"type":"control_response","response":{"subtype":"success","response":{"mcpServers":['"$a"']}}}'
done
"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        assert_eq!(app.has_connector("default", "slack"), None);
        assert_eq!(account_status(&app, "default").await.unwrap().slack, Some(true));
        app.note_connectors(None, &json!([{"name": "plugin:slack:slack", "status": "needs-auth"}, {"name": "claude.ai Slack", "status": "pending"}]));
        assert_eq!(app.has_connector("default", "slack"), Some(true), "a chat's list, before all are loaded");
        app.note_connectors(None, &json!([{"name": "claude.ai Slack", "status": "needs-auth"}]));
        assert_eq!(app.has_connector("default", "slack"), Some(false), "signed out");
        app.note_connectors(None, &json!([{"name": "claude.ai Slack", "status": "pending"}]));
        assert_eq!(app.has_connector("default", "slack"), None, "still connecting is not known, not missing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The order covers every agent: new work on Codex when it comes first,
    /// down to Claude at its limit and back, with each agent's own model.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_order_goes_across_agents() {
        use crate::app::Account;
        let dir = crate::test_dir().join(format!("awak-order-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "/bin/cat".into(), String::new()).unwrap());
        let acct = |id: &str, agent| Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(id).display().to_string(), agent };
        app.save_settings(crate::app::Settings {
            accounts: vec![acct("cx", Agent::Codex), acct("agy", Agent::Antigravity), acct("work", Agent::Claude)],
            account_order: ["cx", "work", "agy", "default"].map(String::from).to_vec(),
            accounts_in_order: true, auto_switch_account: true, account: "auto".into(), ..Default::default()
        });
        let new = async |name: &str, kind: Kind, model: Option<&str>| {
            create(&app, NewWs { name: Some(name.into()), cwd: dir.join("work").display().to_string(), kind: Some(kind), model: model.map(str::to_string), ..Default::default() }).await.unwrap().id
        };
        let at = |id: &str| app.get(id).map(|w| (w.account.unwrap_or_else(|| "default".into()), w.model)).unwrap();
        // Codex is not known to be signed in: passed over.
        assert_eq!(app.resolve_account("auto"), "work");
        note_signin(&app, "cx", &Ok(AccountStatus { logged_in: true, ..Default::default() }));
        note_signin(&app, "agy", &Err(anyhow::anyhow!("not installed")));
        let a = new("a", Kind::Chat, Some("opus")).await;
        assert_eq!(at(&a), ("cx".into(), None), "first in the order; Claude's model name is not for Codex");
        // Codex runs out: Claude is next, with the model asked for.
        app.mark_limited("cx");
        chat::switch_after_limit(&app, &a);
        assert_eq!(at(&a), ("work".into(), Some("opus".into())));
        // Claude too: not Antigravity, which cannot run here.
        app.mark_limited("work");
        assert_eq!(app.fresh_account_for("work", &[]).as_deref(), Some("default"));
        note_signin(&app, "agy", &Ok(AccountStatus { logged_in: true, ..Default::default() }));
        assert_eq!(app.fresh_account_for("work", &[]).as_deref(), Some("agy"));
        // Reset: a chat started on Auto goes back across agents.
        app.limited.lock().unwrap().clear();
        app.update(&a, |w| w.status = Status::Idle);
        assert_eq!(app.back_to(&app.get(&a).unwrap()).as_deref(), Some("cx"));
        go_back(&app, &app.get(&a).unwrap());
        assert_eq!(at(&a), ("cx".into(), None));
        // Signed out since: new work is on Claude.
        note_signin(&app, "cx", &Ok(AccountStatus::default()));
        assert_eq!(app.resolve_account("auto"), "work");
        // Off: Auto is Claude's again.
        note_signin(&app, "cx", &Ok(AccountStatus { logged_in: true, ..Default::default() }));
        app.save_settings(crate::app::Settings { accounts_in_order: false, ..app.settings() });
        assert_ne!(app.resolve_account("auto"), "cx");
        chat::stop(&app, &a);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
