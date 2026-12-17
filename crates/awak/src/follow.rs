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
    // Chats that came back from Remote Control before awak filled in what
    // was said there: once, now.
    for w in app.list().into_iter().filter(|w| w.kind == Kind::Chat && w.session_id.is_some()) {
        if back_without_replies(&app, &w.id) {
            backfill(&app, &w);
        }
    }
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

/// The prompts in a conversation's file (what was typed or sent, not tool
/// results or Claude's own bookkeeping), with when each was written.
pub fn prompts(app: &Shared, w: &Workspace) -> Vec<(chrono::DateTime<chrono::Utc>, String)> {
    transcript(app, w).map(|f| prompts_in(&f)).unwrap_or_default()
}

/// The prompts in a conversation file (prompts).
pub fn prompts_in(file: &std::path::Path) -> Vec<(chrono::DateTime<chrono::Utc>, String)> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["type"] == "user" && v["isMeta"] != true && v["isSidechain"] != true)
        .filter_map(|v| {
            let at = chrono::DateTime::parse_from_rfc3339(v["timestamp"].as_str()?).ok()?.with_timezone(&chrono::Utc);
            let c = &v["message"]["content"];
            let text = match c.as_str() {
                Some(t) => t.to_string(),
                None => c.as_array()?.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
            };
            (!text.trim().is_empty()).then_some((at, text))
        })
        .collect()
}

/// Whether a conversation's last turn is over, from its file's end: Claude's
/// last reply finished (end_turn and the like) or was an API error, or the
/// user interrupted it. A reply asking for a tool, or a message it has not
/// answered yet, is a turn under way.
pub fn turn_over_in(tail: &str) -> bool {
    for v in tail.lines().rev().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()) {
        match v["type"].as_str() {
            Some("assistant") => {
                return v["isApiErrorMessage"] == true || matches!(v["message"]["stop_reason"].as_str(), Some("end_turn" | "stop_sequence" | "max_tokens" | "refusal"));
            }
            Some("user") => return v["message"]["content"].to_string().contains("[Request interrupted by user"),
            _ => {}
        }
    }
    false
}

/// Whether the workspace's turn is over, by its conversation's file (which
/// has not changed for a few minutes either).
pub fn turn_over(app: &Shared, w: &Workspace) -> bool {
    let Some(file) = transcript(app, w) else { return false };
    let quiet = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > std::time::Duration::from_secs(180));
    if !quiet {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(&file) else { return false };
    use std::io::{Read, Seek, SeekFrom};
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(512 * 1024)));
    let mut tail = String::new();
    let mut bytes = vec![];
    if f.read_to_end(&mut bytes).is_err() {
        return false;
    }
    tail.push_str(&String::from_utf8_lossy(&bytes));
    turn_over_in(&tail)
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

/// Fills in what a Remote Control session said that the chat's log lacks:
/// replies and tool calls written to Claude's conversation file after the
/// log's last one (a session from before the chat view, or while awak was
/// not looking), each put at its place in time among the prompts and turn
/// ends. Their number; views reload the log.
pub fn backfill(app: &Shared, w: &Workspace) -> usize {
    let Some(file) = transcript(app, w) else { return 0 };
    let path = app.log_path(&w.id);
    let Ok(log) = std::fs::read_to_string(&path) else { return 0 };
    let when = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&chrono::Utc));
    let mut lines: Vec<(Option<chrono::DateTime<chrono::Utc>>, String)> = log.lines().map(|l| {
        let v: Value = serde_json::from_str(l).unwrap_or(Value::Null);
        (v["ts"].as_str().and_then(when), l.to_string())
    }).collect();
    // Claude's part of the log ends here; what the file has after it is missing.
    let last = lines
        .iter()
        .filter(|(_, l)| l.contains("\"type\":\"assistant\"") || l.contains("\"tool_result\""))
        .filter_map(|(t, _)| *t)
        .max();
    let Ok(text) = std::fs::read_to_string(&file) else { return 0 };
    let mut added = vec![];
    for v in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let Some(t) = v["timestamp"].as_str().and_then(when) else { continue };
        if last.is_some_and(|l| t <= l) {
            continue;
        }
        for mut ev in events(&v) {
            ev["ts"] = json!(t.to_rfc3339());
            added.push((Some(t), ev.to_string()));
        }
    }
    if added.is_empty() {
        return 0;
    }
    let n = added.len();
    lines.extend(added);
    // In time order; a line without a time keeps the one before it.
    let mut at = None;
    for (t, _) in lines.iter_mut() {
        match t {
            Some(x) => at = Some(*x),
            None => *t = at,
        }
    }
    lines.sort_by_key(|(t, _)| *t);
    let tmp = path.with_extension("jsonl.tmp");
    let body: String = lines.into_iter().map(|(_, l)| l + "\n").collect();
    if std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        return 0;
    }
    app.emit(crate::app::Out::Reload { id: w.id.clone() });
    n
}

/// The chat came back from Remote Control ("Back in chat mode") after its
/// last recorded reply, and nothing was filled in then.
fn back_without_replies(app: &Shared, id: &str) -> bool {
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return false };
    let lines: Vec<&str> = log.lines().collect();
    let back = lines.iter().rposition(|l| l.contains("Back in chat mode") && !l.contains("Filled in"));
    let reply = lines.iter().rposition(|l| l.contains("\"type\":\"assistant\""));
    back.is_some_and(|b| reply.is_none_or(|r| r < b))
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

    #[test]
    fn a_turn_is_over_by_its_file() {
        let line = |v: serde_json::Value| format!("{v}\n");
        let ask = line(json!({"type": "user", "message": {"role": "user", "content": "check slack"}}));
        let tool = line(json!({"type": "assistant", "message": {"stop_reason": "tool_use", "content": [{"type": "tool_use", "name": "Bash"}]}}));
        let done = line(json!({"type": "assistant", "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "Nothing new."}]}}));
        let error = line(json!({"type": "assistant", "isApiErrorMessage": true, "message": {"stop_reason": null, "content": [{"type": "text", "text": "API Error: Connection error."}]}}));
        let stopped = line(json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "[Request interrupted by user]"}]}}));
        let other = line(json!({"type": "system", "subtype": "turn_duration"}));
        assert!(!turn_over_in(&ask), "a message not answered yet");
        assert!(!turn_over_in(&format!("{ask}{tool}")), "a tool under way");
        assert!(turn_over_in(&format!("{ask}{tool}{done}{other}")), "finished");
        assert!(turn_over_in(&format!("{ask}{error}")), "an API error");
        assert!(turn_over_in(&format!("{ask}{tool}{stopped}")), "interrupted");
        assert!(!turn_over_in(&format!("{done}{ask}")), "a new message after it");
    }

    /// A Remote Control session from before the chat view: its replies are
    /// filled in under the prompts they answered, once.
    #[test]
    fn replies_are_filled_in_at_their_place() {
        let dir = crate::test_dir().join(format!("awak-backfill-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = dir.join("cfg");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: cfg.display().to_string(), agent: Default::default() }],
            ..Default::default()
        });
        let now = chrono::Utc::now();
        let w: Workspace = serde_json::from_value(json!({"id": "w1", "name": "gcp", "cwd": proj.display().to_string(), "kind": "chat",
            "permission_mode": "default", "status": "stopped", "account": "work", "session_id": "s1",
            "created_at": now, "updated_at": now})).unwrap();
        app.insert(w.clone());
        let t = |m: i64| (now - chrono::Duration::minutes(60 - m)).to_rfc3339();
        // What awak had: the prompts and turn ends only.
        let log: Vec<String> = [
            json!({"type": "awak_user", "text": "tell it", "ts": t(0)}),
            json!({"type": "result", "result": "", "ts": t(2)}),
            json!({"type": "awak_user", "text": "What's the latest update?", "ts": t(10)}),
            json!({"type": "result", "result": "", "ts": t(12)}),
            json!({"type": "awak_note", "text": "Back in chat mode: the same conversation goes on here (Remote Control is off).", "ts": t(20)}),
        ].iter().map(|v| v.to_string()).collect();
        std::fs::create_dir_all(app.log_path("w1").parent().unwrap()).unwrap();
        std::fs::write(app.log_path("w1"), log.join("\n") + "\n").unwrap();
        let file = cfg.join("projects").join(crate::ops::project_slug(&proj.display().to_string())).join("s1.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let say = |m: i64, text: &str| json!({"type": "assistant", "timestamp": t(m), "message": {"content": [{"type": "text", "text": text}]}}).to_string();
        std::fs::write(&file, [say(1, "Told it."), say(11, "It fixed the list.")].join("\n") + "\n").unwrap();
        assert!(back_without_replies(&app, "w1"));
        assert_eq!(backfill(&app, &w), 2);
        let kinds: Vec<String> = app.events("w1", 20).iter().map(|e| match e["type"].as_str().unwrap() {
            "assistant" => format!("reply:{}", e["message"]["content"][0]["text"].as_str().unwrap()),
            "awak_user" => format!("you:{}", e["text"].as_str().unwrap()),
            other => other.to_string(),
        }).collect();
        assert_eq!(kinds, ["you:tell it", "reply:Told it.", "result", "you:What's the latest update?", "reply:It fixed the list.", "result", "awak_note"]);
        assert_eq!(backfill(&app, &w), 0, "nothing more to fill in: never twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        let dir = crate::test_dir().join(format!("awak-follow-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = dir.join("cfg");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: cfg.display().to_string(), agent: Default::default() }],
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
