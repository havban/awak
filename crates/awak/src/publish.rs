//! Publishing an HTML page (a deck, a report) as a claude.ai Artifact.
//! Claude Code on this computer has no Artifact tool; Claude Code on the
//! web has. So awak keeps one cloud session per account (made once with
//! `claude --cloud`, which needs a terminal) and sends it each page with
//! `claude -p --cloud <session>`, the page on stdin. The user approves the
//! publish there (claude.ai asks every time), and the link shows in that
//! session and among their artifacts: `claude -p --cloud` only sends, so
//! awak does not get the link back.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail};

use crate::app::Shared;

/// Pages larger than this are refused: Claude reads the page whole.
const MAX_BYTES: u64 = 2_000_000;

fn sessions_path(app: &Shared) -> std::path::PathBuf {
    app.data.join("publisher.json")
}

fn sessions(app: &Shared) -> HashMap<String, String> {
    std::fs::read_to_string(sessions_path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// The cloud session id in `claude --cloud`'s screen ("View:
/// https://claude.ai/code/session_…").
pub fn session_in(screen: &str) -> Option<String> {
    let i = screen.find("claude.ai/code/session_")?;
    let rest = &screen[i + "claude.ai/code/".len()..];
    let id: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (id.len() > "session_".len()).then_some(id)
}

/// The account's publisher session: the saved one, or a new one.
async fn session(app: &Shared, account: &str, fresh: bool) -> anyhow::Result<String> {
    if !fresh && let Some(id) = sessions(app).get(account) {
        return Ok(id.clone());
    }
    // Not a git folder: nothing from here is copied into the cloud session.
    let dir = app.data.join("publisher");
    std::fs::create_dir_all(&dir)?;
    let dir = std::fs::canonicalize(&dir)?;
    // awak's own folder: Claude's "Do you trust this folder?" would stop it.
    crate::trust::trust_folder(app, Some(account), &dir.display().to_string())?;
    let term = format!("publisher-{}", account.replace(|c: char| !c.is_ascii_alphanumeric(), "-"));
    crate::term::kill(&term);
    let cmd = format!(
        "'{}' --cloud 'awak publisher: I will send you HTML pages to publish as private Artifacts. Wait for them.'; sleep 120",
        app.claude.replace('\'', "'\\''")
    );
    let mut env = app.account_env(Some(account));
    env.push(("PATH".into(), app.path.clone()));
    crate::term::run_detached(&term, &dir.display().to_string(), &env, &cmd)?;
    let mut found = None;
    for _ in 0..90 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let screen = crate::term::capture(&term, 200);
        if let Some(id) = session_in(&screen) {
            found = Some(id);
            break;
        }
        if screen.contains("Error:") {
            crate::term::kill(&term);
            bail!("claude --cloud: {}", screen.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("failed"));
        }
    }
    crate::term::kill(&term);
    let id = found.ok_or_else(|| anyhow!("claude --cloud did not start a cloud session (is this account signed in to claude.ai?)"))?;
    let mut all = sessions(app);
    all.insert(account.to_string(), id.clone());
    std::fs::write(sessions_path(app), serde_json::to_string_pretty(&all)?)?;
    Ok(id)
}

/// Sends `file` to the account's publisher session to publish. Returns the
/// session's link, where the user approves it and finds the artifact.
pub async fn publish(app: &Shared, file: &Path, title: Option<&str>, account: Option<&str>) -> anyhow::Result<String> {
    let meta = std::fs::metadata(file).map_err(|e| anyhow!("{}: {e}", file.display()))?;
    if meta.len() > MAX_BYTES {
        bail!("{} is {} KB; pages up to {} KB can be published (images as files, not embedded)", file.display(), meta.len() / 1000, MAX_BYTES / 1000);
    }
    let html = std::fs::read_to_string(file)?;
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "page.html".into());
    let title = title.map(str::to_string).unwrap_or_else(|| name.trim_end_matches(".html").replace(['-', '_'], " "));
    let account = account.filter(|a| !a.is_empty()).unwrap_or(crate::app::DEFAULT_ACCOUNT).to_string();
    let ask = format!(
        "Publish the HTML page below (from standard input, file {name}) as a private Artifact titled {title:?}: write it to a \
file in your scratchpad exactly as given, then publish that file (icon \"slides\" for a deck, else one that fits). If \
an artifact with this title was published earlier in this session, update it instead of making a new one. Reply with the \
link only."
    );
    for fresh in [false, true] {
        let id = session(app, &account, fresh).await?;
        let mut c = tokio::process::Command::new(&app.claude);
        c.args(["-p", "--cloud", &id, &ask])
            .envs(app.account_env(Some(&account)))
            .env("PATH", &app.path)
            .current_dir(app.data.join("publisher"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = c.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin.write_all(html.as_bytes()).await?;
        }
        let out = tokio::time::timeout(Duration::from_secs(120), child.wait_with_output()).await??;
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() && said.contains("Sent to cloud session") {
            return Ok(format!("https://claude.ai/code/{id}"));
        }
        // An archived or deleted session: once more with a new one.
        if fresh {
            bail!("could not send it to Claude on the web: {}", said.trim());
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_session() {
        let screen = "Created cloud session: Awak publisher\nView: https://claude.ai/code/session_01TXpgbndoa77FtKxtpv5CGq?from=cli&m=0\nResume with: …";
        assert_eq!(super::session_in(screen).as_deref(), Some("session_01TXpgbndoa77FtKxtpv5CGq"));
        assert_eq!(super::session_in("nothing yet"), None);
    }
}
