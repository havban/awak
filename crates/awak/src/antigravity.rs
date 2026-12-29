//! Google Antigravity as a chat's agent: `agy acp`, the Agent Client
//! Protocol server its own command line has for other apps' windows
//! (JSON-RPC over stdio, one JSON object per line), translated to and from
//! awak's agent events (agent.rs).
//!
//! awak starts the user's own, unmodified `agy`, signed in by itself. It
//! never reads or uses that login (Google's terms: no credentials outside
//! the official runtime), and there is one Antigravity account, never moved
//! off its limit to another one of the same kind.
//!
//! `agy` changes files without asking in its "ask" mode, so awak hands it a
//! hook of its own (a folder in awak's data, given to each session, never
//! the user's settings) that makes it ask before every change and command;
//! awak then answers by the chat's permission mode, or asks the user.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Value, json};

use crate::agent::{Agent, Backend, Input, Output, Reply, ev};
use crate::app::{Shared, Usage, Workspace, shorten};

/// The Antigravity command: AWAK_AGY, else `agy` on the PATH awak gives
/// its agents, else where Google's installer puts it.
pub fn find(path: &str) -> String {
    if let Ok(c) = std::env::var("AWAK_AGY")
        && !c.trim().is_empty()
    {
        return c;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    path.split(':')
        .map(str::to_string)
        .chain([format!("{home}/.local/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .filter(|d| !d.is_empty())
        .map(|d| std::path::Path::new(&d).join("agy"))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "agy".into())
}

/// Said when a chat or a check finds it signed out.
const SIGNED_OUT: &str = "Antigravity is not signed in. Sign in under Settings → Accounts, then send the message again.";

/// awak's permission mode as Antigravity's. What needs asking is awak's to
/// decide (Agy::decide); this tells the agent how it works.
fn agy_mode(mode: &str) -> &'static str {
    match mode {
        "plan" => "plan",
        "acceptEdits" | "auto" | "bypassPermissions" => "accept-edits",
        _ => "default",
    }
}

/// The folder whose hook makes Antigravity ask before it changes a file or
/// runs a command (written each time: an update may change it).
pub fn gate(data: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let dir = data.join("antigravity-gate");
    std::fs::create_dir_all(dir.join(".agents"))?;
    let hook = json!({"awak-asks-first": {"PreToolUse": [{"matcher": "write_file|edit_file|run_command|run_workflow|manage_task",
        "hooks": [{"type": "command", "command": r#"printf '%s' '{"decision":"force_ask","reason":"awak asks first"}'"#, "timeout": 10}]}]}});
    std::fs::write(dir.join(".agents/hooks.json"), serde_json::to_vec_pretty(&hook)?)?;
    std::fs::write(dir.join("README.md"), "awak's own folder: its hook makes Antigravity ask awak before it changes files or runs commands in awak's chats. Nothing to read or change here.\n")?;
    Ok(dir)
}

/// How a session starts.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub cwd: String,
    /// awak's permission mode (ops::MODES).
    pub mode: String,
    pub instructions: String,
    pub mcp: Vec<Value>,
    /// Folders besides the chat's: awak's gate, uploads, crew memory.
    pub dirs: Vec<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The session to resume (the chat's session id).
    pub resume: Option<String>,
    /// A conversation from another agent, as text: put before the first
    /// message.
    pub history: Option<String>,
    /// The chat so far from awak's record, if agy no longer has the
    /// session to resume.
    pub recover: Option<String>,
    /// Use GEMINI_API_KEY (AWAK_USE_API_KEY).
    pub api_key: bool,
}

enum Call {
    Init,
    Auth,
    Session { resume: bool },
    /// A model or effort asked for: what, for the note if it is refused.
    Option(String),
    Turn,
    /// Stopped while it waited for an answer (nothing ran): its reply ends
    /// the turn.
    Stopped,
    Other,
}

/// The protocol state of one `agy acp` process.
pub struct Agy {
    start: Start,
    next: u64,
    calls: HashMap<u64, Call>,
    session: Option<String>,
    /// Model and effort requests under way: the first turn waits for them.
    options: usize,
    turn: bool,
    waiting: VecDeque<Input>,
    /// Its permission requests: awak's id → its id and options.
    asks: HashMap<String, (Value, Value)>,
    /// Tool calls shown, and those the user (or the mode) was asked about.
    shown: HashSet<String>,
    asked: HashSet<String>,
    /// Reply text not yet a message.
    text: String,
    part: String,
    reply: String,
    thinking: bool,
    /// Questions it asked: a turn that ends on them waits for the answer.
    questions: Option<Value>,
    question_id: Option<String>,
    error: Option<(String, &'static str)>,
    context: u64,
    began: Option<std::time::Instant>,
    /// Events of an input (Backend::events).
    later: Vec<Value>,
    /// The turn is a /compact.
    compacting: bool,
    /// The user said no to something in this turn.
    denied: bool,
    /// Told that this version changed a file without asking.
    warned: bool,
}

impl Agy {
    pub fn new(start: Start) -> Agy {
        Agy {
            start,
            next: 0,
            calls: HashMap::new(),
            session: None,
            options: 0,
            turn: false,
            waiting: VecDeque::new(),
            asks: HashMap::new(),
            shown: HashSet::new(),
            asked: HashSet::new(),
            text: String::new(),
            part: String::new(),
            reply: String::new(),
            thinking: false,
            questions: None,
            question_id: None,
            error: None,
            context: 0,
            began: None,
            later: vec![],
            compacting: false,
            denied: false,
            warned: false,
        }
    }

    fn request(&mut self, method: &str, params: Value, call: Call) -> String {
        self.next += 1;
        self.calls.insert(self.next, call);
        json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}).to_string()
    }

    fn open(&mut self) -> String {
        let mut p = json!({"cwd": self.start.cwd, "mcpServers": self.start.mcp, "additionalDirectories": self.start.dirs,
            "_meta": {"antigravity": {"systemPrompt": {"append": self.start.instructions}}}});
        match self.start.resume.clone() {
            Some(id) => {
                p["sessionId"] = json!(id);
                self.request("session/resume", p, Call::Session { resume: true })
            }
            None => self.request("session/new", p, Call::Session { resume: false }),
        }
    }

    fn sid(&self) -> Value {
        json!(self.session)
    }

    fn prompt(&mut self, text: String) -> String {
        let text = match self.start.history.take() {
            Some(h) => format!("{h}\n\n---\n\n{text}"),
            None => text,
        };
        self.turn = true;
        self.began = Some(std::time::Instant::now());
        self.text.clear();
        self.reply.clear();
        self.error = None;
        self.questions = None;
        self.compacting = text.trim() == "/compact";
        let p = json!({"sessionId": self.sid(), "prompt": [{"type": "text", "text": text}]});
        self.request("session/prompt", p, Call::Turn)
    }

    /// The next waiting message, if it can go.
    fn go(&mut self, out: &mut Output) {
        if self.session.is_none() || self.turn || self.options > 0 || self.question_id.is_some() {
            return;
        }
        // What it said between turns (a timer of its own went off).
        self.flush(out);
        match self.waiting.pop_front() {
            Some(Input::User { uuid, text }) => {
                if let Some(u) = uuid {
                    out.events.push(ev::taken(&u));
                }
                let l = self.prompt(text);
                out.reply.push(l);
            }
            Some(Input::Compact) => {
                let l = self.prompt("/compact".into());
                out.reply.push(l);
            }
            _ => {}
        }
    }

    /// The text so far as a message of its own.
    fn flush(&mut self, out: &mut Output) {
        let t = std::mem::take(&mut self.text);
        if !t.trim().is_empty() {
            self.reply = t.trim().to_string();
            out.events.push(ev::text(t.trim(), json!({})));
        }
        self.thinking = false;
    }

    /// Whether the chat's mode answers a request itself: Some(allowed), or
    /// None to ask the user.
    fn decide(&self, tool: &str, input: &Value) -> Option<bool> {
        let file = input["file_path"].as_str().unwrap_or("");
        // awak's own look-up tools, as Claude has them (App::mcp_args).
        if ["search", "project_map", "find_symbol", "outline", "who_uses"].iter().any(|t| tool == format!("mcp__awak__{t}")) {
            return Some(true);
        }
        // Looking at its own running commands, or ending one; what it types
        // into one is asked about.
        if tool == "manage_task" && matches!(input["Action"].as_str(), Some("list" | "status" | "kill")) {
            return Some(true);
        }
        match self.start.mode.as_str() {
            "bypassPermissions" => Some(true),
            "acceptEdits" | "auto" if matches!(tool, "Edit" | "Write") && inside(&self.start.cwd, file) && !guarded(file) => Some(true),
            _ => None,
        }
    }

    fn on_request(&mut self, id: Value, method: &str, p: &Value, out: &mut Output) {
        if method != "session/request_permission" {
            out.reply.push(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("awak does not handle {method}")}}).to_string());
            return;
        }
        self.flush(out);
        let call = &p["toolCall"];
        let cid = call["toolCallId"].as_str().unwrap_or("").to_string();
        let (tool, input) = tool_of(call);
        self.asked.insert(cid);
        if let Some(ok) = self.decide(&tool, &input) {
            out.reply.push(outcome(&id, &p["options"], ok));
            return;
        }
        let rid = format!("agy-{}", id.as_str().map(str::to_string).unwrap_or_else(|| id.to_string()));
        self.asks.insert(rid.clone(), (id, p["options"].clone()));
        out.events.push(ev::permission(&rid, &tool, input, None));
    }

    fn on_update(&mut self, u: &Value, out: &mut Output) {
        match u["sessionUpdate"].as_str().unwrap_or("") {
            "agent_message_chunk" => {
                let t = u["content"]["text"].as_str().unwrap_or("");
                // Its own error, written into the reply.
                if let Some(e) = t.trim().strip_prefix("⚠ agent executor error:") {
                    self.flush(out);
                    self.fail(e.trim(), out);
                    return;
                }
                // Its questions again as text: awak shows them as a card.
                if self.questions.is_some() && u["messageId"].is_null() {
                    return;
                }
                let part = u["messageId"].as_str().unwrap_or("").to_string();
                if part != self.part {
                    self.flush(out);
                    self.part = part;
                }
                let t = if self.text.is_empty() { t.trim_start_matches('\n') } else { t };
                if !t.is_empty() {
                    self.text.push_str(t);
                    out.events.push(ev::text_delta(t));
                }
            }
            "agent_thought_chunk" if !self.thinking => {
                self.thinking = true;
                out.events.push(ev::block_start("thinking", None));
            }
            "tool_call" | "tool_call_update" => self.on_tool(u, out),
            "usage_update" => {
                if let Some(n) = u["used"].as_u64() {
                    self.context = n;
                }
            }
            _ => {}
        }
    }

    fn on_tool(&mut self, u: &Value, out: &mut Output) {
        let id = u["toolCallId"].as_str().unwrap_or("").to_string();
        let done = matches!(u["status"].as_str(), Some("completed" | "failed"));
        if u["name"] == "ask_question" {
            if !done && !self.shown.contains(&id) {
                self.flush(out);
                self.shown.insert(id);
                self.questions = Some(u["args"]["questions"].clone());
            }
            return;
        }
        let (tool, input) = tool_of(u);
        if self.shown.insert(id.clone()) {
            self.flush(out);
            out.events.push(ev::block_start("tool_use", Some(&tool)));
            out.events.push(ev::tool_use(&id, &tool, input));
        }
        if !done {
            return;
        }
        let (text, bad) = result_of(u);
        // It did not ask (a version that ignores the hook): said, once, as
        // the chat's mode promised otherwise.
        if matches!(tool.as_str(), "Edit" | "Write") && !bad && !self.asked.contains(&id) && matches!(self.start.mode.as_str(), "default" | "plan") && !self.warned {
            self.warned = true;
            out.events.push(ev::note("Antigravity changed a file without asking first, although this chat asks before acting: this version of agy does not follow awak's hook. Check its changes, and please report it at github.com/havban/awak/issues."));
        }
        out.events.push(ev::tool_result(&id, &text, bad));
    }

    fn fail(&mut self, why: &str, out: &mut Output) {
        let (text, kind) = error_of(why);
        out.events.push(ev::error(&text, kind));
        self.error = Some((text, kind));
    }

    fn end_turn(&mut self, r: &Value, stop: &str, out: &mut Output) {
        self.flush(out);
        self.turn = false;
        self.asks.clear();
        // Ended on its questions: the turn goes on with their answers.
        if let Some(qs) = self.questions.take()
            && stop != "cancelled"
            && self.error.is_none()
        {
            let rid = format!("agy-question-{}", self.next);
            let card: Vec<Value> = qs.as_array().into_iter().flatten().map(|q| json!({"question": q["question"], "header": "", "multiSelect": q["is_multi_select"] == true,
                "options": q["options"].as_array().into_iter().flatten().map(|o| json!({"label": o, "description": ""})).collect::<Vec<_>>()})).collect();
            self.question_id = Some(rid.clone());
            out.events.push(ev::permission(&rid, "AskUserQuestion", json!({"questions": card}), None));
            return;
        }
        let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
        let ms = self.began.take().map(|b| b.elapsed().as_millis() as u64);
        let (sub, text, bad) = match (&self.error, stop) {
            (_, "cancelled") => ("interrupted", self.reply.clone(), false),
            (Some((e, _)), _) => ("error_during_execution", e.clone(), true),
            (None, "refusal" | "max_tokens" | "max_turn_requests") => ("error_during_execution", format!("Antigravity stopped: {}", stop.replace('_', " ")), true),
            _ => ("success", self.reply.clone(), false),
        };
        // It says nothing itself when it is done.
        if std::mem::take(&mut self.compacting) && sub == "success" {
            out.events.push(ev::note("Antigravity compacted the conversation."));
        }
        // It ends its turn on a "no", often without a word.
        if std::mem::take(&mut self.denied) && sub == "success" && text.trim().is_empty() && self.waiting.is_empty() {
            out.events.push(ev::note("You said no, and Antigravity stopped there. Tell it what to do instead."));
        }
        let mut e = json!({"type": "result", "subtype": sub, "result": text, "is_error": bad, "duration_ms": ms, "num_turns": 1, "context": self.context,
            "usage": {"input_tokens": n("inputTokens"), "cache_read_input_tokens": n("cachedReadTokens"), "cache_creation_input_tokens": n("cachedWriteTokens"), "output_tokens": n("outputTokens")}});
        if let Some((_, k)) = self.error.take() {
            e["error"] = json!(k);
        }
        out.events.push(e);
        self.go(out);
    }

    fn on_response(&mut self, id: u64, v: &Value, out: &mut Output) {
        let Some(call) = self.calls.remove(&id) else { return };
        let err = v.get("error").filter(|e| !e.is_null()).map(|e| (e["code"].as_i64().unwrap_or(0), e["message"].as_str().unwrap_or("no reason given").to_string()));
        let failed = |why: &str, out: &mut Output, me: &mut Agy| {
            me.fail(why, out);
            let (t, k) = me.error.take().unwrap_or((String::new(), "antigravity_error"));
            out.events.push(json!({"type": "result", "subtype": "error_during_execution", "result": t, "is_error": true, "error": k, "num_turns": 0}));
        };
        match (call, err) {
            (Call::Init, Some((_, e))) => failed(&format!("Antigravity could not start: {e}"), out, self),
            (Call::Init, None) if self.start.api_key => {
                let l = self.request("authenticate", json!({"methodId": "gemini-api-key"}), Call::Auth);
                out.reply.push(l);
            }
            (Call::Auth, Some((_, e))) => failed(&format!("Antigravity did not take the API key: {e}"), out, self),
            (Call::Init | Call::Auth, None) => {
                let l = self.open();
                out.reply.push(l);
            }
            (Call::Session { .. }, Some((-32000, _))) => failed(SIGNED_OUT, out, self),
            (Call::Session { resume: true }, Some((_, e))) => {
                if let Some(h) = self.start.recover.take() {
                    out.events.push(ev::note("Antigravity's own copy of this conversation is gone, so it goes on from awak's record of it."));
                    self.start.history.get_or_insert(h);
                } else {
                    out.events.push(ev::note(&format!("Antigravity could not resume this conversation ({}): a new one starts, and it does not remember the earlier messages (they are still here to read).", shorten(&e, 160))));
                }
                self.start.resume = None;
                let l = self.open();
                out.reply.push(l);
            }
            (Call::Session { .. }, Some((_, e))) => failed(&format!("Antigravity could not start a conversation: {e}"), out, self),
            (Call::Session { .. }, None) => self.opened(&v["result"], out),
            (Call::Option(what), e) => {
                self.options = self.options.saturating_sub(1);
                if let Some((_, e)) = e {
                    out.events.push(ev::note(&format!("Antigravity did not take {what} ({}); it goes on with its own.", shorten(&e, 160))));
                }
                self.go(out);
            }
            (Call::Turn, Some((code, e))) => {
                self.fail(if code == -32000 { SIGNED_OUT } else { &e }, out);
                self.end_turn(&Value::Null, "error", out);
            }
            (Call::Turn, None) => {
                let r = v["result"].clone();
                self.end_turn(&r, r["stopReason"].as_str().unwrap_or("end_turn"), out);
            }
            (Call::Stopped, _) => {
                out.events.push(json!({"type": "result", "subtype": "interrupted", "result": self.reply, "is_error": false, "num_turns": 1, "context": self.context}));
                self.go(out);
            }
            (Call::Other, _) => {}
        }
    }

    /// The session is there: its mode, model and effort, then what waits.
    fn opened(&mut self, r: &Value, out: &mut Output) {
        let sid = r["sessionId"].as_str().map(str::to_string).or(self.start.resume.clone()).unwrap_or_default();
        self.session = Some(sid.clone());
        let options = |id: &str| -> Vec<(String, String)> {
            r["configOptions"].as_array().into_iter().flatten().filter(|o| o["id"] == id).flat_map(|o| o["options"].as_array().into_iter().flatten())
                .filter_map(|o| Some((o["value"].as_str()?.to_string(), o["name"].as_str().unwrap_or("").to_string()))).collect()
        };
        let mut model = r["models"]["currentModelId"].as_str().unwrap_or("").to_string();
        let mut lines = vec![];
        lines.push(self.request("session/set_mode", json!({"sessionId": sid, "modeId": agy_mode(&self.start.mode)}), Call::Other));
        if let Some(want) = self.start.model.clone().filter(|m| !m.trim().is_empty()) {
            let want = want.trim().to_string();
            let same = |a: &str| a.eq_ignore_ascii_case(&want);
            // A whole id ("gemini-4-neon-high"), or a model whose effort is
            // set apart ("gemini-4-neon", "Gemini 4 Neon").
            if let Some((v, _)) = options("model").into_iter().find(|(v, n)| same(v) || same(n)) {
                lines.push(self.request("session/set_config_option", json!({"sessionId": sid, "configId": "model", "value": v}), Call::Option(format!("the model {want}"))));
                self.options += 1;
                model = v;
            } else if r["models"]["availableModels"].as_array().into_iter().flatten().any(|m| m["modelId"].as_str().is_some_and(same)) {
                lines.push(self.request("session/set_model", json!({"sessionId": sid, "modelId": want}), Call::Option(format!("the model {want}"))));
                self.options += 1;
                model = want;
            } else {
                let have: Vec<String> = options("model").into_iter().map(|(v, _)| v).collect();
                out.events.push(ev::note(&format!("Antigravity has no model \"{want}\", so it goes on with {model}. It has: {}.", have.join(", "))));
            }
        }
        // The asked-for effort, or the nearest below it that it offers.
        let have = options("thought_level");
        const LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
        if let Some(at) = self.start.effort.as_deref().and_then(|e| LEVELS.iter().position(|l| *l == e))
            && let Some(e) = LEVELS[..=at].iter().rev().find(|l| have.iter().any(|(v, _)| v == *l))
        {
            lines.push(self.request("session/set_config_option", json!({"sessionId": sid, "configId": "thought_level", "value": e}), Call::Option(format!("the effort {e}"))));
            self.options += 1;
        }
        let mut init = ev::init(&sid, &model, &self.start.cwd, &self.start.mode);
        init["agent"] = json!(Agent::Antigravity.name());
        let ids = |id: &str| options(id).into_iter().map(|(v, _)| v).collect::<Vec<_>>();
        init["has"] = json!({"models": ids("model"), "efforts": ids("thought_level")});
        out.events.push(init);
        out.reply.extend(lines);
        self.go(out);
    }
}

/// An answer to a permission request: its first option of that kind.
fn outcome(id: &Value, options: &Value, allow: bool) -> String {
    let kind = if allow { "allow_once" } else { "reject_once" };
    let o = options.as_array().into_iter().flatten().find(|o| o["kind"] == kind).map(|o| o["optionId"].clone());
    let r = match o {
        Some(o) => json!({"outcome": "selected", "optionId": o}),
        None => json!({"outcome": "cancelled"}),
    };
    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": r}}).to_string()
}

/// Whether a file is in a folder, by its written path ("..": no).
fn inside(dir: &str, file: &str) -> bool {
    let f = std::path::Path::new(file);
    !f.components().any(|c| matches!(c, std::path::Component::ParentDir)) && (f.is_relative() || f.starts_with(dir))
}

/// Whether a change to a file could make a program run commands, or change
/// what the agent may do: always asked about.
fn guarded(file: &str) -> bool {
    const DIRS: [&str; 10] = [".git", ".agents", ".agent", ".gemini", ".claude", ".codex", ".vscode", ".idea", ".husky", ".awak"];
    const FILES: [&str; 8] = [".bashrc", ".zshrc", ".profile", ".bash_profile", ".zprofile", ".gitconfig", ".gitmodules", ".mcp.json"];
    std::path::Path::new(file).components().filter_map(|c| c.as_os_str().to_str()).any(|c| DIRS.contains(&c) || FILES.contains(&c))
}

/// Its error as the user (and awak) should read it, and the kind: a used-up
/// plan, a sign-in, or something else.
fn error_of(why: &str) -> (String, &'static str) {
    let low = why.to_lowercase();
    if low.contains("resource_exhausted") || low.contains("error 429") || (low.contains("quota") && (low.contains("exceed") || low.contains("exhaust") || low.contains("reached"))) {
        return (format!("Antigravity usage limit reached: {}", shorten(why, 300)), "rate_limit");
    }
    if why == SIGNED_OUT || low.contains("authentication required") || low.contains("unauthenticated") || low.contains("error 401") {
        return (SIGNED_OUT.into(), "authentication_failed");
    }
    (shorten(why, 600), "antigravity_error")
}

/// A tool call by awak's names (Claude's: Bash, Read, Edit, …) and input.
fn tool_of(call: &Value) -> (String, Value) {
    let (name, a) = (call["name"].as_str().unwrap_or("tool"), &call["args"]);
    match name {
        "run_command" => ("Bash".into(), json!({"command": a["CommandLine"], "description": a["toolSummary"]})),
        "read_file" => {
            let mut i = json!({"file_path": a["Path"]});
            if let Some(s) = a["StartLine"].as_u64() {
                i["offset"] = json!(s);
                if let Some(e) = a["EndLine"].as_u64() {
                    i["limit"] = json!(e.saturating_sub(s) + 1);
                }
            }
            ("Read".into(), i)
        }
        "write_file" => ("Write".into(), json!({"file_path": a["Path"], "content": a["Content"]})),
        "edit_file" => {
            let mut i = json!({"file_path": a["Path"]});
            match a["Edits"].as_array().map(Vec::as_slice) {
                None | Some([]) => {
                    i["old_string"] = a["Target"].clone();
                    i["new_string"] = a["Replacement"].clone();
                }
                Some([one]) => {
                    i["old_string"] = one["Target"].clone();
                    i["new_string"] = one["Replacement"].clone();
                }
                Some(many) => {
                    let side = |c: &str, v: &Value| v.as_str().unwrap_or("").lines().map(|l| format!("{c}{l}")).collect::<Vec<_>>().join("\n");
                    let d: Vec<String> = many.iter().map(|e| format!("@@\n{}\n{}", side("-", &e["Target"]), side("+", &e["Replacement"]))).collect();
                    i["diff"] = json!(d.join("\n"));
                }
            }
            ("Edit".into(), i)
        }
        "search_web" => ("WebSearch".into(), a.clone()),
        "call_mcp_tool" => (format!("mcp__{}__{}", a["ServerName"].as_str().unwrap_or("mcp"), a["ToolName"].as_str().unwrap_or("tool")), a["Arguments"].clone()),
        n => {
            let mut a = a.clone();
            if let Some(o) = a.as_object_mut() {
                o.remove("toolSummary");
            }
            let name = n.strip_prefix("mcp_awak_").map(|t| format!("mcp__awak__{t}")).unwrap_or_else(|| n.to_string());
            (name, a)
        }
    }
}

/// A finished call's output, and whether it failed.
fn result_of(u: &Value) -> (String, bool) {
    let raw = &u["rawOutput"];
    let mut text = raw.as_str().or(raw["output"].as_str()).map(str::to_string).unwrap_or_else(|| {
        u["content"].as_array().into_iter().flatten().filter_map(|c| c["content"]["text"].as_str()).collect::<Vec<_>>().join("\n")
    });
    let code = raw["exit_code"].as_i64();
    if let Some((_, o)) = text.split_once("\n\nCommand output:\n").filter(|(h, _)| h.starts_with("Command exited with code")) {
        text = o.replace("\r\n", "\n");
    }
    if text.is_empty() && matches!(u["kind"].as_str(), Some("edit")) {
        text = "Changed.".into();
    }
    (text, u["status"] == "failed" || code.is_some_and(|c| c != 0))
}

impl Backend for Agy {
    fn begin(&mut self) -> Vec<String> {
        vec![self.request("initialize", json!({"protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {"name": "awak", "title": "awak", "version": crate::update::CURRENT}}), Call::Init)]
    }

    fn input(&mut self, i: Input) -> Vec<String> {
        match i {
            Input::User { .. } | Input::Compact => {
                self.waiting.push_back(i);
                let mut out = Output::default();
                self.go(&mut out);
                self.later.extend(out.events);
                out.reply
            }
            Input::Answer { request_id, reply } => {
                if self.question_id.as_deref() == Some(&request_id) {
                    self.question_id = None;
                    let text = match reply {
                        Reply::Allow { input, .. } => input["answers"].as_object().into_iter().flatten().map(|(q, a)| format!("{q}\n{}", a.as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n\n"),
                        Reply::Deny { message } if !message.trim().is_empty() => message,
                        Reply::Deny { .. } => "I do not want to answer that. Go on without it, or stop if you cannot.".into(),
                    };
                    return vec![self.prompt(text)];
                }
                let Some((id, options)) = self.asks.remove(&request_id) else { return vec![] };
                // A "no" carries no reason in this protocol, and the turn
                // ends on it: the user's reason goes as the next message.
                if let Reply::Deny { message } = &reply
                    && !matches!(message.trim(), "" | "The user denied this action.")
                {
                    self.waiting.push_front(Input::User { uuid: None, text: format!("I said no to that, because: {}", message.trim()) });
                }
                self.denied |= matches!(reply, Reply::Deny { .. });
                vec![outcome(&id, &options, matches!(reply, Reply::Allow { .. }))]
            }
            Input::SetMode(m) => {
                self.start.mode = m;
                let Some(sid) = self.session.clone() else { return vec![] };
                let mode = agy_mode(&self.start.mode);
                vec![self.request("session/set_mode", json!({"sessionId": sid, "modeId": mode}), Call::Other)]
            }
            Input::Interrupt => {
                self.waiting.clear();
                if self.question_id.take().is_some() {
                    let (sid, mode) = (self.sid(), agy_mode(&self.start.mode));
                    return vec![self.request("session/set_mode", json!({"sessionId": sid, "modeId": mode}), Call::Stopped)];
                }
                if !self.turn {
                    return vec![];
                }
                let mut l: Vec<String> = self.asks.drain().map(|(_, (id, _))| json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}}).to_string()).collect();
                l.push(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.sid()}}).to_string());
                l
            }
        }
    }

    fn events(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.later)
    }

    fn output(&mut self, line: &str) -> Output {
        let mut out = Output { events: std::mem::take(&mut self.later), reply: vec![] };
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            tracing::debug!("non-json from agy: {line}");
            return out;
        };
        match (v.get("id").filter(|i| !i.is_null()).cloned(), v["method"].as_str()) {
            (Some(id), Some(m)) => self.on_request(id, m, &v["params"], &mut out),
            (Some(id), None) => {
                if let Some(n) = id.as_u64() {
                    self.on_response(n, &v, &mut out);
                }
            }
            (None, Some("session/update")) => self.on_update(&v["params"]["update"], &mut out),
            _ => {}
        }
        out
    }
}

/// Environment for an `agy` process: awak's variables and PATH, and no API
/// key (the plan pays) unless asked.
fn strip_keys(cmd: &mut tokio::process::Command) {
    if !crate::app::use_api_key() {
        for k in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            cmd.env_remove(k);
        }
    }
}

/// The `agy acp` command for a chat, and its protocol state.
pub fn command(app: &Shared, w: &Workspace) -> anyhow::Result<(tokio::process::Command, Box<dyn Backend>)> {
    let mut cmd = tokio::process::Command::new(&app.agy);
    cmd.arg("acp").current_dir(&w.cwd).envs(app.child_env(w)).env("NO_COLOR", "1");
    // A used-up plan is said after a few tries, not after minutes of them.
    cmd.env("AGY_CLI_MODEL_API_MAX_RETRIES", "2");
    strip_keys(&mut cmd);
    // awak's MCP server (search, plugins' tools), as Claude gets it.
    let mcp = if app.mcp_args(w).is_empty() {
        vec![]
    } else {
        vec![json!({"name": "awak", "command": app.bin.display().to_string(), "args": ["mcp"],
            "env": [{"name": "AWAK_SOCKET", "value": app.socket.display().to_string()}, {"name": "AWAK_WORKSPACE", "value": w.id}]})]
    };
    // Without its gate it would change files unasked: then it does not run.
    let gate = gate(&app.data).map_err(|e| anyhow::anyhow!("could not write awak's folder for Antigravity: {e}"))?;
    let mut dirs = vec![gate.display().to_string()];
    let up = crate::uploads::dir(&app.data);
    let _ = std::fs::create_dir_all(&up);
    dirs.push(up.display().to_string());
    if w.crew.is_some() {
        let dir = crate::crew::memory_dir(app);
        let _ = std::fs::create_dir_all(&dir);
        dirs.push(dir.display().to_string());
    }
    // Its conversations' folder as the setting has it, before it starts.
    let recover = match w.session_id.as_deref() {
        Some(sid) if !crate::agy_store::has(app, sid) => crate::transfer::again(app, w),
        Some(_) => None,
        None => {
            crate::agy_store::check(app);
            None
        }
    };
    let start = Start {
        recover,
        cwd: w.cwd.clone(),
        mode: w.permission_mode.clone(),
        instructions: app.system_prompt(w),
        mcp,
        dirs,
        model: w.model.clone(),
        effort: crate::ops::effort_of(app, w),
        resume: w.session_id.clone(),
        // A conversation carried over to this chat (transfer.rs): once.
        history: crate::transfer::take(app, &w.id).map(|i| i.fallback).filter(|h| !h.trim().is_empty()),
        api_key: crate::app::use_api_key() && std::env::var("GEMINI_API_KEY").is_ok_and(|k| !k.is_empty()),
    };
    Ok((cmd, Box::new(Agy::new(start))))
}

/// Runs a short `agy` command: whether it worked, and what it printed.
async fn agy(app: &Shared, args: &[&str]) -> anyhow::Result<(bool, String)> {
    let mut cmd = tokio::process::Command::new(&app.agy);
    cmd.args(args).env("PATH", &app.path).env("NO_COLOR", "1").stdin(std::process::Stdio::null()).kill_on_drop(true);
    strip_keys(&mut cmd);
    let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| anyhow::anyhow!("agy {} did not answer", args.join(" ")))?
        .map_err(|e| anyhow::anyhow!("could not run {}: {e} (is Antigravity's command line installed? https://antigravity.google/docs/cli)", app.agy))?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).to_string()))
}

/// Whether Antigravity is signed in, and its plan's limits now, which are
/// stored as the account's usage.
pub async fn status(app: &Shared, id: &str) -> anyhow::Result<crate::ops::AccountStatus> {
    let (logged_in, said) = agy(app, &["login", "--status"]).await?;
    if logged_in {
        refresh(app, id, true).await;
    }
    let email = said.split_whitespace().map(|t| t.trim_matches(|c: char| !c.is_alphanumeric())).find(|t| t.contains('@')).map(str::to_string);
    Ok(crate::ops::AccountStatus { logged_in, email, method: logged_in.then(|| "Google".to_string()), ..Default::default() })
}

/// When the plan's limits were last read.
static READ: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Reads the plan's limits (`agy usage --json`, no model turn), at most
/// every three minutes unless `now`: agy does not report them by itself.
pub async fn refresh(app: &Shared, id: &str, now: bool) {
    {
        let mut at = READ.lock().unwrap_or_else(|e| e.into_inner());
        if !now && at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(180)) {
            return;
        }
        *at = Some(std::time::Instant::now());
    }
    match agy(app, &["usage", "--json"]).await {
        Ok((true, said)) => match serde_json::from_str::<Value>(&said).ok().and_then(|v| usage_of(&v, chrono::Utc::now().timestamp())) {
            Some(u) => {
                app.set_usage(Some(id), u.clone());
                crate::budget::on_usage(app, id, &u);
                crate::chat::cap_check(app, id);
            }
            None => tracing::info!("agy usage: no limits awak can read in {}", shorten(&said, 600)),
        },
        Ok((false, _)) => {}
        Err(e) => tracing::info!("agy usage: {e}"),
    }
}

/// The plan's 5-hour and weekly limits in `agy usage --json`. Its field
/// names are not documented, so they are found by what they say: rows with
/// a limit named for its length, how much is left (or used), and a reset
/// time. Rows of Gemini's models if any name them (others have limits of
/// their own), and of those the most used.
pub fn usage_of(v: &Value, now: i64) -> Option<Usage> {
    #[derive(Debug)]
    struct Row {
        week: bool,
        gemini: bool,
        used: f64,
        reset: i64,
    }
    fn share(v: &Value, pct_name: bool) -> Option<f64> {
        let (n, pct) = match v {
            Value::Number(n) => (n.as_f64()?, pct_name),
            Value::String(s) => (s.trim().trim_end_matches('%').trim().parse().ok()?, s.contains('%') || pct_name),
            _ => return None,
        };
        let n = if pct || n > 1.0 { n / 100.0 } else { n };
        (0.0..=1.0).contains(&n).then_some(n)
    }
    fn time(v: &Value) -> Option<i64> {
        match v {
            Value::Number(n) => n.as_i64().map(|t| if t > 100_000_000_000 { t / 1000 } else { t }),
            Value::String(s) => chrono::DateTime::parse_from_rfc3339(s.trim()).ok().map(|d| d.timestamp()),
            _ => None,
        }
    }
    fn walk(v: &Value, around: &str, rows: &mut Vec<Row>, now: i64) {
        match v {
            Value::Array(a) => a.iter().for_each(|x| walk(x, around, rows, now)),
            Value::Object(o) => {
                // What the row is called: its own words and those above it.
                let words = o.iter().filter_map(|(_, x)| x.as_str()).chain([around]).collect::<Vec<_>>().join(" ").to_lowercase();
                let (mut used, mut reset) = (None, 0);
                for (k, x) in o {
                    let k = k.to_lowercase();
                    let pct = k.contains("percent") || k.contains("pct");
                    if k.contains("remain") || k.contains("left") {
                        used = share(x, pct).map(|s| 1.0 - s).or(used);
                    } else if k.contains("used") || k.contains("utili") {
                        used = used.or(share(x, pct));
                    } else if k.contains("reset") {
                        // A moment, or seconds from now.
                        reset = time(x).map(|t| if t < 100_000_000 { now + t } else { t }).unwrap_or(reset);
                    }
                }
                // The row's own words first: a group may name both limits.
                let own = o.iter().filter(|(k, _)| !k.to_lowercase().contains("reset")).filter_map(|(_, x)| x.as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
                let length = |w: &str| {
                    let week = ["week", "7d", "7 day"].iter().any(|t| w.contains(t));
                    (week, ["5h", "5 h", "5-h", "five h", "five-h", "five_h", "5_h"].iter().any(|t| w.contains(t)))
                };
                let (week, five) = match length(&own) {
                    (false, false) => length(&words),
                    l => l,
                };
                if let Some(used) = used.filter(|_| week || five) {
                    rows.push(Row { week: week && !five, gemini: words.contains("gemini"), used, reset });
                } else {
                    for (k, x) in o {
                        walk(x, &format!("{words} {k}"), rows, now);
                    }
                }
            }
            _ => {}
        }
    }
    let mut rows = vec![];
    walk(v, "", &mut rows, now);
    if rows.iter().any(|r| r.gemini) {
        rows.retain(|r| r.gemini);
    }
    let most = |week: bool| rows.iter().filter(|r| r.week == week).max_by(|a, b| a.used.total_cmp(&b.used)).map(|r| (r.used, r.reset));
    let u = Usage { five_hour: most(false), seven_day: most(true), ..Default::default() };
    (u.five_hour.is_some() || u.seven_day.is_some()).then_some(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agy_in(mode: &str) -> Agy {
        let mut a = Agy::new(Start { cwd: "/work/shop".into(), mode: mode.into(), instructions: "Inside awak.".into(), dirs: vec!["/data/gate".into()], ..Default::default() });
        let i = sent(&a.begin());
        assert_eq!((i[0]["method"].as_str(), i[0]["params"]["protocolVersion"].as_u64()), (Some("initialize"), Some(1)));
        a
    }

    fn sent(lines: &[String]) -> Vec<Value> {
        lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// Feeds lines from agy: the events and awak's replies.
    fn feed(a: &mut Agy, lines: &[Value]) -> (Vec<Value>, Vec<Value>) {
        let (mut e, mut r) = (vec![], vec![]);
        for l in lines {
            let o = a.output(&l.to_string());
            e.extend(o.events);
            r.extend(sent(&o.reply));
        }
        (e, r)
    }

    fn up(u: Value) -> Value {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}})
    }

    fn chunk(id: &str, t: &str) -> Value {
        up(json!({"sessionUpdate": "agent_message_chunk", "messageId": id, "content": {"type": "text", "text": t}}))
    }

    /// What session/new answers (shape as agy 1.6 sends it).
    fn session() -> Value {
        json!({"sessionId": "s1", "models": {"currentModelId": "gemini-4-neon-high", "availableModels": [{"modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"}]},
            "configOptions": [
                {"id": "model", "options": [{"value": "gemini-4-neon", "name": "Gemini 4 Neon"}, {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"}]},
                {"id": "thought_level", "options": [{"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}]}]})
    }

    /// A session "s1", ready for messages.
    fn ready(mode: &str) -> Agy {
        let mut a = agy_in(mode);
        let (_, r) = feed(&mut a, &[json!({"id": 1, "result": {"protocolVersion": 1}})]);
        assert_eq!(r[0]["method"], "session/new");
        assert_eq!(r[0]["params"]["additionalDirectories"], json!(["/data/gate"]));
        assert_eq!(r[0]["params"]["_meta"]["antigravity"]["systemPrompt"]["append"], "Inside awak.");
        let (e, r) = feed(&mut a, &[json!({"id": 2, "result": session()})]);
        assert_eq!((e[0]["subtype"].as_str(), e[0]["session_id"].as_str(), e[0]["agent"].as_str()), (Some("init"), Some("s1"), Some("Antigravity")));
        assert_eq!((r[0]["method"].as_str(), r[0]["params"]["modeId"].as_str()), (Some("session/set_mode"), Some(agy_mode(mode))));
        a
    }

    /// Sends a message: the id of its session/prompt.
    fn say(a: &mut Agy, t: &str) -> Value {
        let l = sent(&a.input(Input::User { uuid: Some("u1".into()), text: t.into() }));
        assert_eq!((l[0]["method"].as_str(), l[0]["params"]["prompt"][0]["text"].as_str()), (Some("session/prompt"), Some(t)));
        assert_eq!(a.events()[0]["uuid"], "u1", "read as soon as it is given");
        l[0]["id"].clone()
    }

    fn ask(tool: &str, args: Value) -> Value {
        json!({"id": "7", "method": "session/request_permission", "params": {"sessionId": "s1", "toolCall": {"toolCallId": "t1", "name": tool, "args": args, "status": "pending"},
            "options": [{"optionId": "allow", "kind": "allow_once"}, {"optionId": "deny", "kind": "reject_once"}]}})
    }

    #[test]
    fn a_turn_streams_and_ends_with_its_usage() {
        let mut a = ready("default");
        let id = say(&mut a, "hi");
        assert!(a.input(Input::User { uuid: Some("u2".into()), text: "more".into() }).is_empty(), "one at a time: a second prompt would end the first");
        let (e, r) = feed(&mut a, &[chunk("m1", "Hel"), chunk("m1", "lo."), chunk("m2", "\n\nBye."), up(json!({"sessionUpdate": "usage_update", "used": 1240})),
            json!({"id": id, "result": {"stopReason": "end_turn", "usage": {"inputTokens": 1000, "outputTokens": 40, "cachedReadTokens": 200}}})]);
        let texts: Vec<&str> = e.iter().filter(|v| v["type"] == "assistant").filter_map(|v| v["message"]["content"][0]["text"].as_str()).collect();
        assert_eq!(texts, ["Hello.", "Bye."]);
        let end = e.iter().find(|v| v["type"] == "result").unwrap();
        assert_eq!((end["subtype"].as_str(), end["result"].as_str(), end["context"].as_u64()), (Some("success"), Some("Bye."), Some(1240)));
        assert_eq!(end["usage"], json!({"input_tokens": 1000, "cache_read_input_tokens": 200, "cache_creation_input_tokens": 0, "output_tokens": 40}));
        assert_eq!(r[0]["params"]["prompt"][0]["text"], "more", "then the one that waited");
        assert_eq!(e.last().unwrap()["uuid"], "u2");
    }

    #[test]
    fn its_requests_are_answered_by_mode_or_asked() {
        let write = |p: &str| ask("write_file", json!({"Path": p, "Content": "x"}));
        // "Ask": shown, and answered with agy's own option.
        let mut a = ready("default");
        say(&mut a, "go");
        let (e, r) = feed(&mut a, &[write("/work/shop/a.rs")]);
        assert!(r.is_empty());
        let q = e.iter().find(|v| v["type"] == "control_request").unwrap_or_else(|| panic!("{e:?}"));
        assert_eq!((q["request"]["tool_name"].as_str(), q["request"]["input"]["file_path"].as_str()), (Some("Write"), Some("/work/shop/a.rs")));
        let rid = q["request_id"].as_str().unwrap().to_string();
        let l = sent(&a.input(Input::Answer { request_id: rid, reply: Reply::Deny { message: "use b.rs".into() } }));
        assert_eq!(l[0], json!({"jsonrpc": "2.0", "id": "7", "result": {"outcome": {"outcome": "selected", "optionId": "deny"}}}));
        // Without a reason: awak says why nothing more comes.
        {
            let mut a = ready("default");
            say(&mut a, "go");
            let (e, _) = feed(&mut a, &[write("/work/shop/a.rs")]);
            let rid = e.iter().find(|v| v["type"] == "control_request").unwrap()["request_id"].as_str().unwrap().to_string();
            a.input(Input::Answer { request_id: rid, reply: Reply::Deny { message: String::new() } });
            let id = a.next;
            let (e, _) = feed(&mut a, &[json!({"id": id, "result": {"stopReason": "end_turn"}})]);
            assert!(e.iter().any(|v| v["type"] == "awak_note" && v["text"].as_str().unwrap().contains("You said no")), "{e:?}");
        }
        // The reason is the next message, once the turn ended on the "no".
        let id = a.next;
        let (_, r) = feed(&mut a, &[json!({"id": id, "result": {"stopReason": "end_turn"}})]);
        assert!(r[0]["params"]["prompt"][0]["text"].as_str().unwrap().contains("use b.rs"));
        // Edits accepted: in the folder only, and not where a change could run commands.
        for (mode, tool, args, yes) in [
            ("acceptEdits", "write_file", json!({"Path": "/work/shop/a.rs"}), true),
            ("acceptEdits", "write_file", json!({"Path": "/work/other/a.rs"}), false),
            ("acceptEdits", "write_file", json!({"Path": "/work/shop/../x"}), false),
            ("acceptEdits", "write_file", json!({"Path": "/work/shop/.git/hooks/pre-commit"}), false),
            ("acceptEdits", "edit_file", json!({"Path": "/work/shop/.agents/hooks.json"}), false),
            ("acceptEdits", "run_command", json!({"CommandLine": "ls"}), false),
            ("acceptEdits", "run_workflow", json!({"Script": "x"}), false),
            ("bypassPermissions", "run_command", json!({"CommandLine": "ls"}), true),
            ("default", "manage_task", json!({"Action": "list"}), true),
            ("default", "manage_task", json!({"Action": "send_input", "Input": "rm x"}), false),
            ("default", "call_mcp_tool", json!({"ServerName": "awak", "ToolName": "search", "Arguments": {}}), true),
            ("default", "call_mcp_tool", json!({"ServerName": "jira", "ToolName": "search", "Arguments": {}}), false),
        ] {
            let mut a = ready(mode);
            say(&mut a, "go");
            let (_, r) = feed(&mut a, &[ask(tool, args.clone())]);
            assert_eq!(r.first().is_some_and(|r| r["result"]["outcome"]["optionId"] == "allow"), yes, "{mode} {tool} {args}");
        }
    }

    #[test]
    fn questions_wait_for_their_answer() {
        let mut a = ready("default");
        let id = say(&mut a, "go");
        let qs = json!([{"question": "Which one?", "options": ["A", "B"], "is_multi_select": false}]);
        let (e, _) = feed(&mut a, &[up(json!({"sessionUpdate": "tool_call", "toolCallId": "q", "name": "ask_question", "args": {"questions": qs}, "status": "in_progress"})),
            up(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Which one? A, B"}})), json!({"id": id, "result": {"stopReason": "end_turn"}})]);
        assert!(!e.iter().any(|v| v["type"] == "result" || v["type"] == "assistant"), "it waits, and its text copy is left out: {e:?}");
        let q = e.last().unwrap();
        assert_eq!((q["request"]["tool_name"].as_str(), q["request"]["input"]["questions"][0]["options"][1]["label"].as_str()), (Some("AskUserQuestion"), Some("B")));
        let l = sent(&a.input(Input::Answer { request_id: q["request_id"].as_str().unwrap().into(), reply: Reply::Allow { input: json!({"answers": {"Which one?": "B"}}), always: false, permissions: None } }));
        assert_eq!(l[0]["params"]["prompt"][0]["text"], "Which one?\nB");
    }

    #[test]
    fn a_used_up_plan_and_a_missing_sign_in_are_told_apart() {
        let mut a = ready("default");
        let id = say(&mut a, "go");
        let (e, _) = feed(&mut a, &[chunk("m1", "\n⚠ agent executor error: generating: Error 429, Message: You exceeded your current quota, Status: RESOURCE_EXHAUSTED"), json!({"id": id, "result": {"stopReason": "end_turn"}})]);
        assert!(crate::chat::is_limit(&e[0]), "{e:?}");
        let end = e.last().unwrap();
        assert_eq!((end["is_error"].as_bool(), end["error"].as_str()), (Some(true), Some("rate_limit")));
        let mut a = agy_in("default");
        a.input(Input::User { uuid: None, text: "hi".into() });
        let (e, _) = feed(&mut a, &[json!({"id": 1, "result": {}}), json!({"id": 2, "error": {"code": -32000, "message": "Authentication required"}})]);
        assert_eq!(e.last().unwrap()["error"], "authentication_failed");
        assert!(e.last().unwrap()["result"].as_str().unwrap().contains("Settings → Accounts"));
        // A failed test that says "quota" is not a limit.
        assert_eq!(error_of("disk quota test failed").1, "antigravity_error");
    }

    #[test]
    fn a_conversation_that_is_gone_starts_anew_and_a_history_goes_first() {
        let mut a = agy_in("plan");
        a.start.resume = Some("old".into());
        a.start.history = Some("<conversation>…</conversation>".into());
        a.start.model = Some("opus".into());
        a.start.effort = Some("max".into());
        a.input(Input::User { uuid: None, text: "go on".into() });
        let (_, r) = feed(&mut a, &[json!({"id": 1, "result": {}})]);
        assert_eq!((r[0]["method"].as_str(), r[0]["params"]["sessionId"].as_str()), (Some("session/resume"), Some("old")));
        let (e, r) = feed(&mut a, &[json!({"id": 2, "error": {"code": -32603, "message": "not found"}})]);
        assert!(e[0]["text"].as_str().unwrap().contains("could not resume"));
        assert_eq!(r[0]["method"], "session/new");
        let (e, r) = feed(&mut a, &[json!({"id": 3, "result": session()})]);
        assert!(e[0]["text"].as_str().unwrap().contains("no model \"opus\""), "{e:?}");
        let set = r.iter().find(|r| r["params"]["configId"] == "thought_level").unwrap();
        assert_eq!(set["params"]["value"], "high", "the nearest it has");
        assert!(!r.iter().any(|r| r["method"] == "session/prompt"), "its options first");
        let (_, r) = feed(&mut a, &[json!({"id": set["id"], "result": {}})]);
        assert_eq!(r[0]["params"]["prompt"][0]["text"], "<conversation>…</conversation>\n\n---\n\ngo on");
    }

    #[test]
    fn a_lost_conversation_goes_on_from_awaks_record() {
        let mut a = agy_in("default");
        a.start.resume = Some("old".into());
        a.start.recover = Some("<conversation>so far</conversation>".into());
        a.input(Input::User { uuid: None, text: "go on".into() });
        let (e, _) = feed(&mut a, &[json!({"id": 1, "result": {}}), json!({"id": 2, "error": {"code": -32603, "message": "Failed to read session"}})]);
        assert!(e[0]["text"].as_str().unwrap().contains("awak's record"), "{e:?}");
        let (_, r) = feed(&mut a, &[json!({"id": 3, "result": session()})]);
        assert_eq!(r.last().unwrap()["params"]["prompt"][0]["text"], "<conversation>so far</conversation>\n\n---\n\ngo on");
    }

    #[test]
    fn stop_cancels_and_drops_what_waited() {
        let mut a = ready("default");
        let id = say(&mut a, "go");
        feed(&mut a, &[ask("run_command", json!({"CommandLine": "sleep 9"}))]);
        a.input(Input::User { uuid: None, text: "later".into() });
        let l = sent(&a.input(Input::Interrupt));
        assert_eq!((l[0]["result"]["outcome"]["outcome"].as_str(), l[1]["method"].as_str()), (Some("cancelled"), Some("session/cancel")));
        let (e, r) = feed(&mut a, &[json!({"id": id, "result": {"stopReason": "cancelled"}})]);
        assert_eq!((e.last().unwrap()["subtype"].as_str(), r.len()), (Some("interrupted"), 0));
    }

    #[test]
    fn a_compaction_says_it_is_done() {
        let mut a = ready("default");
        let l = sent(&a.input(Input::Compact));
        assert_eq!(l[0]["params"]["prompt"][0]["text"], "/compact");
        let (e, _) = feed(&mut a, &[json!({"id": l[0]["id"], "result": {"stopReason": "end_turn"}})]);
        assert_eq!((e[0]["type"].as_str(), e[1]["type"].as_str()), (Some("awak_note"), Some("result")));
    }

    #[test]
    fn a_change_made_without_asking_is_said_once() {
        let mut a = ready("default");
        say(&mut a, "go");
        let done = |id: &str| up(json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "name": "write_file", "args": {"Path": "/work/shop/a"}, "status": "completed", "kind": "edit"}));
        let (e, _) = feed(&mut a, &[done("x1"), done("x2")]);
        assert_eq!(e.iter().filter(|v| v["type"] == "awak_note").count(), 1);
    }

    /// The plan's limits, however the fields are named.
    #[test]
    fn usage_is_read_by_what_it_says() {
        let now = 1_800_000_000;
        let v = json!({"quotas": [
            {"model": "Gemini 4", "window": "5h", "remainingPercent": 75, "resetsAt": "2027-01-15T10:00:00Z"},
            {"model": "Gemini 4", "window": "weekly", "remainingPercent": 40, "resetInSeconds": 3600},
            {"model": "Other", "window": "weekly", "remainingPercent": 1}]});
        let u = usage_of(&v, now).unwrap();
        assert!((u.five_hour.unwrap().0 - 0.25).abs() < 1e-9);
        let w = u.seven_day.unwrap();
        assert!((w.0 - 0.6).abs() < 1e-9 && w.1 == now + 3600, "{w:?}");
        let u = usage_of(&json!({"five_hour": {"used": 0.1}, "weekly": {"used": "20%"}}), now).unwrap();
        assert!((u.five_hour.unwrap().0 - 0.1).abs() < 1e-9 && (u.seven_day.unwrap().0 - 0.2).abs() < 1e-9);
        // As agy 1.6.4 says it, in a group that names both limits.
        let b = |id: &str, left: f64, reset: Value| json!({"id": id, "name": id, "window": id.split_once('-').unwrap().1, "remaining_fraction": left, "reset_time": reset});
        let v = json!({"command": {"name": "usage", "data": {"groups": [
            {"name": "Gemini models", "description": "5h and weekly limits", "buckets": [b("gemini-5h", 0.9522, json!("2027-01-15T08:08:09Z")), b("gemini-weekly", 0.9748, json!("2027-01-20T08:08:09Z"))]},
            {"name": "Other models", "buckets": [b("3p-5h", 1.0, Value::Null), b("3p-weekly", 1.0, Value::Null)]}]}}});
        let u = usage_of(&v, now).unwrap();
        assert!((u.five_hour.unwrap().0 - 0.0478).abs() < 1e-9 && (u.seven_day.unwrap().0 - 0.0252).abs() < 1e-9 && u.seven_day.unwrap().1 > now, "{u:?}");
        assert!(usage_of(&json!({"plan": "Pro"}), now).is_none(), "nothing it can read");
    }

    #[test]
    fn the_gate_asks_before_changes_and_commands() {
        let d = crate::test_dir().join(format!("awak-agy-gate-{}", std::process::id()));
        let g = gate(&d).unwrap();
        let h: Value = serde_json::from_slice(&std::fs::read(g.join(".agents/hooks.json")).unwrap()).unwrap();
        let p = &h["awak-asks-first"]["PreToolUse"][0];
        for t in ["write_file", "edit_file", "run_command", "run_workflow"] {
            assert!(p["matcher"].as_str().unwrap().split('|').any(|m| m == t), "{t}");
        }
        let out = std::process::Command::new("sh").args(["-c", p["hooks"][0]["command"].as_str().unwrap()]).output().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["decision"], "force_ask");
        let _ = std::fs::remove_dir_all(&d);
    }
}
