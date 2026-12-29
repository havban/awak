//! Reviews that run on Jenkins instead of in their chat (Settings: Reviews
//! run on). awak starts the review job (jenkins.rs), watches the run (no
//! Claude turn while it waits), and wakes the review's chat once, when it
//! has succeeded.
//!
//! One loop (`run`) does all of it, a step at a time, from what
//! reviews.json says: each step is saved before it is taken, so a restart
//! goes on where it was, and a run that may have started is looked for,
//! never just started again. One that cannot give a review (rejected,
//! unreachable, failed twice, cancelled) waits for the user: awak never
//! reviews locally by itself instead.

use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::Shared;
use crate::jenkins::{Build, Fail, Job, Queued};
use crate::review::Review;

/// A run still going after this long (hours) needs the user.
const TOO_LONG: i64 = 3;
/// Jenkins not reachable for this long (minutes): before a run, during one.
const NO_START: i64 = 3;
const NO_ANSWER: i64 = 30;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum On {
    Local,
    Jenkins,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// To be started (or an earlier run found) at the next look.
    Queued,
    /// Being sent to Jenkins. Found so after a restart: it may have started.
    Sending,
    Running,
    /// Its result went to the chat (or the review is a local one).
    Done,
    /// No review came of it: the user picks (`note` says why).
    Failed,
    /// Stopped by the user: to be cancelled on Jenkins.
    Cancel,
    Stopped,
}

/// Where a review runs, and how that is going.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Run {
    pub on: On,
    pub phase: Phase,
    /// Its place in Jenkins' queue, then its page.
    #[serde(default)]
    pub queue: Option<String>,
    #[serde(default)]
    pub link: Option<String>,
    /// The commit it reviews; None: not known.
    #[serde(default)]
    pub head: Option<String>,
    /// Runs started so far (a failed one is tried once more).
    #[serde(default)]
    pub tries: u8,
    /// Started by someone else: never cancelled by awak.
    #[serde(default)]
    pub shared: bool,
    /// It was sent, but whether Jenkins started it is not known.
    #[serde(default)]
    pub unsure: bool,
    /// Why it runs here, or why no review came of it.
    #[serde(default)]
    pub note: Option<String>,
    pub at: DateTime<Utc>,
    /// The last time Jenkins answered about it.
    #[serde(default)]
    pub seen: Option<DateTime<Utc>>,
    /// The review's run before this one (its page, and the commit).
    #[serde(default)]
    pub before: Option<(String, String)>,
}

impl Run {
    fn new(on: On, phase: Phase, note: Option<String>) -> Self {
        Run { on, phase, queue: None, link: None, head: None, tries: 0, shared: false, unsure: false, note, at: Utc::now(), seen: None, before: None }
    }

    /// To be started on Jenkins, after `last`.
    fn next(last: Option<&Run>) -> Self {
        let before = last.and_then(|r| r.link.clone().zip(r.head.clone()).or(r.before.clone()));
        Run { before, ..Run::new(On::Jenkins, Phase::Queued, None) }
    }

    pub fn local(note: Option<&str>) -> Self {
        Run::new(On::Local, Phase::Done, note.map(str::to_string))
    }

    /// Waiting for Jenkins: nothing for the chat to do yet.
    pub fn waiting(&self) -> bool {
        self.on == On::Jenkins && matches!(self.phase, Phase::Queued | Phase::Sending | Phase::Running)
    }

    /// The user must pick: Jenkins again, or a local review.
    pub fn asks(&self) -> bool {
        self.on == On::Jenkins && self.phase == Phase::Failed
    }

    /// For the Reviews list, e.g. "Jenkins · running".
    pub fn label(&self) -> &'static str {
        match (self.on, self.phase) {
            (On::Local, _) => "Local",
            (_, Phase::Queued | Phase::Sending) => "Jenkins · starting",
            (_, Phase::Running) if self.link.is_none() => "Jenkins · in the queue",
            (_, Phase::Running) => "Jenkins · running",
            (_, Phase::Done) => "Jenkins",
            (_, Phase::Failed) => "Jenkins · needs you",
            (_, Phase::Cancel | Phase::Stopped) => "Jenkins · stopped",
        }
    }
}

/// Where a new review goes, from Settings. With no Jenkins job set, a
/// local review, which says so; one that is set but does not work is
/// another matter: that run fails, and the user is asked.
pub async fn pick(app: &Shared, last: Option<&Run>) -> Run {
    let s = app.settings();
    if s.review_runner != "jenkins" {
        return Run::local(None);
    }
    let env = tokio::task::spawn_blocking(|| crate::jenkins::env(false)).await.unwrap_or_default();
    if crate::jenkins::job(&s, &env).is_empty() {
        Run::local(Some("no Jenkins job is set in Settings"))
    } else {
        Run::next(last)
    }
}

/// The job's parameters for a pull request.
fn params(app: &Shared, r: &Review, base: &str, head: &str, me: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let s = app.settings();
    let (own, others) = whose(&r.author, me);
    crate::jenkins::params(
        &s.jenkins_review_params,
        &[("pr_url", &r.url), ("repo", &r.repo), ("number", &r.number.to_string()), ("base", base), ("head", head), ("model", &s.jenkins_review_model), ("effort", &s.jenkins_review_effort), ("own", own), ("others", others)],
    )
}

/// {own} and {others}: "true" for the user's own PRs, and for someone
/// else's. Not known whose it is: neither, as a job may push where one is true.
fn whose(author: &str, me: Option<&str>) -> (&'static str, &'static str) {
    match me.filter(|m| !m.is_empty() && !author.is_empty()) {
        Some(m) if m.eq_ignore_ascii_case(author) => ("true", "false"),
        Some(_) => ("false", "true"),
        None => ("false", "false"),
    }
}

/// Changes a review's run, if it is still the one (and in the phase) the
/// caller acted on: the user may have stopped or restarted it meanwhile.
fn change(app: &Shared, r: &Review, from: Phase, f: impl FnOnce(&mut Run)) -> bool {
    let at = r.run.as_ref().map(|x| x.at);
    let mut done = false;
    crate::review::update(app, &r.url, |x| {
        if let Some(run) = x.run.as_mut().filter(|n| Some(n.at) == at && n.phase == from) {
            f(run);
            done = true;
        }
    });
    done
}

/// Watches the reviews' runs.
pub async fn run(app: Shared) {
    recover(&app);
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        look(&app).await;
    }
}

/// A run being sent when awak stopped: it may have started.
fn recover(app: &Shared) {
    for r in crate::review::load(app) {
        change(app, &r, Phase::Sending, unsure);
    }
}

fn unsure(x: &mut Run) {
    x.phase = Phase::Queued;
    x.unsure = true;
    x.seen = Some(Utc::now());
}

/// One look at every review's run.
pub async fn look(app: &Shared) {
    for r in crate::review::load(app) {
        let Some(run) = r.run.as_ref().filter(|x| x.on == On::Jenkins) else { continue };
        // Paused: its result waits until it is resumed.
        let busy = run.phase == Phase::Cancel || (!r.paused && matches!(run.phase, Phase::Queued | Phase::Running));
        if !busy {
            continue;
        }
        let job = match Job::from_settings(app, false).await {
            Ok(j) => j,
            Err(e) => {
                fail(app, &r, run.phase, &e.to_string());
                continue;
            }
        };
        match run.phase {
            Phase::Cancel => cancel(app, &job, &r, run).await,
            Phase::Queued => begin(app, &job, &r, run).await,
            _ => watch(app, &job, &r, run).await,
        }
    }
}

async fn cancel(app: &Shared, job: &Job, r: &Review, run: &Run) {
    if let Err(e) = job.cancel(run.queue.as_deref(), run.link.as_deref()).await {
        if matches!(e, Fail::Away(_)) && minutes(run.at) < 24 * 60 {
            return;
        }
        app.notify(r.workspace.as_deref(), "Jenkins run not cancelled".into(), format!("{}: {e}", r.url));
    }
    change(app, r, Phase::Cancel, |x| x.phase = Phase::Stopped);
}

fn minutes(since: DateTime<Utc>) -> i64 {
    (Utc::now() - since).num_minutes()
}

/// The PR's run: one that is there already for its head commit, else a
/// new one.
async fn begin(app: &Shared, job: &Job, r: &Review, run: &Run) {
    let Some((base, head)) = crate::review::ends_of(app, r).await else {
        if minutes(run.at) >= NO_START {
            fail(app, r, Phase::Queued, "GitHub did not say what the pull request's newest commit is (is gh signed in?)");
        }
        return;
    };
    // Only reviews: a job may do other work for a PR too (fix it, say), told
    // apart by a parameter that is the same for every review.
    let fixed: Vec<(String, String)> = crate::jenkins::params(&app.settings().jenkins_review_params, &[]).unwrap_or_default().into_iter().filter(|p| !p.1.contains(['{', '\n'])).collect();
    let found = match job.find(&r.url, Some(&head)).await {
        Ok(f) => f.into_iter().filter(|f| fixed.iter().all(|p| f.params.contains(p))).collect::<Vec<_>>(),
        Err(Fail::Away(_)) if minutes(run.at) < NO_START => return,
        Err(e) => return fail(app, r, Phase::Queued, &e.to_string()),
    };
    // The commit of our own last run is known, also where the job's
    // parameters do not say it.
    let same = |f: &crate::jenkins::Found| f.same_head || run.before.as_ref().is_some_and(|(l, h)| f.build.as_deref() == Some(l) && *h == head);
    // Just sent: any run of this PR going on is taken to be it.
    let there = found.iter().find(|f| f.running && same(f)).or(found.iter().find(|f| !f.running && same(f))).or(found.iter().find(|f| f.running && run.unsure));
    if let Some(f) = there {
        let ours = run.unsure;
        let done = change(app, r, Phase::Queued, |x| {
            x.phase = Phase::Running;
            x.queue = f.queue.clone();
            x.link = f.build.clone();
            x.head = Some(head);
            x.shared = !ours;
            x.unsure = false;
            x.tries = x.tries.max(1);
            x.at = Utc::now();
            x.seen = Some(Utc::now());
        });
        if done && !ours {
            note(app, r, &format!("Jenkins has a review of this commit already{}: using it.", at_link(f.build.as_deref())));
        }
        return;
    }
    if run.unsure {
        // Jenkins shows a new run within seconds.
        if run.seen.is_none_or(|s| Utc::now() - s > chrono::Duration::seconds(60)) {
            fail(app, r, Phase::Queued, "the run was sent, but Jenkins did not confirm it and shows none");
        }
        return;
    }
    let me = match ["{own}", "{others}"].iter().any(|p| app.settings().jenkins_review_params.contains(p)) {
        true => crate::ownpr::me(app).await.ok(),
        false => None,
    };
    let params = match params(app, r, &base, &head, me.map(String::as_str)) {
        Ok(p) => p,
        Err(e) => return fail(app, r, Phase::Queued, &format!("Jenkins parameters in Settings: {e}")),
    };
    let sent = head.clone();
    if !change(app, r, Phase::Queued, |x| {
        x.phase = Phase::Sending;
        x.head = Some(sent);
    }) {
        return;
    }
    match job.start(&params).await {
        Ok(queue) => {
            log(app, r, &params);
            let q = queue.clone();
            let go = |x: &mut Run| {
                x.queue = Some(q);
                x.tries += 1;
                x.at = Utc::now();
                x.seen = Some(Utc::now());
            };
            if change(app, r, Phase::Sending, |x| {
                x.phase = Phase::Running;
                go(x);
            }) {
                note(app, r, "The code review runs on Jenkins. This chat goes on when it has finished.");
            } else {
                // Stopped while it was being sent: the next look cancels it.
                change(app, r, Phase::Cancel, |x| x.queue = Some(queue));
            }
        }
        Err(Fail::Away(_)) => {
            change(app, r, Phase::Sending, unsure);
        }
        Err(e) => fail(app, r, Phase::Sending, &e.to_string()),
    }
}

/// Logs a run that was started, where Settings has a run log.
fn log(app: &Shared, r: &Review, params: &[(String, String)]) {
    let Ok(Some((repo, branch))) = crate::run_log::parse(&app.settings().jenkins_run_log) else { return };
    let (app, r, text) = (app.clone(), r.clone(), crate::run_log::message(params));
    tokio::spawn(async move {
        if let Err(e) = crate::run_log::write(app.data.join("run-log"), &app.path, &repo, &branch, &text).await {
            note(&app, &r, &format!("The run could not be added to the run log ({e:#}). The review goes on."));
        }
    });
}

async fn watch(app: &Shared, job: &Job, r: &Review, run: &Run) {
    let state = match (&run.link, &run.queue) {
        (Some(b), _) => job.build(b).await.map(|s| (s, b.clone())),
        (None, Some(q)) => match job.queued(q).await {
            Ok(Queued::Started(b)) => {
                change(app, r, Phase::Running, |x| {
                    x.link = Some(b);
                    x.seen = Some(Utc::now());
                });
                return;
            }
            Ok(Queued::Cancelled) => return fail(app, r, Phase::Running, "the run was cancelled in Jenkins' queue"),
            Ok(Queued::Waiting) => Ok((Build::Running, String::new())),
            Err(e) => Err(e),
        },
        _ => return fail(app, r, Phase::Running, "the run is not known any more"),
    };
    let (state, link) = match state {
        Ok(s) => s,
        Err(e @ Fail::Status(404)) => return fail(app, r, Phase::Running, &e.to_string()),
        Err(e) => {
            if minutes(run.seen.unwrap_or(run.at)) >= NO_ANSWER {
                fail(app, r, Phase::Running, &e.to_string());
            }
            return;
        }
    };
    match state {
        Build::Running => {
            if minutes(run.seen.unwrap_or(run.at)) >= 5 {
                change(app, r, Phase::Running, |x| x.seen = Some(Utc::now()));
            }
            if minutes(run.at) >= TOO_LONG * 60 {
                fail(app, r, Phase::Running, &format!("the run is still going after {TOO_LONG} hours"));
            }
        }
        Build::Success => {
            // A job may go on with fixing what it found, in a run of its own:
            // the chat starts when that is done, on what the PR is then.
            let fixing = minutes(run.at) < 90 && job.find(&r.url, None).await.is_ok_and(|f| f.iter().any(|f| f.running && f.build.as_deref() != Some(link.as_str())));
            if !fixing {
                finished(app, job, r, run, &link).await;
            }
        }
        Build::Failed if run.tries < 2 && !run.shared && !r.dismissed => {
            if change(app, r, Phase::Running, |x| *x = Run { tries: x.tries, ..Run::next(None) }) {
                note(app, r, &format!("The Jenkins run failed ({link}): trying once more."));
            }
        }
        Build::Failed => fail(app, r, Phase::Running, if run.shared { "the run failed" } else { "the run failed twice" }),
        // The job ends a run so, too, when this commit's review is done or
        // going on already; its description says which.
        Build::Stopped => match duplicate(&job.description(&link).await) {
            Some((commit, other, done)) => {
                let head = run.head.clone().filter(|h| commit.as_ref().is_none_or(|c| h.starts_with(c.as_str()))).or(commit);
                let mut run = run.clone();
                run.head = head.clone();
                let l = other.clone();
                if !change(app, r, Phase::Running, |x| {
                    x.link = Some(l);
                    x.head = head;
                    x.shared = true;
                }) {
                    return;
                }
                if done {
                    finished(app, job, r, &run, &other).await;
                }
            }
            None => fail(app, r, Phase::Running, "the run was cancelled on Jenkins"),
        },
    }
}

/// The run succeeded: its chat wakes once, checks the findings and posts
/// the verdict.
async fn finished(app: &Shared, job: &Job, r: &Review, run: &Run, link: &str) {
    // Its findings, when it archived them: in a file the chat can read.
    let file = match job.result(link).await {
        Some(v) => crate::uploads::save(&app.data, &format!("jenkins-review-{}.json", r.number), &serde_json::to_vec_pretty(&v).unwrap_or_default()).ok(),
        None => None,
    };
    let now = crate::review::ends_of(app, r).await.map(|(_, h)| h);
    let covers = match (&run.head, &now) {
        (Some(h), Some(n)) if n.starts_with(h.as_str()) => crate::review::Covers::Newest,
        (Some(h), Some(_)) => crate::review::Covers::Until(h.clone()),
        _ => crate::review::Covers::Unknown,
    };
    if !change(app, r, Phase::Running, |x| {
        x.phase = Phase::Done;
        x.link = Some(link.to_string());
        x.note = None;
    }) {
        return;
    }
    let text = crate::review::after_jenkins(r, link, file.as_deref(), &covers);
    if let Err(e) = crate::review::tell(app, r, &text).await {
        app.notify_urgent(r.workspace.as_deref(), "Jenkins review finished".into(), format!("{}: its chat could not be told ({e:#}); review it again", r.url));
    }
}

/// No review from Jenkins: the user picks what now.
fn fail(app: &Shared, r: &Review, from: Phase, why: &str) {
    let why = crate::app::shorten(why, 300);
    if !change(app, r, from, |x| {
        x.phase = if from == Phase::Cancel { Phase::Stopped } else { Phase::Failed };
        x.note = Some(why.clone());
    }) || r.dismissed
        || from == Phase::Cancel
    {
        return;
    }
    note(app, r, &format!("No review from Jenkins: {why}. Nothing was reviewed. Pick “Review locally” or “Try Jenkins again” in Reviews."));
    app.notify_urgent(r.workspace.as_deref(), "Jenkins could not review".into(), format!("{}: {why}. Review it locally, or try Jenkins again? (Reviews)", r.url));
}

fn note(app: &Shared, r: &Review, text: &str) {
    if let Some(ws) = r.workspace.as_deref().filter(|w| app.get(w).is_some()) {
        app.record(ws, json!({"type": "awak_note", "text": text}));
    }
}

fn at_link(link: Option<&str>) -> String {
    link.map(|l| format!(" ({l})")).unwrap_or_default()
}

/// The user: Jenkins again, after a run that gave no review.
pub fn retry(app: &Shared, url: &str) -> anyhow::Result<()> {
    let r = crate::review::find(app, url)?;
    if !r.run.as_ref().is_some_and(Run::asks) {
        bail!("{} is not waiting for that", r.url);
    }
    if !change(app, &r, Phase::Failed, |x| *x = Run::next(Some(x))) {
        bail!("{} changed meanwhile", r.url);
    }
    Ok(())
}

/// The user: a local review instead.
pub async fn local(app: &Shared, url: &str) -> anyhow::Result<()> {
    let r = crate::review::find(app, url)?;
    if !r.run.as_ref().is_some_and(Run::asks) {
        bail!("{} is not waiting for that", r.url);
    }
    // Its chat first: gone, the choice stays open.
    r.workspace.as_deref().and_then(|w| app.get(w)).ok_or_else(|| anyhow!("its chat is gone: review it again"))?;
    if !change(app, &r, Phase::Failed, |x| *x = Run::local(Some("Jenkins could not review it"))) {
        bail!("{} changed meanwhile", r.url);
    }
    crate::review::review_here(app, &r).await
}

/// Settings → Test connection: the job answers and takes the parameters.
pub async fn test(app: &Shared) -> Result<String, String> {
    let job = Job::from_settings(app, true).await.map_err(|e| e.to_string())?;
    let p = crate::jenkins::params(&app.settings().jenkins_review_params, &[]).map_err(|e| format!("Parameters: {e}"))?;
    job.test(&p).await.map_err(|e| e.to_string())
}

/// The review was stopped by the user: a run awak started is cancelled.
pub fn stop(run: &mut Run) {
    if run.on != On::Jenkins {
        return;
    }
    run.phase = match run.phase {
        Phase::Sending => Phase::Cancel,
        Phase::Running if !run.shared => Phase::Cancel,
        Phase::Done | Phase::Cancel => run.phase,
        _ => Phase::Stopped,
    };
}

/// Why a job ended a run without reviewing, from the run's description:
/// "… already done for commit 0123456789ab: https://…" or "… already in
/// progress[ for commit 0123456789ab[, …]]: https://… (…)". The commit,
/// that other run, and whether it is done.
fn duplicate(text: &str) -> Option<(Option<String>, String, bool)> {
    let done = text.contains("already done for commit");
    if !done && !text.contains("already in progress") {
        return None;
    }
    let link = text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>')).find(|w| w.starts_with("https://") || w.starts_with("http://"))?;
    let commit = text.split_once("for commit ").map(|(_, r)| r.chars().take_while(char::is_ascii_hexdigit).collect::<String>()).filter(|c| c.len() >= 7);
    Some((commit, link.to_string(), done))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::extract::{Request, State as Ax};
    use axum::http::{Method, StatusCode};
    use axum::response::{IntoResponse, Response};
    use serde_json::Value;

    use super::*;

    const PR: &str = "https://github.com/acme/shop/pull/7";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const NEWER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    /// A Jenkins with one job: what it answers is in `gets` (by path), what
    /// was posted to it in `posts` (path and body).
    #[derive(Default)]
    struct Fake {
        gets: Mutex<HashMap<String, Value>>,
        posts: Mutex<Vec<(String, String)>>,
        /// The answer to a start: a status, or 0 for none in time.
        refuse: Mutex<Option<u16>>,
    }

    impl Fake {
        fn set(&self, path: &str, v: Value) {
            self.gets.lock().unwrap().insert(path.into(), v);
        }
        fn posts(&self, part: &str) -> Vec<String> {
            self.posts.lock().unwrap().iter().filter(|p| p.0.contains(part)).map(|p| p.1.clone()).collect()
        }
        fn starts(&self) -> usize {
            self.posts("buildWithParameters").len()
        }
    }

    async fn answer(Ax(f): Ax<Arc<Fake>>, r: Request) -> Response {
        let path = r.uri().path().to_string();
        if r.method() == Method::POST {
            let body = axum::body::to_bytes(r.into_body(), 100_000).await.unwrap();
            f.posts.lock().unwrap().push((path.clone(), String::from_utf8_lossy(&body).into_owned()));
            if path.ends_with("/buildWithParameters") {
                if let Some(s) = *f.refuse.lock().unwrap() {
                    return StatusCode::from_u16(s).unwrap().into_response();
                }
                // Jenkins under its own name, not the one awak uses.
                return (StatusCode::CREATED, [("location", "https://ci.internal.example.com/queue/item/41/")]).into_response();
            }
            return StatusCode::OK.into_response();
        }
        match f.gets.lock().unwrap().get(&path) {
            Some(v) => axum::Json(v.clone()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    struct Rig {
        app: Shared,
        jenkins: Arc<Fake>,
        dir: std::path::PathBuf,
    }

    impl Rig {
        async fn new(name: &str) -> Rig {
            use std::os::unix::fs::PermissionsExt;
            let dir = crate::test_dir().join(format!("awak-jenkins-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            for (n, s) in [
                ("claude", "#!/bin/sh\nwhile IFS= read -r line; do :; done\n".to_string()),
                ("gh", format!("#!/bin/sh\nread -r h < {0}/head || exit 1\necho \"{{\\\"title\\\":\\\"Cart\\\",\\\"baseRefName\\\":\\\"main\\\",\\\"headRefOid\\\":\\\"$h\\\"}}\"\n", dir.display())),
            ] {
                std::fs::write(bin.join(n), s).unwrap();
                std::fs::set_permissions(bin.join(n), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let jenkins = Arc::new(Fake::default());
            jenkins.set("/job/review/api/json", json!({"builds": []}));
            jenkins.set("/queue/api/json", json!({"items": []}));
            jenkins.set("/queue/item/41/api/json", json!({"why": "Waiting for next available executor"}));
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = l.local_addr().unwrap();
            let router = axum::Router::new().fallback(answer).with_state(jenkins.clone());
            tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
            let app = Arc::new(crate::app::App::load(dir.join("data"), bin.join("claude").display().to_string(), bin.display().to_string()).unwrap());
            let mut s = app.settings();
            assert_eq!((s.review_runner.as_str(), s.jenkins_review_model.as_str(), s.jenkins_review_effort.as_str()), ("jenkins", "opus", "medium"), "on Jenkins by default");
            s.jenkins_review_job = format!("http://{at}/job/review");
            app.save_settings(s);
            let r = Rig { app, jenkins, dir };
            r.head(HEAD);
            r
        }
        fn head(&self, h: &str) {
            std::fs::write(self.dir.join("head"), format!("{h}\n")).unwrap();
        }
        fn review(&self) -> Review {
            crate::review::find(&self.app, PR).unwrap()
        }
        fn run(&self) -> Run {
            self.review().run.unwrap()
        }
        /// What the review's chat was sent (each a Claude turn).
        fn told(&self) -> Vec<String> {
            let ws = self.review().workspace.unwrap();
            self.app.events(&ws, 100).iter().filter(|e| e["type"] == "awak_user").filter_map(|e| e["text"].as_str().map(str::to_string)).collect()
        }
        async fn look(&self, n: usize) {
            for _ in 0..n {
                look(&self.app).await;
            }
        }
        /// The queued run becomes build `n`, with this result.
        fn builds(&self, n: u32, result: Value) {
            self.jenkins.set("/queue/item/41/api/json", json!({"executable": {"url": format!("https://ci.internal.example.com/job/review/{n}/")}}));
            self.jenkins.set(&format!("/job/review/{n}/api/json"), result);
        }
        fn end(self) {
            for w in self.app.list() {
                crate::chat::stop(&self.app, &w.id);
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn listed(n: u32, building: bool, result: Value, head: &str) -> Value {
        json!({"url": format!("https://ci.internal.example.com/job/review/{n}/"), "building": building, "result": result,
            "actions": [{}, {"parameters": [{"name": "PR_URL", "value": PR}, {"name": "HEAD_SHA", "value": head}]}]})
    }

    /// From start to verdict: the job gets the parameters, the chat hears
    /// nothing while it runs, then once, with the findings.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_review_runs_on_jenkins() {
        let r = Rig::new("run").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(1).await;
        let sent = r.jenkins.posts("/job/review/buildWithParameters");
        assert_eq!(sent, [format!("PR_URL=https%3A%2F%2Fgithub.com%2Facme%2Fshop%2Fpull%2F7&HEAD_SHA={HEAD}&MODEL=opus&EFFORT=medium")]);
        assert_eq!(r.run().label(), "Jenkins · in the queue");
        r.builds(5, json!({"building": true}));
        r.look(3).await;
        assert_eq!(r.run().label(), "Jenkins · running");
        assert!(r.run().link.unwrap().starts_with("http://127.0.0.1:"), "on the host awak uses, not Jenkins' own name for itself");
        assert!(r.told().is_empty(), "no Claude turn while it waits: {:?}", r.told());
        r.builds(5, json!({"building": false, "result": "SUCCESS", "artifacts": [{"fileName": "code_review.json", "relativePath": "repo/code_review.json"}]}));
        r.jenkins.set("/job/review/5/artifact/repo/code_review.json", json!({"summary": "Fine", "comments": [{"path": "a.rs", "line": 3, "severity": "high", "body": "Off by one"}]}));
        r.look(3).await;
        let told = r.told();
        assert_eq!(told.len(), 1, "once: {told:?}");
        assert!(told[0].contains("/job/review/5/") && told[0].contains("awak review result") && !told[0].contains("newer commits"), "{}", told[0]);
        assert!(told[0].contains("is not listed again"));
        assert!(!told[0].starts_with("/code-review") && told[0].contains("Do not run /code-review"));
        let file = told[0].split("result first: ").nth(1).unwrap().split(" (JSON").next().unwrap();
        assert!(std::fs::read_to_string(file).unwrap().contains("Off by one"));
        assert_eq!((r.run().phase, r.jenkins.starts()), (Phase::Done, 1));
        r.end();
    }

    /// Every way a review starts goes to Jenkins, never to a local
    /// /code-review; with `local`, all of them are as before.
    #[tokio::test(flavor = "multi_thread")]
    async fn every_way_a_review_starts() {
        let r = Rig::new("ways").await;
        crate::review::request(&r.app, PR, None, false).await.unwrap().unwrap();
        r.look(1).await;
        assert_eq!((r.jenkins.starts(), r.told().len()), (1, 0));
        // --again, on a newer commit; then ↻.
        for (n, head) in [(2, NEWER), (3, HEAD)] {
            crate::review::update(&r.app, PR, |x| {
                x.state = crate::review::State::Approved;
                x.run.as_mut().unwrap().phase = Phase::Done;
            });
            r.head(head);
            if n == 2 {
                crate::review::request(&r.app, PR, Some("https://acme.slack.com/archives/C1/p2".into()), true).await.unwrap().unwrap();
            } else {
                crate::review::again(&r.app, PR).await.unwrap();
            }
            r.look(1).await;
            assert_eq!(r.jenkins.starts(), n);
        }
        assert!(r.told().iter().all(|t| t.starts_with("[from awak review] Before reviewing") && !t.contains("/code-review")), "only the thread's note: {:?}", r.told());
        let mut s = r.app.settings();
        s.review_runner = "local".into();
        r.app.save_settings(s);
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(2).await;
        assert!(r.told().iter().any(|t| t == &format!("/code-review {PR}")));
        assert_eq!((r.jenkins.starts(), r.run().on), (3, On::Local));
        r.end();
    }

    /// No job set: here, and the review says why.
    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_job_it_is_local_and_says_so() {
        let r = Rig::new("nojob").await;
        let mut s = r.app.settings();
        s.jenkins_review_job = String::new();
        r.app.save_settings(s);
        crate::review::open(&r.app, PR, None).await.unwrap();
        assert_eq!(r.told()[0], format!("/code-review {PR}"));
        assert!(r.run().on == On::Local && r.run().note.unwrap().contains("no Jenkins job is set"));
        r.end();
    }

    /// A run of the newest commit that is there already is used: going on,
    /// in the queue or succeeded; one of an older commit is not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_that_is_there_is_used() {
        let r = Rig::new("reuse").await;
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(9, true, Value::Null, HEAD), listed(8, false, json!("FAILURE"), HEAD)]}));
        r.jenkins.set("/job/review/9/api/json", json!({"building": true}));
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(2).await;
        assert!(r.jenkins.starts() == 0 && r.run().shared && r.run().link.unwrap().ends_with("/job/review/9/"));
        // Stopped: someone else's run goes on.
        crate::review::stop(&r.app, PR).unwrap();
        r.look(1).await;
        assert!(r.jenkins.posts("/stop").is_empty() && r.run().phase == Phase::Stopped);
        // Succeeded: straight to the chat.
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(9, false, json!("SUCCESS"), HEAD)]}));
        r.jenkins.set("/job/review/9/api/json", json!({"building": false, "result": "SUCCESS"}));
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(2).await;
        assert_eq!((r.jenkins.starts(), r.told().len()), (0, 1));
        assert!(r.told()[0].contains("you have no review to go by"), "nothing archived: from the PR, or not at all");
        // In the queue.
        r.jenkins.set("/job/review/api/json", json!({"builds": []}));
        let mut q = listed(0, false, Value::Null, HEAD);
        q["id"] = json!(41);
        q["task"] = json!({"url": "https://ci.internal.example.com/job/review/"});
        r.jenkins.set("/queue/api/json", json!({"items": [q]}));
        crate::review::update(&r.app, PR, |x| x.run = None);
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        assert!(r.jenkins.starts() == 0 && r.run().queue.unwrap().ends_with("/queue/item/41/"));
        // Only of an older commit: a new run.
        r.jenkins.set("/queue/api/json", json!({"items": []}));
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(9, false, json!("SUCCESS"), HEAD), listed(8, true, Value::Null, HEAD)]}));
        r.head(NEWER);
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        assert_eq!(r.jenkins.starts(), 1);
        r.end();
    }

    /// Rejected, or not reached: the user is asked, nothing runs here by
    /// itself; then what the user picks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_rejected_run_asks_the_user() {
        let r = Rig::new("reject").await;
        *r.jenkins.refuse.lock().unwrap() = Some(403);
        let mut bus = r.app.tx.subscribe();
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(3).await;
        assert!(r.run().asks() && r.run().note.unwrap().contains("HTTP 403"));
        assert_eq!((r.jenkins.starts(), r.told().len()), (1, 0), "not sent again, nothing local");
        let mut urgent = false;
        while let Ok(o) = bus.try_recv() {
            urgent |= matches!(o, crate::app::Out::Notify { ref title, urgent: true, .. } if title == "Jenkins could not review");
        }
        assert!(urgent, "the user hears of it");
        *r.jenkins.refuse.lock().unwrap() = None;
        retry(&r.app, PR).unwrap();
        r.look(1).await;
        assert_eq!((r.jenkins.starts(), r.run().phase), (2, Phase::Running));
        assert!(retry(&r.app, PR).is_err() && local(&r.app, PR).await.is_err(), "only when it asks");
        // Unreachable for a while.
        let mut s = r.app.settings();
        s.jenkins_review_job = "http://127.0.0.1:1/job/review".into();
        r.app.save_settings(s);
        r.look(1).await;
        assert_eq!(r.run().phase, Phase::Running, "a moment without Jenkins is no failure");
        crate::review::update(&r.app, PR, |x| x.run.as_mut().unwrap().seen = Some(Utc::now() - chrono::Duration::minutes(NO_ANSWER + 1)));
        r.look(1).await;
        assert!(r.run().asks() && r.run().note.unwrap().contains("cannot be reached"));
        local(&r.app, PR).await.unwrap();
        assert_eq!(r.told()[0], format!("/code-review {PR}"));
        assert_eq!(r.run().on, On::Local);
        r.end();
    }

    /// A failed run is tried once more; the second failure asks the user.
    #[tokio::test(flavor = "multi_thread")]
    async fn two_failures_ask_the_user() {
        let r = Rig::new("fails").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.builds(5, json!({"building": false, "result": "FAILURE"}));
        r.look(3).await;
        assert_eq!((r.run().phase, r.run().tries), (Phase::Queued, 1));
        r.look(1).await;
        assert_eq!(r.jenkins.starts(), 2);
        r.look(4).await;
        assert!(r.run().asks() && r.run().note.unwrap().contains("failed twice"));
        assert_eq!((r.jenkins.starts(), r.told().len()), (2, 0));
        r.end();
    }

    /// Sent, but awak stopped (or Jenkins did not answer) before it was
    /// known to have started: looked for, never sent twice.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_unsure_start_is_looked_for() {
        let r = Rig::new("unsure").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        crate::review::update(&r.app, PR, |x| x.run.as_mut().unwrap().phase = Phase::Sending);
        recover(&r.app);
        r.look(2).await;
        assert_eq!((r.run().phase, r.jenkins.starts()), (Phase::Queued, 0), "a job lists a new run after some seconds");
        // The job's parameters do not have the commit: it is still ours.
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(6, true, Value::Null, "")]}));
        r.look(1).await;
        assert!(r.run().phase == Phase::Running && !r.run().shared && r.run().link.unwrap().ends_with("/6/"));
        crate::review::update(&r.app, PR, |x| x.run.as_mut().unwrap().phase = Phase::Sending);
        recover(&r.app);
        r.jenkins.set("/job/review/api/json", json!({"builds": []}));
        crate::review::update(&r.app, PR, |x| x.run.as_mut().unwrap().seen = Some(Utc::now() - chrono::Duration::minutes(2)));
        r.look(1).await;
        assert!(r.run().asks() && r.jenkins.starts() == 0);
        r.end();
    }

    /// Pause holds the result back, resume gives it; stop cancels our run;
    /// new commits meanwhile are named to the chat.
    #[tokio::test(flavor = "multi_thread")]
    async fn pause_resume_and_stop() {
        let r = Rig::new("pause").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(1).await;
        crate::review::pause(&r.app, PR).unwrap();
        r.builds(5, json!({"building": false, "result": "SUCCESS"}));
        r.look(3).await;
        assert!(r.told().is_empty() && r.jenkins.posts("/stop").is_empty(), "it goes on; its result waits");
        r.head(NEWER);
        crate::review::resume(&r.app, PR).await.unwrap();
        assert!(r.told().is_empty(), "nothing to go on with yet");
        r.look(2).await;
        assert_eq!(r.told().len(), 1);
        assert!(r.told()[0].contains(&format!("newer commits than the one Jenkins reviewed ({HEAD})")));
        // Stop: in the queue, then building.
        r.jenkins.set("/queue/item/41/api/json", json!({"why": "…"}));
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        crate::review::stop(&r.app, PR).unwrap();
        r.look(1).await;
        assert_eq!((r.jenkins.posts("/queue/cancelItem").len(), r.run().phase), (1, Phase::Stopped));
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        r.builds(7, json!({"building": true}));
        r.look(1).await;
        crate::review::stop(&r.app, PR).unwrap();
        r.look(2).await;
        assert_eq!((r.jenkins.posts("/job/review/7/stop").len(), r.run().phase), (1, Phase::Stopped));
        assert_eq!(r.told().len(), 1);
        r.end();
    }

    /// The job ended the run because this commit's review is there already:
    /// that one is used. Cancelled by someone: the user is asked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_duplicate_is_not_a_cancelled_run() {
        let r = Rig::new("dup").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(1).await;
        r.builds(5, json!({"building": false, "result": "NOT_BUILT", "description": "Code review of acme/shop#7 already done for commit 0123456789ab: https://ci.internal.example.com/job/review/3/"}));
        r.look(2).await;
        assert!(r.run().phase == Phase::Done && r.told().len() == 1 && !r.told()[0].contains("newer commits"));
        crate::review::update(&r.app, PR, |x| x.run = None);
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        r.builds(5, json!({"building": false, "result": "ABORTED", "description": null}));
        r.look(2).await;
        assert!(r.run().asks() && r.run().note.unwrap().contains("cancelled"));
        r.end();
    }

    /// The review's job started another run for the PR (it fixes what it
    /// found): the chat hears once that is over.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fix_on_jenkins_ends_first() {
        let r = Rig::new("fixing").await;
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.builds(5, json!({"building": false, "result": "SUCCESS"}));
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(6, true, Value::Null, "")]}));
        // Found as a run of an older commit: not taken for the review.
        r.look(4).await;
        assert_eq!((r.run().phase, r.told().len(), r.jenkins.starts()), (Phase::Running, 0, 1));
        r.jenkins.set("/job/review/api/json", json!({"builds": [listed(6, false, json!("SUCCESS"), "")]}));
        r.head(NEWER);
        r.look(1).await;
        assert!(r.told().len() == 1 && r.told()[0].contains("newer commits"));
        r.end();
    }

    /// Another kind of run for the PR, at the same commit, is no review.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_that_fixes_is_not_a_review() {
        let r = Rig::new("kinds").await;
        let mut s = r.app.settings();
        s.jenkins_review_params = "MODE=REVIEW; PR_URL={pr_url}; HEAD_SHA={head}".into();
        r.app.save_settings(s);
        let kind = |mode: &str| {
            let mut b = listed(9, true, Value::Null, HEAD);
            b["actions"][1]["parameters"].as_array_mut().unwrap().push(json!({"name": "MODE", "value": mode}));
            json!({"builds": [b]})
        };
        r.jenkins.set("/job/review/api/json", kind("FIX"));
        crate::review::open(&r.app, PR, None).await.unwrap();
        r.look(1).await;
        assert_eq!(r.jenkins.starts(), 1);
        r.jenkins.set("/job/review/api/json", kind("REVIEW"));
        r.jenkins.set("/job/review/9/api/json", json!({"building": true}));
        crate::review::update(&r.app, PR, |x| x.run = None);
        crate::review::again(&r.app, PR).await.unwrap();
        r.look(1).await;
        assert!(r.jenkins.starts() == 1 && r.run().shared);
        r.end();
    }

    #[test]
    fn whose_pull_request() {
        assert_eq!(whose("dana", Some("Dana")), ("true", "false"));
        assert_eq!(whose("lee", Some("dana")), ("false", "true"));
        assert_eq!((whose("", Some("dana")), whose("lee", None)), (("false", "false"), ("false", "false")), "not known: neither");
    }

    #[test]
    fn why_a_run_ended_without_a_review() {
        let l = "https://ci.example.com/job/review/3/".to_string();
        assert_eq!(duplicate(&format!("Code review of a/b#7 already done for commit 0123456789ab: {l}")), Some((Some("0123456789ab".into()), l.clone(), true)));
        assert_eq!(duplicate(&format!("Code review of a/b#7 already in progress for commit 0123456789ab, not the PR head fedcba987654: {l} (request again when it is done)")), Some((Some("0123456789ab".into()), l.clone(), false)));
        assert_eq!(duplicate(&format!("Code review of a/b#7 already in progress: {l} (request again)")), Some((None, l, false)));
        assert_eq!(duplicate("Stopped by Dana"), None);
    }
}
