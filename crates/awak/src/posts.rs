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
}

fn path(app: &Shared) -> std::path::PathBuf {
    app.data.join("posts.json")
}

pub fn load(app: &Shared) -> Vec<Post> {
    std::fs::read_to_string(path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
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
        assert_eq!(list[1].error.as_deref(), Some("channel_not_found"));
        let _ = std::fs::remove_dir_all(&dir);
    }

}
