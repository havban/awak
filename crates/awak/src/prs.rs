//! A pull request and its diff, read from GitHub's API with the user's GitHub
//! token (`GH_TOKEN`/`GITHUB_TOKEN`, else the GitHub CLI's login), so no
//! browser is needed: shown beside a chat when one of its PR links is
//! opened. Read only when opened; its files are kept until its head moves.

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value};

use crate::app::Shared;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pr {
    /// owner/name
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    /// open, closed or merged.
    pub state: String,
    pub draft: bool,
    pub additions: u64,
    pub deletions: u64,
    pub files: u64,
    /// Check runs on its head: (passed, failed, running); None: not read.
    pub checks: Option<(u32, u32, u32)>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileDiff {
    pub path: String,
    /// added, removed, modified, renamed, ...
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    /// None: binary, or too large for GitHub to show.
    pub patch: Option<String>,
    #[serde(default)]
    pub previous: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Hunk,
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// A file's patch as lines with their old and new line numbers.
pub fn lines(patch: &str) -> Vec<Line> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut out = vec![];
    for l in patch.lines() {
        if let Some(rest) = l.strip_prefix("@@") {
            // @@ -12,7 +12,9 @@ fn name
            let nums = |sign: char| {
                rest.split_whitespace().find_map(|p| p.strip_prefix(sign)).and_then(|p| p.split(',').next()?.parse::<u32>().ok()).unwrap_or(1)
            };
            old = nums('-');
            new = nums('+');
            out.push(Line { kind: Kind::Hunk, old: None, new: None, text: l.to_string() });
        } else if let Some(t) = l.strip_prefix('+') {
            out.push(Line { kind: Kind::Added, old: None, new: Some(new), text: t.to_string() });
            new += 1;
        } else if let Some(t) = l.strip_prefix('-') {
            out.push(Line { kind: Kind::Removed, old: Some(old), new: None, text: t.to_string() });
            old += 1;
        } else if l.starts_with('\\') {
            // "\ No newline at end of file"
            out.push(Line { kind: Kind::Hunk, old: None, new: None, text: l.to_string() });
        } else {
            let t = l.strip_prefix(' ').unwrap_or(l);
            out.push(Line { kind: Kind::Context, old: Some(old), new: Some(new), text: t.to_string() });
            old += 1;
            new += 1;
        }
    }
    out
}

/// The GitHub token: GH_TOKEN, GITHUB_TOKEN, else the GitHub CLI's.
pub(crate) async fn token(app: &Shared) -> anyhow::Result<String> {
    for k in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(t) = std::env::var(k)
            && !t.trim().is_empty()
        {
            return Ok(t.trim().to_string());
        }
    }
    let out = tokio::process::Command::new("gh").args(["auth", "token"]).env("PATH", &app.path).kill_on_drop(true).output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), out).await.context("gh auth token")?.context("gh auth token")?;
    let t = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || t.is_empty() {
        bail!("no GitHub token: sign in with `gh auth login`, or set GH_TOKEN");
    }
    Ok(t)
}

pub(crate) fn client() -> reqwest::Client {
    reqwest::Client::builder().user_agent(concat!("awak/", env!("CARGO_PKG_VERSION"))).timeout(std::time::Duration::from_secs(60)).build().unwrap_or_default()
}

/// GitHub's answer about a pull request or an issue, or why there is none. A
/// 404 is said in words: GitHub gives it for a wrong link and for no access.
pub(crate) fn found(r: reqwest::Response, repo: &str, number: u64) -> anyhow::Result<reqwest::Response> {
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        anyhow::bail!("not found: {repo}#{number}. The link may be wrong, or this GitHub account has no access to the repository.");
    }
    Ok(r.error_for_status()?)
}

/// A pull request's details and its checks (passed, failed, running).
pub async fn pr(app: &Shared, repo: &str, number: u64) -> anyhow::Result<Pr> {
    valid_repo(repo)?;
    let token = token(app).await?;
    let http = client();
    let get = |url: String| http.get(url).bearer_auth(&token).header("Accept", "application/vnd.github+json").send();
    let p: Value = found(get(format!("https://api.github.com/repos/{repo}/pulls/{number}")).await?, repo, number)?.json().await?;
    let mut pr = parse_pr(repo, &p);
    // Checks on its head: a failure here leaves them unknown, not an error.
    if let Ok(r) = get(format!("https://api.github.com/repos/{repo}/commits/{}/check-runs?per_page=100", pr.head)).await
        && let Ok(c) = r.error_for_status()
        && let Ok(c) = c.json::<Value>().await
    {
        pr.checks = Some(checks(&c));
    }
    Ok(pr)
}

/// A pull request from GitHub's REST answer.
pub fn parse_pr(repo: &str, p: &Value) -> Pr {
    let state = if p["merged"] == true || p["merged_at"].is_string() { "merged" } else { p["state"].as_str().unwrap_or("") };
    Pr {
        repo: repo.to_string(),
        number: p["number"].as_u64().unwrap_or(0),
        title: p["title"].as_str().unwrap_or("").to_string(),
        url: p["html_url"].as_str().unwrap_or("").to_string(),
        branch: p["head"]["ref"].as_str().unwrap_or("").to_string(),
        base: p["base"]["ref"].as_str().unwrap_or("").to_string(),
        head: p["head"]["sha"].as_str().unwrap_or("").to_string(),
        state: state.to_string(),
        draft: p["draft"].as_bool().unwrap_or(false),
        additions: p["additions"].as_u64().unwrap_or(0),
        deletions: p["deletions"].as_u64().unwrap_or(0),
        files: p["changed_files"].as_u64().unwrap_or(0),
        checks: None,
    }
}

/// Check runs counted: (passed, failed, running).
pub fn checks(c: &Value) -> (u32, u32, u32) {
    let mut n = (0, 0, 0);
    for r in c["check_runs"].as_array().into_iter().flatten() {
        match (r["status"].as_str().unwrap_or(""), r["conclusion"].as_str().unwrap_or("")) {
            ("completed", "success" | "neutral" | "skipped") => n.0 += 1,
            ("completed", _) => n.1 += 1,
            _ => n.2 += 1,
        }
    }
    n
}

pub(crate) fn valid_repo(repo: &str) -> anyhow::Result<()> {
    if repo.matches('/').count() != 1 || !repo.split('/').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))) {
        bail!("not a repository: {repo}");
    }
    Ok(())
}

/// A PR's changed files with their patches (GitHub shows up to 3,000).
pub async fn files(app: &Shared, repo: &str, number: u64) -> anyhow::Result<Vec<FileDiff>> {
    valid_repo(repo)?;
    let token = token(app).await?;
    let http = client();
    let mut out = vec![];
    for page in 1..=30 {
        let answer = http
            .get(format!("https://api.github.com/repos/{repo}/pulls/{number}/files?per_page=100&page={page}"))
            .bearer_auth(&token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        let list: Vec<FileDiff> = found(answer, repo, number)?
            .json::<Vec<Value>>()
            .await?
            .into_iter()
            .map(|f| FileDiff {
                path: f["filename"].as_str().unwrap_or("").to_string(),
                status: f["status"].as_str().unwrap_or("").to_string(),
                additions: f["additions"].as_u64().unwrap_or(0),
                deletions: f["deletions"].as_u64().unwrap_or(0),
                patch: f["patch"].as_str().map(str::to_string),
                previous: f["previous_filename"].as_str().map(str::to_string),
            })
            .collect();
        let n = list.len();
        out.extend(list);
        if n < 100 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_404_is_said_in_words() {
        let answer = |code: u16| reqwest::Response::from(axum::http::Response::builder().status(code).body("").unwrap());
        let e = found(answer(404), "acme/shop", 38).unwrap_err().to_string();
        assert!(e.starts_with("not found: acme/shop#38.") && e.contains("link may be wrong") && e.contains("no access"), "{e}");
        assert!(found(answer(500), "acme/shop", 38).unwrap_err().to_string().contains("500"));
        assert!(found(answer(200), "acme/shop", 38).is_ok());
    }

    #[test]
    fn a_patch_has_line_numbers() {
        let l = lines("@@ -10,4 +10,5 @@ fn main() {\n a\n-b\n+c\n+d\n e\n\\ No newline at end of file");
        assert_eq!(l[0].kind, Kind::Hunk);
        assert_eq!((l[1].kind, l[1].old, l[1].new, l[1].text.as_str()), (Kind::Context, Some(10), Some(10), "a"));
        assert_eq!((l[2].kind, l[2].old, l[2].new), (Kind::Removed, Some(11), None));
        assert_eq!((l[3].kind, l[3].old, l[3].new), (Kind::Added, None, Some(11)));
        assert_eq!((l[4].new, l[5].old, l[5].new), (Some(12), Some(12), Some(13)));
        assert_eq!(l[6].kind, Kind::Hunk);
    }

    #[test]
    fn a_pull_request_and_its_checks() {
        let p = json!({"number": 7, "title": "T", "html_url": "https://github.com/o/r/pull/7", "head": {"ref": "fix", "sha": "abc"}, "base": {"ref": "main"},
            "state": "closed", "merged_at": "2026-12-01T00:00:00Z", "draft": false, "additions": 3, "deletions": 1, "changed_files": 2});
        let pr = parse_pr("o/r", &p);
        assert_eq!((pr.state.as_str(), pr.branch.as_str(), pr.base.as_str(), pr.head.as_str(), pr.files), ("merged", "fix", "main", "abc", 2));
        let c = json!({"check_runs": [{"status": "completed", "conclusion": "success"}, {"status": "completed", "conclusion": "skipped"},
            {"status": "completed", "conclusion": "failure"}, {"status": "in_progress", "conclusion": null}]});
        assert_eq!(checks(&c), (2, 1, 1));
        assert!(valid_repo("o/r").is_ok() && valid_repo("o/r/../x").is_err() && valid_repo("o r/x").is_err());
    }
}
