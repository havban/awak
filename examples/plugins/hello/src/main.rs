//! An awak plugin that uses every extension point, small enough to copy:
//! - a page ("Hello") with text, items, a table, a form and buttons;
//! - a sidebar section ("Hello") whose items a timer updates;
//! - settings: a greeting and a (secret) token;
//! - a tool for agents: `greet`;
//! - an event: when a chat finishes, a notification.
//!
//! Build: `cargo build --release -p awak-hello-plugin`, then copy
//! `target/release/hello-plugin` and `plugin.json` into
//! `<awak data>/plugins/hello/` and press Settings → Plugins → Reload.

use std::collections::HashMap;
use std::time::Duration;

use awak_plugin::*;

#[derive(Default)]
struct Hello {
    greeting: String,
    token_set: bool,
    ticks: u32,
    greeted: Vec<String>,
}

impl Plugin for Hello {
    fn info(&self) -> Info {
        Info::new("hello", env!("CARGO_PKG_VERSION"), "Shows what a plugin can add to awak")
            .page_with_icon("main", "Hello", "👋")
            .sidebar("Hello")
            .setting(Field::string("greeting", "Greeting").help("Used by the page and the greet tool").value("Hello"))
            .setting(Field::secret("token", "A secret").help("Stored by awak, shown to no one"))
            .tools()
            .event("chat.finished")
    }

    fn settings_changed(&mut self, s: &HashMap<String, String>, host: &Host) {
        self.greeting = s.get("greeting").filter(|g| !g.is_empty()).cloned().unwrap_or_else(|| "Hello".into());
        self.token_set = s.get("token").is_some_and(|t| !t.is_empty());
        host.refresh_page("main");
    }

    fn page(&mut self, _page: &str, host: &Host) -> View {
        let workspaces = host.workspaces().ok().and_then(|w| w.as_array().map(|a| a.len())).unwrap_or(0);
        let items = self.greeted.iter().map(|n| Item::new(n, n).subtitle(&format!("{} {n}", self.greeting)).status(Status::Ok).action("forget", "Forget")).collect();
        View::new("Hello")
            .text(&format!("This page comes from the **hello** plugin. awak has {workspaces} workspaces. Secret set: {}.", self.token_set))
            .form("greet", vec![Field::string("name", "Who to greet")], "Greet")
            .items(items)
            .table(&["Ticks", "Greeted"], vec![vec![self.ticks.to_string(), self.greeted.len().to_string()]])
            .buttons(vec![Action::new("clear", "Clear all"), Action::new("docs", "Open the docs")])
    }

    fn sidebar(&mut self, _host: &Host) -> Vec<Item> {
        vec![
            Item::new("ticks", &format!("{} ticks", self.ticks)).status(Status::Running),
            Item::new("greeted", &format!("{} greeted", self.greeted.len())).status(if self.greeted.is_empty() { Status::None } else { Status::Ok }),
        ]
    }

    fn action(&mut self, call: ActionCall, host: &Host) -> ActionResult {
        match call.action.as_str() {
            "greet" => {
                let name = call.values.get("name").cloned().unwrap_or_default();
                if name.trim().is_empty() {
                    return ActionResult::toast("Type a name first.");
                }
                self.greeted.push(name.trim().to_string());
                host.refresh_sidebar();
                ActionResult { toast: Some(format!("{} {}!", self.greeting, name.trim())), refresh: true, open: None }
            }
            "forget" => {
                self.greeted.retain(|n| Some(n) != call.item.as_ref());
                host.refresh_sidebar();
                ActionResult::refresh()
            }
            "clear" => {
                self.greeted.clear();
                host.refresh_sidebar();
                ActionResult::refresh()
            }
            "docs" => ActionResult::open("https://github.com/havban/awak/blob/main/docs/plugins.md"),
            _ => ActionResult::default(),
        }
    }

    fn tools(&self) -> Vec<Tool> {
        vec![Tool {
            name: "greet".into(),
            description: "Greets someone with the greeting set in awak's settings".into(),
            input_schema: json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
        }]
    }

    fn call_tool(&mut self, name: &str, args: &Value, _host: &Host) -> Result<String, String> {
        match name {
            "greet" => Ok(format!("{} {}!", self.greeting, args["name"].as_str().unwrap_or("there"))),
            _ => Err(format!("no tool {name}")),
        }
    }

    fn event(&mut self, ev: &Value, host: &Host) {
        if ev["type"] == "chat.finished" {
            let name = ev["workspace"]["name"].as_str().unwrap_or("a chat");
            host.notify("hello plugin", &format!("{} finished", name), None);
        }
    }

    fn tick_every(&self) -> Option<Duration> {
        Some(Duration::from_secs(30))
    }

    fn tick(&mut self, host: &Host) {
        self.ticks += 1;
        host.refresh_sidebar();
    }
}

fn main() {
    awak_plugin::run(Hello::default());
}
