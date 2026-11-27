//! A test of GPUI (Zed's UI framework) for awak's chat view: one awak chat
//! log, read-only, in a virtual list (only the visible messages are laid out
//! and drawn). Run it next to awak to compare scrolling, text and feel.
//!
//!   gpui-chat [log.jsonl]
//!
//! Without a path it opens the largest chat log in awak's data folder.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Application, Bounds, Context, FontWeight, ListAlignment, ListState, SharedString, Window, WindowBounds,
    WindowOptions, div, list, prelude::*, px, rgb, size,
};
use serde_json::Value;

const BG: u32 = 0x16181d;
const PANEL: u32 = 0x1c1f26;
const PANEL2: u32 = 0x252933;
const BORDER: u32 = 0x323744;
const FG: u32 = 0xe3e6ec;
const MUTED: u32 = 0x8d94a3;
const ACCENT: u32 = 0xe8a15c;
const BLUE: u32 = 0x7fb5ff;

/// One row of the chat.
enum Item {
    You(SharedString),
    Reply(SharedString),
    Tool { name: SharedString, what: SharedString },
    End(SharedString),
    Note(SharedString),
}

/// awak's data folder (as awak picks it).
fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("AWAK_DATA") {
        return d.into();
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") { home.join("Library/Application Support/awak") } else { home.join(".local/share/awak") }
}

/// The largest chat log: a long chat is the point of the test.
fn largest_log() -> Option<PathBuf> {
    std::fs::read_dir(data_dir().join("logs"))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .map(|e| e.path())
}

fn short(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n { s.chars().take(n).collect::<String>() + "…" } else { s }
}

/// awak's log events as rows: your messages, Claude's text and tool calls,
/// turn ends and notes.
fn items(log: &str) -> Vec<Item> {
    let mut out = vec![];
    for v in log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        match v["type"].as_str() {
            Some("awak_user") => out.push(Item::You(v["text"].as_str().unwrap_or("").trim().to_string().into())),
            Some("assistant") => {
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => {
                            let t = b["text"].as_str().unwrap_or("").trim();
                            if !t.is_empty() {
                                out.push(Item::Reply(t.to_string().into()));
                            }
                        }
                        Some("tool_use") => {
                            let i = &b["input"];
                            let what = ["command", "file_path", "pattern", "description", "url", "query"]
                                .iter()
                                .find_map(|k| i[*k].as_str())
                                .map(|s| short(s, 140))
                                .unwrap_or_default();
                            out.push(Item::Tool { name: b["name"].as_str().unwrap_or("tool").to_string().into(), what: what.into() });
                        }
                        _ => {}
                    }
                }
            }
            Some("result") => {
                let secs = v["duration_ms"].as_u64().map(|ms| format!(" · {}s", ms / 1000)).unwrap_or_default();
                out.push(Item::End(format!("done{secs}").into()));
            }
            Some("awak_note") => out.push(Item::Note(v["text"].as_str().unwrap_or("").to_string().into())),
            _ => {}
        }
    }
    out
}

/// One row, drawn only while it is on screen.
fn row(item: &Item) -> AnyElement {
    let wrap = div().w_full().px_6().py_1p5();
    match item {
        Item::You(t) => wrap
            .flex()
            .justify_end()
            .child(div().max_w(px(640.)).px_3().py_2().rounded_lg().bg(rgb(PANEL2)).border_1().border_color(rgb(BORDER)).child(t.clone()))
            .into_any_element(),
        Item::Reply(t) => wrap.child(div().max_w(px(860.)).line_height(px(22.)).child(t.clone())).into_any_element(),
        Item::Tool { name, what } => wrap
            .child(
                div()
                    .max_w(px(860.))
                    .flex()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().font_weight(FontWeight::BOLD).text_color(rgb(ACCENT)).child(name.clone()))
                    .child(div().text_color(rgb(MUTED)).text_sm().child(what.clone())),
            )
            .into_any_element(),
        Item::End(t) => wrap.flex().justify_center().child(div().text_sm().text_color(rgb(MUTED)).child(t.clone())).into_any_element(),
        Item::Note(t) => wrap.flex().justify_center().child(div().text_sm().text_color(rgb(BLUE)).child(t.clone())).into_any_element(),
    }
}

struct Chat {
    title: SharedString,
    stats: SharedString,
    items: Arc<Vec<Item>>,
    state: ListState,
}

impl Render for Chat {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.items.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .text_size(px(15.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().font_weight(FontWeight::BOLD).text_size(px(17.)).child(self.title.clone()))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(self.stats.clone())),
            )
            .child(list(self.state.clone(), move |ix, _window, _cx| row(&items[ix])).flex_grow().w_full())
            .child(
                div().px_5().py_3().border_t_1().border_color(rgb(BORDER)).child(
                    div().px_3().py_2().rounded_md().bg(rgb(PANEL2)).text_color(rgb(MUTED)).child("Message box (not part of this test)"),
                ),
            )
    }
}

fn main() {
    let path = std::env::args().nth(1).map(PathBuf::from).or_else(largest_log);
    let started = Instant::now();
    let (title, items) = match &path {
        Some(p) => (
            p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(),
            items(&std::fs::read_to_string(p).unwrap_or_default()),
        ),
        None => ("no chat log found".into(), vec![]),
    };
    let stats = format!("{} rows · loaded in {} ms · GPUI 0.2.2", items.len(), started.elapsed().as_millis());
    eprintln!("{title}: {stats}");
    let items = Arc::new(items);
    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1100.), px(800.)), cx);
        cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |_, cx| {
            cx.new(|_| Chat {
                title: format!("awak chat · {title}").into(),
                stats: stats.into(),
                state: ListState::new(items.len(), ListAlignment::Bottom, px(800.)),
                items,
            })
        })
        .unwrap();
        cx.activate(true);
    });
}
