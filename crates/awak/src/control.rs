//! `awak mcp-control`: an MCP server (stdio) that lets an agent drive the
//! running awak, for testing a plugin, checking the app's UI, or running
//! other agents from a script. Add it to Claude Code with
//! `claude mcp add awak -- awak mcp-control`.
//!
//! Every tool is one request on the control socket (ipc.rs); the window
//! tools are passed on to the open window (gui/control.rs). The tools come
//! in groups; `--only plugins,window` offers just those.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::ipc;

pub const GROUPS: [&str; 4] = ["plugins", "window", "workspaces", "crew"];

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name": name, "description": description, "inputSchema": schema})
}

/// The tools of one group.
pub fn tools(group: &str) -> Vec<Value> {
    let str_ = |d: &str| json!({"type": "string", "description": d});
    let plugin = || str_("The plugin's name");
    match group {
        "plugins" => vec![
            tool("plugin_list", "The installed plugins: status (running, error, stopped), last error, version, what they contribute, their sidebar items and settings (secrets left out).", obj(json!({}), &[])),
            tool(
                "plugin_install",
                "Install a plugin from a folder with plugin.json (a Rust project is built first) and start it. link: run it from the project instead of copying (for developing it: rebuild, then plugin_restart).",
                obj(json!({"folder": str_("Absolute path of the plugin's folder or Rust project"), "link": {"type": "boolean"}}), &["folder"]),
            ),
            tool("plugin_restart", "Restart a plugin, e.g. after building it again. Returns its state after starting.", obj(json!({"name": plugin()}), &["name"])),
            tool("plugin_remove", "Stop and delete an installed plugin.", obj(json!({"name": plugin()}), &["name"])),
            tool(
                "plugin_logs",
                "A plugin's last log lines: what it wrote to stderr, its awak/log calls, and when awak started it and it exited (with the exit code). Kept across restarts.",
                obj(json!({"name": plugin(), "lines": {"type": "integer", "description": "How many (default 50, at most 300)"}}), &["name"]),
            ),
            tool(
                "plugin_page",
                "Fetch a plugin page's content (its blocks) straight from the plugin, as JSON, without the window.",
                obj(json!({"name": plugin(), "page": str_("The page id (default main)")}), &["name"]),
            ),
            tool(
                "plugin_action",
                "Call a plugin's action (a button, an item's action or a form's submit) straight, without the window. Returns its answer: toast, refresh, open.",
                obj(
                    json!({"name": plugin(), "action": str_("The action id (a form's id for its submit)"), "item": str_("The item id, for an item's action"),
                           "values": {"type": "object", "description": "A form's values, by field key"}, "source": str_("page (default) or sidebar")}),
                    &["name", "action"],
                ),
            ),
            tool(
                "plugin_settings",
                "Save a plugin's settings (as the settings page does) and tell the plugin. A secret left out or empty keeps its value.",
                obj(json!({"name": plugin(), "values": {"type": "object", "description": "Values by setting key, as strings"}}), &["name", "values"]),
            ),
            tool(
                "plugin_tool",
                "Call a tool a plugin gives agents, as an agent in awak would. The name is <plugin>__<tool>, as plugin_list shows them.",
                obj(json!({"tool": str_("<plugin>__<tool>"), "arguments": {"type": "object"}, "workspace": str_("Workspace to call it from (optional)")}), &["tool"]),
            ),
            tool(
                "plugin_event",
                "Send a test event to the plugins that asked for its kind (e.g. chat.finished, job.finished) and say which got it. The event's fields are given; type is set from kind.",
                obj(json!({"kind": str_("The event kind"), "event": {"type": "object", "description": "Its other fields, e.g. {\"workspace\": {\"id\": \"x\", \"name\": \"api\"}, \"text\": \"done\"}"}}), &["kind"]),
            ),
        ],
        "window" => vec![
            tool(
                "ui_state",
                "What the awak window shows: the page, the open workspace, the open plugin page (its view, error and typed form values), notifications on screen, the message box's text, running sub-agents, the plugins' status and sidebar items.",
                obj(json!({}), &[]),
            ),
            tool(
                "ui_navigate",
                "Go to a page in the window, as a click would. to: workspace (give workspace), plugin (give plugin, page), crew (give crew), settings, schedules, knowledge, team, new, hire. Returns ui_state after.",
                obj(
                    json!({"to": {"type": "string", "enum": ["workspace", "plugin", "crew", "settings", "schedules", "knowledge", "team", "new", "hire"]},
                           "workspace": str_("Workspace name or id"), "plugin": plugin(), "page": str_("Plugin page id (default main)"), "crew": str_("Crew member's name")}),
                    &["to"],
                ),
            ),
            tool(
                "ui_screenshot",
                "A screenshot of the awak window (PNG). wait_ms: wait first, e.g. for a page to load. path: save it there instead of returning the image.",
                obj(json!({"wait_ms": {"type": "integer"}, "path": str_("Save the PNG to this file instead")}), &[]),
            ),
            tool(
                "ui_click",
                "Press a button on the open plugin page (or its sidebar) in the window, as the user would: the window shows the toast, opens the link and refreshes the page as asked. For a form, values are typed in first and the form's other typed values are kept. Returns the plugin's answer.",
                obj(
                    json!({"plugin": plugin(), "action": str_("The action id (a form's id for its submit)"), "item": str_("The item id, for an item's action"),
                           "form": str_("The form's id, when submitting one"), "values": {"type": "object", "description": "Field values to type in"},
                           "source": str_("page (default) or sidebar")}),
                    &["plugin", "action"],
                ),
            ),
            tool(
                "ui_type",
                "Type into the open workspace's message box (replacing its text); send: also press Send. For checking completion, drafts and sending from the window.",
                obj(json!({"text": {"type": "string"}, "send": {"type": "boolean"}}), &["text"]),
            ),
            tool("ui_resize", "Resize the window (logical pixels), e.g. to check a page at a small width.", obj(json!({"width": {"type": "number"}, "height": {"type": "number"}}), &["width", "height"])),
            tool("ui_clear_toasts", "Close the notifications on screen.", obj(json!({}), &[])),
            tool(
                "notify",
                "Show a notification in awak (and on the desktop when the window is not in front).",
                obj(json!({"text": {"type": "string"}, "title": {"type": "string"}, "workspace": str_("Workspace it is about (optional)")}), &["text"]),
            ),
        ],
        "workspaces" => vec![
            tool("workspace_list", "The workspaces: id, name, folder, kind (chat or terminal), status, activity.", obj(json!({}), &[])),
            tool(
                "workspace_new",
                "Create a workspace (a Claude Code chat in a folder), optionally with a first prompt.",
                obj(
                    json!({"cwd": str_("Folder"), "name": {"type": "string"}, "prompt": {"type": "string"}, "model": {"type": "string"},
                           "mode": str_("Permission mode: default, acceptEdits, plan, bypassPermissions"), "terminal": {"type": "boolean", "description": "Claude's terminal interface instead of chat"}}),
                    &["cwd"],
                ),
            ),
            tool(
                "workspace_send",
                "Send a message to a workspace. wait: wait for the agent to finish and return its reply.",
                obj(json!({"workspace": str_("Name or id"), "text": {"type": "string"}, "wait": {"type": "boolean"}, "timeout": {"type": "integer", "description": "Seconds to wait"}}), &["workspace", "text"]),
            ),
            tool(
                "workspace_read",
                "A workspace's latest replies (screen: the terminal screen, for terminal workspaces).",
                obj(json!({"workspace": str_("Name or id"), "n": {"type": "integer"}, "screen": {"type": "boolean"}}), &["workspace"]),
            ),
            tool("workspace_interrupt", "Stop a workspace's current turn.", obj(json!({"workspace": str_("Name or id")}), &["workspace"])),
            tool(
                "ask",
                "Run a one-time prompt in a folder and return the reply (no workspace is kept).",
                obj(json!({"prompt": {"type": "string"}, "cwd": str_("Folder (default: awak's)"), "model": {"type": "string"}, "timeout": {"type": "integer"}}), &["prompt"]),
            ),
        ],
        "crew" => vec![
            tool("crew_list", "The crew members and what they are working on.", obj(json!({}), &[])),
            tool(
                "job_add",
                "Add a job to a crew member's backlog.",
                obj(json!({"crew": str_("Crew member's name"), "title": {"type": "string"}, "prompt": str_("Full instructions (default: the title)")}), &["crew", "title"]),
            ),
            tool("job_list", "A crew member's board: their jobs and where each is.", obj(json!({"crew": str_("Crew member's name")}), &["crew"])),
        ],
        _ => vec![],
    }
}

/// The control-socket request for a tool call (None: no such tool).
pub fn request(name: &str, a: &Value) -> Option<Value> {
    let ui = |call: Value| json!({"op": "ui", "call": call});
    let plugin = |what: &str| {
        let mut r = a.clone();
        r["op"] = json!("plugin");
        r["do"] = json!(what);
        Some(r)
    };
    match name {
        "plugin_list" => plugin("list"),
        "plugin_install" => plugin("install"),
        "plugin_restart" => plugin("restart"),
        "plugin_remove" => plugin("remove"),
        "plugin_logs" => {
            let mut r = plugin("logs")?;
            r["n"] = json!(a["lines"].as_u64().unwrap_or(50).min(300));
            Some(r)
        }
        "plugin_page" => plugin("page"),
        "plugin_action" => plugin("action"),
        "plugin_settings" => plugin("settings"),
        "plugin_event" => plugin("event"),
        "plugin_tool" => Some(json!({"op": "plugin_call", "tool": a["tool"], "arguments": a.get("arguments").cloned().unwrap_or(json!({})), "workspace": a["workspace"]})),
        "ui_state" => Some(ui(json!({"do": "state"}))),
        "ui_navigate" => Some(ui(json!({"do": "navigate", "to": a["to"], "workspace": a["workspace"], "plugin": a["plugin"], "page": a["page"], "crew": a["crew"]}))),
        "ui_screenshot" => Some(ui(json!({"do": "screenshot", "path": a["path"]}))),
        "ui_click" => Some(ui(json!({"do": "plugin_action", "plugin": a["plugin"], "action": a["action"], "item": a["item"], "form": a["form"], "values": a["values"], "source": a["source"]}))),
        "ui_type" => Some(ui(json!({"do": "compose", "text": a["text"], "send": a["send"]}))),
        "ui_resize" => Some(ui(json!({"do": "resize", "width": a["width"], "height": a["height"]}))),
        "ui_clear_toasts" => Some(ui(json!({"do": "clear_toasts"}))),
        "notify" => Some(json!({"op": "notify", "text": a["text"], "title": a["title"], "workspace": a["workspace"]})),
        "workspace_list" => Some(json!({"op": "list"})),
        "workspace_new" => Some(json!({"op": "new", "cwd": a["cwd"], "name": a["name"], "prompt": a["prompt"], "model": a["model"], "mode": a["mode"], "terminal": a["terminal"]})),
        "workspace_send" => Some(json!({"op": "send", "target": a["workspace"], "text": a["text"], "wait": a["wait"], "timeout": a["timeout"]})),
        "workspace_read" => Some(json!({"op": "read", "target": a["workspace"], "n": a["n"], "screen": a["screen"]})),
        "workspace_interrupt" => Some(json!({"op": "interrupt", "target": a["workspace"]})),
        "ask" => {
            let cwd = a["cwd"].as_str().map(str::to_string).unwrap_or_else(|| std::env::current_dir().map(|d| d.display().to_string()).unwrap_or(".".into()));
            Some(json!({"op": "ask", "cwd": cwd, "prompt": a["prompt"], "model": a["model"], "timeout": a["timeout"]}))
        }
        "crew_list" => Some(json!({"op": "crew"})),
        "job_add" => Some(json!({"op": "job_add", "crew": a["crew"], "title": a["title"], "prompt": a["prompt"]})),
        "job_list" => Some(json!({"op": "job_list", "crew": a["crew"]})),
        _ => None,
    }
}

fn text(v: &Value) -> Value {
    let t = match v {
        Value::String(s) => s.clone(),
        Value::Null => "done".into(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    };
    json!({"content": [{"type": "text", "text": t}]})
}

fn error(e: impl std::fmt::Display) -> Value {
    json!({"content": [{"type": "text", "text": e.to_string()}], "isError": true})
}

/// Runs one tool call against the app at `socket`.
pub async fn call(socket: &Path, name: &str, a: &Value) -> Value {
    let Some(req) = request(name, a) else { return error(format!("no tool {name}")) };
    if let Some(ms) = a["wait_ms"].as_u64().filter(|_| name == "ui_screenshot") {
        tokio::time::sleep(Duration::from_millis(ms.min(10_000))).await;
    }
    match ipc::call(socket, req).await {
        Err(e) => error(e),
        // The screenshot as an image (unless saved to a file).
        Ok(v) if name == "ui_screenshot" && v["png_base64"].is_string() => json!({"content": [
            {"type": "image", "data": v["png_base64"], "mimeType": "image/png"},
            {"type": "text", "text": format!("{}×{} px (scale {})", v["width"], v["height"], v["scale"])},
        ]}),
        // A plugin tool answers in MCP's form already.
        Ok(v) if name == "plugin_tool" => v,
        Ok(v) => text(&v),
    }
}

/// The MCP server on stdin/stdout. `only`: the groups to offer (all when empty).
pub async fn serve(socket: &Path, only: &[String]) -> anyhow::Result<()> {
    for g in only {
        anyhow::ensure!(GROUPS.contains(&g.as_str()), "no tool group {g:?}; the groups: {}", GROUPS.join(", "));
    }
    let groups: Vec<&str> = GROUPS.iter().copied().filter(|g| only.is_empty() || only.iter().any(|o| o == g)).collect();
    let offered: Vec<Value> = groups.iter().flat_map(|g| tools(g)).collect();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        let Some(id) = req.get("id").cloned() else { continue }; // notifications
        let result = match req["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "awak-control", "version": crate::update::CURRENT},
                "instructions": "Drives the running awak app: plugins (install, restart, logs, pages, actions, settings, tools, events), \
the window (state, navigate, screenshot, click, type), workspaces and the crew. To test a plugin: plugin_install with link, \
ui_navigate to its page, ui_screenshot, ui_click, then plugin_logs; after a rebuild, plugin_restart.",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": offered})),
            "tools/call" => {
                let name = req["params"]["name"].as_str().unwrap_or("");
                if offered.iter().any(|t| t["name"] == name) {
                    Ok(call(socket, name, &req["params"]["arguments"]).await)
                } else {
                    Ok(error(format!("no tool {name} here")))
                }
            }
            m => Err(json!({"code": -32601, "message": format!("unknown method {m}")})),
        };
        let reply = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        out.write_all(format!("{reply}\n").as_bytes()).await?;
        out.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every offered tool has a request, and names are unique.
    #[test]
    fn every_tool_maps_to_a_request() {
        let mut names = std::collections::HashSet::new();
        for g in GROUPS {
            for t in tools(g) {
                let n = t["name"].as_str().unwrap();
                assert!(names.insert(n.to_string()), "{n} twice");
                assert!(request(n, &json!({"name": "x", "workspace": "w"})).is_some(), "{n} has no request");
                assert_eq!(t["inputSchema"]["type"], "object");
            }
        }
        assert!(request("nope", &json!({})).is_none());
    }

    fn says(r: &Value) -> String {
        assert!(r["isError"] != true, "tool failed: {r}");
        r["content"][0]["text"].as_str().unwrap_or("").to_string()
    }

    /// Testing a plugin through the control tools, over the real socket:
    /// install (linked), page, action, settings, tool, event, logs, restart;
    /// and the window tools reach the window's channel (or say none is open).
    #[tokio::test(flavor = "multi_thread")]
    async fn plugin_testing_over_the_socket() {
        crate::plugins::tests::hello_binary();
        let data = std::env::temp_dir().join(format!("awak-ctl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        let listener = ipc::bind(&app.socket).await.unwrap();
        tokio::spawn(ipc::serve(app.clone(), listener));
        let sock = app.socket.clone();
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/hello");

        let r = call(&sock, "plugin_install", &json!({"folder": project, "link": true})).await;
        let v: Value = serde_json::from_str(&says(&r)).unwrap();
        assert_eq!((v["name"].as_str(), v["plugin"]["status"].as_str()), (Some("hello"), Some("running")), "{v}");

        let page: Value = serde_json::from_str(&says(&call(&sock, "plugin_page", &json!({"name": "hello"})).await)).unwrap();
        assert_eq!(page["title"], "Hello");
        let act: Value = serde_json::from_str(&says(&call(&sock, "plugin_action", &json!({"name": "hello", "action": "greet", "values": {"name": "Ana"}})).await)).unwrap();
        assert_eq!(act["toast"], "Hello Ana!");
        let set: Value = serde_json::from_str(&says(&call(&sock, "plugin_settings", &json!({"name": "hello", "values": {"greeting": "Hi"}})).await)).unwrap();
        assert_eq!(set["settings"]["greeting"], "Hi");
        let t = call(&sock, "plugin_tool", &json!({"tool": "hello__greet", "arguments": {"name": "Bob"}})).await;
        assert_eq!(t["content"][0]["text"], "Hi Bob!");

        let mut bus = app.tx.subscribe();
        let ev = says(&call(&sock, "plugin_event", &json!({"kind": "chat.finished", "event": {"workspace": {"id": "x", "name": "api"}}})).await);
        assert!(ev.contains("hello"), "{ev}");
        let note = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(crate::app::Out::Notify { body, .. }) = bus.recv().await {
                    return body;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(note, "api finished", "the plugin got the event");

        let logs = says(&call(&sock, "plugin_logs", &json!({"name": "hello"})).await);
        assert!(logs.contains("[awak] starting"), "{logs}");
        let _ = says(&call(&sock, "plugin_restart", &json!({"name": "hello"})).await);
        let list = says(&call(&sock, "plugin_list", &json!({})).await);
        assert!(list.contains("\"running\""), "{list}");

        // No window: the window tools say so.
        let r = call(&sock, "ui_state", &json!({})).await;
        assert!(r["isError"] == true && says_err(&r).contains("no awak window"), "{r}");
        // With a window (its channel stands in here): requests reach it.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<crate::app::UiCall>();
        *app.ui.lock().unwrap() = Some(tx);
        tokio::spawn(async move {
            while let Some((req, reply)) = rx.recv().await {
                let _ = reply.send(Ok(json!({"got": req})));
            }
        });
        let got: Value = serde_json::from_str(&says(&call(&sock, "ui_navigate", &json!({"to": "plugin", "plugin": "hello"})).await)).unwrap();
        assert_eq!((got["got"]["do"].as_str(), got["got"]["plugin"].as_str()), (Some("navigate"), Some("hello")));

        crate::plugins::stop(&app, "hello");
        let _ = std::fs::remove_dir_all(&data);
    }

    fn says_err(r: &Value) -> String {
        r["content"][0]["text"].as_str().unwrap_or("").to_string()
    }
}
