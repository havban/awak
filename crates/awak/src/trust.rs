//! Claude's folder trust, asked in awak. Claude ignores a folder's own
//! settings (`.claude/settings.json`, `.mcp.json`) until its trust dialog
//! has been accepted there, per account; in `-p` mode it shows no dialog,
//! only an error when it ends. So when a chat starts in a folder with its
//! own settings that its account has not trusted, awak asks in the chat,
//! and on yes records the trust as the dialog would (`hasTrustDialogAccepted`
//! in the account's `.claude.json`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::app::Shared;

/// The account's `.claude.json`: in its config folder, or `~/.claude.json`
/// for the default login.
fn claude_json(app: &Shared, account: Option<&str>) -> PathBuf {
    match app.account_env(account).into_iter().find(|(k, _)| k == "CLAUDE_CONFIG_DIR").map(|(_, v)| v).or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok()) {
        Some(d) => PathBuf::from(d).join(".claude.json"),
        None => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude.json"),
    }
}

/// The folder, or one it is in, was trusted.
fn is_trusted(config: &Value, cwd: &Path) -> bool {
    cwd.ancestors().any(|d| config["projects"][d.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true)
}

/// Settings of its own that Claude would ignore there.
fn has_own_settings(cwd: &Path) -> bool {
    [".claude/settings.json", ".claude/settings.local.json", ".mcp.json"].iter().any(|f| cwd.join(f).is_file())
}

/// Before Claude starts in a chat: ask in the chat when its folder has its
/// own settings that its account has not trusted.
pub fn check(app: &Shared, id: &str) {
    let Some(w) = app.get(id) else { return };
    let cwd = PathBuf::from(crate::ops::expand(&w.cwd));
    let ask = has_own_settings(&cwd) && {
        let config = std::fs::read_to_string(claude_json(app, w.account.as_deref())).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
        !is_trusted(&config, &cwd)
    };
    if ask != w.ask_trust {
        app.update(id, |x| x.ask_trust = ask);
    }
}

/// The user trusts the chat's folder for its account: recorded as Claude's
/// dialog does; Claude restarts with the folder's settings when it is not
/// at work (else from its next start).
pub fn accept(app: &Shared, id: &str) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("no such workspace"))?;
    let cwd = crate::ops::expand(&w.cwd);
    trust_folder(app, w.account.as_deref(), &cwd)?;
    app.update(id, |x| x.ask_trust = false);
    let name = app.account(w.account.as_deref()).map(|a| a.name).unwrap_or_else(|| "Default".into());
    let idle = !matches!(w.status, crate::app::Status::Working | crate::app::Status::Waiting);
    if idle {
        crate::ops::stop(app, id);
    }
    let when = if idle { "from its next message" } else { "from its next start" };
    app.record(id, json!({"type": "awak_note", "text": format!("Trusted {cwd} for {name}: Claude uses this folder's settings {when}.")}));
    Ok(())
}

/// A job's worktree (`to`) is trusted for the account when its repository
/// (`from`) is: the same code, checked out elsewhere.
pub fn inherit(app: &Shared, account: Option<&str>, from: &str, to: &str) {
    let config = std::fs::read_to_string(claude_json(app, account)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
    if is_trusted(&config, Path::new(from))
        && !is_trusted(&config, Path::new(to))
        && let Err(e) = trust_folder(app, account, to)
    {
        tracing::warn!("trust {to}: {e:#}");
    }
}

/// Marks a folder as trusted for an account (Claude's "Do you trust this
/// folder?" answered yes), in the account's .claude.json.
pub fn trust_folder(app: &Shared, account: Option<&str>, cwd: &str) -> anyhow::Result<()> {
    let file = claude_json(app, account);
    let mut config: Value = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}));
    if !config["projects"].is_object() {
        config["projects"] = json!({});
    }
    let p = &mut config["projects"][cwd];
    if !p.is_object() {
        *p = json!({});
    }
    p["hasTrustDialogAccepted"] = json!(true);
    // Claude writes this file too: a whole new file, swapped in at once.
    let tmp = file.with_extension("json.awak-tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&config)?)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

/// Before a terminal Claude starts (Remote Control, the inbox on the phone):
/// its folder trusted for its account, or Claude's trust question takes the
/// message meant for it and answers "No, exit". Trusted already: fine.
/// awak's own folders (its data folder): trusted. Trusted on another
/// account (the user answered there; the chat moved accounts): the same
/// here. Else it says what to do.
pub fn for_terminal(app: &Shared, account: Option<&str>, cwd: &str) -> anyhow::Result<()> {
    let dir = PathBuf::from(crate::ops::expand(cwd));
    let trusted_on = |a: Option<&str>| {
        let config = std::fs::read_to_string(claude_json(app, a)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
        is_trusted(&config, &dir)
    };
    if trusted_on(account) {
        return Ok(());
    }
    let own = dir.starts_with(&app.data);
    let elsewhere = app.accounts().iter().any(|a| Some(a.id.as_str()) != account && trusted_on(Some(&a.id)));
    if own || elsewhere {
        return trust_folder(app, account, &dir.display().to_string());
    }
    let name = app.account(account).map(|a| a.name).unwrap_or_else(|| "Default".into());
    anyhow::bail!("{} is not trusted on the account {name} yet, so Claude would ask first and quit: open it as a chat once and trust it there (or in Claude on that account)", dir.display())
}

/// Not now: no more asking in this chat (until it starts somewhere else).
pub fn dismiss(app: &Shared, id: &str) {
    app.update(id, |x| x.ask_trust = false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_carries_trust_across_accounts() {
        let dir = crate::test_dir().join(format!("awak-trustterm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b, proj, other) = (dir.join("cfg-a"), dir.join("cfg-b"), dir.join("proj"), dir.join("other"));
        for d in [&a, &b, &proj, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Account a trusts the folder above proj (the user answered there).
        std::fs::write(a.join(".claude.json"), json!({"projects": {dir.display().to_string(): {"hasTrustDialogAccepted": true}}}).to_string()).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let acct = |id: &str, d: &Path| crate::app::Account { id: id.into(), name: id.into(), config_dir: d.display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("a", &a), acct("b", &b)], ..Default::default() });
        let trusts = |cfg: &Path, d: &Path| {
            let c: Value = std::fs::read_to_string(cfg.join(".claude.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            is_trusted(&c, d)
        };
        for_terminal(&app, Some("b"), &proj.display().to_string()).unwrap();
        assert!(trusts(&b, &proj), "carried over from account a");
        // awak's own folder (the inbox's): trusted.
        let own = dir.join("data").join("reviews");
        std::fs::create_dir_all(&own).unwrap();
        for_terminal(&app, Some("b"), &own.display().to_string()).unwrap();
        assert!(trusts(&b, &own));
        // Trusted nowhere: not trusted silently; it says so.
        let e = for_terminal(&app, Some("b"), "/opt/never-trusted-here").unwrap_err().to_string();
        assert!(e.contains("not trusted on the account b"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asks_once_then_trusts() {
        let dir = crate::test_dir().join(format!("awak-trust-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (cfg, proj) = (dir.join("cfg-work"), dir.join("proj"));
        std::fs::create_dir_all(proj.join(".claude")).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join(".claude.json"), r#"{"numStartups": 3, "projects": {"/elsewhere": {"hasTrustDialogAccepted": true}}}"#).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: cfg.display().to_string(), agent: Default::default() }],
            ..Default::default()
        });
        let now = chrono::Utc::now();
        let w: crate::app::Workspace = serde_json::from_value(json!({"id": "w1", "name": "chat", "cwd": proj.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "account": "work", "created_at": now, "updated_at": now})).unwrap();
        app.insert(w);
        check(&app, "w1");
        assert!(!app.get("w1").unwrap().ask_trust, "no settings of its own: nothing to ask");
        std::fs::write(proj.join(".claude/settings.json"), r#"{"permissions": {"allow": ["Bash(ls:*)"]}}"#).unwrap();
        check(&app, "w1");
        assert!(app.get("w1").unwrap().ask_trust, "its settings would be ignored: ask");
        accept(&app, "w1").unwrap();
        let config: Value = serde_json::from_str(&std::fs::read_to_string(cfg.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(config["projects"][proj.display().to_string().as_str()]["hasTrustDialogAccepted"], true);
        assert_eq!((config["numStartups"].as_u64(), config["projects"]["/elsewhere"]["hasTrustDialogAccepted"].as_bool()), (Some(3), Some(true)), "the rest kept");
        check(&app, "w1");
        assert!(!app.get("w1").unwrap().ask_trust, "trusted now");
        // A folder inside a trusted one is trusted too.
        std::fs::create_dir_all(proj.join("sub/.claude")).unwrap();
        std::fs::write(proj.join("sub/.claude/settings.json"), "{}").unwrap();
        app.update("w1", |w| w.cwd = proj.join("sub").display().to_string());
        check(&app, "w1");
        assert!(!app.get("w1").unwrap().ask_trust);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
