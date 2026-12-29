//! What the side panel beside a chat can show, besides Outputs: a GitHub
//! pull request (prs.rs), a GitHub issue (here), a Jira ticket (jira.rs),
//! a Jenkins run or job (jenkins_page.rs).
//! Each is opened from its link, and known by that link.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::Shared;

/// One of the things a side panel tab shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Pr { repo: String, number: u64 },
    Issue { repo: String, number: u64 },
    /// A Jira ticket: its site ("https://acme.atlassian.net") and key.
    Ticket { site: String, key: String },
    /// A Jenkins run, or (no number) a job or folder: the job's address.
    Jenkins { job: String, number: Option<u64> },
}

impl Item {
    /// The item a link opens, if any: a GitHub pull request or issue, or a
    /// ticket's page on a Jira site (one of `sites`, or a host that looks
    /// like Jira's); a job or run on a Jenkins (one of `sites`, a host that
    /// looks like Jenkins', or a job in a folder).
    pub fn parse(url: &str, sites: &[String]) -> Option<Item> {
        let (scheme, after) = url.split_once("://")?;
        let no_query = after.split(['?', '#']).next()?;
        let p: Vec<&str> = no_query.split('/').collect();
        if p[0] == "github.com" && p.len() >= 5 {
            let number = p[4].parse().ok()?;
            let repo = format!("{}/{}", p[1], p[2]);
            crate::prs::valid_repo(&repo).ok()?;
            return match p[3] {
                "pull" => Some(Item::Pr { repo, number }),
                "issues" => Some(Item::Issue { repo, number }),
                _ => None,
            };
        }
        if let Some(first) = p.iter().position(|x| *x == "job").filter(|i| *i > 0) {
            let last = p.iter().rposition(|x| *x == "job")? + 1;
            if p.get(last)?.is_empty() {
                return None;
            }
            let job = format!("{scheme}://{}", p[..=last].join("/"));
            let root = format!("{scheme}://{}", p[..first].join("/"));
            let host = p[0].to_ascii_lowercase();
            let known = sites.iter().any(|s| s.trim_end_matches('/').eq_ignore_ascii_case(&root));
            let looks = host.contains("jenkins") || host.starts_with("ci.") || last > first + 1;
            return (known || looks).then(|| Item::Jenkins { job, number: p.get(last + 1).and_then(|n| n.parse().ok()) });
        }
        let at = no_query.find("/browse/")?;
        let key = no_query[at + 8..].trim_end_matches('/');
        if !crate::outputs::is_key(key) {
            return None;
        }
        let site = format!("{scheme}://{}", &no_query[..at]);
        let host = p[0].to_ascii_lowercase();
        let known = sites.iter().any(|s| crate::jira::norm_site(s).eq_ignore_ascii_case(&site));
        let looks = host.ends_with(".atlassian.net") || host.starts_with("jira.") || host.contains("jira");
        (known || looks).then(|| Item::Ticket { site, key: key.to_string() })
    }

    /// Its link, in one form.
    pub fn url(&self) -> String {
        match self {
            Item::Pr { repo, number } => format!("https://github.com/{repo}/pull/{number}"),
            Item::Issue { repo, number } => format!("https://github.com/{repo}/issues/{number}"),
            Item::Ticket { site, key } => format!("{site}/browse/{key}"),
            Item::Jenkins { job, number: Some(n) } => format!("{job}/{n}"),
            Item::Jenkins { job, number: None } => job.clone(),
        }
    }

    /// Its tab's name: "web#412", "web#77", "PROJ-5761".
    pub fn short(&self) -> String {
        match self {
            Item::Pr { repo, number } | Item::Issue { repo, number } => format!("{}#{number}", repo.rsplit('/').next().unwrap_or(repo)),
            Item::Ticket { key, .. } => key.clone(),
            Item::Jenkins { job, number } => {
                // "review #12"; a branch's job: "web/main #3" says more than "main".
                let names: Vec<&str> = job.split("/job/").skip(1).collect();
                let name = names[names.len().saturating_sub(2)..].join("/").replace("%252F", "/").replace("%2F", "/").replace("%20", " ");
                number.map_or(name.clone(), |n| format!("{name} #{n}"))
            }
        }
    }
}

/// A comment on an issue or a ticket, its body as Markdown.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Comment {
    pub author: String,
    pub created: String,
    pub body: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Label {
    pub name: String,
    /// Hex, without '#'.
    pub color: String,
}

/// A GitHub issue.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Issue {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// open or closed.
    pub state: String,
    /// completed, not_planned, reopened, or empty.
    pub reason: String,
    pub labels: Vec<Label>,
    pub assignees: Vec<String>,
    pub author: String,
    pub created: String,
    pub updated: String,
    pub body: String,
    /// Oldest first; the newest `COMMENTS` at most.
    pub comments: Vec<Comment>,
    pub comments_total: usize,
    /// Pull requests that mention it (its timeline's cross-references).
    pub prs: Vec<String>,
}

/// Comments kept: the newest this many.
pub const COMMENTS: usize = 50;

/// An issue from GitHub, with its newest comments and the pull requests
/// that mention it.
pub async fn issue(app: &Shared, repo: &str, number: u64) -> anyhow::Result<Issue> {
    crate::prs::valid_repo(repo)?;
    let token = crate::prs::token(app).await?;
    let http = crate::prs::client();
    let get = |url: String| {
        let r = http.get(url).bearer_auth(&token).header("Accept", "application/vnd.github+json").send();
        async move { anyhow::Ok(crate::prs::found(r.await?, repo, number)?.json::<Value>().await?) }
    };
    let api = format!("https://api.github.com/repos/{repo}/issues/{number}");
    let i = get(api.clone()).await?;
    // The last two pages of 100: the newest comments, oldest first.
    let total = i["comments"].as_u64().unwrap_or(0) as usize;
    let last = total.div_ceil(100).max(1);
    let mut comments = vec![];
    for page in last.saturating_sub(1).max(1)..=last {
        if total == 0 {
            break;
        }
        comments.extend(get(format!("{api}/comments?per_page=100&page={page}")).await?.as_array().cloned().unwrap_or_default());
    }
    let mut out = parse_issue(repo, &i, &comments);
    // Its timeline, for linked pull requests: left out if it fails.
    if let Ok(t) = get(format!("{api}/timeline?per_page=100")).await {
        out.prs = linked_prs(&t);
    }
    Ok(out)
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// An issue from GitHub's REST answers (the issue, its comments).
pub fn parse_issue(repo: &str, i: &Value, comments: &[Value]) -> Issue {
    let skip = comments.len().saturating_sub(COMMENTS);
    Issue {
        repo: repo.to_string(),
        number: i["number"].as_u64().unwrap_or(0),
        title: s(&i["title"]),
        url: s(&i["html_url"]),
        state: s(&i["state"]),
        reason: s(&i["state_reason"]),
        labels: i["labels"].as_array().into_iter().flatten().map(|l| Label { name: s(&l["name"]), color: s(&l["color"]) }).collect(),
        assignees: i["assignees"].as_array().into_iter().flatten().map(|a| s(&a["login"])).collect(),
        author: s(&i["user"]["login"]),
        created: s(&i["created_at"]),
        updated: s(&i["updated_at"]),
        body: s(&i["body"]),
        comments: comments.iter().skip(skip).map(|c| Comment { author: s(&c["user"]["login"]), created: s(&c["created_at"]), body: s(&c["body"]) }).collect(),
        comments_total: i["comments"].as_u64().map_or(comments.len(), |n| n as usize),
        prs: vec![],
    }
}

/// The pull requests an issue's timeline says mention it, each once.
pub fn linked_prs(timeline: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in timeline.as_array().into_iter().flatten() {
        let src = &e["source"]["issue"];
        if e["event"] == "cross-referenced" && src["pull_request"].is_object()
            && let Some(u) = src["html_url"].as_str()
            && !out.iter().any(|x| x == u)
        {
            out.push(u.to_string());
        }
    }
    out
}

/// "2026-12-08T09:14:03.112+0000" → "2026-12-08 09:14" (as written).
pub fn when(t: &str) -> String {
    let t = t.replace('T', " ");
    t.get(..16).map(str::to_string).unwrap_or(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_a_link_opens() {
        let sites = vec!["https://tickets.example.com".to_string()];
        let p = |u: &str| Item::parse(u, &sites);
        assert_eq!(p("https://github.com/acme/web/pull/412/files"), Some(Item::Pr { repo: "acme/web".into(), number: 412 }));
        assert_eq!(p("https://github.com/acme/web/issues/77#issuecomment-1"), Some(Item::Issue { repo: "acme/web".into(), number: 77 }));
        assert_eq!(p("https://github.com/acme/web/issues"), None);
        assert_eq!(p("https://github.com/acme/web/discussions/3"), None);
        let t = p("https://acme.atlassian.net/browse/PROJ-5761?atlOrigin=x").unwrap();
        assert_eq!(t, Item::Ticket { site: "https://acme.atlassian.net".into(), key: "PROJ-5761".into() });
        assert_eq!((t.url(), t.short()), ("https://acme.atlassian.net/browse/PROJ-5761".into(), "PROJ-5761".into()));
        // A known site (Settings, the chat's), a Server's context path.
        assert!(p("https://tickets.example.com/browse/OPS-1").is_some());
        assert_eq!(p("https://jira.example.com/jira/browse/OPS-1"), Some(Item::Ticket { site: "https://jira.example.com/jira".into(), key: "OPS-1".into() }));
        // Jenkins: a run (its console too), a job, a folder's; not any site's jobs.
        let j = p("https://jenkins.example.com/job/acme/job/feature%252Fcart/12/console").unwrap();
        assert_eq!((j.url().as_str(), j.short().as_str()), ("https://jenkins.example.com/job/acme/job/feature%252Fcart/12", "acme/feature/cart #12"));
        assert_eq!(p("https://jenkins.example.com/job/review/").unwrap().short(), "review");
        assert!(p("https://build.example.com/job/a/job/b/3").is_some() && p("https://tickets.example.com/job/a/3").is_some());
        assert_eq!(p("https://careers.example.com/job/engineer/123"), None);
        assert_eq!(p("https://jenkins.example.com/job/"), None);
        // Any other site's /browse/ page, and look-alike keys: not tickets.
        assert_eq!(p("https://shop.example.com/browse/PROJ-1"), None);
        assert_eq!(p("https://acme.atlassian.net/browse/UTF-8"), None);
        assert_eq!(Item::Issue { repo: "acme/web".into(), number: 77 }.short(), "web#77");
    }

    #[test]
    fn an_issue_from_githubs_answers() {
        let i = json!({"number": 77, "title": "Cart total is off by a cent", "html_url": "https://github.com/acme/web/issues/77", "state": "closed", "state_reason": "completed",
            "labels": [{"name": "bug", "color": "d73a4a"}], "assignees": [{"login": "dana"}], "user": {"login": "sam"},
            "created_at": "2026-12-01T08:00:00Z", "updated_at": "2026-12-02T09:30:00Z", "body": "Steps:\n\n1. Add two items", "comments": 60});
        let comments: Vec<Value> = (0..60).map(|n| json!({"user": {"login": format!("u{n}")}, "created_at": "2026-12-01T09:00:00Z", "body": format!("c{n}")})).collect();
        let x = parse_issue("acme/web", &i, &comments);
        assert_eq!((x.number, x.state.as_str(), x.reason.as_str(), x.author.as_str()), (77, "closed", "completed", "sam"));
        assert_eq!(x.labels, [Label { name: "bug".into(), color: "d73a4a".into() }]);
        assert_eq!(x.assignees, ["dana"]);
        assert_eq!((x.comments.len(), x.comments_total), (COMMENTS, 60));
        assert_eq!((x.comments[0].author.as_str(), x.comments.last().unwrap().body.as_str()), ("u10", "c59"), "the newest, oldest first");
        let tl = json!([
            {"event": "labeled"},
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {"html_url": "https://github.com/acme/web/pull/80", "pull_request": {"url": "x"}}}},
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {"html_url": "https://github.com/acme/web/issues/5"}}},
            {"event": "cross-referenced", "source": {"type": "issue", "issue": {"html_url": "https://github.com/acme/web/pull/80", "pull_request": {"url": "x"}}}},
        ]);
        assert_eq!(linked_prs(&tl), ["https://github.com/acme/web/pull/80"]);
        assert_eq!(when("2026-12-08T09:14:03.112+0000"), "2026-12-08 09:14");
    }

    /// A real public issue, read with the user's GitHub token
    /// (AWAK_LIVE_ISSUE=https://github.com/o/r/issues/N).
    #[tokio::test]
    async fn a_live_issue() {
        let Ok(url) = std::env::var("AWAK_LIVE_ISSUE") else { return };
        let Some(Item::Issue { repo, number }) = Item::parse(&url, &[]) else { panic!("not an issue link") };
        let dir = crate::test_dir().join("awak-live-issue");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let app = std::sync::Arc::new(crate::app::App::load(dir, "claude".into(), path).unwrap());
        let i = issue(&app, &repo, number).await.unwrap();
        assert_eq!(i.number, number);
        assert!(!i.title.is_empty() && !i.author.is_empty());
        eprintln!("{} #{}: {} ({}, {} comments, {} shown, PRs {:?})", i.repo, i.number, i.title, i.state, i.comments_total, i.comments.len(), i.prs);
    }
}
