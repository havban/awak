//! Everything agents posted in Slack and Teams, in one list to look over
//! (Replies → Posted): each post with where it went, its text, which chat
//! posted it, and whether it went through. Taken from the agents' own tool
//! calls (Slack's connector, awak's Teams tools), so nothing is missed,
//! whatever the task. Kept in posts.json (the last MAX).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::Shared;

const MAX: usize = 1000;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Post {
    /// The tool call's id.
    pub id: String,
    pub at: DateTime<Utc>,
    /// slack or teams.
    pub app: String,
    /// Where: a link, or a channel (and thread).
    pub place: String,
    pub text: String,
    /// The chat that posted it (its id and name then).
    pub workspace: String,
    #[serde(default)]
    pub chat: String,
    /// posting, posted or failed.
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
    /// Where to see it: the message's own link when the post's answer gave
    /// one, else its thread or channel (Slack), or the Teams link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// `link` is the message itself, not just its thread or channel.
    #[serde(default)]
    pub own: bool,
}

fn path(app: &Shared) -> std::path::PathBuf {
    app.data.join("posts.json")
}

pub fn load(app: &Shared) -> Vec<Post> {
    let mut list: Vec<Post> = std::fs::read_to_string(path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // Posts kept before links were: their thread or channel.
    if list.iter().any(|p| p.link.is_none()) {
        let home = slack_home(app, &list);
        for p in list.iter_mut().filter(|p| p.link.is_none()) {
            p.link = link_for(&p.app, &p.place, home.as_deref());
        }
    }
    list
}

/// The user's Slack workspace address (https://acme.slack.com), from a
/// Slack link awak has seen (a reply's, a post's).
fn slack_home(app: &Shared, posts: &[Post]) -> Option<String> {
    let links = crate::replies::load(app).into_iter().map(|r| r.link).chain(posts.iter().filter_map(|p| p.link.clone()));
    links.filter_map(|l| l.find(".slack.com/archives/").map(|i| l[..i + ".slack.com".len()].to_string())).find(|h| h.starts_with("https://"))
}

/// Where a post can be seen: a Teams link as it is; a Slack thread's or
/// channel's link (in the workspace, else Slack's own redirect to it).
fn link_for(app: &str, place: &str, home: Option<&str>) -> Option<String> {
    if place.starts_with("https://") {
        return Some(place.to_string());
    }
    if app != "slack" {
        return None;
    }
    let (channel, thread) = match place.split_once(" (thread ") {
        Some((c, t)) => (c.trim(), Some(t.trim_end_matches(')').trim())),
        None => (place.trim(), None),
    };
    if channel.is_empty() || !channel.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(match (home, thread) {
        (Some(h), Some(ts)) => format!("{h}/archives/{channel}/p{}", ts.replace('.', "")),
        (Some(h), None) => format!("{h}/archives/{channel}"),
        (None, _) => format!("https://slack.com/app_redirect?channel={channel}"),
    })
}

/// A Slack message link in a tool's answer (the post's own permalink).
fn permalink(text: &str) -> Option<String> {
    text.match_indices("https://").map(|(i, _)| text[i..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ')' | ']' | '>' | ',')).collect::<String>()).find(|l| l.contains(".slack.com/archives/"))
}

fn save(app: &Shared, list: &[Post]) {
    let tmp = path(app).with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_string_pretty(list).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, path(app));
    }
    app.emit(crate::app::Out::Posts { list: list.to_vec() });
}

/// A tool call that posts in Slack or Teams: (app, where, text).
pub fn posting(name: &str, input: &Value) -> Option<(String, String, String)> {
    let s = |k: &str| input[k].as_str().unwrap_or("").to_string();
    let n = name.to_lowercase();
    if n == "mcp__awak__browser_post" {
        return Some(("teams".into(), s("url"), s("text")));
    }
    if n == "mcp__awak__browser_type" && input["send"] == true {
        return Some(("teams".into(), "the open Teams conversation".into(), s("text")));
    }
    let slack = n.contains("slack") && ["send", "post", "reply", "message"].iter().any(|w| n.rsplit("__").next().unwrap_or("").contains(w)) && !n.contains("search") && !n.contains("read") && !n.contains("list");
    if slack {
        let text = ["text", "message", "content", "markdown"].iter().map(|k| s(k)).find(|t| !t.is_empty()).unwrap_or_default();
        let channel = ["channel_id", "channel", "conversation_id", "user_id"].iter().map(|k| s(k)).find(|t| !t.is_empty()).unwrap_or_default();
        let thread = s("thread_ts");
        let place = if thread.is_empty() { channel } else { format!("{channel} (thread {thread})") };
        return (!text.is_empty()).then(|| ("slack".into(), place, text));
    }
    None
}

/// A chat's tool call: noted when it posts.
pub fn note_call(app: &Shared, workspace: &str, block: &Value) {
    let Some((kind, place, text)) = posting(block["name"].as_str().unwrap_or(""), &block["input"]) else { return };
    let mut list = load(app);
    let link = link_for(&kind, &place, slack_home(app, &list).as_deref());
    list.push(Post {
        id: block["id"].as_str().unwrap_or("").to_string(),
        at: Utc::now(),
        app: kind,
        place,
        text,
        workspace: workspace.to_string(),
        chat: app.get(workspace).map(|w| w.name).unwrap_or_default(),
        state: "posting".into(),
        error: None,
        link,
        own: false,
    });
    let over = list.len().saturating_sub(MAX);
    list.drain(..over);
    save(app, &list);
}

/// Its result: posted, or why not.
pub fn note_result(app: &Shared, block: &Value) {
    let Some(id) = block["tool_use_id"].as_str() else { return };
    let mut list = load(app);
    let Some(p) = list.iter_mut().rev().find(|p| p.id == id && p.state == "posting") else { return };
    let text = crate::chat::text_of(&block["content"]);
    let failed = block["is_error"] == true || text.contains("not posted") || text.starts_with("background browser:");
    p.state = if failed { "failed".into() } else { "posted".into() };
    p.error = failed.then(|| crate::app::shorten(text.trim(), 300));
    let its = if p.app == "teams" { text.split_once(crate::browser::ITS_LINK).and_then(|t| t.1.split_whitespace().next()).map(str::to_string) } else { permalink(&text) };
    if let Some(l) = its.filter(|_| !failed) {
        p.link = Some(l);
        p.own = true;
    }
    // A review asked for the user's own PR: followed up.
    let sent = (!failed).then(|| p.clone());
    save(app, &list);
    if let Some(p) = sent {
        crate::ownpr::posted(app, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_counts_as_a_post() {
        assert_eq!(posting("mcp__awak__browser_post", &json!({"url": "https://teams.microsoft.com/l/message/1", "text": "hi"})).unwrap().0, "teams");
        assert!(posting("mcp__awak__browser_type", &json!({"text": "draft", "send": false})).is_none(), "typed, not sent");
        let s = posting("mcp__claude_ai_Slack__slack_send_message", &json!({"channel_id": "C1", "thread_ts": "17.2", "message": "Done"})).unwrap();
        assert_eq!(s, ("slack".into(), "C1 (thread 17.2)".into(), "Done".into()));
        assert!(posting("mcp__claude_ai_Slack__slack_read_thread", &json!({"channel_id": "C1"})).is_none());
        assert!(posting("mcp__claude_ai_Slack__slack_search_public_and_private", &json!({"query": "message"})).is_none());
        assert!(posting("Bash", &json!({"command": "echo hi"})).is_none());
    }

    #[test]
    fn a_slack_post_links_to_its_thread() {
        assert_eq!(link_for("slack", "C0AB12 (thread 1796705287.018999)", Some("https://acme.slack.com")).as_deref(), Some("https://acme.slack.com/archives/C0AB12/p1796705287018999"));
        assert_eq!(link_for("slack", "C0AB12", Some("https://acme.slack.com")).as_deref(), Some("https://acme.slack.com/archives/C0AB12"));
        assert_eq!(link_for("teams", "the open Teams conversation", None), None);
        assert_eq!(permalink("{\"ok\":true,\"permalink\":\"https://acme.slack.com/archives/C0AB12/p1796705300000100?thread_ts=1796705287.018999\"}").as_deref(), Some("https://acme.slack.com/archives/C0AB12/p1796705300000100?thread_ts=1796705287.018999"));
    }

    #[test]
    fn a_post_is_kept_with_how_it_went() {
        let dir = crate::test_dir().join(format!("awak-posts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        note_call(&app, "w1", &json!({"type": "tool_use", "id": "t1", "name": "mcp__awak__browser_post", "input": {"url": "https://teams.microsoft.com/l/message/1", "text": "Approved."}}));
        note_call(&app, "w1", &json!({"type": "tool_use", "id": "t2", "name": "mcp__claude_ai_Slack__slack_send_message", "input": {"channel_id": "C1", "message": "On it."}}));
        note_call(&app, "w1", &json!({"type": "tool_use", "id": "t3", "name": "Read", "input": {"file_path": "/x"}}));
        note_result(&app, &json!({"type": "tool_result", "tool_use_id": "t1", "content": "Posted (posted directly)."}));
        note_result(&app, &json!({"type": "tool_result", "tool_use_id": "t2", "content": "channel_not_found", "is_error": true}));
        let list = load(&app);
        assert_eq!(list.iter().map(|p| (p.app.as_str(), p.state.as_str())).collect::<Vec<_>>(), [("teams", "posted"), ("slack", "failed")]);
        assert!(!list[0].own, "no link of its own: its thread's");
        // A new post in a channel: the message's own link.
        note_call(&app, "w1", &json!({"type": "tool_use", "id": "t4", "name": "mcp__awak__browser_post", "input": {"url": "https://teams.microsoft.com/l/channel/19:a@thread.tacv2/ci", "text": "Released."}}));
        note_result(&app, &json!({"type": "tool_result", "tool_use_id": "t4", "content": "Posted (posted directly). Posted as a new post in the channel (message 5). Its link: https://teams.microsoft.com/l/message/19:a@thread.tacv2/5?parentMessageId=5"}));
        let new = load(&app).pop().unwrap();
        assert!(new.own && new.link.as_deref() == Some("https://teams.microsoft.com/l/message/19:a@thread.tacv2/5?parentMessageId=5"), "{new:?}");
        assert_eq!(list[1].error.as_deref(), Some("channel_not_found"));
        assert_eq!(list[0].link.as_deref(), Some("https://teams.microsoft.com/l/message/1"));
        // No workspace known yet: Slack's own redirect to the channel.
        assert_eq!(list[1].link.as_deref(), Some("https://slack.com/app_redirect?channel=C1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

}
