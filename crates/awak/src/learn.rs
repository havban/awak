//! Learning from repetitive work: when the same objective comes back in
//! several repositories ("upgrade the HTTP client to 1.x" in a third
//! service), awak says so, and offers to learn it: one agent turn reads
//! what the finished runs did (from awak's own records: the commands that
//! ran, the files written, the git diff, the final reply, each capped) and
//! drafts a playbook, scripts for the mechanical part and a skill. The user
//! reviews the draft and saves it; the run dialog then offers the
//! repositories left, on the crew worker model, so the rest costs less.
//!
//! Finding the repeats needs no AI: objectives (a job's title and the start
//! of its instructions, a chat's first prompt) become word sets with the
//! repositories' names taken out, and those alike enough are one group.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::{Kind, Shared, Status, shorten};
use crate::crew::Column;
use crate::playbooks::{self, Learned};

/// How alike two objectives must be (shared words / all words).
pub const SIMILAR: f64 = 0.5;
/// A group is worth learning once it was done this often…
pub const MIN_TIMES: usize = 3;
/// …and finished at least this often (something to learn from).
pub const MIN_DONE: usize = 2;
/// The learning prompt's evidence: per finished run, and in all.
const EVIDENCE_EACH: usize = 6000;
const EVIDENCE_ALL: usize = 18000;

/// One piece of work done before: a crew job or a chat.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub id: String,
    /// "job" or "chat".
    pub kind: String,
    pub title: String,
    /// What was asked (a job's instructions, a chat's first prompt).
    pub prompt: String,
    pub repo: String,
    pub finished: bool,
    pub usd: f64,
    pub tokens: u64,
    pub at: DateTime<Utc>,
    pub ended: Option<DateTime<Utc>>,
    /// The chat whose log shows the work.
    pub log: Option<String>,
    pub result: String,
}

/// Lowercase words of an objective, without the repositories' names,
/// filler words, numbers alone or links and paths.
pub fn words(text: &str, repos: &[String]) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "a", "an", "the", "to", "in", "of", "for", "and", "or", "on", "with", "this", "that", "it", "its", "is", "be", "are", "please", "can", "you", "we",
        "our", "my", "me", "i", "from", "at", "by", "as", "into", "do", "then", "so", "also", "all", "repo", "repository", "project", "service", "work",
        "folder", "there", "here", "should", "would", "could", "will", "just", "make", "sure",
    ];
    let mut t = text.to_lowercase();
    // Repository names first, longest first, so "shop-api" goes before "shop".
    let mut names: Vec<String> = repos.iter().filter_map(|r| Path::new(r).file_name().map(|n| n.to_string_lossy().to_lowercase())).filter(|n| n.len() >= 2).collect();
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    names.dedup();
    for n in names {
        t = t.replace(&n, " ");
    }
    t.split_whitespace()
        .filter(|w| !w.contains("://") && !w.contains('/'))
        .flat_map(|w| w.split(|c: char| !(c.is_alphanumeric() || c == '.')).map(str::to_string).collect::<Vec<_>>())
        .map(|w| w.trim_matches('.').to_string())
        .filter(|w| w.len() >= 2 && !STOP.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

/// Shared words over all words (0 to 1).
pub fn similarity(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let all = a.union(b).count();
    if all == 0 { 0.0 } else { a.intersection(b).count() as f64 / all as f64 }
}

/// The text compared: a title and the start of what was asked.
fn objective(r: &Record) -> String {
    let p: String = r.prompt.chars().take(200).collect();
    if r.title == r.prompt || r.prompt.starts_with(&r.title) { p } else { format!("{} {p}", r.title) }
}

/// Groups of alike work, oldest first; each starts with its first record
/// (its key), and a record joins the first group whose first is alike.
pub fn groups(records: &[Record]) -> Vec<Vec<Record>> {
    let repos: Vec<String> = records.iter().map(|r| r.repo.clone()).collect();
    let mut sorted: Vec<&Record> = records.iter().collect();
    sorted.sort_by_key(|r| r.at);
    let mut out: Vec<(BTreeSet<String>, Vec<Record>)> = vec![];
    for r in sorted {
        let w = words(&objective(r), &repos);
        if w.len() < 2 {
            continue;
        }
        match out.iter_mut().find(|(a, _)| similarity(a, &w) >= SIMILAR) {
            Some((_, g)) => g.push(r.clone()),
            None => out.push((w, vec![r.clone()])),
        }
    }
    out.into_iter().map(|(_, g)| g).collect()
}

/// Repositories next to these (git folders in the same parent folders),
/// not these, at most `cap`.
pub fn siblings(repos: &[String], cap: usize) -> Vec<String> {
    let mut parents: Vec<PathBuf> = repos.iter().filter_map(|r| Path::new(r).parent().map(Path::to_path_buf)).collect();
    parents.sort();
    parents.dedup();
    let mut out = vec![];
    for p in parents {
        let Ok(rd) = std::fs::read_dir(&p) else { continue };
        let mut found: Vec<String> = rd.flatten().map(|e| e.path()).filter(|d| d.join(".git").exists()).map(|d| d.display().to_string()).filter(|d| !repos.contains(d)).collect();
        found.sort();
        for d in found {
            if out.len() >= cap {
                return out;
            }
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

/// What awak remembers about a group: dismissed, told, learning, learned.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Seen {
    key: String,
    #[serde(default)]
    dismissed: bool,
    #[serde(default)]
    notified: bool,
    /// The chat learning it.
    #[serde(default)]
    learning: Option<String>,
    /// The playbook it became.
    #[serde(default)]
    playbook: Option<String>,
}

fn seen_path(app: &Shared) -> PathBuf {
    app.data.join("repeats.json")
}

fn seen(app: &Shared) -> Vec<Seen> {
    crate::app::read_json(&seen_path(app)).unwrap_or_default()
}

fn set_seen(app: &Shared, key: &str, f: impl FnOnce(&mut Seen)) {
    let mut list = seen(app);
    let i = match list.iter().position(|s| s.key == key) {
        Some(i) => i,
        None => {
            list.push(Seen { key: key.to_string(), ..Seen::default() });
            list.len() - 1
        }
    };
    f(&mut list[i]);
    crate::app::write_json(&seen_path(app), &list);
}

/// Repetitive work worth learning.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Suggestion {
    /// Its first record's id: stays the same as the group grows.
    pub key: String,
    pub title: String,
    /// The repositories it was done in, first to last.
    pub repos: Vec<String>,
    pub times: usize,
    pub finished: usize,
    /// Per finished run, on average.
    pub usd_each: f64,
    pub tokens_each: u64,
    /// Repositories that could be next: the group's unfinished ones, then
    /// git folders beside the ones done.
    pub remaining: Vec<String>,
    /// The records (ids), for learning.
    pub members: Vec<String>,
    /// The chat learning it now.
    #[serde(default)]
    pub learning: Option<String>,
    /// A draft from it waits for review.
    #[serde(default)]
    pub draft: Option<String>,
    /// What the views say (`line`).
    #[serde(default)]
    pub text: String,
}

impl Suggestion {
    /// "You've done “…” in 3 repos (≈ $4.10, 52k tokens each). 27 similar repos left?"
    pub fn line(&self) -> String {
        let n = self.repos.len();
        let place = if n > 1 { format!("in {n} repos") } else { format!("{} times", self.times) };
        let cost = if self.usd_each > 0.0 {
            format!(" (≈ ${:.2}, {} tokens each)", self.usd_each, crate::savings::k_tokens(self.tokens_each))
        } else {
            String::new()
        };
        let left = match self.remaining.len() {
            0 => String::new(),
            1 => " 1 similar repo left?".into(),
            k => format!(" {k} similar repos left?"),
        };
        format!("You've done “{}” {place}{cost}.{left}", shorten(&self.title, 80))
    }
}

/// The work awak has records of: crew jobs (not a playbook's: that is
/// learned already) and chats with their first prompt.
pub fn records(app: &Shared) -> Vec<Record> {
    let ws = app.list();
    let cost = |id: Option<&str>| id.and_then(|i| ws.iter().find(|w| w.id == i)).map(|w| (w.api_usd, w.tokens_in + w.tokens_out)).unwrap_or_default();
    let crews = app.crews.lock().unwrap().clone();
    let mut out = vec![];
    for j in app.jobs.lock().unwrap().iter().filter(|j| j.run.is_none()) {
        let crew_cwd = crews.iter().find(|c| c.id == j.crew).map(|c| crate::ops::expand(&c.cwd)).unwrap_or_default();
        // `awak new` in another folder says so first ("Work in <dir>.").
        let (repo, prompt) = match (&j.cwd, j.prompt.strip_prefix("Work in ").and_then(|r| r.split_once(".\n\n"))) {
            (Some(c), _) => (c.clone(), j.prompt.clone()),
            (None, Some((dir, rest))) => (dir.to_string(), rest.to_string()),
            (None, None) => (crew_cwd, j.prompt.clone()),
        };
        let (usd, tokens) = cost(j.worker.as_deref());
        out.push(Record {
            id: j.id.clone(),
            kind: "job".into(),
            title: j.title.clone(),
            prompt,
            repo,
            finished: j.column == Column::Done && !j.failed,
            usd,
            tokens,
            at: j.created_at,
            ended: j.finished_at,
            log: j.worker.clone(),
            result: j.result.clone(),
        });
    }
    let since = Utc::now() - chrono::Duration::days(90);
    let mut chats: Vec<&crate::app::Workspace> = ws
        .iter()
        .filter(|w| w.kind == Kind::Chat && w.job.is_none() && w.crew.is_none() && !w.review && !w.oneshot && w.name != crate::review::INBOX_CHAT && w.created_at > since)
        .collect();
    chats.sort_by_key(|w| std::cmp::Reverse(w.updated_at));
    for w in chats.into_iter().take(300) {
        let Some((first, _)) = app.prompts(&w.id).into_iter().next() else { continue };
        out.push(Record {
            id: w.id.clone(),
            kind: "chat".into(),
            // What was asked says more than the chat's name.
            title: shorten(first.lines().next().unwrap_or(&w.name).trim(), 80),
            prompt: first.clone(),
            repo: crate::ops::expand(&w.cwd),
            finished: !matches!(w.status, Status::Working | Status::Waiting | Status::Error) && !w.preview.is_empty(),
            usd: w.api_usd,
            tokens: w.tokens_in + w.tokens_out,
            at: w.created_at,
            ended: Some(w.updated_at),
            log: Some(w.id.clone()),
            result: w.preview.clone(),
        });
    }
    out
}

/// The groups worth learning, from these records (none dismissed or
/// learned already).
pub fn detect(app: &Shared, records: &[Record]) -> Vec<Suggestion> {
    let seen = seen(app);
    let drafts = drafts(app);
    let mut out = vec![];
    for g in groups(records) {
        let done: Vec<&Record> = g.iter().filter(|r| r.finished).collect();
        if g.len() < MIN_TIMES || done.len() < MIN_DONE {
            continue;
        }
        let key = g[0].id.clone();
        let s = seen.iter().find(|s| s.key == key);
        if s.is_some_and(|s| s.dismissed || s.playbook.is_some()) {
            continue;
        }
        let mut repos: Vec<String> = vec![];
        for r in &g {
            if !repos.contains(&r.repo) {
                repos.push(r.repo.clone());
            }
        }
        let done_repos: Vec<String> = done.iter().map(|r| r.repo.clone()).collect();
        let mut remaining: Vec<String> = g.iter().filter(|r| !r.finished && !done_repos.contains(&r.repo)).map(|r| r.repo.clone()).collect();
        remaining.dedup();
        for d in siblings(&repos, 200) {
            if !remaining.contains(&d) {
                remaining.push(d);
            }
        }
        let k = done.len().max(1);
        out.push(Suggestion {
            key: key.clone(),
            title: g[0].title.clone(),
            repos,
            times: g.len(),
            finished: done.len(),
            usd_each: done.iter().map(|r| r.usd).sum::<f64>() / k as f64,
            tokens_each: done.iter().map(|r| r.tokens).sum::<u64>() / k as u64,
            remaining,
            members: g.iter().map(|r| r.id.clone()).collect(),
            learning: s.and_then(|s| s.learning.clone()).filter(|w| app.get(w).is_some()),
            draft: drafts.iter().find(|d| d.key.as_deref() == Some(key.as_str())).map(|d| d.id.clone()),
            text: String::new(),
        });
    }
    for s in out.iter_mut() {
        s.text = s.line();
    }
    out
}

/// What was computed last, per data folder (records read logs and files).
static CACHE: Mutex<Vec<(PathBuf, Instant, Vec<Suggestion>)>> = Mutex::new(vec![]);

/// The suggestions now (computed at most every 20 s; `refresh` does it now).
pub fn suggestions(app: &Shared) -> Vec<Suggestion> {
    if let Some((_, at, list)) = CACHE.lock().unwrap().iter().find(|(d, _, _)| *d == app.data)
        && at.elapsed() < Duration::from_secs(20)
    {
        return list.clone();
    }
    refresh(app)
}

pub fn refresh(app: &Shared) -> Vec<Suggestion> {
    let list = detect(app, &records(app));
    let mut c = CACHE.lock().unwrap();
    c.retain(|(d, _, _)| *d != app.data);
    c.push((app.data.clone(), Instant::now(), list.clone()));
    list
}

/// New suggestions are told once (a notification); the views hear of any
/// change. Returns the suggestions.
pub fn check(app: &Shared) -> Vec<Suggestion> {
    let before: Vec<Suggestion> = CACHE.lock().unwrap().iter().find(|(d, _, _)| *d == app.data).map(|x| x.2.clone()).unwrap_or_default();
    let list = refresh(app);
    let told: Vec<String> = seen(app).into_iter().filter(|s| s.notified).map(|s| s.key).collect();
    for s in list.iter().filter(|s| !told.contains(&s.key)) {
        set_seen(app, &s.key, |x| x.notified = true);
        app.notify(None, "Repetitive work".into(), format!("{} Learn it once and run the rest cheaper: Knowledge → Playbooks.", s.line()));
    }
    if list != before {
        playbooks::changed(app);
    }
    list
}

pub fn dismiss(app: &Shared, key: &str) {
    set_seen(app, key, |s| s.dismissed = true);
    refresh(app);
    playbooks::changed(app);
}

/// Checks for repetitive work every minute.
pub async fn run(app: Shared) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    loop {
        tick.tick().await;
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || check(&a)).await;
    }
}

// ---------- learning ----------

/// Commands and files from a chat's log (its tool calls).
fn tools_of(app: &Shared, ws: &str) -> (Vec<String>, Vec<String>) {
    let mut cmds: Vec<String> = vec![];
    let mut files: Vec<String> = vec![];
    for ev in app.events(ws, 5000) {
        if ev["type"] != "assistant" {
            continue;
        }
        for b in ev["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
            let input = &b["input"];
            match b["name"].as_str().unwrap_or("") {
                "Bash" => {
                    let c = shorten(input["command"].as_str().unwrap_or("").trim(), 200);
                    if !c.is_empty() && !cmds.contains(&c) {
                        cmds.push(c);
                    }
                }
                "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
                    let f = input["file_path"].as_str().or(input["notebook_path"].as_str()).unwrap_or("").to_string();
                    if !f.is_empty() && !files.contains(&f) {
                        files.push(f);
                    }
                }
                _ => {}
            }
        }
    }
    (cmds, files)
}

fn git(repo: &str, args: &[&str]) -> String {
    std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// What one finished run did, from awak's records, at most `EVIDENCE_EACH`
/// characters: what was asked, the commands, the files, the diff, the reply.
pub fn evidence(app: &Shared, r: &Record) -> String {
    let mut t = format!("### {} — {} (a {})\n\nAsked: {}\n", r.repo, r.title, r.kind, shorten(&r.prompt, 1200));
    if let Some(ws) = &r.log {
        let (cmds, files) = tools_of(app, ws);
        if !cmds.is_empty() {
            let n = cmds.len();
            t.push_str(&format!("\nCommands run ({n}):\n"));
            for c in cmds.iter().take(40) {
                t.push_str(&format!("- `{c}`\n"));
            }
        }
        if !files.is_empty() {
            t.push_str("\nFiles written:\n");
            for f in files.iter().take(40) {
                let rel = f.strip_prefix(&format!("{}/", r.repo)).unwrap_or(f);
                t.push_str(&format!("- {rel}\n"));
            }
        }
    }
    if Path::new(&r.repo).join(".git").exists() {
        let since = (r.at - chrono::Duration::minutes(1)).to_rfc3339();
        let until = (r.ended.unwrap_or_else(Utc::now) + chrono::Duration::minutes(5)).to_rfc3339();
        let log = git(&r.repo, &["log", &format!("--since={since}"), &format!("--until={until}"), "--format=%h %s", "--stat"]);
        if !log.is_empty() {
            t.push_str(&format!("\nCommits meanwhile:\n```\n{}\n```\n", shorten(&log, 1200)));
            let patch = git(&r.repo, &["log", &format!("--since={since}"), &format!("--until={until}"), "-p", "--format=%h"]);
            t.push_str(&format!("\nTheir diff (start):\n```diff\n{}\n```\n", shorten(&patch, 2500)));
        } else {
            let diff = git(&r.repo, &["diff", "HEAD"]);
            if !diff.is_empty() {
                t.push_str(&format!("\nNot committed yet (start of the diff):\n```diff\n{}\n```\n", shorten(&diff, 2500)));
            }
        }
    }
    if !r.result.trim().is_empty() {
        t.push_str(&format!("\nFinal reply: {}\n", shorten(r.result.trim(), 1200)));
    }
    shorten(&t, EVIDENCE_EACH)
}

/// The one turn that learns a group: the evidence of up to three finished
/// runs, and what to hand back. Capped in size.
pub fn prompt(app: &Shared, s: &Suggestion) -> String {
    let all = records(app);
    let mut done: Vec<&Record> = all.iter().filter(|r| s.members.contains(&r.id) && r.finished).collect();
    done.sort_by_key(|r| std::cmp::Reverse(r.ended.unwrap_or(r.at)));
    let mut ev = String::new();
    for r in done.into_iter().take(3) {
        let e = evidence(app, r);
        if ev.len() + e.len() > EVIDENCE_ALL {
            break;
        }
        ev.push_str(&e);
        ev.push('\n');
    }
    let left = match s.remaining.len() {
        0 => "more repositories".to_string(),
        n => format!("{n} more repositories"),
    };
    format!(
        "The same work was done {times} times, in {repos}: \"{title}\". It is coming up in {left}. Learn it, so the rest is cheaper: a script does the mechanical part and an agent on a smaller model only does and checks what needs judgement.

What each finished run did (from awak's records):

{ev}
Draft a playbook from it. Write these files in a new temporary folder:

1. `playbook.md`, in awak's playbook format:
   ```
   ---
   name: <lowercase-words-with-hyphens>
   description: <one sentence: what it does, when to use it>
   param.<name>: <what the value is> | <default, if any>
   ---
   <context for the agent: the goal, what to watch for>

   ## <step title>
   @run: <a shell command awak runs itself in the repository, optional>
   @gate   (optional: wait for the user's OK first)
   <what the agent does in this step; empty when the command alone does it>
   ```
   `{{repo}}`, `{{repo_name}}` and `{{scripts}}` (this playbook's scripts folder) are filled in by awak; declare every other `{{name}}` you use as a param. Make what changed between the runs (versions, names) parameters. Put a check step at the end (build and tests), and a gate before anything that pushes, publishes or deploys.
2. `scripts/<name>.sh` (or another language the repositories have) for the mechanical part, when the runs show one: the same edits, codemods or commands each time. A step runs it with `@run: sh {{scripts}}/<name>.sh …`. Make the scripts safe to run twice, and let them fail loudly.
3. Optionally `SKILL.md` (frontmatter `name` and `description`, then `## Steps`, `## Pitfalls`, `## Check`) with what an agent must know that does not fit a script: the pitfalls the runs hit and how they were fixed.

Leave the model out: awak recommends one. Never put passwords, tokens or keys in these files; use placeholders. Do not run the playbook or change the repositories. When the files are written, run `awak playbook draft --dir <that folder>`: awak shows the draft to me to review. Then tell me in two lines what it automates and what is left to the agent.",
        times = s.times,
        repos = s.repos.iter().map(|r| Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.clone())).collect::<Vec<_>>().join(", "),
        title = s.title,
    )
}

/// What learning costs, roughly: (prompt tokens, API price of the turn),
/// on the model new chats use.
pub fn estimate(app: &Shared, prompt: &str) -> (u64, f64) {
    let tokens = (prompt.len() / 4) as u64;
    // The turn reads the prompt, the agent's own instructions and what it
    // looks at, and writes the draft.
    let usd = crate::cost::turn_usd(&app.settings().model, tokens + 20_000, 0, 60_000, 6_000);
    (tokens, usd)
}

/// Starts learning a group: one chat in a repository it was done in, with
/// the learning prompt. The user asked for it (the cost is shown first).
pub async fn learn(app: &Shared, key: &str) -> anyhow::Result<crate::app::Workspace> {
    let s = refresh(app).into_iter().find(|s| s.key == key).ok_or_else(|| anyhow!("that suggestion is gone"))?;
    if let Some(w) = s.learning.as_deref().and_then(|w| app.get(w)) {
        return Ok(w);
    }
    let a = app.clone();
    let s2 = s.clone();
    let text = tokio::task::spawn_blocking(move || prompt(&a, &s2)).await?;
    let all = records(app);
    let cwd = all.iter().filter(|r| s.members.contains(&r.id) && r.finished).map(|r| r.repo.clone()).find(|r| Path::new(r).is_dir()).ok_or_else(|| anyhow!("none of its repositories is here any more"))?;
    let slug: String = s.title.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.split('-').filter(|p| !p.is_empty()).take(5).collect::<Vec<_>>().join("-");
    let w = crate::ops::create(app, crate::ops::NewWs { name: Some(format!("learn-{slug}")), cwd, kind: Some(Kind::Chat), ..crate::ops::NewWs::default() }).await?;
    set_seen(app, key, |x| x.learning = Some(w.id.clone()));
    crate::ops::deliver(app, &w.id, &text, Some("awak")).await?;
    refresh(app);
    playbooks::changed(app);
    Ok(w)
}

// ---------- drafts ----------

/// A playbook drafted by learning, waiting for the user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Its playbook.md.
    pub text: String,
    /// Its scripts: (file name, text).
    #[serde(default)]
    pub scripts: Vec<(String, String)>,
    /// Its SKILL.md, if it has one.
    #[serde(default)]
    pub skill: Option<String>,
    /// The chat that drafted it, and its name.
    pub workspace: String,
    #[serde(default)]
    pub chat: String,
    /// The suggestion it learned.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub learned: Option<Learned>,
    /// Repositories left to do.
    #[serde(default)]
    pub todo: Vec<String>,
    /// The model recommended for the rest (the crew worker model).
    #[serde(default)]
    pub model: Option<String>,
    /// Why, in a line.
    #[serde(default)]
    pub recommend: String,
    pub at: DateTime<Utc>,
}

fn drafts_path(app: &Shared) -> PathBuf {
    app.data.join("playbook-drafts.json")
}

pub fn drafts(app: &Shared) -> Vec<Draft> {
    crate::app::read_json(&drafts_path(app)).unwrap_or_default()
}

fn save_drafts(app: &Shared, list: &[Draft]) {
    crate::app::write_json(&drafts_path(app), &list);
    refresh(app);
    playbooks::changed(app);
}

/// The model awak recommends for the repositories left, and why.
pub fn recommend(app: &Shared, scripted: bool) -> (Option<String>, String) {
    let m = app.settings().crew_worker_model.trim().to_string();
    let how = if scripted { "its scripts do the mechanical part, so the agent only does the rest and checks it" } else { "the steps are spelled out now" };
    if m.is_empty() {
        (None, format!("Run the rest on a smaller model: {how}. Set a crew worker model in Settings → Crew, or pick a model in the run dialog."))
    } else {
        (Some(m), format!("Run the rest on the crew worker model: {how}."))
    }
}

/// A chat hands over a drafted playbook (`awak playbook draft --dir`).
pub fn propose(app: &Shared, key: &str, dir: &Path) -> anyhow::Result<String> {
    let w = app.resolve(key).ok_or_else(|| anyhow!("no workspace named {key}"))?;
    let files = playbooks::read_bundle(dir)?;
    let text = |n: &str| files.iter().find(|(x, _)| x == n).map(|(_, b)| String::from_utf8_lossy(b).into_owned());
    let md = text("playbook.md").unwrap_or_default();
    let p = playbooks::parse(&md).map_err(|e| anyhow!("playbook.md has problems; fix them and hand it over again:\n{e}"))?;
    for (n, b) in &files {
        if let Some(what) = crate::skills::secret_in(&String::from_utf8_lossy(b)) {
            bail!("{n} seems to hold {what}; take it out (use a placeholder) and hand it over again");
        }
    }
    let scripts: Vec<(String, String)> = files.iter().filter_map(|(n, b)| n.strip_prefix("scripts/").map(|s| (s.to_string(), String::from_utf8_lossy(b).into_owned()))).collect();
    let skill = text("SKILL.md");
    if let Some(s) = &skill {
        let (name, description) = crate::skills::front(s);
        if !crate::skills::valid_name(&name) || description.is_empty() {
            bail!("SKILL.md needs frontmatter with a `name` (lowercase words with hyphens) and a `description`");
        }
    }
    // Which suggestion it learned: the one this chat was started for.
    let learning = seen(app).into_iter().find(|s| s.learning.as_deref() == Some(w.id.as_str())).map(|s| s.key);
    let sugg = learning.as_ref().and_then(|k| refresh(app).into_iter().find(|s| &s.key == k));
    let all = records(app);
    let learned = sugg.as_ref().map(|s| Learned {
        from: all.iter().filter(|r| s.members.contains(&r.id) && r.finished).map(|r| r.repo.clone()).collect(),
        usd: s.usd_each,
        tokens: s.tokens_each,
    });
    let (model, recommend) = recommend(app, !scripts.is_empty() || p.steps.iter().any(|s| s.run.is_some()));
    let mut list = drafts(app);
    list.retain(|d| !(d.name == p.name && d.workspace == w.id));
    list.push(Draft {
        id: crate::pagewatch::new_id(),
        name: p.name.clone(),
        description: p.description.clone(),
        text: md,
        scripts,
        skill,
        workspace: w.id.clone(),
        chat: w.name.clone(),
        key: learning,
        learned,
        todo: sugg.map(|s| s.remaining).unwrap_or_default(),
        model,
        recommend,
        at: Utc::now(),
    });
    save_drafts(app, &list);
    app.notify(Some(&w.id), format!("Playbook drafted: {}", p.name), "Open Knowledge → Playbooks to review it and save it.".into());
    Ok(format!("Handed to the user: the playbook \"{}\" waits on awak's Playbooks page for review.", p.name))
}

/// Saves a draft (as reviewed: `text` replaces its playbook.md) as a
/// playbook with its scripts; its skill goes to the Skills page as a draft
/// too. The suggestion it came from is done.
pub fn save_draft(app: &Shared, id: &str, text: Option<&str>) -> anyhow::Result<playbooks::Playbook> {
    let mut list = drafts(app);
    let i = list.iter().position(|d| d.id == id).ok_or_else(|| anyhow!("that draft is gone"))?;
    let d = list[i].clone();
    let mut p = playbooks::parse(text.unwrap_or(&d.text))?;
    // What learning knows goes in its front matter, unless the review set it.
    if p.learned.is_none() {
        p.learned = d.learned.clone();
    }
    if p.todo.is_empty() {
        p.todo = d.todo.clone();
    }
    if p.model.is_none() {
        p.model = d.model.clone();
    }
    let mut files = vec![("playbook.md".to_string(), playbooks::to_markdown(&p).into_bytes())];
    for (n, t) in &d.scripts {
        if playbooks::plain_name(n) {
            files.push((format!("scripts/{n}"), t.clone().into_bytes()));
        }
    }
    if let Some(s) = &d.skill {
        files.push(("SKILL.md".into(), s.clone().into_bytes()));
    }
    let saved = playbooks::write_bundle(&app.data, &files, false)?;
    if let Some(s) = &d.skill
        && app.get(&d.workspace).is_some()
    {
        // Also offered as a Claude Code skill, to save on the Skills page.
        let _ = crate::skills::propose(app, &d.workspace, s);
    }
    if let Some(k) = &d.key {
        set_seen(app, k, |x| x.playbook = Some(saved.name.clone()));
    }
    list.remove(i);
    save_drafts(app, &list);
    Ok(saved)
}

pub fn discard_draft(app: &Shared, id: &str) {
    let mut list = drafts(app);
    list.retain(|d| d.id != id);
    save_drafts(app, &list);
}

/// For `awak playbook suggestions`.
pub fn to_json(s: &Suggestion) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    v["line"] = Value::String(s.line());
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(id: &str, title: &str, repo: &Path, done: bool, worker: &str, hours_ago: i64) -> crate::crew::Job {
        let at = Utc::now() - chrono::Duration::hours(hours_ago);
        serde_json::from_value(json!({"id": id, "crew": "c1", "title": title, "prompt": format!("{title}. Run the tests after."),
            "column": if done { "done" } else { "backlog" }, "worker": worker, "result": "Upgraded and the tests pass.",
            "cwd": repo.display().to_string(), "created_at": at, "finished_at": if done { Some(at + chrono::Duration::minutes(20)) } else { None }}))
        .unwrap()
    }

    fn chat(app: &Shared, id: &str, cwd: &Path, usd: f64) {
        let now = Utc::now();
        let mut w: crate::app::Workspace = serde_json::from_value(json!({"id": id, "name": id, "cwd": cwd.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now, "oneshot": true, "job": "x"})).unwrap();
        w.api_usd = usd;
        w.tokens_in = 40_000;
        w.tokens_out = 12_000;
        app.insert(w);
    }

    #[test]
    fn words_leave_out_repository_names() {
        let repos = vec!["/src/shop-api".to_string(), "/src/shop".to_string()];
        let w = words("Upgrade axios to 1.x in shop-api (see https://example.com/x and src/a.rs), ticket 4411", &repos);
        assert_eq!(w.into_iter().collect::<Vec<_>>(), ["axios", "see", "ticket", "upgrade", "1.x"].iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
        let a = words("Upgrade axios to 1.x in shop", &repos);
        let b = words("upgrade Axios to 1.x in shop-api", &repos);
        assert_eq!(similarity(&a, &b), 1.0, "the same once the names are out");
        assert!(similarity(&a, &words("Fix the login page typo", &repos)) < SIMILAR);
    }

    #[test]
    fn repetitive_work_is_found_learned_and_saved() {
        let dir = crate::test_dir().join(format!("awak-learn-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let repos: Vec<PathBuf> = ["shop", "shop-api", "billing", "search", "mail"].iter().map(|r| src.join(r)).collect();
        for r in &repos {
            std::fs::create_dir_all(r.join(".git")).unwrap();
        }
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        app.save_settings(crate::app::Settings { crew_worker_model: "small".into(), ..Default::default() });
        // Two alike jobs finished and an unrelated one: not enough yet.
        chat(&app, "w1", &repos[0], 1.0);
        chat(&app, "w2", &repos[1], 3.0);
        app.record("w1", json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "npm install axios@1"}},
            {"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": repos[0].join("src/http.js").display().to_string(), "old_string": "a", "new_string": "b"}}]}}));
        {
            let mut jobs = app.jobs.lock().unwrap();
            jobs.push(job("j1", "Upgrade axios to 1.x in shop", &repos[0], true, "w1", 50));
            jobs.push(job("j2", "Upgrade axios to 1.x in shop-api", &repos[1], true, "w2", 40));
            jobs.push(job("j9", "Fix the login page typo", &repos[0], true, "", 30));
        }
        assert!(refresh(&app).is_empty(), "twice is not a pattern yet");
        // A third time (still queued): now it is.
        app.jobs.lock().unwrap().push(job("j3", "upgrade Axios to 1.x in billing", &repos[2], false, "", 10));
        let mut bus = app.tx.subscribe();
        let list = check(&app);
        assert_eq!(list.len(), 1);
        let s = &list[0];
        assert_eq!((s.key.as_str(), s.times, s.finished), ("j1", 3, 2));
        assert_eq!(s.members, ["j1", "j2", "j3"], "the unrelated job is not in it");
        assert!((s.usd_each - 2.0).abs() < 1e-9 && s.tokens_each == 52_000);
        // What is left: the queued one, then the git folders beside them.
        let left: Vec<&str> = s.remaining.iter().map(|r| r.rsplit('/').next().unwrap()).collect();
        assert_eq!(left, ["billing", "mail", "search"]);
        assert_eq!(s.line(), "You've done “Upgrade axios to 1.x in shop” in 3 repos (≈ $2.00, 52k tokens each). 3 similar repos left?");
        // Told once.
        let told = |bus: &mut tokio::sync::broadcast::Receiver<crate::app::Out>| {
            let mut n = 0;
            while let Ok(o) = bus.try_recv() {
                if let crate::app::Out::Notify { title, .. } = o
                    && title == "Repetitive work"
                {
                    n += 1;
                }
            }
            n
        };
        assert_eq!(told(&mut bus), 1);
        check(&app);
        assert_eq!(told(&mut bus), 0, "the suggestion is told once");

        // The learning prompt: from awak's records, capped.
        let big = "x".repeat(50_000);
        app.jobs.lock().unwrap().iter_mut().find(|j| j.id == "j2").unwrap().result = big.clone();
        let p = prompt(&app, s);
        assert!(p.contains("npm install axios@1") && p.contains("- src/http.js") && p.contains("awak playbook draft --dir"), "{p}");
        assert!(p.contains("### ") && p.len() < EVIDENCE_ALL + 4000, "capped: {}", p.len());
        let (tokens, usd) = estimate(&app, &p);
        assert!(tokens > 0 && usd > 0.0);

        // The learning chat hands over a draft: playbook, script and skill.
        chat(&app, "learner", &repos[0], 0.0);
        set_seen(&app, "j1", |x| x.learning = Some("learner".into()));
        let d = dir.join("draft");
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        std::fs::write(d.join("playbook.md"), "---\nname: upgrade-axios\ndescription: Upgrades axios to a new major version.\nparam.version: The version | 1\n---\n## Upgrade\n@run: sh {scripts}/bump.sh {version}\n\n## Check\nRun the tests and fix what broke.\n").unwrap();
        std::fs::write(d.join("scripts/bump.sh"), "npm install axios@$1\n").unwrap();
        std::fs::write(d.join("SKILL.md"), "---\nname: upgrade-axios\ndescription: Upgrading axios. Use when asked to upgrade axios.\n---\n## Pitfalls\n- interceptors changed\n").unwrap();
        std::fs::write(d.join("scripts/leak.sh"), "TOKEN=ghp_abc\n").unwrap();
        assert!(propose(&app, "learner", &d).unwrap_err().to_string().contains("GitHub token"));
        std::fs::remove_file(d.join("scripts/leak.sh")).unwrap();
        assert!(propose(&app, "learner", &d).unwrap().contains("Playbooks page"));
        let dr = drafts(&app);
        assert_eq!(dr.len(), 1);
        assert_eq!((dr[0].key.as_deref(), dr[0].model.as_deref()), (Some("j1"), Some("small")), "the crew worker model is recommended");
        assert_eq!(dr[0].learned.as_ref().unwrap().from.len(), 2);
        assert_eq!(refresh(&app)[0].draft.as_deref(), Some(dr[0].id.as_str()));
        // Saved: the playbook with its script, its skill offered too; the suggestion is done.
        let saved = save_draft(&app, &dr[0].id, None).unwrap();
        assert_eq!((saved.scripts.clone(), saved.has_skill, saved.model.as_deref()), (vec!["bump.sh".to_string()], true, Some("small")));
        assert!((saved.learned.as_ref().unwrap().usd - 2.0).abs() < 1e-9);
        assert_eq!(crate::skills::drafts(&app).iter().map(|x| x.name.clone()).collect::<Vec<_>>(), ["upgrade-axios"]);
        assert!(refresh(&app).is_empty() && drafts(&app).is_empty());
        // The run dialog ticks the repositories left.
        let pre: Vec<String> = crate::playbooks::preselect(&app, &saved).iter().map(|r| r.rsplit('/').next().unwrap().to_string()).collect();
        assert_eq!(pre, ["billing", "mail", "search"]);

        // Dismissed: gone for good.
        for (i, r) in repos.iter().enumerate().take(3) {
            app.jobs.lock().unwrap().push(job(&format!("k{i}"), "Rotate the logs config", r, true, "", 5 - i as i64));
        }
        assert_eq!(refresh(&app).len(), 1);
        dismiss(&app, "k0");
        assert!(refresh(&app).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
