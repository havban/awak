//! Terminal workspaces: Claude's own TUI running in tmux on a private
//! socket, so it keeps running when awak quits. The window shows it with a
//! terminal widget attached to the tmux session.

use std::process::Command;
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::app::{Shared, Status, Workspace};

const SOCKET: &str = "awak";

fn session(id: &str) -> String {
    format!("awak-{id}")
}

/// The PATH awak was given, and tmux found on it (None: not yet).
static PATH: OnceLock<String> = OnceLock::new();
static TMUX: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// tmux on the PATH, else in Homebrew's folders (not on the PATH of apps
/// started from Finder).
fn find() -> Option<String> {
    PATH.get()
        .map(String::as_str)
        .unwrap_or("")
        .split(':')
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"])
        .map(|d| std::path::Path::new(d).join("tmux"))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
}

pub fn init(path: &str) {
    let _ = PATH.set(path.to_string());
    *TMUX.lock().unwrap() = find();
}

/// Whether tmux is there: looked for again while it is not, so one
/// installed while awak runs (brew install tmux) works without a restart.
pub fn available() -> bool {
    let mut t = TMUX.lock().unwrap();
    if t.is_none() {
        *t = find();
    }
    t.is_some()
}

fn tmux_bin() -> String {
    TMUX.lock().unwrap().clone().unwrap_or_else(|| "tmux".into())
}

fn tmux() -> Command {
    let mut c = Command::new(tmux_bin());
    c.args(["-L", SOCKET]);
    c
}

pub fn alive(id: &str) -> bool {
    tmux()
        .args(["has-session", "-t", &session(id)])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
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

pub fn start(app: &Shared, w: &Workspace) -> anyhow::Result<()> {
    if alive(&w.id) {
        return Ok(());
    }
    crate::trust::for_terminal(app, w.account.as_deref(), &w.cwd)?;
    let mut c = tmux();
    c.args(["new-session", "-d", "-s", &session(&w.id), "-x", "200", "-y", "50", "-c", &w.cwd]);
    for (k, v) in app.child_env(w) {
        c.args(["-e", &format!("{k}={v}")]);
    }
    c.args(["-e", "TERM=xterm-256color"]);
    // More than one argument: tmux runs the command directly, no shell quoting.
    if !crate::app::use_api_key() {
        // `env -u` because a running tmux server keeps the environment it
        // started with, which may contain an API key.
        c.arg("env");
        for k in crate::app::API_KEY_VARS {
            c.args(["-u", k]);
        }
    }
    c.arg(&app.claude);
    c.args(["--settings", &hook_settings(app), "--append-system-prompt", &app.system_prompt(w)]);
    c.args(["--permission-mode", &w.permission_mode]);
    if let Some(m) = &w.model {
        c.args(["--model", m]);
    }
    if let Some(s) = &w.session_id {
        c.args(["--resume", s]);
    }
    c.args(app.mcp_args(w));
    // Remote Control (the Claude app, claude.ai/code) works only for an
    // interactive Claude, which a terminal workspace is.
    let remote = w.remote_control || app.settings().remote_control;
    if remote {
        c.args(["--remote-control", &format!("awak · {}", crate::crew::title_of(app, w))]);
    }
    let st = c.status()?;
    if !st.success() {
        anyhow::bail!("tmux new-session failed");
    }
    let _ = tmux().args(["set-option", "-t", &session(&w.id), "status", "off"]).status();
    app.update(&w.id, |w| {
        w.status = Status::Idle;
        w.remote_url = None;
    });
    if remote {
        // Claude prints the session's address once it is connected.
        let (a, id) = (app.clone(), w.id.clone());
        std::thread::spawn(move || {
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Some(url) = remote_url(&capture(&id, 200)) {
                    a.update(&id, |w| w.remote_url = Some(url));
                    return;
                }
            }
        });
    }
    Ok(())
}

/// What to do with Claude's screen as it starts.
#[derive(Debug, PartialEq)]
pub enum Start {
    /// Its input box (or nothing asked): go on.
    Ready,
    /// A known question: press these keys (tmux send-keys names).
    Keys(Vec<&'static str>),
    /// A question awak does not know: its text, for the chat.
    Unknown(String),
}

/// Claude's start screen read: a conversation from another account (its
/// "Copy to … and continue"), a folder to trust ("Yes"), or another choice
/// awak does not know (nothing is typed into it).
pub fn on_start(screen: &str) -> Start {
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let asking = lines.iter().any(|l| l.contains("enter to confirm") || l.contains("Enter to confirm"));
    if !asking {
        return Start::Ready;
    }
    let want = if screen.contains("belongs to another account") {
        "Copy to"
    } else if screen.to_lowercase().contains("trust") {
        "Yes"
    } else {
        return Start::Unknown(lines.iter().rev().take(8).rev().copied().collect::<Vec<_>>().join(" / "));
    };
    // From the selected option (❯) down to the wanted one.
    let sel = lines.iter().position(|l| l.starts_with('❯'));
    let target = lines.iter().position(|l| l.trim_start_matches(['❯', ' ']).trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').trim_start().starts_with(want));
    match (sel, target) {
        (Some(a), Some(b)) if b >= a => {
            let mut keys = vec!["Down"; b - a];
            keys.push("Enter");
            Start::Keys(keys)
        }
        (Some(a), Some(b)) => {
            let mut keys = vec!["Up"; a - b];
            keys.push("Enter");
            Start::Keys(keys)
        }
        _ => Start::Unknown(lines.iter().rev().take(8).rev().copied().collect::<Vec<_>>().join(" / ")),
    }
}

/// Waits for Claude's input box after a start, answering what it asks on
/// the way (on_start); Err: it quit, or asks something awak does not know.
fn settle(id: &str) -> Result<(), String> {
    let mut last = String::new();
    let mut answered = 0;
    for i in 0..24 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if !alive(id) {
            let tail: Vec<&str> = last.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            let tail = tail[tail.len().saturating_sub(6)..].join(" / ");
            return Err(if tail.is_empty() { "Claude quit as it started.".into() } else { format!("Claude quit as it started (its screen: {tail}).") });
        }
        let screen = capture(id, 60);
        match on_start(&screen) {
            Start::Ready if i >= 7 => return Ok(()),
            Start::Ready => {}
            Start::Keys(keys) if answered < 3 => {
                answered += 1;
                for k in keys {
                    let _ = tmux().args(["send-keys", "-t", &session(id), k]).status();
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            }
            Start::Keys(_) => return Err("Claude kept asking the same question as it started.".into()),
            Start::Unknown(text) => return Err(format!("Claude asked something awak cannot answer: {text}.")),
        }
        last = screen;
    }
    Ok(())
}

/// The Remote Control address in a terminal's text, if Claude printed one.
pub fn remote_url(screen: &str) -> Option<String> {
    let i = screen.find("https://claude.ai/code/session_")?;
    let url: String = screen[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '_' | '-')).collect();
    (url.len() > "https://claude.ai/code/session_".len()).then_some(url)
}

pub fn stop(app: &Shared, id: &str) {
    let _ = tmux().args(["kill-session", "-t", &session(id)]).status();
    app.update(id, |w| {
        w.status = Status::Stopped;
        w.activity.clear();
    });
}

/// Types a prompt into Claude's input box and submits it.
pub fn send(app: &Shared, w: &Workspace, text: &str) -> anyhow::Result<()> {
    if !alive(&w.id) {
        start(app, w)?;
        // Claude may ask something before its input box (a folder to trust,
        // a conversation from another account): answered here, or nothing
        // is typed into a question that is not one.
        if let Err(why) = settle(&w.id) {
            if alive(&w.id) {
                let _ = tmux().args(["kill-session", "-t", &session(&w.id)]).status();
            }
            // It goes on in chat mode, with the message.
            app.record(&w.id, json!({"type": "awak_note", "text": format!("Remote Control could not start: {why} Going on here in chat mode.")}));
            crate::ops::to_chat(app, &w.id)?;
            let w = app.get(&w.id).ok_or_else(|| anyhow::anyhow!("no such workspace"))?;
            return crate::chat::send(app, &w, text, None);
        }
    }
    let s = session(&w.id);
    let buf = format!("awak-{}", w.id);
    // tmux running is not tmux succeeding: a session gone meanwhile fails here.
    let ok = |args: &[&str]| -> anyhow::Result<()> {
        let st = tmux().args(args).status()?;
        if !st.success() {
            anyhow::bail!("{}'s terminal is gone (tmux {}): the message was not delivered", w.name, args[0]);
        }
        Ok(())
    };
    // A fresh conversation after an account move: what was said here first.
    let text = crate::ops::with_brief(app, w, text);
    // The text goes in on tmux's stdin, never on its command line.
    {
        use std::io::Write;
        let mut child = tmux().args(["load-buffer", "-b", &buf, "-"]).stdin(std::process::Stdio::piped()).spawn()?;
        child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin for tmux"))?.write_all(text.as_bytes())?;
        if !child.wait()?.success() {
            anyhow::bail!("{}'s terminal is gone (tmux load-buffer): the message was not delivered", w.name);
        }
    }
    ok(&["paste-buffer", "-p", "-d", "-b", &buf, "-t", &s])?;
    std::thread::sleep(std::time::Duration::from_millis(300));
    ok(&["send-keys", "-t", &s, "Enter"])?;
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
    let s = session(id);
    let late = || anyhow::anyhow!("Claude's question did not take the answer; answer it in the terminal");
    for (asked, keys) in question_keys(input, answers) {
        if !wait_for_screen(id, &asked) {
            return Err(late());
        }
        for k in keys {
            match k {
                Key::Text(t) => tmux().args(["send-keys", "-t", &s, "-l", "--", &t]).status()?,
                Key::Named(n) => tmux().args(["send-keys", "-t", &s, n]).status()?,
            };
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    if !wait_for_screen(id, "Submit answers") {
        return Err(late());
    }
    tmux().args(["send-keys", "-t", &s, "-l", "1"]).status()?;
    Ok(())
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
    let s = session(id);
    if allow {
        tmux().args(["send-keys", "-t", &s, "-l", "1"]).status()?;
    } else {
        tmux().args(["send-keys", "-t", &s, "Escape"]).status()?;
    }
    clear_asking(id);
    Ok(())
}

pub fn interrupt(id: &str) {
    let _ = tmux().args(["send-keys", "-t", &session(id), "Escape"]).status();
}

/// Runs a command in a terminal of its own (tmux, awak's server), apart from
/// any workspace: for programs that need a terminal (`claude --cloud`).
pub fn run_detached(id: &str, cwd: &str, env: &[(String, String)], cmd: &str) -> anyhow::Result<()> {
    let mut c = tmux();
    c.args(["new-session", "-d", "-s", &session(id), "-x", "200", "-y", "50", "-c", cwd]);
    for (k, v) in env {
        c.args(["-e", &format!("{k}={v}")]);
    }
    if !c.arg(cmd).status()?.success() {
        anyhow::bail!("could not open a terminal for {id}");
    }
    Ok(())
}

/// Ends a terminal started with run_detached.
pub fn kill(id: &str) {
    let _ = tmux().args(["kill-session", "-t", &session(id)]).status();
}

/// The visible screen plus some scrollback, as plain text.
pub fn capture(id: &str, lines: u32) -> String {
    tmux()
        .args(["capture-pane", "-p", "-J", "-t", &session(id), "-S", &format!("-{lines}")])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
        .unwrap_or_default()
}

/// Program and arguments that attach a terminal widget to the workspace.
pub fn attach_command(id: &str) -> (String, Vec<String>) {
    (tmux_bin(), vec!["-L".into(), SOCKET.into(), "attach-session".into(), "-t".into(), session(id)])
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

    #[test]
    fn a_permission_dialog_is_read_off_the_screen() {
        let screen = "Some output\n╭──────────────────────────────╮\n│ Bash command                 │\n│                              │\n│   gh pr merge 272 --merge    │\n│   Merge the PR               │\n│                              │\n│ Do you want to proceed?      │\n│ ❯ 1. Yes                     │\n│   2. Yes, and don't ask again│\n│   3. No (esc)                │\n╰──────────────────────────────╯";
        let what = permission_on(screen).unwrap();
        assert_eq!(what, "Bash command\ngh pr merge 272 --merge\nMerge the PR\nDo you want to proceed?");
        assert!(permission_on("❯ working on it\nDo you want to know more? I can explain.").is_none(), "not a dialog without its options");
    }
}
