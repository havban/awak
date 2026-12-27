//! A chat's conversation carried to another agent (or another Codex
//! account): read from where the old agent keeps it, turned into a neutral
//! history, and written the way the new one reads it. Claude → Codex and
//! Codex → Codex: Responses API items injected into the new thread
//! (`thread/inject_items`). Codex → Claude: a Claude Code session file that
//! `claude --resume` takes. Antigravity → any: awak's own record of the chat
//! (agy's files are its own). Any → Antigravity, which takes no history: the
//! conversation as text before the next message. What cannot move: the agent's own reasoning
//! (thinking, Codex's encrypted reasoning) and images (a note says so).
//! A history too big for the new agent keeps its newest part; what was cut
//! is told as a brief at its start.

use serde_json::{Value, json};

use crate::agent::Agent;
use crate::app::shorten;

/// One step of a conversation, whoever's it was.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    User(String),
    Assistant(String),
    /// A tool call: its id, name (Claude's: Bash, Edit, mcp__…) and input.
    Call { id: String, name: String, input: Value },
    /// A call's result.
    Result { id: String, output: String, is_error: bool },
}

/// Longest tool output carried over; the middle of a longer one is cut.
pub const MAX_OUTPUT: usize = 6000;

/// The start and end of a long text, the middle cut with a marker.
pub fn trim_middle(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let head = s.char_indices().take_while(|(i, _)| *i < max / 2).map(|(_, c)| c).collect::<String>();
    let start = s.len() - max / 2;
    let tail_at = (start..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
    format!("{head}\n… ({} bytes cut) …\n{}", s.len() - max, &s[tail_at..])
}

/// The text of a tool result's content (a string, or text blocks; images
/// become a note).
fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().unwrap_or("").to_string(),
                Some("image") => "[an image, not carried over]".to_string(),
                _ => String::new(),
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// A Claude Code session file (projects/<folder>/<session>.jsonl) as a
/// history: from its last compaction on (its summary first), the main
/// conversation only (no sub-agents, no awak-invisible meta lines),
/// without thinking.
pub fn from_claude(jsonl: &str) -> Vec<Entry> {
    let lines: Vec<Value> = jsonl.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let start = lines.iter().rposition(|v| v["type"] == "system" && v["subtype"] == "compact_boundary").map_or(0, |i| i + 1);
    let mut out = vec![];
    for v in &lines[start..] {
        let role = v["type"].as_str().unwrap_or("");
        if !matches!(role, "user" | "assistant") || v["isSidechain"] == true || (v["isMeta"] == true && v["isCompactSummary"] != true) {
            continue;
        }
        match &v["message"]["content"] {
            Value::String(s) if role == "user" => out.push(Entry::User(s.clone())),
            Value::String(s) => out.push(Entry::Assistant(s.clone())),
            Value::Array(blocks) => {
                for b in blocks {
                    match b["type"].as_str().unwrap_or("") {
                        "text" => {
                            let t = b["text"].as_str().unwrap_or("");
                            // Claude Code's own reminders are not the conversation.
                            if t.trim().is_empty() || t.trim_start().starts_with("<system-reminder>") {
                                continue;
                            }
                            out.push(if role == "user" { Entry::User(t.to_string()) } else { Entry::Assistant(t.to_string()) });
                        }
                        "image" => out.push(Entry::User("[an image, not carried over]".into())),
                        "tool_use" => out.push(Entry::Call {
                            id: b["id"].as_str().unwrap_or("").to_string(),
                            name: b["name"].as_str().unwrap_or("tool").to_string(),
                            input: b["input"].clone(),
                        }),
                        "tool_result" => out.push(Entry::Result {
                            id: b["tool_use_id"].as_str().unwrap_or("").to_string(),
                            output: result_text(&b["content"]),
                            is_error: b["is_error"] == true,
                        }),
                        // thinking, redacted_thinking: they cannot move.
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    paired(out)
}

/// A Codex thread (thread/read with its turns) as a history: messages,
/// commands as Bash, file changes as Edit or Write, MCP calls by their
/// mcp__ names, web searches; not its reasoning.
pub fn from_codex(thread: &Value) -> Vec<Entry> {
    let mut out = vec![];
    for item in thread["turns"].as_array().into_iter().flatten().flat_map(|t| t["items"].as_array().into_iter().flatten()) {
        let id = item["id"].as_str().unwrap_or("").to_string();
        match item["type"].as_str().unwrap_or("") {
            "userMessage" => {
                let t = item["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
                if !t.trim().is_empty() {
                    out.push(Entry::User(t));
                }
            }
            "agentMessage" => {
                if let Some(t) = item["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    out.push(Entry::Assistant(t.to_string()));
                }
            }
            "commandExecution" => {
                let cmd = crate::codex::inner_command(item["command"].as_str().unwrap_or(""), &item["commandActions"]);
                out.push(Entry::Call { id: id.clone(), name: "Bash".into(), input: json!({"command": cmd}) });
                let failed = item["status"] != "completed" || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                out.push(Entry::Result { id, output: item["aggregatedOutput"].as_str().unwrap_or("").to_string(), is_error: failed });
            }
            "fileChange" => {
                let changes: Vec<&Value> = item["changes"].as_array().into_iter().flatten().collect();
                let all_new = !changes.is_empty() && changes.iter().all(|c| c["kind"]["type"] == "add");
                for (n, c) in changes.iter().enumerate() {
                    let cid = format!("{id}-{n}");
                    let path = c["path"].as_str().unwrap_or("");
                    let diff = c["diff"].as_str().unwrap_or("");
                    let input = if all_new { json!({"file_path": path, "content": diff}) } else { json!({"file_path": path, "diff": diff}) };
                    out.push(Entry::Call { id: cid.clone(), name: if all_new { "Write" } else { "Edit" }.into(), input });
                    let ok = item["status"] == "completed";
                    out.push(Entry::Result { id: cid, output: if ok { format!("Changed {path}") } else { format!("Not changed: {path}") }, is_error: !ok });
                }
            }
            "mcpToolCall" => {
                let name = format!("mcp__{}__{}", item["server"].as_str().unwrap_or("mcp"), item["tool"].as_str().unwrap_or("tool"));
                out.push(Entry::Call { id: id.clone(), name, input: item["arguments"].clone() });
                let err = item["error"]["message"].as_str();
                let text = err.map(str::to_string).unwrap_or_else(|| result_text(&item["result"]["content"]));
                out.push(Entry::Result { id, output: text, is_error: err.is_some() });
            }
            "webSearch" => {
                out.push(Entry::Call { id: id.clone(), name: "WebSearch".into(), input: json!({"query": item["query"]}) });
                out.push(Entry::Result { id, output: format!("Searched the web: {}", item["query"].as_str().unwrap_or("")), is_error: false });
            }
            _ => {}
        }
    }
    paired(out)
}

/// awak's own record of a chat (its log) as a history, from its last new
/// conversation on: the messages the agent read, its replies, its tool
/// calls and their results.
pub fn from_log(events: &[Value]) -> Vec<Entry> {
    let start = events.iter().rposition(|v| v["type"] == "awak_clear").map_or(0, |i| i + 1);
    let events = &events[start..];
    let taken: std::collections::HashSet<&str> = events.iter().filter(|v| v["type"] == "awak_taken").filter_map(|v| v["uuid"].as_str()).collect();
    let mut out = vec![];
    for v in events.iter().filter(|v| v["parent_tool_use_id"].is_null()) {
        match v["type"].as_str().unwrap_or("") {
            // One not read yet is sent again to the new agent.
            "awak_user" if v["uuid"].as_str().is_none_or(|u| taken.contains(u)) => {
                if let Some(t) = v["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    out.push(Entry::User(t.to_string()));
                }
            }
            "assistant" if v["error"].is_null() => {
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    match b["type"].as_str().unwrap_or("") {
                        "text" if !b["text"].as_str().unwrap_or("").trim().is_empty() => out.push(Entry::Assistant(b["text"].as_str().unwrap_or("").to_string())),
                        "tool_use" => out.push(Entry::Call { id: b["id"].as_str().unwrap_or("").to_string(), name: b["name"].as_str().unwrap_or("tool").to_string(), input: b["input"].clone() }),
                        _ => {}
                    }
                }
            }
            "user" => {
                for b in v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                    out.push(Entry::Result { id: b["tool_use_id"].as_str().unwrap_or("").to_string(), output: result_text(&b["content"]), is_error: b["is_error"] == true });
                }
            }
            _ => {}
        }
    }
    paired(out)
}

/// A history as text, for an agent that takes none (Antigravity): put
/// before the chat's next message.
pub fn to_text(entries: &[Entry], from: Agent) -> String {
    let why = if from == Agent::Antigravity {
        "your own copy of this chat's conversation is gone, so awak gives you its record.".to_string()
    } else {
        format!("this chat was on {from} until now and moved to you, with its folder.")
    };
    let mut out = format!(
        "(From awak: {why} Its conversation so far is below, as it happened, \
in <conversation>. Go on from there as if it had been with you: what it shows done is done. The message to answer comes after it.)\n\n<conversation>\n"
    );
    for e in entries {
        let part = match e {
            Entry::User(t) => format!("[user]\n{t}\n\n"),
            Entry::Assistant(t) => format!("[you]\n{t}\n\n"),
            Entry::Call { name, input, .. } => format!("[you used {name}] {}\n", trim_middle(&input.to_string(), MAX_OUTPUT)),
            Entry::Result { output, is_error, .. } => format!("[{}]\n{}\n\n", if *is_error { "it failed" } else { "result" }, trim_middle(output, MAX_OUTPUT)),
        };
        // Its own end mark in the conversation would close it early.
        out.push_str(&part.replace("</conversation>", "<\\/conversation>"));
    }
    out + "</conversation>"
}

/// Every call with its result right after it (a call with none gets one
/// saying so), and no result without its call: both agents' APIs refuse
/// a history otherwise.
fn paired(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = vec![];
    let mut open: Vec<String> = vec![];
    let close = |out: &mut Vec<Entry>, open: &mut Vec<String>| {
        for id in open.drain(..) {
            out.push(Entry::Result { id, output: "(no result was recorded)".into(), is_error: true });
        }
    };
    for e in entries {
        match &e {
            Entry::Call { id, .. } => {
                open.push(id.clone());
                out.push(e);
            }
            Entry::Result { id, .. } => {
                if let Some(i) = open.iter().position(|x| x == id) {
                    open.remove(i);
                    out.push(e);
                }
            }
            _ => {
                close(&mut out, &mut open);
                out.push(e);
            }
        }
    }
    close(&mut out, &mut open);
    out
}

/// Rough tokens of a history (bytes / 4), outputs as they will be carried.
pub fn tokens(entries: &[Entry]) -> usize {
    entries
        .iter()
        .map(|e| match e {
            Entry::User(t) | Entry::Assistant(t) => t.len(),
            Entry::Call { name, input, .. } => name.len() + input.to_string().len(),
            Entry::Result { output, .. } => output.len().min(MAX_OUTPUT + 40),
        })
        .sum::<usize>()
        / 4
}

/// The newest part of a history that fits `budget` tokens, starting at a
/// user message (never inside a call), and a brief of the rest (its last
/// 16 messages) to put first; the whole history and no brief if it fits.
pub fn fit(entries: Vec<Entry>, budget: usize) -> (Vec<Entry>, Option<String>) {
    if tokens(&entries) <= budget {
        return (entries, None);
    }
    let mut start = entries.len();
    let mut used = 0;
    for i in (0..entries.len()).rev() {
        used += tokens(&entries[i..=i]).max(1);
        if used > budget {
            break;
        }
        if matches!(entries[i], Entry::User(_)) {
            start = i;
        }
    }
    let (cut, kept) = entries.split_at(start);
    let lines: Vec<String> = cut
        .iter()
        .filter_map(|e| match e {
            Entry::User(t) => Some(format!("User: {}", shorten(t, 600))),
            Entry::Assistant(t) => Some(format!("You: {}", shorten(t, 600))),
            _ => None,
        })
        .collect();
    let brief = lines[lines.len().saturating_sub(16)..].join("\n\n");
    (kept.to_vec(), Some(brief))
}

/// What the brief of a cut history says, as the first message.
pub fn brief_message(brief: &str) -> String {
    format!(
        "(From awak: this conversation was carried over from another agent. Its oldest part did not fit, so here is the \
end of that part, as awak has it; the rest of the conversation follows as it happened.)\n\n{brief}"
    )
}

/// A history as Responses API items, for Codex's `thread/inject_items`.
pub fn to_codex(entries: &[Entry]) -> Vec<Value> {
    entries
        .iter()
        .map(|e| match e {
            Entry::User(t) => json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": t}]}),
            Entry::Assistant(t) => json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": t}]}),
            Entry::Call { id, name, input } => json!({"type": "function_call", "name": tool_name(name), "arguments": input.to_string(), "call_id": call_id(id)}),
            Entry::Result { id, output, .. } => json!({"type": "function_call_output", "call_id": call_id(id), "output": trim_middle(output, MAX_OUTPUT)}),
        })
        .collect()
}

/// A tool name the Responses API takes (letters, digits, _ and -).
fn tool_name(n: &str) -> String {
    let s: String = n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(64).collect();
    if s.is_empty() { "tool".into() } else { s }
}

fn call_id(id: &str) -> String {
    if id.is_empty() { "call_awak".into() } else { id.chars().take(64).collect() }
}

/// A history as a Claude Code session file (`claude --resume <session>`
/// takes it): one line per message, chained by parentUuid, assistant text
/// and its tool calls in one message, their results in the next user one.
pub fn to_claude(entries: &[Entry], session: &str, cwd: &str) -> String {
    let now = chrono::Utc::now();
    let mut out = String::new();
    let mut parent: Option<String> = None;
    let mut n = 0u32;
    let mut push = |kind: &str, message: Value, out: &mut String| {
        let uuid = uuid::Uuid::new_v4().to_string();
        n += 1;
        let at = (now - chrono::TimeDelta::seconds(10_000) + chrono::TimeDelta::milliseconds(n as i64 * 10)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let line = json!({"parentUuid": parent, "isSidechain": false, "userType": "external", "cwd": cwd, "sessionId": session,
            "version": "awak", "type": kind, "message": message, "uuid": uuid, "timestamp": at});
        out.push_str(&line.to_string());
        out.push('\n');
        parent = Some(uuid);
    };
    let mut i = 0;
    while i < entries.len() {
        match &entries[i] {
            Entry::User(t) => {
                push("user", json!({"role": "user", "content": t}), &mut out);
                i += 1;
            }
            Entry::Assistant(_) | Entry::Call { .. } => {
                // The assistant's text and the calls right after it: one message.
                let mut blocks = vec![];
                if let Entry::Assistant(t) = &entries[i] {
                    blocks.push(json!({"type": "text", "text": t}));
                    i += 1;
                }
                let mut results = vec![];
                while let Some(Entry::Call { id, name, input }) = entries.get(i) {
                    blocks.push(json!({"type": "tool_use", "id": claude_id(id), "name": name, "input": input}));
                    i += 1;
                    if let Some(Entry::Result { id, output, is_error }) = entries.get(i) {
                        results.push(json!({"type": "tool_result", "tool_use_id": claude_id(id), "content": trim_middle(output, MAX_OUTPUT), "is_error": is_error}));
                        i += 1;
                    }
                }
                let stop = if results.is_empty() { "end_turn" } else { "tool_use" };
                push(
                    "assistant",
                    json!({"id": format!("msg_awak_{}", uuid::Uuid::new_v4().simple()), "type": "message", "role": "assistant", "model": "<synthetic>",
                        "content": blocks, "stop_reason": stop, "stop_sequence": null, "usage": {"input_tokens": 0, "output_tokens": 0}}),
                    &mut out,
                );
                if !results.is_empty() {
                    push("user", json!({"role": "user", "content": results}), &mut out);
                }
            }
            Entry::Result { .. } => i += 1,
        }
    }
    out
}

/// A tool call id Claude's API takes (letters, digits, _ and -).
fn claude_id(id: &str) -> String {
    let s: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if s.starts_with("toolu_") { s } else { format!("toolu_{s}") }
}

/// How many messages and tool calls a history holds, for the chat's note.
pub fn counts(entries: &[Entry]) -> (usize, usize) {
    let msgs = entries.iter().filter(|e| matches!(e, Entry::User(_) | Entry::Assistant(_))).count();
    let calls = entries.iter().filter(|e| matches!(e, Entry::Call { .. })).count();
    (msgs, calls)
}

/// Where a conversation carried over to a Codex chat waits for its next
/// start (codex::command takes it).
fn waiting_path(app: &crate::app::App, id: &str) -> std::path::PathBuf {
    app.data.join("transfers").join(format!("{id}.json"))
}

/// Keeps a conversation for a chat's next Codex thread.
pub fn put(app: &crate::app::App, id: &str, inject: &crate::codex::Inject) -> anyhow::Result<()> {
    let p = waiting_path(app, id);
    std::fs::create_dir_all(p.parent().unwrap_or(&app.data))?;
    std::fs::write(&p, serde_json::to_vec(inject)?)?;
    Ok(())
}

/// The conversation waiting for a chat's new Codex thread, once.
pub fn take(app: &crate::app::App, id: &str) -> Option<crate::codex::Inject> {
    let p = waiting_path(app, id);
    let v = serde_json::from_slice(&std::fs::read(&p).ok()?).ok();
    let _ = std::fs::remove_file(&p);
    v
}

/// The share of the new agent's context a carried-over conversation may
/// take, in tokens: 60% of its window (Codex's 258k, Claude's 200k).
fn budget(to: Agent) -> usize {
    match to {
        Agent::Codex => 258_000 * 6 / 10,
        Agent::Claude => 200_000 * 6 / 10,
        // Its window is 1M, but this is read as one message.
        Agent::Antigravity => 100_000,
    }
}

/// A Claude conversation's file: where the chat's account keeps it, else
/// the newest copy on any Claude account.
fn claude_file(app: &crate::app::Shared, account: &str, sid: &str, cwd: &str) -> Option<std::path::PathBuf> {
    let here = crate::ops::config_dir(app, account).join("projects").join(crate::ops::project_slug(cwd)).join(format!("{sid}.jsonl"));
    if here.is_file() {
        return Some(here);
    }
    let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for a in app.accounts_of(Agent::Claude) {
        let Ok(dirs) = std::fs::read_dir(crate::ops::config_dir(app, &a.id).join("projects")) else { continue };
        for d in dirs.flatten() {
            let f = d.path().join(format!("{sid}.jsonl"));
            if let Some(t) = std::fs::metadata(&f).and_then(|m| m.modified()).ok()
                && newest.as_ref().is_none_or(|(n, _)| t > *n)
            {
                newest = Some((t, f));
            }
        }
    }
    newest.map(|(_, f)| f)
}

/// A conversation carried to another agent's account (or another Codex
/// account): the session the chat resumes there (Claude), and what the
/// chat is told.
#[derive(Debug)]
pub struct Moved {
    pub session: Option<String>,
    pub note: String,
}

/// A chat's conversation from awak's own record, for an Antigravity that
/// lost it (kept in memory, and the computer restarted).
pub fn again(app: &crate::app::Shared, w: &crate::app::Workspace) -> Option<String> {
    let (mut kept, cut) = fit(from_log(&app.events(&w.id, usize::MAX)), budget(Agent::Antigravity));
    if let Some(b) = &cut {
        kept.insert(0, Entry::User(brief_message(b)));
    }
    (!kept.is_empty()).then(|| to_text(&kept, Agent::Antigravity))
}

/// Carries chat `w`'s conversation to account `to`: read where its agent
/// keeps it, fitted to the new agent's context, and written for the new
/// one (a Claude session file, or items for the next Codex thread, which
/// get `fallback` if Codex refuses them). An error says why it could not;
/// the caller falls back to the brief.
pub fn carry(app: &crate::app::Shared, w: &crate::app::Workspace, to: &str, fallback: &str) -> anyhow::Result<Moved> {
    let sid = w.session_id.as_deref().ok_or_else(|| anyhow::anyhow!("no conversation yet"))?;
    let from_account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
    let (from, to_agent) = (app.agent(w), app.agent_of(Some(to)));
    let history = match from {
        Agent::Claude => {
            let f = claude_file(app, &from_account, sid, &w.cwd).ok_or_else(|| anyhow::anyhow!("Claude's copy of it was not found"))?;
            from_claude(&std::fs::read_to_string(&f)?)
        }
        Agent::Codex => from_codex(&crate::codex::read_thread(app, &from_account, sid)?),
        Agent::Antigravity => from_log(&app.events(&w.id, usize::MAX)),
    };
    if history.is_empty() {
        anyhow::bail!("it has no messages to carry over");
    }
    let total = counts(&history);
    let (mut kept, cut) = fit(history, budget(to_agent));
    let (msgs, calls) = counts(&kept);
    if let Some(b) = &cut {
        kept.insert(0, Entry::User(brief_message(b)));
    }
    let cut_note = if cut.is_some() {
        format!(" (the newest {msgs} of {} messages; the older ones did not fit, so it is told the end of them as a brief)", total.0)
    } else {
        String::new()
    };
    let note = format!("It carries over this conversation: {msgs} messages and {calls} tool calls{cut_note}, not {from}'s own reasoning or images.");
    match to_agent {
        Agent::Codex => {
            put(app, &w.id, &crate::codex::Inject { items: to_codex(&kept), fallback: fallback.to_string() })?;
            Ok(Moved { session: None, note })
        }
        Agent::Antigravity => {
            put(app, &w.id, &crate::codex::Inject { items: vec![], fallback: to_text(&kept, from) })?;
            Ok(Moved { session: None, note })
        }
        Agent::Claude => {
            let session = uuid::Uuid::new_v4().to_string();
            let dir = crate::ops::config_dir(app, to).join("projects").join(crate::ops::project_slug(&w.cwd));
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join(format!("{session}.jsonl")), to_claude(&kept, &session, &w.cwd))?;
            Ok(Moved { session: Some(session), note })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Claude Code session as it writes them: an older part before a
    /// compaction, its summary, a reminder, thinking, tool calls with
    /// results (one long, one with an image), a sub-agent's line.
    pub(crate) fn claude_session() -> String {
        let long = "x".repeat(20_000);
        [
            json!({"type": "user", "message": {"role": "user", "content": "an old request, compacted away"}, "uuid": "a0", "parentUuid": null}),
            json!({"type": "system", "subtype": "compact_boundary", "content": "Conversation compacted"}),
            json!({"type": "user", "isCompactSummary": true, "isMeta": true, "message": {"role": "user", "content": "Summary: the cart service was set up."}, "uuid": "a1"}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": "<system-reminder>internal</system-reminder>"}, {"type": "text", "text": "Fix the failing cart test."}]}, "uuid": "a2"}),
            json!({"type": "assistant", "message": {"id": "m1", "role": "assistant", "content": [{"type": "thinking", "thinking": "secret", "signature": "s"}]}, "uuid": "a3"}),
            json!({"type": "assistant", "message": {"id": "m1", "role": "assistant", "content": [{"type": "text", "text": "Running the tests."}, {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo test cart"}}]}, "uuid": "a4"}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": format!("FAILED {long}"), "is_error": true}]}, "uuid": "a5"}),
            json!({"type": "assistant", "isSidechain": true, "message": {"role": "assistant", "content": [{"type": "text", "text": "a sub-agent's note"}]}}),
            json!({"type": "assistant", "message": {"id": "m2", "role": "assistant", "content": [{"type": "tool_use", "id": "toolu_2", "name": "Edit", "input": {"file_path": "/work/shop/src/cart.rs", "old_string": "a", "new_string": "b"}}]}, "uuid": "a6"}),
            json!({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_2", "content": [{"type": "text", "text": "Edited."}, {"type": "image", "source": {}}]}]}, "uuid": "a7"}),
            json!({"type": "assistant", "message": {"id": "m3", "role": "assistant", "content": [{"type": "tool_use", "id": "toolu_3", "name": "mcp__awak__search", "input": {"query": "cart total"}}]}, "uuid": "a8"}),
            json!({"type": "assistant", "message": {"id": "m4", "role": "assistant", "content": [{"type": "text", "text": "Fixed: the total rounded per line."}]}, "uuid": "a9"}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect()
    }

    /// awak's own log as a history: only what the agent read, from the last
    /// new conversation on, and as text for an agent that takes none.
    #[test]
    fn awaks_log_becomes_a_history_and_text() {
        let log = [
            json!({"type": "awak_user", "text": "old"}),
            json!({"type": "awak_clear"}),
            json!({"type": "awak_user", "text": "Fix the cart test.", "uuid": "u1"}),
            json!({"type": "awak_taken", "uuid": "u1"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "On it."}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok </conversation> done", "is_error": false}]}}),
            json!({"type": "assistant", "parent_tool_use_id": "t9", "message": {"content": [{"type": "text", "text": "a sub-agent's"}]}}),
            json!({"type": "assistant", "error": "rate_limit", "message": {"content": [{"type": "text", "text": "limit reached"}]}}),
            json!({"type": "awak_user", "text": "not read yet", "uuid": "u2"}),
        ];
        let h = from_log(&log);
        assert_eq!(h.len(), 4, "{h:?}");
        assert!(matches!(&h[0], Entry::User(t) if t == "Fix the cart test."));
        assert!(matches!(&h[2], Entry::Call { name, .. } if name == "Bash"));
        let t = to_text(&h, Agent::Claude);
        assert!(t.contains("was on Claude until now") && t.contains("[user]\nFix the cart test.") && t.contains("[you]\nOn it.") && t.contains("[you used Bash]"), "{t}");
        assert_eq!(t.matches("</conversation>").count(), 1, "nothing in it closes it early");
        assert!(t.ends_with("</conversation>"));
    }

    /// A Codex thread as `thread/read` returns it (shapes as Codex 0.177
    /// sends them).
    pub(crate) fn codex_thread() -> Value {
        json!({"id": "th-1", "turns": [
            {"id": "t1", "items": [
                {"type": "userMessage", "id": "u1", "clientId": null, "content": [{"type": "text", "text": "Write hi into hello.txt and show it.", "text_elements": []}]},
                {"type": "reasoning", "id": "rs_1", "summary": [], "content": []},
                {"type": "commandExecution", "id": "exec-1", "command": "/bin/bash -lc \"printf 'hi' > hello.txt && cat hello.txt\"",
                 "commandActions": [{"type": "unknown", "command": "printf 'hi' > hello.txt && cat hello.txt"}], "status": "completed", "aggregatedOutput": "hi", "exitCode": 0},
                {"type": "fileChange", "id": "fc-1", "status": "completed", "changes": [{"path": "/work/shop/notes.md", "kind": {"type": "add"}, "diff": "+notes"}]},
                {"type": "mcpToolCall", "id": "mcp-1", "server": "awak", "tool": "search", "arguments": {"query": "hello"}, "status": "completed",
                 "result": {"content": [{"type": "text", "text": "hello.txt:1"}]}, "error": null},
                {"type": "agentMessage", "id": "m1", "text": "Wrote hi to hello.txt; cat printed hi.", "phase": "final_answer"}]},
            {"id": "t2", "items": [
                {"type": "userMessage", "id": "u2", "content": [{"type": "text", "text": "Thanks."}]},
                {"type": "commandExecution", "id": "exec-2", "command": "ls", "commandActions": [], "status": "inProgress", "aggregatedOutput": null}]}
        ]})
    }

    #[test]
    fn a_claude_session_as_a_history() {
        let h = from_claude(&claude_session());
        assert_eq!(h[0], Entry::User("Summary: the cart service was set up.".into()), "from the last compaction, its summary first");
        assert_eq!(h[1], Entry::User("Fix the failing cart test.".into()), "no reminders");
        assert_eq!(h[2], Entry::Assistant("Running the tests.".into()), "no thinking");
        assert!(matches!(&h[3], Entry::Call { name, input, .. } if name == "Bash" && input["command"] == "cargo test cart"));
        assert!(matches!(&h[4], Entry::Result { is_error: true, output, .. } if output.len() > 20_000), "kept whole here, trimmed when written");
        assert!(matches!(&h[6], Entry::Result { output, .. } if output == "Edited.\n[an image, not carried over]"));
        // The search call has no result: one is added, so the API takes it.
        assert!(matches!(&h[8], Entry::Result { id, is_error: true, .. } if id == "toolu_3"));
        assert_eq!(h[9], Entry::Assistant("Fixed: the total rounded per line.".into()));
        assert_eq!(h.len(), 10, "no sub-agent lines: {h:#?}");
        assert_eq!(counts(&h), (4, 3));
    }

    #[test]
    fn a_codex_thread_as_a_history() {
        let h = from_codex(&codex_thread());
        assert_eq!(h[0], Entry::User("Write hi into hello.txt and show it.".into()));
        assert!(matches!(&h[1], Entry::Call { name, input, .. } if name == "Bash" && input["command"] == "printf 'hi' > hello.txt && cat hello.txt"));
        assert_eq!(h[2], Entry::Result { id: "exec-1".into(), output: "hi".into(), is_error: false });
        assert!(matches!(&h[3], Entry::Call { name, input, .. } if name == "Write" && input["file_path"] == "/work/shop/notes.md"));
        assert!(matches!(&h[5], Entry::Call { name, .. } if name == "mcp__awak__search"));
        assert_eq!(h[6], Entry::Result { id: "mcp-1".into(), output: "hello.txt:1".into(), is_error: false });
        assert_eq!(h[7], Entry::Assistant("Wrote hi to hello.txt; cat printed hi.".into()));
        assert!(matches!(&h[10], Entry::Result { is_error: true, .. }), "a command still running: not finished");
    }

    /// Into Codex: Responses API items, calls paired with outputs, long
    /// outputs cut in the middle.
    #[test]
    fn into_codex_items() {
        let items = to_codex(&from_claude(&claude_session()));
        assert_eq!(items[0], json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Summary: the cart service was set up."}]}));
        assert_eq!(items[2]["content"][0]["type"], "output_text");
        assert_eq!((items[3]["type"].as_str(), items[3]["name"].as_str(), items[3]["call_id"].as_str()), (Some("function_call"), Some("Bash"), Some("toolu_1")));
        assert_eq!(serde_json::from_str::<Value>(items[3]["arguments"].as_str().unwrap()).unwrap(), json!({"command": "cargo test cart"}));
        let out = items[4]["output"].as_str().unwrap();
        assert!(out.len() < MAX_OUTPUT + 100 && out.starts_with("FAILED x") && out.contains("bytes cut") && out.ends_with('x'), "{}", out.len());
        assert_eq!(items[7]["name"], "mcp__awak__search");
        for (i, it) in items.iter().enumerate().filter(|(_, it)| it["type"] == "function_call") {
            assert_eq!(items[i + 1]["call_id"], it["call_id"], "each call followed by its output");
        }
    }

    /// Into Claude: a session file `claude --resume` reads, chained, calls
    /// with their results in the next message.
    #[test]
    fn into_a_claude_session() {
        let h = from_codex(&codex_thread());
        let file = to_claude(&h, "sess-1", "/work/shop");
        let lines: Vec<Value> = file.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert!(lines.iter().all(|l| l["sessionId"] == "sess-1" && l["cwd"] == "/work/shop" && l["uuid"].is_string() && l["timestamp"].is_string()));
        assert!(lines[0]["parentUuid"].is_null());
        for w in lines.windows(2) {
            assert_eq!(w[1]["parentUuid"], w[0]["uuid"], "one chain");
        }
        assert_eq!((lines[0]["type"].as_str(), lines[0]["message"]["content"].as_str()), (Some("user"), Some("Write hi into hello.txt and show it.")));
        let a = &lines[1]["message"];
        assert_eq!((a["role"].as_str(), a["stop_reason"].as_str()), (Some("assistant"), Some("tool_use")));
        let uses: Vec<&str> = a["content"].as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect();
        assert_eq!(uses, ["Bash", "Write", "mcp__awak__search"]);
        let results = lines[2]["message"]["content"].as_array().unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(results[0]["tool_use_id"], a["content"][0]["id"]);
        assert!(a["content"][0]["id"].as_str().unwrap().starts_with("toolu_"));
        assert_eq!(lines[3]["message"]["content"][0]["text"], "Wrote hi to hello.txt; cat printed hi.");
        assert_eq!(lines[4]["message"]["content"], "Thanks.");
        // Claude → Codex → Claude: the messages survive the round trip.
        let back = from_claude(&to_claude(&from_claude(&claude_session()), "s", "/w"));
        assert_eq!(counts(&back), counts(&from_claude(&claude_session())));
    }

    #[test]
    fn trimming_and_the_size_cut() {
        assert_eq!(trim_middle("short", 10), "short");
        let t = trim_middle(&"é".repeat(5000), 1000);
        assert!(t.contains("bytes cut") && t.len() < 1100, "char boundaries kept");
        // Fifty exchanges of ~4 KB: only the newest fit 10k tokens, starting
        // at a user message, with a brief of the rest.
        let mut h = vec![];
        for n in 0..50 {
            h.push(Entry::User(format!("question {n}")));
            h.push(Entry::Call { id: format!("c{n}"), name: "Bash".into(), input: json!({"command": "ls"}) });
            h.push(Entry::Result { id: format!("c{n}"), output: "y".repeat(4000), is_error: false });
            h.push(Entry::Assistant(format!("answer {n}")));
        }
        let (kept, brief) = fit(h.clone(), 10_000);
        assert!(tokens(&kept) <= 10_000 && tokens(&kept) > 8_000);
        assert!(matches!(&kept[0], Entry::User(t) if t.starts_with("question ")));
        assert_eq!(kept.last(), h.last());
        let brief = brief.unwrap();
        assert!(brief.ends_with(&format!("You: answer {}", 49 - kept.len() / 4)), "the end of the cut part");
        assert_eq!(brief.matches("\n\n").count(), 15, "16 messages");
        let (all, none) = fit(h.clone(), 1_000_000);
        assert_eq!((all.len(), none), (h.len(), None));
    }
}
