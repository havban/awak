//! The user's own pull requests, followed up: when a chat opens one (`gh pr
//! create`) or asks for a review of one in Slack or Teams, awak watches it
//! with gh (no AI) and, for a Teams thread, that thread too, and wakes the
//! chat when reviewers answer, so it acts on what they said: fixes what
//! they asked for, answers questions, says when it is ready. It stops when
//! the PR is merged or closed. awak does this itself, so it works even
//! where an agent may not run `awak watch`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::app::Shared;
use crate::ops::WATCH;
use crate::pagewatch::PageWatch;

/// How a follow-up watch's task starts (to tell it from other watches).
pub const HEAD: &str = "Your pull request";

/// `gh pr create` calls waiting for their result: tool id → chat.
static CREATING: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The GitHub user gh is signed in as (asked once).
static ME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

/// GitHub pull request links in a text, canonical, each once.
pub fn pr_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, _) in text.match_indices("https://github.com/") {
        let link: String = text[i..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '>' | '"' | '\'' | '`' | ',')).collect();
        if let Some((repo, n)) = crate::review::parse_pr(&link) {
            let c = format!("https://github.com/{repo}/pull/{n}");
            if !out.contains(&c) {
                out.push(c);
            }
        }
    }
    out
}

/// A chat's tool call: a `gh pr create` is remembered until its result.
pub fn note_call(workspace: &str, block: &Value) {
    if block["name"] == "Bash" && block["input"]["command"].as_str().is_some_and(|c| c.contains("gh pr create")) {
        CREATING.lock().unwrap().get_or_insert_with(HashMap::new).insert(block["id"].as_str().unwrap_or("").to_string(), workspace.to_string());
    }
}

/// Its result: the PR it opened is followed by that chat.
pub fn note_result(app: &Shared, block: &Value) {
    let Some(ws) = block["tool_use_id"].as_str().and_then(|id| CREATING.lock().unwrap().as_mut().and_then(|m| m.remove(id))) else { return };
    if block["is_error"] == true {
        return;
    }
    for url in pr_links(&crate::chat::text_of(&block["content"])) {
        follow(app, &ws, &url, None);
    }
}

/// A post that went out: a pull request it asks about is followed by the
/// chat that posted it (and, in Teams, that thread).
pub fn posted(app: &Shared, p: &crate::posts::Post) {
    // A new post in a channel is a thread of its own: that one, not the channel.
    let new = p.link.clone().filter(|_| p.own && (p.place.contains("/l/channel/") || (p.app == "slack" && !p.place.contains("(thread "))));
    let thread = (p.app == "teams" && p.place.contains("/l/")).then(|| new.clone().unwrap_or(p.place.clone()));
    let slack = (p.app == "slack").then(|| new.map_or(p.place.clone(), |l| format!("{}, {l}", p.place)));
    for url in pr_links(&p.text) {
        follow(app, &p.workspace, &url, thread.clone().map(Place::Teams).or_else(|| slack.clone().map(Place::Slack)));
    }
}

/// Where the request for a review was posted.
#[derive(Clone)]
pub enum Place {
    /// A Teams message's link (watched too).
    Teams(String),
    /// A Slack channel and thread (read by the chat with its connector).
    Slack(String),
}

/// What the chat is to do when the PR changes.
pub fn pr_prompt(url: &str, place: Option<&Place>) -> String {
    let thread = match place {
        Some(Place::Slack(at)) => format!(" Also read the Slack thread where you asked for the review ({at}) with the Slack tool for replies about it, and act on those the same way, answering in that thread."),
        Some(Place::Teams(link)) => format!(" Replies in the Teams thread where you asked for the review ({link}) come to you separately."),
        None => String::new(),
    };
    format!(
        "{HEAD} {url} changed (above). Act on what reviewers said: changes asked for or review comments, make them in \
this repository, push, and reply to each comment on GitHub with what changed (resolve it if you can); questions, \
answer them; CI failing because of this PR, fix it; approved with checks passing, tell the user it is ready to merge \
(merge only if your task said so); merged or closed, tell the user in one line. Anything that needs the user (a \
decision, a disagreement, more work than asked) goes to them (`awak notify`), not guessed.{thread}"
    )
}

/// What the chat is to do with new lines in the Teams thread.
pub fn thread_prompt(url: &str) -> String {
    format!(
        "{HEAD} {url}: new in the Teams thread where you asked for its review (above). Act on replies about it: answer \
questions, say what you changed for a request (make the change first, as for a review comment), thank for an approval. \
Ignore the rest. Post with mcp__awak__browser_post on that thread's link, ending with a line \"🤖 Posted by Claude on \
my behalf\"."
    )
}

/// Follows `url` in `workspace` if it is the user's own open PR (checked
/// with gh, in the background).
pub fn follow(app: &Shared, workspace: &str, url: &str, place: Option<Place>) {
    let (app, workspace, url) = (app.clone(), workspace.to_string(), url.to_string());
    tokio::spawn(async move {
        match mine_and_open(&app, &url).await {
            Ok(true) => watch(&app, &workspace, &url, place),
            Ok(false) => {}
            Err(e) => tracing::warn!("following {url}: {e:#}"),
        }
    });
}

/// The watches: the PR with gh, and a Teams thread with the extension.
pub fn watch(app: &Shared, workspace: &str, url: &str, place: Option<Place>) {
    let base = |name: String, url: String, kind: Option<String>, every: u32, prompt: String| PageWatch {
        id: crate::pagewatch::new_id(),
        workspace: workspace.to_string(),
        name,
        url,
        prepare: None,
        prompt,
        every,
        next: None,
        seen: vec![],
        started: false,
        waiting: vec![],
        problem: None,
        kind,
        last: None,
        checking: false,
        fresh: false,
        retrying: false, goal: None,
    };
    crate::pagewatch::set(app, base(format!("{WATCH}{url}"), url.to_string(), Some("pr".into()), 5, pr_prompt(url, place.as_ref())));
    if let Some(Place::Teams(link)) = &place
        && app.settings().background_browser
    {
        let every = app.settings().review_thread_minutes.max(5);
        crate::pagewatch::set(app, base(thread_name(url), link.clone(), None, every, thread_prompt(url)));
    }
}

/// The name of a PR's Teams thread watch.
pub fn thread_name(url: &str) -> String {
    format!("{WATCH}the review request for {url}")
}

/// The GitHub user `gh` is signed in as.
pub async fn me(app: &Shared) -> anyhow::Result<&'static String> {
    ME.get_or_try_init(|| async { gh(app, &["api", "user", "--jq", ".login"]).await.map(|s| s.trim().to_string()) }).await
}

/// Whether the PR is open and the signed-in GitHub user wrote it.
async fn mine_and_open(app: &Shared, url: &str) -> anyhow::Result<bool> {
    let me = me(app).await?;
    let v: Value = serde_json::from_str(&gh(app, &["pr", "view", url, "--json", "author,state"]).await?)?;
    Ok(v["state"] == "OPEN" && !me.is_empty() && v["author"]["login"].as_str() == Some(me.as_str()))
}

async fn gh(app: &Shared, args: &[&str]) -> anyhow::Result<String> {
    let out = tokio::process::Command::new("gh").args(args).env("PATH", &app.path).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(60), out).await??;
    if !out.status.success() {
        anyhow::bail!("gh {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// After a look at a followed PR: merged or closed, and told, so its
/// watches end.
pub fn done(w: &PageWatch, lines: &[String]) -> bool {
    w.kind.as_deref() == Some("pr") && w.prompt.starts_with(HEAD) && lines.iter().any(|l| l == "State: MERGED" || l == "State: CLOSED")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_links_are_found() {
        let t = "Could you review [#7](https://github.com/acme/api/pull/7)? Also https://github.com/acme/api/pull/7/files and \
https://github.com/acme/web/pull/12, not https://github.com/acme/api/issues/3.";
        assert_eq!(pr_links(t), ["https://github.com/acme/api/pull/7", "https://github.com/acme/web/pull/12"]);
    }

    #[test]
    fn the_tasks_say_what_to_act_on() {
        let p = pr_prompt("https://github.com/acme/api/pull/7", Some(&Place::Slack("C1 (thread 17.2)".into())));
        assert!(p.starts_with(HEAD) && p.contains("push") && p.contains("C1 (thread 17.2)") && p.contains("awak notify"));
        let w = |state: &str| (PageWatch {
            id: "a".into(), workspace: "w".into(), name: "watch: x".into(), url: "https://github.com/acme/api/pull/7".into(), prepare: None, prompt: p.clone(),
            every: 5, next: None, seen: vec![], started: true, waiting: vec![], problem: None, kind: Some("pr".into()), last: None, checking: false, fresh: true, retrying: false, goal: None,
        }, vec![format!("State: {state}")]);
        let (open, l) = w("OPEN");
        assert!(!done(&open, &l));
        let (merged, l) = w("MERGED");
        assert!(done(&merged, &l));
        assert!(thread_prompt("https://github.com/acme/api/pull/7").contains("browser_post"));
    }

    /// A PR opened by a chat and a review asked for in Teams: both followed,
    /// the thread too.
    #[tokio::test(flavor = "multi_thread")]
    async fn watches_for_a_followed_pr() {
        let dir = crate::test_dir().join(format!("awak-ownpr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let mut s = app.settings();
        s.background_browser = true;
        app.save_settings(s);
        watch(&app, "w1", "https://github.com/acme/api/pull/7", Some(Place::Teams("https://teams.microsoft.com/l/message/19:abc@thread.tacv2/1?parentMessageId=1".into())));
        let list = crate::pagewatch::load(&app);
        assert!(list.iter().any(|w| w.kind.as_deref() == Some("pr") && w.prompt.starts_with(HEAD) && w.url == "https://github.com/acme/api/pull/7"));
        assert!(list.iter().any(|w| w.name == thread_name("https://github.com/acme/api/pull/7") && w.url.contains("/l/message/")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
