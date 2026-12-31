//! Terminal workspaces: Claude's own TUI in awak's terminal host (crate::pty),
//! so it keeps running when awak quits. The window shows it with a terminal
//! widget running `awak pty attach`. Sessions that awak 0.3 started in tmux
//! (`tmux -L awak`, `awak-<id>`) are used through tmux until they end; new
//! ones always start in the host.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use crate::app::{Shared, Status, Workspace};

/// The PATH awak was given, the host's folder (awak's data folder) and the
/// awak binary that attaches to it.
static PATH: OnceLock<String> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();
static BIN: OnceLock<PathBuf> = OnceLock::new();

pub fn init(path: &str, data: &std::path::Path) {
    let _ = PATH.set(path.to_string());
    let _ = DIR.set(data.to_path_buf());
    let _ = BIN.set(std::env::current_exe().unwrap_or_else(|_| "awak".into()));
    legacy::init(data);
    // A host from an older awak hands its sessions to one of this version.
    let d = data.to_path_buf();
    std::thread::spawn(move || crate::pty::upgrade(&d));
}

/// The terminal host's folder: awak's data folder (in tests, one of theirs).
pub fn dir() -> PathBuf {
    DIR.get_or_init(|| {
        #[cfg(test)]
        return crate::test_dir().join(format!("awak-pty-{}", std::process::id()));
        #[cfg(not(test))]
        crate::data_dir()
    })
    .clone()
}

/// A request to the host, which is started if it does not run.
fn host(req: Value) -> anyhow::Result<Value> {
    crate::pty::call(&dir(), req)
}

/// A request to the host only if it runs (nothing to ask otherwise).
fn host_if_running(req: Value) -> Option<Value> {
    crate::pty::call_running(&dir(), req)
}

pub fn alive(id: &str) -> bool {
    host_if_running(json!({"op": "alive", "id": id})).is_some_and(|v| v["alive"] == true) || legacy::alive(id)
}

/// Presses named keys (tmux's names: Enter, Escape, Up, Down, C-c, …).
fn press(id: &str, keys: &[&str]) -> anyhow::Result<()> {
    if legacy::alive(id) {
        return legacy::keys(id, keys);
    }
    host(json!({"op": "write", "id": id, "keys": keys})).map(|_| ())
}

/// Types text as is.
fn type_text(id: &str, text: &str) -> anyhow::Result<()> {
    if legacy::alive(id) {
        return legacy::type_text(id, text);
    }
    host(json!({"op": "write", "id": id, "text": text})).map(|_| ())
}

/// Claude Code hooks that report status back to awak.
fn hook_settings(app: &Shared) -> String {
    let bin = app.bin.display().to_string();
    let h = |ev: &str| json!([{"hooks": [{"type": "command", "command": format!("'{bin}' hook {ev}"), "timeout": 10}]}]);
    let mut pre = h("tool");
    if let Some(g) = guard_hook(app) {
        pre.as_array_mut().unwrap().push(g);
    }
    json!({"hooks": {
        "UserPromptSubmit": h("prompt"),
        "PreToolUse": pre,
        "Notification": h("notification"),
        "Stop": h("stop"),
        "SessionStart": h("start"),
    }})
    .to_string()
}

/// The PreToolUse hook (`awak hook guard`): keeps memory, awak's insides and
/// secrets out of posts and pull requests (leak::guard), agents out of the
/// folders macOS asks about (privacy::guard), and, while the background browser is
/// on, Teams and Slack out of the user's Chrome (browser::guard).
pub fn guard_hook(app: &Shared) -> Option<serde_json::Value> {
    let event = if app.settings().background_browser { "guard-chat" } else { "guard" };
    Some(json!({"matcher": "Bash|Read|Glob|Grep|LS|mcp__claude-in-chrome__.*|mcp__claude_in_chrome__.*|mcp__awak__browser_post|mcp__awak__browser_type|mcp__.*[Ss]lack.*",
                "hooks": [{"type": "command", "command": format!("'{}' hook {event}", app.bin.display()), "timeout": 10}]}))
}

/// Antigravity's sign-in ($0: agy), kept open at its end so what it said
/// can be read.
const SIGN_IN: &str = r#""$0" login --no-browser
if [ $? = 0 ]; then echo; echo "Signed in. Go back to Settings > Accounts."; else echo; echo "Not signed in: press Sign in under Settings > Accounts to try again."; fi
printf "Press Enter to close this. "; read _"#;

pub fn start(app: &Shared, w: &Workspace) -> anyhow::Result<()> {
    if alive(&w.id) {
        return Ok(());
    }
    // Antigravity signs in with its own command: it shows the link and takes
    // the code; awak sees neither.
    if app.agent(w) == crate::agent::Agent::Antigravity {
        host(json!({"op": "spawn", "id": w.id, "cwd": crate::ops::expand(&w.cwd), "cmd": ["/bin/sh", "-c", SIGN_IN, app.agy], "cols": 200, "rows": 50}))?;
        app.update(&w.id, |w| w.status = Status::Idle);
        return Ok(());
    }
    crate::trust::for_terminal(app, w.account.as_deref(), &w.cwd)?;
    let mut args: Vec<String> = vec!["--settings".into(), hook_settings(app), "--append-system-prompt".into(), app.system_prompt(w)];
    args.extend(["--permission-mode".into(), w.permission_mode.clone()]);
    if let Some(m) = &w.model {
        args.extend(["--model".into(), m.clone()]);
    }
    if let Some(e) = crate::ops::effort_of(app, w) {
        args.extend(["--effort".into(), e]);
    }
    if let Some(s) = &w.session_id {
        args.extend(["--resume".into(), s.clone()]);
    }
    args.extend(app.mcp_args(w));
    // Remote Control (the Claude app, claude.ai/code) works only for an
    // interactive Claude, which a terminal workspace is.
    let remote = w.remote_control || app.settings().remote_control;
    // Its name in the Claude app, the same one awak keeps.
    let name = remote.then(|| crate::ops::remote_kept(w).unwrap_or_else(|| crate::ops::remote_name(app, w)));
    if let Some(n) = &name {
        args.extend(["--remote-control".into(), n.clone()]);
    }
    // The environment and arguments (a crew member's instructions alone are
    // long, and the environment holds secrets) go in a launcher script of
    // the workspace's own: the host runs only its path.
    let env: Vec<(String, String)> = app.child_env(w).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let script = launcher(&env, crate::app::use_api_key(), &app.claude, &args);
    let path = app.data.join("term").join(format!("{}.sh", w.id));
    write_private(&path, &script)?;
    host(json!({"op": "spawn", "id": w.id, "cwd": crate::ops::expand(&w.cwd), "cmd": [path], "cols": 200, "rows": 50}))?;
    app.update(&w.id, |w| {
        w.status = Status::Idle;
        crate::ops::retire_remote(w);
        w.remote_name = name;
    });
    if remote {
        // Claude prints the session's address once it is connected.
        let (a, id) = (app.clone(), w.id.clone());
        std::thread::spawn(move || {
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Some(url) = remote_url(&capture(&id, 200)) {
                    crate::ops::remote_started(&a, &id, url);
                    return;
                }
            }
        });
    }
    Ok(())
}

/// A shell word, quoted.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The script that starts a terminal workspace's Claude: its environment
/// (no API key unless asked for: the running host keeps the environment it
/// started with), then Claude with its arguments.
pub fn launcher(env: &[(String, String)], api_key: bool, claude: &str, args: &[String]) -> String {
    let mut s = String::from("#!/bin/sh\n# Written by awak for one terminal workspace; it starts its Claude.\n");
    if !api_key {
        for k in crate::app::API_KEY_VARS {
            s.push_str(&format!("unset {k}\n"));
        }
    }
    for (k, v) in env {
        if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !k.is_empty() {
            s.push_str(&format!("export {k}={}\n", sh_quote(v)));
        }
    }
    s.push_str("exec ");
    s.push_str(&sh_quote(claude));
    for a in args {
        s.push(' ');
        s.push_str(&sh_quote(a));
    }
    s.push('\n');
    s
}

/// A file only the user can read and run (it holds the environment).
fn write_private(path: &std::path::Path, text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))?;
    }
    let tmp = path.with_extension("sh.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o700).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    drop(f);
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// What to do with Claude's screen as it starts.
#[derive(Debug, PartialEq)]
pub enum Start {
    /// Its input box (or nothing asked): go on.
    Ready,
    /// A known question: press these keys (named as tmux names them).
    Keys(Vec<&'static str>),
    /// A question awak does not know: its text, for the chat.
    Unknown(String),
}

/// Claude's start screen read: a conversation from another account (its
/// "Copy to … and continue"), a folder to trust ("Yes"), or another choice
/// awak does not know (nothing is typed into it). Only the question itself
/// counts: from its header to "enter to confirm", at the screen's end. A
/// resumed conversation's past prompts above it ("❯ …") are not options.
pub fn on_start(screen: &str) -> Start {
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // The question's last line, with at most a line or two after it (one
    // pushed up into the scrollback is answered already).
    let Some(end) = lines.iter().rposition(|l| l.to_lowercase().contains("enter to confirm")).filter(|e| lines.len() - e <= 3) else {
        return Start::Ready;
    };
    let unknown = || Start::Unknown(lines[..=end].iter().rev().take(8).rev().copied().collect::<Vec<_>>().join(" / "));
    let option = |l: &str| l.trim_start_matches(['❯', ' ']).trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').trim_start().to_string();
    let numbered = |l: &str| l.trim_start_matches(['❯', ' ']).split_once('.').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    // The header nearest the end (a past prompt, "❯ …", is not one).
    let head = lines[..end].iter().enumerate().rev().filter(|(_, l)| !l.starts_with('❯') && !numbered(l)).find_map(|(i, l)| {
        if l.contains("Copy this session to") {
            // After "Copy to …": the confirmation (it starts on Go Back).
            Some((i, "Continue"))
        } else if l.contains("belongs to another account") {
            Some((i, "Copy to"))
        } else if l.to_lowercase().contains("trust") {
            Some((i, "Yes"))
        } else {
            None
        }
    });
    let Some((head, want)) = head else { return unknown() };
    // From the selected option (❯) to the wanted one, both in the question:
    // never more keys than it has options.
    let block = &lines[head + 1..end];
    let sel = block.iter().position(|l| l.starts_with('❯'));
    let target = block.iter().position(|l| option(l).starts_with(want));
    let (Some(a), Some(b)) = (sel, target) else { return unknown() };
    let mut keys = if b >= a { vec!["Down"; b - a] } else { vec!["Up"; a - b] };
    keys.push("Enter");
    Start::Keys(keys)
}

/// The question at the screen's end (its last lines, up to "enter to
/// confirm"), without the selection mark: the same question whichever
/// option is selected. None: no question there.
pub fn question_at_end(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let end = lines.iter().rposition(|l| l.to_lowercase().contains("enter to confirm")).filter(|e| lines.len() - e <= 3)?;
    Some(lines[end.saturating_sub(7)..=end].iter().map(|l| l.trim_start_matches(['❯', ' '])).collect::<Vec<_>>().join("\n"))
}

/// Waits for Claude's input box after a start, answering what it asks on
/// the way (on_start). A question answered is not answered again until it
/// has had time to go (Claude keeps it up while it copies a conversation),
/// and no key is pressed unless that question is on screen right then.
/// Ok(true): it copied the conversation to this account (a new session).
/// Err: it quit, or asks something awak does not know.
fn settle(id: &str) -> Result<bool, String> {
    let tick = std::time::Duration::from_millis(500);
    let started = std::time::Instant::now();
    let mut last = String::new();
    let mut copied = false;
    // Each question answered, and how often.
    let mut answered: Vec<(String, u32)> = vec![];
    // Since when the input box is up with nothing asked.
    let mut ready_since: Option<std::time::Instant> = None;
    let quit = |last: &str| {
        let tail: Vec<&str> = last.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(6)..].join(" / ");
        if tail.is_empty() { "Claude quit as it started.".to_string() } else { format!("Claude quit as it started (its screen: {tail}).") }
    };
    while started.elapsed() < std::time::Duration::from_secs(60) {
        std::thread::sleep(tick);
        if !alive(id) {
            return Err(quit(&last));
        }
        let screen = capture(id, 60);
        last = screen.clone();
        let keys = match on_start(&screen) {
            Start::Ready => {
                let since = *ready_since.get_or_insert_with(std::time::Instant::now);
                // Quiet for a while, a few seconds after the start.
                if started.elapsed() >= std::time::Duration::from_millis(3500) && since.elapsed() >= std::time::Duration::from_millis(1000) {
                    return Ok(copied);
                }
                continue;
            }
            Start::Unknown(text) => return Err(format!("Claude asked something awak cannot answer: {text}.")),
            Start::Keys(keys) => keys,
        };
        ready_since = None;
        let Some(q) = question_at_end(&screen) else { continue };
        let n = match answered.iter_mut().find(|(a, _)| *a == q) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                answered.push((q.clone(), 1));
                1
            }
        };
        if n > 3 {
            return Err("Claude kept asking the same question as it started.".into());
        }
        // Each key only while the question is still the one on screen.
        for k in keys {
            if question_at_end(&capture(id, 60)).as_deref() != Some(q.as_str()) {
                break;
            }
            let _ = press(id, &[k]);
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        if q.contains("belongs to another account") || q.contains("Copy this session to") {
            copied = true;
        }
        // It goes, or takes a while (a copy): up to 10 s before it counts as
        // asked again.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < until && alive(id) && question_at_end(&capture(id, 60)).as_deref() == Some(q.as_str()) {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    Ok(copied)
}

/// The Remote Control address in a terminal's text, if Claude printed one.
pub fn remote_url(screen: &str) -> Option<String> {
    let i = screen.find("https://claude.ai/code/session_")?;
    let url: String = screen[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-')).collect();
    (url.len() > "https://claude.ai/code/session_".len()).then_some(url)
}

pub fn stop(app: &Shared, id: &str) {
    kill(id);
    app.update(id, |w| {
        w.status = Status::Stopped;
        w.activity.clear();
    });
}

/// Workspaces whose Claude is starting (settle): messages wait for it.
static SETTLING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// A workspace marked as starting, until this is dropped.
pub struct Settling(String);

impl Settling {
    /// Marks it, unless it is starting already.
    pub fn claim(id: &str) -> Option<Settling> {
        SETTLING.lock().unwrap().insert(id.to_string()).then(|| Settling(id.to_string()))
    }
}

impl Drop for Settling {
    fn drop(&mut self) {
        SETTLING.lock().unwrap().remove(&self.0);
    }
}

/// Waits (up to a minute) while its Claude starts; false: still starting.
fn wait_settled(id: &str) -> bool {
    for _ in 0..600 {
        if !SETTLING.lock().unwrap().contains(id) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

/// After a start: waits for Claude's input box, answering what it asks on
/// the way (settle). Ok(true): Claude copied the conversation to this
/// account. Err: it quit, or asks what awak cannot answer; its terminal is
/// closed then.
pub fn settle_started(id: &str) -> Result<bool, String> {
    let r = settle(id);
    if r.is_err() {
        kill(id);
    }
    r
}

/// Types a prompt into Claude's input box and submits it. While its Claude
/// starts, the prompt waits; if it could not start and the workspace went
/// back to chat mode, the prompt goes there.
pub fn send(app: &Shared, w: &Workspace, text: &str) -> anyhow::Result<()> {
    let starting = loop {
        if !wait_settled(&w.id) {
            anyhow::bail!("{}'s Claude is still starting: the message was not delivered", w.name);
        }
        if let Some(x) = app.get(&w.id).filter(|x| x.kind == crate::app::Kind::Chat) {
            return crate::chat::send(app, &x, text, None);
        }
        if alive(&w.id) {
            break None;
        }
        if let Some(g) = Settling::claim(&w.id) {
            break Some(g);
        }
    };
    if let Some(guard) = starting {
        let since = std::time::SystemTime::now();
        start(app, w)?;
        // Claude may ask something before its input box (a folder to trust,
        // a conversation from another account): answered here, or nothing
        // is typed into a question that is not one.
        let settled = settle_started(&w.id);
        if settled == Ok(true) {
            crate::ops::adopt_copy(app, &w.id, since);
        }
        if let Err(why) = settled {
            // It goes on in chat mode, with the message.
            app.record(&w.id, json!({"type": "awak_note", "text": format!("Remote Control could not start: {why} Going on here in chat mode.")}));
            crate::ops::to_chat(app, &w.id)?;
            drop(guard);
            let w = app.get(&w.id).ok_or_else(|| anyhow::anyhow!("no such workspace"))?;
            return crate::chat::send(app, &w, text, None);
        }
    }
    // A fresh conversation after an account move: what was said here first.
    let text = crate::ops::with_brief(app, w, text);
    let gone = |e: anyhow::Error| anyhow::anyhow!("{}'s terminal is gone ({e}): the message was not delivered", w.name);
    if legacy::alive(&w.id) {
        legacy::paste(&w.id, &text).map_err(gone)?;
    } else {
        // As a paste, so its newlines stay in the input box.
        host(json!({"op": "write", "id": w.id, "paste": text})).map_err(gone)?;
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    press(&w.id, &["Enter"]).map_err(gone)?;
    Ok(())
}

/// A key for Claude's question picker: text typed as is, or a named key.
#[derive(Debug, PartialEq)]
pub enum Key {
    Text(String),
    Named(&'static str),
}

/// The keys that answer Claude's AskUserQuestion picker in its terminal
/// with `answers` (question → answer; picked options joined by ", ", as the
/// chat's own answers are), per question. In the picker (tried with Claude
/// Code 2.1) a number picks that option and goes on to the next question;
/// the one after the last option is "Type something", where text goes,
/// then Enter. In a multi-select one a number ticks an option without
/// moving the cursor (on the first one); text goes on the row after the
/// options, Submit is the row after that, and → goes on when nothing is
/// typed. Submitting all is last (answer_question).
pub fn question_keys(input: &Value, answers: &serde_json::Map<String, Value>) -> Vec<(String, Vec<Key>)> {
    let mut out = vec![];
    for q in input["questions"].as_array().into_iter().flatten() {
        let mut keys = vec![];
        let asked = q["question"].as_str().unwrap_or("").to_string();
        let labels: Vec<&str> = q["options"].as_array().into_iter().flatten().filter_map(|o| o["label"].as_str()).collect();
        let answer = answers.get(&asked).and_then(Value::as_str).unwrap_or("").trim();
        if q["multiSelect"] == true {
            let mut rest = vec![];
            for part in answer.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
                match labels.iter().position(|l| *l == part) {
                    Some(i) => keys.push(Key::Text((i + 1).to_string())),
                    None => rest.push(part),
                }
            }
            if rest.is_empty() {
                keys.push(Key::Named("Right"));
            } else {
                keys.extend(labels.iter().map(|_| Key::Named("Down")));
                keys.push(Key::Text(rest.join(", ")));
                keys.push(Key::Named("Down"));
                keys.push(Key::Named("Enter"));
            }
        } else {
            match labels.iter().position(|l| *l == answer) {
                Some(i) => keys.push(Key::Text((i + 1).to_string())),
                None => {
                    keys.push(Key::Text((labels.len() + 1).to_string()));
                    keys.push(Key::Text(answer.to_string()));
                    keys.push(Key::Named("Enter"));
                }
            }
        }
        out.push((asked, keys));
    }
    out
}

/// Waits (up to 8 s) until Claude's terminal shows `what`.
fn wait_for_screen(id: &str, what: &str) -> bool {
    let want = screen_key(what);
    for _ in 0..40 {
        if screen_words(&capture(id, 0)).contains(&want) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

/// A screen's words, without the box Claude draws around a question (its
/// borders split a long question's lines).
fn screen_words(screen: &str) -> String {
    screen.chars().map(|c| if matches!(c, '│' | '┃' | '╭' | '╮' | '╰' | '╯' | '─' | '━' | '|') { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What to look for: the start of it (a long question wraps, and its end may
/// be cut off), its first eight words.
fn screen_key(what: &str) -> String {
    screen_words(what).split(' ').take(8).collect::<Vec<_>>().join(" ")
}

/// Answers the question Claude's terminal shows (question_keys): each
/// question's keys once it is on screen, then Submit. Blocking: seconds.
pub fn answer_question(id: &str, input: &Value, answers: &serde_json::Map<String, Value>) -> anyhow::Result<()> {
    let late = || anyhow::anyhow!("Claude's question did not take the answer; answer it in the terminal");
    for (asked, keys) in question_keys(input, answers) {
        if !wait_for_screen(id, &asked) {
            return Err(late());
        }
        for k in keys {
            match k {
                Key::Text(t) => type_text(id, &t)?,
                Key::Named(n) => press(id, &[n])?,
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    if !wait_for_screen(id, "Submit answers") {
        return Err(late());
    }
    type_text(id, "1")
}

/// What Claude asks permission for in a terminal workspace, read off its
/// screen when it asked (Remote Control chats), so awak can show it and
/// answer it.
static ASKING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::LazyLock::new(Default::default);

/// Claude Code's permission dialog on a screen: what it asks to do (the
/// lines above "Do you want to …", box lines stripped), when one is open.
pub fn permission_on(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let ask = lines.iter().rposition(|l| l.contains("Do you want to"))?;
    if !lines[ask..].iter().any(|l| l.contains("1. Yes")) {
        return None;
    }
    let top = lines[..ask].iter().rposition(|l| l.contains('╭')).map(|i| i + 1).unwrap_or(ask.saturating_sub(10));
    let clean = |l: &str| l.trim().trim_matches(|c: char| "│╭╮╰╯─ ".contains(c)).trim().to_string();
    let what: Vec<String> = lines[top..=ask].iter().map(|l| clean(l)).filter(|l| !l.is_empty()).collect();
    Some(crate::app::shorten(&what.join("\n"), 800))
}

/// Notes what Claude asks permission for (its terminal, now).
pub fn note_asking(id: &str) {
    if let Some(t) = permission_on(&capture(id, 60)) {
        ASKING.lock().unwrap().insert(id.to_string(), t);
    }
}

pub fn asking(id: &str) -> Option<String> {
    ASKING.lock().unwrap().get(id).cloned()
}

pub fn clear_asking(id: &str) {
    ASKING.lock().unwrap().remove(id);
}

/// Answers Claude's permission dialog in the terminal: Yes (its option 1)
/// or No (Escape), only if the dialog is on screen right now.
pub fn answer_permission(id: &str, allow: bool) -> anyhow::Result<()> {
    if permission_on(&capture(id, 60)).is_none() {
        clear_asking(id);
        anyhow::bail!("Claude is not asking for a permission in the terminal now (it may have been answered on the phone)");
    }
    if allow {
        type_text(id, "1")?;
    } else {
        press(id, &["Escape"])?;
    }
    clear_asking(id);
    Ok(())
}

pub fn interrupt(id: &str) {
    let _ = press(id, &["Escape"]);
}

/// Runs a command (a shell line) in a terminal of its own in the host,
/// apart from any workspace: for programs that need a terminal
/// (`claude --cloud`). The environment goes over the host's socket.
pub fn run_detached(id: &str, cwd: &str, env: &[(String, String)], cmd: &str) -> anyhow::Result<()> {
    host(json!({"op": "spawn", "id": id, "cwd": cwd, "cmd": ["/bin/sh", "-c", cmd], "env": env, "cols": 200, "rows": 50}))
        .map_err(|e| anyhow::anyhow!("could not open a terminal for {id}: {e}"))?;
    Ok(())
}

/// Ends a terminal (a workspace's, or one started with run_detached).
pub fn kill(id: &str) {
    host_if_running(json!({"op": "kill", "id": id}));
    legacy::kill(id);
}

/// The visible screen plus `lines` of scrollback, as plain text.
pub fn capture(id: &str, lines: u32) -> String {
    if legacy::alive(id) {
        return legacy::capture(id, lines);
    }
    host_if_running(json!({"op": "capture", "id": id, "lines": lines})).and_then(|v| v["text"].as_str().map(|t| t.trim_end().to_string())).unwrap_or_default()
}

/// A viewer's connection to the workspace's terminal in the host, after
/// its screen at `cols`×`rows` (crate::pty's frames); None: a tmux session
/// from awak 0.3 (attach_command then).
pub fn viewer(id: &str, cols: u16, rows: u16) -> anyhow::Result<Option<std::os::unix::net::UnixStream>> {
    if legacy::alive(id) {
        return Ok(None);
    }
    let mut c = crate::pty::ensure(&dir())?;
    c.call(&json!({"op": "attach", "id": id, "cols": cols, "rows": rows}))?;
    Ok(Some(c.stream()))
}

/// Program and arguments that attach a terminal widget to the workspace:
/// `awak pty attach` (tmux for a session from awak 0.3).
pub fn attach_command(id: &str) -> (String, Vec<String>) {
    if legacy::alive(id) {
        return legacy::attach_command(id);
    }
    let bin = BIN.get().cloned().unwrap_or_else(|| std::env::current_exe().unwrap_or_else(|_| "awak".into()));
    (bin.display().to_string(), vec!["pty".into(), "attach".into(), id.into(), "--quiet".into(), "--dir".into(), dir().display().to_string()])
}

/// Sessions awak 0.3 started in tmux, used through tmux until they end.
mod legacy {
    use super::*;

    /// awak 0.3's tmux socket (a test's own in tests).
    #[cfg(not(test))]
    fn socket() -> String {
        "awak".into()
    }
    #[cfg(test)]
    fn socket() -> String {
        format!("awak-legacy-test-{}", std::process::id())
    }

    /// Their workspace ids (found at start), and tmux.
    static IDS: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    static TMUX: OnceLock<Option<String>> = OnceLock::new();

    fn session(id: &str) -> String {
        format!("awak-{id}")
    }

    /// tmux on the PATH, else in Homebrew's folders (not on the PATH of
    /// apps started from Finder).
    fn find() -> Option<String> {
        PATH.get()
            .cloned()
            .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
            .split(':')
            .chain(["/opt/homebrew/bin", "/usr/local/bin"])
            .map(|d| std::path::Path::new(d).join("tmux"))
            .find(|p| p.is_file())
            .map(|p| p.display().to_string())
    }

    fn tmux() -> Option<Command> {
        let mut c = Command::new(TMUX.get()?.as_ref()?);
        c.args(["-L", &socket()]);
        Some(c)
    }

    /// Finds the sessions still running in awak 0.3's tmux. Without tmux,
    /// says once (on the command line) that any are out of reach.
    pub fn init(data: &std::path::Path) {
        let bin = TMUX.get_or_init(find);
        let mut ids = HashSet::new();
        if bin.is_some()
            && let Some(out) = tmux().and_then(|mut c| c.args(["list-sessions", "-F", "#{session_name}"]).stderr(std::process::Stdio::null()).output().ok())
        {
            ids.extend(String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.strip_prefix("awak-")).map(String::from));
        } else if bin.is_none() && data.join("term").is_dir() && !data.join("term/.tmux-told").exists() {
            eprintln!("awak: tmux is not installed. awak no longer needs it; terminal workspaces that an older awak started in tmux, if any still run, cannot be reached and start anew.");
            let _ = std::fs::write(data.join("term/.tmux-told"), "");
        }
        *IDS.lock().unwrap() = Some(ids);
    }

    /// Whether `id` is a tmux session still running (forgotten once it ended).
    pub fn alive(id: &str) -> bool {
        if !IDS.lock().unwrap().as_ref().is_some_and(|s| s.contains(id)) {
            return false;
        }
        let up = tmux().is_some_and(|mut c| c.args(["has-session", "-t", &session(id)]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()));
        if !up && let Some(s) = IDS.lock().unwrap().as_mut() {
            s.remove(id);
        }
        up
    }

    fn run(args: &[&str]) -> anyhow::Result<()> {
        let st = tmux().ok_or_else(|| anyhow::anyhow!("no tmux"))?.args(args).status()?;
        if !st.success() {
            anyhow::bail!("tmux {} failed", args[0]);
        }
        Ok(())
    }

    pub fn keys(id: &str, keys: &[&str]) -> anyhow::Result<()> {
        let s = session(id);
        let mut a = vec!["send-keys", "-t", &s];
        a.extend(keys);
        run(&a)
    }

    pub fn type_text(id: &str, text: &str) -> anyhow::Result<()> {
        run(&["send-keys", "-t", &session(id), "-l", "--", text])
    }

    /// Pastes text, sent on tmux's stdin, never on its command line.
    pub fn paste(id: &str, text: &str) -> anyhow::Result<()> {
        use std::io::Write;
        let buf = session(id);
        let mut child = tmux().ok_or_else(|| anyhow::anyhow!("no tmux"))?.args(["load-buffer", "-b", &buf, "-"]).stdin(std::process::Stdio::piped()).spawn()?;
        child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin for tmux"))?.write_all(text.as_bytes())?;
        if !child.wait()?.success() {
            anyhow::bail!("tmux load-buffer failed");
        }
        run(&["paste-buffer", "-p", "-d", "-b", &buf, "-t", &session(id)])
    }

    pub fn capture(id: &str, lines: u32) -> String {
        tmux()
            .and_then(|mut c| c.args(["capture-pane", "-p", "-J", "-t", &session(id), "-S", &format!("-{lines}")]).output().ok())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
            .unwrap_or_default()
    }

    pub fn kill(id: &str) {
        if alive(id) {
            let _ = run(&["kill-session", "-t", &session(id)]);
            if let Some(s) = IDS.lock().unwrap().as_mut() {
                s.remove(id);
            }
        }
    }

    pub fn attach_command(id: &str) -> (String, Vec<String>) {
        let bin = TMUX.get().cloned().flatten().unwrap_or_else(|| "tmux".into());
        (bin, vec!["-L".into(), socket(), "attach-session".into(), "-t".into(), session(id)])
    }

    /// For a test: `id` as a session awak 0.3 started.
    #[cfg(test)]
    pub fn adopt(id: &str) {
        TMUX.get_or_init(find);
        IDS.lock().unwrap().get_or_insert_with(HashSet::new).insert(id.to_string());
    }
}

#[cfg(test)]
mod rc_tests {
    use super::{Key, question_keys, screen_key, screen_words};
    use serde_json::json;

    #[test]
    fn keys_for_a_question() {
        let input = json!({"questions": [
            {"question": "Color?", "options": [{"label": "Red"}, {"label": "Green"}, {"label": "Blue"}]},
            {"question": "Pet?", "options": [{"label": "Cat"}, {"label": "Dog"}]},
            {"question": "Fruits?", "multiSelect": true, "options": [{"label": "Apple"}, {"label": "Banana"}, {"label": "Cherry"}]}]});
        let answers = json!({"Color?": "Green", "Pet?": "Fish", "Fruits?": "Apple, Cherry"});
        let k = |t: &str| Key::Text(t.into());
        let keys: Vec<Vec<Key>> = question_keys(&input, answers.as_object().unwrap()).into_iter().map(|q| q.1).collect();
        assert_eq!(
            keys,
            [vec![k("2")], vec![k("3"), k("Fish"), Key::Named("Enter")], vec![k("1"), k("3"), Key::Named("Right")]],
            "a number picks; the one after the last is Type something; a multi-select ticks, then goes on"
        );
        let typed = json!({"Color?": "Red", "Pet?": "Cat", "Fruits?": "Apple, Mango"});
        let keys = question_keys(&input, typed.as_object().unwrap()).pop().unwrap().1;
        let down = Key::Named("Down");
        assert_eq!(keys, [k("1"), Key::Named("Down"), Key::Named("Down"), Key::Named("Down"), k("Mango"), down, Key::Named("Enter")], "typed: down to its row, then Submit");
    }

    #[test]
    fn finds_the_remote_control_link() {
        let screen = "  /remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_01TXpgbnAvJ9YuhUkqR9mfiC\n───";
        assert_eq!(super::remote_url(screen).as_deref(), Some("https://claude.ai/code/session_01TXpgbnAvJ9YuhUkqR9mfiC"));
        assert_eq!(super::remote_url("no link here"), None);
        assert_eq!(super::remote_url("https://claude.ai/code/session_"), None);
    }

    #[test]
    fn a_long_question_is_found_in_its_box() {
        let q = "Alfonsus asked for the agent-plugins#684 review to run on Opus with effort extra. Team memory says reviews always run at medium unless you ask otherwise. Which effort should the review use?";
        let screen = "╭──────────────────────────────────────────╮\n│ Alfonsus asked for the agent-plugins#684 review to run on Opus │\n│ with effort extra. Team memory says reviews always run at      │\n│ medium unless you ask otherwise. Which effort should the …     │\n╰──────────────────────────────────────────╯\n 1. xhigh\n 2. medium";
        assert!(screen_words(screen).contains(&screen_key(q)));
        assert!(!screen_words("│ Something else entirely │").contains(&screen_key(q)));
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal Claude's launcher: long arguments and odd characters
    /// survive the shell, the API key is dropped unless wanted, and the host
    /// starts a workspace whose instructions are far over a command line's.
    #[test]
    fn a_long_command_starts_through_its_launcher() {
        let long = format!("It's \"quoted\" $HOME `x` \\ {}", "y".repeat(40_000));
        let dir = crate::test_dir().join(format!("awak-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.txt");
        // A fake "claude" that writes its arguments and an env value out.
        let fake = dir.join("fake.sh");
        std::fs::write(&fake, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" \"$AWAK_T\" \"${{ANTHROPIC_API_KEY-none}}\" > '{}'\n", out.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let script = launcher(&[("AWAK_T".into(), "a b'c".into()), ("bad key".into(), "x".into())], false, &fake.display().to_string(), &["--append-system-prompt".into(), long.clone()]);
        assert!(!script.contains("bad key"), "only plain names are exported");
        let path = dir.join("term/w1.sh");
        write_private(&path, &script).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
        // Again if "Text file busy": another test's fork can still hold the
        // script just written open for a moment.
        let run = || std::process::Command::new(&path).env("ANTHROPIC_API_KEY", "sk-test").status().is_ok_and(|s| s.success());
        assert!((0..20).any(|_| run() || { std::thread::sleep(std::time::Duration::from_millis(100)); false }));
        let got = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines[0], "--append-system-prompt");
        assert!(got.contains(&long), "the long argument arrives whole");
        assert!(got.contains("a b'c") && got.trim_end().ends_with("none"), "env set, API key dropped: {}", &got[got.len().saturating_sub(40)..]);
        // Through the terminal host, as a terminal workspace starts: only the script's path.
        let _ = std::fs::remove_file(&out);
        let id = format!("launch-{}", std::process::id());
        host(json!({"op": "spawn", "id": id, "cwd": dir, "cmd": [path], "cols": 80, "rows": 20})).unwrap();
        for _ in 0..50 {
            if std::fs::read_to_string(&out).is_ok_and(|s| s.contains(&long)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        kill(&id);
        assert!(std::fs::read_to_string(&out).unwrap_or_default().contains(&long));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Claude's start screens: a conversation from another account (Copy to
    /// … and continue), a folder to trust (Yes), anything else not answered.
    #[test]
    fn start_screens_are_answered_or_not_typed_into() {
        let other = "Resumed conversation\n\nThis session belongs to another account\nStarted as    another account\nLogged in as  dana@example.com\n❯ Exit Claude Code\n  Change login\n  Copy to dana@example.com and continue\nenter to confirm · esc to exit\n";
        assert_eq!(on_start(other), Start::Keys(vec!["Down", "Down", "Enter"]));
        let trust = "Do you trust the files in this folder?\n\n/home/dev/projects/shop\n\n❯ 1. Yes, proceed\n  2. No, exit\n\nEnter to confirm · Esc to exit\n";
        assert_eq!(on_start(trust), Start::Keys(vec!["Enter"]));
        let trust_low = "Do you trust the files in this folder?\n  1. No, exit\n❯ 2. Yes, proceed\nEnter to confirm · Esc to exit";
        assert_eq!(on_start(trust_low), Start::Keys(vec!["Enter"]));
        let trust_up = "Do you trust the files in this folder?\n  1. Yes, proceed\n❯ 2. No, exit\nEnter to confirm · Esc to exit";
        assert_eq!(on_start(trust_up), Start::Keys(vec!["Up", "Enter"]));
        assert!(matches!(on_start("Pick a theme\n❯ Dark\n  Light\nenter to confirm"), Start::Unknown(t) if t.contains("Pick a theme")));
        assert_eq!(on_start("╭──────╮\n│ >    │\n╰──────╯\n? for shortcuts"), Start::Ready);
    }

    /// Copying a conversation to this account asks once more: Continue,
    /// with Go Back selected (seen on a Mac with the Concierge).
    #[test]
    fn copying_to_this_account_is_confirmed() {
        let screen = "❯ what are you watching at?\nThis session belongs to another account\n  Exit Claude Code\n  Change login\n❯ Copy to you@example.com and continue\nCopy this session to you@example.com?\nContinuing this conversation in a new account shares its history, including the files that Claude read, with that account.\n  Continue\n❯ Go Back\nenter to confirm · esc to cancel";
        assert_eq!(on_start(screen), Start::Keys(vec!["Up", "Enter"]));
        let numbered = "Copy this session to you@example.com?\nContinuing this conversation shares its history.\n  1. Continue\n❯ 2. Go Back\nEnter to confirm";
        assert_eq!(on_start(numbered), Start::Keys(vec!["Up", "Enter"]));
    }

    /// A resumed conversation shows its past prompts ("❯ …") above the
    /// question: only the question's own options count, and never more keys
    /// than it has.
    #[test]
    fn past_prompts_above_a_start_question_are_not_options() {
        let past = "❯ what are you watching at?\n  Watching PR 12 and the deploy.\n❯ check slack\n  Nothing new.\n❯ go on\n  Done.\n";
        let other = format!("{past}\nThis session belongs to another account\nStarted as    another account\nLogged in as  dana@example.com\n❯ Exit Claude Code\n  Change login\n  Copy to dana@example.com and continue\nenter to confirm · esc to exit\n");
        assert_eq!(on_start(&other), Start::Keys(vec!["Down", "Down", "Enter"]));
        let on_copy = format!("{past}\nThis session belongs to another account\n  Exit Claude Code\n  Change login\n❯ Copy to dana@example.com and continue\nenter to confirm · esc to exit");
        assert_eq!(on_start(&on_copy), Start::Keys(vec!["Enter"]));
        // A past prompt that names the question is not its header.
        let trust = format!("{past}❯ why does it say this session belongs to another account?\n  It was started elsewhere.\nDo you trust the files in this folder?\n/home/dev/shop\n  1. No, exit\n❯ 2. Yes, proceed\nEnter to confirm · Esc to exit");
        assert_eq!(on_start(&trust), Start::Keys(vec!["Enter"]));
        let trust_up = format!("{past}Do you trust the files in this folder?\n  1. Yes, I trust this folder\n❯ 2. No, exit\nEnter to confirm · Esc to exit");
        assert_eq!(on_start(&trust_up), Start::Keys(vec!["Up", "Enter"]));
        // A question with no option awak wants: not answered.
        let no_copy = format!("{past}This session belongs to another account\n❯ Exit Claude Code\n  Change login\nenter to confirm · esc to exit");
        assert!(matches!(on_start(&no_copy), Start::Unknown(t) if t.contains("Change login") && !t.contains("watching")));
        // Answered and gone up into the scrollback, the input box below: ready.
        let answered = format!("{other}\n❯ Copy to dana@example.com and continue\n\n╭──────╮\n│ >    │\n╰──────╯\n? for shortcuts\n  remote control active");
        assert_eq!(on_start(&answered), Start::Ready);
        for screen in [other, on_copy, trust, trust_up] {
            if let Start::Keys(k) = on_start(&screen) {
                assert!(k.len() <= 3, "at most one key per option, then Enter: {k:?}");
            }
        }
    }

    #[test]
    fn a_permission_dialog_is_read_off_the_screen() {
        let screen = "Some output\n╭──────────────────────────────╮\n│ Bash command                 │\n│                              │\n│   gh pr merge 272 --merge    │\n│   Merge the PR               │\n│                              │\n│ Do you want to proceed?      │\n│ ❯ 1. Yes                     │\n│   2. Yes, and don't ask again│\n│   3. No (esc)                │\n╰──────────────────────────────╯";
        let what = permission_on(screen).unwrap();
        assert_eq!(what, "Bash command\ngh pr merge 272 --merge\nMerge the PR\nDo you want to proceed?");
        assert!(permission_on("❯ working on it\nDo you want to know more? I can explain.").is_none(), "not a dialog without its options");
    }

    /// A fake `claude`: its trust question (not with Remote Control), then an input box that answers
    /// lines: "ask" opens a permission dialog, "question" a picker, "work"
    /// waits for Escape; with --remote-control it prints its address.
    const FAKE_CLAUDE: &str = r#"#!/bin/bash
stty raw -echo
p() { printf '%s\r\n' "$@"; }
rc=""; for a in "$@"; do [ "$a" = "--remote-control" ] && rc=1; done
if [ -z "$rc" ]; then
  p "Do you trust the files in this folder?" "" "❯ 1. Yes, proceed" "  2. No, exit" "" "Enter to confirm · Esc to exit"
  c=$(dd bs=1 count=1 2>/dev/null)
  printf '\033[6A\r\033[J'
fi
p "╭────────────╮" "│ >          │" "╰────────────╯" "? for shortcuts"
[ -n "$rc" ] && p "/remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_01FakeRemote42"
line=""
while c=$(dd bs=1 count=1 2>/dev/null); do
  if [ "$c" = $'\r' ]; then
    case "$line" in
      ask) p "╭──────────────────────────╮" "│ Bash command             │" "│   rm -rf build           │" "│ Do you want to proceed?  │" "│ ❯ 1. Yes                 │" "│   2. No (esc)            │" "╰──────────────────────────╯"
           k=$(dd bs=1 count=1 2>/dev/null); printf '\033[7A\r\033[J'; if [ "$k" = 1 ]; then p "allowed"; else p "denied"; fi ;;
      question) p "Which color?" " 1. Red" " 2. Green" " 3. Blue" " 4. Type something"
           k=$(dd bs=1 count=1 2>/dev/null); p "picked:$k" "Submit answers"; IFS= read -rsn1 k; p "submitted:$k" ;;
      work) p "working…"; k=$(dd bs=1 count=1 2>/dev/null); [ "$k" = $'\033' ] && p "interrupted" ;;
      *) p "you said: $line" ;;
    esac
    line=""
  else
    line="$line$c"
  fi
done
"#;

    fn wait_screen(id: &str, what: &str) {
        for _ in 0..100 {
            if capture(id, 200).contains(what) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("{what:?} never showed; the screen: {}", capture(id, 200));
    }

    /// Terminal workspaces through the host with a fake Claude: its start
    /// screen answered, a message sent, a permission and a question
    /// answered, an interrupt, and Remote Control's address read off the
    /// screen as a chat moves to the phone.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fake_claude_runs_in_the_host() {
        use crate::app::Kind;
        use crate::ops::{self, NewWs};
        let dir = crate::test_dir().join(format!("awak-term-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (cfg, work) = (dir.join("cfg"), dir.join("work"));
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let fake = dir.join("claude");
        std::fs::write(&fake, FAKE_CLAUDE).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // An account of the test's own, trusting the folder (nothing of the user's is read or written).
        let work_s = work.display().to_string();
        std::fs::write(cfg.join(".claude.json"), json!({"projects": {&work_s: {"hasTrustDialogAccepted": true}}}).to_string()).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), fake.display().to_string(), std::env::var("PATH").unwrap_or_default()).unwrap());
        let mut st = app.settings();
        st.accounts = vec![crate::app::Account { id: "t".into(), name: "t".into(), config_dir: cfg.display().to_string(), ..Default::default() }];
        app.save_settings(st);
        let w = ops::create(&app, NewWs { name: Some("tw".into()), cwd: work_s.clone(), kind: Some(Kind::Terminal), account: Some("t".into()), ..NewWs::default() }).await.unwrap();
        assert!(alive(&w.id), "started in the host");
        wait_screen(&w.id, "Do you trust the files");
        // Stopped, then a message: Claude starts, its trust question is
        // answered, then the message typed and sent.
        stop(&app, &w.id);
        assert!(!alive(&w.id));
        let (a, w2) = (app.clone(), app.get(&w.id).unwrap());
        tokio::task::spawn_blocking(move || send(&a, &w2, "hello there")).await.unwrap().unwrap();
        assert_eq!(app.get(&w.id).unwrap().kind, Kind::Terminal, "still a terminal: {}", app.events(&w.id, 20).iter().map(|e| e.to_string()).collect::<Vec<_>>().join("\n"));
        wait_screen(&w.id, "you said: hello there");
        let id = w.id.clone();
        tokio::task::spawn_blocking(move || {
            // A permission dialog, read off the screen and allowed.
            type_text(&id, "ask").unwrap();
            press(&id, &["Enter"]).unwrap();
            wait_screen(&id, "Do you want to proceed?");
            note_asking(&id);
            assert!(asking(&id).is_some_and(|t| t.contains("rm -rf build")));
            answer_permission(&id, true).unwrap();
            wait_screen(&id, "allowed");
            assert!(answer_permission(&id, true).is_err(), "no dialog open now");
            // A question: Green is its second option, then Submit.
            type_text(&id, "question").unwrap();
            press(&id, &["Enter"]).unwrap();
            let input = json!({"questions": [{"question": "Which color?", "options": [{"label": "Red"}, {"label": "Green"}, {"label": "Blue"}]}]});
            answer_question(&id, &input, json!({"Which color?": "Green"}).as_object().unwrap()).unwrap();
            wait_screen(&id, "picked:2");
            wait_screen(&id, "submitted:1");
            // Interrupted at work.
            type_text(&id, "work").unwrap();
            press(&id, &["Enter"]).unwrap();
            wait_screen(&id, "working");
            interrupt(&id);
            wait_screen(&id, "interrupted");
            let (prog, args) = attach_command(&id);
            assert!(!prog.contains("tmux") && args[..3] == ["pty", "attach", id.as_str()], "attached through awak itself");
        })
        .await
        .unwrap();
        stop(&app, &w.id);
        // A chat moves to the phone: a terminal with Remote Control, whose
        // address is read off its screen.
        let c = ops::create(&app, NewWs { name: Some("tc".into()), cwd: work_s, kind: Some(Kind::Chat), account: Some("t".into()), ..NewWs::default() }).await.unwrap();
        ops::to_phone(&app, &c.id).await.unwrap();
        for _ in 0..100 {
            if app.get(&c.id).and_then(|w| w.remote_url).is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(app.get(&c.id).and_then(|w| w.remote_url).as_deref(), Some("https://claude.ai/code/session_01FakeRemote42"));
        stop(&app, &c.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A session awak 0.3 started in tmux (where tmux is installed) is
    /// used through tmux until it ends; nothing new goes there.
    #[test]
    fn a_tmux_session_from_before_keeps_working() {
        if !Command::new("tmux").arg("-V").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let id = format!("old{}", std::process::id());
        let sock = format!("awak-legacy-test-{}", std::process::id());
        let st = Command::new("tmux").args(["-L", &sock, "new-session", "-d", "-s", &format!("awak-{id}"), "-x", "80", "-y", "20", "sh -c 'stty -echo; while IFS= read -r l; do echo got:$l; done'"]).status().unwrap();
        assert!(st.success());
        legacy::adopt(&id);
        assert!(alive(&id));
        type_text(&id, "older").unwrap();
        press(&id, &["Enter"]).unwrap();
        wait_screen(&id, "got:older");
        assert!(attach_command(&id).0.contains("tmux"));
        kill(&id);
        assert!(!alive(&id), "ended, and forgotten");
        let _ = Command::new("tmux").args(["-L", &sock, "kill-server"]).stderr(std::process::Stdio::null()).status();
    }
}
