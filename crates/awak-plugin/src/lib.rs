//! Write awak plugins in Rust.
//!
//! A plugin is its own program. awak starts it and they talk JSON-RPC 2.0
//! over the plugin's stdin and stdout, one message per line (protocol
//! `awak-plugin/1`, see docs/plugin-api.md). This crate does the talking:
//! implement [`Plugin`] and call [`run`].
//!
//! ```no_run
//! use awak_plugin::*;
//!
//! struct Hello;
//!
//! impl Plugin for Hello {
//!     fn info(&self) -> Info {
//!         Info::new("hello", "0.1.0", "Says hello").page("main", "Hello")
//!     }
//!     fn page(&mut self, _page: &str, _host: &Host) -> View {
//!         View::new("Hello").text("Hello from a plugin.")
//!     }
//! }
//!
//! fn main() {
//!     awak_plugin::run(Hello);
//! }
//! ```
//!
//! What a plugin can add to awak (declare it in [`Info`]):
//! - pages: own views in awak, listed in the sidebar ([`Plugin::page`]);
//! - a sidebar section with items ([`Plugin::sidebar`]);
//! - settings fields awak shows and stores ([`Plugin::settings_changed`]);
//! - tools for agents, next to awak's own ([`Plugin::call_tool`]);
//! - events: chats and crew jobs finishing ([`Plugin::event`]);
//! - a timer ([`Plugin::tick`]), e.g. to poll a build server.
//!
//! Through [`Host`] it can ask awak to notify, add a crew job, send a
//! message to a chat, list workspaces and crew, or refresh its views.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
pub use serde_json::{Map, Value, json};

/// The protocol this crate speaks.
pub const PROTOCOL: &str = "awak-plugin/1";

// ---------------------------------------------------------------- types

/// What the plugin is and what it adds to awak (the `initialize` reply).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub contributes: Contributes,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Contributes {
    /// Pages, each listed in the sidebar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<PageInfo>,
    /// A sidebar section with this title (items from `sidebar/get`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<SidebarInfo>,
    /// Fields on awak's Settings page, stored by awak for the plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Field>,
    /// Tools for agents (`tools/list`, `tools/call`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tools: bool,
    /// Events to receive: "chat.finished", "job.finished".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PageInfo {
    pub id: String,
    pub title: String,
    /// A short symbol or emoji shown before the title.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SidebarInfo {
    pub title: String,
}

/// A page's content: a title and blocks, drawn by awak.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct View {
    pub title: String,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Block {
    /// Markdown text.
    Text { text: String },
    /// Cards with a status, a link and buttons.
    Items { items: Vec<Item> },
    /// A table.
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    /// Fields and a submit button; the values come back with the action.
    Form { id: String, fields: Vec<Field>, submit: String },
    /// A row of buttons.
    Buttons { actions: Vec<Action> },
}

/// One card (pages) or line (sidebar).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(default)]
    pub status: Status,
    /// Opened in the browser when the item is clicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    None,
    Ok,
    Failed,
    Running,
    Waiting,
    Info,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Action {
    pub id: String,
    pub label: String,
    /// "primary", "danger" or "" (plain).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
}

/// A form or settings field.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    /// "string" (default), "secret", "number", "bool" or "select".
    #[serde(default = "string_kind", rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    /// For "select".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// The starting value (as text: "true"/"false" for bool).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

fn string_kind() -> String {
    "string".into()
}

/// A tool for agents (MCP-style: name, description, JSON Schema).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// A button pressed or a form submitted in awak.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ActionCall {
    /// "page:<id>" or "sidebar".
    pub source: String,
    pub action: String,
    /// The item whose button it was, if any.
    #[serde(default)]
    pub item: Option<String>,
    /// A form's values.
    #[serde(default)]
    pub values: HashMap<String, String>,
}

/// What awak does after an action: a message, refresh, open a link.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ActionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toast: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
}

// ---------------------------------------------------------------- builders

impl Info {
    pub fn new(name: &str, version: &str, description: &str) -> Self {
        Info { name: name.into(), version: version.into(), description: description.into(), contributes: Contributes::default() }
    }
    pub fn page(mut self, id: &str, title: &str) -> Self {
        self.contributes.pages.push(PageInfo { id: id.into(), title: title.into(), icon: String::new() });
        self
    }
    pub fn page_with_icon(mut self, id: &str, title: &str, icon: &str) -> Self {
        self.contributes.pages.push(PageInfo { id: id.into(), title: title.into(), icon: icon.into() });
        self
    }
    pub fn sidebar(mut self, title: &str) -> Self {
        self.contributes.sidebar = Some(SidebarInfo { title: title.into() });
        self
    }
    pub fn setting(mut self, f: Field) -> Self {
        self.contributes.settings.push(f);
        self
    }
    pub fn tools(mut self) -> Self {
        self.contributes.tools = true;
        self
    }
    pub fn event(mut self, name: &str) -> Self {
        self.contributes.events.push(name.into());
        self
    }
}

impl View {
    pub fn new(title: &str) -> Self {
        View { title: title.into(), blocks: vec![] }
    }
    pub fn text(mut self, md: &str) -> Self {
        self.blocks.push(Block::Text { text: md.into() });
        self
    }
    pub fn items(mut self, items: Vec<Item>) -> Self {
        self.blocks.push(Block::Items { items });
        self
    }
    pub fn table(mut self, columns: &[&str], rows: Vec<Vec<String>>) -> Self {
        self.blocks.push(Block::Table { columns: columns.iter().map(|c| c.to_string()).collect(), rows });
        self
    }
    pub fn form(mut self, id: &str, fields: Vec<Field>, submit: &str) -> Self {
        self.blocks.push(Block::Form { id: id.into(), fields, submit: submit.into() });
        self
    }
    pub fn buttons(mut self, actions: Vec<Action>) -> Self {
        self.blocks.push(Block::Buttons { actions });
        self
    }
}

impl Item {
    pub fn new(id: &str, title: &str) -> Self {
        Item { id: id.into(), title: title.into(), ..Item::default() }
    }
    pub fn subtitle(mut self, s: &str) -> Self {
        self.subtitle = s.into();
        self
    }
    pub fn status(mut self, s: Status) -> Self {
        self.status = s;
        self
    }
    pub fn url(mut self, u: &str) -> Self {
        self.url = Some(u.into());
        self
    }
    pub fn action(mut self, id: &str, label: &str) -> Self {
        self.actions.push(Action::new(id, label));
        self
    }
}

impl Action {
    pub fn new(id: &str, label: &str) -> Self {
        Action { id: id.into(), label: label.into(), style: String::new() }
    }
    pub fn primary(mut self) -> Self {
        self.style = "primary".into();
        self
    }
}

impl Field {
    pub fn string(key: &str, label: &str) -> Self {
        Field { key: key.into(), label: label.into(), kind: "string".into(), ..Field::default() }
    }
    pub fn secret(key: &str, label: &str) -> Self {
        Field { kind: "secret".into(), ..Field::string(key, label) }
    }
    pub fn number(key: &str, label: &str) -> Self {
        Field { kind: "number".into(), ..Field::string(key, label) }
    }
    pub fn bool(key: &str, label: &str) -> Self {
        Field { kind: "bool".into(), ..Field::string(key, label) }
    }
    pub fn select(key: &str, label: &str, options: &[&str]) -> Self {
        Field { kind: "select".into(), options: options.iter().map(|o| o.to_string()).collect(), ..Field::string(key, label) }
    }
    pub fn help(mut self, h: &str) -> Self {
        self.help = h.into();
        self
    }
    pub fn value(mut self, v: &str) -> Self {
        self.value = v.into();
        self
    }
}

impl ActionResult {
    pub fn toast(t: &str) -> Self {
        ActionResult { toast: Some(t.into()), ..Self::default() }
    }
    pub fn refresh() -> Self {
        ActionResult { refresh: true, ..Self::default() }
    }
    pub fn open(url: &str) -> Self {
        ActionResult { open: Some(url.into()), ..Self::default() }
    }
}

// ---------------------------------------------------------------- the trait

/// A plugin. Only [`Plugin::info`] is required; the rest answer what it
/// declared there.
pub trait Plugin {
    /// Who the plugin is and what it adds (asked once, at start).
    fn info(&self) -> Info;

    /// The settings awak stored for it: at start, and whenever the user
    /// saves them. Secrets come in clear text here.
    fn settings_changed(&mut self, _settings: &HashMap<String, String>, _host: &Host) {}

    /// The content of one of its pages.
    fn page(&mut self, _page: &str, _host: &Host) -> View {
        View::new("")
    }

    /// The items of its sidebar section.
    fn sidebar(&mut self, _host: &Host) -> Vec<Item> {
        vec![]
    }

    /// A button pressed or a form submitted on its page or sidebar.
    fn action(&mut self, _call: ActionCall, _host: &Host) -> ActionResult {
        ActionResult::default()
    }

    /// Its tools for agents.
    fn tools(&self) -> Vec<Tool> {
        vec![]
    }

    /// An agent calls one of its tools: Ok(text) or Err(message).
    fn call_tool(&mut self, _name: &str, _arguments: &Value, _host: &Host) -> Result<String, String> {
        Err("no such tool".into())
    }

    /// An event it asked for: {"type": "chat.finished", ...}.
    fn event(&mut self, _event: &Value, _host: &Host) {}

    /// How often [`Plugin::tick`] runs; None: never.
    fn tick_every(&self) -> Option<Duration> {
        None
    }

    /// Runs every [`Plugin::tick_every`] (poll something, then
    /// `host.refresh_sidebar()` if it changed).
    fn tick(&mut self, _host: &Host) {}
}

// ---------------------------------------------------------------- the host

/// awak, as seen from the plugin: calls into awak (they wait for the
/// answer) and refresh requests.
#[derive(Clone)]
pub struct Host {
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Result<Value, String>>>>>,
    next: Arc<AtomicU64>,
}

impl Host {
    fn write_msg(&self, v: &Value) {
        let mut o = self.out.lock().unwrap();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }

    /// Calls a method of awak and waits for the answer (30 s at most).
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1_000_000;
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, tx);
        self.write_msg(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let r = rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| Err("awak did not answer".into()));
        self.pending.lock().unwrap().remove(&id);
        r
    }

    fn notify_method(&self, method: &str, params: Value) {
        self.write_msg(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// A notification in awak (toast, and the system's when awak is not in
    /// front). `workspace`: the chat it is about, if any.
    pub fn notify(&self, title: &str, body: &str, workspace: Option<&str>) {
        self.notify_method("awak/notify", json!({"title": title, "body": body, "workspace": workspace}));
    }

    /// Ask awak to fetch the sidebar section again.
    pub fn refresh_sidebar(&self) {
        self.notify_method("awak/refresh", json!({"sidebar": true}));
    }

    /// Ask awak to fetch a page again (if it is open).
    pub fn refresh_page(&self, page: &str) {
        self.notify_method("awak/refresh", json!({"page": page}));
    }

    /// A line in awak's log.
    pub fn log(&self, message: &str) {
        self.notify_method("awak/log", json!({"message": message}));
    }

    /// Workspaces: [{id, name, cwd, kind, status, ...}].
    pub fn workspaces(&self) -> Result<Value, String> {
        self.call("awak/workspaces", json!({}))
    }

    /// The crew: [{id, name, status, ...}].
    pub fn crew(&self) -> Result<Value, String> {
        self.call("awak/crew", json!({}))
    }

    /// Adds a job to a crew member's backlog (by name or id).
    pub fn add_job(&self, crew: &str, title: &str, prompt: &str) -> Result<Value, String> {
        self.call("awak/addJob", json!({"crew": crew, "title": title, "prompt": prompt}))
    }

    /// Sends a message to a workspace's agent (by name or id).
    pub fn send(&self, workspace: &str, text: &str) -> Result<Value, String> {
        self.call("awak/send", json!({"workspace": workspace, "text": text}))
    }
}

// ---------------------------------------------------------------- the loop

enum In {
    Request(Value),
    Closed,
}

/// Runs the plugin until awak closes its input (or sends `shutdown`).
pub fn run<P: Plugin>(plugin: P) {
    let stdout: Box<dyn Write + Send> = Box::new(std::io::stdout());
    serve(plugin, std::io::BufReader::new(std::io::stdin()), stdout);
}

/// [`run`] with other streams (tests).
pub fn serve<P: Plugin, R: BufRead + Send + 'static>(mut plugin: P, input: R, output: Box<dyn Write + Send>) {
    let host = Host { out: Arc::new(Mutex::new(output)), pending: Arc::new(Mutex::new(HashMap::new())), next: Arc::new(AtomicU64::new(0)) };
    let (tx, rx) = mpsc::channel::<In>();
    // Reads in its own thread, so answers to the plugin's own calls reach
    // it while a request is being handled.
    let pending = host.pending.clone();
    std::thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v.get("method").is_none() {
                if let Some(id) = v["id"].as_u64() {
                    if let Some(t) = pending.lock().unwrap().remove(&id) {
                        let r = match v.get("error") {
                            Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                            None => Ok(v["result"].clone()),
                        };
                        let _ = t.send(r);
                    }
                }
                continue;
            }
            if tx.send(In::Request(v)).is_err() {
                break;
            }
        }
        let _ = tx.send(In::Closed);
    });

    let every = plugin.tick_every();
    let mut next_tick = every.map(|d| Instant::now() + d);
    loop {
        let wait = next_tick.map(|t| t.saturating_duration_since(Instant::now())).unwrap_or(Duration::from_secs(3600));
        match rx.recv_timeout(wait) {
            Ok(In::Request(req)) => {
                let method = req["method"].as_str().unwrap_or("").to_string();
                if method == "shutdown" {
                    break;
                }
                let result = handle(&mut plugin, &method, &req["params"], &host);
                if let Some(id) = req.get("id").filter(|i| !i.is_null()) {
                    let reply = match result {
                        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
                    };
                    host.write_msg(&reply);
                }
            }
            Ok(In::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                plugin.tick(&host);
                next_tick = every.map(|d| Instant::now() + d);
            }
        }
    }
}

fn settings_of(params: &Value) -> HashMap<String, String> {
    params["settings"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect())
        .unwrap_or_default()
}

fn handle<P: Plugin>(p: &mut P, method: &str, params: &Value, host: &Host) -> Result<Value, (i64, String)> {
    let ser = |v: Result<Value, serde_json::Error>| v.map_err(|e| (-32603, e.to_string()));
    match method {
        "initialize" => {
            p.settings_changed(&settings_of(params), host);
            let mut info = ser(serde_json::to_value(p.info()))?;
            info["protocol"] = json!(PROTOCOL);
            Ok(info)
        }
        "settings/changed" => {
            p.settings_changed(&settings_of(params), host);
            Ok(json!({}))
        }
        "page/get" => ser(serde_json::to_value(p.page(params["page"].as_str().unwrap_or(""), host))),
        "sidebar/get" => ser(serde_json::to_value(json!({"items": p.sidebar(host)}))),
        "action" => {
            let call: ActionCall = serde_json::from_value(params.clone()).map_err(|e| (-32602, e.to_string()))?;
            ser(serde_json::to_value(p.action(call, host)))
        }
        "tools/list" => ser(serde_json::to_value(json!({"tools": p.tools()}))),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            Ok(match p.call_tool(name, &params["arguments"], host) {
                Ok(t) => json!({"content": [{"type": "text", "text": t}]}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            })
        }
        "event" => {
            p.event(params, host);
            Ok(json!({}))
        }
        "ping" => Ok(json!({})),
        m => Err((-32601, format!("unknown method {m}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Echo {
        url: String,
    }

    impl Plugin for Echo {
        fn info(&self) -> Info {
            Info::new("echo", "0.1.0", "test").page("main", "Echo").sidebar("Echo").setting(Field::string("url", "URL")).tools()
        }
        fn settings_changed(&mut self, s: &HashMap<String, String>, _: &Host) {
            self.url = s.get("url").cloned().unwrap_or_default();
        }
        fn page(&mut self, page: &str, _: &Host) -> View {
            View::new(&format!("{page} at {}", self.url)).items(vec![Item::new("a", "A").status(Status::Ok).action("go", "Go")])
        }
        fn action(&mut self, call: ActionCall, _: &Host) -> ActionResult {
            ActionResult::toast(&format!("{} on {}", call.action, call.item.unwrap_or_default()))
        }
        fn tools(&self) -> Vec<Tool> {
            vec![Tool { name: "shout".into(), description: "Upper-cases".into(), input_schema: json!({"type": "object"}) }]
        }
        fn call_tool(&mut self, _: &str, args: &Value, _: &Host) -> Result<String, String> {
            Ok(args["text"].as_str().unwrap_or("").to_uppercase())
        }
    }

    /// Runs requests through the loop and returns the replies by id.
    fn exchange(lines: &[Value]) -> HashMap<u64, Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct W(Arc<Mutex<Vec<u8>>>);
        impl Write for W {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serve(Echo { url: String::new() }, Cursor::new(input), Box::new(W(out.clone())));
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).map(|v| (v["id"].as_u64().unwrap(), v)).collect()
    }

    #[test]
    fn speaks_the_protocol() {
        let r = exchange(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocol": PROTOCOL, "settings": {"url": "https://ci"}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "page/get", "params": {"page": "main"}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "action", "params": {"source": "page:main", "action": "go", "item": "a"}}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "shout", "arguments": {"text": "hi"}}}),
            json!({"jsonrpc": "2.0", "id": 5, "method": "nope"}),
        ]);
        assert_eq!(r[&1]["result"]["name"], "echo");
        assert_eq!(r[&1]["result"]["protocol"], PROTOCOL);
        assert_eq!(r[&1]["result"]["contributes"]["pages"][0]["id"], "main");
        assert_eq!(r[&1]["result"]["contributes"]["settings"][0]["type"], "string");
        assert_eq!(r[&2]["result"]["title"], "main at https://ci", "settings reached the plugin");
        assert_eq!(r[&2]["result"]["blocks"][0]["type"], "items");
        assert_eq!(r[&2]["result"]["blocks"][0]["items"][0]["status"], "ok");
        assert_eq!(r[&3]["result"]["toast"], "go on a");
        assert_eq!(r[&4]["result"]["content"][0]["text"], "HI");
        assert_eq!(r[&5]["error"]["code"], -32601);
    }
}
