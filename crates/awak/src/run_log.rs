//! A log of the runs awak starts on Jenkins, where a team keeps one: an
//! empty commit for each on a branch of a repository (Settings: Run log,
//! "<repository> <branch>"), with what was sent. It never holds a run up:
//! one that cannot be written is a line in the review's chat.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};

/// "<repository> <branch>", checked; None: no log.
pub fn parse(s: &str) -> anyhow::Result<Option<(String, String)>> {
    let mut w = s.split_whitespace();
    let (repo, branch) = match (w.next(), w.next(), w.next()) {
        (None, ..) => return Ok(None),
        (Some(r), Some(b), None) => (r, b),
        _ => bail!("the run log is a repository and a branch, e.g. git@github.com:acme/runs.git log"),
    };
    // No other kinds: git has some that run commands (ext::).
    if !["git@", "ssh://", "https://"].iter().any(|p| repo.starts_with(p)) || repo.contains("::") {
        bail!("the run log's repository starts with git@, ssh:// or https://");
    }
    if branch.starts_with(['-', '/', '.']) || branch.contains("..") || !branch.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
        bail!("{branch} is not a branch name");
    }
    Ok(Some((repo.into(), branch.into())))
}

/// The commit's message: the first parameter's value as its subject, then
/// each parameter; one of several lines as it is.
pub fn message(params: &[(String, String)]) -> String {
    let mut parts = vec![params.first().and_then(|p| p.1.lines().next()).unwrap_or("run").to_string()];
    parts.push(params.iter().filter(|p| !p.1.contains('\n')).map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("\n"));
    parts.extend(params.iter().filter(|p| p.1.contains('\n')).map(|p| p.1.clone()));
    parts.retain(|p| !p.is_empty());
    parts.join("\n\n")
}

/// One at a time: they share the folder.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Adds the commit, in a small clone of its own (`dir`). A push that lost
/// to another one is made again on top of it; never forced.
pub async fn write(dir: PathBuf, path: &str, repo: &str, branch: &str, message: &str) -> anyhow::Result<()> {
    let _one = ONE.lock().await;
    tokio::time::timeout(Duration::from_secs(120), async {
        std::fs::create_dir_all(&dir)?;
        git(&dir, path, &["init", "-q"]).await?;
        let mut last = String::new();
        for n in 0..5u64 {
            tokio::time::sleep(Duration::from_secs(n)).await;
            git(&dir, path, &["fetch", "-q", "--depth", "1", repo, &format!("refs/heads/{branch}")]).await?;
            let head = git(&dir, path, &["rev-parse", "FETCH_HEAD"]).await?;
            let new = git(&dir, path, &["commit-tree", &format!("{head}^{{tree}}"), "-p", &head, "-m", message]).await?;
            match git(&dir, path, &["push", "-q", repo, &format!("{new}:refs/heads/{branch}")]).await {
                Ok(_) => return Ok(()),
                Err(e) => last = format!("{e:#}"),
            }
            if !["non-fast-forward", "fetch first", "cannot lock ref", "failed to update ref"].iter().any(|r| last.contains(r)) {
                break;
            }
        }
        bail!("{last}")
    })
    .await
    .context("it took longer than two minutes")?
}

async fn git(dir: &Path, path: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = tokio::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("PATH", path)
        // Nobody is there to answer.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !out.status.success() {
        bail!("git {}: {}", args[0], crate::app::shorten(&String::from_utf8_lossy(&out.stderr), 300));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_and_a_branch() {
        assert_eq!(parse(" ").unwrap(), None);
        assert_eq!(parse("git@github.com:acme/runs.git  log").unwrap(), Some(("git@github.com:acme/runs.git".into(), "log".into())));
        for bad in ["git@github.com:acme/runs.git", "ext::sh log", "--upload-pack=x log", "/tmp/x log", "https://x/y -f", "https://x/y a..b", "https://x/y a b"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let p = |n: &str, v: &str| (n.to_string(), v.to_string());
        assert_eq!(message(&[p("MODE", "REVIEW"), p("PROPS", "a=1\nb=2")]), "REVIEW\n\nMODE=REVIEW\n\na=1\nb=2");
    }

    /// Commits on top of what is there, its files untouched; several at once.
    #[tokio::test(flavor = "multi_thread")]
    async fn each_run_is_an_empty_commit() {
        let dir = crate::test_dir().join(format!("awak-runlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (origin, path) = (dir.join("origin"), std::env::var("PATH").unwrap());
        std::fs::create_dir_all(&origin).unwrap();
        let at = async |a: &[&str]| git(&origin, &path, a).await.unwrap();
        at(&["init", "-q", "-b", "log"]).await;
        std::fs::write(origin.join("README"), "runs").unwrap();
        for (k, v) in [("user.name", "Dana"), ("user.email", "dana@example.com")] {
            at(&["config", k, v]).await;
        }
        at(&["add", "."]).await;
        at(&["commit", "-qm", "start"]).await;
        at(&["checkout", "-q", "--detach"]).await;
        let repo = format!("file://{}", origin.display());
        // Two of awak's folders (two computers) at the same time.
        let mut all = vec![];
        for n in 0..4 {
            let d = dir.join(format!("clone{}", n % 2));
            std::fs::create_dir_all(&d).unwrap();
            git(&d, &path, &["init", "-q"]).await.unwrap();
            git(&d, &path, &["config", "user.name", "Dana"]).await.unwrap();
            git(&d, &path, &["config", "user.email", "dana@example.com"]).await.unwrap();
            let (repo, path) = (repo.clone(), path.clone());
            all.push(tokio::spawn(async move { write(d, &path, &repo, "log", &format!("run {n}")).await }));
        }
        for a in all {
            a.await.unwrap().unwrap();
        }
        assert_eq!(at(&["rev-list", "--count", "log"]).await, "5");
        assert_eq!(at(&["ls-tree", "--name-only", "log"]).await, "README");
        assert!(write(dir.join("clone0"), &path, &repo, "none", "x").await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
