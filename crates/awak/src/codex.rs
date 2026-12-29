//! Codex as a chat's agent: `codex app-server` (JSON-RPC over stdio, one
//! JSON object per line), translated to and from awak's agent events
//! (agent.rs), so chat.rs runs a Codex chat as it runs a Claude one.
//!
//! One app-server process per running chat: initialize, then start a
//! thread (or resume the chat's, by its id, kept as the chat's session id),
//! then a turn per message. Its approval requests become awak's permission
//! cards; its token and plan reports become the chat's usage. Each Codex
//! account is a `CODEX_HOME` folder with its own login and threads.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Value, json};

use crate::agent::{Backend, Input, Output, Reply, ev};
use crate::app::{Shared, Usage, Workspace, shorten};

/// The Codex command: AWAK_CODEX, else `codex` on the PATH awak gives its
/// agents, else where installers put it (bun, npm, Homebrew).
pub fn find(path: &str) -> String {
    if let Ok(c) = std::env::var("AWAK_CODEX")
        && !c.trim().is_empty()
    {
        return c;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let dirs = path.split(':').map(str::to_string).chain(
        [".bun/bin", ".local/bin", ".npm-global/bin"].iter().map(|d| format!("{home}/{d}")).chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]),
    );
    for d in dirs.filter(|d| !d.is_empty()) {
        let p = std::path::Path::new(&d).join("codex");
        if p.is_file() {
            return p.display().to_string();
        }
    }
    "codex".into()
}

/// Codex's approval policy and sandbox for awak's permission mode: "Ask
/// before acting" asks before anything that is not a known read, like
/// Claude's default; bypass asks nothing and runs outside the sandbox.
pub fn policy(mode: &str) -> (&'static str, &'static str) {
    match mode {
        "acceptEdits" | "auto" => ("on-request", "workspace-write"),
        "bypassPermissions" => ("never", "danger-full-access"),
        _ => ("untrusted", "read-only"),
    }
}

/// A sandbox mode as turn/start takes it.
fn sandbox_policy(sandbox: &str) -> Value {
    match sandbox {
        "workspace-write" => json!({"type": "workspaceWrite"}),
        "danger-full-access" => json!({"type": "dangerFullAccess"}),
        _ => json!({"type": "readOnly"}),
    }
}

/// What a Linux user is told when Codex's sandbox cannot start.
pub const SANDBOX_HELP: &str = "Codex's sandbox could not start: on Linux it uses bubblewrap, which needs unprivileged user \
namespaces, and this system restricts them (Ubuntu does by default). Commands Codex runs inside its sandbox fail until they \
are allowed. To allow them (it needs an administrator), either run `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0` \
(until the next restart; put `kernel.apparmor_restrict_unprivileged_userns=0` in a file in /etc/sysctl.d/ to keep it), or give \
bwrap an AppArmor profile that allows `userns`. Or set this chat to \"Bypass all checks\", which runs Codex without its sandbox.";

/// Chats told about the sandbox already (once each per run of awak).
static SANDBOX_TOLD: std::sync::LazyLock<std::sync::Mutex<HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// Whether text Codex printed says its sandbox could not start.
pub fn sandbox_failed(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("bwrap:") || t.contains("bubblewrap") || (t.contains("namespace") && (t.contains("operation not permitted") || t.contains("permission denied")))
}

/// How a thread starts: where, how it asks, what it is told, awak's tools.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// The chat's id (for notes told once per chat).
    pub workspace: String,
    pub cwd: String,
    /// awak's permission mode (ops::MODES).
    pub mode: String,
    /// awak's system prompt, as Codex's developer instructions.
    pub instructions: String,
    /// Codex config overrides: awak's MCP server, writable folders.
    pub config: Value,
    pub model: Option<String>,
    /// The thread to resume (the chat's session id).
    pub resume: Option<String>,
    /// A conversation carried over from another agent or account
    /// (transfer.rs), put into the new thread before anything else.
    pub inject: Option<Inject>,
}

/// A conversation to put into a new thread: Responses API items, and the
/// brief the chat's next message gets instead if Codex refuses them.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Inject {
    pub items: Vec<Value>,
    pub fallback: String,
}

/// Token counts as Codex reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tokens {
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
}

impl Tokens {
    fn of(v: &Value) -> Tokens {
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        Tokens { input: n("inputTokens"), cached: n("cachedInputTokens"), cache_write: n("cacheWriteInputTokens"), output: n("outputTokens") }
    }

    fn minus(self, b: Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(b.input),
            cached: self.cached.saturating_sub(b.cached),
            cache_write: self.cache_write.saturating_sub(b.cache_write),
            output: self.output.saturating_sub(b.output),
        }
    }

    /// As Claude reports usage: input not read from the cache, cache reads
    /// and writes, output.
    fn claude(self) -> Value {
        json!({"input_tokens": self.input.saturating_sub(self.cached + self.cache_write), "cache_read_input_tokens": self.cached,
               "cache_creation_input_tokens": self.cache_write, "output_tokens": self.output})
    }
}

/// A request awak sent, waiting for its answer.
enum Call {
    Init,
    Thread { resume: bool },
    Inject,
    Turn,
    /// A message added to the running turn: if Codex will not take it, it
    /// starts the next turn instead.
    Steer(Input),
    Other,
}

/// What Codex asked awak (an approval, a question), by awak's request id.
struct Ask {
    id: Value,
    method: String,
    params: Value,
}

/// The protocol state of one `codex app-server` process.
pub struct Codex {
    start: Start,
    next: u64,
    calls: HashMap<u64, Call>,
    thread: Option<String>,
    /// The running turn, once Codex said its id.
    turn: Option<String>,
    /// A turn/start sent, its turn not started yet.
    starting: bool,
    /// Inputs that wait for the thread to start.
    waiting: VecDeque<Input>,
    /// Messages that wait for the running turn to end.
    after: VecDeque<Input>,
    asks: HashMap<String, Ask>,
    /// Items by id (a file change, for its approval).
    items: HashMap<String, Value>,
    /// The turn's last reply.
    reply: String,
    /// The turn's error: (message, awak's kind).
    error: Option<(String, String)>,
    total: Tokens,
    base: Tokens,
    last: Tokens,
    /// Messages given to Codex, oldest first, until it says it took them.
    given: VecDeque<String>,
    /// awak changed the permission mode: each turn says it.
    mode_changed: bool,
    /// The carried-over conversation is being put in: messages wait.
    injecting: bool,
    /// It was refused: the next message carries this brief instead.
    fallback: Option<String>,
}

impl Codex {
    pub fn new(start: Start) -> Codex {
        Codex {
            start,
            next: 0,
            calls: HashMap::new(),
            thread: None,
            turn: None,
            starting: false,
            waiting: VecDeque::new(),
            after: VecDeque::new(),
            asks: HashMap::new(),
            items: HashMap::new(),
            reply: String::new(),
            error: None,
            total: Tokens::default(),
            base: Tokens::default(),
            last: Tokens::default(),
            given: VecDeque::new(),
            mode_changed: false,
            injecting: false,
            fallback: None,
        }
    }

    fn request(&mut self, method: &str, params: Value, call: Call) -> String {
        self.next += 1;
        self.calls.insert(self.next, call);
        json!({"id": self.next, "method": method, "params": params}).to_string()
    }

    fn thread_params(&self) -> Value {
        let (approval, sandbox) = policy(&self.start.mode);
        let mut p = json!({"cwd": self.start.cwd, "approvalPolicy": approval, "sandbox": sandbox,
            "developerInstructions": self.start.instructions, "config": self.start.config});
        if let Some(m) = self.start.model.as_deref().filter(|m| !m.trim().is_empty()) {
            p["model"] = json!(m);
        }
        p
    }

    fn open_thread(&mut self) -> String {
        match self.start.resume.clone() {
            Some(id) => {
                let mut p = self.thread_params();
                p["threadId"] = json!(id);
                p["excludeTurns"] = json!(true);
                self.request("thread/resume", p, Call::Thread { resume: true })
            }
            None => {
                let p = self.thread_params();
                self.request("thread/start", p, Call::Thread { resume: false })
            }
        }
    }

    fn start_turn(&mut self, uuid: Option<String>, text: String) -> String {
        let thread = self.thread.clone().unwrap_or_default();
        let mut p = json!({"threadId": thread, "input": [{"type": "text", "text": text, "text_elements": []}]});
        if let Some(u) = &uuid {
            p["clientUserMessageId"] = json!(u);
            self.given.push_back(u.clone());
        }
        if self.mode_changed {
            let (approval, sandbox) = policy(&self.start.mode);
            p["approvalPolicy"] = json!(approval);
            p["sandboxPolicy"] = sandbox_policy(sandbox);
        }
        self.starting = true;
        self.request("turn/start", p, Call::Turn)
    }

    /// A user message: a new turn, or added to the running one.
    fn message(&mut self, i: Input) -> Vec<String> {
        let Input::User { uuid, text } = i.clone() else { return vec![] };
        if self.thread.is_none() || self.injecting {
            self.waiting.push_back(i);
            return vec![];
        }
        // The carried-over conversation was refused: its brief goes first.
        let text = match self.fallback.take() {
            Some(b) => format!("(From awak: this chat moved here from another agent or account; its conversation could not be carried over, so here is what was said in it so far, as awak has it.)\n\n{b}\n\n---\n\n{text}"),
            None => text,
        };
        let i = Input::User { uuid: uuid.clone(), text: text.clone() };
        match self.turn.clone() {
            Some(turn) => {
                let thread = self.thread.clone().unwrap_or_default();
                let mut p = json!({"threadId": thread, "expectedTurnId": turn, "input": [{"type": "text", "text": text, "text_elements": []}]});
                if let Some(u) = &uuid {
                    p["clientUserMessageId"] = json!(u);
                    self.given.push_back(u.clone());
                }
                vec![self.request("turn/steer", p, Call::Steer(i))]
            }
            None if self.starting => {
                self.after.push_back(i);
                vec![]
            }
            None => vec![self.start_turn(uuid, text)],
        }
    }

    /// A note told once per chat (the sandbox).
    fn sandbox_note(&self, out: &mut Output) {
        if SANDBOX_TOLD.lock().unwrap().insert(self.start.workspace.clone()) {
            out.events.push(ev::note(SANDBOX_HELP));
        }
    }

    fn answer(&mut self, request_id: &str, reply: Reply) -> Vec<String> {
        let Some(ask) = self.asks.remove(request_id) else { return vec![] };
        let result = match ask.method.as_str() {
            "item/permissions/requestApproval" => match &reply {
                Reply::Allow { always, .. } => json!({"permissions": ask.params["permissions"], "scope": if *always { "session" } else { "turn" }}),
                Reply::Deny { .. } => json!({"permissions": {}}),
            },
            "item/tool/requestUserInput" => {
                // awak's question card answers by question text.
                let answers: serde_json::Map<String, Value> = match &reply {
                    Reply::Allow { input, .. } => ask.params["questions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|q| {
                            let a = input["answers"][q["question"].as_str()?].as_str()?;
                            Some((q["id"].as_str()?.to_string(), json!({"answers": a.split(", ").collect::<Vec<_>>()})))
                        })
                        .collect(),
                    Reply::Deny { .. } => Default::default(),
                };
                json!({"answers": answers})
            }
            _ => json!({"decision": match &reply {
                Reply::Allow { always: true, .. } => "acceptForSession",
                Reply::Allow { .. } => "accept",
                Reply::Deny { .. } => "decline",
            }}),
        };
        vec![json!({"id": ask.id, "result": result}).to_string()]
    }

    fn on_response(&mut self, id: u64, v: &Value, out: &mut Output) {
        let Some(call) = self.calls.remove(&id) else { return };
        let err = v.get("error").filter(|e| !e.is_null());
        match call {
            Call::Init => {
                if let Some(e) = err {
                    out.events.push(ev::error(&format!("Codex could not start: {}", e["message"].as_str().unwrap_or("no reason given")), "codex_error"));
                    return;
                }
                out.reply.push(json!({"method": "initialized"}).to_string());
                let open = self.open_thread();
                out.reply.push(open);
            }
            Call::Thread { resume } => {
                if let Some(e) = err {
                    let why = e["message"].as_str().unwrap_or("no reason given");
                    if resume {
                        // Gone from this account (moved, cleaned up): a new one.
                        out.events.push(ev::note(&format!(
                            "Codex could not resume this conversation ({}): a new one starts, and Codex does not remember the earlier messages (they are still here to read).",
                            shorten(why, 160)
                        )));
                        self.start.resume = None;
                        let open = self.open_thread();
                        out.reply.push(open);
                    } else {
                        out.events.push(ev::error(&format!("Codex could not start a conversation: {why}"), "codex_error"));
                        out.events.push(json!({"type": "result", "subtype": "error_during_execution", "result": why, "is_error": true, "num_turns": 0}));
                    }
                    return;
                }
                let t = &v["result"]["thread"];
                let tid = t["id"].as_str().unwrap_or("").to_string();
                let model = v["result"]["model"].as_str().or(t["model"].as_str()).unwrap_or("").to_string();
                self.thread = Some(tid.clone());
                out.events.push(ev::init(&tid, &model, &self.start.cwd, &self.start.mode));
                // A new thread for a chat that moved here: its conversation
                // first, then what waits.
                if !resume && let Some(inj) = self.start.inject.take() {
                    self.injecting = true;
                    self.fallback = Some(inj.fallback).filter(|f| !f.trim().is_empty());
                    let l = self.request("thread/inject_items", json!({"threadId": tid, "items": inj.items}), Call::Inject);
                    out.reply.push(l);
                    return;
                }
                while let Some(i) = self.waiting.pop_front() {
                    let lines = self.input(i);
                    out.reply.extend(lines);
                }
            }
            Call::Inject => {
                self.injecting = false;
                match err {
                    Some(e) => out.events.push(ev::note(&format!(
                        "Codex did not take the conversation carried over ({}): it gets a brief of the chat's recent messages with the next message instead.",
                        shorten(e["message"].as_str().unwrap_or("no reason given"), 200)
                    ))),
                    None => self.fallback = None,
                }
                while let Some(i) = self.waiting.pop_front() {
                    let lines = self.input(i);
                    out.reply.extend(lines);
                }
            }
            Call::Turn => {
                if let Some(e) = err {
                    self.starting = false;
                    let why = e["message"].as_str().unwrap_or("Codex did not start the turn").to_string();
                    out.events.push(ev::error(&why, "codex_error"));
                    out.events.push(json!({"type": "result", "subtype": "error_during_execution", "result": why, "is_error": true, "num_turns": 1}));
                    self.next_turn(out);
                } else if let Some(t) = v["result"]["turn"]["id"].as_str() {
                    self.begin_turn(t);
                }
            }
            Call::Steer(i) => {
                if err.is_some() {
                    // Not taken into this turn (it ended meanwhile): the next.
                    if let Input::User { uuid: Some(u), .. } = &i {
                        self.given.retain(|x| x != u);
                    }
                    if self.turn.is_none() && !self.starting {
                        let lines = self.message(i);
                        out.reply.extend(lines);
                    } else {
                        self.after.push_back(i);
                    }
                }
            }
            Call::Other => {}
        }
    }

    fn begin_turn(&mut self, id: &str) {
        if self.turn.as_deref() != Some(id) {
            self.turn = Some(id.to_string());
            self.starting = false;
            self.base = self.total;
            self.reply.clear();
            self.error = None;
        }
    }

    /// A message waiting for the turn's end starts the next one.
    fn next_turn(&mut self, out: &mut Output) {
        if let Some(Input::User { uuid, text }) = self.after.pop_front() {
            let l = self.start_turn(uuid, text);
            out.reply.push(l);
        }
    }

    fn on_request(&mut self, id: Value, method: &str, p: &Value, out: &mut Output) {
        let rid = format!("codex-{}", id.as_str().map(str::to_string).unwrap_or_else(|| id.to_string()));
        let perm = |tool: &str, input: Value, desc: Option<&str>| ev::permission(&rid, tool, input, desc);
        let event = match method {
            "item/commandExecution/requestApproval" | "execCommandApproval" => {
                let full = p["command"].as_str().map(str::to_string).or_else(|| p["command"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))).unwrap_or_default();
                Some(perm("Bash", json!({"command": inner_command(&full, &p["commandActions"]), "cwd": p["cwd"]}), p["reason"].as_str()))
            }
            "item/fileChange/requestApproval" | "applyPatchApproval" => {
                let changes = self.items.get(p["itemId"].as_str().unwrap_or("")).map(|i| i["changes"].clone()).unwrap_or(p["fileChanges"].clone());
                Some(perm("Edit", file_input(&changes), p["reason"].as_str()))
            }
            "item/permissions/requestApproval" => Some(perm("Permissions", json!({"permissions": p["permissions"], "cwd": p["cwd"]}), p["reason"].as_str())),
            "item/tool/requestUserInput" => {
                let qs: Vec<Value> = p["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|q| json!({"question": q["question"], "header": q["header"], "multiSelect": false,
                        "options": q["options"].as_array().into_iter().flatten().map(|o| json!({"label": o["label"], "description": o["description"]})).collect::<Vec<_>>()}))
                    .collect();
                Some(perm("AskUserQuestion", json!({"questions": qs}), None))
            }
            "mcpServer/elicitation/request" => {
                // A form from an MCP server: not something awak can show.
                out.reply.push(json!({"id": id, "result": {"action": "decline"}}).to_string());
                None
            }
            _ => {
                out.reply.push(json!({"id": id, "error": {"code": -32601, "message": format!("awak does not handle {method}")}}).to_string());
                None
            }
        };
        if let Some(e) = event {
            self.asks.insert(rid, Ask { id, method: method.to_string(), params: p.clone() });
            out.events.push(e);
        }
    }

    fn on_item(&mut self, started: bool, item: &Value, out: &mut Output) {
        let id = item["id"].as_str().unwrap_or("");
        match (item["type"].as_str().unwrap_or(""), started) {
            ("userMessage", true) => {
                // Codex took a message: the one awak gave it with this id, else
                // the oldest it was given.
                let u = item["clientId"].as_str().map(str::to_string).or_else(|| self.given.front().cloned());
                if let Some(u) = u {
                    self.given.retain(|x| *x != u);
                    out.events.push(ev::taken(&u));
                }
            }
            ("reasoning", true) => out.events.push(ev::block_start("thinking", None)),
            ("agentMessage", false) => {
                let text = item["text"].as_str().unwrap_or("");
                if !text.trim().is_empty() {
                    self.reply = text.to_string();
                    out.events.push(ev::text(text, self.last.claude()));
                }
            }
            ("commandExecution", true) => {
                let full = item["command"].as_str().unwrap_or("");
                out.events.push(ev::tool_use(id, "Bash", json!({"command": inner_command(full, &item["commandActions"])})));
            }
            ("commandExecution", false) => {
                let output = item["aggregatedOutput"].as_str().unwrap_or("");
                let status = item["status"].as_str().unwrap_or("");
                let failed = status != "completed" || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                if failed && sandbox_failed(output) {
                    self.sandbox_note(out);
                }
                let text = if output.is_empty() && status == "declined" { "Not allowed: the user declined this command.".to_string() } else { output.to_string() };
                out.events.push(ev::tool_result(id, &text, failed));
            }
            ("fileChange", true) => {
                self.items.insert(id.to_string(), item.clone());
                out.events.push(ev::tool_use(id, "Edit", file_input(&item["changes"])));
            }
            ("fileChange", false) => {
                self.items.remove(id);
                let status = item["status"].as_str().unwrap_or("");
                let paths: Vec<&str> = item["changes"].as_array().into_iter().flatten().filter_map(|c| c["path"].as_str()).collect();
                let ok = status == "completed";
                let text = if ok { format!("Changed {}", paths.join(", ")) } else { format!("Not changed ({status}): {}", paths.join(", ")) };
                out.events.push(ev::tool_result(id, &text, !ok));
            }
            ("mcpToolCall", true) => {
                let name = format!("mcp__{}__{}", item["server"].as_str().unwrap_or("mcp"), item["tool"].as_str().unwrap_or("tool"));
                out.events.push(ev::tool_use(id, &name, item["arguments"].clone()));
            }
            ("mcpToolCall", false) => {
                let err = item["error"]["message"].as_str();
                let text = match err {
                    Some(e) => e.to_string(),
                    None => item["result"]["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|c| c["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                };
                out.events.push(ev::tool_result(id, &text, err.is_some()));
            }
            ("webSearch", true) => out.events.push(ev::tool_use(id, "WebSearch", json!({"query": item["query"]}))),
            ("webSearch", false) => out.events.push(ev::tool_result(id, &format!("Searched the web: {}", item["query"].as_str().unwrap_or("")), false)),
            ("contextCompaction", false) => out.events.push(ev::note("Codex compacted the conversation.")),
            _ => {}
        }
    }

    fn on_notification(&mut self, method: &str, p: &Value, out: &mut Output) {
        match method {
            "turn/started" => {
                if let Some(t) = p["turn"]["id"].as_str() {
                    self.begin_turn(t);
                }
            }
            "item/started" => self.on_item(true, &p["item"], out),
            "item/completed" => self.on_item(false, &p["item"], out),
            "item/agentMessage/delta" => {
                if let Some(d) = p["delta"].as_str() {
                    out.events.push(ev::text_delta(d));
                }
            }
            "thread/tokenUsage/updated" => {
                let u = &p["tokenUsage"];
                self.total = Tokens::of(&u["total"]);
                self.last = Tokens::of(&u["last"]);
                // A resumed thread says its total before any turn of this
                // process: none of it is this turn's.
                if self.turn.is_none() && !self.starting {
                    self.base = self.total;
                }
            }
            "account/rateLimits/updated" => {
                if let Some(u) = usage_of(&p["rateLimits"]) {
                    out.events.push(json!({"type": "rate_limit_event", "usage": u}));
                }
            }
            "error" => {
                if p["willRetry"] == true {
                    return;
                }
                let e = &p["error"];
                let text = e["message"].as_str().unwrap_or("Codex ran into an error").to_string();
                let info = e["codexErrorInfo"].as_str().unwrap_or("");
                let kind = match info {
                    "usageLimitExceeded" => "rate_limit",
                    "unauthorized" => "authentication_failed",
                    _ => "codex_error",
                };
                if info == "sandboxError" || sandbox_failed(&text) {
                    self.sandbox_note(out);
                }
                // The plan's limit, said so that awak knows it as one.
                let text = if kind == "rate_limit" && !text.to_lowercase().contains("limit") { format!("Codex usage limit reached: {text}") } else { text };
                self.error = Some((text.clone(), kind.to_string()));
                out.events.push(ev::error(&text, kind));
            }
            "turn/completed" => {
                let t = &p["turn"];
                let status = t["status"].as_str().unwrap_or("completed");
                let used = self.total.minus(self.base);
                self.base = self.total;
                let (text, kind) = match (&self.error, status) {
                    (Some((e, k)), _) => (e.clone(), k.clone()),
                    (None, "completed") => (self.reply.clone(), String::new()),
                    (None, _) => (t["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| self.reply.clone()), String::new()),
                };
                let is_error = status != "completed" || self.error.is_some();
                let subtype = match status {
                    "completed" if !is_error => "success",
                    "interrupted" => "interrupted",
                    _ => "error_during_execution",
                };
                let mut r = json!({"type": "result", "subtype": subtype, "result": text, "is_error": is_error,
                    "usage": used.claude(), "duration_ms": t["durationMs"], "num_turns": 1, "context": self.last.input + self.last.output});
                if !kind.is_empty() {
                    r["error"] = json!(kind);
                }
                out.events.push(r);
                self.turn = None;
                self.starting = false;
                self.error = None;
                self.asks.clear();
                self.next_turn(out);
            }
            "configWarning" | "warning" => {
                let said = format!("{} {}", p["summary"].as_str().unwrap_or(""), p["message"].as_str().unwrap_or(""));
                if sandbox_failed(&said) {
                    self.sandbox_note(out);
                }
            }
            "mcpServer/startupStatus/updated" if p["name"] == "awak" && p["status"] == "failed" => {
                out.events.push(ev::note(&format!("awak's tools (its MCP server) did not start in Codex: {}", p["error"].as_str().unwrap_or("no reason given"))));
            }
            _ => {}
        }
    }
}

impl Backend for Codex {
    fn begin(&mut self) -> Vec<String> {
        vec![self.request(
            "initialize",
            json!({"clientInfo": {"name": "awak", "title": "awak", "version": crate::update::CURRENT}, "capabilities": {"experimentalApi": true}}),
            Call::Init,
        )]
    }

    fn input(&mut self, i: Input) -> Vec<String> {
        match i {
            Input::User { .. } => self.message(i),
            Input::Answer { request_id, reply } => self.answer(&request_id, reply),
            Input::SetMode(m) => {
                self.start.mode = m;
                self.mode_changed = true;
                vec![]
            }
            Input::Interrupt => match (self.thread.clone(), self.turn.clone()) {
                (Some(thread), Some(turn)) => {
                    // What waited for this turn is not to start after it.
                    self.after.clear();
                    vec![self.request("turn/interrupt", json!({"threadId": thread, "turnId": turn}), Call::Other)]
                }
                _ => vec![],
            },
            Input::Compact => match self.thread.clone() {
                Some(thread) => vec![self.request("thread/compact/start", json!({"threadId": thread}), Call::Other)],
                None => vec![],
            },
        }
    }

    fn output(&mut self, line: &str) -> Output {
        let mut out = Output::default();
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            tracing::debug!("non-json from codex: {line}");
            return out;
        };
        match (v.get("id").filter(|i| !i.is_null()).cloned(), v["method"].as_str()) {
            (Some(id), Some(m)) => self.on_request(id, m, &v["params"], &mut out),
            (Some(id), None) => {
                if let Some(n) = id.as_u64() {
                    self.on_response(n, &v, &mut out);
                }
            }
            (None, Some(m)) => self.on_notification(m, &v["params"], &mut out),
            (None, None) => {}
        }
        out
    }
}

/// The command a user would recognise: what Codex runs inside its
/// `bash -lc '…'` (its one parsed action), else the whole line.
pub fn inner_command(full: &str, actions: &Value) -> String {
    if let Some([one]) = actions.as_array().map(Vec::as_slice)
        && let Some(c) = one["command"].as_str().filter(|c| !c.trim().is_empty())
    {
        return c.to_string();
    }
    for prefix in ["/bin/bash -lc ", "bash -lc ", "/bin/sh -c ", "sh -c "] {
        if let Some(rest) = full.strip_prefix(prefix) {
            let r = rest.trim();
            if r.len() >= 2 && r.starts_with('\'') && r.ends_with('\'') {
                return r[1..r.len() - 1].to_string();
            }
            if r.len() >= 2 && r.starts_with('"') && r.ends_with('"') {
                return r[1..r.len() - 1].replace("\\\"", "\"");
            }
            return r.to_string();
        }
    }
    full.to_string()
}

/// A file change as an Edit's input: its file(s) and the diff.
fn file_input(changes: &Value) -> Value {
    let list: Vec<&Value> = changes.as_array().into_iter().flatten().collect();
    let paths: Vec<&str> = list.iter().filter_map(|c| c["path"].as_str()).collect();
    let diff: String = list.iter().filter_map(|c| c["diff"].as_str()).collect::<Vec<_>>().join("\n");
    json!({"file_path": paths.join(", "), "diff": shorten(&diff, 4000)})
}

/// A plan's limits as Codex reports them (account/rateLimits): each window
/// with its length, whatever it is. Two windows: the shorter is awak's
/// short one. One: the long one if it is a day or more (the Free plan's 30
/// days), else the short one.
pub fn usage_of(rl: &Value) -> Option<Usage> {
    let mut wins: Vec<(u32, f64, i64)> = ["primary", "secondary"]
        .iter()
        .filter_map(|k| {
            let w = &rl[*k];
            let used = w["usedPercent"].as_f64()?;
            Some((w["windowDurationMins"].as_u64().unwrap_or(0) as u32, (used / 100.0).clamp(0.0, 1.0), w["resetsAt"].as_i64().unwrap_or(0)))
        })
        .collect();
    wins.sort_by_key(|w| w.0);
    let mins = |m: u32| (m > 0).then_some(m);
    let mut u = Usage::default();
    match wins.as_slice() {
        [] => return None,
        [one] if one.0 >= 1440 => {
            u.seven_day = Some((one.1, one.2));
            u.long_mins = mins(one.0);
        }
        [one] => {
            u.five_hour = Some((one.1, one.2));
            u.short_mins = mins(one.0);
        }
        [short, long, ..] => {
            u.five_hour = Some((short.1, short.2));
            u.seven_day = Some((long.1, long.2));
            u.short_mins = mins(short.0);
            u.long_mins = mins(long.0);
        }
    }
    // Claude's lengths are left unsaid (the defaults).
    if u.short_mins == Some(300) {
        u.short_mins = None;
    }
    if u.long_mins == Some(10_080) {
        u.long_mins = None;
    }
    Some(u)
}

/// Environment for a Codex process on an account: its CODEX_HOME, awak's
/// variables, and no API key (the account's plan pays) unless asked.
fn env(app: &Shared, account: Option<&str>) -> Vec<(String, String)> {
    let mut e = app.account_env(account);
    e.push(("PATH".into(), format!("{}:{}", app.bin.parent().map(|p| p.display().to_string()).unwrap_or_default(), app.path)));
    e.push(("NO_COLOR".into(), "1".into()));
    e
}

fn strip_keys(cmd: &mut tokio::process::Command) {
    if !crate::app::use_api_key() {
        for k in ["OPENAI_API_KEY", "CODEX_API_KEY"] {
            cmd.env_remove(k);
        }
    }
}

/// The app-server command for a chat, and its protocol state.
pub fn command(app: &Shared, w: &Workspace) -> anyhow::Result<(tokio::process::Command, Box<dyn Backend>)> {
    let mut cmd = tokio::process::Command::new(&app.codex);
    cmd.arg("app-server").current_dir(&w.cwd).envs(app.child_env(w)).envs(env(app, w.account.as_deref()));
    strip_keys(&mut cmd);
    let mut config = json!({});
    // awak's MCP server (search, plugins' tools), as Claude gets it.
    if !app.mcp_args(w).is_empty() {
        config["mcp_servers"] = json!({"awak": {"command": app.bin.display().to_string(), "args": ["mcp"],
            "env": {"AWAK_SOCKET": app.socket.display().to_string(), "AWAK_WORKSPACE": w.id}}});
    }
    // Crew members write their memory there (when the sandbox lets it write).
    if w.crew.is_some() {
        let dir = crate::crew::memory_dir(app);
        let _ = std::fs::create_dir_all(&dir);
        config["sandbox_workspace_write"] = json!({"writable_roots": [dir.display().to_string()]});
    }
    let start = Start {
        workspace: w.id.clone(),
        cwd: w.cwd.clone(),
        mode: w.permission_mode.clone(),
        instructions: app.system_prompt(w),
        config,
        model: w.model.clone(),
        resume: w.session_id.clone(),
        // A conversation carried over to this chat (ops::move_account): once.
        inject: crate::transfer::take(app, &w.id),
    };
    Ok((cmd, Box::new(Codex::new(start))))
}

/// A thread as `thread/read` gives it (its turns and their items), read
/// with a short-lived app-server on the account that has it. Blocking, for
/// an account move (ops::move_account), which waits for it.
pub fn read_thread(app: &Shared, account: &str, thread: &str) -> anyhow::Result<Value> {
    use std::io::{BufRead, Write};
    let mut cmd = std::process::Command::new(&app.codex);
    cmd.arg("app-server")
        .envs(env(app, Some(account)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    if !crate::app::use_api_key() {
        for k in ["OPENAI_API_KEY", "CODEX_API_KEY"] {
            cmd.env_remove(k);
        }
    }
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("could not run {}: {e}", app.codex))?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l)
                && tx.send(v).is_err()
            {
                break;
            }
        }
    });
    fn call(stdin: &mut std::process::ChildStdin, rx: &std::sync::mpsc::Receiver<Value>, id: u64, method: &str, params: Value) -> anyhow::Result<Value> {
        writeln!(stdin, "{}", json!({"id": id, "method": method, "params": params}))?;
        stdin.flush()?;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            let v = rx.recv_timeout(left).map_err(|_| anyhow::anyhow!("Codex did not answer {method}"))?;
            if v["id"].as_u64() == Some(id) && v.get("method").is_none() {
                if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                    anyhow::bail!("{}", e["message"].as_str().unwrap_or("Codex said no"));
                }
                return Ok(v["result"].clone());
            }
        }
    }
    let result = (|| {
        call(&mut stdin, &rx, 1, "initialize", json!({"clientInfo": {"name": "awak", "title": "awak", "version": crate::update::CURRENT}, "capabilities": {"experimentalApi": true}}))?;
        writeln!(stdin, "{}", json!({"method": "initialized"}))?;
        Ok(call(&mut stdin, &rx, 2, "thread/read", json!({"threadId": thread, "includeTurns": true}))?["thread"].clone())
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// A short-lived app-server on an account, for its login, sign-in state
/// and plan limits.
struct Session {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    next: u64,
    /// Notifications read while waiting for an answer.
    seen: VecDeque<Value>,
}

impl Session {
    async fn open(app: &Shared, account: &str) -> anyhow::Result<Session> {
        use tokio::io::AsyncBufReadExt;
        let mut cmd = tokio::process::Command::new(&app.codex);
        cmd.arg("app-server")
            .envs(env(app, Some(account)))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        strip_keys(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("could not run {}: {e} (is Codex installed?)", app.codex))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("no stdin"))?;
        let lines = tokio::io::BufReader::new(child.stdout.take().ok_or_else(|| anyhow::anyhow!("no stdout"))?).lines();
        let mut s = Session { child, stdin, lines, next: 0, seen: VecDeque::new() };
        s.call("initialize", json!({"clientInfo": {"name": "awak", "title": "awak", "version": crate::update::CURRENT}, "capabilities": {"experimentalApi": true}})).await?;
        s.send(json!({"method": "initialized"})).await?;
        Ok(s)
    }

    async fn send(&mut self, v: Value) -> anyhow::Result<()> {
        use tokio::io::AsyncWriteExt;
        self.stdin.write_all(format!("{v}\n").as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn read(&mut self) -> anyhow::Result<Value> {
        loop {
            let l = self.lines.next_line().await?.ok_or_else(|| anyhow::anyhow!("Codex stopped"))?;
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                return Ok(v);
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next += 1;
        let id = self.next;
        self.send(json!({"id": id, "method": method, "params": params})).await?;
        let wait = async {
            loop {
                let v = self.read().await?;
                if v["id"].as_u64() == Some(id) && v.get("method").is_none() {
                    if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                        anyhow::bail!("{}", e["message"].as_str().unwrap_or("Codex said no"));
                    }
                    return Ok(v["result"].clone());
                }
                if v.get("method").is_some() && v.get("id").is_none() {
                    self.seen.push_back(v);
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), wait).await.map_err(|_| anyhow::anyhow!("Codex did not answer {method}"))?
    }

    /// Waits for a notification.
    async fn notification(&mut self, method: &str) -> anyhow::Result<Value> {
        if let Some(i) = self.seen.iter().position(|v| v["method"] == method) {
            return Ok(self.seen.remove(i).unwrap_or_default()["params"].clone());
        }
        loop {
            let v = self.read().await?;
            if v["method"] == method && v.get("id").is_none() {
                return Ok(v["params"].clone());
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Whether a Codex account is signed in (its email and plan), and its plan
/// limits now, which are stored as the account's usage.
pub async fn status(app: &Shared, id: &str) -> anyhow::Result<crate::ops::AccountStatus> {
    let mut s = Session::open(app, id).await?;
    let a = s.call("account/read", json!({})).await?;
    let acct = &a["account"];
    let signed_in = acct.is_object();
    if signed_in
        && let Ok(r) = s.call("account/rateLimits/read", json!({})).await
        && let Some(u) = usage_of(&r["rateLimits"])
    {
        app.set_usage(Some(id), u);
    }
    let plan = acct["planType"].as_str().map(|p| format!("ChatGPT {p}"));
    Ok(crate::ops::AccountStatus {
        logged_in: signed_in,
        email: acct["email"].as_str().map(str::to_string),
        method: plan.or_else(|| acct["type"].as_str().map(str::to_string)),
        ..Default::default()
    })
}

/// A Codex sign-in waiting for the user: the link to open and the code to
/// enter there.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct Login {
    pub url: String,
    pub code: String,
}

/// Sign-ins in progress, by account: the app-server that waits for the
/// user to finish it.
static LOGINS: std::sync::LazyLock<tokio::sync::Mutex<HashMap<String, Session>>> = std::sync::LazyLock::new(Default::default);

/// Starts a Codex sign-in with a device code (no browser on this machine
/// needed): the link and the code to show the user. login_wait finishes it.
pub async fn login_start(app: &Shared, id: &str) -> anyhow::Result<Login> {
    let a = app.account(Some(id)).filter(|a| a.agent == crate::agent::Agent::Codex).ok_or_else(|| anyhow::anyhow!("no such Codex account"))?;
    let dir = crate::ops::expand(if a.config_dir.trim().is_empty() { "~/.codex" } else { a.config_dir.trim() });
    std::fs::create_dir_all(&dir)?;
    let mut s = Session::open(app, id).await?;
    let r = s.call("account/login/start", json!({"type": "chatgptDeviceCode"})).await?;
    let login = Login { url: r["verificationUrl"].as_str().unwrap_or("").to_string(), code: r["userCode"].as_str().unwrap_or("").to_string() };
    if login.url.is_empty() || login.code.is_empty() {
        anyhow::bail!("Codex did not give a sign-in link");
    }
    LOGINS.lock().await.insert(id.to_string(), s);
    Ok(login)
}

/// Waits (up to the code's 15 minutes) for a sign-in started with
/// login_start to finish: Ok(()) once the account is signed in.
pub async fn login_wait(app: &Shared, id: &str) -> anyhow::Result<()> {
    let Some(mut s) = LOGINS.lock().await.remove(id) else { anyhow::bail!("no sign-in is waiting for this account") };
    let done = tokio::time::timeout(std::time::Duration::from_secs(15 * 60), s.notification("account/login/completed")).await;
    drop(s);
    match done {
        Ok(Ok(p)) if p["success"] == true => {
            let _ = status(app, id).await;
            Ok(())
        }
        Ok(Ok(p)) => anyhow::bail!("{}", p["error"].as_str().unwrap_or("the sign-in did not finish")),
        Ok(Err(e)) => Err(e),
        Err(_) => anyhow::bail!("the sign-in code expired"),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Agent;

    fn start(resume: Option<&str>) -> Start {
        Start {
            workspace: format!("w-{}", uuid::Uuid::new_v4()),
            cwd: "/work/shop".into(),
            mode: "default".into(),
            instructions: "You are running inside awak.".into(),
            config: json!({"mcp_servers": {"awak": {"command": "/bin/awak", "args": ["mcp"]}}}),
            model: None,
            resume: resume.map(str::to_string),
            inject: None,
        }
    }

    fn sent(lines: &[String]) -> Vec<Value> {
        lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// Feeds lines from Codex; all the events and replies.
    fn feed(c: &mut Codex, lines: &[Value]) -> Output {
        let mut all = Output::default();
        for l in lines {
            let o = c.output(&l.to_string());
            all.events.extend(o.events);
            all.reply.extend(o.reply);
        }
        all
    }

    /// Starts a thread "th-1" on a fresh translator: (it, its replies so far).
    fn ready(resume: Option<&str>) -> Codex {
        let mut c = Codex::new(start(resume));
        let init = sent(&c.begin());
        assert_eq!(init[0]["method"], "initialize");
        assert_eq!(init[0]["params"]["capabilities"]["experimentalApi"], true);
        let o = feed(&mut c, &[json!({"id": 1, "result": {"userAgent": "codex"}})]);
        let r = sent(&o.reply);
        assert_eq!(r[0], json!({"method": "initialized"}));
        let opened = &r[1];
        let o = feed(&mut c, &[json!({"id": opened["id"], "result": {"thread": {"id": "th-1", "model": "gpt-test"}}})]);
        assert_eq!(o.events[0]["subtype"], "init");
        c
    }

    fn turn_done(status: &str) -> Value {
        json!({"method": "turn/completed", "params": {"threadId": "th-1", "turn": {"id": "tu-1", "status": status, "durationMs": 1200, "error": null}}})
    }

    /// A message before the thread is up waits for it; the reply streams,
    /// is kept, and ends the turn with its tokens in Claude's terms.
    #[test]
    fn a_turn_streams_and_ends_with_its_usage() {
        let mut c = Codex::new(start(None));
        c.begin();
        let o = feed(&mut c, &[json!({"id": 1, "result": {}})]);
        let open = sent(&o.reply)[1].clone();
        assert_eq!(open["method"], "thread/start");
        let p = &open["params"];
        assert_eq!((p["cwd"].as_str(), p["approvalPolicy"].as_str(), p["sandbox"].as_str()), (Some("/work/shop"), Some("untrusted"), Some("read-only")));
        assert_eq!(p["developerInstructions"], "You are running inside awak.");
        assert_eq!(p["config"]["mcp_servers"]["awak"]["args"], json!(["mcp"]), "awak's own tools");
        // Not up yet: the message waits.
        assert!(c.input(Input::User { uuid: Some("u1".into()), text: "say ok".into() }).is_empty());
        let o = feed(&mut c, &[json!({"id": open["id"], "result": {"thread": {"id": "th-1", "model": "gpt-test"}}})]);
        assert_eq!((o.events[0]["session_id"].as_str(), o.events[0]["model"].as_str()), (Some("th-1"), Some("gpt-test")));
        let turn = sent(&o.reply)[0].clone();
        assert_eq!(turn["method"], "turn/start");
        assert_eq!((turn["params"]["threadId"].as_str(), turn["params"]["clientUserMessageId"].as_str()), (Some("th-1"), Some("u1")));
        assert_eq!(turn["params"]["input"][0]["text"], "say ok");
        let o = feed(&mut c, &[
            json!({"id": turn["id"], "result": {"turn": {"id": "tu-1", "status": "inProgress"}}}),
            json!({"method": "turn/started", "params": {"turn": {"id": "tu-1"}}}),
            json!({"method": "item/started", "params": {"item": {"type": "userMessage", "id": "m0", "clientId": "u1", "content": []}}}),
            json!({"method": "item/started", "params": {"item": {"type": "reasoning", "id": "r1"}}}),
            json!({"method": "item/agentMessage/delta", "params": {"itemId": "m1", "delta": "o"}}),
            json!({"method": "item/agentMessage/delta", "params": {"itemId": "m1", "delta": "k"}}),
            json!({"method": "item/completed", "params": {"item": {"type": "agentMessage", "id": "m1", "text": "ok", "phase": "final_answer"}}}),
            json!({"method": "thread/tokenUsage/updated", "params": {"tokenUsage": {"total": {"inputTokens": 1000, "cachedInputTokens": 800, "cacheWriteInputTokens": 0, "outputTokens": 20},
                "last": {"inputTokens": 1000, "cachedInputTokens": 800, "outputTokens": 20}}}}),
            turn_done("completed"),
        ]);
        let types: Vec<&str> = o.events.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["user", "stream_event", "stream_event", "stream_event", "assistant", "result"]);
        assert_eq!((o.events[0]["isReplay"].as_bool(), o.events[0]["uuid"].as_str()), (Some(true), Some("u1")), "taken");
        assert_eq!(o.events[1]["event"]["content_block"]["type"], "thinking");
        assert_eq!(o.events[2]["event"]["delta"]["text"], "o");
        assert_eq!(o.events[4]["message"]["content"][0]["text"], "ok");
        let r = &o.events[5];
        assert_eq!((r["subtype"].as_str(), r["result"].as_str(), r["is_error"].as_bool()), (Some("success"), Some("ok"), Some(false)));
        assert_eq!(r["usage"], json!({"input_tokens": 200, "cache_read_input_tokens": 800, "cache_creation_input_tokens": 0, "output_tokens": 20}));
        assert_eq!(r["duration_ms"], 1200);
        // The next turn counts only its own tokens.
        let t2 = sent(&c.input(Input::User { uuid: Some("u2".into()), text: "again".into() }))[0].clone();
        let o = feed(&mut c, &[
            json!({"id": t2["id"], "result": {"turn": {"id": "tu-2"}}}),
            json!({"method": "thread/tokenUsage/updated", "params": {"tokenUsage": {"total": {"inputTokens": 2100, "cachedInputTokens": 1800, "outputTokens": 30}, "last": {}}}}),
            json!({"method": "turn/completed", "params": {"turn": {"id": "tu-2", "status": "completed"}}}),
        ]);
        assert_eq!(o.events[0]["usage"]["output_tokens"], 10);
        assert_eq!(o.events[0]["usage"]["cache_read_input_tokens"], 1000);
    }

    /// Codex's approvals are awak's permission cards; each answer goes back
    /// as Codex's decision.
    #[test]
    fn approvals_become_permission_cards() {
        let mut c = ready(None);
        c.input(Input::User { uuid: None, text: "write hello.txt".into() });
        let cmd = "/bin/bash -lc \"printf 'hi' > hello.txt && cat hello.txt\"";
        let o = feed(&mut c, &[
            json!({"method": "turn/started", "params": {"turn": {"id": "tu-1"}}}),
            json!({"method": "item/started", "params": {"item": {"type": "commandExecution", "id": "exec-1", "command": cmd, "commandActions": [{"type": "unknown", "command": "printf 'hi' > hello.txt && cat hello.txt"}]}}}),
            json!({"method": "item/commandExecution/requestApproval", "id": 0, "params": {"itemId": "exec-1", "command": cmd, "cwd": "/work/shop",
                "commandActions": [{"type": "unknown", "command": "printf 'hi' > hello.txt && cat hello.txt"}]}}),
        ]);
        assert_eq!(o.events[0]["message"]["content"][0]["name"], "Bash");
        assert_eq!(o.events[0]["message"]["content"][0]["input"]["command"], "printf 'hi' > hello.txt && cat hello.txt", "the command as written, not its bash -lc");
        let req = &o.events[1];
        assert_eq!((req["type"].as_str(), req["request"]["subtype"].as_str(), req["request"]["tool_name"].as_str()), (Some("control_request"), Some("can_use_tool"), Some("Bash")));
        assert_eq!(req["request_id"], "codex-0");
        let answer = |c: &mut Codex, rid: &str, reply: Reply| sent(&c.input(Input::Answer { request_id: rid.into(), reply }));
        let allow = |always| Reply::Allow { input: json!({}), always, permissions: None };
        assert_eq!(answer(&mut c, "codex-0", allow(false)), [json!({"id": 0, "result": {"decision": "accept"}})]);
        assert!(answer(&mut c, "codex-0", allow(false)).is_empty(), "answered once");
        // Always: for the session; Deny: declined (the turn goes on).
        feed(&mut c, &[json!({"method": "item/commandExecution/requestApproval", "id": 1, "params": {"command": "rm x", "commandActions": []}})]);
        assert_eq!(answer(&mut c, "codex-1", allow(true))[0]["result"]["decision"], "acceptForSession");
        feed(&mut c, &[json!({"method": "item/commandExecution/requestApproval", "id": 2, "params": {"command": "rm y", "commandActions": []}})]);
        assert_eq!(answer(&mut c, "codex-2", Reply::Deny { message: "no".into() })[0]["result"]["decision"], "decline");
        // A file change: an Edit of its file, with the diff.
        let o = feed(&mut c, &[
            json!({"method": "item/started", "params": {"item": {"type": "fileChange", "id": "fc-1", "status": "inProgress",
                "changes": [{"path": "/work/shop/a.txt", "kind": {"type": "add"}, "diff": "+hello"}]}}}),
            json!({"method": "item/fileChange/requestApproval", "id": 3, "params": {"itemId": "fc-1", "threadId": "th-1", "turnId": "tu-1"}}),
        ]);
        let req = &o.events[1]["request"];
        assert_eq!((req["tool_name"].as_str(), req["input"]["file_path"].as_str(), req["input"]["diff"].as_str()), (Some("Edit"), Some("/work/shop/a.txt"), Some("+hello")));
        assert_eq!(answer(&mut c, "codex-3", allow(false))[0]["result"]["decision"], "accept");
        // More permissions: granted for the turn, or for the session.
        feed(&mut c, &[json!({"method": "item/permissions/requestApproval", "id": 4, "params": {"permissions": {"network": {"enabled": true}}, "reason": "fetch a crate"}})]);
        assert_eq!(answer(&mut c, "codex-4", allow(true))[0]["result"], json!({"permissions": {"network": {"enabled": true}}, "scope": "session"}));
        // A question: awak's question card, answered by question text.
        let o = feed(&mut c, &[json!({"method": "item/tool/requestUserInput", "id": 5, "params": {"questions": [{"id": "q1", "header": "Env", "question": "Which environment?",
            "options": [{"label": "staging", "description": "safe"}, {"label": "prod", "description": "live"}]}]}})]);
        let q = &o.events[0]["request"];
        assert_eq!((q["tool_name"].as_str(), q["input"]["questions"][0]["options"][1]["label"].as_str()), (Some("AskUserQuestion"), Some("prod")));
        let a = answer(&mut c, "codex-5", Reply::Allow { input: json!({"answers": {"Which environment?": "staging"}}), always: false, permissions: None });
        assert_eq!(a[0]["result"], json!({"answers": {"q1": {"answers": ["staging"]}}}));
        // Anything else Codex asks is refused, not left hanging.
        let o = feed(&mut c, &[json!({"method": "item/tool/call", "id": 6, "params": {}})]);
        assert!(o.events.is_empty());
        assert_eq!(sent(&o.reply)[0]["error"]["code"], -32601);
        // A declined command's result says so; the turn's end clears what was asked.
        let o = feed(&mut c, &[json!({"method": "item/completed", "params": {"item": {"type": "commandExecution", "id": "exec-2", "status": "declined", "aggregatedOutput": null, "exitCode": null}}})]);
        assert_eq!((o.events[0]["message"]["content"][0]["is_error"].as_bool(), o.events[0]["message"]["content"][0]["content"].as_str()), (Some(true), Some("Not allowed: the user declined this command.")));
    }

    /// A chat's thread is resumed by its id (the chat's session id); a
    /// thread Codex no longer has starts a new one, said in the chat. The
    /// resumed thread's earlier tokens are not this turn's.
    #[test]
    fn resume_and_its_fallback() {
        let mut c = Codex::new(start(Some("th-old")));
        c.begin();
        let open = sent(&feed(&mut c, &[json!({"id": 1, "result": {}})]).reply)[1].clone();
        assert_eq!(open["method"], "thread/resume");
        assert_eq!((open["params"]["threadId"].as_str(), open["params"]["excludeTurns"].as_bool()), (Some("th-old"), Some(true)));
        assert_eq!(open["params"]["developerInstructions"], "You are running inside awak.", "told again: a new process");
        let o = feed(&mut c, &[
            json!({"id": open["id"], "result": {"thread": {"id": "th-old"}, "model": "gpt-test"}}),
            json!({"method": "thread/tokenUsage/updated", "params": {"tokenUsage": {"total": {"inputTokens": 50000, "cachedInputTokens": 40000, "outputTokens": 900}, "last": {}}}}),
        ]);
        assert_eq!(o.events[0]["session_id"], "th-old");
        c.input(Input::User { uuid: None, text: "what did we do?".into() });
        let o = feed(&mut c, &[
            json!({"method": "turn/started", "params": {"turn": {"id": "tu-9"}}}),
            json!({"method": "thread/tokenUsage/updated", "params": {"tokenUsage": {"total": {"inputTokens": 51000, "cachedInputTokens": 40500, "outputTokens": 950}, "last": {}}}}),
            json!({"method": "turn/completed", "params": {"turn": {"id": "tu-9", "status": "completed"}}}),
        ]);
        assert_eq!(o.events.last().unwrap()["usage"]["output_tokens"], 50);
        // Gone: a new thread, and the chat is told.
        let mut c = Codex::new(start(Some("th-gone")));
        c.begin();
        let open = sent(&feed(&mut c, &[json!({"id": 1, "result": {}})]).reply)[1].clone();
        let o = feed(&mut c, &[json!({"id": open["id"], "error": {"code": -32600, "message": "no rollout found for thread id th-gone"}})]);
        assert!(o.events[0]["text"].as_str().unwrap().starts_with("Codex could not resume this conversation"));
        let again = sent(&o.reply)[0].clone();
        assert_eq!(again["method"], "thread/start");
        let o = feed(&mut c, &[json!({"id": again["id"], "result": {"thread": {"id": "th-new"}}})]);
        assert_eq!(o.events[0]["session_id"], "th-new", "the chat's session moves to the new thread");
    }

    /// A message while Codex works on a step joins the turn (turn/steer);
    /// if Codex will not take it there, it starts the next turn.
    #[test]
    fn a_message_mid_turn_steers_or_waits() {
        let mut c = ready(None);
        c.input(Input::User { uuid: Some("u1".into()), text: "build it".into() });
        // Before Codex says the turn's id: it waits for the turn.
        assert!(c.input(Input::User { uuid: Some("u2".into()), text: "early".into() }).is_empty());
        feed(&mut c, &[json!({"method": "turn/started", "params": {"turn": {"id": "tu-1"}}})]);
        let steer = sent(&c.input(Input::User { uuid: Some("u3".into()), text: "also run the tests".into() }))[0].clone();
        assert_eq!(steer["method"], "turn/steer");
        assert_eq!((steer["params"]["expectedTurnId"].as_str(), steer["params"]["clientUserMessageId"].as_str()), (Some("tu-1"), Some("u3")));
        let o = feed(&mut c, &[json!({"id": steer["id"], "error": {"code": 1, "message": "turn not steerable"}}), turn_done("completed")]);
        let next = sent(&o.reply);
        assert_eq!(next.len(), 1, "one turn at a time");
        assert_eq!((next[0]["method"].as_str(), next[0]["params"]["input"][0]["text"].as_str()), (Some("turn/start"), Some("early")));
        let o = feed(&mut c, &[json!({"method": "turn/started", "params": {"turn": {"id": "tu-2"}}}), json!({"method": "turn/completed", "params": {"turn": {"id": "tu-2", "status": "completed"}}})]);
        assert_eq!(sent(&o.reply)[0]["params"]["input"][0]["text"], "also run the tests");
    }

    /// Stop interrupts the turn; the mode changes from the next turn; the
    /// plan's limit and sign-in errors are said so awak knows them.
    #[test]
    fn stop_mode_and_errors() {
        let mut c = ready(None);
        assert!(c.input(Input::Interrupt).is_empty(), "nothing to stop");
        c.input(Input::User { uuid: None, text: "go".into() });
        feed(&mut c, &[json!({"method": "turn/started", "params": {"turn": {"id": "tu-1"}}})]);
        let i = sent(&c.input(Input::Interrupt))[0].clone();
        assert_eq!((i["method"].as_str(), i["params"]["turnId"].as_str()), (Some("turn/interrupt"), Some("tu-1")));
        let r = feed(&mut c, &[turn_done("interrupted")]).events.pop().unwrap();
        assert_eq!((r["subtype"].as_str(), r["is_error"].as_bool()), (Some("interrupted"), Some(true)));
        assert!(c.input(Input::SetMode("bypassPermissions".into())).is_empty());
        let t = sent(&c.input(Input::User { uuid: None, text: "go on".into() }))[0].clone();
        assert_eq!((t["params"]["approvalPolicy"].as_str(), t["params"]["sandboxPolicy"]["type"].as_str()), (Some("never"), Some("dangerFullAccess")));
        feed(&mut c, &[json!({"method": "turn/started", "params": {"turn": {"id": "tu-2"}}})]);
        let o = feed(&mut c, &[
            json!({"method": "error", "params": {"willRetry": true, "error": {"message": "stream disconnected, retrying"}}}),
            json!({"method": "error", "params": {"willRetry": false, "error": {"message": "You've hit your usage limit. Upgrade to Plus or try again later.", "codexErrorInfo": "usageLimitExceeded"}}}),
            json!({"method": "turn/completed", "params": {"turn": {"id": "tu-2", "status": "failed", "error": {"message": "You've hit your usage limit."}}}}),
        ]);
        assert_eq!(o.events.len(), 2, "a retry is not an error");
        assert_eq!(o.events[0]["error"], "rate_limit");
        assert!(crate::chat::is_limit(&o.events[0]), "awak sees the limit");
        assert_eq!(crate::chat::problem_of(&o.events[0]).as_deref(), Some("You've hit your usage limit. Upgrade to Plus or try again later."));
        let r = &o.events[1];
        assert_eq!((r["is_error"].as_bool(), r["error"].as_str()), (Some(true), Some("rate_limit")));
        // Signed out.
        c.input(Input::User { uuid: None, text: "x".into() });
        let o = feed(&mut c, &[json!({"method": "error", "params": {"error": {"message": "401 Unauthorized", "codexErrorInfo": "unauthorized"}}})]);
        assert!(crate::chat::problem_of(&o.events[0]).unwrap().contains("Unauthorized"));
        assert_eq!(policy("acceptEdits"), ("on-request", "workspace-write"));
        assert_eq!(policy("plan"), ("untrusted", "read-only"));
    }

    /// A conversation carried over goes into the new thread before the
    /// first message; if Codex refuses it, that message carries the brief.
    #[test]
    fn a_carried_conversation_goes_in_first() {
        for ok in [true, false] {
            let mut st = start(None);
            st.inject = Some(Inject { items: vec![json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "earlier"}]})], fallback: "User: earlier".into() });
            let mut c = Codex::new(st);
            c.begin();
            let open = sent(&feed(&mut c, &[json!({"id": 1, "result": {}})]).reply)[1].clone();
            c.input(Input::User { uuid: None, text: "go on".into() });
            let o = feed(&mut c, &[json!({"id": open["id"], "result": {"thread": {"id": "th-9"}}})]);
            let inj = sent(&o.reply)[0].clone();
            assert_eq!((inj["method"].as_str(), inj["params"]["threadId"].as_str()), (Some("thread/inject_items"), Some("th-9")));
            assert_eq!(inj["params"]["items"][0]["content"][0]["text"], "earlier");
            assert_eq!(o.reply.len(), 1, "the message waits for it");
            let answer = if ok { json!({"id": inj["id"], "result": {}}) } else { json!({"id": inj["id"], "error": {"code": -32600, "message": "bad item"}}) };
            let o = feed(&mut c, &[answer]);
            let turn = sent(&o.reply)[0].clone();
            let text = turn["params"]["input"][0]["text"].as_str().unwrap();
            if ok {
                assert_eq!(text, "go on");
                assert!(o.events.is_empty());
            } else {
                assert!(text.contains("User: earlier") && text.ends_with("go on"), "{text}");
                assert!(o.events[0]["text"].as_str().unwrap().contains("did not take the conversation"));
            }
        }
        // A resumed thread has its conversation already: nothing put in.
        let mut st = start(Some("th-old"));
        st.inject = Some(Inject::default());
        let mut c = Codex::new(st);
        c.begin();
        let open = sent(&feed(&mut c, &[json!({"id": 1, "result": {}})]).reply)[1].clone();
        assert!(feed(&mut c, &[json!({"id": open["id"], "result": {"thread": {"id": "th-old"}}})]).reply.is_empty());
    }

    /// Plan windows of any length: Claude's 5 hours and week keep their
    /// names; the Free plan's one 30-day window is the long one.
    #[test]
    fn plan_windows_of_any_length() {
        let w = |used: f64, mins: u64| json!({"usedPercent": used, "windowDurationMins": mins, "resetsAt": 1_900_000_000});
        let free = usage_of(&json!({"primary": w(25.0, 43_200), "secondary": null})).unwrap();
        assert_eq!((free.five_hour, free.seven_day, free.long_mins), (None, Some((0.25, 1_900_000_000)), Some(43_200)));
        assert_eq!(free.long_name(), "30-day window");
        let plus = usage_of(&json!({"primary": w(12.0, 10_080), "secondary": w(40.0, 300)})).unwrap();
        assert_eq!((plus.five_hour.unwrap().0, plus.seven_day.unwrap().0), (0.4, 0.12), "the shorter window is the short one, whatever its order");
        assert_eq!((plus.short_mins, plus.long_mins, plus.short_name().as_str(), plus.long_name().as_str()), (None, None, "5-hour window", "week"));
        let hourly = usage_of(&json!({"primary": w(90.0, 60)})).unwrap();
        assert_eq!((hourly.five_hour.unwrap().0, hourly.short_name().as_str()), (0.9, "1-hour window"));
        assert_eq!(usage_of(&json!({"primary": null, "secondary": null})), None);
        assert_eq!(crate::app::window_name(2 * 1440), "2-day window");
        // As a rate limit event: awak's own usage, stored as is.
        let mut c = ready(None);
        let o = feed(&mut c, &[json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {"primary": w(3.0, 43_200), "secondary": null}}})]);
        assert_eq!(o.events[0]["type"], "rate_limit_event");
        assert_eq!(serde_json::from_value::<Usage>(o.events[0]["usage"].clone()).unwrap(), usage_of(&json!({"primary": w(3.0, 43_200)})).unwrap());
    }

    /// A sandbox that cannot start (bubblewrap without user namespaces) is
    /// explained once per chat, from the warning or a failed command.
    #[test]
    fn a_sandbox_failure_is_explained_once() {
        let mut c = ready(None);
        let warn = json!({"method": "configWarning", "params": {"summary": "Codex's Linux sandbox uses bubblewrap and needs access to create user namespaces.", "details": null}});
        let o = feed(&mut c, std::slice::from_ref(&warn));
        assert_eq!(o.events.len(), 1);
        assert!(o.events[0]["text"].as_str().unwrap().contains("kernel.apparmor_restrict_unprivileged_userns=0"));
        assert!(feed(&mut c, &[warn]).events.is_empty(), "once");
        let mut c = ready(None);
        let o = feed(&mut c, &[json!({"method": "item/completed", "params": {"item": {"type": "commandExecution", "id": "e1", "status": "failed", "exitCode": 1,
            "aggregatedOutput": "bwrap: setting up uid map: Permission denied"}}})]);
        assert_eq!(o.events.iter().filter(|e| e["type"] == "awak_note").count(), 1);
        assert!(!sandbox_failed("ls: cannot access 'x': No such file or directory"));
    }

    #[test]
    fn commands_as_written() {
        assert_eq!(inner_command("/bin/bash -lc 'awak list'", &json!([])), "awak list");
        assert_eq!(inner_command("/bin/bash -lc \"echo \\\"hi\\\"\"", &json!(null)), "echo \"hi\"");
        assert_eq!(inner_command("git status", &json!([{"command": "git status"}, {"command": "x"}])), "git status");
        assert_eq!(inner_command("x", &json!([{"type": "read", "command": "cat a.txt"}])), "cat a.txt");
    }

    /// A stand-in for `codex app-server`: answers awak's requests as Codex
    /// does. A message with "approve" in it asks to run a command first;
    /// each reply says the account's CODEX_HOME and the thread it is on.
    fn fake_codex(dir: &std::path::Path) -> String {
        let p = dir.join("fake-codex");
        std::fs::write(
            &p,
            r#"#!/bin/sh
[ "$1" = app-server ] || exit 2
n=0
tid=th-1
inj=0
field() { printf '%s\n' "$1" | sed -n "s/.*\"$2\":\"\([^\"]*\)\".*/\1/p"; }
finish() {
  echo '{"method":"item/started","params":{"item":{"type":"agentMessage","id":"m'$n'","text":""}}}'
  echo '{"method":"item/agentMessage/delta","params":{"itemId":"m'$n'","delta":"'"$1"'"}}'
  echo '{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m'$n'","text":"'"$1"' home='"$CODEX_HOME"' thread='$tid' injected='$inj'"}}}'
  echo '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":'$((n*1000))',"cachedInputTokens":'$((n*600))',"cacheWriteInputTokens":0,"outputTokens":'$((n*10))'},"last":{"inputTokens":1000,"cachedInputTokens":600,"outputTokens":10}}}}'
  echo '{"method":"account/rateLimits/updated","params":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":25,"windowDurationMins":43200,"resetsAt":4102444800},"secondary":null}}}'
  echo '{"method":"turn/completed","params":{"threadId":"'$tid'","turn":{"id":"t'$n'","status":"completed","durationMs":5}}}'
}
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/^{"id":\([0-9]*\),"method".*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) echo '{"id":'$id',"result":{"userAgent":"fake"}}'
      echo '{"method":"configWarning","params":{"summary":"Codex sandbox uses bubblewrap and needs access to create user namespaces."}}' ;;
    *'"method":"thread/start"'*) echo '{"id":'$id',"result":{"thread":{"id":"th-1"},"model":"gpt-test"}}' ;;
    *'"method":"thread/inject_items"'*)
      inj=$(printf '%s\n' "$line" | grep -o '"type":"message"' | wc -l | tr -d ' ')
      echo '{"id":'$id',"result":{}}' ;;
    *'"method":"thread/read"'*)
      r=$(field "$line" threadId)
      if [ "$r" = gone ]; then echo '{"id":'$id',"error":{"code":-32600,"message":"no rollout found for thread id gone"}}'
      else echo '{"id":'$id',"result":{"thread":{"id":"'$r'","turns":[{"id":"t1","items":[{"type":"userMessage","id":"u1","content":[{"type":"text","text":"say ok"}]},{"type":"commandExecution","id":"e1","command":"ls","commandActions":[],"status":"completed","aggregatedOutput":"done.txt","exitCode":0},{"type":"agentMessage","id":"m1","text":"ok"}]}]}}}'
      fi ;;
    *'"method":"thread/resume"'*) tid=$(field "$line" threadId); echo '{"id":'$id',"result":{"thread":{"id":"'$tid'"},"model":"gpt-test"}}' ;;
    *'"method":"turn/start"'*)
      n=$((n+1)); text=$(field "$line" text); cid=$(field "$line" clientUserMessageId)
      echo '{"id":'$id',"result":{"turn":{"id":"t'$n'","status":"inProgress"}}}'
      echo '{"method":"turn/started","params":{"turn":{"id":"t'$n'"}}}'
      echo '{"method":"item/started","params":{"item":{"type":"userMessage","id":"u'$n'","clientId":"'$cid'","content":[]}}}'
      case "$text" in
        *approve*)
          echo '{"method":"item/started","params":{"item":{"type":"commandExecution","id":"e'$n'","command":"/bin/bash -lc '"'"'touch done.txt'"'"'","commandActions":[{"type":"unknown","command":"touch done.txt"}]}}}'
          echo '{"method":"item/commandExecution/requestApproval","id":70,"params":{"itemId":"e'$n'","command":"/bin/bash -lc '"'"'touch done.txt'"'"'","cwd":"/tmp","commandActions":[{"type":"unknown","command":"touch done.txt"}]}}' ;;
        *) finish "ok" ;;
      esac ;;
    '{"id":70,"result":'*)
      d=$(field "$line" decision)
      echo '{"method":"item/completed","params":{"item":{"type":"commandExecution","id":"e'$n'","status":"completed","aggregatedOutput":"","exitCode":0}}}'
      finish "decision-$d" ;;
  esac
done
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    /// A Codex chat end to end against a fake app-server: on its account's
    /// own CODEX_HOME, a streamed reply, an approval card answered from
    /// awak, tokens and plan limits on the account, a resume after a stop
    /// (a new process on the same thread), and a switch back to Claude
    /// starting fresh with the chat's messages as a brief.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_codex_chat_end_to_end() {
        use crate::app::Status;
        use crate::ops::{self, NewWs};
        let dir = crate::test_dir().join(format!("awak-codex-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let mut app = crate::app::App::load(dir.join("data"), "claude".into(), std::env::var("PATH").unwrap()).unwrap();
        app.codex = fake_codex(&dir);
        let app = std::sync::Arc::new(app);
        let (home_a, home_b) = (dir.join("codex-a"), dir.join("codex-b"));
        let acct = |id: &str, d: &std::path::Path| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: d.display().to_string(), agent: Agent::Codex };
        app.save_settings(crate::app::Settings { accounts: vec![acct("cx-a", &home_a), acct("cx-b", &home_b)], ..Default::default() });
        assert_eq!(app.accounts_of(Agent::Codex).len(), 2);
        assert_eq!(app.resolve_account_for(crate::app::AUTO_ACCOUNT, &[]), crate::app::DEFAULT_ACCOUNT, "auto for new work stays on Claude");
        let w = ops::create(&app, NewWs { name: Some("cx".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), account: Some("cx-a".into()), prompt: Some("say ok".into()), ..NewWs::default() }).await.unwrap();
        assert_eq!(app.agent(&w), Agent::Codex);
        let get = || app.get(&w.id).unwrap();
        let results = || app.events(&w.id, 200).into_iter().filter(|e| e["type"] == "result").collect::<Vec<_>>();
        wait_for("the first reply", || results().len() == 1).await;
        let r = &results()[0];
        assert_eq!(r["result"].as_str().unwrap(), format!("ok home={} thread=th-1 injected=0", home_a.display()), "on its own CODEX_HOME");
        let x = get();
        assert_eq!((x.status, x.session_id.as_deref(), x.last_model.as_str()), (Status::Idle, Some("th-1"), "gpt-test"));
        assert!(x.tokens_in > 0 && x.tokens_cached == 600 && x.tokens_out == 10 && x.api_usd > 0.0, "{} {} {}", x.tokens_in, x.tokens_cached, x.tokens_out);
        assert!(app.events(&w.id, 200).iter().any(|e| e["type"] == "awak_taken"), "the message was taken");
        assert_eq!(x.context_tokens, 1010, "its last call's context");
        let sandbox = || app.events(&w.id, 200).iter().filter(|e| e["type"] == "awak_note" && e["text"].as_str().is_some_and(|t| t.contains("bubblewrap"))).count();
        assert_eq!(sandbox(), 1, "the sandbox explained in the chat");
        // The plan's one 30-day window, on that account only.
        assert_eq!(app.used("cx-a"), (0.0, 0.25));
        assert_eq!(app.used("cx-b"), (0.0, 0.0));
        assert!(crate::savings::load(&app).accounts.get("cx-a").is_some_and(|a| a.tokens > 0), "on the Usage page");
        // An approval: a card, then Allow.
        crate::chat::send(&app, &get(), "please approve a command", None).unwrap();
        wait_for("the approval card", || get().pending.len() == 1).await;
        let x = get();
        assert_eq!((x.status, x.pending[0]["tool_name"].as_str(), x.pending[0]["input"]["command"].as_str()), (Status::Waiting, Some("Bash"), Some("touch done.txt")));
        let rid = x.pending[0]["request_id"].as_str().unwrap().to_string();
        crate::chat::answer(&app, &w.id, &rid, "allow", None, None).unwrap();
        wait_for("the second reply", || results().len() == 2).await;
        assert!(results()[1]["result"].as_str().unwrap().starts_with("decision-accept "), "{}", results()[1]["result"]);
        assert!(get().pending.is_empty());
        // Stopped (idle), then a message: a new process resumes the thread.
        crate::chat::stop(&app, &w.id);
        wait_for("stopped", || !crate::chat::running_pub(&app, &w.id)).await;
        crate::chat::send(&app, &get(), "still there?", None).unwrap();
        wait_for("the resumed reply", || results().len() == 3).await;
        assert!(results()[2]["result"].as_str().unwrap().ends_with("thread=th-1 injected=0"), "resumed, not new");
        assert_eq!(sandbox(), 1, "once per chat, not per process");
        // To another Codex account: the thread read on the old one (the
        // fake's own copy of it), carried into a new thread there.
        ops::set_account(&app, &w.id, "cx-b").unwrap();
        let x = get();
        assert_eq!((x.account.as_deref(), x.session_id.as_deref(), x.brief.as_deref()), (Some("cx-b"), None, None), "carried, so no brief");
        let notes = || app.events(&w.id, 300).into_iter().filter(|e| e["type"] == "awak_note").filter_map(|e| e["text"].as_str().map(str::to_string)).collect::<Vec<_>>();
        assert!(notes().iter().any(|t| t.starts_with("Account: CX-B. It carries over this conversation: 2 messages and 1 tool calls")), "{:?}", notes());
        crate::chat::send(&app, &get(), "go on", None).unwrap();
        wait_for("the reply on the new account", || results().len() == 4).await;
        let r = results()[3]["result"].as_str().unwrap().to_string();
        assert!(r.contains(&format!("home={}", home_b.display())) && r.ends_with("injected=2"), "a new thread with the conversation in it: {r}");
        // To Claude (an account of its own here): a Claude session file
        // written where it resumes from, the chat's session set to it.
        let cl = dir.join("cfg-cl");
        let mut s = app.settings();
        s.accounts.push(crate::app::Account { id: "cl".into(), name: "CL".into(), config_dir: cl.display().to_string(), agent: Agent::Claude });
        app.save_settings(s);
        crate::chat::stop(&app, &w.id);
        ops::set_account(&app, &w.id, "cl").unwrap();
        let x = get();
        assert_eq!((app.agent(&x), x.account.as_deref(), x.brief.as_deref()), (Agent::Claude, Some("cl"), None));
        let sid = x.session_id.clone().expect("a Claude session to resume");
        let file = cl.join("projects").join(ops::project_slug(&x.cwd)).join(format!("{sid}.jsonl"));
        let lines: Vec<Value> = std::fs::read_to_string(&file).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["message"]["content"], "say ok");
        assert_eq!(lines[1]["message"]["content"][0]["name"], "Bash");
        assert_eq!(lines[2]["message"]["content"][0]["content"], "done.txt");
        assert!(notes().iter().any(|t| t.starts_with("Agent: Claude (CL account). It carries over this conversation")));
        // And back to Codex: the Claude file read, into the next thread.
        ops::set_account(&app, &w.id, "cx-a").unwrap();
        let inj = crate::transfer::take(&app, &w.id).expect("waiting for the next thread");
        assert_eq!(inj.items.iter().filter(|i| i["type"] == "message").count(), 2);
        assert_eq!(inj.items.iter().filter(|i| i["type"] == "function_call").count(), 1);
        assert!(inj.fallback.contains("User: say ok"), "a brief, if Codex refuses it");
        // A conversation that cannot be read: today's brief, and the chat
        // is told why.
        app.update(&w.id, |x| x.session_id = Some("gone".into()));
        ops::set_account(&app, &w.id, "cx-b").unwrap();
        let x = get();
        assert!(x.brief.as_deref().is_some_and(|b| b.contains("User: say ok")), "the brief instead");
        assert!(crate::transfer::take(&app, &w.id).is_none(), "nothing half carried");
        assert!(notes().last().unwrap().contains("could not be carried over (no rollout found"), "{:?}", notes().last());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
