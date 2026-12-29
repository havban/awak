//! A Jenkins run or job beside the chat (items.rs), as a pull request or a
//! ticket is: a run's result, stages, parameters and the end of its log,
//! read again while it runs; a job's or folder's newest runs and jobs. Any
//! Jenkins link opens; the token goes only to the Jenkins it is for.

use reqwest::Url;
use serde::Serialize;
use serde_json::Value;

use crate::app::{Settings, Shared};
use crate::jenkins::{Env, Fail, Job};

/// How much of a log's end is read: first, and after "Show more".
pub const LOG: u64 = 40_000;
pub const LOG_MORE: u64 = 400_000;

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Stage {
    pub name: String,
    /// running, success, unstable, failed, stopped or skipped.
    pub state: String,
    pub ms: u64,
}

/// A run in a job's list, or a run's own facts.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Head {
    pub url: String,
    /// "folder » job #12".
    pub name: String,
    /// running, success, unstable, failed or stopped.
    pub state: String,
    /// When it started, and how long it took or takes (milliseconds).
    pub started: i64,
    pub ms: u64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Run {
    pub head: Head,
    /// How long such a run takes (0: not known).
    pub expected_ms: u64,
    /// The job it is a run of.
    pub job: String,
    pub causes: Vec<String>,
    pub description: String,
    pub params: Vec<(String, String)>,
    pub stages: Vec<Stage>,
    /// Failed and all tests; None: none reported.
    pub tests: Option<(u64, u64)>,
    /// Name and link.
    pub artifacts: Vec<(String, String)>,
    /// Pull requests its parameters or description name.
    pub prs: Vec<String>,
    /// The log's end, whether there is more before it, and its size.
    pub log: String,
    pub log_cut: bool,
    pub log_size: u64,
    /// Why there is no log.
    pub log_error: Option<String>,
}

/// A job (its newest runs), or a folder (its jobs).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Listing {
    pub url: String,
    pub name: String,
    pub description: String,
    pub runs: Vec<Head>,
    /// Name, link, and how its last run ended ("" none).
    pub jobs: Vec<(String, String, String)>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Run(Box<Run>),
    Job(Listing),
}

impl Page {
    pub fn running(&self) -> bool {
        matches!(self, Page::Run(r) if r.head.state == "running")
    }
}

/// Why it could not be read; `setup`: the sign-in is missing or not
/// accepted.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Miss {
    pub message: String,
    pub setup: bool,
}

/// The Jenkins addresses known (the review job's, JENKINS_URL): links there
/// are Jenkins', whatever the host is called.
pub fn roots(s: &Settings, env: Option<&crate::jenkins::EnvStatus>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for a in [s.jenkins_review_job.as_str(), env.map_or("", |e| &e.job), env.map_or("", |e| &e.url)] {
        let a = a.trim();
        let root = a.split("/job/").next().unwrap_or("").trim_end_matches('/').to_string();
        if root.contains("://") && !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

/// The sign-in for `at`, only where the token belongs: the Jenkins
/// JENKINS_URL names; that not set, the one the review job is on.
fn sign_in(s: &Settings, e: &Env, at: &Url) -> Option<(String, String)> {
    let same = |a: &str| Url::parse(&crate::jira::norm_site(a)).is_ok_and(|u| u.origin() == at.origin());
    let home = if e.url.is_empty() { same(&crate::jenkins::job(s, e)) } else { same(&e.url) };
    let user = if s.jenkins_user.trim().is_empty() { e.user.clone() } else { s.jenkins_user.trim().to_string() };
    (home && !user.is_empty() && !e.token.is_empty()).then(|| (user, e.token.clone()))
}

async fn open(app: &Shared, job: &str) -> Result<(Job, bool), Miss> {
    let e = tokio::task::spawn_blocking(|| crate::jenkins::env(false)).await.unwrap_or_default();
    let u = crate::jenkins::job_url(job).ok().flatten().ok_or(Miss { message: "this is not a Jenkins job or run".into(), setup: false })?;
    let auth = sign_in(&app.settings(), &e, &u);
    let signed = auth.is_some();
    Ok((Job::new(u, auth), signed))
}

fn miss(f: Fail, signed: bool) -> Miss {
    match f {
        // Jenkins says 404 too where signing in would show it.
        Fail::Status(401 | 403 | 404) if !signed => Miss { message: "Jenkins does not show this without signing in.".into(), setup: true },
        Fail::Status(401) => Miss { message: f.to_string(), setup: true },
        Fail::Status(403) => Miss { message: "Jenkins does not let you see this (HTTP 403).".into(), setup: false },
        f => Miss { message: f.to_string(), setup: false },
    }
}

/// The run or job a link shows. `more`: a longer piece of the log; `size`:
/// the log's size as last read, so that a poll reads only its end.
pub async fn read(app: &Shared, job: &str, number: Option<u64>, more: bool, size: u64) -> Result<Page, Miss> {
    let (j, signed) = open(app, job).await?;
    match number {
        Some(n) => run(&j, job, n, if more { LOG_MORE } else { LOG }, size).await.map(|r| Page::Run(Box::new(r))),
        None => listing(&j, job).await.map(Page::Job),
    }
    .map_err(|f| miss(f, signed))
}

/// Stops a run (the user asked).
pub async fn stop(app: &Shared, job: &str, number: u64) -> Result<(), Miss> {
    let (j, signed) = open(app, job).await?;
    j.cancel(None, Some(&format!("{job}/{number}/"))).await.map_err(|f| match f {
        Fail::Status(401 | 403) => Miss { message: "Jenkins does not let you stop this run.".into(), setup: !signed },
        f => miss(f, signed),
    })
}

fn state(b: &Value) -> String {
    match b["result"].as_str() {
        _ if b["building"] == true => "running",
        None => "running",
        Some("SUCCESS") => "success",
        Some("UNSTABLE") => "unstable",
        Some("ABORTED" | "NOT_BUILT") => "stopped",
        Some(_) => "failed",
    }
    .into()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn head(url: String, b: &Value, now: i64) -> Head {
    let started = b["timestamp"].as_i64().unwrap_or(0);
    let state = state(b);
    let ms = if state == "running" { (now - started).max(0) as u64 } else { b["duration"].as_u64().unwrap_or(0) };
    Head { url, name: s(&b["fullDisplayName"]), state, started, ms }
}

async fn run(j: &Job, job: &str, n: u64, tail: u64, size: u64) -> Result<Run, Fail> {
    let at = format!("{job}/{n}/");
    let tree = "fullDisplayName,building,result,timestamp,duration,estimatedDuration,description,artifacts[fileName,relativePath],actions[parameters[name,value],causes[shortDescription],failCount,totalCount]";
    // Stages are the Pipeline Stage View plugin's: not everywhere.
    let (b, stages, log) = tokio::join!(j.read(&at, tree), j.raw(&at, "wfapi/describe"), j.log(&at, tail, size));
    let mut r = parse_run(job, n, &b?, &stages.unwrap_or_default(), chrono::Utc::now().timestamp_millis());
    match log {
        Ok((text, cut, size)) => (r.log, r.log_cut, r.log_size) = (text, cut, size),
        Err(e) => r.log_error = Some(e.to_string()),
    }
    Ok(r)
}

fn parse_run(job: &str, n: u64, b: &Value, stages: &Value, now: i64) -> Run {
    let url = format!("{job}/{n}");
    let actions = || b["actions"].as_array().into_iter().flatten();
    let mut causes: Vec<String> = vec![];
    for c in actions().flat_map(|a| a["causes"].as_array().into_iter().flatten()).filter_map(|c| c["shortDescription"].as_str()) {
        if !causes.iter().any(|x| x == c) {
            causes.push(c.to_string());
        }
    }
    let params: Vec<(String, String)> = actions()
        .flat_map(|a| a["parameters"].as_array().into_iter().flatten())
        .filter_map(|p| {
            // A password has no value here: only that it is set.
            let v = match &p["value"] {
                Value::Null => "(hidden)".to_string(),
                Value::String(t) => t.clone(),
                v => v.to_string(),
            };
            Some((p["name"].as_str()?.to_string(), v))
        })
        .collect();
    let description = plain(&s(&b["description"]));
    let mut prs: Vec<String> = vec![];
    for t in params.iter().map(|p| p.1.as_str()).chain([b["description"].as_str().unwrap_or("")]) {
        for u in crate::outputs::links_in(t) {
            if matches!(crate::items::Item::parse(&u, &[]), Some(crate::items::Item::Pr { .. })) && !prs.contains(&u) {
                prs.push(u);
            }
        }
    }
    Run {
        head: head(url.clone(), b, now),
        expected_ms: b["estimatedDuration"].as_i64().unwrap_or(0).max(0) as u64,
        job: job.to_string(),
        causes,
        description,
        params,
        stages: stages["stages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| Stage {
                name: s(&x["name"]),
                state: match x["status"].as_str().unwrap_or("") {
                    "SUCCESS" => "success",
                    "UNSTABLE" => "unstable",
                    "IN_PROGRESS" | "PAUSED_PENDING_INPUT" => "running",
                    "ABORTED" => "stopped",
                    "NOT_EXECUTED" => "skipped",
                    _ => "failed",
                }
                .into(),
                ms: x["durationMillis"].as_u64().unwrap_or(0),
            })
            .collect(),
        tests: actions().find_map(|a| Some((a["failCount"].as_u64()?, a["totalCount"].as_u64()?))),
        artifacts: b["artifacts"].as_array().into_iter().flatten().filter_map(|a| Some((s(&a["fileName"]), format!("{url}/artifact/{}", a["relativePath"].as_str()?)))).collect(),
        prs,
        ..Run::default()
    }
}

async fn listing(j: &Job, job: &str) -> Result<Listing, Fail> {
    // A folder has no builds, a job no jobs: each is left out then.
    let v = j.read(&format!("{job}/"), "fullDisplayName,description,builds[number,fullDisplayName,building,result,timestamp,duration]{0,30},jobs[name,color]{0,200}").await?;
    Ok(parse_listing(job, &v, chrono::Utc::now().timestamp_millis()))
}

fn parse_listing(job: &str, v: &Value, now: i64) -> Listing {
    Listing {
        url: job.to_string(),
        name: s(&v["fullDisplayName"]),
        description: plain(&s(&v["description"])),
        runs: v["builds"].as_array().into_iter().flatten().filter_map(|b| Some(head(format!("{job}/{}", b["number"].as_u64()?), b, now))).collect(),
        jobs: v["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                let name = x["name"].as_str()?;
                let last = match x["color"].as_str().unwrap_or("") {
                    c if c.ends_with("_anime") => "running",
                    "blue" | "green" => "success",
                    "yellow" => "unstable",
                    "red" => "failed",
                    "aborted" => "stopped",
                    _ => "",
                };
                let mut u = Url::parse(&format!("{job}/")).ok()?;
                u.path_segments_mut().ok()?.pop_if_empty().push("job").push(name);
                // A branch's job is named "feature%2Fcart".
                Some((name.replace("%2F", "/"), u.to_string(), last.into()))
            })
            .collect(),
    }
}

/// A description's text: Jenkins gives HTML where the admin allows it.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        let tag = rest[i + 1..].chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!');
        match rest[i..].find('>').filter(|_| tag) {
            Some(e) => {
                out.push_str(&rest[..i]);
                let t = rest[i + 1..i + e].trim_start_matches('/').to_ascii_lowercase();
                if ["br", "p", "div", "li"].iter().any(|b| t.split(|c: char| !c.is_ascii_alphanumeric()).next() == Some(b)) && !out.ends_with('\n') {
                    out.push('\n');
                }
                rest = &rest[i + e + 1..];
            }
            None => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").replace("&amp;", "&").trim().to_string()
}

/// Without Jenkins' console notes: hidden text (ESC[8mha:…ESC[0m) that its
/// own page turns into links and such, often most of a log.
fn without_notes(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    let mut rest = log;
    while let Some(i) = rest.find("\u{1b}[8mha:") {
        out.push_str(&rest[..i]);
        let note = &rest[i..];
        // To its end; one cut off, to the end of its line.
        let line = note.find('\n').unwrap_or(note.len());
        let end = note[..line].find("\u{1b}[0m").map_or(line, |e| e + 4);
        rest = &note[end..];
    }
    out.push_str(rest);
    out
}

/// The last `max` bytes of a text, from the start of a line, and whether
/// that leaves some out.
pub fn last_lines(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let from = (text.len() - max..=text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(text.len());
    (text[from..].split_once('\n').map_or(&text[from..], |t| t.1), true)
}

/// A log's text without its colors, links and other terminal codes, and
/// with only the last state of a line written over (progress bars).
pub fn clean(log: &str) -> String {
    let log = &without_notes(log);
    let mut out = String::with_capacity(log.len());
    let mut it = log.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\u{1b}' => match it.next() {
                Some('[') => while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']') => {
                    while let Some(c) = it.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && it.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if it.peek() == Some(&'\n') => {}
            '\r' => out.truncate(out.rfind('\n').map_or(0, |i| i + 1)),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// "2 min 20 s", "1 h 5 min", "45 s".
pub fn took(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s} s"),
        60..3600 if s.is_multiple_of(60) => format!("{} min", s / 60),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_token_goes_only_to_its_jenkins() {
        let s = Settings { jenkins_review_job: "https://ci.example.com/job/review".into(), ..Settings::default() };
        let e = Env { user: "dana".into(), token: "t".into(), ..Env::default() };
        let at = |u: &str| Url::parse(u).unwrap();
        assert!(sign_in(&s, &e, &at("https://ci.example.com/job/other/")).is_some());
        for other in ["https://ci.example.com.evil.example/job/x/", "http://ci.example.com/job/x/", "https://ci.example.com:8443/job/x/", "https://jenkins.example.org/job/x/"] {
            assert!(sign_in(&s, &e, &at(other)).is_none(), "{other}");
        }
        // JENKINS_URL says whose token it is, whatever the review job is.
        let e = Env { url: "https://jenkins.example.org".into(), ..e };
        assert!(sign_in(&s, &e, &at("https://ci.example.com/job/x/")).is_none());
        assert!(sign_in(&s, &e, &at("https://jenkins.example.org/job/x/")).is_some());
        assert!(sign_in(&Settings::default(), &Env { url: String::new(), ..e }, &at("https://ci.example.com/job/x/")).is_none(), "no Jenkins known: no token");
    }

    #[test]
    fn a_run_from_jenkins_answers() {
        let b = json!({"fullDisplayName": "acme » review #12", "building": false, "result": "FAILURE", "timestamp": 1_000, "duration": 140_000, "estimatedDuration": -1,
            "description": "Review of <a href='https://github.com/acme/web/pull/7'>web#7</a><br>1 &lt; 2",
            "artifacts": [{"fileName": "r.json", "relativePath": "out/r.json"}],
            "actions": [{}, {"causes": [{"shortDescription": "Started by user Dana"}, {"shortDescription": "Started by user Dana"}]},
                {"parameters": [{"name": "PR", "value": "url=https://github.com/acme/web/pull/7\nx=1"}, {"name": "DRY", "value": false}, {"name": "KEY"}]},
                {"failCount": 2, "totalCount": 40}]});
        let st = json!({"stages": [{"name": "Checkout", "status": "SUCCESS", "durationMillis": 4000}, {"name": "Review", "status": "FAILED", "durationMillis": 9}]});
        let r = parse_run("https://ci.example.com/job/acme/job/review", 12, &b, &st, 0);
        assert_eq!((r.head.state.as_str(), r.head.ms, r.expected_ms), ("failed", 140_000, 0));
        assert_eq!(r.causes, ["Started by user Dana"]);
        assert_eq!(r.description, "Review of web#7\n1 < 2");
        assert_eq!(r.params[1..], [("DRY".into(), "false".into()), ("KEY".into(), "(hidden)".into())]);
        assert_eq!((r.tests, r.prs.len(), r.stages[1].state.as_str()), (Some((2, 40)), 1, "failed"));
        assert_eq!(r.artifacts[0].1, "https://ci.example.com/job/acme/job/review/12/artifact/out/r.json");
        // Running: the time so far.
        let r = parse_run("https://ci.example.com/job/x", 1, &json!({"building": true, "timestamp": 1_000}), &Value::Null, 61_000);
        assert_eq!((r.head.state.as_str(), took(r.head.ms).as_str()), ("running", "1 min"));
        // A folder: its jobs, a branch's with its slash.
        let l = parse_listing("https://ci.example.com/job/acme", &json!({"fullDisplayName": "acme", "jobs": [{"name": "feature%2Fcart", "color": "red"}, {"name": "sub"}]}), 0);
        assert_eq!(l.jobs[0], ("feature/cart".into(), "https://ci.example.com/job/acme/job/feature%252Fcart".into(), "failed".into()));
        assert_eq!(l.jobs[1].2, "");
    }

    #[test]
    fn a_log_reads_as_text() {
        assert_eq!(clean("\u{1b}[32mok\u{1b}[0m\r\n 10%\r 100%\nend \u{1b}]8;;https://x\u{7}link\u{1b}]8;;\u{1b}\\!"), "ok\n 100%\nend link!");
        // Jenkins' notes: whole ones, two in a line, and one cut off.
        assert_eq!(clean("\u{1b}[8mha:////4AbC==\u{1b}[0m[Pipeline] \u{1b}[8mha:////4x=\u{1b}[0mstage\nok \u{1b}[8mha:////4cut\nend ha: kept"), "[Pipeline] stage\nok \nend ha: kept");
        assert_eq!(last_lines("one\ntwo\nthree", 9), ("three", true));
        assert_eq!(last_lines("é\nb", 4), ("é\nb", false));
        assert_eq!((took(45_900), took(140_000), took(3_900_000)), ("45 s".into(), "2 min 20 s".into(), "1 h 5 min".into()));
        assert_eq!(plain("a < b and <b>c</b>"), "a < b and c");
    }

    /// A public Jenkins run, read without signing in
    /// (AWAK_LIVE_JENKINS=https://ci.jenkins.io/job/…/N).
    #[tokio::test]
    async fn a_live_run() {
        let Ok(url) = std::env::var("AWAK_LIVE_JENKINS") else { return };
        let Some(crate::items::Item::Jenkins { job, number }) = crate::items::Item::parse(&url, &[]) else { panic!("not a Jenkins link") };
        let j = Job::new(crate::jenkins::job_url(&job).unwrap().unwrap(), None);
        match number {
            Some(n) => {
                let r = run(&j, &job, n, LOG, 0).await.unwrap();
                let again = run(&j, &job, n, LOG, r.log_size).await.unwrap();
                assert_eq!(again.log, r.log, "the same end, read with the size known");
                eprintln!("{:?}\nstages {:?}\ntests {:?} cut {} size {} len {} err {:?}\n{}", r.head, r.stages.len(), r.tests, r.log_cut, r.log_size, r.log.len(), r.log_error, &r.log[r.log.len().saturating_sub(300)..]);
            }
            None => eprintln!("{:?}", listing(&j, &job).await.unwrap()),
        }
    }
}
