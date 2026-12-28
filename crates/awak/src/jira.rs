//! A Jira ticket beside the chat, read from Jira's REST API with the
//! user's own credentials, from the environment: JIRA_TOKEN, with
//! JIRA_USER, the login email (Cloud: Basic, API v3), or without (a
//! Server/Data Center personal access token: Bearer, API v2), and JIRA_URL,
//! the site. JIRA_API_TOKEN, JIRA_EMAIL and JIRA_BASE_URL count too. awak
//! stores no secret: the token is never written, logged, sent to the web
//! app or handed to agents.

use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::Shared;
use crate::items::Comment;

/// Another ticket it names: its parent, a sub-task, a linked one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Rel {
    pub key: String,
    pub summary: String,
    pub status: String,
    /// The status's category: new, indeterminate (in progress) or done.
    pub category: String,
    /// How it is related: "blocks", "is blocked by", "sub-task", "parent".
    pub relation: String,
    pub kind: String,
}

/// A pull request in the ticket's development panel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DevPr {
    pub url: String,
    pub name: String,
    /// OPEN, MERGED, DECLINED.
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Ticket {
    pub key: String,
    /// Its Jira site ("https://acme.atlassian.net") and its page there.
    pub site: String,
    pub url: String,
    pub summary: String,
    /// Story, Bug, Task, Epic, ...
    pub kind: String,
    pub status: String,
    pub category: String,
    pub priority: String,
    pub assignee: String,
    pub reporter: String,
    pub labels: Vec<String>,
    pub fix_versions: Vec<String>,
    pub parent: Option<Rel>,
    pub subtasks: Vec<Rel>,
    pub links: Vec<Rel>,
    pub created: String,
    pub updated: String,
    /// As Markdown (from Jira's document format, or its rendered HTML).
    pub description: String,
    /// Oldest first; the newest `COMMENTS` at most.
    pub comments: Vec<Comment>,
    pub comments_total: usize,
    pub prs: Vec<DevPr>,
}

/// Why a ticket could not be read, for the panel to say what to do.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum Fail {
    /// No JIRA_TOKEN.
    NoToken { site: String },
    /// The token is for another site (or none is set for this one).
    OtherSite { site: String, ours: String },
    /// Jira answered with an error.
    Status { code: u16, message: String },
    Other { message: String },
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::NoToken { site } => write!(f, "No Jira credentials to read tickets on {site}: set JIRA_TOKEN (and JIRA_USER, your login email, for Jira Cloud; JIRA_URL for the site) in your shell, then restart awak."),
            Fail::OtherSite { site, ours } if ours.is_empty() => write!(f, "Set JIRA_URL={site} (or that site in Settings → Jira) to use your Jira token there."),
            Fail::OtherSite { site, ours } => write!(f, "Your Jira token is for {ours} (JIRA_URL), not {site}."),
            Fail::Status { code: 401 | 403, .. } => write!(f, "Jira did not accept the token (HTTP 401/403): check JIRA_TOKEN and JIRA_USER."),
            Fail::Status { code: 404, .. } => write!(f, "Not found, or your account cannot see it (HTTP 404)."),
            Fail::Status { code, message } => write!(f, "Jira answered HTTP {code}: {message}"),
            Fail::Other { message } => f.write_str(message),
        }
    }
}

/// Comments kept: the newest this many.
pub const COMMENTS: usize = 50;

const FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,created,updated,description,comment,parent,subtasks,issuelinks,fixVersions";

/// The Jira variables: the token, the email, the site.
pub const TOKEN_VARS: [&str; 2] = ["JIRA_TOKEN", "JIRA_API_TOKEN"];
pub const EMAIL_VARS: [&str; 2] = ["JIRA_USER", "JIRA_EMAIL"];
pub const URL_VARS: [&str; 2] = ["JIRA_URL", "JIRA_BASE_URL"];

/// The Jira credentials found in the environment.
#[derive(Clone, Default, PartialEq)]
pub struct Env {
    pub token: Option<String>,
    pub email: String,
    pub url: String,
    /// Read from the login shell (awak itself was started without them).
    pub from_shell: bool,
}

impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The token stays out of logs and test output.
        f.debug_struct("Env").field("token", &self.token.as_ref().map(|_| "set")).field("email", &self.email).field("url", &self.url).field("from_shell", &self.from_shell).finish()
    }
}

/// What Settings → Jira shows: which variables were found, no values but
/// the site's and the email's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct EnvStatus {
    pub token_set: bool,
    /// The variable each came from ("JIRA_USER"); empty: not set.
    pub token_var: String,
    pub email_var: String,
    pub email: String,
    pub url_var: String,
    pub url: String,
    pub from_shell: bool,
}

/// The variable for each part among the JIRA_* ones: the usual names
/// first, else one whose name says what it is (JIRA_PAT, JIRA_CLOUD_EMAIL,
/// JIRA_SITE, JIRA_HOST, ...), so whatever the user named them is found.
fn pick<'a>(vars: &'a std::collections::BTreeMap<String, String>, exact: &[&str], words: &[&str], fits: impl Fn(&str) -> bool) -> Option<(&'a String, &'a String)> {
    let set = |k: &&String, v: &&String| !v.trim().is_empty() && fits(v.trim()) && k.starts_with("JIRA_");
    exact
        .iter()
        .find_map(|n| vars.get_key_value(*n).filter(|(k, v)| set(k, v)))
        .or_else(|| vars.iter().find(|(k, v)| set(k, v) && words.iter().any(|w| k.contains(w))))
}

/// The variables from a lookup of JIRA_* names (the process's, then the
/// login shell's).
pub fn env_from(vars: &std::collections::BTreeMap<String, String>) -> (Env, EnvStatus) {
    let token = pick(vars, &TOKEN_VARS, &["TOKEN", "PAT", "API_KEY", "APIKEY", "SECRET", "PASSWORD"], |_| true);
    let email = pick(vars, &EMAIL_VARS, &["USER", "EMAIL", "LOGIN", "USERNAME"], |v| v.contains('@'));
    let url = pick(vars, &URL_VARS, &["URL", "SITE", "HOST", "BASE", "DOMAIN", "SERVER", "INSTANCE"], |v| v.contains('.') && !v.contains(' '));
    let url = url.map(|(n, v)| (n.clone(), norm_site(v)));
    let st = EnvStatus {
        token_set: token.is_some(),
        token_var: token.map(|t| t.0.clone()).unwrap_or_default(),
        email_var: email.map(|t| t.0.clone()).unwrap_or_default(),
        email: email.map(|t| t.1.trim().to_string()).unwrap_or_default(),
        url_var: url.as_ref().map(|t| t.0.clone()).unwrap_or_default(),
        url: url.as_ref().map(|t| t.1.clone()).unwrap_or_default(),
        from_shell: false,
    };
    (Env { token: token.map(|t| t.1.trim().to_string()), email: st.email.clone(), url: st.url.clone(), from_shell: false }, st)
}

static ENV: Mutex<Option<(Env, EnvStatus)>> = Mutex::new(None);

/// The Jira variables: awak's own environment, and (an app started from
/// the Dock or a launcher has no shell variables) the user's interactive
/// login shell's, so ones exported in ~/.zshrc or ~/.bashrc count; awak's
/// own win. Read once (at start, see `fill_settings`); `reload` reads them
/// again. Blocks up to a few seconds the first time: call it off the UI thread.
pub fn env() -> (Env, EnvStatus) {
    if let Some(e) = ENV.lock().unwrap().clone() {
        return e;
    }
    reload()
}

/// The variables as last read, without reading them (None: not yet).
pub fn env_cached() -> Option<(Env, EnvStatus)> {
    ENV.lock().unwrap().clone()
}

/// Reads the variables again (at start, and Settings → Jira → Test).
pub fn reload() -> (Env, EnvStatus) {
    let own: std::collections::BTreeMap<String, String> = std::env::vars().filter(|(k, _)| k.starts_with("JIRA_")).collect();
    let shell = shell_vars("JIRA_").unwrap_or_default();
    let mut all: std::collections::BTreeMap<String, String> = shell.into_iter().collect();
    all.extend(own.clone());
    let mut e = env_from(&all);
    // From the shell: any part awak's own environment did not give.
    let from_shell = [&e.1.token_var, &e.1.email_var, &e.1.url_var].iter().any(|n| !n.is_empty() && !own.contains_key(n.as_str()));
    e.0.from_shell = from_shell;
    e.1.from_shell = from_shell;
    *ENV.lock().unwrap() = Some(e.clone());
    e
}

/// The email from Settings when no variable gives one.
fn with_settings(e: &mut Env, s: &crate::app::Settings) {
    if e.email.is_empty() {
        e.email = s.jira_user.trim().to_string();
    }
}

/// At start: reads the variables, then fills Settings → Jira's site and
/// email with what they give, where those are still empty (the token
/// stays in the environment: it is never written).
pub fn fill_settings(app: &Shared) {
    let (e, _) = reload();
    fill_from(app, &e);
}

fn fill_from(app: &Shared, e: &Env) {
    let mut s = app.settings();
    let mut changed = false;
    if s.jira_site.trim().is_empty() && !e.url.is_empty() {
        s.jira_site = e.url.clone();
        changed = true;
    }
    if s.jira_user.trim().is_empty() && !e.email.is_empty() {
        s.jira_user = e.email.clone();
        changed = true;
    }
    if changed {
        app.save_settings(s);
    }
}

/// The variables of the user's interactive login shell whose names start
/// with `prefix` (JIRA_, JENKINS_), printed between markers (a shell's greeting may print
/// too); five seconds at most.
pub fn shell_vars(prefix: &'static str) -> Option<std::collections::HashMap<String, String>> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let script = format!("for n in $(env | sed -n 's/^\\({prefix}[A-Za-z0-9_]*\\)=.*/\\1/p'); do printf '\\001%s=%s\\002' \"$n\" \"$(printenv \"$n\")\"; done");
    let mut child = std::process::Command::new(shell)
        .args(["-ilc", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < std::time::Duration::from_secs(5) => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(parse_marked(&out))
}

/// "\x01NAME=value\x02" pieces, anything around them ignored.
fn parse_marked(out: &str) -> std::collections::HashMap<String, String> {
    out.split('\u{1}').skip(1).filter_map(|p| p.split('\u{2}').next()?.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect()
}

/// A site as "scheme://host[/path]", without a trailing slash (a bare
/// host gets https://).
pub fn norm_site(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() || s.contains("://") { s.to_string() } else { format!("https://{s}") }
}

/// How awak signs in to a Jira site.
#[derive(Clone, Debug, PartialEq)]
pub struct Auth {
    pub site: String,
    pub email: String,
    pub token: String,
}

impl Auth {
    /// The Authorization header: an email makes it Cloud (Basic with the
    /// API token); without one, a Server/Data Center personal access token.
    pub fn header(&self) -> String {
        if self.email.trim().is_empty() {
            format!("Bearer {}", self.token)
        } else {
            format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", self.email.trim(), self.token)))
        }
    }

    /// The REST API version: 3 on Cloud, 2 on Server/Data Center.
    pub fn api(&self) -> &'static str {
        if self.email.trim().is_empty() { "2" } else { "3" }
    }
}

/// The credentials for a ticket's site. The token goes only to its site
/// (`ours`: JIRA_URL, else the one in Settings), or, with none, to an
/// Atlassian Cloud site over https (never to any host a chat happened to
/// name).
pub fn auth_for(ours: &str, email: &str, token: Option<String>, site: &str) -> Result<Auth, Fail> {
    let (ours, site) = (norm_site(ours), norm_site(site));
    let Some(token) = token else { return Err(Fail::NoToken { site }) };
    let cloud = site.strip_prefix("https://").is_some_and(|h| !h.contains('/') && h.ends_with(".atlassian.net"));
    if (!ours.is_empty() && !ours.eq_ignore_ascii_case(&site)) || (ours.is_empty() && !cloud) {
        return Err(Fail::OtherSite { site, ours });
    }
    Ok(Auth { site, email: email.trim().to_string(), token })
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().user_agent(concat!("awak/", env!("CARGO_PKG_VERSION"))).timeout(std::time::Duration::from_secs(30)).build().unwrap_or_default()
}

/// A ticket from its site, with the user's credentials (Settings → Jira).
pub async fn ticket(app: &Shared, site: &str, key: &str) -> Result<Ticket, Fail> {
    let (mut e, _) = tokio::task::spawn_blocking(env).await.map_err(|e| Fail::Other { message: e.to_string() })?;
    with_settings(&mut e, &app.settings());
    ticket_with(&e, &app.settings().jira_site, site, key).await
}

/// A ticket with these credentials (and the site in Settings).
pub async fn ticket_with(e: &Env, settings_site: &str, site: &str, key: &str) -> Result<Ticket, Fail> {
    let auth = auth_for(&our_site(e, settings_site), &e.email, e.token.clone(), site)?;
    fetch(&auth, key).await
}

/// The site the token is for: JIRA_URL, else the one in Settings.
pub fn our_site(e: &Env, settings_site: &str) -> String {
    if e.url.is_empty() { norm_site(settings_site) } else { e.url.clone() }
}

/// Reads a ticket (and, if it can, the pull requests in its development panel).
pub async fn fetch(auth: &Auth, key: &str) -> Result<Ticket, Fail> {
    if !crate::outputs::is_key(key) && !key.split_once('-').is_some_and(|(p, n)| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && n.chars().all(|c| c.is_ascii_digit())) {
        return Err(Fail::Other { message: format!("not a ticket key: {key}") });
    }
    let http = client();
    let url = format!("{}/rest/api/{}/issue/{key}?fields={FIELDS}&expand=renderedFields", auth.site, auth.api());
    let v = get(&http, auth, &url).await?;
    let mut t = parse_ticket(&auth.site, &v);
    // The development panel's pull requests: not part of the public API,
    // so a failure here only leaves them out.
    if let Some(id) = v["id"].as_str() {
        let dev = format!("{}/rest/dev-status/latest/issue/detail?issueId={id}&applicationType=GitHub&dataType=pullrequest", auth.site);
        if let Ok(Ok(d)) = tokio::time::timeout(std::time::Duration::from_secs(8), get(&http, auth, &dev)).await {
            t.prs = dev_prs(&d);
        }
    }
    Ok(t)
}

async fn get(http: &reqwest::Client, auth: &Auth, url: &str) -> Result<Value, Fail> {
    let r = http
        .get(url)
        .header("Authorization", auth.header())
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| Fail::Other { message: format!("Could not reach {}: {}", auth.site, e.without_url()) })?;
    let code = r.status();
    if !code.is_success() {
        let body: Value = r.json().await.unwrap_or_default();
        let message = body["errorMessages"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
        return Err(Fail::Status { code: code.as_u16(), message: if message.is_empty() { code.canonical_reason().unwrap_or("").to_string() } else { message } });
    }
    r.json().await.map_err(|e| Fail::Other { message: format!("Jira's answer: {e}") })
}

/// Who the token signs in as (Settings → Jira → Test): "Dana Lee
/// (dana@example.com)", or why not.
pub async fn myself(app: &Shared) -> Result<String, String> {
    let (mut e, _) = tokio::task::spawn_blocking(reload).await.map_err(|e| e.to_string())?;
    with_settings(&mut e, &app.settings());
    myself_with(&e, &app.settings().jira_site).await
}

/// Who these credentials sign in as.
pub async fn myself_with(e: &Env, settings_site: &str) -> Result<String, String> {
    let site = our_site(e, settings_site);
    if site.is_empty() {
        return Err("Set JIRA_URL (or the Jira site here), e.g. https://acme.atlassian.net.".into());
    }
    let auth = auth_for(&site, &e.email, e.token.clone(), &site).map_err(|e| e.to_string())?;
    let v = get(&client(), &auth, &format!("{site}/rest/api/{}/myself", auth.api())).await.map_err(|e| match e {
        Fail::Status { code, .. } => format!("HTTP {code}: {e}"),
        e => e.to_string(),
    })?;
    let name = v["displayName"].as_str().unwrap_or("?");
    Ok(match v["emailAddress"].as_str().filter(|e| !e.is_empty()) {
        Some(e) => format!("Signed in as {name} ({e})"),
        None => format!("Signed in as {name}"),
    })
}

/// The key of the ticket assigned to you that changed last (a live
/// check's sample; read only).
#[cfg(test)]
pub async fn first_of_mine(auth: &Auth) -> Result<String, Fail> {
    let jql = "assignee%20%3D%20currentUser()%20ORDER%20BY%20updated%20DESC";
    let v = get(&client(), auth, &format!("{}/rest/api/{}/search/jql?jql={jql}&maxResults=1&fields=summary", auth.site, auth.api())).await?;
    v["issues"][0]["key"].as_str().map(str::to_string).ok_or(Fail::Other { message: "no ticket assigned to you".into() })
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn rel(v: &Value, relation: &str) -> Rel {
    let f = &v["fields"];
    Rel {
        key: s(&v["key"]),
        summary: s(&f["summary"]),
        status: s(&f["status"]["name"]),
        category: s(&f["status"]["statusCategory"]["key"]),
        relation: relation.to_string(),
        kind: s(&f["issuetype"]["name"]),
    }
}

/// A ticket from Jira's answer: Markdown from its document format (v3) or
/// its rendered HTML (v2), the newest comments.
pub fn parse_ticket(site: &str, v: &Value) -> Ticket {
    let f = &v["fields"];
    let r = &v["renderedFields"];
    let text = |raw: &Value, html: &Value| -> String {
        if raw.is_object() {
            adf_to_md(raw)
        } else if let Some(h) = html.as_str().filter(|h| !h.trim().is_empty()) {
            html_to_md(h)
        } else {
            s(raw)
        }
    };
    let all = f["comment"]["comments"].as_array().cloned().unwrap_or_default();
    let rendered = r["comment"]["comments"].as_array().cloned().unwrap_or_default();
    let skip = all.len().saturating_sub(COMMENTS);
    let comments = all
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(i, c)| Comment {
            author: s(&c["author"]["displayName"]),
            created: s(&c["created"]),
            body: text(&c["body"], rendered.get(i).map_or(&Value::Null, |x| &x["body"])),
        })
        .collect();
    let links = f["issuelinks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| match (l["outwardIssue"].is_object(), l["inwardIssue"].is_object()) {
            (true, _) => Some(rel(&l["outwardIssue"], l["type"]["outward"].as_str().unwrap_or("relates to"))),
            (_, true) => Some(rel(&l["inwardIssue"], l["type"]["inward"].as_str().unwrap_or("relates to"))),
            _ => None,
        })
        .collect();
    let key = s(&v["key"]);
    Ticket {
        url: format!("{site}/browse/{key}"),
        key,
        site: site.to_string(),
        summary: s(&f["summary"]),
        kind: s(&f["issuetype"]["name"]),
        status: s(&f["status"]["name"]),
        category: s(&f["status"]["statusCategory"]["key"]),
        priority: s(&f["priority"]["name"]),
        assignee: f["assignee"]["displayName"].as_str().unwrap_or("Unassigned").to_string(),
        reporter: s(&f["reporter"]["displayName"]),
        labels: f["labels"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect(),
        fix_versions: f["fixVersions"].as_array().into_iter().flatten().map(|x| s(&x["name"])).filter(|x| !x.is_empty()).collect(),
        parent: f["parent"].is_object().then(|| rel(&f["parent"], "parent")),
        subtasks: f["subtasks"].as_array().into_iter().flatten().map(|x| rel(x, "sub-task")).collect(),
        links,
        created: s(&f["created"]),
        updated: s(&f["updated"]),
        description: text(&f["description"], &r["description"]),
        comments,
        comments_total: f["comment"]["total"].as_u64().map_or(all.len(), |n| n as usize),
        prs: vec![],
    }
}

/// The pull requests in a development panel's answer.
pub fn dev_prs(v: &Value) -> Vec<DevPr> {
    v["detail"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["pullRequests"].as_array().cloned().unwrap_or_default())
        .map(|p| DevPr { url: s(&p["url"]), name: s(&p["name"]), status: s(&p["status"]) })
        .filter(|p| p.url.starts_with("https://"))
        .collect()
}

/// Jira's document format (ADF) as Markdown: paragraphs, headings, lists,
/// code, quotes, panels, tables, links, mentions; anything else by its text.
pub fn adf_to_md(doc: &Value) -> String {
    block(doc).trim().to_string()
}

fn children(v: &Value) -> impl Iterator<Item = &Value> {
    v["content"].as_array().into_iter().flatten()
}

fn block(v: &Value) -> String {
    let inner = || children(v).map(block).filter(|b| !b.is_empty()).collect::<Vec<_>>().join("\n\n");
    match v["type"].as_str().unwrap_or("") {
        "doc" => inner(),
        "paragraph" => inline(v),
        "heading" => format!("{} {}", "#".repeat(v["attrs"]["level"].as_u64().unwrap_or(3).clamp(1, 6) as usize), inline(v)),
        "bulletList" | "orderedList" => {
            let ordered = v["type"] == "orderedList";
            let first = v["attrs"]["order"].as_u64().unwrap_or(1);
            let mut out = vec![];
            for (n, item) in (first..).zip(children(v)) {
                let marker = if ordered { format!("{n}. ") } else { "- ".into() };
                let body = children(item).map(block).collect::<Vec<_>>().join("\n");
                let pad = " ".repeat(marker.len());
                let body = body.lines().enumerate().map(|(i, l)| if i == 0 { l.to_string() } else { format!("{pad}{l}") }).collect::<Vec<_>>().join("\n");
                out.push(format!("{marker}{body}"));
            }
            out.join("\n")
        }
        "codeBlock" => format!("```{}\n{}\n```", v["attrs"]["language"].as_str().unwrap_or(""), children(v).map(|t| t["text"].as_str().unwrap_or("")).collect::<String>()),
        "blockquote" | "panel" => inner().lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n"),
        "rule" => "---".into(),
        "table" => {
            let mut rows = vec![];
            for (i, row) in children(v).enumerate() {
                let cells: Vec<String> = children(row).map(|c| children(c).map(inline).collect::<Vec<_>>().join(" ").replace('|', "\\|")).collect();
                rows.push(format!("| {} |", cells.join(" | ")));
                if i == 0 {
                    rows.push(format!("|{}", "---|".repeat(cells.len().max(1))));
                }
            }
            rows.join("\n")
        }
        "mediaSingle" | "mediaGroup" | "media" => "[attachment]".into(),
        "blockCard" | "embedCard" => v["attrs"]["url"].as_str().unwrap_or("").to_string(),
        "text" | "hardBreak" | "mention" | "emoji" | "inlineCard" | "status" | "date" => inline_node(v),
        _ if v["content"].is_array() => {
            // An expand, a layout, a task list: its blocks (or its text).
            let parts: Vec<String> = children(v).map(block).filter(|b| !b.is_empty()).collect();
            if children(v).all(|c| c["type"] == "text") { inline(v) } else { parts.join("\n\n") }
        }
        _ => String::new(),
    }
}

fn inline(v: &Value) -> String {
    children(v).map(inline_node).collect()
}

fn inline_node(v: &Value) -> String {
    let a = &v["attrs"];
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            let mut t = v["text"].as_str().unwrap_or("").to_string();
            for m in v["marks"].as_array().into_iter().flatten() {
                t = match m["type"].as_str().unwrap_or("") {
                    "code" => format!("`{t}`"),
                    "strong" => format!("**{t}**"),
                    "em" => format!("*{t}*"),
                    "strike" => format!("~~{t}~~"),
                    "link" => format!("[{t}]({})", m["attrs"]["href"].as_str().unwrap_or("")),
                    _ => t,
                };
            }
            t
        }
        "hardBreak" => "  \n".into(),
        "mention" => a["text"].as_str().map(|t| if t.starts_with('@') { t.to_string() } else { format!("@{t}") }).unwrap_or_default(),
        "emoji" => a["text"].as_str().or(a["shortName"].as_str()).unwrap_or("").to_string(),
        "inlineCard" => a["url"].as_str().unwrap_or("").to_string(),
        "status" => format!("[{}]", a["text"].as_str().unwrap_or("")),
        "date" => a["timestamp"].as_str().and_then(|t| t.parse::<i64>().ok()).and_then(chrono::DateTime::from_timestamp_millis).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default(),
        _ => inline(v),
    }
}

/// Jira's rendered HTML as Markdown, roughly: paragraphs, breaks, lists,
/// links, bold, code; other tags dropped, entities decoded.
pub fn html_to_md(html: &str) -> String {
    let mut out = String::new();
    let mut href: Vec<Option<String>> = vec![];
    let mut link_start: Vec<usize> = vec![];
    let mut rest = html;
    let mut pre = false;
    while let Some(lt) = rest.find('<') {
        out.push_str(&entities(&rest[..lt], pre));
        let Some(gt) = rest[lt..].find('>') else {
            rest = &rest[lt..];
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let close = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
        match (name.as_str(), close) {
            ("br", _) => out.push_str("  \n"),
            ("p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "table" | "blockquote", true) => out.push_str("\n\n"),
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => out.push_str("### "),
            ("li", false) => out.push_str("\n- "),
            ("tr", true) => out.push('\n'),
            ("td" | "th", false) => out.push_str(" | "),
            ("b" | "strong", _) => out.push_str("**"),
            ("i" | "em", _) => out.push('*'),
            ("code" | "tt", _) if !pre => out.push('`'),
            ("pre", false) => {
                pre = true;
                out.push_str("\n```\n");
            }
            ("pre", true) => {
                pre = false;
                out.push_str("\n```\n\n");
            }
            ("a", false) => {
                let h = tag.split("href=\"").nth(1).and_then(|h| h.split('"').next()).map(|h| entities(h, true));
                href.push(h);
                link_start.push(out.len());
            }
            ("a", true) => {
                if let (Some(Some(h)), Some(start)) = (href.pop(), link_start.pop()) {
                    let label = out[start..].to_string();
                    out.truncate(start);
                    if label.trim().is_empty() || label == h { out.push_str(&h) } else { out.push_str(&format!("[{label}]({h})")) }
                }
            }
            _ => {}
        }
    }
    out.push_str(&entities(rest, pre));
    // No more than one blank line in a row.
    let mut lines: Vec<&str> = vec![];
    for l in out.lines() {
        let l = if l.trim().is_empty() { "" } else { l };
        if l.is_empty() && lines.last().is_none_or(|p| p.is_empty()) {
            continue;
        }
        lines.push(l);
    }
    lines.join("\n").trim().to_string()
}

fn entities(t: &str, keep_space: bool) -> String {
    let t = t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").replace("&amp;", "&");
    if keep_space { t } else { t.replace('\n', " ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A Cloud answer as Jira gives it (v3, renderedFields expanded),
    /// trimmed to the fields asked for.
    pub fn sample() -> Value {
        serde_json::from_str(include_str!("gui/testdata/jira-issue.json")).unwrap()
    }

    #[test]
    fn a_ticket_from_jiras_answer() {
        let t = parse_ticket("https://acme.atlassian.net", &sample());
        assert_eq!((t.key.as_str(), t.url.as_str()), ("PROJ-5761", "https://acme.atlassian.net/browse/PROJ-5761"));
        assert_eq!((t.kind.as_str(), t.status.as_str(), t.category.as_str(), t.priority.as_str()), ("Story", "In Review", "indeterminate", "High"));
        assert_eq!((t.assignee.as_str(), t.reporter.as_str()), ("Dana Lee", "Sam Okafor"));
        assert_eq!(t.labels, ["checkout", "web"]);
        assert_eq!(t.fix_versions, ["2026.12"]);
        let p = t.parent.as_ref().unwrap();
        assert_eq!((p.key.as_str(), p.kind.as_str(), p.relation.as_str()), ("PROJ-5500", "Epic", "parent"));
        assert_eq!(t.subtasks.iter().map(|r| (r.key.as_str(), r.category.as_str())).collect::<Vec<_>>(), [("PROJ-5762", "done"), ("PROJ-5763", "new")]);
        assert_eq!(t.links.iter().map(|r| (r.relation.as_str(), r.key.as_str())).collect::<Vec<_>>(), [("blocks", "PROJ-5774"), ("is blocked by", "OPS-88")]);
        // The description, from its document format.
        assert!(t.description.starts_with("### Why\n\nThe cart page calls the **old** pricing API"), "{}", t.description);
        assert!(t.description.contains("- Prices come from `/v2/price`\n- Old client removed"), "{}", t.description);
        assert!(t.description.contains("[the design doc](https://docs.example.com/cart)"));
        assert!(t.description.contains("```ts\nconst p = await price(id)\n```"));
        assert!(t.description.contains("> Ship behind the flag."));
        assert!(t.description.contains("| Env | State |\n|---|---|\n| staging | done |"), "{}", t.description);
        assert!(t.description.contains("@Dana Lee"));
        // Comments, oldest first, with their total.
        assert_eq!(t.comments_total, 3);
        assert_eq!(t.comments.iter().map(|c| c.author.as_str()).collect::<Vec<_>>(), ["Sam Okafor", "Dana Lee", "Lee Park"]);
        assert_eq!(t.comments[1].body, "PR is up: https://github.com/acme/web/pull/412  \nReady for review.");
    }

    #[test]
    fn a_server_ticket_from_its_rendered_html() {
        let v = json!({"key": "OPS-9", "fields": {"summary": "S", "description": "h3. Wiki markup", "status": {"name": "Open", "statusCategory": {"key": "new"}},
            "comment": {"comments": [{"author": {"displayName": "A"}, "created": "x", "body": "*wiki*"}], "total": 1}},
            "renderedFields": {"description": "<h3>Steps</h3><p>Run <code>make</code> &amp; see <a href=\"https://x.example.com/a?b=1&amp;c=2\">the log</a>.<br/>Then:</p><ul><li>one</li><li>two</li></ul><pre>a &lt; b\nc</pre>",
            "comment": {"comments": [{"body": "<p><b>Done</b></p>"}]}}});
        let t = parse_ticket("https://jira.example.com", &v);
        assert_eq!(t.description, "### Steps\n\nRun `make` & see [the log](https://x.example.com/a?b=1&c=2).  \nThen:\n\n- one\n- two\n\n```\na < b\nc\n```");
        assert_eq!(t.comments[0].body, "**Done**");
        assert_eq!(t.assignee, "Unassigned");
    }

    #[test]
    fn the_token_goes_only_to_its_site() {
        let tok = || Some("t0k".to_string());
        // Cloud: Basic with the email; Server: Bearer.
        let a = auth_for("https://acme.atlassian.net/", "dana@example.com", tok(), "https://acme.atlassian.net").unwrap();
        assert_eq!(a.header(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("dana@example.com:t0k")));
        assert_eq!(a.api(), "3");
        let a = auth_for("https://jira.example.com", "", tok(), "https://jira.example.com").unwrap();
        assert_eq!((a.header().as_str(), a.api()), ("Bearer t0k", "2"));
        // No site in Settings: only an Atlassian Cloud site over https.
        assert!(auth_for("", "d@x", tok(), "https://acme.atlassian.net").is_ok());
        assert_eq!(auth_for("", "d@x", tok(), "https://jira.evil.example.com"), Err(Fail::OtherSite { site: "https://jira.evil.example.com".into(), ours: "".into() }));
        assert!(auth_for("", "d@x", tok(), "http://acme.atlassian.net").is_err());
        assert!(auth_for("", "d@x", tok(), "https://evil.example.com/x.atlassian.net").is_err());
        // A site in Settings: that one only.
        assert!(matches!(auth_for("https://acme.atlassian.net", "d@x", tok(), "https://other.atlassian.net"), Err(Fail::OtherSite { .. })));
        assert_eq!(auth_for("https://acme.atlassian.net", "d@x", None, "https://acme.atlassian.net"), Err(Fail::NoToken { site: "https://acme.atlassian.net".into() }));
    }

    /// At start, Settings' empty site and email take the variables'; ones
    /// the user set stay, and the token is never written.
    #[test]
    fn settings_filled_from_the_variables() {
        let dir = crate::test_dir().join(format!("awak-jira-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let m: std::collections::BTreeMap<String, String> =
            [("JIRA_SECRET_TOKEN", "s3cret"), ("JIRA_LOGIN", "dana@example.com"), ("JIRA_HOST", "acme.atlassian.net")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let (e, _) = env_from(&m);
        fill_from(&app, &e);
        let s = app.settings();
        assert_eq!((s.jira_site.as_str(), s.jira_user.as_str()), ("https://acme.atlassian.net", "dana@example.com"));
        assert!(!std::fs::read_to_string(dir.join("settings.json")).unwrap().contains("s3cret"), "the token is not written");
        let mut s = app.settings();
        s.jira_user = "lee@example.com".into();
        app.save_settings(s);
        fill_from(&app, &e);
        assert_eq!(app.settings().jira_user, "lee@example.com", "the user's own value stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn credentials_from_the_environment() {
        let vars = |pairs: &[(&str, &str)]| {
            let m: std::collections::BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            env_from(&m)
        };
        // Named otherwise: found by what their names say.
        let (e, st) = vars(&[("JIRA_PAT", "p1"), ("JIRA_CLOUD_EMAIL", "dana@example.com"), ("JIRA_SITE", "acme.atlassian.net"), ("JIRA_PROJECT", "PROJ")]);
        assert_eq!((st.token_var.as_str(), st.email_var.as_str(), st.url_var.as_str()), ("JIRA_PAT", "JIRA_CLOUD_EMAIL", "JIRA_SITE"));
        assert_eq!((e.token.as_deref(), e.url.as_str()), (Some("p1"), "https://acme.atlassian.net"), "a bare host gets https://");
        let (_, st) = vars(&[("JIRA_USER_TOKEN", "t"), ("JIRA_HOST", "not a site")]);
        assert_eq!((st.token_var.as_str(), st.email_var.as_str(), st.url_var.as_str()), ("JIRA_USER_TOKEN", "", ""), "a token is not an email; text is not a site");
        assert_eq!(vars(&[("OTHER_TOKEN", "x")]).1.token_var, "", "only JIRA_ ones");
        // Nothing set.
        let (e, st) = vars(&[]);
        assert_eq!((e.token, st.token_set, st.url.as_str()), (None, false, ""));
        // Cloud: token, email, site (trailing slash dropped).
        let (e, st) = vars(&[("JIRA_TOKEN", " t0k\n"), ("JIRA_USER", "dana@example.com"), ("JIRA_URL", "https://acme.atlassian.net/"), ("JIRA_API_TOKEN", "older")]);
        assert_eq!((e.token.as_deref(), e.email.as_str(), e.url.as_str()), (Some("t0k"), "dana@example.com", "https://acme.atlassian.net"));
        assert_eq!((st.token_var.as_str(), st.email_var.as_str(), st.url_var.as_str()), ("JIRA_TOKEN", "JIRA_USER", "JIRA_URL"));
        assert_eq!(auth_for(&our_site(&e, ""), &e.email, e.token.clone(), "https://acme.atlassian.net").unwrap().api(), "3");
        // The other names; no email: a Server/Data Center token.
        let (e, st) = vars(&[("JIRA_API_TOKEN", "pat"), ("JIRA_USER", ""), ("JIRA_BASE_URL", "https://jira.example.com")]);
        assert_eq!(st.token_var, "JIRA_API_TOKEN");
        assert_eq!(vars(&[("JIRA_EMAIL", "d@x")]).1.email_var, "JIRA_EMAIL");
        assert_eq!((st.url_var.as_str(), st.email_var.as_str()), ("JIRA_BASE_URL", ""));
        assert_eq!(auth_for(&our_site(&e, "https://other.example.com"), &e.email, e.token.clone(), "https://jira.example.com").unwrap().header(), "Bearer pat");
        // No JIRA_URL: the site in Settings.
        let (e, _) = vars(&[("JIRA_API_TOKEN", "pat")]);
        assert_eq!(our_site(&e, "https://jira.example.com/"), "https://jira.example.com");
        // The token stays out of what is shown and logged.
        let (e, st) = vars(&[("JIRA_TOKEN", "s3cret"), ("JIRA_USER", "dana@example.com")]);
        assert!(!serde_json::to_string(&st).unwrap().contains("s3cret") && !format!("{e:?}").contains("s3cret"));
        // A login shell's output, its greeting around the variables.
        let m = parse_marked("Welcome!\n\u{1}JIRA_TOKEN=abc=d\u{2}\u{1}JIRA_USER=\u{2}motd");
        assert_eq!((m["JIRA_TOKEN"].as_str(), m["JIRA_USER"].as_str()), ("abc=d", ""));
    }

    /// A fake Jira: the ticket, its development panel, who you are; 401
    /// for a wrong token, 404 for an unknown key.
    #[tokio::test]
    async fn read_from_a_fake_jira() {
        use axum::{Router, extract::Path, http::HeaderMap, http::StatusCode, routing::get};
        let ok = |h: &HeaderMap| h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer good");
        let app = Router::new()
            .route("/rest/api/2/issue/{key}", get(move |Path(key): Path<String>, h: HeaderMap| async move {
                if !ok(&h) {
                    return (StatusCode::UNAUTHORIZED, axum::Json(json!({"errorMessages": ["You are not authenticated."]})));
                }
                if key != "PROJ-5761" {
                    return (StatusCode::NOT_FOUND, axum::Json(json!({"errorMessages": ["Issue does not exist or you do not have permission to see it."]})));
                }
                (StatusCode::OK, axum::Json(sample()))
            }))
            .route("/rest/dev-status/latest/issue/detail", get(|| async {
                axum::Json(json!({"detail": [{"pullRequests": [{"url": "https://github.com/acme/web/pull/412", "name": "Use the new pricing API", "status": "OPEN"}]}]}))
            }))
            .route("/rest/api/2/myself", get(move |h: HeaderMap| async move {
                if ok(&h) { (StatusCode::OK, axum::Json(json!({"displayName": "Dana Lee", "emailAddress": "dana@example.com"}))) } else { (StatusCode::UNAUTHORIZED, axum::Json(json!({}))) }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let auth = |t: &str| Auth { site: site.clone(), email: String::new(), token: t.into() };
        let t = fetch(&auth("good"), "PROJ-5761").await.unwrap();
        assert_eq!((t.key.as_str(), t.summary.as_str()), ("PROJ-5761", "Use the new pricing API on the cart page"));
        assert_eq!(t.url, format!("{site}/browse/PROJ-5761"));
        assert_eq!(t.prs, [DevPr { url: "https://github.com/acme/web/pull/412".into(), name: "Use the new pricing API".into(), status: "OPEN".into() }]);
        let e = fetch(&auth("bad"), "PROJ-5761").await.unwrap_err();
        assert_eq!(e, Fail::Status { code: 401, message: "You are not authenticated.".into() });
        assert!(e.to_string().contains("JIRA_TOKEN"));
        let e = fetch(&auth("good"), "PROJ-1").await.unwrap_err();
        assert!(matches!(e, Fail::Status { code: 404, .. }) && e.to_string().contains("404"), "{e}");
        assert!(fetch(&auth("good"), "../x").await.is_err());
        // Through the variables: no token; a wrong one; Test; another site.
        let e = |t: Option<&str>| Env { token: t.map(str::to_string), email: String::new(), url: String::new(), from_shell: false };
        assert!(matches!(ticket_with(&e(None), &site, &site, "PROJ-5761").await, Err(Fail::NoToken { .. })));
        assert!(Fail::NoToken { site: site.clone() }.to_string().contains("JIRA_TOKEN"));
        assert!(myself_with(&e(Some("bad")), &format!("{site}/")).await.unwrap_err().starts_with("HTTP 401"));
        assert_eq!(myself_with(&e(Some("good")), &site).await.unwrap(), "Signed in as Dana Lee (dana@example.com)");
        let with_url = Env { url: site.clone(), ..e(Some("good")) };
        assert_eq!(ticket_with(&with_url, "", &site, "PROJ-5761").await.unwrap().key, "PROJ-5761");
        assert!(matches!(ticket_with(&with_url, "", "https://other.atlassian.net", "PROJ-5761").await, Err(Fail::OtherSite { .. })));
        assert!(myself_with(&e(Some("good")), "").await.unwrap_err().contains("JIRA_URL"));
    }
}
