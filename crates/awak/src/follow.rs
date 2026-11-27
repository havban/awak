//! The chat view of a Remote Control session. Remote Control works only for
//! an interactive Claude (a terminal workspace), so a chat that keeps it runs
//! as one, and awak follows Claude's conversation file to show it as a chat:
//! Claude's replies and tool calls go into the chat's log as they are
//! written. Your prompts and the end of each turn come from Claude's hooks
//! (ops::hook), as for any terminal workspace. Everything stays on this
//! computer: the file is Claude's own, in the account's config folder.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

use crate::app::{Kind, Shared, Workspace};

/// Where each followed chat is in its conversation file.
#[derive(Clone)]
struct Place {
    file: PathBuf,
    offset: u64,
}

static PLACES: Mutex<Option<HashMap<String, Place>>> = Mutex::new(None);

/// Follows every chat-view terminal workspace, a few times a second.
pub async fn run(app: Shared) {
    let mut tick = tokio::time::interval(Duration::from_millis(700));
    loop {
        tick.tick().await;
        for w in app.list().into_iter().filter(|w| w.kind == Kind::Terminal && w.chat_view) {
            step(&app, &w);
        }
    }
}

/// The conversation's file: in its account's config folder, under the
/// folder's project (else any project that has it).
fn transcript(app: &Shared, w: &Workspace) -> Option<PathBuf> {
    let sid = w.session_id.as_deref()?;
    let account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let projects = crate::ops::config_dir(app, &account).join("projects");
    let file = format!("{sid}.jsonl");
    let direct = projects.join(crate::ops::project_slug(&w.cwd)).join(&file);
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(&projects).ok()?.flatten().map(|d| d.path().join(&file)).find(|p| p.is_file())
}

/// Records what Claude wrote since the last look. A conversation file seen
/// for the first time is read from its end: what came before is in the log
/// already (or belongs to an older conversation).
pub fn step(app: &Shared, w: &Workspace) {
    let Some(file) = transcript(app, w) else { return };
    let len = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let place = {
        let mut places = PLACES.lock().unwrap();
        let places = places.get_or_insert_with(HashMap::new);
        let p = places.entry(w.id.clone()).or_insert_with(|| Place { file: file.clone(), offset: len });
        if p.file != file {
            *p = Place { file: file.clone(), offset: len };
        }
        p.clone()
    };
    if len <= place.offset {
        return;
    }
    let Ok(mut f) = std::fs::File::open(&file) else { return };
    if f.seek(SeekFrom::Start(place.offset)).is_err() {
        return;
    }
    let mut buf = String::new();
    if f.read_to_string(&mut buf).is_err() {
        return;
    }
    // Only whole lines: one being written is read next time.
    let Some(end) = buf.rfind('\n') else { return };
    for line in buf[..end].lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            for ev in events(&v) {
                app.record(&w.id, ev);
            }
        }
    }
    if let Some(p) = PLACES.lock().unwrap().as_mut().and_then(|m| m.get_mut(&w.id)) {
        p.offset = place.offset + end as u64 + 1;
    }
}

/// A line of Claude's conversation file as chat events: its replies and
/// tool calls, tool results and compactions. Prompts and turn ends come from
/// hooks; sub-agents' own lines and Claude's bookkeeping are left out.
pub fn events(v: &Value) -> Vec<Value> {
    if v["isSidechain"] == true || v["isMeta"] == true {
        return vec![];
    }
    match v["type"].as_str() {
        Some("assistant") => vec![json!({"type": "assistant", "message": v["message"]})],
        Some("user") => {
            let results = v["message"]["content"].as_array().is_some_and(|c| c.iter().any(|b| b["type"] == "tool_result"));
            if results { vec![json!({"type": "user", "message": v["message"]})] } else { vec![] }
        }
        Some("system") if v["subtype"] == "compact_boundary" => vec![json!({"type": "awak_note", "text": "Compacted"})],
        _ => vec![],
    }
}

/// Starts following a chat from where its conversation file ends now.
pub fn reset(id: &str) {
    if let Some(m) = PLACES.lock().unwrap().as_mut() {
        m.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replies, tool calls and results become chat events; prompts (hooks
    /// record them), sub-agents and Claude's bookkeeping do not.
    #[test]
    fn transcript_lines_as_chat_events() {
        let assistant = json!({"type": "assistant", "isSidechain": false, "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "echo hi"}}]}});
        assert_eq!(events(&assistant), [json!({"type": "assistant", "message": assistant["message"]})]);
        let result = json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "hi"}]}});
        assert_eq!(events(&result)[0]["type"], "user");
        assert!(events(&json!({"type": "user", "message": {"content": "Run it"}, "promptSource": "typed"})).is_empty(), "prompts come from hooks");
        assert!(events(&json!({"type": "assistant", "isSidechain": true, "message": {}})).is_empty());
        assert!(events(&json!({"type": "api-request-blob"})).is_empty());
        assert!(events(&json!({"type": "system", "subtype": "turn_duration", "durationMs": 3673})).is_empty(), "the Stop hook ends the turn");
    }

    /// A chat follows its conversation file from where it was when first
    /// seen, line by line, a line still being written next time.
    #[test]
    fn follows_from_the_end() {
        let dir = std::env::temp_dir().join(format!("awak-follow-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = dir.join("cfg");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: cfg.display().to_string() }],
            ..Default::default()
        });
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "rc", "cwd": proj.display().to_string(), "kind": "terminal",
            "permission_mode": "default", "status": "idle", "account": "work", "session_id": "s1", "chat_view": true,
            "created_at": now, "updated_at": now})).unwrap();
        app.insert(w.clone());
        let file = cfg.join("projects").join(crate::ops::project_slug(&proj.display().to_string())).join("s1.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let line = |t: &str| format!("{}\n", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": t}]}}));
        std::fs::write(&file, line("before awak looked")).unwrap();
        let texts = || app.events("w1", 50).iter().filter(|e| e["type"] == "assistant").map(|e| e["message"]["content"][0]["text"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        step(&app, &w);
        assert!(texts().is_empty(), "what came before is not repeated");
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(line("first reply").as_bytes()).unwrap();
        f.write_all(b"{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"half").unwrap();
        step(&app, &w);
        assert_eq!(texts(), ["first reply"], "a line still being written waits");
        f.write_all(b" done\"}]}}\n").unwrap();
        step(&app, &w);
        assert_eq!(texts(), ["first reply", "half done"]);
        reset("w1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
