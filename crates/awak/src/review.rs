//! Reviews that approve once the author has fixed what they found: the
//! `review-approve` skill reviews a pull request; with nothing blocking it
//! approves, else it posts the findings and awak watches the PR, telling
//! the chat that reviewed it when the author pushes, until it is approved,
//! merged or closed. Every round is kept (data/reviews.json) with the Jira
//! ticket that logged it, so the daily log (a schedule) reports each round
//! once, a skipped day's in the next.

use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::Shared;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Being reviewed (first time, or again after the author pushed).
    Reviewing,
    /// Blocking findings posted: awak watches for the author's fixes.
    WaitingFix,
    Approved,
    /// Reviewed without approving (the user's own PR, or comments only).
    Commented,
    /// Merged or closed before it was approved.
    Closed,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Round {
    pub id: String,
    pub at: DateTime<Utc>,
    /// approved, changes, commented or own.
    pub verdict: String,
    pub findings: u32,
    pub summary: String,
    /// The Jira ticket this round was logged in.
    #[serde(default)]
    pub logged_in: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Review {
    pub url: String,
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    /// The chat that reviews it (told when the PR changes).
    #[serde(default)]
    pub workspace: Option<String>,
    pub state: State,
    /// The PR's head commit when the findings were posted.
    #[serde(default)]
    pub head: Option<String>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub rounds: Vec<Round>,
}

fn path(app: &Shared) -> std::path::PathBuf {
    app.data.join("reviews.json")
}

pub fn load(app: &Shared) -> Vec<Review> {
    std::fs::read_to_string(path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(app: &Shared, list: &[Review]) -> anyhow::Result<()> {
    let tmp = path(app).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(list)?)?;
    std::fs::rename(tmp, path(app))?;
    Ok(())
}

/// owner/repo and number of a GitHub pull request link.
pub fn parse_pr(url: &str) -> Option<(String, u64)> {
    let after = url.split("://").nth(1)?;
    let p: Vec<&str> = after.split(['?', '#']).next()?.split('/').collect();
    if p.first() != Some(&"github.com") || p.get(3) != Some(&"pull") {
        return None;
    }
    Some((format!("{}/{}", p[1], p[2]), p.get(4)?.parse().ok()?))
}

/// The PR's facts from GitHub (`gh`): title, author, head commit, state.
async fn pr_view(app: &Shared, repo: &str, number: u64) -> anyhow::Result<Value> {
    let out = tokio::process::Command::new("gh")
        .args(["pr", "view", &number.to_string(), "-R", repo, "--json", "title,author,headRefOid,state"])
        .env("PATH", &app.path)
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(60), out).await??;
    if !out.status.success() {
        bail!("gh pr view {repo}#{number}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

/// A review starts (or starts again): the PR is registered, with the chat
/// that reviews it.
pub async fn start(app: &Shared, url: &str, workspace: Option<String>) -> anyhow::Result<Review> {
    let (repo, number) = parse_pr(url).ok_or_else(|| anyhow!("not a GitHub pull request link: {url}"))?;
    let facts = pr_view(app, &repo, number).await.unwrap_or(Value::Null);
    let canonical = format!("https://github.com/{repo}/pull/{number}");
    let mut list = load(app);
    let now = Utc::now();
    let r = match list.iter_mut().find(|r| r.url == canonical) {
        Some(r) => {
            r.state = State::Reviewing;
            r.updated_at = now;
            if workspace.is_some() {
                r.workspace = workspace;
            }
            r.clone()
        }
        None => {
            let r = Review {
                url: canonical,
                repo,
                number,
                title: facts["title"].as_str().unwrap_or("").to_string(),
                author: facts["author"]["login"].as_str().unwrap_or("").to_string(),
                workspace,
                state: State::Reviewing,
                head: facts["headRefOid"].as_str().map(str::to_string),
                started_at: now,
                updated_at: now,
                rounds: vec![],
            };
            list.push(r.clone());
            r
        }
    };
    save(app, &list)?;
    Ok(r)
}

/// A review round's outcome. `changes` leaves the PR watched for the
/// author's fixes (from its current head commit).
pub async fn result(app: &Shared, url: &str, verdict: &str, findings: u32, summary: &str) -> anyhow::Result<Review> {
    let (repo, number) = parse_pr(url).ok_or_else(|| anyhow!("not a GitHub pull request link: {url}"))?;
    let state = match verdict {
        "approved" => State::Approved,
        "changes" => State::WaitingFix,
        "commented" | "own" => State::Commented,
        v => bail!("verdict {v:?}: approved, changes, commented or own"),
    };
    let head = if state == State::WaitingFix { pr_view(app, &repo, number).await.ok().and_then(|f| f["headRefOid"].as_str().map(str::to_string)) } else { None };
    let canonical = format!("https://github.com/{repo}/pull/{number}");
    let mut list = load(app);
    let now = Utc::now();
    if !list.iter().any(|r| r.url == canonical) {
        drop(list);
        start(app, url, None).await?;
        list = load(app);
    }
    let r = list.iter_mut().find(|r| r.url == canonical).expect("just started");
    r.state = state;
    r.updated_at = now;
    if head.is_some() {
        r.head = head;
    }
    r.rounds.push(Round {
        id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
        at: now,
        verdict: verdict.to_string(),
        findings,
        summary: summary.trim().to_string(),
        logged_in: None,
    });
    let r = r.clone();
    save(app, &list)?;
    Ok(r)
}

/// The rounds no Jira ticket has logged yet, as a report for one: a table
/// and, last, the line with their ids (for `logged`). None: nothing to log.
pub fn report(app: &Shared) -> Option<String> {
    let list = load(app);
    let mut rows = vec![];
    let mut ids = vec![];
    for r in &list {
        for round in r.rounds.iter().filter(|x| x.logged_in.is_none()) {
            ids.push(round.id.clone());
            let when = round.at.with_timezone(&Local).format("%a %d %b %H:%M");
            let verdict = match round.verdict.as_str() {
                "approved" => "approved",
                "changes" => "changes asked",
                "own" => "own PR, commented",
                _ => "commented",
            };
            let summary = round.summary.replace(['\n', '|'], " ");
            rows.push(format!(
                "| [{}#{}]({}) {} | {} | {} | {} | {} | {} |",
                r.repo.rsplit('/').next().unwrap_or(&r.repo),
                r.number,
                r.url,
                r.title.replace('|', " "),
                if r.author.is_empty() { "?" } else { &r.author },
                verdict,
                round.findings,
                when,
                crate::app::shorten(&summary, 160),
            ));
        }
    }
    if rows.is_empty() {
        return None;
    }
    let prs: std::collections::HashSet<&str> = list.iter().filter(|r| r.rounds.iter().any(|x| x.logged_in.is_none())).map(|r| r.url.as_str()).collect();
    let approved = list.iter().filter(|r| r.state == State::Approved && r.rounds.iter().any(|x| x.logged_in.is_none())).count();
    let waiting = list.iter().filter(|r| r.state == State::WaitingFix).count();
    Some(format!(
        "{} review rounds on {} pull requests: {approved} approved, {waiting} waiting for the author's fixes.\n\n\
| Pull request | Author | Verdict | Findings | When | Summary |\n|---|---|---|---|---|---|\n{}\n\nRound ids: {}",
        rows.len(),
        prs.len(),
        rows.join("\n"),
        ids.join(",")
    ))
}

/// Marks rounds as logged in a Jira ticket.
pub fn logged(app: &Shared, ticket: &str, ids: &[String]) -> anyhow::Result<usize> {
    let mut list = load(app);
    let mut n = 0;
    for r in list.iter_mut() {
        for round in r.rounds.iter_mut().filter(|x| ids.contains(&x.id) && x.logged_in.is_none()) {
            round.logged_in = Some(ticket.to_string());
            n += 1;
        }
    }
    save(app, &list)?;
    Ok(n)
}

/// Watches the PRs waiting for fixes: when the author pushes, the chat that
/// reviewed it is told to review again; merged or closed ends the watch.
pub async fn run(app: Shared) {
    install_skill(&app);
    // Each minute the daily log follows Settings; every five, the PRs.
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    for n in 0u64.. {
        tick.tick().await;
        if let Err(e) = ensure_daily_log(&app).await {
            tracing::warn!("daily review log: {e:#}");
        }
        if n % 5 == 0 {
            check(&app).await;
        }
    }
}

pub async fn check(app: &Shared) {
    let waiting: Vec<Review> = load(app).into_iter().filter(|r| r.state == State::WaitingFix).collect();
    for r in waiting {
        let Ok(f) = pr_view(app, &r.repo, r.number).await else { continue };
        let head = f["headRefOid"].as_str().map(str::to_string);
        let state = f["state"].as_str().unwrap_or("");
        if state == "MERGED" || state == "CLOSED" {
            update(app, &r.url, |x| x.state = State::Closed);
            app.notify(r.workspace.as_deref(), "Review closed".into(), format!("{} was {} before approval", r.url, state.to_lowercase()));
            continue;
        }
        if head.is_none() || head == r.head {
            continue;
        }
        update(app, &r.url, |x| {
            x.state = State::Reviewing;
            x.head = head.clone();
        });
        let text = format!(
            "[awak review] {} has new commits ({} → {}). Review it again with the review-approve skill: check whether your \
open findings are fixed and whether the new changes add problems; approve if nothing blocking is left, else post what \
is still open; then record it with `awak review result`.",
            r.url,
            r.head.as_deref().map(|h| &h[..h.len().min(7)]).unwrap_or("?"),
            head.as_deref().map(|h| &h[..h.len().min(7)]).unwrap_or("?"),
        );
        match r.workspace.as_deref().filter(|w| app.get(w).is_some()) {
            Some(w) => {
                let _ = crate::ops::deliver(app, w, &text, Some("awak review")).await;
            }
            None => app.notify(None, "A PR was updated".into(), format!("{} has new commits; its review chat is gone", r.url)),
        }
    }
}

fn update(app: &Shared, url: &str, f: impl FnOnce(&mut Review)) {
    let mut list = load(app);
    if let Some(r) = list.iter_mut().find(|r| r.url == url) {
        f(r);
        r.updated_at = Utc::now();
    }
    let _ = save(app, &list);
}

/// The skill every account's Claude gets (written at start, kept current).
pub const SKILL: &str = include_str!("../../../skills/review-approve/SKILL.md");

/// Installs the review-approve skill for the default login and every
/// account (each has its own Claude config folder).
pub fn install_skill(app: &Shared) {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs = vec![std::path::PathBuf::from(&home).join(".claude")];
    dirs.extend(app.accounts().into_iter().filter(|a| !a.config_dir.is_empty()).map(|a| std::path::PathBuf::from(a.config_dir)));
    for d in dirs {
        let f = d.join("skills/review-approve/SKILL.md");
        if std::fs::read_to_string(&f).ok().as_deref() != Some(SKILL) {
            let _ = std::fs::create_dir_all(f.parent().unwrap()).and_then(|_| std::fs::write(&f, SKILL));
        }
    }
}

const LOG_SCHEDULE: &str = "Daily review log";
const LOG_CHAT: &str = "review-log";

/// The daily Jira log, when it is on in Settings (with a project): a chat for it
/// (in the home folder, Auto mode) and a schedule (weekdays at the time
/// set). Without a project, the schedule is turned off.
pub async fn ensure_daily_log(app: &Shared) -> anyhow::Result<()> {
    let s = app.settings();
    let project = if s.review_log { s.jira_project.trim().to_uppercase() } else { String::new() };
    let existing = app.schedules.lock().unwrap().iter().find(|x| x.name == LOG_SCHEDULE).cloned();
    if project.is_empty() {
        if existing.as_ref().is_some_and(|x| x.enabled) {
            app.schedules.lock().unwrap().iter_mut().filter(|x| x.name == LOG_SCHEDULE).for_each(|x| x.enabled = false);
            app.save_schedules();
        }
        return Ok(());
    }
    let ws = match app.resolve(LOG_CHAT) {
        Some(w) => w,
        None => {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            crate::ops::create(app, crate::ops::NewWs {
                name: Some(LOG_CHAT.into()),
                cwd: home,
                kind: Some(crate::app::Kind::Chat),
                permission_mode: Some("auto".into()),
                ..Default::default()
            })
            .await?
        }
    };
    let (h, m) = s.review_log_time.split_once(':').unwrap_or(("17", "30"));
    let cron = format!("{} {} * * 1-5", m.trim().parse::<u32>().unwrap_or(30), h.trim().parse::<u32>().unwrap_or(17));
    let prompt = daily_prompt(&project);
    let changed = existing.as_ref().is_none_or(|x| x.cron != cron || x.prompt != prompt || x.workspace != ws.id || !x.enabled);
    if changed {
        let sched = crate::sched::Schedule {
            id: existing.as_ref().map_or_else(|| uuid::Uuid::new_v4().simple().to_string()[..8].to_string(), |x| x.id.clone()),
            name: LOG_SCHEDULE.into(),
            next_run: crate::sched::next_after(&cron, Utc::now()),
            cron,
            workspace: ws.id,
            prompt,
            enabled: true,
            last_run: existing.as_ref().and_then(|x| x.last_run),
            last_error: None,
        };
        {
            let mut list = app.schedules.lock().unwrap();
            list.retain(|x| x.name != LOG_SCHEDULE);
            list.push(sched);
        }
        app.save_schedules();
    }
    Ok(())
}

fn daily_prompt(project: &str) -> String {
    format!(
        "Daily code review log. Run `awak review report`. If it says there is nothing to log, reply \"Nothing to log today\" and \
stop. Otherwise create a Jira ticket in project {project}: summary \"Code review log {{today's date}}\", the report as its \
description (without its last \"Round ids\" line), assigned to me; then move it to Done. Use the Jira access you have (a Jira \
skill or command line if one is installed, else Jira's REST API with the credentials in your environment). Then run \
`awak review logged <ticket key> <the ids from the report's Round ids line>` so those rounds are not logged again, and \
reply with the ticket as a link. If creating the ticket fails, say why and do not run `awak review logged`: the rounds \
then go into the next day's log."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_links() {
        assert_eq!(parse_pr("https://github.com/acme/web-app/pull/219/changes"), Some(("acme/web-app".into(), 219)));
        assert_eq!(parse_pr("https://github.com/a/b/issues/3"), None);
    }

    /// Rounds go into the report until a ticket logs them; a skipped day's
    /// go into the next report; logged ones never again.
    #[tokio::test(flavor = "multi_thread")]
    async fn rounds_are_logged_once() {
        let dir = std::env::temp_dir().join(format!("awak-review-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // No gh here: the facts stay empty, the rounds are kept all the same.
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        assert!(report(&app).is_none(), "nothing yet");
        start(&app, "https://github.com/a/b/pull/7/changes", Some("w1".into())).await.unwrap();
        result(&app, "https://github.com/a/b/pull/7", "changes", 2, "Null check missing in parse()").await.unwrap();
        let r = &load(&app)[0];
        assert_eq!((r.state, r.workspace.as_deref(), r.rounds.len()), (State::WaitingFix, Some("w1"), 1));

        // The day's log is skipped; the next day the fix is approved.
        result(&app, "https://github.com/a/b/pull/7", "approved", 0, "Fixed; approved").await.unwrap();
        result(&app, "https://github.com/a/c/pull/9", "approved", 0, "Clean").await.unwrap();
        let rep = report(&app).unwrap();
        assert!(rep.starts_with("3 review rounds on 2 pull requests"), "{rep}");
        let ids: Vec<String> = rep.lines().last().unwrap().trim_start_matches("Round ids: ").split(',').map(str::to_string).collect();
        assert_eq!(ids.len(), 3, "the skipped day's round too");
        assert_eq!(logged(&app, "PROJ-1", &ids).unwrap(), 3);
        assert!(report(&app).is_none(), "logged: not again");
        result(&app, "https://github.com/a/c/pull/10", "own", 1, "My own PR").await.unwrap();
        assert!(report(&app).unwrap().starts_with("1 review rounds on 1 pull requests"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
