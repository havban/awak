//! The agents a chat runs on (Claude Code, Codex) and the one way awak
//! talks to them, whichever it is.
//!
//! awak asks an agent for something with an [`Input`] (a message, an
//! answer to a permission request, a stop). What the agent says comes back
//! as awak's agent events: JSON objects in the shapes below, which chat.rs
//! acts on and the transcript keeps, and which the desktop and web views
//! render. Claude Code speaks them natively (its stream-json); other agents
//! are translated into them (codex.rs), so a chat looks and works the same
//! on either.
//!
//! - `{"type":"system","subtype":"init","session_id","model","cwd","permissionMode"}`:
//!   the agent started; `session_id` is what it resumes from later.
//! - `{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"thinking"|"tool_use","name"}}}`
//!   and `{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text"}}}`:
//!   what it is doing, and its reply as it is written (not stored).
//! - `{"type":"assistant","message":{"content":[text | tool_use{id,name,input}],"usage"}}`: a step.
//! - `{"type":"user","message":{"content":[tool_result{tool_use_id,content,is_error}]}}`: a step's result.
//! - `{"type":"user","isReplay":true,"uuid"}`: it took the message awak gave it with that id.
//! - `{"type":"control_request","request_id","request":{"subtype":"can_use_tool","tool_name","input","description"}}`:
//!   it asks for permission; awak answers with [`Input::Answer`].
//! - `{"type":"rate_limit_event","usage":<app::Usage>}` (or Claude's own
//!   `rate_limit_info`): how much of the plan's windows is used.
//! - `{"type":"result","subtype","result","is_error","usage","duration_ms","num_turns"}`: the turn ended.
//! - `{"type":"awak_note","text"}`: something awak tells the user about the agent.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Which agent a chat runs on. It follows the chat's account: each account
/// is a login of one agent (Settings → Accounts).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[default]
    Claude,
    Codex,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Claude, Agent::Codex];

    /// Its name, as the user knows it.
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
        }
    }

    pub fn is_claude(&self) -> bool {
        *self == Agent::Claude
    }

    /// From a name ("claude", "Codex").
    pub fn parse(s: &str) -> Option<Agent> {
        match s.trim().to_lowercase().as_str() {
            "claude" => Some(Agent::Claude),
            "codex" => Some(Agent::Codex),
            _ => None,
        }
    }
}

impl std::fmt::Display for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What awak asks of a running agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A user message; `uuid` lets the agent say when it took it.
    User { uuid: Option<String>, text: String },
    /// Compact the conversation (Claude's /compact).
    Compact,
    /// Stop the current turn.
    Interrupt,
    /// A new permission mode (ops::MODES).
    SetMode(String),
    /// The answer to a permission request (a `control_request`).
    Answer { request_id: String, reply: Reply },
}

/// How a permission request is answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// Allowed, with the tool's input (as asked, or a question's answers).
    /// `always`: and from now on; `permissions`: Claude's own rule to save.
    Allow { input: Value, always: bool, permissions: Option<Value> },
    Deny { message: String },
}

impl Input {
    /// The message's text (a queued one taken back to edit).
    pub fn text(&self) -> Option<&str> {
        match self {
            Input::User { text, .. } => Some(text),
            _ => None,
        }
    }
}

/// What one line of an agent's output means: events for awak, and lines
/// to write back to the agent (answers to its own requests).
#[derive(Default, Debug)]
pub struct Output {
    pub events: Vec<Value>,
    pub reply: Vec<String>,
}

/// One running agent process's protocol: what to write for an input, and
/// what its output lines mean. Holds whatever state the protocol needs.
pub trait Backend: Send {
    /// Lines to write as soon as the process starts (a handshake).
    fn begin(&mut self) -> Vec<String> {
        vec![]
    }
    /// Lines to write for an input.
    fn input(&mut self, i: Input) -> Vec<String>;
    /// One line the agent wrote.
    fn output(&mut self, line: &str) -> Output;
}

/// Claude Code in stream-json mode: its messages are awak's events as
/// they are.
pub struct Claude;

impl Backend for Claude {
    fn input(&mut self, i: Input) -> Vec<String> {
        vec![claude_line(&i).to_string()]
    }

    fn output(&mut self, line: &str) -> Output {
        match serde_json::from_str::<Value>(line) {
            Ok(v) => Output { events: vec![v], reply: vec![] },
            Err(_) => {
                tracing::debug!("non-json from claude: {line}");
                Output::default()
            }
        }
    }
}

/// An input as Claude's stream-json takes it.
pub fn claude_line(i: &Input) -> Value {
    match i {
        Input::User { uuid: Some(u), text } => json!({"type": "user", "uuid": u, "message": {"role": "user", "content": text}}),
        Input::User { uuid: None, text } => json!({"type": "user", "message": {"role": "user", "content": text}}),
        Input::Compact => json!({"type": "user", "message": {"role": "user", "content": "/compact"}}),
        Input::Interrupt => json!({"type": "control_request", "request_id": uuid::Uuid::new_v4().to_string(), "request": {"subtype": "interrupt"}}),
        Input::SetMode(mode) => json!({"type": "control_request", "request_id": uuid::Uuid::new_v4().to_string(),
               "request": {"subtype": "set_permission_mode", "mode": mode}}),
        Input::Answer { request_id, reply } => {
            let response = match reply {
                Reply::Deny { message } => json!({"behavior": "deny", "message": message}),
                Reply::Allow { input, always, permissions } => {
                    let mut r = json!({"behavior": "allow", "updatedInput": input});
                    if *always && let Some(p) = permissions {
                        r["updatedPermissions"] = p.clone();
                    }
                    r
                }
            };
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}})
        }
    }
}

/// Builders for awak's agent events, for agents that are translated.
pub mod ev {
    use serde_json::{Value, json};

    pub fn init(session_id: &str, model: &str, cwd: &str, mode: &str) -> Value {
        json!({"type": "system", "subtype": "init", "agent": "Codex", "session_id": session_id, "model": model, "cwd": cwd, "permissionMode": mode, "mcp_servers": []})
    }

    /// The agent started a block: "thinking", or a tool by name.
    pub fn block_start(kind: &str, name: Option<&str>) -> Value {
        let mut b = json!({"type": kind});
        if let Some(n) = name {
            b["name"] = json!(n);
        }
        json!({"type": "stream_event", "parent_tool_use_id": null, "event": {"type": "content_block_start", "index": 0, "content_block": b}})
    }

    pub fn text_delta(text: &str) -> Value {
        json!({"type": "stream_event", "parent_tool_use_id": null, "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}})
    }

    pub fn text(text: &str, usage: Value) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"role": "assistant", "content": [{"type": "text", "text": text}], "usage": usage}})
    }

    pub fn tool_use(id: &str, name: &str, input: Value) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null, "message": {"role": "assistant", "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
    }

    pub fn tool_result(id: &str, content: &str, is_error: bool) -> Value {
        json!({"type": "user", "parent_tool_use_id": null, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error}]}})
    }

    /// The agent took the message awak gave it as `uuid`.
    pub fn taken(uuid: &str) -> Value {
        json!({"type": "user", "isReplay": true, "uuid": uuid, "message": {"role": "user", "content": ""}})
    }

    pub fn permission(request_id: &str, tool: &str, input: Value, description: Option<&str>) -> Value {
        json!({"type": "control_request", "request_id": request_id, "request": {"subtype": "can_use_tool", "tool_name": tool, "input": input, "description": description}})
    }

    /// An API error the agent ran into, as an assistant message with its
    /// kind ("rate_limit", "authentication_failed", ...).
    pub fn error(text: &str, kind: &str) -> Value {
        json!({"type": "assistant", "parent_tool_use_id": null, "error": kind, "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
    }

    pub fn note(text: &str) -> Value {
        json!({"type": "awak_note", "text": text})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude gets exactly the stream-json lines awak wrote before the
    /// agent layer existed.
    #[test]
    fn claude_lines_are_unchanged() {
        assert_eq!(
            claude_line(&Input::User { uuid: Some("u1".into()), text: "hi".into() }),
            json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "hi"}})
        );
        assert_eq!(claude_line(&Input::Compact), json!({"type": "user", "message": {"role": "user", "content": "/compact"}}));
        let i = claude_line(&Input::Interrupt);
        assert_eq!((i["type"].as_str(), i["request"]["subtype"].as_str()), (Some("control_request"), Some("interrupt")));
        assert!(i["request_id"].as_str().is_some_and(|r| r.len() == 36));
        let m = claude_line(&Input::SetMode("plan".into()));
        assert_eq!(m["request"], json!({"subtype": "set_permission_mode", "mode": "plan"}));
        let allow = |always, permissions| claude_line(&Input::Answer { request_id: "r1".into(), reply: Reply::Allow { input: json!({"command": "ls"}), always, permissions } });
        assert_eq!(
            allow(false, Some(json!([{"type": "addRules"}]))),
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": "r1", "response": {"behavior": "allow", "updatedInput": {"command": "ls"}}}}),
            "a one-time allow saves no rule"
        );
        assert_eq!(allow(true, Some(json!([{"type": "addRules"}])))["response"]["response"]["updatedPermissions"], json!([{"type": "addRules"}]));
        assert_eq!(allow(true, None)["response"]["response"].get("updatedPermissions"), None);
        assert_eq!(
            claude_line(&Input::Answer { request_id: "r2".into(), reply: Reply::Deny { message: "no".into() } })["response"]["response"],
            json!({"behavior": "deny", "message": "no"})
        );
    }

    #[test]
    fn claude_output_is_its_own_events() {
        let out = Claude.output(r#"{"type":"result","result":"ok"}"#);
        assert_eq!((out.events.len(), out.reply.len()), (1, 0));
        assert!(Claude.output("not json").events.is_empty());
        assert_eq!(Agent::parse(" Codex "), Some(Agent::Codex));
        assert_eq!(serde_json::to_value(Agent::Codex).unwrap(), json!("codex"));
        assert_eq!(serde_json::from_value::<Agent>(json!("claude")).unwrap(), Agent::Claude);
    }
}
