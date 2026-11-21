//! Terminal workspaces: Claude's own TUI running in tmux on a private
//! socket, so it keeps running when awak quits. The window shows it with a
//! terminal widget attached to the tmux session.

use std::process::Command;
use std::sync::OnceLock;

use serde_json::json;

use crate::app::{Shared, Status, Workspace};

const SOCKET: &str = "awak";

fn session(id: &str) -> String {
    format!("awak-{id}")
}

static TMUX: OnceLock<Option<String>> = OnceLock::new();

/// Finds tmux on the given PATH (Homebrew's folders are not on the PATH of
/// apps started from Finder).
pub fn init(path: &str) {
    let found = path
        .split(':')
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"])
        .map(|d| std::path::Path::new(d).join("tmux"))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string());
    let _ = TMUX.set(found);
}

pub fn available() -> bool {
    TMUX.get().is_some_and(Option::is_some)
}

fn tmux_bin() -> String {
    TMUX.get().cloned().flatten().unwrap_or_else(|| "tmux".into())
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
    json!({"hooks": {
        "UserPromptSubmit": h("prompt"),
        "PreToolUse": h("tool"),
        "Notification": h("notification"),
        "Stop": h("stop"),
        "SessionStart": h("start"),
    }})
    .to_string()
}

pub fn start(app: &Shared, w: &Workspace) -> anyhow::Result<()> {
    if alive(&w.id) {
        return Ok(());
    }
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
    let st = c.status()?;
    if !st.success() {
        anyhow::bail!("tmux new-session failed");
    }
    let _ = tmux().args(["set-option", "-t", &session(&w.id), "status", "off"]).status();
    app.update(&w.id, |w| w.status = Status::Idle);
    Ok(())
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
        // Give the TUI time to draw its input box.
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
    let s = session(&w.id);
    let buf = format!("awak-{}", w.id);
    tmux().args(["set-buffer", "-b", &buf, "--", text]).status()?;
    tmux().args(["paste-buffer", "-p", "-d", "-b", &buf, "-t", &s]).status()?;
    std::thread::sleep(std::time::Duration::from_millis(300));
    tmux().args(["send-keys", "-t", &s, "Enter"]).status()?;
    Ok(())
}

pub fn interrupt(id: &str) {
    let _ = tmux().args(["send-keys", "-t", &session(id), "Escape"]).status();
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
