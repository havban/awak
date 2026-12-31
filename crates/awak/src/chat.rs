//! Chat workspaces: an agent kept running between turns (`claude -p` in
//! stream-json mode, or `codex app-server`, see agent.rs), with permission
//! prompts answered from the browser.

use std::process::Stdio;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::agent::{Agent, Backend, Input, Reply};
use crate::app::{Kind, Out, Shared, Status, Workspace, shorten};

pub struct ChatProc {
    stdin: mpsc::UnboundedSender<Input>,
    pid: Option<u32>,
    /// Claude repeats its init message every turn; show it once per process.
    started: bool,
    /// Background tasks (sub-agents, shells) still running. Claude starts a
    /// new turn by itself when they finish, so a turn that ends while some
    /// run is not the end of the work.
    background: usize,
    /// A /compact was sent: its "result" ends the compaction, not a turn.
    compacting: bool,
    /// Move to this account once the compaction is done (ops::set_account).
    then_account: Option<String>,
    /// Claude is on a turn awak gave it (a message or /compact), until its
    /// result: new messages wait in `held` meanwhile.
    busy: bool,
    /// awak asked Claude to stop the turn: its error result is a stop.
    interrupted: bool,
    /// This turn hit the account's usage limit (it may move to another).
    limit_hit: bool,
    /// Claude could not find the conversation it was to resume.
    lost_session: bool,
    /// Tasks started and not finished (sub-agents, background shells,
    /// monitors), by id: a turn that ends while one runs is not done, even
    /// when Claude's background list does not name it.
    tasks: std::collections::HashSet<String>,
    /// One of Claude's own steps (a tool) is running: a message written now
    /// is read as soon as it ends, so new messages go straight to Claude.
    in_tool: bool,
    /// Claude's own timers (CronCreate, ScheduleWakeup): they live only in
    /// this process, so it is not stopped for being idle while one is set.
    timers: Timers,
    /// Messages waiting for the current turn to end, oldest first (id, the
    /// message): editable until then (`unqueue`), each sent when a turn ends.
    held: std::collections::VecDeque<(String, Input)>,
    /// The account this Claude was started on: its usage reports are that
    /// account's, even if the chat has moved on since.
    account: Option<String>,
}

/// A shell command that searches files (grep, rg, ag, ack, find), also
/// after `cd …&&` or in a pipe.
fn is_grep(cmd: &str) -> bool {
    cmd.split(['|', '&', ';', '\n']).any(|part| {
        let first = part.split_whitespace().next().unwrap_or("");
        matches!(first.rsplit('/').next().unwrap_or(""), "grep" | "egrep" | "rg" | "ag" | "ack" | "find" | "fd")
    })
}

fn waiting_for(n: usize) -> String {
    if n == 1 { "Waiting for 1 background task".into() } else { format!("Waiting for {n} background tasks") }
}

/// Longest tool result kept in the transcript.
const MAX_TOOL_RESULT: usize = 6000;

fn write(app: &Shared, id: &str, msg: Input) -> bool {
    let procs = app.procs.lock().unwrap();
    match procs.get(id) {
        Some(p) => p.stdin.send(msg).is_ok(),
        None => false,
    }
}

/// Whether a chat's Claude runs.
pub fn running_pub(app: &Shared, id: &str) -> bool {
    running(app, id)
}

fn running(app: &Shared, id: &str) -> bool {
    app.procs.lock().unwrap().contains_key(id)
}

/// One start at a time per chat (start_lock).
static STARTING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>> = std::sync::LazyLock::new(Default::default);

/// Held while a chat's agent is checked for and started: two callers at
/// once (after a restart: the unread messages, a job told to carry on, a
/// review's check) started two Claudes on one conversation, and the first,
/// replaced, went on unseen.
fn start_lock(id: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    STARTING.lock().unwrap().entry(id.to_string()).or_default().clone()
}

/// Starts the workspace's agent if it is not running.
fn ensure(app: &Shared, w: &Workspace) -> anyhow::Result<()> {
    let lock = start_lock(&w.id);
    let _one = lock.lock().unwrap_or_else(|e| e.into_inner());
    if running(app, &w.id) {
        return Ok(());
    }
    end_others(app, &w.id);
    // A job's worktree cleaned up when it finished: back for more work.
    crate::crew::restore_cwd(app, w);
    let agent = app.agent(w);
    let (mut cmd, backend) = match agent {
        Agent::Claude => {
            crate::trust::check(app, &w.id);
            (claude_command(app, w), Box::new(crate::agent::Claude) as Box<dyn Backend>)
        }
        Agent::Codex => crate::codex::command(app, w)?,
        Agent::Antigravity => crate::antigravity::command(app, w)?,
    };
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // A process group of its own: what it starts (shells, sleeps) is ended
    // with it (stop, end_all, sweep).
    cmd.process_group(0);
    spawn(app, w, agent, cmd, backend)
}

/// The `claude -p` command for a chat.
fn claude_command(app: &Shared, w: &Workspace) -> Command {
    let mut cmd = Command::new(&app.claude);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        // Claude says when it takes each message (a queued one waits for the
        // current step): the chat shows which are still queued.
        "--replay-user-messages",
        // Sub-agents' own text and thinking, for their cards.
        "--forward-subagent-text",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        &w.permission_mode,
        "--append-system-prompt",
        &app.system_prompt(w),
    ]);
    if let Some(m) = &w.model {
        cmd.args(["--model", m]);
    }
    if let Some(e) = crate::ops::effort_of(app, w) {
        cmd.args(["--effort", &e]);
    }
    if w.chrome || app.settings().chrome_in_chats {
        cmd.arg("--chrome");
    }
    // Teams and Slack only in the background browser, whatever the mode.
    if let Some(g) = crate::term::guard_hook(app) {
        cmd.args(["--settings", &json!({"hooks": {"PreToolUse": [g]}}).to_string()]);
    }
    if let Some(s) = &w.session_id {
        cmd.args(["--resume", s]);
    }
    for a in app.mcp_args(w) {
        cmd.arg(a);
    }
    // Files attached to messages (see uploads.rs), readable without a prompt.
    let up = crate::uploads::dir(&app.data);
    let _ = std::fs::create_dir_all(&up);
    cmd.arg("--add-dir").arg(up);
    if w.crew.is_some() {
        // Crew members keep their memory there and read each other's.
        let dir = crate::crew::memory_dir(app);
        let _ = std::fs::create_dir_all(&dir);
        cmd.arg("--add-dir").arg(dir);
    }
    if !crate::app::use_api_key() {
        // Use the Claude account login (the user's plan), never an API key.
        for k in crate::app::API_KEY_VARS {
            cmd.env_remove(k);
        }
    }
    cmd.current_dir(&w.cwd).envs(app.child_env(w));
    cmd
}

/// Runs an agent's process for a chat and wires it up: what awak asks goes
/// through its backend to its stdin, what it says comes back as awak's
/// events (handle), and its end is noted (and what it never read is sent
/// to the next one).
fn spawn(app: &Shared, w: &Workspace, agent: Agent, mut cmd: Command, backend: Box<dyn Backend>) -> anyhow::Result<()> {
    // "Text file busy": the executable is still open for writing (being
    // updated, or another thread's fork has not reached exec yet); it clears
    // in a moment.
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => break r?,
        }
    };
    let pid = child.id();
    if let Some(p) = pid {
        app.living.lock().unwrap().entry(w.id.clone()).or_default().push(p);
        note_pid(&app.data, &w.id, p);
    }
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel::<Input>();
    app.procs.lock().unwrap().insert(w.id.clone(), ChatProc { stdin: tx, pid, started: false, background: 0, compacting: false, then_account: None, busy: false, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: w.account.clone() });
    let born = std::time::Instant::now();

    // The backend's own answers to the agent (its requests, a handshake).
    let backend = std::sync::Arc::new(std::sync::Mutex::new(backend));
    let (raw, mut raw_rx) = mpsc::unbounded_channel::<String>();
    for l in backend.lock().unwrap().begin() {
        let _ = raw.send(l);
    }
    let b = backend.clone();
    let (ea, eid) = (app.clone(), w.id.clone());
    tokio::spawn(async move {
        loop {
            let lines = tokio::select! {
                i = rx.recv() => match i {
                    Some(i) => {
                        let (lines, events) = {
                            let mut b = b.lock().unwrap();
                            (b.input(i), b.events())
                        };
                        for v in events {
                            handle(&ea, &eid, v);
                        }
                        lines
                    }
                    // awak let go of it (a one-time chat, a stop): its input
                    // closes, and it exits.
                    None => break,
                },
                Some(l) = raw_rx.recv() => vec![l],
            };
            for line in lines {
                if stdin.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = stdin.flush().await;
        }
    });

    let id = w.id.clone();
    let a = app.clone();
    // What Claude says on stderr: shown, and read when it exits (a missing
    // conversation is said there, not in the result).
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut buf = String::new();
        while let Ok(Some(l)) = lines.next_line().await {
            if buf.len() < 4000 {
                buf.push_str(&l);
                buf.push('\n');
            }
        }
        // Codex logs to stderr as it goes: shown only if it failed.
        if !buf.trim().is_empty() && agent == Agent::Claude {
            a.record(&id, json!({"type": "awak_stderr", "text": buf}));
        }
        buf
    });

    let id = w.id.clone();
    let a = app.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        // Its exit, once seen: what it wrote last is still read, but a
        // process it started that keeps its output open does not keep its
        // end from being noted.
        let mut exited: Option<Option<std::process::ExitStatus>> = None;
        loop {
            let next = if exited.is_some() {
                match tokio::time::timeout(std::time::Duration::from_secs(2), lines.next_line()).await {
                    Ok(r) => r,
                    Err(_) => break,
                }
            } else {
                tokio::select! {
                    r = lines.next_line() => r,
                    s = child.wait() => {
                        exited = Some(s.ok());
                        no_longer(&a, &id, pid);
                        continue;
                    }
                }
            };
            let Ok(Some(l)) = next else { break };
            // A Claude that was replaced (another started for this chat, an
            // account move) speaks for nothing any more.
            if !is_current(&a, &id, pid) {
                continue;
            }
            let out = backend.lock().unwrap().output(&l);
            for r in out.reply {
                let _ = raw.send(r);
            }
            for v in out.events {
                handle(&a, &id, v);
            }
        }
        let status = match exited {
            Some(s) => s,
            None => child.wait().await.ok(),
        };
        let current = is_current(&a, &id, pid);
        no_longer(&a, &id, pid);
        if let Some(p) = pid {
            forget_pid(&a.data, &id, p);
        }
        let said = tokio::time::timeout(std::time::Duration::from_secs(3), errors).await.ok().and_then(Result::ok).unwrap_or_default();
        // Replaced already: the chat's entry is the new Claude's, not to be
        // removed, and its messages are with that one (they were lost when
        // an old Claude, ending after an account move, removed the new one).
        // Its end is still noted: one replaced mid-turn had gone on unseen.
        if !current || !is_current(&a, &id, pid) {
            tracing::info!("an earlier Claude of {id} ended after a new one started");
            let how = status.filter(|s| !s.success()).map(|s| format!(" ({})", exit_detail(s))).unwrap_or_default();
            a.record(&id, json!({"type": "awak_note", "text": format!("An earlier {agent} of this chat ended{how}: a newer one had taken over.")}));
            return;
        }
        let gone = a.procs.lock().unwrap().remove(&id);
        // awak closed it on purpose (a finished job's one-time session, a
        // stop, a move): already out of the list. Its exit code says nothing.
        let closed_by_awak = gone.is_none();
        let lost = gone.is_some_and(|p| p.lost_session) || said.contains(LOST_SESSION);
        // awak's own stop (Stop, or idle_stop_minutes) ends Claude with a
        // signal: that is "stopped", not an error.
        let stopped = a.get(&id).is_some_and(|w| w.status == Status::Stopped);
        let ok = stopped || closed_by_awak || status.is_some_and(|s| s.success());
        let detail = if ok { None } else { status.map(exit_detail) };
        a.update(&id, |w| {
            w.pending.clear();
            w.activity.clear();
            // A turn cut off by a passing problem (no connection) stays cut
            // off when its Claude then stops: back_online carries it on once
            // the connection is back (as Stopped it was never resumed).
            let cut_off = w.status == Status::Error && w.problem.as_deref().is_some_and(passing);
            w.status = if ok && !cut_off { Status::Stopped } else { Status::Error };
            if !ok && w.problem.is_none() {
                w.problem = Some(match &detail {
                    Some(d) => format!("{agent} exited with an error ({d})"),
                    None => format!("{agent} exited with an error"),
                });
            }
        });
        if !ok && agent != Agent::Claude && !said.trim().is_empty() {
            a.record(&id, json!({"type": "awak_stderr", "text": said}));
        }
        a.record(&id, json!({"type": "awak_exit", "agent": agent.name(), "ok": ok, "detail": detail}));
        // Watching: an `awak watch` goes on without this Claude; a timer of
        // its own ended with it, and so did that work.
        if let Some(w) = a.get(&id).filter(|w| w.watching.is_some()) {
            match a.watch_of(&id) {
                Some(next) => {
                    a.update(&id, |x| {
                        x.watching = Some(next.clone());
                        x.activity = format!("Watching · {next}");
                    });
                }
                None => {
                    a.update(&id, |x| x.watching = None);
                    a.emit(crate::app::Out::Done { id: id.clone(), text: w.preview.clone() });
                }
            }
        }
        // Messages it never read go to the next Claude (an account move, a
        // crash). Not after a Claude that failed at once: no loop.
        let keep = a.get(&id).is_some_and(|w| !w.archived);
        // Its conversation was not found: fetched from another account, or a
        // new one; then what waits goes (once: the session is fixed either way).
        let recovered = keep && lost && recover_session(&a, &id);
        // It failed for a network or server reason (managed settings that do
        // not load, no connection): tried again later, longer each time, not
        // at once (which only repeats the failure in a loop).
        let why = format!("{} {said}", a.get(&id).and_then(|w| w.problem).unwrap_or_default());
        if keep && !ok && !recovered && passing(&why) && !undelivered(&a, &id).is_empty() {
            let wait = retry_wait(&id);
            let reason = said.lines().map(str::trim).rfind(|l| passing(l)).map(|l| shorten(l, 160)).unwrap_or_else(|| shorten(why.trim(), 160));
            a.record(&id, json!({"type": "awak_note", "text": format!("{agent} could not start ({reason}). awak tries again in {}.", if wait < 60 { format!("{wait} s") } else { format!("{} min", wait / 60) })}));
            let (a, id) = (a.clone(), id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                if !running(&a, &id) {
                    redeliver(&a, &id);
                }
            });
        } else if keep && (ok || recovered || born.elapsed() > std::time::Duration::from_secs(10)) && !undelivered(&a, &id).is_empty() {
            let (a, id) = (a.clone(), id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                redeliver(&a, &id);
            });
        }
    });
    Ok(())
}

/// Failed starts in a row per chat (a network or server problem), for the
/// wait before the next try; cleared when Claude starts a turn.
static START_FAILS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> = std::sync::LazyLock::new(Default::default);

/// Seconds before trying again after the nth failed start in a row: 30 s,
/// 1, 2, 5, then 10 minutes.
fn retry_wait(id: &str) -> u64 {
    let mut f = START_FAILS.lock().unwrap();
    let n = f.entry(id.to_string()).or_insert(0);
    *n += 1;
    [30, 60, 120, 300, 600][(*n as usize - 1).min(4)]
}

/// What Claude says when the conversation it is to resume is not there.
const LOST_SESSION: &str = "No conversation found with session ID";

/// Claude could not find the chat's conversation on its account (a move
/// whose copy went missing, a cleaned-up config folder): copied from
/// another account that has it, else the chat starts a new conversation.
/// Says which in the chat. False: nothing to fix (no session).
fn recover_session(app: &Shared, id: &str) -> bool {
    let Some(w) = app.get(id) else { return false };
    let Some(sid) = w.session_id.clone() else { return false };
    let account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let name = app.account(Some(&account)).map(|a| a.name).unwrap_or_else(|| "Default".into());
    match crate::ops::fetch_session(app, &account, &sid, &w.cwd) {
        Some(from) => {
            let from = app.account(Some(&from)).map(|a| a.name).unwrap_or(from);
            app.record(id, json!({"type": "awak_note", "text": format!("Claude could not find this conversation on {name}: put it back from {from}. Carrying on.")}));
        }
        None => {
            app.update(id, |x| {
                x.session_id = None;
                x.problem = None;
            });
            let looked = crate::ops::config_dir(app, &account).join("projects");
            app.record(id, json!({"type": "awak_note", "text": format!("This conversation ({sid}) was not found on {name} ({}) or any other account, so a new one starts: Claude does not remember the earlier messages (they are still here to read).", looked.display())}));
        }
    }
    true
}

/// Messages sent but never read by Claude, from the log (so they survive a
/// restart or a crash): (id, text, from), oldest first. Taken back ones
/// (`unqueue`) are not.
pub fn undelivered(app: &Shared, id: &str) -> Vec<(String, String, Option<String>)> {
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return vec![] };
    let mut out: Vec<(String, String, Option<String>)> = vec![];
    // A Claude that never says what it took (older ones): only messages after
    // its last answer count as unread.
    let mut any_taken = false;
    let mut after_answer = 0;
    for v in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        match (v["type"].as_str(), v["uuid"].as_str()) {
            (Some("awak_user"), Some(u)) => out.push((u.into(), v["text"].as_str().unwrap_or("").into(), v["from"].as_str().map(str::to_string))),
            (Some("awak_taken"), Some(u)) => {
                any_taken = true;
                out.retain(|(x, _, _)| x != u);
            }
            (Some("awak_unqueued"), Some(u)) => out.retain(|(x, _, _)| x != u),
            // Not a turn that failed before reading anything (its
            // conversation was missing): that answered nothing.
            (Some("result"), _) if v["no_answer"] != true && !(v["subtype"] == "error_during_execution" && v["num_turns"].as_u64().unwrap_or(0) == 0) => {
                after_answer = out.len()
            }
            _ => {}
        }
    }
    if !any_taken {
        out.drain(..after_answer.min(out.len()));
    }
    out
}

/// Unread messages (undelivered) that are in Claude's conversation all the
/// same, written there after they were sent: Claude read them, but stopped
/// before awak heard so (a move to the phone). Marked as taken, so they are
/// not sent again (an old prompt answered anew). Their number.
pub fn taken_in_conversation(app: &Shared, id: &str) -> usize {
    let unread = undelivered(app, id);
    let Some(w) = app.get(id).filter(|_| !unread.is_empty()) else { return 0 };
    let mut prompts = crate::follow::prompts(app, &w);
    if prompts.is_empty() {
        return 0;
    }
    let sent: std::collections::HashMap<String, chrono::DateTime<chrono::Utc>> = std::fs::read_to_string(app.log_path(id))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["type"] == "awak_user")
        .filter_map(|v| Some((v["uuid"].as_str()?.to_string(), chrono::DateTime::parse_from_rfc3339(v["ts"].as_str()?).ok()?.with_timezone(&chrono::Utc))))
        .collect();
    let mut n = 0;
    for (u, text, _) in unread {
        // Each prompt in the file stands for one message, sent before it.
        let after = sent.get(&u).map(|t| *t - chrono::TimeDelta::seconds(5));
        if let Some(i) = prompts.iter().position(|(t, p)| after.is_none_or(|a| *t >= a) && crate::ops::same_prompt(p, &text)) {
            prompts.remove(i);
            app.record(id, json!({"type": "awak_taken", "uuid": u}));
            n += 1;
        }
    }
    n
}

/// Whether the running Claude was given a message it has not said it took:
/// a turn that ends now is not that message's. Only for one that says what
/// it takes; a slash command may end without.
fn not_taken_yet(app: &Shared, id: &str) -> bool {
    let held: Vec<String> = app.procs.lock().unwrap().get(id).map(|p| p.held.iter().map(|(u, _)| u.clone()).collect()).unwrap_or_default();
    undelivered(app, id).iter().any(|(u, text, _)| !held.contains(u) && !text.trim_start().starts_with('/'))
        && std::fs::read_to_string(app.log_path(id)).is_ok_and(|log| log.contains("\"awak_taken\""))
}

/// Sends the messages Claude never read again (each is taken back, then
/// sent anew), starting Claude. Their number.
pub fn redeliver(app: &Shared, id: &str) -> usize {
    let Some(w) = app.get(id) else { return 0 };
    if w.kind != Kind::Chat {
        return 0;
    }
    taken_in_conversation(app, id);
    // A Claude started again already: what the last one never got goes to
    // this one (what waits in its queue goes when its turn ends).
    if running(app, id) {
        let queued: Vec<String> = app.procs.lock().unwrap().get(id).map(|p| p.held.iter().map(|(u, _)| u.clone()).collect()).unwrap_or_default();
        let lost: Vec<String> = undelivered(app, id).into_iter().map(|(u, _, _)| u).filter(|u| !queued.contains(u) && !with_claude(app, id, u)).collect();
        return lost.iter().filter(|u| send_now(app, id, u)).count();
    }
    let lost = undelivered(app, id);
    for (u, text, from) in &lost {
        app.record(id, json!({"type": "awak_unqueued", "uuid": u}));
        if let Err(e) = send_one(app, &w, text, from.as_deref()) {
            tracing::warn!("{}: a queued message not sent again: {e}", w.name);
        }
    }
    if !lost.is_empty() {
        app.record(id, json!({"type": "awak_note", "text": format!("Sent again: {} message{} Claude had not read", lost.len(), if lost.len() == 1 { "" } else { "s" })}));
    }
    lost.len()
}

/// At start: every chat's unread messages (awak was closed or crashed
/// while they waited).
pub async fn redeliver_all(app: Shared) {
    for w in app.list().into_iter().filter(|w| w.kind == Kind::Chat && !w.archived) {
        redeliver(&app, &w.id);
    }
}

/// Whether an assistant message says the account hit its usage limit.
pub fn is_limit(v: &Value) -> bool {
    let low = text_of(&v["message"]["content"]).to_lowercase();
    v["error"] == "rate_limit" || (low.contains("hit your") && low.contains("limit")) || low.contains("usage limit reached")
}

/// Chats told that they could not leave an account at its cap (once, until
/// they move or it has room again).
static CAP_TOLD: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// A chat (not mid-turn) on an account at its cap: off to the account with
/// the most room, compacting first is not needed (the cap leaves room). If
/// none can take it, it says why, once.
pub fn cap_move(app: &Shared, id: &str, from: &str) {
    let name = |a: &str| app.account(Some(a)).map(|x| x.name).unwrap_or_else(|| "Default".into());
    match app.fresh_account_for(from, &app.needs(id)) {
        Some(to) => {
            CAP_TOLD.lock().unwrap().remove(id);
            app.record(id, json!({"type": "awak_note", "text": format!("{} reached the cap set for it in {}: switching this chat to {}.", name(from), app.cap_window(from), name(&to))}));
            match crate::ops::switch_account(app, id, &to) {
                Ok(()) => crate::ops::roams(app, id, from),
                Err(e) => app.record(id, json!({"type": "awak_note", "text": format!("Not moved: {e}")})),
            }
        }
        None => {
            if CAP_TOLD.lock().unwrap().insert(id.to_string()) {
                app.record(id, json!({"type": "awak_note", "text": format!(
                    "{} is past the cap set for it in {}, but no other account can take this chat: {}. It stays on {}: {}; raise a cap in Settings → Accounts.",
                    name(from), app.cap_window(from), app.why_none_fresh(from), name(from), app.limit_wait(from).split("; ").nth(1).unwrap_or("it goes on after a reset").trim_end_matches(", or pick another account"))}));
            }
        }
    }
}

/// An account's usage changed: if it is past its cap, its chats that are
/// not mid-turn move now (one mid-turn moves when its turn ends). A stopped
/// or archived one moves with its next message, if one comes (ops::deliver):
/// compacting it for the move uses plan too.
pub fn cap_check(app: &Shared, account: &str) {
    let at = app.settings().auto_switch_account && app.at_cap(account);
    let on = |w: &Workspace| w.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT) == account;
    if !at {
        let list = app.list();
        CAP_TOLD.lock().unwrap().retain(|id| list.iter().find(|w| &w.id == id).is_some_and(|w| !on(w)));
        return;
    }
    for w in app.list().into_iter().filter(|w| on(w) && w.kind == Kind::Chat && !w.oneshot && w.moving_to.is_none() && !w.archived && !matches!(w.status, Status::Working | Status::Waiting | Status::Stopped)) {
        cap_move(app, &w.id, account);
    }
}

/// The account hit its usage limit: the chat moves to the account with the
/// most plan left and carries on (Settings: auto_switch_account). Its
/// conversation goes with it. If every account is at its limit, it says so.
pub fn switch_after_limit(app: &Shared, id: &str) {
    let Some(w) = app.get(id) else { return };
    let from = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    app.mark_limited(&from);
    crate::compare::limit_hit(app, id, &from);
    // Not moving: say why, so a limit never just sits there.
    if !app.settings().auto_switch_account {
        app.record(id, json!({"type": "awak_note", "text": "Usage limit: not moving to another account, because that is off in Settings (Switch account on a usage limit)."}));
        return;
    }
    if !app.can_leave(&from) {
        app.record(id, json!({"type": "awak_note", "text": "Usage limit: there is no other account to move to. Add one in Settings → Accounts."}));
        return;
    }
    let name = |a: &str| app.account(Some(a)).map(|x| x.name).unwrap_or_else(|| "Default".into());
    let Some(to) = app.fresh_account_for(&from, &app.needs(id)) else {
        let wait = app.limit_wait(&from);
        app.record(id, json!({"type": "awak_note", "text": wait.trim_start_matches(crate::ops::LIMIT_WAIT).trim_start_matches(':').trim().to_string()}));
        return;
    };
    app.record(id, json!({"type": "awak_note", "text": format!("{} hit its usage limit: moving to {}, {}, and carrying on.", name(&from), name(&to),
        if app.settings().accounts_in_order { "the next account in your order with plan left" } else { "the account with the most plan left" })}));
    // No longer waiting at the limit: the message below carries it on, not
    // ops::resume_after_limit as well (two messages, two Claudes at work).
    app.update(id, |w| w.limit_paused = false);
    if let Err(e) = crate::ops::move_account(app, id, &to) {
        app.record(id, json!({"type": "awak_note", "text": format!("Not moved: {e}")}));
        app.update(id, |w| w.limit_paused = true);
        return;
    }
    crate::ops::roams(app, id, &from);
    let (app, id) = (app.clone(), id.to_string());
    // Moving stops this Claude; the next one starts with the message.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        if let Some(w) = app.get(&id) {
            let _ = send(&app, &w, "Your last account hit its usage limit, so this chat moved to another one. Continue where you left off.", Some("awak"));
        }
    });
}

/// Why Claude cannot go on, when an assistant message is an API error (the
/// usage limit, sign-in, billing): a short line for the sidebar.
pub fn problem_of(v: &Value) -> Option<String> {
    let text = text_of(&v["message"]["content"]);
    let line = text.trim().trim_start_matches("Error during compaction:").trim_start_matches("API Error:").trim();
    let low = line.to_lowercase();
    let kind = v["error"].as_str().unwrap_or("");
    let limit = kind == "rate_limit" || (low.contains("hit your") && low.contains("limit")) || low.contains("usage limit reached");
    let say = |fallback: &str| Some(if line.is_empty() { fallback.to_string() } else { shorten(line, 120) });
    // Claude Code's own error lines ("API Error: Connection lost while your
    // computer was asleep") can come with no error kind: still a problem.
    let api_error = text.trim_start().starts_with("API Error:");
    match kind {
        _ if limit => say("Usage limit reached"),
        "billing_error" => say("Billing problem with this account"),
        "authentication_failed" => say("Not signed in: log in to this account again"),
        "" | "unknown" if api_error => say("Claude's API returned an error"),
        "" | "unknown" => None,
        _ => say("Claude's API returned an error"),
    }
}

/// A problem that goes away by itself: no network, DNS, a dropped
/// connection, Claude's API overloaded (as opposed to a limit or sign-in).
pub fn passing(problem: &str) -> bool {
    let p = problem.to_lowercase();
    ["reach the api", "internet", "dns", "connection", "network", "econnreset", "enotfound", "etimedout", "timed out", "fetch failed", "socket hang up", "overloaded", "529", "503", "502"]
        .iter()
        .any(|w| p.contains(w))
}

/// "exit code 1" or "killed by signal 9", for the chat's error line.
fn exit_detail(s: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&s) {
        return format!("killed by signal {sig}");
    }
    s.code().map(|c| format!("exit code {c}")).unwrap_or_else(|| "unknown exit".into())
}

/// Whether a chat's context is big enough to compact before the next
/// message (Settings: compact_at_tokens).
fn too_big(app: &Shared, w: &Workspace) -> bool {
    let limit = app.settings().compact_at_tokens;
    // Codex and Antigravity compact their own context when they need to.
    limit > 0 && w.session_id.is_some() && w.context_tokens > limit && app.agent(w) == Agent::Claude
}

/// Whether a chat is compacting (not working on anything).
pub fn compacting(app: &Shared, id: &str) -> bool {
    app.procs.lock().unwrap().get(id).is_some_and(|p| p.compacting)
}

/// The latest compaction note is its start ("Compacting…"), with no
/// "Compacted" or failure after it.
fn compacting_unanswered(events: &[Value]) -> bool {
    events
        .iter()
        .rev()
        .filter(|e| e["type"] == "awak_note")
        .filter_map(|e| e["text"].as_str())
        .find(|t| t.starts_with("Compact"))
        .is_some_and(|t| t.starts_with("Compacting the conversation"))
}

/// The chat's agent is not running: said so, with the way out.
fn not_running(app: &Shared, id: &str) -> anyhow::Error {
    let name = app.get(id).map(|w| app.agent(&w).name()).unwrap_or("The agent");
    anyhow::anyhow!("{name} isn't running in this chat. Send a message to start it.")
}

/// Sends Claude's /compact (starting Claude if needed). With `then_account`,
/// the chat moves to that account when it is done.
pub fn compact(app: &Shared, w: &Workspace, then_account: Option<String>) -> anyhow::Result<()> {
    ensure(app, w)?;
    // Marked before it is sent: its end may come at once.
    if let Some(p) = app.procs.lock().unwrap().get_mut(&w.id) {
        p.compacting = true;
        p.busy = true;
        p.then_account = then_account.clone();
    }
    let k = w.context_tokens / 1000;
    let why = match &then_account {
        Some(a) => format!("Compacting the conversation ({k}k context) before it moves to {}…", app.account(Some(a)).map(|a| a.name).unwrap_or("Default".into())),
        None => format!("Compacting the conversation first: {k}k context…"),
    };
    let was = app.get(&w.id).map(|x| (x.status, x.activity)).unwrap_or((w.status, w.activity.clone()));
    app.record(&w.id, json!({"type": "awak_note", "text": why}));
    app.update(&w.id, |w| {
        w.status = Status::Working;
        w.activity = "Compacting…".into();
    });
    if !write(app, &w.id, Input::Compact) {
        if let Some(p) = app.procs.lock().unwrap().get_mut(&w.id) {
            p.compacting = false;
            p.busy = false;
            p.then_account = None;
        }
        app.record(&w.id, json!({"type": "awak_note", "text": "Compacting failed: the agent is not running."}));
        app.update(&w.id, |x| (x.status, x.activity) = was);
        return Err(not_running(app, &w.id));
    }
    Ok(())
}

/// Sends a user message, starting Claude if needed. A chat grown past the
/// compaction limit is compacted first (the message waits behind it).
pub fn send(app: &Shared, w: &Workspace, text: &str, from: Option<&str>) -> anyhow::Result<()> {
    // What it waited for (or the user) has written: it is at work again.
    if w.waiting_for.is_some() {
        app.update(&w.id, |x| x.waiting_for = None);
    }
    // Claude asked a question and waits for the answer: what you type is it
    // (as "Other" in Claude's own interface), not another message.
    if from.is_none()
        && let Some(q) = w.pending.iter().find(|p| p["tool_name"] == "AskUserQuestion" && running(app, &w.id)).cloned()
    {
        let answers: serde_json::Map<String, Value> = q["input"]["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["question"].as_str().map(|t| (t.to_string(), json!(text.trim()))))
            .collect();
        let mut input = q["input"].clone();
        input["answers"] = Value::Object(answers);
        let req = q["request_id"].as_str().unwrap_or("").to_string();
        app.record(&w.id, json!({"type": "awak_user", "text": text}));
        return answer(app, &w.id, &req, "allow", None, Some(input));
    }
    // Messages Claude never got go first: the last Claude's (it is
    // starting), or ones taken out of the queue at a usage limit.
    redeliver(app, &w.id);
    send_one(app, w, text, from)
}

fn send_one(app: &Shared, w: &Workspace, text: &str, from: Option<&str>) -> anyhow::Result<()> {
    // A new try: the last problem is the last turn's.
    app.update(&w.id, |w| w.problem = None);
    // Not while a compaction is still on its way (a message sent right
    // after another): that one already covers it.
    // Not in the middle of a turn either: Claude would take /compact as a
    // new message and drop what it was doing (a question waiting for its
    // answer came back as an error). Between turns only; Claude compacts
    // by itself if it runs out of room meanwhile.
    let (pending, mid_turn) = app.procs.lock().unwrap().get(&w.id).map_or((false, false), |p| (p.compacting, p.busy));
    if too_big(app, w) && !pending && !mid_turn {
        compact(app, w, None)?;
    }
    ensure(app, w)?;
    let uuid = uuid::Uuid::new_v4().to_string();
    // A fresh conversation after an account move: what was said here first.
    let msg = Input::User { uuid: Some(uuid.clone()), text: crate::ops::with_brief(app, w, text) };
    // While Claude is on a turn, the message waits here (so it can still be
    // edited or sent now); it goes when the turn ends.
    // While Claude writes, the message waits here (it can still be edited
    // or sent now). During one of its steps it goes to Claude at once: Claude
    // reads it when the step ends, the soonest it could.
    let held = {
        let mut procs = app.procs.lock().unwrap();
        match procs.get_mut(&w.id) {
            Some(p) if p.busy && !p.in_tool => {
                p.held.push_back((uuid.clone(), msg.clone()));
                true
            }
            Some(p) if p.busy => false,
            Some(p) => {
                p.busy = true;
                false
            }
            None => return Err(not_running(app, &w.id)),
        }
    };
    // At work before the message goes: an answer that comes at once ends the
    // turn, and marked after it the chat stayed "working" for good.
    let was = app.get(&w.id).map(|x| (x.status, x.activity)).unwrap_or((w.status, w.activity.clone()));
    app.record(&w.id, json!({"type": "awak_user", "text": text, "from": from, "uuid": uuid, "held": held}));
    app.update(&w.id, |w| {
        w.status = Status::Working;
        w.activity.clear();
    });
    if !held && !write(app, &w.id, msg) {
        // Not delivered: the caller says so, and it is not kept to go later.
        app.record(&w.id, json!({"type": "awak_unqueued", "uuid": uuid}));
        app.update(&w.id, |x| (x.status, x.activity) = was);
        return Err(not_running(app, &w.id));
    }
    Ok(())
}

/// Sends `text` only while Claude is in one of its steps (a tool runs):
/// it reads it when the step ends, inside the turn. False, and nothing
/// sent, otherwise (between turns it would start one of its own).
pub fn send_in_step(app: &Shared, w: &Workspace, text: &str) -> bool {
    let uuid = uuid::Uuid::new_v4().to_string();
    let sent = {
        let procs = app.procs.lock().unwrap();
        match procs.get(&w.id) {
            Some(p) if p.busy && p.in_tool => p.stdin.send(Input::User { uuid: Some(uuid.clone()), text: text.to_string() }).is_ok(),
            _ => false,
        }
    };
    if sent {
        app.record(&w.id, json!({"type": "awak_user", "text": text, "from": "awak", "uuid": uuid, "held": false}));
    }
    sent
}

/// Takes a message that waits for the current turn back (to edit it): the
/// one with this id, or the last. Its text, or None if Claude has it already.
pub fn unqueue(app: &Shared, id: &str, uuid: Option<&str>) -> Option<String> {
    let taken = {
        let mut procs = app.procs.lock().unwrap();
        match procs.get_mut(id) {
            Some(p) => {
                let i = match uuid {
                    Some(u) => p.held.iter().position(|(x, _)| x == u),
                    None => p.held.len().checked_sub(1),
                };
                i.and_then(|i| p.held.remove(i)).map(|(u, msg)| (u, msg.text().unwrap_or("").to_string()))
            }
            None => None,
        }
    };
    // Claude is not running, or this one never got it (it was started
    // again): one it never read, from the log.
    let (u, text) = match taken {
        Some(t) => t,
        None if !running(app, id) || uuid.is_some_and(|u| !with_claude(app, id, u)) => {
            let lost = undelivered(app, id);
            let (u, text, _) = match uuid {
                Some(u) => lost.into_iter().find(|(x, _, _)| x == u)?,
                None => lost.into_iter().last()?,
            };
            (u, text)
        }
        None => return None,
    };
    app.record(id, json!({"type": "awak_unqueued", "uuid": u}));
    Some(text)
}

/// Whether a message went to the Claude running now (it may not have read
/// it yet), from the log: sent at once, or later from the queue, and not to
/// a Claude that stopped since.
/// Messages given to Claude before the turn's last tool result, at its
/// end: Claude reads a message given during a step when that step ends,
/// but does not always say so, so they would wait for good. One given
/// after the last step is read next (it starts a turn, and is echoed).
pub fn read_in_turn(app: &Shared, id: &str) -> Vec<String> {
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return vec![] };
    let lines: Vec<Value> = log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
    // Claude's own steps (a sub-agent's end while Claude is still busy).
    let Some(last_step) = lines.iter().rposition(|v| v["type"] == "user" && v["parent_tool_use_id"].is_null() && v["message"]["content"].to_string().contains("tool_result")) else {
        return vec![];
    };
    let unread: Vec<String> = undelivered(app, id).into_iter().map(|(u, _, _)| u).collect();
    unread
        .into_iter()
        .filter(|u| {
            // When it went to Claude: sent at once, or later (awak_sent).
            let at = lines.iter().rposition(|v| v["uuid"] == u.as_str() && (v["type"] == "awak_sent" || (v["type"] == "awak_user" && v["held"] == false)));
            at.is_some_and(|i| i < last_step)
        })
        .collect()
}

/// Whether a message was ever given to Claude (any Claude of this chat).
fn given(app: &Shared, id: &str, uuid: &str) -> bool {
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return false };
    log.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|v| v["uuid"] == uuid && (v["type"] == "awak_sent" || (v["type"] == "awak_user" && v["held"] == false)))
}

fn with_claude(app: &Shared, id: &str, uuid: &str) -> bool {
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return false };
    let mut sent = false;
    for v in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        if v["type"] == "awak_exit" {
            sent = false;
        } else if v["uuid"] == uuid && (v["type"] == "awak_sent" || (v["type"] == "awak_user" && v["held"] == false)) {
            sent = true;
        }
    }
    sent
}

/// Gives a waiting message to Claude now, without stopping anything: Claude
/// reads it at its next chance (when its current step ends). Interrupting
/// would also stop its background work. A message the log has as waiting
/// but this Claude never got (it was started again) goes too. False if
/// Claude has it already.
pub fn send_now(app: &Shared, id: &str, uuid: &str) -> bool {
    let msg = {
        let mut procs = app.procs.lock().unwrap();
        let Some(p) = procs.get_mut(id) else { return false };
        match p.held.iter().position(|(x, _)| x == uuid) {
            Some(i) => p.held.remove(i).map(|(_, m)| m),
            None => None,
        }
    };
    let msg = match msg {
        Some(m) => m,
        None if !with_claude(app, id, uuid) => {
            let Some((_, text, _)) = undelivered(app, id).into_iter().find(|(x, _, _)| x == uuid) else { return false };
            Input::User { uuid: Some(uuid.to_string()), text }
        }
        None => return false,
    };
    app.record(id, json!({"type": "awak_sent", "uuid": uuid}));
    write(app, id, msg)
}

/// One of Claude's steps started: every waiting message goes to Claude now,
/// to be read when the step ends (as early as Claude can).
fn send_all_held(app: &Shared, id: &str) {
    let held: Vec<(String, Input)> = {
        let mut procs = app.procs.lock().unwrap();
        let Some(p) = procs.get_mut(id) else { return };
        p.in_tool = true;
        p.held.drain(..).collect()
    };
    for (u, msg) in held {
        app.record(id, json!({"type": "awak_sent", "uuid": u}));
        write(app, id, msg);
    }
}

/// A turn ended: the next waiting message goes to Claude.
fn send_held(app: &Shared, id: &str) {
    let next = {
        let mut procs = app.procs.lock().unwrap();
        let Some(p) = procs.get_mut(id) else { return };
        p.busy = false;
        p.in_tool = false;
        let next = p.held.pop_front();
        if next.is_some() {
            p.busy = true;
        }
        next
    };
    if let Some((u, msg)) = next {
        app.record(id, json!({"type": "awak_sent", "uuid": u}));
        // Before it goes, as in send_one.
        let was = app.get(id).map(|w| (w.status, w.problem, w.activity));
        app.update(id, |w| {
            w.status = Status::Working;
            w.problem = None;
            w.activity.clear();
        });
        if let Some(was) = was.filter(|_| !write(app, id, msg)) {
            app.update(id, |w| (w.status, w.problem, w.activity) = was);
        }
    }
}

/// Messages wait in the chat for the turn under way.
pub fn has_queued(app: &Shared, id: &str) -> bool {
    app.procs.lock().unwrap().get(id).is_some_and(|p| !p.held.is_empty())
}

pub fn interrupt(app: &Shared, id: &str) -> bool {
    if let Some(p) = app.procs.lock().unwrap().get_mut(id) {
        p.interrupted = true;
    }
    write(app, id, Input::Interrupt)
}

pub fn set_mode(app: &Shared, id: &str, mode: &str) {
    write(app, id, Input::SetMode(mode.to_string()));
}

/// Ends every chat's agent (before awak restarts: exiting at once would
/// leave them running unseen, still at work on their conversations while
/// the next awak resumes the same ones). Their state stays as it was, so
/// the next start knows which turns were cut off.
pub fn end_all(app: &Shared) {
    let pids: Vec<u32> = app.procs.lock().unwrap().drain().filter_map(|(_, p)| p.pid).collect();
    for pid in pids {
        signal_group(pid, libc::SIGTERM);
    }
}

/// Signals a chat agent's process group (it leads its own), else the
/// process alone.
fn signal_group(pid: u32, sig: i32) {
    let Ok(pid) = i32::try_from(pid) else { return };
    if pid <= 1 {
        return;
    }
    if unsafe { libc::kill(-pid, sig) } != 0 {
        unsafe { libc::kill(pid, sig) };
    }
}

/// Where the chats' agent processes are noted: id → pid and how the
/// process looked (fingerprint), so a later start can end those an awak
/// left running (a crash, a kill, a quit that skipped end_all).
fn pids_path(data: &std::path::Path) -> std::path::PathBuf {
    data.join("chat-pids.json")
}

/// One change to the file at a time.
static PIDS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn change_pids(data: &std::path::Path, f: impl FnOnce(&mut serde_json::Map<String, Value>)) {
    let _one = PIDS.lock().unwrap_or_else(|e| e.into_inner());
    let path = pids_path(data);
    let mut map = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).ok()).unwrap_or_default();
    f(&mut map);
    let _ = if map.is_empty() { std::fs::remove_file(&path) } else { std::fs::write(&path, Value::Object(map).to_string()) };
}

/// A process as `ps` sees it: its start time and command line, so a pid
/// used again by another process does not match. Empty when it is gone.
fn fingerprint(pid: u32) -> String {
    std::process::Command::new("ps")
        .args(["-ww", "-o", "lstart=", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn note_pid(data: &std::path::Path, id: &str, pid: u32) {
    let mark = fingerprint(pid);
    change_pids(data, |m| {
        m.insert(id.to_string(), json!({"pid": pid, "mark": mark}));
    });
}

fn forget_pid(data: &std::path::Path, id: &str, pid: u32) {
    change_pids(data, |m| {
        if m.get(id).is_some_and(|e| e["pid"] == pid) {
            m.remove(id);
        }
    });
}

/// Notes what each chat's agent has running right now, every few seconds
/// while one works: if both awak and the agent are killed, the next start can
/// still end those (sweep). Only its latest: what has since left the agent
/// (a server put in the background for good) is not on it.
pub fn note_started(app: &Shared) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut before: std::collections::HashMap<String, Vec<(u32, String)>> = Default::default();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let agents: Vec<(String, u32)> = app
                .procs
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, p)| p.busy || p.in_tool || p.background > 0)
                .filter_map(|(id, p)| Some((id.clone(), p.pid?)))
                .collect();
            // One more look at those that just finished, to clear theirs.
            let done: Vec<(String, u32)> = before.keys().filter(|id| !agents.iter().any(|(x, _)| x == *id)).filter_map(|id| Some((id.clone(), app.procs.lock().unwrap().get(id)?.pid?))).collect();
            before.retain(|id, _| agents.iter().chain(&done).any(|(x, _)| x == id));
            for (id, pid) in agents.iter().chain(&done) {
                let kids = started_by(&[*pid]);
                if before.get(id) != Some(&kids) {
                    note_kids(&app.data, id, *pid, &kids);
                }
                if kids.is_empty() {
                    before.remove(id);
                } else {
                    before.insert(id.clone(), kids);
                }
            }
        }
    });
}

fn note_kids(data: &std::path::Path, id: &str, pid: u32, kids: &[(u32, String)]) {
    change_pids(data, |m| {
        if let Some(e) = m.get_mut(id).filter(|e| e["pid"] == pid) {
            e["kids"] = json!(kids);
        }
    });
}

/// What the noted agents had running when last noted, and still runs so.
fn kids_left(data: &std::path::Path) -> Vec<(u32, String)> {
    let map = std::fs::read(pids_path(data)).ok().and_then(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).ok()).unwrap_or_default();
    map.values()
        .filter_map(|e| serde_json::from_value::<Vec<(u32, String)>>(e["kids"].clone()).ok())
        .flatten()
        .filter(|(pid, mark)| *pid > 1 && !mark.is_empty() && fingerprint(*pid) == *mark)
        .collect()
}

/// The noted processes that still run as noted (same start, same command).
fn left_running(data: &std::path::Path) -> Vec<(String, u32, String)> {
    let map = std::fs::read(pids_path(data)).ok().and_then(|b| serde_json::from_slice::<serde_json::Map<String, Value>>(&b).ok()).unwrap_or_default();
    map.into_iter()
        .filter_map(|(id, e)| {
            let pid = u32::try_from(e["pid"].as_u64()?).ok()?;
            let mark = e["mark"].as_str().filter(|m| !m.is_empty())?.to_string();
            (fingerprint(pid) == mark).then_some((id, pid, mark))
        })
        .collect()
}

/// Whether any process is in the group `pid` led. A group's id is not
/// given to a new process while the group has members, so these are its own.
fn group_alive(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|p| p > 1 && unsafe { libc::kill(-p, 0) } == 0)
}

/// What a process started, and what those started, as noted now: Claude's
/// shells lead groups of their own, so signals to its group miss them.
fn started_by(roots: &[u32]) -> Vec<(u32, String)> {
    let out = std::process::Command::new("ps").args(["-ax", "-o", "pid=,ppid="]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let all: Vec<(u32, u32)> = out.lines().filter_map(|l| l.trim().split_once(char::is_whitespace)).filter_map(|(p, pp)| Some((p.parse().ok()?, pp.trim().parse().ok()?))).collect();
    let mut found: Vec<u32> = roots.to_vec();
    let mut i = 0;
    while i < found.len() {
        let of = found[i];
        for (p, _) in all.iter().filter(|(p, pp)| *pp == of && *p > 1) {
            if !found.contains(p) {
                found.push(*p);
            }
        }
        i += 1;
    }
    found.split_off(roots.len()).into_iter().map(|p| (p, fingerprint(p))).filter(|(_, m)| !m.is_empty()).collect()
}

/// At start, before anything resumes: chat agents an earlier awak left
/// running (it crashed, was killed, or quit without end_all) are ended,
/// with what they started: TERM, then KILL for what is left after a
/// moment. Only processes that still look as noted (a pid used again by
/// something else is left alone). Their number.
pub fn sweep(app: &Shared) -> usize {
    let left = left_running(&app.data);
    // Noted while their parents still run: afterwards nothing links them.
    let mut kids = if left.is_empty() { vec![] } else { started_by(&left.iter().map(|(_, pid, _)| *pid).collect::<Vec<_>>()) };
    // Those whose agent is gone too (note_started): nobody else ends them.
    for (pid, mark) in kids_left(&app.data) {
        if !kids.iter().any(|(p, _)| *p == pid) {
            if let Ok(p) = i32::try_from(pid) {
                unsafe { libc::kill(p, libc::SIGTERM) };
            }
            kids.push((pid, mark));
        }
    }
    let kid_left = || kids.iter().any(|(pid, mark)| fingerprint(*pid) == *mark);
    for (id, pid, _) in &left {
        tracing::info!("ending {id}'s agent (pid {pid}) left running by an earlier awak");
        signal_group(*pid, libc::SIGTERM);
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < until && (left.iter().any(|(_, pid, _)| group_alive(*pid)) || kid_left()) {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for (_, pid, mark) in &left {
        // Still the noted process, or its group (which keeps its id).
        if fingerprint(*pid) == *mark || group_alive(*pid) {
            signal_group(*pid, libc::SIGKILL);
        }
    }
    for (pid, mark) in &kids {
        if fingerprint(*pid) == *mark && let Ok(pid) = i32::try_from(*pid) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
    let _ = std::fs::remove_file(pids_path(&app.data));
    left.len()
}

/// Where the noted processes are, for end_at_exit.
static EXIT_DATA: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Ends the chats' agents when awak exits by any way that runs exit
/// handlers: Cmd+Q on macOS (AppKit's terminate ends in exit()), a
/// restart's exit, main returning. Once per process.
pub fn end_at_exit(app: &Shared) {
    if EXIT_DATA.set(app.data.clone()).is_ok() {
        unsafe { libc::atexit(at_exit) };
    }
}

extern "C" fn at_exit() {
    if let Some(data) = EXIT_DATA.get() {
        for (_, pid, _) in left_running(data) {
            signal_group(pid, libc::SIGTERM);
        }
    }
}

/// At start: the chats whose turn awak's quit cut off say so (their Claude
/// stopped with awak, which noted nothing then).
pub fn note_cut_off(app: &Shared) {
    let ids: Vec<String> = app.cut_off.lock().unwrap().iter().cloned().collect();
    for id in ids {
        app.record(&id, json!({"type": "awak_note", "ended": true, "text": "awak quit while Claude was at work here: its turn was cut off, and anything it ran in the background (sub-agents, shells) stopped with it."}));
    }
}

/// Out of the list of a chat's living processes: it exited.
fn no_longer(app: &Shared, id: &str, pid: Option<u32>) {
    let mut living = app.living.lock().unwrap();
    if let Some(l) = living.get_mut(id) {
        l.retain(|p| Some(*p) != pid);
        if l.is_empty() {
            living.remove(id);
        }
    }
}

/// Ends an agent process: asked first, then made to if it still runs some
/// seconds later (it writes its conversation down as it ends).
fn end(app: &Shared, id: &str, pid: u32) {
    signal_group(pid, libc::SIGTERM);
    let (app, id) = (app.clone(), id.to_string());
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    rt.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        if app.living.lock().unwrap().get(&id).is_some_and(|l| l.contains(&pid)) {
            tracing::warn!("{id}'s agent (pid {pid}) did not end when asked: killed");
            signal_group(pid, libc::SIGKILL);
        }
    });
}

/// Before a chat's agent starts: any other of its processes still alive is
/// ended. awak had let go of it (its entry is gone), so it would work on
/// the same conversation beside the new one, unseen.
fn end_others(app: &Shared, id: &str) {
    let old = app.living.lock().unwrap().get(id).cloned().unwrap_or_default();
    for pid in old {
        tracing::info!("ending {id}'s earlier agent (pid {pid}): a new one starts");
        end(app, id, pid);
    }
}

pub fn stop(app: &Shared, id: &str) {
    let p = app.procs.lock().unwrap().remove(id);
    app.update(id, |w| {
        w.status = Status::Stopped;
        w.pending.clear();
        w.activity.clear();
    });
    if let Some(pid) = p.and_then(|p| p.pid) {
        end(app, id, pid);
    }
}

/// Answers a permission request: "allow", "always" or "deny".
pub fn answer(app: &Shared, id: &str, request_id: &str, decision: &str, message: Option<String>, input: Option<Value>) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("That chat no longer exists."))?;
    let req = w
        .pending
        .iter()
        .find(|p| p["request_id"] == request_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no such request"))?;
    // A question in a Remote Control terminal: answered with its keys.
    if req["terminal"] == true {
        let wid = id.to_string();
        if decision == "deny" {
            crate::term::interrupt(id);
        } else {
            let input = input.unwrap_or_else(|| req["input"].clone());
            let answers = input["answers"].as_object().cloned().unwrap_or_default();
            let a = app.clone();
            std::thread::spawn(move || {
                if let Err(e) = crate::term::answer_question(&wid, &input, &answers) {
                    a.record(&wid, json!({"type": "awak_note", "text": e.to_string()}));
                }
            });
        }
        app.record(id, json!({"type": "awak_perm_answer", "request_id": request_id, "decision": decision}));
        app.update(id, |w| {
            w.pending.retain(|p| p["request_id"] != request_id);
            if w.pending.is_empty() && w.status == Status::Waiting {
                w.status = Status::Working;
                w.activity.clear();
            }
        });
        return Ok(());
    }
    let reply = match decision {
        "deny" => Reply::Deny { message: message.unwrap_or_else(|| "The user denied this action.".into()) },
        _ => {
            let always = decision == "always";
            let permissions = req.get("permission_suggestions").filter(|s| s.is_array() && !s.as_array().unwrap().is_empty()).cloned();
            if always {
                // Remembered by awak too: some accounts ignore Claude's own
                // saved rules.
                let add: Vec<String> = req["awak_rules"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
                if !add.is_empty() {
                    app.update(id, |w| {
                        for a in &add {
                            if !w.allow.contains(a) {
                                w.allow.push(a.clone());
                            }
                        }
                    });
                    app.record(id, json!({"type": "awak_note", "text": format!("Always allowed here: {}", crate::readonly::describe(&add))}));
                }
            }
            Reply::Allow { input: input.unwrap_or_else(|| req["input"].clone()), always, permissions }
        }
    };
    let ok = write(app, id, Input::Answer { request_id: request_id.to_string(), reply });
    if !ok {
        return Err(not_running(app, id));
    }
    app.record(id, json!({"type": "awak_perm_answer", "request_id": request_id, "decision": decision}));
    app.update(id, |w| {
        w.pending.retain(|p| p["request_id"] != request_id);
        if w.pending.is_empty() && w.status == Status::Waiting {
            w.status = Status::Working;
        }
    });
    Ok(())
}

/// Whether the chat's running Claude is this process (by its id), or none
/// is running and this is the last one started: a replaced one's output
/// and exit belong to nothing.
fn is_current(app: &Shared, id: &str, pid: Option<u32>) -> bool {
    match (app.procs.lock().unwrap().get(id), pid) {
        (Some(p), Some(me)) => p.pid.is_none_or(|x| x == me),
        (None, Some(me)) => app.living.lock().unwrap().get(id).and_then(|l| l.last()).is_none_or(|x| *x == me),
        _ => true,
    }
}

/// Claude's own timers in one process, each until it is due or gone.
#[derive(Default, Debug)]
pub struct Timers {
    /// CronCreate: until deleted, or until Claude Code lets it lapse
    /// (recurring ones after days, one-shots once fired).
    crons: Vec<chrono::DateTime<chrono::Utc>>,
    /// ScheduleWakeup: when it is due.
    wake: Option<chrono::DateTime<chrono::Utc>>,
}

impl Timers {
    fn active(&self) -> bool {
        let now = chrono::Utc::now();
        self.crons.iter().any(|t| *t > now) || self.wake.is_some_and(|t| t + chrono::Duration::minutes(2) > now)
    }

    /// What a tool call does to them.
    fn note(&mut self, name: &str, input: &Value) {
        let now = chrono::Utc::now();
        match name {
            "CronCreate" => self.crons.push(now + if input["recurring"] == false { chrono::Duration::days(1) } else { chrono::Duration::days(7) }),
            "CronDelete" if !self.crons.is_empty() => {
                self.crons.remove(0);
            }
            "ScheduleWakeup" if input["stop"] == true => self.wake = None,
            "ScheduleWakeup" => self.wake = Some(now + chrono::Duration::seconds(input["delaySeconds"].as_i64().unwrap_or(1200).clamp(60, 3600))),
            _ => {}
        }
    }
}

/// Claude has a timer of its own set in this process (ChatProc::timers).
/// Its agent is doing something: a turn, a compaction, or background tasks.
pub fn is_busy(app: &crate::app::App, id: &str) -> bool {
    app.procs.lock().unwrap().get(id).is_some_and(|p| p.busy || p.background > 0 || p.compacting)
}

pub fn has_timers(app: &crate::app::App, id: &str) -> bool {
    app.procs.lock().unwrap().get(id).is_some_and(|p| p.timers.active())
}

pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Drops signatures and cuts long tool output before storing.
fn trim(mut v: Value) -> Value {
    if let Some(blocks) = v.pointer_mut("/message/content").and_then(Value::as_array_mut) {
        for b in blocks.iter_mut() {
            if let Some(o) = b.as_object_mut() {
                o.remove("signature");
                o.remove("caller");
                if let Some(Value::String(s)) = o.get_mut("content")
                    && s.len() > MAX_TOOL_RESULT {
                        let cut = s.char_indices().take_while(|(i, _)| *i < MAX_TOOL_RESULT).count();
                        *s = format!("{}\n… ({} bytes cut)", s.chars().take(cut).collect::<String>(), s.len() - MAX_TOOL_RESULT);
                    }
                if let Some(Value::Array(parts)) = o.get_mut("content") {
                    for p in parts.iter_mut() {
                        if let Some(Value::String(s)) = p.get_mut("text")
                            && s.len() > MAX_TOOL_RESULT {
                                *s = shorten(s, MAX_TOOL_RESULT);
                            }
                        if p["type"] == "image" {
                            *p = json!({"type": "text", "text": "[image]"});
                        }
                    }
                }
            }
        }
    }
    if let Some(o) = v.as_object_mut() {
        for k in ["tool_use_result", "tool_result_meta", "uuid", "session_id"] {
            o.remove(k);
        }
        if let Some(m) = o.get_mut("message").and_then(Value::as_object_mut) {
            for k in ["usage", "container", "diagnostics", "context_management", "stop_details", "input_transformations"] {
                m.remove(k);
            }
        }
    }
    v
}

fn handle(app: &Shared, id: &str, v: Value) {
    let ended = v["type"] == "result";
    // Resumed after a move, Claude first notes the shells that were cut off:
    // an empty result, before it takes the message it was started for. Not
    // the end of anything (a job's Claude was let go of while at work).
    if ended
        && v["num_turns"] == 0
        && v["is_error"] != true
        && v["result"].as_str().is_none_or(|t| t.trim().is_empty())
        && app.procs.lock().unwrap().get(id).is_some_and(|p| !p.compacting && !p.interrupted && !p.limit_hit)
        && not_taken_yet(app, id)
    {
        return;
    }
    // The turn's spend, for its budgets (budget::after_turn, below).
    let spent = if ended {
        let (u, model) = (&v["usage"], app.get(id).map(|w| w.last_model).unwrap_or_default());
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        crate::cost::turn_usd(&model, n("input_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"), n("output_tokens"))
    } else {
        0.0
    };
    handle_event(app, id, v);
    if !ended {
        return;
    }
    // Counted: a budget it reached pauses it now, after the turn's reply.
    crate::budget::after_turn(app, id, spent);
    // Antigravity does not report its plan's limits by itself.
    if let Some(w) = app.get(id).filter(|w| app.agent(w) == Agent::Antigravity) {
        let a = app.clone();
        tokio::spawn(async move { crate::antigravity::refresh(&a, w.account.as_deref().unwrap_or(""), false).await });
    }
    // The turn hit the usage limit: on to another account (moving stops
    // this Claude: not from inside its own reader). What waits goes there.
    let limit = app.procs.lock().unwrap().get_mut(id).is_some_and(|p| std::mem::take(&mut p.limit_hit));
    if limit {
        // No account to move to: the chat is free again (it stayed "working"
        // with what was queued stuck behind it, and its account menu locked).
        // What waited is sent again when Claude starts on another account
        // (the menu) or with the next message after the reset.
        let from = app.get(id).and_then(|w| w.account).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
        let moving = app.settings().auto_switch_account && app.can_leave(&from) && app.fresh_account_for(&from, &app.needs(id)).is_some();
        if !moving {
            let wait = app.limit_wait(&from);
            if let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                p.busy = false;
                p.in_tool = false;
                p.held.clear();
            }
            app.update(id, |w| {
                w.status = Status::Idle;
                w.activity = wait;
                w.limit_paused = true;
            });
        }
        let (app, id) = (app.clone(), id.to_string());
        tokio::spawn(async move { switch_after_limit(&app, &id) });
        return;
    }
    // However the turn ended (a reply, a compaction, background work left),
    // a message waiting for it goes now.
    send_held(app, id);
}

fn handle_event(app: &Shared, id: &str, v: Value) {
    let ty = v["type"].as_str().unwrap_or("");
    match ty {
        "system" => match v["subtype"].as_str().unwrap_or("") {
            "init" => {
                START_FAILS.lock().unwrap().remove(id);
                let sid = v["session_id"].as_str().map(str::to_string);
                app.update(id, |w| {
                    if sid.is_some() {
                        w.session_id = sid;
                    }
                    // A new turn (Claude starts one each time, also on its
                    // own after a background task): the last problem was the
                    // last turn's; one in this turn sets it again.
                    w.problem = None;
                });
                // MCP servers it could not use (signed out, failed), and Claude
                // in Chrome when asked for and not there: the chat says how
                // to connect them.
                // Only those the chat is about (its last prompts, its review's
                // post-to link name them): connectors never connected
                // (Gmail, say) report "needs-auth" every time.
                let about = crate::app::chat_topics(app, id);
                app.note_connectors(app.get(id).and_then(|w| w.account).as_deref(), &v["mcp_servers"]);
                let dismissed = app.get(id).map(|w| w.mcp_dismissed).unwrap_or_default();
                let mut issues: Vec<(String, String)> = v["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| Some((m["name"].as_str()?.to_string(), m["status"].as_str()?.to_string())))
                    .filter(|(name, st)| (st == "needs-auth" || st == "failed") && crate::app::mcp_relevant(name, &about) && !dismissed.contains(name))
                    .collect();
                let wants_chrome = app.get(id).is_some_and(|w| w.chrome) || app.settings().chrome_in_chats;
                let has_chrome = v["mcp_servers"].as_array().into_iter().flatten().any(|m| m["name"].as_str().is_some_and(|n| n.contains("chrome")) && m["status"] != "failed");
                if wants_chrome && !has_chrome && !issues.iter().any(|(n, _)| n.contains("chrome")) && !dismissed.iter().any(|n| n.contains("chrome")) {
                    issues.push(("claude-in-chrome".into(), "missing".into()));
                }
                if app.get(id).is_some_and(|w| w.mcp_issues != issues) {
                    app.update(id, |w| w.mcp_issues = issues);
                }
                if let (Some(cwd), Some(list)) = (v["cwd"].as_str(), v["slash_commands"].as_array()) {
                    crate::complete::learn(app, cwd, list.iter().filter_map(|c| c.as_str().map(str::to_string)).collect());
                }
                let first = app.procs.lock().unwrap().get_mut(id).is_some_and(|p| !std::mem::replace(&mut p.started, true));
                crate::models::learn(app, &v);
                if let Some(m) = v["model"].as_str().filter(|m| !m.is_empty()) {
                    let m = m.to_string();
                    if app.get(id).is_some_and(|w| w.last_model != m) {
                        app.update(id, |w| w.last_model = m);
                    }
                }
                if first {
                    // Which agent started (none said: Claude), for the chat's line.
                    app.record(id, json!({"type": "awak_init", "agent": v["agent"], "model": v["model"], "cwd": v["cwd"],
                    "permission_mode": v["permissionMode"]}));
                }
            }
            "background_tasks_changed" => {
                let n = v["tasks"].as_array().map(|t| t.len()).unwrap_or(0);
                if let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                    p.background = n;
                }
                if n > 0 {
                    // After a turn ended with work still running in the
                    // background: still working, not idle.
                    app.update(id, |w| {
                        if w.status == Status::Idle {
                            w.status = Status::Working;
                        }
                        if w.status == Status::Working {
                            w.activity = waiting_for(n);
                        }
                    });
                }
            }
            "compact_boundary" => {
                let m = &v["compact_metadata"];
                if let (Some(pre), Some(post)) = (m["pre_tokens"].as_u64(), m["post_tokens"].as_u64()) {
                    app.update(id, |w| {
                        w.context_tokens = post;
                        w.compacted_away += pre.saturating_sub(post);
                    });
                    app.record(id, json!({"type": "awak_note", "text": format!("Compacted: {}k → {}k context", pre / 1000, post / 1000)}));
                }
            }
            // Sub-agents (Agent tool): started, progress, done. Kept for the
            // chat's nested view, and the latest progress is the activity.
            "task_started" | "task_progress" | "task_updated" | "task_notification" => {
                if let Some(t) = v["task_id"].as_str() {
                    let st = v["patch"]["status"].as_str().or(v["status"].as_str()).unwrap_or("");
                    if let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                        // A forked command (/code-review) ends within its turn.
                        let forked = v["tool_use_id"].is_null() && v["description"].as_str().is_some_and(|d| d.starts_with('/'));
                        if v["subtype"] == "task_started" && !forked {
                            p.tasks.insert(t.to_string());
                        } else if matches!(st, "completed" | "failed" | "killed" | "stopped") {
                            p.tasks.remove(t);
                        }
                    }
                }
                if v["subtype"] == "task_progress" {
                    let d = v["description"].as_str().unwrap_or("").to_string();
                    if !d.is_empty() {
                        app.update(id, |w| {
                            if w.status == Status::Working {
                                w.activity = format!("Sub-agent: {d}");
                            }
                        });
                    }
                }
                // A forked command (a skill like /code-review) starts: Claude
                // read the message that asked for it, though it says so only
                // when the fork is done.
                let desc = v["description"].as_str().unwrap_or("");
                if v["subtype"] == "task_started" && v["tool_use_id"].is_null() && desc.starts_with('/') {
                    let asked = undelivered(app, id).into_iter().find(|(_, t, _)| t.split_whitespace().next() == Some(desc));
                    if let Some((u, _, _)) = asked {
                        app.record(id, json!({"type": "awak_taken", "uuid": u}));
                    }
                }
                let mut e = v.clone();
                if let Some(o) = e.as_object_mut() {
                    o.remove("uuid");
                    o.remove("session_id");
                    // The full prompt is long; the description says enough.
                    if let Some(Value::String(p)) = o.get_mut("prompt") {
                        *p = shorten(p, 600);
                    }
                }
                app.record(id, e);
            }
            "task_summary" => {
                // Claude's summary of what it is doing (it can come empty,
                // after a turn): not over a wait (`awak wait`).
                let d = v["detail"].as_str().unwrap_or("").trim().to_string();
                if !d.is_empty() {
                    app.update(id, |w| {
                        if w.waiting_for.is_none() {
                            w.activity = d;
                        }
                    });
                }
            }
            _ => {}
        },
        "stream_event" => {
            let e = &v["event"];
            // A sub-agent's stream (parent_tool_use_id set) is not this chat's
            // reply; it only shows in the activity line.
            let sub = !v["parent_tool_use_id"].is_null();
            if e["type"] == "content_block_start" {
                // Long thinking or a slow tool shows no text for minutes: say
                // what is going on instead of a bare "Working…".
                let b = &e["content_block"];
                let what = match b["type"].as_str().unwrap_or("") {
                    "thinking" | "redacted_thinking" => Some("Thinking…".to_string()),
                    "tool_use" | "server_tool_use" => Some(format!("Using {}", b["name"].as_str().unwrap_or("a tool"))),
                    "text" if sub => Some("Writing…".to_string()),
                    _ => None,
                };
                if let Some(w) = what {
                    let w = if sub { format!("Sub-agent: {w}") } else { w };
                    app.update(id, |ws| {
                        if ws.status == Status::Working {
                            ws.activity = w;
                        }
                    });
                }
            }
            if !sub && e["type"] == "content_block_delta" && e["delta"]["type"] == "text_delta"
                && let Some(t) = e["delta"]["text"].as_str() {
                    app.emit(Out::Delta { id: id.to_string(), text: t.to_string() });
                }
        }
        "assistant" => {
            // Claude's own step (not a sub-agent's) starts.
            let step = v["parent_tool_use_id"].is_null() && v["message"]["content"].as_array().is_some_and(|c| c.iter().any(|b| b["type"] == "tool_use"));
            if step {
                send_all_held(app, id);
            }
            // Timers of its own (CronCreate, ScheduleWakeup), until due or
            // deleted. A shell sleeping in the background is a background
            // task, shown as one while it runs.
            if let (Some(c), Some(p)) = (v["message"]["content"].as_array(), app.procs.lock().unwrap().get_mut(id)) {
                for b in c.iter().filter(|b| b["type"] == "tool_use") {
                    p.timers.note(b["name"].as_str().unwrap_or(""), &b["input"]);
                }
            }
            // A post in Slack or Teams: on the Posted list.
            for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                crate::posts::note_call(app, id, b);
                crate::ownpr::note_call(id, b);
            }
            if let Some(p) = problem_of(&v) {
                app.update(id, |w| w.problem = Some(p));
                if is_limit(&v)
                    && let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                        p.limit_hit = true;
                    }
            }
            // Its spend as it goes: a turn far over its budget stops here.
            crate::budget::on_step(app, id, &v);
            let text = text_of(&v["message"]["content"]);
            // Everything Claude read for this reply: its context size.
            let u = &v["message"]["usage"];
            let context = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"]
                .iter()
                .filter_map(|k| u[*k].as_u64())
                .sum::<u64>();
            let tool = v["message"]["content"]
                .as_array()
                .and_then(|a| a.iter().find(|b| b["type"] == "tool_use"))
                .and_then(|b| b["name"].as_str())
                .map(str::to_string);
            let sub = !v["parent_tool_use_id"].is_null();
            let (mut searches, mut greps) = (0u32, 0u32);
            for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                match b["name"].as_str().unwrap_or("") {
                    "mcp__awak__search" | "mcp__awak__find_symbol" | "mcp__awak__outline" | "mcp__awak__who_uses" | "mcp__awak__project_map" => searches += 1,
                    "Grep" | "Glob" => greps += 1,
                    "Bash" if is_grep(b["input"]["command"].as_str().unwrap_or("")) => greps += 1,
                    _ => {}
                }
            }
            app.record(id, trim(v));
            app.update(id, |w| {
                if !text.trim().is_empty() {
                    w.preview = shorten(&text, 160);
                }
                if let Some(t) = tool {
                    w.activity = if sub { format!("Sub-agent: Using {t}") } else { format!("Using {t}") };
                }
                if w.status != Status::Waiting {
                    w.status = Status::Working;
                }
                // The conversation's own context: a sub-agent's (often big:
                // a code review reads whole diffs) is not what the next
                // message carries, and counting it made awak compact again
                // and again.
                if context > 0 && !sub {
                    w.context_tokens = context;
                }
                w.search_calls += searches;
                w.grep_calls += greps;
            });
        }
        // Claude took a message (--replay-user-messages): it is no longer
        // queued. The echo itself is not kept.
        "user" if v["isReplay"] == true => {
            if let Some(u) = v["uuid"].as_str() {
                // Claude reads its input in order, but does not always echo
                // each of several messages that came together (awak's note
                // that the crew's memory changed, then the message itself):
                // earlier ones it was given are read too, not left waiting.
                // Also ones a Claude before this one was given (awak did not
                // hear that it read them, and they were not sent again).
                // Ones still held in awak (never given) stay waiting.
                let earlier: Vec<String> = undelivered(app, id).into_iter().map(|(x, _, _)| x).take_while(|x| x != u).collect();
                for x in earlier.into_iter().filter(|x| given(app, id, x)) {
                    app.record(id, json!({"type": "awak_taken", "uuid": x}));
                }
                app.record(id, json!({"type": "awak_taken", "uuid": u}));
            }
        }
        "user" => {
            for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                crate::posts::note_result(app, b);
                crate::ownpr::note_result(app, b);
            }
            // Its step ended (the result is back): Claude writes again.
            if v["parent_tool_use_id"].is_null()
                && let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                    p.in_tool = false;
                }
            app.record(id, trim(v))
        }
        "rate_limit_event" => {
            let win = |k: &str| {
                let w = &v["rate_limit_info"]["unifiedWindows"][k];
                Some((w["utilization"].as_f64()?, w["resetsAt"].as_i64().unwrap_or(0)))
            };
            // Another agent's report comes as awak's own usage (any windows).
            let usage = match serde_json::from_value::<crate::app::Usage>(v["usage"].clone()) {
                Ok(u) if v["usage"].is_object() => u,
                _ => crate::app::Usage { five_hour: win("five_hour"), seven_day: win("seven_day"), ..Default::default() },
            };
            if usage.five_hour.is_some() || usage.seven_day.is_some() {
                // The account it runs on (a chat that moved away has a new
                // Claude; a report from the old one is the old account's).
                let account = app.procs.lock().unwrap().get(id).map(|p| p.account.clone()).unwrap_or_else(|| app.get(id).and_then(|w| w.account));
                app.set_usage(account.as_deref(), usage.clone());
                let acct = account.unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                crate::budget::on_usage(app, &acct, &usage);
                let a = app.clone();
                tokio::spawn(async move { cap_check(&a, &acct) });
            }
        }
        "control_request" => {
            let r = &v["request"];
            if r["subtype"] == "can_use_tool" {
                // A trusted workspace: everything; else read-only actions, if
                // the user asked awak to allow those. Questions and plans are
                // the user's to answer either way.
                let tool = r["tool_name"].as_str().unwrap_or("");
                let decision = !matches!(tool, "AskUserQuestion" | "ExitPlanMode");
                let ws = app.get(id);
                let trusted = ws.as_ref().is_some_and(|w| w.trusted);
                let review = ws.as_ref().is_some_and(|w| w.review);
                let rules = ws.map(|w| w.allow).unwrap_or_default();
                // Approving a PR held for the user: theirs to allow.
                let held = review && tool == "Bash" && r["input"]["command"].as_str().is_some_and(|c| crate::review::held_approval(app, id, c));
                let why = if held {
                    None
                } else if decision && trusted {
                    Some("trusted workspace")
                } else if decision && review && tool == "Bash" && r["input"]["command"].as_str().is_some_and(crate::readonly::review_ok) {
                    Some("review step")
                } else if decision && crate::readonly::allowed_by(&rules, tool, &r["input"]) {
                    Some("allowed here")
                } else if decision && app.settings().auto_approve_readonly && crate::readonly::safe(tool, &r["input"]) {
                    Some("read-only")
                } else {
                    None
                };
                if let Some(why) = why {
                    let request_id = v["request_id"].as_str().unwrap_or("").to_string();
                    write(app, id, Input::Answer { request_id, reply: Reply::Allow { input: r["input"].clone(), always: false, permissions: None } });
                    let desc = match tool {
                        "Bash" => r["input"]["command"].as_str().unwrap_or("").to_string(),
                        _ => r["input"]["file_path"].as_str().or(r["input"]["pattern"].as_str()).unwrap_or("").to_string(),
                    };
                    let desc = if desc.is_empty() { shorten(&r["input"].to_string(), 160) } else { shorten(&desc, 160) };
                    app.record(id, json!({"type": "awak_note", "text": format!("Auto-allowed ({why}) {tool}: {desc}")}));
                    return;
                }
                let pending = json!({
                    "request_id": v["request_id"],
                    "tool_name": r["tool_name"],
                    "input": r["input"],
                    "description": r["description"],
                    "permission_suggestions": r["permission_suggestions"],
                    // What "Always allow … here" would remember (awak's own).
                    "awak_rules": crate::readonly::rules_for(tool, &r["input"]),
                });
                app.record(id, json!({"type": "awak_perm", "request": pending.clone()}));
                let tool = r["tool_name"].as_str().unwrap_or("a tool").to_string();
                // What it asks: Claude's description, else the command or file.
                let desc = [&r["description"], &r["input"]["command"], &r["input"]["file_path"], &r["input"]["url"], &r["input"]["pattern"]]
                    .iter()
                    .find_map(|v| v.as_str().filter(|s| !s.trim().is_empty()))
                    .map(|s| shorten(s, 160))
                    .unwrap_or_default();
                let question = r["input"]["questions"][0]["question"].as_str().map(str::to_string);
                let w = app.update(id, |w| {
                    w.pending.push(pending);
                    w.status = Status::Waiting;
                });
                if let Some(w) = w {
                    // A job's sub-agent speaks for its crew member: "Mira has a
                    // question: <job>". The job stays in progress meanwhile.
                    let who = match (w.job.as_deref(), w.crew.as_deref().and_then(|c| crate::crew::get(app, c))) {
                        (Some(job), Some(c)) => {
                            let title = app.jobs.lock().unwrap().iter().find(|j| j.id == job).map(|j| j.title.clone()).unwrap_or_default();
                            format!("{}: {}", c.name, crate::app::shorten(&title, 60))
                        }
                        _ => w.name.clone(),
                    };
                    match (tool.as_str(), question) {
                        ("AskUserQuestion", Some(q)) => app.notify_urgent(Some(id), format!("{who} — a question"), q),
                        _ => app.notify_urgent(Some(id), format!("{who} needs permission"), format!("{tool}: {desc}")),
                    }
                }
            }
        }
        // What a translated agent's backend tells the user (codex.rs).
        "awak_note" => app.record(id, v),
        "result" => {
            // Its context after the turn, when the agent says it apart
            // (Codex: its last call's tokens; Claude's is in its messages).
            if let Some(c) = v["context"].as_u64().filter(|c| *c > 0) {
                app.update(id, |w| w.context_tokens = c);
            }
            // Its turn is over: the Teams tab is free for the next one.
            crate::ext::release(id);
            for u in read_in_turn(app, id) {
                app.record(id, json!({"type": "awak_taken", "uuid": u}));
            }
            let text = v["result"].as_str().unwrap_or("").to_string();
            // Claude ends a turn awak interrupted (Stop, Send now) with an
            // error: it is a stop, not a problem.
            let interrupted = app.procs.lock().unwrap().get_mut(id).map(|p| std::mem::take(&mut p.interrupted)).unwrap_or(false);
            // Resuming a conversation this account does not have: recovered
            // when this Claude exits (recover_session).
            let lost = v.to_string().contains(LOST_SESSION);
            if lost
                && let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                    p.lost_session = true;
                }
            let is_error = v["is_error"].as_bool().unwrap_or(false) && !interrupted;
            // The limit said only in the turn's result (no message before it).
            if is_error && is_limit(&json!({"message": {"content": [{"type": "text", "text": text}]}, "error": v["error"]})) {
                if let Some(p) = app.procs.lock().unwrap().get_mut(id) {
                    p.limit_hit = true;
                }
                app.update(id, |w| w.problem = Some(shorten(text.trim(), 120)));
            }
            let v = if interrupted {
                let mut v = v;
                v["subtype"] = json!("interrupted");
                v
            } else {
                v
            };
            // Tokens of this turn, as Claude reports them.
            let u = &v["usage"];
            let n = |k: &str| u[k].as_u64().unwrap_or(0);
            let (tin, tout, tcached) = (n("input_tokens") + n("cache_creation_input_tokens"), n("output_tokens"), n("cache_read_input_tokens"));
            if tin + tout + tcached > 0 {
                let write = n("cache_creation_input_tokens");
                // A job on the cheaper sub-agent model: its crew member's
                // model, to price the same turn (savings.rs).
                let base = app.get(id).filter(|w| w.job.is_some() && !app.settings().crew_worker_model.is_empty()).and_then(|w| {
                    let desk = crate::crew::of_workspace(app, &w.id)?.desk;
                    app.get(&desk).map(|d| d.last_model).filter(|m| !m.is_empty() && *m != w.last_model)
                });
                let compacted = app.get(id).map_or(0, |w| w.compacted_away);
                app.update(id, |w| {
                    if w.compacted_away > 0 {
                        w.saved_compact += w.compacted_away;
                        w.saved_compact_usd += crate::cost::turn_usd(&w.last_model, 0, 0, w.compacted_away, 0);
                    }
                    if let Some(base) = &base {
                        let (b, mine) = (
                            crate::cost::turn_usd(base, n("input_tokens"), write, tcached, tout),
                            crate::cost::turn_usd(&w.last_model, n("input_tokens"), write, tcached, tout),
                        );
                        w.saved_model_usd += (b - mine).max(0.0);
                    }
                    w.tokens_in += tin;
                    w.tokens_out += tout;
                    w.tokens_cached += tcached;
                    w.tokens_cache_write += write;
                    w.api_usd += crate::cost::turn_usd(&w.last_model, n("input_tokens"), write, tcached, tout);
                });
                // On the account that ran it (Usage → Accounts), and on today's
                // count for this chat (a date range on the Usage page).
                if let Some(w) = app.get(id) {
                    let account = app.procs.lock().unwrap().get(id).and_then(|p| p.account.clone()).or(w.account.clone()).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                    let usd = crate::cost::turn_usd(&w.last_model, n("input_tokens"), write, tcached, tout);
                    crate::savings::used_by(app, &account, tin + tout + tcached + write, usd);
                    crate::savings::turn(app, id, &account, crate::savings::Chat {
                        tin,
                        tout,
                        cached: tcached,
                        usd,
                        compact: compacted,
                        compact_usd: crate::cost::turn_usd(&w.last_model, 0, 0, compacted, 0),
                        model_usd: base.as_ref().map_or(0.0, |b| (crate::cost::turn_usd(b, n("input_tokens"), write, tcached, tout) - usd).max(0.0)),
                    });
                }
            }
            if let Some(ms) = v["duration_ms"].as_u64() {
                let account = app.procs.lock().unwrap().get(id).and_then(|p| p.account.clone()).or(app.get(id).and_then(|w| w.account)).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                crate::compare::turn_ended(app, id, &account, ms, is_error);
            }
            // The end of a /compact (compact()), not of a reply: no "finished",
            // no Done; the queued message (if any) runs next.
            // A usage limit during it is the compaction's: its move (if any)
            // goes on below, not a second switch from the limit as well
            // (the two raced, and the chat showed an error with nothing to
            // do but type "continue").
            let compacted = app.procs.lock().unwrap().get_mut(id).filter(|p| p.compacting).map(|p| {
                p.compacting = false;
                p.limit_hit = false;
                p.then_account.take()
            });
            if let Some(then) = compacted {
                // Done without saying how much (no compact boundary came):
                // its "Compacting…" line is not left as the chat's last word.
                if !is_error && compacting_unanswered(&app.events(id, 40)) {
                    app.record(id, json!({"type": "awak_note", "text": "Compacted."}));
                }
                if is_error {
                    let moving = if then.is_some() { " It moves as it is." } else { "" };
                    app.record(id, json!({"type": "awak_note", "text": format!("Compacting failed: {}.{moving}", shorten(&text, 200))}));
                    // Not the chat's problem: its work was done.
                    app.update(id, |w| {
                        w.problem = None;
                        w.limit_paused = false;
                    });
                }
                match then {
                    Some(acct) => {
                        let (a, id) = (app.clone(), id.to_string());
                        // Moving stops this Claude; not from inside its own reader.
                        tokio::spawn(async move {
                            if let Err(e) = crate::ops::move_account(&a, &id, &acct) {
                                a.record(&id, json!({"type": "awak_note", "text": format!("Not moved: {e}")}));
                            }
                        });
                    }
                    None => {
                        // What waited behind it goes next (handle → send_held);
                        // nothing waiting: the chat is free again, not at work.
                        let waiting = app.procs.lock().unwrap().get(id).is_some_and(|p| !p.held.is_empty());
                        app.update(id, |w| {
                            w.activity.clear();
                            if !waiting {
                                w.status = Status::Idle;
                            }
                        });
                    }
                }
                return;
            }
            let background = app.procs.lock().unwrap().get(id).map(|p| p.background.max(p.tasks.len())).unwrap_or(0);
            // A one-time chat closes when it is done: not with a message
            // still to be read (it would go on unseen).
            let unread = !is_error && app.get(id).is_some_and(|w| w.oneshot) && !app.procs.lock().unwrap().get(id).is_some_and(|p| p.limit_hit) && not_taken_yet(app, id);
            if (background > 0 || unread) && !is_error {
                // The turn ended but sub-agents still run; Claude continues
                // when they report back. Keep the reply, but this is not done:
                // no "finished", no Done event, and a one-time session stays
                // open (closing it would kill the background work).
                app.record(id, json!({"type": "result", "subtype": "interim", "result": text, "is_error": false,
                       "duration_ms": v["duration_ms"], "num_turns": v["num_turns"], "background": background,
                       "usage": v["usage"], "model": app.get(id).map(|w| w.last_model).unwrap_or_default()}));
                app.update(id, |w| {
                    w.status = Status::Working;
                    w.activity = if background > 0 { waiting_for(background) } else { String::new() };
                    if !text.trim().is_empty() {
                        w.preview = shorten(&text, 160);
                    }
                });
                return;
            }
            app.record(
                id,
                json!({"type": "result", "subtype": v["subtype"], "result": text, "is_error": is_error,
                       "total_cost_usd": v["total_cost_usd"], "duration_ms": v["duration_ms"],
                       "num_turns": v["num_turns"], "no_answer": lost,
                       "usage": v["usage"], "model": app.get(id).map(|w| w.last_model).unwrap_or_default()}),
            );
            // It got through a turn: not waiting at a limit any more (else it
            // was told "the usage limit has reset" with its work done).
            if !is_error && app.get(id).is_some_and(|w| w.limit_paused) && !app.procs.lock().unwrap().get(id).is_some_and(|p| p.limit_hit) {
                app.update(id, |w| w.limit_paused = false);
            }
            // The usage limit, and another account will take over (handle ->
            // switch_after_limit): not an error and not done (a job is not
            // failed); this Claude stays until the move stops it.
            let moving_on = app.procs.lock().unwrap().get(id).is_some_and(|p| p.limit_hit) && {
                let from = app.get(id).and_then(|w| w.account).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                app.settings().auto_switch_account && app.fresh_account_for(&from, &app.needs(id)).is_some()
            };
            if moving_on {
                app.update(id, |w| {
                    w.status = Status::Stopped;
                    w.activity = crate::ops::LIMIT_MOVE.into();
                    w.pending.clear();
                    w.limit_paused = true;
                });
                return;
            }
            // The limit and no account with room: it waits (and carries on by
            // itself once one has, ops::resume_after_limit). Not done, not an
            // error: a job stays in progress, not failed.
            if app.procs.lock().unwrap().get(id).is_some_and(|p| p.limit_hit) {
                let from = app.get(id).and_then(|w| w.account).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                let wait = app.limit_wait(&from);
                app.update(id, |w| {
                    w.status = Status::Idle;
                    w.activity = wait;
                    w.pending.clear();
                    w.limit_paused = true;
                });
                return;
            }
            // It checks again later (`awak watch`, its own timer): the turn's
            // reply is kept, but it is not done (a job stays in progress).
            if !is_error && let Some(next) = app.watch_of(id) {
                app.update(id, |w| {
                    w.status = Status::Idle;
                    w.activity = format!("Watching · {next}");
                    w.watching = Some(next.clone());
                    w.pending.clear();
                    w.unread += 1;
                    if !text.trim().is_empty() {
                        w.preview = shorten(&text, 160);
                    }
                });
                return;
            }
            if app.get(id).is_some_and(|w| w.watching.is_some()) {
                app.update(id, |w| w.watching = None);
            }
            // The agent waits for something that will message it (`awak
            // wait`): the turn's reply is kept, but it is not done.
            if !is_error && let Some(what) = app.get(id).and_then(|w| w.waiting_for) {
                app.update(id, |w| {
                    w.status = Status::Working;
                    w.activity = format!("Waiting for {what}");
                    w.pending.clear();
                    w.unread += 1;
                    if !text.trim().is_empty() {
                        w.preview = shorten(&text, 160);
                    }
                });
                return;
            }
            let w = app.update(id, |w| {
                if is_error && w.problem.is_none() {
                    w.problem = Some(if text.trim().is_empty() { "Claude stopped with an error".into() } else { shorten(text.trim(), 120) });
                }
                // A reply that is only "You've hit your limit" is no answer.
                w.status = if is_error || w.problem.is_some() { Status::Error } else { Status::Idle };
                w.activity.clear();
                w.pending.clear();
                w.unread += 1;
                if !text.trim().is_empty() {
                    w.preview = shorten(&text, 160);
                }
                w.branch = crate::app::git_branch(&w.cwd);
            });
            // A job's chat: its crew member says it ("Haruka finished: <job>",
            // crew::finish), so not twice.
            if let Some(w) = w.filter(|w| w.job.is_none()) {
                app.notify(Some(id), format!("{} finished", w.name), shorten(&crate::app::plain(&text), 200));
            }
            app.emit(Out::Done { id: id.to_string(), text });
            // Its account reached the cap set for it: off to the one with the
            // most room, compacting here first (the cap leaves room for it).
            if let Some(w) = app.get(id).filter(|w| !w.oneshot && w.moving_to.is_none()) {
                let from = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
                if app.settings().auto_switch_account && app.at_cap(&from) {
                    let (a, id, from) = (app.clone(), id.to_string(), from.clone());
                    tokio::spawn(async move { cap_move(&a, &id, &from) });
                }
            }
            if app.get(id).is_some_and(|w| w.oneshot) {
                // Dropping the stdin sender closes Claude's input; it exits.
                app.procs.lock().unwrap().remove(id);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
pub fn handle_for_test(app: &Shared, id: &str, v: Value) {
    handle(app, id, v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn which_connectors_a_chat_is_about() {
        use crate::app::mcp_relevant;
        assert!(!mcp_relevant("claude.ai Google Docs", "update the nginx docs and the teams thread"), "docs is any documentation");
        assert!(mcp_relevant("claude.ai Google Docs", "put it in google docs"));
        assert!(mcp_relevant("claude.ai Google Drive", "the file in my drive"));
        assert!(!mcp_relevant("claude.ai Google Drive", "a usb driver"), "whole words");
        assert!(mcp_relevant("plugin:slack:slack", "post to https://x.slack.com/archives/c1"));
    }

    use super::*;
    use crate::app::Kind;

    /// A turn that ends while background sub-agents run is not the end:
    /// no Done, the session stays open, and the follow-up turn (after the
    /// tasks report back) is the real reply.
    /// While no text streams (thinking, tools, sub-agents), the activity
    /// line says what is going on; a sub-agent's text stays out of the chat.
    #[test]
    fn activity_while_quiet() {
        let dir = crate::test_dir().join(format!("awak-act-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "job".into(), cwd: "/tmp".into(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Working, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: false, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        let mut bus = app.tx.subscribe();
        let start = |b: Value, parent: Value| json!({"type": "stream_event", "parent_tool_use_id": parent,
            "event": {"type": "content_block_start", "index": 0, "content_block": b}});
        handle(&app, "w1", start(json!({"type": "thinking"}), Value::Null));
        assert_eq!(app.get("w1").unwrap().activity, "Thinking…");
        handle(&app, "w1", start(json!({"type": "tool_use", "name": "Agent"}), Value::Null));
        assert_eq!(app.get("w1").unwrap().activity, "Using Agent");
        handle(&app, "w1", start(json!({"type": "tool_use", "name": "Bash"}), json!("toolu_1")));
        assert_eq!(app.get("w1").unwrap().activity, "Sub-agent: Using Bash");
        while bus.try_recv().is_ok() {}
        handle(&app, "w1", json!({"type": "stream_event", "parent_tool_use_id": "toolu_1",
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "sub-agent notes"}}}));
        assert!(!std::iter::from_fn(|| bus.try_recv().ok()).any(|o| matches!(o, Out::Delta { .. })), "a sub-agent's text leaked into the chat");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The usage limit (or another API error) ends a turn as an error with
    /// its reason, for the sidebar, not as done; the next message clears it.
    /// A compaction that ends without its boundary event still closes its
    /// "Compacting…" line.
    #[test]
    fn a_compaction_always_says_it_is_done() {
        let note = |t: &str| json!({"type": "awak_note", "text": t});
        assert!(compacting_unanswered(&[note("Compacting the conversation first: 120k context…")]));
        assert!(!compacting_unanswered(&[note("Compacting the conversation first: 120k context…"), note("Compacted: 120k → 9k context")]));
        assert!(!compacting_unanswered(&[note("Compacting the conversation (62k context) before it moves to Work…"), note("Compacting failed: limit.")]));
        assert!(!compacting_unanswered(&[note("Account: Work")]));
    }

    #[test]
    fn limit_hit_is_a_problem_not_done() {
        let dir = crate::test_dir().join(format!("awak-limit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "job".into(), cwd: "/tmp".into(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Working, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: false, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        let say = |t: &str, err: Option<&str>| {
            let mut v = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": t}]}});
            if let Some(e) = err {
                v["error"] = json!(e);
            }
            v
        };
        assert_eq!(problem_of(&say("Error during compaction: You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)", None)).as_deref(),
                   Some("You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)"));
        assert_eq!(problem_of(&say("Claude AI usage limit reached|1795519359", Some("rate_limit"))).as_deref(), Some("Claude AI usage limit reached|1795519359"));
        assert!(problem_of(&say("", Some("authentication_failed"))).unwrap().starts_with("Not signed in"));
        assert_eq!(problem_of(&say("All done, the limit check passes.", None)), None, "a normal reply");

        handle(&app, "w1", say("You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)", Some("rate_limit")));
        handle(&app, "w1", json!({"type": "result", "result": "You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)", "is_error": false}));
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Error, "not done");
        assert_eq!(w.problem.as_deref(), Some("You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)"));

        // Claude's echo of a message it took is kept as "taken", not as a message.
        handle(&app, "w1", json!({"type": "user", "isReplay": true, "uuid": "u-1", "message": {"role": "user", "content": "hi"}}));
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        let last: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!((last["type"].as_str(), last["uuid"].as_str()), (Some("awak_taken"), Some("u-1")));
        // Two given together (awak's note, then the message), only the second
        // echoed: both are read. One awak still holds is not.
        // One a Claude before this one was given, never heard read: read too.
        app.record("w1", json!({"type": "awak_user", "text": "[from awak] The crew's memory changed (Dec 4)", "uuid": "n0", "held": false}));
        app.record("w1", json!({"type": "awak_exit", "ok": true}));
        app.record("w1", json!({"type": "awak_user", "text": "[from awak] The crew's shared memory changed", "uuid": "n1", "held": false}));
        app.record("w1", json!({"type": "awak_user", "text": "held back", "uuid": "h1"}));
        app.record("w1", json!({"type": "awak_user", "text": "go on", "uuid": "m1", "held": false}));
        handle(&app, "w1", json!({"type": "user", "isReplay": true, "uuid": "m1", "message": {"role": "user", "content": "go on"}}));
        let left: Vec<String> = undelivered(&app, "w1").into_iter().map(|(u, _, _)| u).collect();
        assert_eq!(left, ["h1"]);
        app.record("w1", json!({"type": "awak_unqueued", "uuid": "h1"}));
        // Given during a step, never echoed: read once a later step ended,
        // counted so at the turn's end; one given after the last step waits.
        app.record("w1", json!({"type": "awak_user", "text": "[from awak] memory changed", "uuid": "mid", "held": false}));
        app.record("w1", json!({"type": "user", "parent_tool_use_id": "sub", "message": {"content": [{"type": "tool_result", "content": "sub-agent step"}]}}));
        assert!(read_in_turn(&app, "w1").is_empty(), "a sub-agent's step is not Claude's");
        app.record("w1", json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "ok"}]}}));
        app.record("w1", json!({"type": "awak_user", "text": "after the last step", "uuid": "late", "held": false}));
        assert_eq!(read_in_turn(&app, "w1"), ["mid"]);
        app.record("w1", json!({"type": "awak_unqueued", "uuid": "late"}));
        app.record("w1", json!({"type": "awak_taken", "uuid": "mid"}));
        // A forked command starting (/code-review): the message that asked
        // for it is read, though Claude says so only when the fork is done.
        app.record("w1", json!({"type": "awak_user", "text": "/code-review https://github.com/x/y/pull/9", "uuid": "cr"}));
        handle(&app, "w1", json!({"type": "system", "subtype": "task_started", "task_id": "f1", "description": "/code-review", "task_type": "local_agent"}));
        assert!(undelivered(&app, "w1").iter().all(|(u, _, _)| u != "cr"), "read when its fork starts");
        // A new turn starts (Claude carries on by itself): the old problem goes.
        app.update("w1", |w| w.problem = Some("Claude exited with an error (exit code 1)".into()));
        handle(&app, "w1", json!({"type": "system", "subtype": "init", "session_id": "s1"}));
        assert_eq!(app.get("w1").unwrap().problem, None);
        // An error result without a message says so too.
        app.update("w1", |w| w.problem = None);
        handle(&app, "w1", json!({"type": "result", "subtype": "error_during_execution", "result": "", "is_error": true}));
        assert_eq!(app.get("w1").unwrap().problem.as_deref(), Some("Claude stopped with an error"));
        // A good turn after it: no problem left once a message is sent.
        app.update("w1", |w| w.problem = None);
        handle(&app, "w1", json!({"type": "result", "result": "Fixed.", "is_error": false}));
        assert_eq!(app.get("w1").unwrap().status, Status::Idle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While Claude is on a turn, messages wait in awak: one can be taken
    /// back to edit, or sent now (the current step is cut short); each goes
    /// to Claude when a turn ends.
    #[test]
    fn queued_messages_wait_and_can_be_edited_or_sent_now() {
        let dir = crate::test_dir().join(format!("awak-queue-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "chat".into(), cwd: "/tmp".into(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Idle, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: false, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: false, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        let w = app.get("w1").unwrap();
        // What Claude gets, as its stream-json lines.
        let to_claude = |rx: &mut mpsc::UnboundedReceiver<Input>| -> Vec<String> {
            std::iter::from_fn(|| rx.try_recv().ok()).map(|l| {
                let v: Value = crate::agent::claude_line(&l);
                v["message"]["content"].as_str().map(str::to_string).unwrap_or_else(|| v["request"]["subtype"].as_str().unwrap_or("?").to_string())
            }).collect()
        };

        send(&app, &w, "first", None).unwrap();
        send(&app, &w, "second", None).unwrap();
        send(&app, &w, "third", None).unwrap();
        assert_eq!(to_claude(&mut rx), ["first"], "the others wait for the turn");

        // ↑: the last one back, to edit; Claude never gets it.
        assert_eq!(unqueue(&app, "w1", None).as_deref(), Some("third"));
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert!(log.contains("awak_unqueued"));
        send(&app, &w, "third, edited", None).unwrap();

        // Send now: to Claude at once, nothing stopped (an interrupt would
        // stop its background work too); not twice.
        let edited = log_uuid(&app, "third, edited");
        assert!(send_now(&app, "w1", &edited));
        assert_eq!(to_claude(&mut rx), ["third, edited"], "no interrupt");
        assert!(!send_now(&app, "w1", &edited), "Claude has it already");
        handle(&app, "w1", json!({"type": "result", "result": "ok", "is_error": false}));
        assert_eq!(to_claude(&mut rx), ["second"]);
        assert_eq!(app.get("w1").unwrap().status, Status::Working, "on the next message");
        handle(&app, "w1", json!({"type": "result", "result": "ok", "is_error": false}));
        assert!(to_claude(&mut rx).is_empty());
        assert_eq!(unqueue(&app, "w1", None), None, "nothing waits");
        send(&app, &w, "fourth", None).unwrap();
        assert_eq!(to_claude(&mut rx), ["fourth"], "idle: straight to Claude");

        // One of Claude's steps starts: what waits goes to Claude, read when
        // the step ends; during the step new messages go at once.
        send(&app, &w, "fifth", None).unwrap();
        assert!(to_claude(&mut rx).is_empty(), "Claude is writing: it waits");
        handle(&app, "w1", json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "sleep 4"}}]}}));
        assert_eq!(to_claude(&mut rx), ["fifth"]);
        send(&app, &w, "sixth", None).unwrap();
        assert_eq!(to_claude(&mut rx), ["sixth"], "during a step: at once");
        assert_eq!(unqueue(&app, "w1", None), None, "with Claude: not editable");
        // A sub-agent's step is not Claude's: still waits.
        handle(&app, "w1", json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}}));
        handle(&app, "w1", json!({"type": "assistant", "parent_tool_use_id": "agent1", "message": {"content": [{"type": "tool_use", "id": "t2", "name": "Bash", "input": {}}]}}));
        send(&app, &w, "seventh", None).unwrap();
        assert!(to_claude(&mut rx).is_empty());
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert!(log.contains("\"type\":\"awak_sent\""));

        // Claude was started again: its queue is empty, but the log has a
        // message waiting. Send now and Edit still work, from the log.
        app.procs.lock().unwrap().get_mut("w1").unwrap().held.clear();
        let _ = to_claude(&mut rx);
        app.record("w1", json!({"type": "awak_user", "text": "fix first in lower env", "uuid": "lost-1", "held": true}));
        assert!(send_now(&app, "w1", "lost-1"), "not with Claude: it goes now");
        assert_eq!(to_claude(&mut rx), ["fix first in lower env"]);
        assert!(!send_now(&app, "w1", "lost-1"), "now Claude has it");
        app.record("w1", json!({"type": "awak_user", "text": "edit me", "uuid": "lost-2", "held": true}));
        assert_eq!(unqueue(&app, "w1", Some("lost-2")).as_deref(), Some("edit me"));
        // Given to a Claude that stopped since: the new one gets it.
        app.record("w1", json!({"type": "awak_user", "text": "to the old Claude", "uuid": "old-1", "held": false}));
        assert!(!send_now(&app, "w1", "old-1"), "with Claude");
        app.record("w1", json!({"type": "awak_exit", "ok": true}));
        // (This fake Claude never says what it read, so the others since its
        // last answer go again too.)
        assert!(redeliver(&app, "w1") >= 1, "the Claude running now gets it");
        assert!(to_claude(&mut rx).contains(&"to the old Claude".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A message Claude never read (awak closed or crashed while it
    /// waited) is sent again when awak starts; while Claude is not running,
    /// it can still be taken back to edit. A stop awak asked for is no error.
    #[tokio::test(flavor = "multi_thread")]
    async fn unread_messages_survive_a_restart() {
        let dir = crate::test_dir().join(format!("awak-redeliver-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        // A Claude that says when it takes a message, then answers it.
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\n\
            echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"fake\"}'\n\
            while IFS= read -r line; do u=$(printf '%s' \"$line\" | sed -n 's/.*\"uuid\":\"\\([^\"]*\\)\".*/\\1/p'); \
            [ -n \"$u\" ] && echo '{\"type\":\"user\",\"isReplay\":true,\"uuid\":\"'$u'\"}'; \
            echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Got it.\",\"is_error\":false}'; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "chat".into(), cwd: dir.display().to_string(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Stopped, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: false, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        // Before the crash: one read, two not.
        for v in [json!({"type": "awak_user", "text": "read", "uuid": "a"}), json!({"type": "awak_taken", "uuid": "a"}),
                  json!({"type": "awak_user", "text": "update the jira table", "uuid": "b"}), json!({"type": "awak_user", "text": "drop this one", "uuid": "c"})] {
            app.record("w1", v);
        }
        assert_eq!(undelivered(&app, "w1").iter().map(|(_, t, _)| t.as_str()).collect::<Vec<_>>(), ["update the jira table", "drop this one"]);
        assert_eq!(unqueue(&app, "w1", Some("c")).as_deref(), Some("drop this one"), "editable while Claude is not running");

        redeliver_all(app.clone()).await;
        for _ in 0..100 {
            if undelivered(&app, "w1").is_empty() && app.get("w1").unwrap().status == Status::Idle {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(undelivered(&app, "w1").is_empty(), "Claude read it");
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert_eq!(log.matches("\"text\":\"update the jira table\"").count(), 2, "sent again once");
        assert!(!log.contains("\"text\":\"drop this one\",\"from\""), "the edited one is not sent");
        assert!(log.contains("Sent again: 1 message"));

        // Stop (or Send now): Claude's error result is a stop.
        interrupt(&app, "w1");
        handle(&app, "w1", json!({"type": "result", "subtype": "error_during_execution", "result": "", "is_error": true}));
        let w = app.get("w1").unwrap();
        assert_eq!((w.status, w.problem), (Status::Idle, None));
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An account that hits its usage limit: the chat moves to the account
    /// with the most plan left and carries on there, by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn limit_moves_to_the_freshest_account() {
        let dir = crate::test_dir().join(format!("awak-autoswitch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        // A Claude whose default account is at its limit; another carries on.
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\n\
            while IFS= read -r line; do \
            if [ -z \"$CLAUDE_CONFIG_DIR\" ]; then \
              echo '{\"type\":\"assistant\",\"error\":\"rate_limit\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"You have hit your 5-hour limit\"}]}}'; \
              echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"You have hit your 5-hour limit\",\"is_error\":false}'; \
            else echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Carried on.\",\"is_error\":false}'; fi; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("work"), acct("home")], ..Default::default() });
        // "home" has used more of its window than "work".
        let later = chrono::Utc::now().timestamp() + 3600;
        app.set_usage(Some("home"), crate::app::Usage { five_hour: Some((0.6, later)), seven_day: None, ..Default::default() });
        app.set_usage(Some("work"), crate::app::Usage { five_hour: Some((0.2, later)), seven_day: None, ..Default::default() });
        assert_eq!(app.fresh_account_for("default", &[]).as_deref(), Some("work"));
        // A chat that works in Slack: the account where Slack is connected,
        // though it has less room; not yet seen counts over missing.
        let servers = |slack: &str| serde_json::json!([{"name": "claude.ai Slack", "status": slack}, {"name": "claude.ai Gmail", "status": "needs-auth"}]);
        assert_eq!(app.slack_connector(), None, "not seen yet");
        app.note_connectors(Some("work"), &servers("needs-auth"));
        assert_eq!(app.slack_connector(), Some(false), "seen, not connected");
        assert_eq!(app.fresh_account_for("default", &["slack"]).as_deref(), Some("home"), "unknown beats missing");
        app.note_connectors(Some("home"), &servers("connected"));
        assert_eq!(app.has_connector("home", "slack"), Some(true));
        assert_eq!(app.fresh_account_for("default", &["slack"]).as_deref(), Some("home"));
        assert_eq!(app.fresh_account_for("default", &[]).as_deref(), Some("work"), "no needs: the most room");
        assert_eq!(app.resolve_account_for("auto", &["slack"]), "home");
        assert_eq!(app.slack_connector(), Some(true), "the Slack chip: connected on an account");
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("connectors.json")).unwrap()).unwrap();
        assert_eq!(saved["home"]["claude.ai Slack"], "connected", "kept across restarts");
        app.connectors.lock().unwrap().clear();
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "chat".into(), cwd: dir.display().to_string(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Stopped, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: false, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        send(&app, &app.get("w1").unwrap(), "Clean up the npm cache job", None).unwrap();
        for _ in 0..100 {
            if app.get("w1").unwrap().preview == "Carried on." {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let w = app.get("w1").unwrap();
        assert_eq!((w.account.as_deref(), w.preview.as_str()), (Some("work"), "Carried on."), "moved to the freshest account and carried on");
        assert_eq!(w.problem, None);
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert!(log.contains("moving to WORK"), "it says so");
        assert_eq!(app.fresh_account_for("work", &[]).as_deref(), Some("home"), "the limited one is left out");
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A limit and a move, with the every-minute check for paused chats
    /// falling at any moment of it, an old Claude slow to end, and a new one
    /// that first says an empty result (a shell the move cut off): told to
    /// carry on once, by one Claude.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_move_at_the_limit_carries_on_once() {
        let dir = crate::test_dir().join(format!("awak-once-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, format!("#!/bin/sh\ntrap 'sleep 1.5; exit 143' TERM\necho \"$$\" >> '{}'\n\
            while IFS= read -r line; do \
            u=$(printf '%s' \"$line\" | sed -n 's/.*\"uuid\":\"\\([^\"]*\\)\".*/\\1/p'); \
            if [ -z \"$CLAUDE_CONFIG_DIR\" ]; then \
              echo '{{\"type\":\"user\",\"isReplay\":true,\"uuid\":\"'$u'\"}}'; echo '{{\"type\":\"assistant\",\"error\":\"rate_limit\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"You have hit your 5-hour limit\"}}]}}}}'; \
              echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"You have hit your 5-hour limit\",\"is_error\":false}}'; \
            else echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"\",\"num_turns\":0,\"is_error\":false}}'; \
              sleep 1; echo '{{\"type\":\"user\",\"isReplay\":true,\"uuid\":\"'$u'\"}}'; \
              sleep 2; echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Carried on.\",\"num_turns\":3,\"is_error\":false}}'; fi; done\n", dir.join("starts").display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let work = crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: dir.join("cfg").display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![work], ..Default::default() });
        let now = chrono::Utc::now();
        app.insert(serde_json::from_value(json!({"id": "w1", "name": "job", "cwd": dir.display().to_string(), "kind": "chat", "oneshot": true,
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap());
        // Earlier messages it said it took, as Claude Code does.
        app.record("w1", json!({"type": "awak_user", "text": "before", "uuid": "a"}));
        app.record("w1", json!({"type": "awak_taken", "uuid": "a"}));
        send(&app, &app.get("w1").unwrap(), "Do the job", None).unwrap();
        for _ in 0..80 {
            crate::ops::resume_after_limit(&app).await;
            assert!(app.living.lock().unwrap().get("w1").is_none_or(|l| l.len() <= 2), "the old one ending, and the new one");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let ev = app.events("w1", 200);
        let told = ev.iter().filter(|e| e["type"] == "awak_user" && e["from"] == "awak").count();
        assert_eq!(told, 1, "told once: {ev:?}");
        assert_eq!(ev.iter().filter(|e| e["result"] == "Carried on.").count(), 1, "{ev:?}");
        assert_eq!(ev.iter().filter(|e| e["type"] == "awak_exit").count(), 1, "one end: the job's own: {ev:?}");
        assert_eq!(std::fs::read_to_string(dir.join("starts")).unwrap().lines().count(), 2, "one Claude on each account");
        assert!(!app.get("w1").unwrap().limit_paused);
        // Each message and reply says which account.
        let on: Vec<&str> = ev.iter().filter(|e| e["type"] == "result" || e["type"] == "awak_user").filter_map(|e| e["account"].as_str()).collect();
        assert_eq!(on, ["Default", "Default", "Default", "Work", "Work"], "{ev:?}");
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Claude awak lost sight of, still at work, ends when the chat's next
    /// one starts, and what it says meanwhile is not the chat's.
    #[tokio::test(flavor = "multi_thread")]
    async fn never_two_claudes_in_one_chat() {
        let dir = crate::test_dir().join(format!("awak-two-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\nread -r line\nsleep 60\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        app.insert(serde_json::from_value(json!({"id": "w1", "name": "job", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap());
        send(&app, &app.get("w1").unwrap(), "one", None).unwrap();
        let first = app.procs.lock().unwrap().get("w1").and_then(|p| p.pid).unwrap();
        // Lost: its entry gone, the process not.
        let lost = app.procs.lock().unwrap().remove("w1");
        send(&app, &app.get("w1").unwrap(), "two", None).unwrap();
        let second = app.procs.lock().unwrap().get("w1").and_then(|p| p.pid).unwrap();
        assert_ne!(first, second);
        for _ in 0..50 {
            if app.living.lock().unwrap()["w1"] == [second] {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(app.living.lock().unwrap()["w1"], [second], "only the new one is left");
        assert_eq!(app.procs.lock().unwrap().get("w1").and_then(|p| p.pid), Some(second), "and is the chat's");
        drop(lost);
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Claude cannot find the conversation it is to resume (after a move,
    /// say): awak puts it back from the account that has it and carries on;
    /// when none has it, a new conversation starts. No loop either way.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_conversation_is_recovered() {
        let dir = crate::test_dir().join(format!("awak-lost-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj = dir.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\n\
            sid=''; prev=''; for a in \"$@\"; do [ \"$prev\" = --resume ] && sid=\"$a\"; prev=\"$a\"; done\n\
            slug=$(pwd -P | sed 's/[^a-zA-Z0-9]/-/g')\n\
            while IFS= read -r line; do\n\
              sleep 0.2\n\
              if [ -n \"$sid\" ] && [ ! -f \"$CLAUDE_CONFIG_DIR/projects/$slug/$sid.jsonl\" ]; then\n\
                echo \"No conversation found with session ID: $sid\" >&2; echo '{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"num_turns\":0}'; exit 1\n\
              fi\n\
              echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Carried on.\",\"is_error\":false}'\n\
            done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let cfg = |id: &str| dir.join(format!("cfg-{id}"));
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: cfg(id).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("work"), acct("home")], ..Default::default() });
        // The conversation is only on "home", under another folder name.
        std::fs::create_dir_all(cfg("home").join("projects/-somewhere-else")).unwrap();
        std::fs::write(cfg("home").join("projects/-somewhere-else/s1.jsonl"), "{}\n").unwrap();
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "chat", "cwd": proj.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "account": "work", "session_id": "s1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let wait_for = |want: &'static str| {
            let app = app.clone();
            async move {
                for _ in 0..200 {
                    if app.get("w1").unwrap().preview == want {
                        return true;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                false
            }
        };
        send(&app, &app.get("w1").unwrap(), "continue", None).unwrap();
        let ok = wait_for("Carried on.").await;
        assert!(ok, "carried on after putting the conversation back: {}", std::fs::read_to_string(app.log_path("w1")).unwrap_or_default());
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert!(log.contains("put it back from HOME"), "it says so");
        assert_eq!(app.get("w1").unwrap().session_id.as_deref(), Some("s1"), "the same conversation");
        stop(&app, "w1");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        // A conversation no account has: a new one, said plainly.
        app.update("w1", |w| {
            w.session_id = Some("gone".into());
            w.preview.clear();
        });
        send(&app, &app.get("w1").unwrap(), "continue again", None).unwrap();
        assert!(wait_for("Carried on.").await, "carried on in a new conversation");
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert!(log.contains("was not found on WORK (") && log.contains("or any other account"), "says where it looked");
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An account's cap (Settings): past it, it is not picked, and a chat on
    /// it moves to the one with the most room when its turn ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_capped_account_hands_over() {
        let dir = crate::test_dir().join(format!("awak-cap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        // Not at once: a reply before send() has marked the chat as working
        // (no real one is that fast) makes the move find it busy.
        std::fs::write(&fake, "#!/bin/sh\nwhile IFS= read -r line; do sleep 0.2; echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Done.\",\"is_error\":false}'; done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        // "jobs" is kept for scheduled work: capped at 70%.
        let caps = [("work".to_string(), 90u8), ("jobs".to_string(), 70u8)].into_iter().collect();
        app.save_settings(crate::app::Settings { accounts: vec![acct("work"), acct("jobs")], account_caps: caps, ..Default::default() });
        let later = chrono::Utc::now().timestamp() + 3600;
        let usage = |p: f64| crate::app::Usage { five_hour: Some((p, later)), seven_day: None, ..Default::default() };
        app.set_usage(Some("default"), usage(0.5));
        app.set_usage(Some("work"), usage(0.92));
        app.set_usage(Some("jobs"), usage(0.65));
        assert!(app.at_cap("work") && !app.at_cap("jobs") && !app.at_cap("default"));
        // New work asked for on an account at its cap starts where there is room.
        let mut st = app.settings();
        st.auto_switch_account = true;
        app.save_settings(st);
        assert_ne!(app.account_for_new("work", &[]), "work", "work is at its cap");
        assert_eq!(app.account_for_new("jobs", &[]), "jobs", "jobs has room");
        assert_eq!(app.resolve_account("work"), "work", "a move by hand goes where asked");
        // Room: default 0.50, jobs 0.05, work none.
        assert_eq!(app.resolve_account("auto"), "default");
        assert_eq!(app.fresh_account_for("work", &[]).as_deref(), Some("default"));
        // In the order set: the first with plan left, however little.
        let before = app.settings();
        app.save_settings(crate::app::Settings { accounts_in_order: true, account_order: vec!["work".into(), "jobs".into(), "default".into()], ..before.clone() });
        assert_eq!(app.resolve_account("auto"), "jobs", "work is past its cap, jobs is next");
        assert_eq!(app.fresh_account_for("work", &[]).as_deref(), Some("jobs"));
        assert_eq!(app.fresh_account_for("jobs", &[]).as_deref(), Some("default"));
        app.set_usage(Some("work"), usage(0.89));
        assert_eq!(app.resolve_account("auto"), "work", "first in the order, 1% left under its cap");
        app.mark_limited("work");
        assert_eq!(app.resolve_account("auto"), "jobs", "not one at its limit");
        app.limited.lock().unwrap().clear();
        app.set_usage(Some("work"), usage(0.92));
        app.save_settings(before);
        app.set_usage(Some("jobs"), usage(0.71));
        app.set_usage(Some("default"), usage(0.98));
        assert_eq!(app.fresh_account_for("work", &[]), None, "every other one is past its cap or nearly used up");
        assert!(app.why_none_fresh("work").contains("JOBS is at its cap in its 5-hour window (71% of 70%)") && app.why_none_fresh("work").contains("is nearly used up (98%)"), "{}", app.why_none_fresh("work"));
        app.set_usage(Some("default"), usage(0.5));
        // A fresh 5-hour window does not hide a used-up week: the cap counts both.
        let week_out = crate::app::Usage { five_hour: Some((0.0, later)), seven_day: Some((1.0, later + 86_400)), ..Default::default() };
        app.set_usage(Some("jobs"), week_out.clone());
        assert!(app.at_cap("jobs"), "jobs used its week");
        assert_eq!(app.resolve_account("auto"), "default", "not jobs, with its empty 5-hour window");
        assert_eq!(app.account_for_new("jobs", &[]), "default");
        assert!(app.why_none_fresh("work").contains("JOBS has used its week"), "{}", app.why_none_fresh("work"));
        assert_eq!(app.cap_window("jobs"), "its week (100% of 70%)");
        // Caps apart: jobs may use all of its 5 hours but only 50% of its week.
        let mut st = app.settings();
        st.account_week_caps = Some([("jobs".to_string(), 50u8)].into_iter().collect());
        app.save_settings(st);
        app.set_usage(Some("jobs"), crate::app::Usage { five_hour: Some((0.6, later)), seven_day: Some((0.4, later + 86_400)), ..Default::default() });
        assert!(!app.at_cap("jobs"), "60% of 70% of 5 hours, 40% of 50% of the week");
        app.set_usage(Some("jobs"), crate::app::Usage { five_hour: Some((0.1, later)), seven_day: Some((0.55, later + 86_400)), ..Default::default() });
        assert!(app.at_cap("jobs") && app.cap_window("jobs") == "its week (55% of 50%)", "{}", app.cap_window("jobs"));
        let mut st = app.settings();
        st.account_week_caps = None;
        app.save_settings(st);
        app.set_usage(Some("jobs"), week_out);
        // Its limit lasts until the week resets, not the 5-hour window.
        app.mark_limited("jobs");
        assert_eq!(app.limited.lock().unwrap().remove("jobs"), Some(later + 86_400));
        app.set_usage(Some("jobs"), usage(0.71));

        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "chat", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "account": "work", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "hello", None).unwrap();
        // Under a full, parallel test run the switch can take a while.
        for _ in 0..300 {
            if app.get("w1").unwrap().account.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let w = app.get("w1").unwrap();
        let log = std::fs::read_to_string(app.log_path("w1")).unwrap();
        assert_eq!(w.account, None, "moved to Default: {log}");
        assert!(log.contains("WORK reached the cap set for it in its 5-hour window (92% of 90%): switching this chat to Default"), "{log}");
        assert_eq!(w.moving_to, None);
        stop(&app, "w1");
        // An idle chat on an account that just went past its cap moves at
        // once, not at its next message.
        let w2: Workspace = serde_json::from_value(json!({"id": "w2", "name": "idle", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "account": "work", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w2);
        cap_check(&app, "work");
        assert_eq!(app.get("w2").unwrap().account, None, "moved off WORK while idle");
        // A stopped or archived one waits for its next message.
        for (id, status, archived) in [("w4", "stopped", false), ("w5", "idle", true)] {
            let w: Workspace = serde_json::from_value(json!({"id": id, "name": id, "cwd": dir.display().to_string(), "kind": "chat", "archived": archived,
                "permission_mode": "default", "status": status, "account": "work", "created_at": now, "updated_at": now})).unwrap();
            app.insert(w);
        }
        cap_check(&app, "work");
        for id in ["w4", "w5"] {
            assert_eq!(app.get(id).unwrap().account.as_deref(), Some("work"), "{id} stays until a message comes");
        }
        // Nowhere to go: it says why, once.
        let w3: Workspace = serde_json::from_value(json!({"id": "w3", "name": "stuck", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "account": "work", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w3);
        app.set_usage(Some("default"), usage(0.98));
        cap_check(&app, "work");
        cap_check(&app, "work");
        let log = std::fs::read_to_string(app.log_path("w3")).unwrap_or_default();
        assert_eq!(app.get("w3").unwrap().account.as_deref(), Some("work"));
        assert_eq!(log.matches("no other account can take this chat").count(), 1, "{log}");
        assert!(log.contains("JOBS is at its cap") && log.contains("nearly used up"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A turn cut off by a lost connection stays cut off when its Claude
    /// then exits, so it is carried on once the connection is back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_cut_off_turn_stays_cut_off_when_claude_exits() {
        let dir = crate::test_dir().join(format!("awak-cutoff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\nread -r line\nsleep 0.2\necho '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"API Error: Can\\u0027t reach the API server (ENOTFOUND)\"}]}}'\necho '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"API Error: Can\\u0027t reach the API server (ENOTFOUND)\",\"is_error\":false}'\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "chat", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "carry on", None).unwrap();
        for _ in 0..100 {
            if !running(&app, "w1") && app.get("w1").unwrap().status != Status::Working {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Error, "{:?}", w.problem);
        assert!(w.problem.as_deref().is_some_and(passing), "{:?}", w.problem);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat with Claude in Chrome starts Claude with it, and says which
    /// MCP servers it could not use (Slack signed out, no Chrome) so the
    /// user can connect them.
    #[tokio::test(flavor = "multi_thread")]
    async fn servers_it_cannot_use_are_named() {
        let dir = crate::test_dir().join(format!("awak-mcp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$*\" > {}/args\n\
            while IFS= read -r line; do\n\
              sleep 0.2\n\
              echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"mcp_servers\":[{{\"name\":\"plugin:slack:slack\",\"status\":\"needs-auth\"}},{{\"name\":\"github\",\"status\":\"connected\"}},{{\"name\":\"claude.ai Gmail\",\"status\":\"needs-auth\"}}]}}'\n\
              echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Done.\",\"is_error\":false}}'\n\
            done\n", dir.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "review api#7", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "chrome": true, "effort": "high", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "post the verdict to the Slack thread", None).unwrap();
        for _ in 0..100 {
            if app.get("w1").unwrap().preview == "Done." {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(std::fs::read_to_string(dir.join("args")).unwrap().contains("--chrome"), "started with Claude in Chrome");
        assert!(std::fs::read_to_string(dir.join("args")).unwrap().contains("--effort high"), "started with its effort");
        let w = app.get("w1").unwrap();
        assert_eq!(w.mcp_issues, [("plugin:slack:slack".to_string(), "needs-auth".to_string()), ("claude-in-chrome".to_string(), "missing".to_string())], "Slack (named in the chat) and Chrome, not Gmail");
        assert!(crate::app::mcp_guidance("claude.ai Slack", "needs-auth", "gdn").1.contains("connector settings"));
        assert_eq!(crate::app::mcp_name("plugin:slack:slack"), "Slack");
        assert_eq!(crate::app::mcp_name("claude-in-chrome"), "Claude in Chrome");
        assert!(crate::app::mcp_guidance("Slack", "needs-auth", "gdn").1.contains("/mcp"));
        stop(&app, "w1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// From Remote Control (a terminal workspace) back to chat mode: the same
    /// conversation, Remote Control off.
    #[test]
    fn back_to_chat_mode() {
        let dir = crate::test_dir().join(format!("awak-tochat-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "ai agent fix", "cwd": "/tmp", "kind": "terminal",
            "permission_mode": "default", "status": "idle", "session_id": "s-77", "remote_control": true,
            "remote_url": "https://claude.ai/code/x", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        crate::ops::to_chat(&app, "w1").unwrap();
        let w = app.get("w1").unwrap();
        assert_eq!((w.kind, w.session_id.as_deref(), w.remote_control, w.remote_url.is_none()), (Kind::Chat, Some("s-77"), false, true));
        assert!(crate::ops::to_chat(&app, "w1").is_err(), "a chat already");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `awak wait`: a turn that ends waiting for a message (a build a plugin
    /// reports) is not done; Stop ends the wait, and then it is.
    #[test]
    fn waiting_for_a_message_is_not_done() {
        let dir = crate::test_dir().join(format!("awak-wait-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "gcp", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "job": "j1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let mut bus = app.tx.subscribe();
        let dones = |bus: &mut tokio::sync::broadcast::Receiver<crate::app::Out>| {
            let mut n = 0;
            while let Ok(o) = bus.try_recv() {
                if matches!(o, crate::app::Out::Done { .. }) {
                    n += 1;
                }
            }
            n
        };
        app.update("w1", |w| w.waiting_for = Some("PR-423 build #15".into()));
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "I'm waiting for the result of PR-423 #15.", "is_error": false}));
        handle(&app, "w1", json!({"type": "system", "subtype": "task_summary", "detail": ""}));
        assert_eq!(dones(&mut bus), 0, "waiting: not done");
        let w = app.get("w1").unwrap();
        assert_eq!((w.status, w.activity.as_str()), (Status::Working, "Waiting for PR-423 build #15"));
        crate::ops::interrupt(&app, "w1");
        assert_eq!(dones(&mut bus), 1, "Stop ends the wait: done");
        assert_eq!(app.get("w1").unwrap().waiting_for, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An old Claude that ends after a new one took over the chat (an
    /// account move) leaves the new one alone: no error, nothing removed,
    /// and a note that it ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_replaced_claude_ending_leaves_the_new_one() {
        let dir = crate::test_dir().join(format!("awak-replaced-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Ends on a SIGTERM (exit code 143) once its stdin closes.
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\ncat >/dev/null\nsleep 0.3\nkill -TERM $$\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "jobs", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w.clone());
        // A script just written can be "busy" while other tests start
        // processes (ETXTBSY): a few tries.
        let mut started = ensure(&app, &w);
        for _ in 0..10 {
            if started.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            started = ensure(&app, &w);
        }
        started.unwrap();
        // A new Claude takes over (its entry replaces the old one, whose
        // stdin then closes, so it ends).
        let (tx, _rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: Some(4_000_000), started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        assert_eq!(app.procs.lock().unwrap().get("w1").and_then(|p| p.pid), Some(4_000_000), "the new Claude is still the chat's");
        let ev = app.events("w1", 50);
        assert!(!ev.iter().any(|e| e["type"] == "awak_exit"), "the old one's end is not the chat's");
        assert!(ev.iter().any(|e| e["type"] == "awak_note" && e["text"].as_str().is_some_and(|t| t.contains("newer one had taken over"))), "but it is noted: {ev:?}");
        assert_ne!(app.get("w1").unwrap().status, Status::Error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fake Claude that notes each start (chat id and pid) and answers
    /// each message.
    fn counting_claude(dir: &std::path::Path) -> std::path::PathBuf {
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$AWAK_WORKSPACE $$\" >> '{}'\nwhile IFS= read -r line; do\n  echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}'\ndone\n", dir.join("starts").display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        fake
    }

    /// Messages sent to a stopped chat at the same moment (after a restart:
    /// its unread messages, a job's carry-on, a review's check) start one
    /// Claude, not one each on the same conversation.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn messages_at_once_start_one_claude() {
        let dir = crate::test_dir().join(format!("awak-one-start-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = counting_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let ids: Vec<String> = (0..8).map(|i| format!("r{i}")).collect();
        for id in &ids {
            let w: Workspace = serde_json::from_value(json!({"id": id, "name": id, "cwd": dir.display().to_string(), "kind": "chat",
                "permission_mode": "default", "status": "stopped", "session_id": "s1", "created_at": now, "updated_at": now})).unwrap();
            app.insert(w);
        }
        for id in &ids {
            let gate = std::sync::Arc::new(std::sync::Barrier::new(4));
            let senders: Vec<_> = (0..4)
                .map(|n| {
                    let (app, id, gate) = (app.clone(), id.clone(), gate.clone());
                    tokio::task::spawn_blocking(move || {
                        let w = app.get(&id).unwrap();
                        gate.wait();
                        send(&app, &w, &format!("message {n}"), Some("test")).unwrap();
                    })
                })
                .collect();
            for s in senders {
                s.await.unwrap();
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        let starts = std::fs::read_to_string(dir.join("starts")).unwrap_or_default();
        for id in &ids {
            assert_eq!(starts.lines().filter(|l| l.split(' ').next() == Some(id.as_str())).count(), 1, "{id}: {starts}");
            stop(&app, id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Claude that ends while something it started keeps its output open
    /// (a background shell) still has its end noted, and the chat stops.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_end_is_noted_with_the_output_held_open() {
        let dir = crate::test_dir().join(format!("awak-held-out-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\nsleep 30 &\nread -r line\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}'\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "chat", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "go", None).unwrap();
        let mut noted = false;
        for _ in 0..100 {
            noted = app.events("w1", 50).iter().any(|e| e["type"] == "awak_exit");
            if noted {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(noted, "its end is noted: {:?}", app.events("w1", 50));
        assert!(!running(&app, "w1"));
        assert_eq!(app.get("w1").unwrap().status, Status::Stopped);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An awak that died without ending its chats (a crash, a kill, Cmd+Q
    /// past end_all) left their agents running, with what they started:
    /// the next start ends both. A process that only has a noted pid (used
    /// again by something else) is left alone.
    #[tokio::test(flavor = "multi_thread")]
    async fn agents_an_earlier_awak_left_are_ended_at_start() {
        let dir = crate::test_dir().join(format!("awak-sweep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Ignores TERM, and starts a child in a group of its own (as Claude's
        // shells are): only a KILL of each ends them.
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, format!("#!/bin/bash\ntrap '' TERM\nset -m\nsleep 300 &\necho $! > '{}'\nset +m\nwhile IFS= read -r line; do :; done\nwait\n", dir.join("child").display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let data = dir.join("data");
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "job", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "go", None).unwrap();
        let child = dir.join("child");
        for _ in 0..50 {
            if child.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let claude = app.procs.lock().unwrap().get("w1").and_then(|p| p.pid).unwrap();
        let sleeper: u32 = std::fs::read_to_string(&child).unwrap().trim().parse().unwrap();
        // awak "dies": the chat's entry goes without a stop (its input stays
        // open, as when the process is gone and nothing closes it).
        let entry = app.procs.lock().unwrap().remove("w1").unwrap();
        std::mem::forget(entry);
        // An unrelated process with a noted pid: its start and command differ.
        let mut other = std::process::Command::new("sleep").arg("301").spawn().unwrap();
        change_pids(&data, |m| {
            m.insert("w2".into(), json!({"pid": other.id(), "mark": "Mon Jan  1 00:00:00 2026 /bin/sh fake-claude -p"}));
        });
        let alive = |pid: u32| unsafe { libc::kill(pid as i32, 0) } == 0 && !fingerprint(pid).is_empty();
        assert!(alive(claude) && alive(sleeper));
        // The next awak on the same data folder.
        let next = std::sync::Arc::new(crate::app::App::load(data.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        assert_eq!(sweep(&next), 1);
        // Reaped by now (this test is their parent): gone, or a zombie.
        let gone = |pid: u32| !alive(pid) || fingerprint(pid).contains("<defunct>") || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z "));
        assert!(gone(claude), "the agent ended: {}", fingerprint(claude));
        assert!(gone(sleeper), "what it started ended: {}", fingerprint(sleeper));
        assert!(other.try_wait().unwrap().is_none(), "the unrelated process runs on");
        let _ = other.kill();
        let _ = other.wait();
        assert!(!pids_path(&data).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Awak and the agent both killed: what the agent had running when last
    /// noted is ended at the next start; a reused pid is left alone.
    #[test]
    fn what_a_killed_agent_left_is_ended_at_start() {
        let dir = crate::test_dir().join(format!("awak-orphan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        use std::os::unix::process::CommandExt;
        let mut agent = std::process::Command::new("bash").args(["-c", "trap '' TERM; set -m; sleep 302 & wait"]).process_group(0).spawn().unwrap();
        let kids = (0..100)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                Some(started_by(&[agent.id()])).filter(|k| k.iter().any(|(_, m)| m.contains("sleep 302")))
            })
            .expect("its child");
        note_pid(&dir, "w1", agent.id());
        note_kids(&dir, "w1", agent.id(), &kids);
        let mut other = std::process::Command::new("sleep").arg("303").spawn().unwrap();
        change_pids(&dir, |m| {
            m["w1"]["kids"].as_array_mut().unwrap().push(json!([other.id(), "Mon Jan  1 00:00:00 2026 sleep 302"]));
        });
        agent.kill().unwrap();
        agent.wait().unwrap();
        assert_eq!(kids_left(&dir), kids, "its command runs on alone");
        assert_eq!(sweep(&app), 0, "no agent left");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(kids.iter().all(|(p, m)| fingerprint(*p) != *m), "ended");
        assert!(other.try_wait().unwrap().is_none(), "an unrelated process runs on");
        let _ = other.kill();
        let _ = other.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A usage limit with no account to move to: the chat is free again
    /// (its account menu works), not "working" with messages stuck.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_limit_with_nowhere_to_go_frees_the_chat() {
        let dir = crate::test_dir().join(format!("awak-limit-free-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "inbox", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut held = std::collections::VecDeque::new();
        held.push_back(("u1".to_string(), Input::User { uuid: None, text: String::new() }));
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held, account: None });
        handle(&app, "w1", json!({"type": "assistant", "error": "rate_limit", "message": {"content": [{"type": "text", "text": "You've hit your 5-hour limit"}]}}));
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "You've hit your 5-hour limit", "is_error": false}));
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Idle, "free: the account menu works");
        assert!(w.activity.starts_with(crate::ops::LIMIT_WAIT));
        let p = app.procs.lock().unwrap();
        let p = p.get("w1").unwrap();
        assert!(!p.busy && p.held.is_empty(), "nothing stuck behind it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A usage limit on a job's first turn with nowhere to move: no Done
    /// (the job is not failed or finished), it waits for room.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_at_the_limit_waits_not_fails() {
        let dir = crate::test_dir().join(format!("awak-job-limit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "haruka-grafana", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "job": "j1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let mut bus = app.tx.subscribe();
        let (tx, _rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        handle(&app, "w1", json!({"type": "assistant", "error": "rate_limit", "message": {"content": [{"type": "text", "text": "You've hit your 5-hour limit · resets 6pm"}]}}));
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "You've hit your 5-hour limit · resets 6pm", "is_error": true}));
        let mut done = 0;
        while let Ok(o) = bus.try_recv() {
            if matches!(o, crate::app::Out::Done { .. }) {
                done += 1;
            }
        }
        assert_eq!(done, 0, "not finished (a job would be failed)");
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Idle);
        assert!(w.activity.starts_with(crate::ops::LIMIT_WAIT));
        // A new chat on "auto" leaves out an account at its limit.
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.into(), config_dir: dir.join(id).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("work")], ..Default::default() });
        app.mark_limited("default");
        assert_eq!(app.resolve_account("auto"), "work");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A compaction before a move that hits the usage limit: the move goes
    /// on as it is, with no second switch from the limit and no error.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_limit_during_a_compaction_is_not_a_second_switch() {
        let dir = crate::test_dir().join(format!("awak-compact-limit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "review", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let (tx, _rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: true, then_account: Some("home".into()), busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        handle(&app, "w1", json!({"type": "assistant", "error": "rate_limit", "message": {"content": [{"type": "text", "text": "Error during compaction: You've hit your 5-hour limit"}]}}));
        handle(&app, "w1", json!({"type": "result", "subtype": "error_during_execution", "result": "You've hit your 5-hour limit", "is_error": true}));
        let w = app.get("w1").unwrap();
        assert_eq!(w.problem, None, "its work was done: no error");
        assert!(!app.events("w1", 20).iter().any(|e| e["text"].as_str().is_some_and(|t| t.contains("wait for a reset") || t.contains("Usage limit"))), "no second switch from the limit");
        assert!(app.events("w1", 20).iter().any(|e| e["text"].as_str().is_some_and(|t| t.starts_with("Compacting failed") && t.contains("moves as it is"))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Messages sent while a compaction runs wait behind it, and go to
    /// Claude when it ends (they sat there until the next message before).
    #[test]
    fn queued_behind_a_compaction_goes_after_it() {
        // (handle() sends what waits after every result, a compaction's too.)
        let dir = crate::test_dir().join(format!("awak-compact-queue-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "jobs", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: true, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        let w = app.get("w1").unwrap();
        send(&app, &w, "any pending job on this topic?", None).unwrap();
        send(&app, &w, "continue", None).unwrap();
        assert!(rx.try_recv().is_err(), "held while compacting");
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "", "is_error": false}));
        let first: Value = crate::agent::claude_line(&rx.try_recv().expect("the first one goes when the compaction ends"));
        assert_eq!(first["message"]["content"], "any pending job on this topic?");
        let second = rx.try_recv();
        assert!(second.is_err(), "one at a time: the next when that turn ends: {second:?}");
        assert_eq!(app.get("w1").unwrap().status, Status::Working);
        // A compaction with nothing behind it: the chat is free again.
        app.procs.lock().unwrap().get_mut("w1").unwrap().held.clear();
        app.procs.lock().unwrap().get_mut("w1").unwrap().compacting = true;
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "", "is_error": false}));
        assert_eq!(app.get("w1").unwrap().status, Status::Idle);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `awak watch`: a turn that ends with a watch set is not done (a job
    /// stays in progress) and shows as watching; ending the watch ends it.
    #[test]
    fn watching_is_not_done() {
        let dir = crate::test_dir().join(format!("awak-watching-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "pr watch", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "job": "j1", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let mut bus = app.tx.subscribe();
        let dones = |bus: &mut tokio::sync::broadcast::Receiver<crate::app::Out>| {
            let mut n = 0;
            while let Ok(o) = bus.try_recv() {
                if matches!(o, crate::app::Out::Done { .. }) {
                    n += 1;
                }
            }
            n
        };
        crate::ops::watch(&app, "w1", 15, "re-check PR #370 and its thread", false).unwrap();
        handle(&app, "w1", json!({"type": "result", "subtype": "success", "result": "#370 is still blocked; watching.", "is_error": false}));
        assert_eq!(dones(&mut bus), 0, "watching: not done");
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Idle);
        assert!(w.watching.as_deref().is_some_and(|n| n.starts_with("next ")) && w.activity.starts_with("Watching · next "), "{:?}", w.activity);
        // A look moves the next time on: so does what the chat shows.
        let later = chrono::Utc::now() + chrono::Duration::hours(3);
        app.schedules.lock().unwrap().iter_mut().for_each(|s| s.next_run = Some(later));
        crate::ops::refresh_watching(&app, "w1");
        let shown = format!("next {}", later.with_timezone(&chrono::Local).format("%H:%M"));
        assert_eq!(app.get("w1").unwrap().watching.as_deref(), Some(shown.as_str()));
        crate::ops::watch(&app, "w1", 0, "", true).unwrap();
        assert_eq!(dones(&mut bus), 1, "the watch ended: done");
        assert_eq!(app.get("w1").unwrap().watching, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job's one-time session closed by awak when its job is done: however
    /// Claude exits then, it is no error.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_job_closing_is_no_error() {
        let dir = crate::test_dir().join(format!("awak-close-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\nwhile IFS= read -r line; do echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Done.\",\"is_error\":false}'; done\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "gcp", "cwd": dir.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "oneshot": true, "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        send(&app, &app.get("w1").unwrap(), "do the job", None).unwrap();
        for _ in 0..400 {
            if app.get("w1").unwrap().status == Status::Stopped && !running(&app, "w1") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let w = app.get("w1").unwrap();
        assert_eq!((w.status, w.problem.as_deref(), w.preview.as_str()), (Status::Stopped, None, "Done."), "{:?}", w.problem);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat over the compaction size is compacted between turns, never in
    /// the middle of one (Claude would drop a question waiting for its
    /// answer).
    #[test]
    fn no_compaction_mid_turn() {
        let dir = crate::test_dir().join(format!("awak-midcompact-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "gcp", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "waiting", "session_id": "s1", "context_tokens": 200000,
            "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let (tx, mut rx) = mpsc::unbounded_channel();
        // Mid-turn: a question waits for its answer (a tool step).
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: true, timers: Default::default(), held: Default::default(), account: None });
        let sent = |rx: &mut mpsc::UnboundedReceiver<Input>| {
            let mut v = vec![];
            while let Ok(m) = rx.try_recv() {
                let m: Value = crate::agent::claude_line(&m);
                v.push(m["message"]["content"].as_str().unwrap_or("").to_string());
            }
            v
        };
        send(&app, &app.get("w1").unwrap(), "232 approved", None).unwrap();
        assert_eq!(sent(&mut rx), ["232 approved"], "no /compact mid-turn");
        // Between turns: compacted first, then the message.
        if let Some(p) = app.procs.lock().unwrap().get_mut("w1") {
            p.busy = false;
            p.in_tool = false;
        }
        send(&app, &app.get("w1").unwrap(), "next", None).unwrap();
        assert_eq!(sent(&mut rx).first().map(String::as_str), Some("/compact"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A note for the middle of a turn goes only while a tool step runs
    /// (Claude reads it in the same turn); otherwise nothing is sent.
    #[test]
    fn a_note_goes_only_inside_a_step() {
        let dir = crate::test_dir().join(format!("awak-in-step-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "job", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "working", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w.clone());
        assert!(!send_in_step(&app, &w, "note"), "no Claude running");
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        assert!(!send_in_step(&app, &w, "note"), "writing its reply: it would become a turn of its own");
        assert!(rx.try_recv().is_err());
        app.procs.lock().unwrap().get_mut("w1").unwrap().in_tool = true;
        assert!(send_in_step(&app, &w, "note"));
        let out: Value = crate::agent::claude_line(&rx.try_recv().unwrap());
        assert_eq!(out["message"]["content"], "note");
        assert_eq!(app.events("w1", 10).iter().filter(|e| e["type"] == "awak_user").count(), 1);
        app.procs.lock().unwrap().get_mut("w1").unwrap().busy = false;
        assert!(!send_in_step(&app, &w, "note"), "between turns");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A question Claude waits on is answered by what you type.
    #[test]
    fn typing_answers_a_question() {
        let dir = crate::test_dir().join(format!("awak-typed-answer-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let ask = json!({"request_id": "r1", "tool_name": "AskUserQuestion", "input": {"questions": [{"question": "Which PR is approved?", "options": [{"label": "231"}, {"label": "232"}]}]}});
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "gcp", "cwd": "/tmp", "kind": "chat",
            "permission_mode": "default", "status": "waiting", "session_id": "s1", "pending": [ask],
            "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        let (tx, mut rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: true, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: true, timers: Default::default(), held: Default::default(), account: None });
        send(&app, &app.get("w1").unwrap(), "232 approved", None).unwrap();
        let out: Value = crate::agent::claude_line(&rx.try_recv().unwrap());
        assert_eq!(out["type"], "control_response");
        assert_eq!(out["response"]["response"]["updatedInput"]["answers"]["Which PR is approved?"], "232 approved");
        assert!(rx.try_recv().is_err(), "not also sent as a message");
        let w = app.get("w1").unwrap();
        assert!(w.pending.is_empty() && w.status == Status::Working);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn log_uuid(app: &Shared, text: &str) -> String {
        std::fs::read_to_string(app.log_path("w1")).unwrap().lines().rev()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|v| v["type"] == "awak_user" && v["text"] == text)
            .and_then(|v| v["uuid"].as_str().map(str::to_string)).unwrap()
    }

    #[test]
    fn background_tasks_keep_the_turn_open() {
        let dir = crate::test_dir().join(format!("awak-bg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        app.insert(Workspace {
            id: "w1".into(), name: "job".into(), cwd: "/tmp".into(), kind: Kind::Chat, model: None, effort: None,
            permission_mode: "default".into(), session_id: None, status: Status::Working, unread: 0,
            preview: String::new(), activity: String::new(), pending: vec![], branch: None,
            oneshot: true, persona: String::new(), crew: None, job: None, account: None, context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0, tokens_out: 0, tokens_cached: 0, tokens_cache_write: 0, api_usd: 0.0, last_model: String::new(), compacted_away: 0, saved_compact: 0, saved_compact_usd: 0.0, saved_model_usd: 0.0, search_calls: 0, grep_calls: 0,
            created_at: now, updated_at: now,
        });
        let (tx, _rx) = mpsc::unbounded_channel();
        app.procs.lock().unwrap().insert("w1".into(), ChatProc { stdin: tx, pid: None, started: true, background: 0, compacting: false, then_account: None, busy: false, interrupted: false, limit_hit: false, lost_session: false, tasks: Default::default(), in_tool: false, timers: Default::default(), held: Default::default(), account: None });
        let mut bus = app.tx.subscribe();
        let done = |bus: &mut tokio::sync::broadcast::Receiver<Out>| {
            let mut n = 0;
            while let Ok(m) = bus.try_recv() {
                if matches!(m, Out::Done { .. }) {
                    n += 1;
                }
            }
            n
        };

        assert!(is_grep("cd /tmp && grep -rn foo .") && is_grep("rg bar | head") && !is_grep("cargo build"));
        handle(&app, "w1", json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "1", "name": "mcp__awak__search", "input": {"query": "x"}},
            {"type": "tool_use", "id": "2", "name": "Bash", "input": {"command": "grep -rn x ."}}]}}));
        let w = app.get("w1").unwrap();
        assert_eq!((w.search_calls, w.grep_calls), (1, 1), "search and grep are counted");
        handle(&app, "w1", json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [{"task_id": "a"}]}));
        handle(&app, "w1", json!({"type": "result", "result": "Waiting on the research agent.", "is_error": false}));
        assert_eq!(done(&mut bus), 0, "an interim turn must not count as done");
        let w = app.get("w1").unwrap();
        assert_eq!(w.status, Status::Working);
        assert_eq!(w.activity, "Waiting for 1 background task");
        assert!(app.procs.lock().unwrap().contains_key("w1"), "the one-time session must stay open");

        handle(&app, "w1", json!({"type": "system", "subtype": "background_tasks_changed", "tasks": []}));
        // A background shell or monitor Claude's list does not name: its
        // start and end are enough. A forked command (/code-review) ends
        // within its turn, so it does not hold the turn open.
        handle(&app, "w1", json!({"type": "system", "subtype": "task_started", "task_id": "b1", "task_type": "local_bash", "description": "Wait for the build"}));
        handle(&app, "w1", json!({"type": "system", "subtype": "task_started", "task_id": "f9", "description": "/code-review"}));
        handle(&app, "w1", json!({"type": "result", "result": "Waiting for the build.", "is_error": false}));
        assert_eq!(done(&mut bus), 0, "a background shell still runs: not done");
        assert_eq!(app.get("w1").unwrap().status, Status::Working);
        handle(&app, "w1", json!({"type": "system", "subtype": "task_notification", "task_id": "b1", "status": "completed"}));
        handle(&app, "w1", json!({"type": "result", "result": "Here is the research.", "is_error": false,
            "usage": {"input_tokens": 10, "cache_creation_input_tokens": 90, "cache_read_input_tokens": 500, "output_tokens": 40}}));
        assert_eq!(done(&mut bus), 1, "the follow-up turn is the real end");
        assert_eq!(app.get("w1").unwrap().status, Status::Idle);
        assert!(!app.procs.lock().unwrap().contains_key("w1"), "now the one-time session closes");
        let w = app.get("w1").unwrap();
        assert_eq!((w.tokens_in, w.tokens_out, w.tokens_cached), (100, 40, 500), "tokens are summed from the report");
        // Priced per turn at API rates (no model reported: Claude Code's usual).
        assert_eq!(w.tokens_cache_write, 90);
        assert!((w.api_usd - crate::cost::turn_usd("", 10, 90, 500, 40)).abs() < 1e-12, "{}", w.api_usd);
        // A compaction from 150k to 30k: each later turn would have read
        // the 120k removed again (an estimate, at the cache read price).
        handle(&app, "w1", json!({"type": "system", "subtype": "compact_boundary", "compact_metadata": {"pre_tokens": 150_000, "post_tokens": 30_000}}));
        handle(&app, "w1", json!({"type": "result", "result": "ok", "is_error": false, "usage": {"input_tokens": 5, "output_tokens": 5}}));
        let w = app.get("w1").unwrap();
        assert_eq!((w.context_tokens, w.compacted_away, w.saved_compact), (30_000, 120_000, 120_000));
        assert!((w.saved_compact_usd - crate::cost::turn_usd("", 0, 0, 120_000, 0)).abs() < 1e-12);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn its_own_timer_ends_when_due_or_deleted() {
        let mut t = Timers::default();
        assert!(!t.active());
        t.note("ScheduleWakeup", &json!({"delaySeconds": 600, "prompt": "check CI"}));
        assert!(t.active(), "a wakeup in 10 minutes");
        t.note("ScheduleWakeup", &json!({"stop": true}));
        assert!(!t.active(), "the loop stopped");
        t.wake = Some(chrono::Utc::now() - chrono::Duration::minutes(5));
        assert!(!t.active(), "fired, and none set again");
        t.note("CronCreate", &json!({"cron": "*/5 * * * *"}));
        assert!(t.active());
        t.note("CronDelete", &json!({"id": "x"}));
        assert!(!t.active(), "deleted");
        t.note("Bash", &json!({"command": "sleep 600", "run_in_background": true}));
        assert!(!t.active(), "a background shell is a background task, not a timer");
    }


    #[test]
    fn a_passing_problem_is_told_from_one_that_stays() {
        assert!(passing("Can't reach the API server — check your internet or DNS (ENOTFOUND)"));
        assert!(passing("API Error: 529 Overloaded"));
        assert!(passing("Connection error."));
        assert!(passing("Your organization requires remote managed settings to load, but they could not be loaded. This is a network or server problem"));
        let id = format!("retry-{}", std::process::id());
        assert_eq!((retry_wait(&id), retry_wait(&id), retry_wait(&id), retry_wait(&id), retry_wait(&id), retry_wait(&id)), (30, 60, 120, 300, 600, 600));
        // After a sleep: an error line with no error kind is still a passing problem.
        let slept = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "API Error: Connection lost while your computer was asleep"}]}});
        let p = problem_of(&slept).unwrap();
        assert!(p.contains("asleep") && passing(&p), "{p}");
        assert!(problem_of(&json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "The API docs say: API Error: is a prefix"}]}})).is_none());
        assert!(!passing("You've hit your 5-hour limit · resets 8:10pm"));
        assert!(!passing("Not signed in: log in to this account again"));
    }

}
