---
name: awak-plugin
description: Create, build, install and test an awak plugin in Rust (awak-plugin crate, protocol awak-plugin/1) — pages, a sidebar section, settings, tools for agents, events, timers. Use when asked to make an awak plugin, extend awak (e.g. "a Jenkins plugin for awak", "show X in awak's sidebar", "give awak agents a tool for Y"), or fix one.
---

# Making an awak plugin

An awak plugin is **its own program**: awak starts it and talks JSON-RPC
2.0 with it over stdin/stdout (one JSON object per line). In Rust, the
`awak-plugin` crate does all the protocol work: implement the `Plugin`
trait and call `awak_plugin::run(...)`.

Read these before writing code (they are the source of truth):

- `docs/plugins.md` in the awak repository: the guide.
- `docs/plugin-api.md`: the protocol, every method and type.
- `examples/plugins/hello` (every extension point) and
  `examples/plugins/jenkins` (a real one): copy their shape.

If the awak repository is not at hand, clone it
(`git@github.com:havban/awak.git`) or ask the user where it is.

## 1. Decide what the plugin adds

Pick from these and write them down before coding:

| Need | Use |
|---|---|
| A screen of its own | a **page** (`Info::page`, `Plugin::page` → `View` of blocks) |
| Status at a glance | a **sidebar** section (`Info::sidebar`, `Plugin::sidebar` → `Vec<Item>`) |
| URLs, users, tokens | **settings** (`Info::setting(Field::string/secret/number/bool/select)`, `Plugin::settings_changed`) |
| Agents should be able to do it | **tools** (`Info::tools`, `Plugin::tools`, `Plugin::call_tool`) |
| React to chats or crew jobs finishing | **events** (`Info::event("chat.finished" / "job.finished")`, `Plugin::event`) |
| Poll something | a **timer** (`Plugin::tick_every`, `Plugin::tick`) |
| Do things in awak | `Host`: `notify`, `add_job`, `send`, `workspaces`, `crew`, `refresh_sidebar`, `refresh_page` |

Page blocks: `text` (markdown), `items` (cards: title, subtitle, status
ok/failed/running/waiting/info, url, buttons), `table`, `form` (fields +
submit), `buttons`. Buttons and forms arrive in `Plugin::action` with the
source, action id, item id and form values; answer with
`ActionResult::toast/refresh/open`.

## 2. Create the project

```sh
cargo new --bin <name>-plugin
cd <name>-plugin
cargo add awak-plugin --path <awak repo>/crates/awak-plugin
```

Add `plugin.json` next to `Cargo.toml`; `command` is the binary's name:

```json
{ "name": "<name>", "command": "./<name>-plugin", "description": "<one line>" }
```

`name`: letters, digits, `-`, `_`. Use the same name in `Info::new`.

## 3. Write it

Start from this and fill in only what step 1 chose:

```rust
use std::collections::HashMap;
use std::time::Duration;
use awak_plugin::*;

#[derive(Default)]
struct P { url: String }

impl Plugin for P {
    fn info(&self) -> Info {
        Info::new("<name>", env!("CARGO_PKG_VERSION"), "<one line>")
            .page_with_icon("main", "<Title>", "🔧")
            .sidebar("<Title>")
            .setting(Field::string("url", "URL"))
            .tools()
    }
    fn settings_changed(&mut self, s: &HashMap<String, String>, host: &Host) {
        self.url = s.get("url").cloned().unwrap_or_default();
        host.refresh_sidebar();
    }
    fn page(&mut self, _page: &str, _host: &Host) -> View {
        View::new("<Title>").text("…").items(vec![Item::new("id", "Title").status(Status::Ok).action("do", "Do it")])
    }
    fn sidebar(&mut self, _host: &Host) -> Vec<Item> { vec![] }
    fn action(&mut self, call: ActionCall, _host: &Host) -> ActionResult {
        ActionResult::toast(&format!("{} {:?}", call.action, call.item))
    }
    fn tools(&self) -> Vec<Tool> {
        vec![Tool { name: "status".into(), description: "…".into(), input_schema: json!({"type": "object", "properties": {}}) }]
    }
    fn call_tool(&mut self, name: &str, _args: &Value, _host: &Host) -> Result<String, String> {
        match name { "status" => Ok("…".into()), _ => Err(format!("no tool {name}")) }
    }
    fn tick_every(&self) -> Option<Duration> { None }
}

fn main() { awak_plugin::run(P::default()); }
```

Rules that matter:

- **stdout is the protocol.** Never `println!`; log with `eprintln!`
  (goes to awak's log) or `host.log(..)`.
- **Answer fast.** awak waits 30 s per request. Do slow work (network
  polling) in `tick`, keep the result in the struct, serve it from
  `page`/`sidebar`/`call_tool`.
- After `tick` or an event changes something, call
  `host.refresh_sidebar()` / `host.refresh_page("<id>")`.
- Secrets (`Field::secret`) arrive in clear text in `settings_changed`;
  never put them in pages, toasts, tool output or logs.
- Tool names: short, lowercase (`status`, `build`); agents see them as
  `mcp__awak__<plugin>__<tool>`. Give each a JSON Schema and a description
  that says when to use it.
- For HTTP, `ureq` (blocking) is simple and fits the plugin's loop (see
  the Jenkins example's `Cargo.toml`).

## 4. Test it without awak

Pipe protocol lines into the debug build and read the answers:

```sh
cargo build
{ printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocol":"awak-plugin/1","settings":{"url":"…"}}}' \
  '{"jsonrpc":"2.0","id":2,"method":"page/get","params":{"page":"main"}}' \
  '{"jsonrpc":"2.0","id":3,"method":"sidebar/get","params":{}}' \
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"status","arguments":{}}}'; sleep 2; } \
  | ./target/debug/<name>-plugin
```

Check: `initialize` returns `"protocol":"awak-plugin/1"` and the
contributions; every page/sidebar/tool answer is well-formed (see
docs/plugin-api.md). For external services, test against a small fake
server (the Jenkins example was tested that way) rather than production.

Unit tests can drive `awak_plugin::serve(plugin, input, output)` with
in-memory streams (see the crate's own test).

## 5. Install it in awak

```sh
awak plugin install --link .        # while developing: runs target/debug in place
cargo build && awak plugin restart <name>   # after each change
awak plugin install .               # for real: release build, copied into awak
awak plugin list
```

From a git repo (one or several plugin folders; a branch is updated
automatically, a tag or commit is pinned):

```sh
awak plugin find --git git@example.com:acme/awak-plugins.git            # its plugin folders
awak plugin install --git git@example.com:acme/awak-plugins.git --ref main --path plugins/<name>
awak plugin update <name>           # fetch and reinstall now (--force: even at the same commit)
```

Keep each plugin in its own folder with its `plugin.json`; a Rust one
must build on its own from that folder.

Or in the desktop app: Settings → Plugins → *Install from folder* (or
*Add from git*). Then
fill in its settings there. Its page is in the sidebar under *Plugins*.
New tools reach a chat when its Claude next starts (a new chat, or stop
and resume).

### Test it in the running awak (when `awak mcp-control` is available)

If the session has awak's control tools (`plugin_install`, `ui_screenshot`,
…; set up with `claude mcp add awak -- awak mcp-control --only
plugins,window`), check the plugin in the real app too:

1. `plugin_install` the project with `link: true`; check its status in
   the answer (`running`, or the error).
2. `ui_navigate` to `plugin` with its page, `ui_screenshot` with
   `wait_ms: 500`, and look at it: titles, forms, items, tables.
3. `ui_click` each button and form (form values go in `values`); check
   the answer's toast and the refreshed view in `ui_state`.
4. `plugin_settings`, `plugin_tool` for its tools, `plugin_event` for
   events it listens to.
5. `plugin_logs` after anything odd. After a fix: `cargo build`, then
   `plugin_restart`.

Don't install into the user's awak without saying so; remove a test
plugin afterwards (`plugin_remove`) unless they want to keep it.

## 6. Report

Tell the user what the plugin adds (pages, sidebar, settings, tools,
events), how it was tested, and how to install it (`awak plugin install
<folder>`), plus anything it needs from them (URLs, tokens in Settings →
Plugins).
