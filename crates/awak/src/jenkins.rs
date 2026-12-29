//! The Jenkins job code reviews run on (Settings: Reviews), through
//! Jenkins' own REST API: any job that takes a pull request as a parameter
//! (examples/jenkins/code-review has a ready one). Signed in with
//! JENKINS_USER and JENKINS_TOKEN from the environment, as Jira is: awak
//! stores no token, and sends it only to the job's own address.

use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use reqwest::Url;
use serde_json::Value;

use crate::app::{Settings, Shared};

/// The file a review job archives: `{"summary", "comments": [{"path",
/// "line", "severity", "body"}]}`.
pub const RESULT_FILE: &str = "code_review.json";
/// Its size at most; a larger one is left on Jenkins.
const RESULT_MAX: usize = 2_000_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// Not reached (or it did not answer in time): a request that starts
    /// something may have done so.
    Away(String),
    /// Jenkins answered with an error.
    Status(u16),
    Other(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Away(why) => write!(f, "Jenkins cannot be reached ({why}); is the VPN on?"),
            Fail::Status(401) => write!(f, "Jenkins did not accept the sign-in (HTTP 401): check the user (Settings, else JENKINS_USER) and JENKINS_TOKEN"),
            Fail::Status(403) => write!(f, "Jenkins does not allow it (HTTP 403): check the user (Settings, else JENKINS_USER), JENKINS_TOKEN and that you may build the job"),
            Fail::Status(404) => write!(f, "Jenkins has no such job or run, or you cannot see it (HTTP 404)"),
            Fail::Status(c) => write!(f, "Jenkins answered HTTP {c}"),
            Fail::Other(m) => f.write_str(m),
        }
    }
}

/// What the environment says, as for Jira (jira.rs): the job
/// (JENKINS_REVIEW_JOB) and the user are used where Settings has none; the
/// token is only ever here, never in Settings.
#[derive(Clone, Default, PartialEq)]
pub struct Env {
    /// The Jenkins the token is for (JENKINS_URL); empty: not said.
    pub url: String,
    pub job: String,
    pub user: String,
    pub token: String,
}

/// What Settings shows of it: the token only as set or not.
#[derive(serde::Serialize, Clone, Default, Debug, PartialEq)]
pub struct EnvStatus {
    pub url: String,
    pub job: String,
    pub user: String,
    pub token_set: bool,
}

static ENV: Mutex<Option<Env>> = Mutex::new(None);

fn env_from(get: &dyn Fn(&str) -> Option<String>) -> Env {
    let one = |names: &[&str]| names.iter().find_map(|n| get(n).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())).unwrap_or_default();
    Env {
        url: one(&["JENKINS_URL", "JENKINS_CI_URL"]),
        job: one(&["JENKINS_REVIEW_JOB"]),
        user: one(&["JENKINS_USER", "JENKINS_USER_ID", "JENKINS_CI_USER_ID"]),
        token: one(&["JENKINS_TOKEN", "JENKINS_API_TOKEN", "JENKINS_CI_TOKEN"]),
    }
}

/// The variables: awak's own, else the login shell's. Read once; `again`
/// reads them anew. Blocks up to a few seconds then: off the UI thread.
pub fn env(again: bool) -> Env {
    if !again && let Some(e) = ENV.lock().unwrap().clone() {
        return e;
    }
    // Tests do not depend on the shell of whoever runs them.
    let shell = if cfg!(test) { None } else { crate::jira::shell_vars("JENKINS_") }.unwrap_or_default();
    let e = env_from(&|n| std::env::var(n).ok().filter(|v| !cfg!(test) && !v.trim().is_empty()).or_else(|| shell.get(n).cloned()));
    *ENV.lock().unwrap() = Some(e.clone());
    e
}

/// As last read, without reading them; None: not yet.
pub fn env_status() -> Option<EnvStatus> {
    ENV.lock().unwrap().as_ref().map(|e| EnvStatus { url: e.url.clone(), job: e.job.clone(), user: e.user.clone(), token_set: !e.token.is_empty() })
}

/// The one in Settings, else the environment's.
fn over(set: &str, env: &str) -> String {
    let s = set.trim();
    if s.is_empty() { env.to_string() } else { s.to_string() }
}

/// The job reviews run on; empty: none, in Settings or the environment.
pub fn job(s: &Settings, e: &Env) -> String {
    over(&s.jenkins_review_job, &e.job)
}

/// How to sign in at `job`. An error: the token is for another Jenkins.
fn auth(s: &Settings, e: &Env, job: &Url) -> Result<Option<(String, String)>, Fail> {
    if !e.token.is_empty() && !e.url.is_empty() && !Url::parse(&crate::jira::norm_site(&e.url)).is_ok_and(|u| u.origin() == job.origin()) {
        return Err(Fail::Other(format!("the Jenkins token in the environment is for {} (JENKINS_URL), not for {}", e.url, job.origin().ascii_serialization())));
    }
    let user = over(&s.jenkins_user, &e.user);
    Ok((!user.is_empty() && !e.token.is_empty()).then(|| (user, e.token.clone())))
}

/// The review job, and how to sign in to it.
#[derive(Clone)]
pub struct Job {
    url: Url,
    auth: Option<(String, String)>,
    http: reqwest::Client,
    /// Something that may be Jenkins answers there (`send`).
    met: std::sync::Arc<tokio::sync::OnceCell<()>>,
}

/// A page where Jenkins' answer should be: an office or hotel network's own
/// sign-in page answers for every address.
fn not_jenkins(a: &reqwest::Response) -> bool {
    let html = a.headers().get("content-type").and_then(|c| c.to_str().ok()).is_some_and(|c| c.starts_with("text/html"));
    a.status().is_success() && html && !a.headers().contains_key("x-jenkins")
}

fn no_answer(e: reqwest::Error) -> Fail {
    // Without the address: it can be long, and says nothing new.
    Fail::Away(if e.is_timeout() { "no answer in time".into() } else { "no connection".into() })
}

fn other_page() -> Fail {
    Fail::Away("another page answers in its place, maybe the network's sign-in page".into())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Build {
    Running,
    Success,
    Failed,
    /// ABORTED or NOT_BUILT: cancelled, or the job itself saw no need.
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Queued {
    Waiting,
    Cancelled,
    Started(String),
}

/// A run of a pull request's review that is there already.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Its build page, or its place in the queue.
    pub build: Option<String>,
    pub queue: Option<String>,
    pub running: bool,
    /// Its parameters or description name the commit asked about.
    pub same_head: bool,
    pub params: Vec<(String, String)>,
}

/// The job's address, tidied; None: none set.
pub fn job_url(job: &str) -> Result<Option<Url>, Fail> {
    let j = job.trim().trim_end_matches('/');
    if j.is_empty() {
        return Ok(None);
    }
    match Url::parse(&format!("{j}/")) {
        Ok(u) if matches!(u.scheme(), "https" | "http") && u.host_str().is_some() && u.path().contains("/job/") && u.query().is_none() && u.username().is_empty() => Ok(Some(u)),
        _ => Err(Fail::Other("the Jenkins job is an address like https://jenkins.example.com/job/code-review".into())),
    }
}

impl Job {
    pub async fn from_settings(app: &Shared, again: bool) -> Result<Job, Fail> {
        let e = tokio::task::spawn_blocking(move || env(again)).await.map_err(|e| Fail::Other(e.to_string()))?;
        let s = app.settings();
        let url = job_url(&job(&s, &e))?.ok_or_else(|| Fail::Other("no Jenkins job is set (Settings → Accounts, or JENKINS_REVIEW_JOB)".into()))?;
        let auth = auth(&s, &e, &url)?;
        Ok(Job::new(url, auth))
    }

    pub fn new(url: Url, auth: Option<(String, String)>) -> Job {
        let http = reqwest::Client::builder().user_agent(concat!("awak/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(20)).redirect(reqwest::redirect::Policy::none()).build().unwrap_or_default();
        Job { url, auth, http, met: Default::default() }
    }

    /// An address Jenkins gave, on the host the job is set at: Jenkins may
    /// know itself by another name, and the token goes nowhere else.
    fn here(&self, link: &str) -> Result<Url, Fail> {
        let l = self.url.join(link).map_err(|_| Fail::Other("Jenkins gave a link that is none".into()))?;
        let mut u = self.url.clone();
        u.set_path(&format!("{}/", l.path().trim_end_matches('/')));
        Ok(u)
    }

    /// An address under Jenkins' own root (the part before "/job/").
    fn root(&self, path: &str) -> Url {
        let mut u = self.url.clone();
        let base = u.path().split("/job/").next().unwrap_or("").to_string();
        u.set_path(&format!("{base}/{path}"));
        u
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> Result<reqwest::Response, Fail> {
        if self.auth.is_some() {
            // First without the token: it is not for whatever else answers.
            self.met
                .get_or_try_init(|| async {
                    let a = self.http.get(self.url.join("api/json?tree=name").map_err(|e| Fail::Other(e.to_string()))?).send().await.map_err(no_answer)?;
                    if not_jenkins(&a) { Err(other_page()) } else { Ok(()) }
                })
                .await?;
        }
        let r = match &self.auth {
            Some((u, t)) => r.header("Authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{u}:{t}")))),
            None => r,
        };
        let a = r.send().await.map_err(no_answer)?;
        // Redirects are not followed: Jenkins sends to its login page
        // when it did not accept the sign-in, and a POST that worked to some page.
        let to = a.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("");
        match a.status() {
            s if s.is_redirection() && (to.contains("/login") || to.contains("/securityRealm/")) => Err(Fail::Status(401)),
            s if s.is_success() || s.is_redirection() => Ok(a),
            s => Err(Fail::Status(s.as_u16())),
        }
    }

    async fn json(&self, at: Url, tree: &str) -> Result<Value, Fail> {
        let mut u = at.join("api/json").map_err(|e| Fail::Other(e.to_string()))?;
        u.query_pairs_mut().append_pair("tree", tree);
        let a = self.send(self.http.get(u)).await?;
        if not_jenkins(&a) {
            return Err(other_page());
        }
        a.json().await.map_err(|_| Fail::Other("Jenkins' answer was not JSON (is that address a job?)".into()))
    }

    /// A run's or a job's facts (jenkins_page.rs), as `tree` asks.
    pub async fn read(&self, link: &str, tree: &str) -> Result<Value, Fail> {
        self.json(self.here(link)?, tree).await
    }

    /// JSON at a path under a link, one that takes no `tree`.
    pub async fn raw(&self, link: &str, path: &str) -> Result<Value, Fail> {
        let u = self.here(link)?.join(path).map_err(|e| Fail::Other(e.to_string()))?;
        let a = self.send(self.http.get(u)).await?;
        a.json().await.map_err(|_| Fail::Other("Jenkins' answer was not JSON".into()))
    }

    /// The end of a run's log, `tail` bytes at most (whole lines), whether
    /// there is more before it, and its size now. More is read than kept:
    /// Jenkins' notes, left out, can be two thirds of it. `size`: as last read
    /// (0: not yet), so that only the end is sent.
    pub async fn log(&self, build: &str, tail: u64, size: u64) -> Result<(String, bool, u64), Fail> {
        let at = self.here(build)?.join("logText/progressiveText").map_err(|e| Fail::Other(e.to_string()))?;
        let keep = tail as usize;
        let tail = tail * 3;
        let get = |start: u64| {
            let mut u = at.clone();
            u.query_pairs_mut().append_pair("start", &start.to_string());
            self.send(self.http.get(u))
        };
        let of = |a: &reqwest::Response| a.headers().get("x-text-size").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
        let mut start = size.saturating_sub(tail);
        let mut a = get(start).await?;
        let mut now = of(&a).ok_or_else(|| Fail::Other("Jenkins gave no log".into()))?;
        // Longer than wanted: from nearer its end (the rest is not read).
        if now.saturating_sub(start) > tail {
            start = now - tail;
            a = get(start).await?;
            now = of(&a).unwrap_or(now);
        }
        let mut body = vec![];
        while let Some(c) = a.chunk().await.map_err(no_answer)? {
            body.extend_from_slice(&c);
            // It grew meanwhile, or Jenkins began at its start after all.
            if body.len() as u64 > tail * 2 {
                break;
            }
        }
        let text = String::from_utf8_lossy(&body);
        let text = if start > 0 { text.split_once('\n').map_or("", |t| t.1) } else { &text };
        let text = crate::jenkins_page::clean(text);
        let (text, cut) = crate::jenkins_page::last_lines(text.trim_end(), keep);
        Ok((text.to_string(), cut || start > 0, now))
    }

    /// Starts the job: its place in the queue.
    pub async fn start(&self, params: &[(String, String)]) -> Result<String, Fail> {
        let u = self.url.join("buildWithParameters").map_err(|e| Fail::Other(e.to_string()))?;
        let a = self.send(self.http.post(u).form(params)).await?;
        let at = a.headers().get("location").and_then(|l| l.to_str().ok()).filter(|l| l.contains("/queue/item/"));
        // Taken, but where is not known: as if it had not answered.
        Ok(self.here(at.ok_or_else(|| Fail::Away("it did not say where the run is".into()))?)?.to_string())
    }

    pub async fn queued(&self, item: &str) -> Result<Queued, Fail> {
        let v = match self.json(self.here(item)?, "cancelled,executable[url]").await {
            // Gone some minutes after its run started: the run knows its number.
            Err(Fail::Status(404)) => {
                let id = item.trim_end_matches('/').rsplit('/').next().and_then(|n| n.parse::<u64>().ok());
                let v = self.json(self.url.clone(), "builds[url,queueId]{0,50}").await?;
                let b = v["builds"].as_array().into_iter().flatten().find(|b| id.is_some() && b["queueId"].as_u64() == id);
                return match b.and_then(|b| b["url"].as_str()) {
                    Some(b) => Ok(Queued::Started(self.here(b)?.to_string())),
                    None => Ok(Queued::Cancelled),
                };
            }
            v => v?,
        };
        Ok(match v["executable"]["url"].as_str() {
            Some(b) => Queued::Started(self.here(b)?.to_string()),
            None if v["cancelled"] == true => Queued::Cancelled,
            None => Queued::Waiting,
        })
    }

    pub async fn build(&self, build: &str) -> Result<Build, Fail> {
        let v = self.json(self.here(build)?, "building,result").await?;
        Ok(outcome(&v))
    }

    /// The runs of this pull request there are: in the queue, and among
    /// the job's newest builds.
    pub async fn find(&self, pr: &str, head: Option<&str>) -> Result<Vec<Found>, Fail> {
        const ACTIONS: &str = "actions[parameters[name,value]]";
        let v = self.json(self.url.clone(), &format!("url,builds[url,building,result,description,{ACTIONS}]{{0,50}}")).await?;
        let mut out = vec![];
        for b in v["builds"].as_array().into_iter().flatten().filter(|b| names_pr(b, pr)) {
            let running = match outcome(b) {
                Build::Running => true,
                Build::Success => false,
                _ => continue,
            };
            out.push(Found { build: Some(self.here(b["url"].as_str().unwrap_or(""))?.to_string()), queue: None, running, same_head: head.is_some_and(|h| names_commit(b, h)), params: named(b) });
        }
        let ours = self.url.path().trim_end_matches('/');
        let q = self.json(self.root("queue/"), &format!("items[id,task[url],{ACTIONS}]")).await?;
        for i in q["items"].as_array().into_iter().flatten().filter(|i| names_pr(i, pr)) {
            let task = i["task"]["url"].as_str().and_then(|u| self.here(u).ok());
            if let (Some(id), true) = (i["id"].as_u64(), task.is_some_and(|t| t.path().trim_end_matches('/') == ours)) {
                out.push(Found { build: None, queue: Some(self.root(&format!("queue/item/{id}/")).to_string()), running: true, same_head: head.is_some_and(|h| names_commit(i, h)), params: named(i) });
            }
        }
        Ok(out)
    }

    /// The review a run archived (RESULT_FILE), if it did.
    pub async fn result(&self, build: &str) -> Option<Value> {
        let b = self.here(build).ok()?;
        let v = self.json(b.clone(), "artifacts[fileName,relativePath]").await.ok()?;
        let path = v["artifacts"].as_array()?.iter().find(|a| a["fileName"] == RESULT_FILE)?["relativePath"].as_str()?;
        let mut a = self.send(self.http.get(b.join(&format!("artifact/{path}")).ok()?)).await.ok()?;
        // Jenkins can serve files from a host of their own (its resource
        // URL, which needs no sign-in): there without the token.
        if a.status().is_redirection() {
            let to = Url::parse(a.headers().get("location")?.to_str().ok()?).ok().filter(|u| matches!(u.scheme(), "https" | "http"))?;
            a = self.http.get(to).send().await.ok()?.error_for_status().ok()?;
        }
        let mut body = vec![];
        while let Some(c) = a.chunk().await.ok()? {
            body.extend_from_slice(&c);
            if body.len() > RESULT_MAX {
                return None;
            }
        }
        serde_json::from_slice::<Value>(&body).ok().filter(Value::is_object)
    }

    /// What a run said about itself (a job that sees the commit reviewed
    /// already says so there).
    pub async fn description(&self, build: &str) -> String {
        let Ok(b) = self.here(build) else { return String::new() };
        self.json(b, "description").await.ok().and_then(|v| v["description"].as_str().map(str::to_string)).unwrap_or_default()
    }

    /// Stops a run, in the queue or building.
    pub async fn cancel(&self, queue: Option<&str>, build: Option<&str>) -> Result<(), Fail> {
        let build = match (build, queue) {
            (Some(b), _) => Some(b.to_string()),
            (None, Some(q)) => match self.queued(q).await? {
                Queued::Started(b) => Some(b),
                Queued::Cancelled => return Ok(()),
                Queued::Waiting => None,
            },
            _ => return Ok(()),
        };
        let u = match (&build, queue) {
            (Some(b), _) => self.here(b)?.join("stop").map_err(|e| Fail::Other(e.to_string()))?,
            (None, q) => {
                let id = q.unwrap_or("").trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string();
                let mut u = self.root("queue/cancelItem");
                u.query_pairs_mut().append_pair("id", &id);
                u
            }
        };
        match self.send(self.http.post(u)).await {
            // Jenkins answers a cancelled queue item with a redirect to a page that is gone.
            Err(Fail::Status(404)) => Ok(()),
            r => r.map(|_| ()),
        }
    }

    /// Settings → Test: the job is there, and takes the parameters set.
    pub async fn test(&self, params: &[(String, String)]) -> Result<String, Fail> {
        let v = self.json(self.url.clone(), "fullDisplayName,buildable,property[parameterDefinitions[name]]").await?;
        let name = v["fullDisplayName"].as_str().ok_or_else(|| Fail::Other("that address is not a job".into()))?;
        if v["buildable"] == false {
            return Err(Fail::Other(format!("{name} is disabled, or not a job that can be built")));
        }
        let takes: Vec<&str> = v["property"].as_array().into_iter().flatten().flat_map(|p| p["parameterDefinitions"].as_array().into_iter().flatten()).filter_map(|d| d["name"].as_str()).collect();
        let unknown: Vec<&str> = params.iter().map(|p| p.0.as_str()).filter(|n| !takes.contains(n)).collect();
        if !unknown.is_empty() {
            // Jenkins ignores them: a review could run without what they ask.
            return Err(Fail::Other(format!("{name} has no parameter {} (it takes {})", unknown.join(", "), if takes.is_empty() { "none; a new job learns them at its first build".into() } else { takes.join(", ") })));
        }
        Ok(format!("Connected: {name}{}", if self.auth.is_none() { " (not signed in: it needs JENKINS_TOKEN in the environment, and JENKINS_USER there or the user in Settings)" } else { "" }))
    }
}

fn outcome(b: &Value) -> Build {
    match b["result"].as_str() {
        _ if b["building"] == true => Build::Running,
        None => Build::Running,
        // Unstable: it went to its end (another run would post it all again).
        Some("SUCCESS" | "UNSTABLE") => Build::Success,
        Some("ABORTED" | "NOT_BUILT") => Build::Stopped,
        Some(_) => Build::Failed,
    }
}

/// A run's text parameters, by name.
fn named(b: &Value) -> Vec<(String, String)> {
    let all = b["actions"].as_array().into_iter().flatten().flat_map(|a| a["parameters"].as_array().into_iter().flatten());
    all.filter_map(|p| Some((p["name"].as_str()?.to_string(), p["value"].as_str()?.to_string()))).collect()
}

fn values(b: &Value) -> impl Iterator<Item = &str> {
    b["actions"].as_array().into_iter().flatten().flat_map(|a| a["parameters"].as_array().into_iter().flatten()).filter_map(|p| p["value"].as_str())
}

/// A run whose parameters have the pull request's link (…/pull/7, not
/// /pull/77), alone or in a longer text.
fn names_pr(b: &Value, pr: &str) -> bool {
    let pr = pr.to_ascii_lowercase();
    values(b).any(|v| {
        let v = v.to_ascii_lowercase();
        v.match_indices(&pr).any(|(i, _)| !v[i + pr.len()..].starts_with(|c: char| c.is_ascii_digit()))
    })
}

fn names_commit(b: &Value, head: &str) -> bool {
    head.len() >= 12 && (values(b).any(|v| v.contains(head)) || b["description"].as_str().is_some_and(|d| d.contains(&head[..12])))
}

/// "NAME=value; NAME=value" (or a line each) with {pr_url}, {repo},
/// {number}, {base}, {head}, {model} and {effort} filled in. One whose value came
/// out empty is left to the job's own default. "\n" in a value: a new line.
pub fn params(template: &str, facts: &[(&str, &str)]) -> Result<Vec<(String, String)>, String> {
    let mut out = vec![];
    for part in template.split(['\n', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let (name, value) = part.split_once('=').ok_or_else(|| format!("{part:?} is not NAME=value"))?;
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err(format!("{part:?} is not NAME=value"));
        }
        let mut v = value.trim().replace("\\n", "\n");
        for (k, x) in facts {
            v = v.replace(&format!("{{{k}}}"), x);
        }
        if !v.is_empty() {
            out.push((name.to_string(), v));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_jobs_address() {
        let of = |j: &str| job_url(j).map(|u| u.map(|u| u.to_string()));
        assert_eq!(of("").unwrap(), None);
        assert_eq!(of(" https://ci.example.com/x/job/review ").unwrap().unwrap(), "https://ci.example.com/x/job/review/");
        for bad in ["ci.example.com/job/review", "https://ci.example.com/", "file:///job/x", "https://dana:pw@ci.example.com/job/review"] {
            assert!(of(bad).is_err(), "{bad}");
        }
    }

    /// The environment's job and user, unless Settings has its own; the
    /// token is the environment's, and no setting ever holds it.
    #[test]
    fn settings_win_over_the_environment() {
        let vars = |l: &'static [(&str, &str)]| env_from(&move |n| l.iter().find(|v| v.0 == n).map(|v| v.1.to_string()));
        let e = vars(&[("JENKINS_REVIEW_JOB", "https://ci.example.com/job/review "), ("JENKINS_USER", ""), ("JENKINS_USER_ID", "dana"), ("JENKINS_API_TOKEN", "t0k")]);
        let at = Url::parse("https://ci.example.com/job/review/").unwrap();
        let auth = |s: &Settings, e: &Env| auth(s, e, &at).unwrap();
        let mut s = Settings::default();
        assert_eq!((job(&s, &e).as_str(), auth(&s, &e)), ("https://ci.example.com/job/review", Some(("dana".into(), "t0k".into()))));
        s.jenkins_review_job = "https://ci.example.com/job/other".into();
        s.jenkins_user = "lee".into();
        assert_eq!((job(&s, &e).as_str(), auth(&s, &e)), ("https://ci.example.com/job/other", Some(("lee".into(), "t0k".into()))));
        assert_eq!(auth(&s, &Env::default()), None, "a user alone does not sign in");
        assert_eq!(job(&Settings::default(), &Env::default()), "");
        // With its Jenkins named, the token goes nowhere else.
        let ci = |url: &str| super::auth(&s, &Env { url: url.into(), ..vars(&[("JENKINS_CI_USER_ID", "dana"), ("JENKINS_CI_TOKEN", "t0k")]) }, &at);
        assert_eq!(ci("https://ci.example.com/").unwrap(), Some(("lee".into(), "t0k".into())));
        assert!(ci("https://other.example.com").unwrap_err().to_string().contains("other.example.com") && ci("http://ci.example.com").is_err());
    }

    /// The token goes to the job's own host, whatever Jenkins names.
    #[test]
    fn links_stay_on_the_jobs_host() {
        let j = Job::new(Url::parse("https://ci.example.com/x/job/review/").unwrap(), None);
        assert_eq!(j.here("http://evil.example.net/x/job/review/5").unwrap().as_str(), "https://ci.example.com/x/job/review/5/");
        assert_eq!(j.here("//evil.example.net/a").unwrap().host_str(), Some("ci.example.com"));
        assert_eq!(j.root("queue/").as_str(), "https://ci.example.com/x/queue/");
    }

    /// A network's sign-in page in Jenkins' place: not connected, and it
    /// never sees the token.
    #[tokio::test]
    async fn a_sign_in_page_is_not_jenkins() {
        use axum::http::HeaderMap;
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let s = seen.clone();
        let router = axum::Router::new().fallback(move |h: HeaderMap| {
            if h.contains_key("authorization") {
                s.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            async { axum::response::Html("<form>Sign in to the network</form>") }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/job/review/", l.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        for auth in [Some(("dana".to_string(), "t0k".to_string())), None] {
            let j = Job::new(url.clone(), auth);
            assert!(matches!(j.test(&[]).await, Err(Fail::Away(m)) if m.contains("sign-in page")));
            assert!(j.start(&[]).await.is_err());
        }
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn parameters_from_the_template() {
        let facts = [("pr_url", "https://github.com/acme/shop/pull/7"), ("model", "opus"), ("effort", ""), ("base", "main")];
        let p = params("PR_URL={pr_url}; EFFORT={effort};\n PROPS=pr.url={pr_url}\\nbase={base}\\nfix=false ;", &facts).unwrap();
        assert_eq!(p, [("PR_URL".to_string(), "https://github.com/acme/shop/pull/7".to_string()), ("PROPS".into(), "pr.url=https://github.com/acme/shop/pull/7\nbase=main\nfix=false".into())], "an empty one is the job's own");
        assert!(params("PR_URL", &facts).is_err() && params("A B=1", &facts).is_err() && params("=x", &facts).is_err());
    }

    #[test]
    fn a_pull_request_in_a_runs_parameters() {
        let b = |v: &str| json!({"actions": [{}, {"parameters": [{"name": "N", "value": 3}, {"name": "P", "value": v}]}]});
        let pr = "https://github.com/acme/shop/pull/7";
        assert!(names_pr(&b(pr), pr) && names_pr(&b("a=1\npr.url=https://github.com/Acme/Shop/pull/7\nb=2"), pr));
        assert!(!names_pr(&b("https://github.com/acme/shop/pull/77"), pr) && !names_pr(&json!({}), pr));
        let head = "0123456789abcdef0123456789abcdef01234567";
        assert!(names_commit(&json!({"description": "for commit 0123456789ab"}), head) && names_commit(&b(head), head) && !names_commit(&b("0123"), head) && !names_commit(&b(""), ""));
    }
}
