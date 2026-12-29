//! Turns a workspace transcript into display items.

use std::collections::{HashMap, HashSet};

use iced::widget::{markdown, text_editor};
use serde_json::Value;

pub enum Item {
    /// `text` as sent; `shown` without the attached files' paths, which
    /// show as thumbnails or chips (`files`).
    User { text: String, from: Option<String>, shown: String, files: Vec<std::path::PathBuf>, queue: Queue, at: String },
    Text { raw: String, rich: super::rich::Rich },
    Thinking(String),
    Tool { name: String, summary: String, input: Value, result: Option<(String, bool)> },
    Perm { req: Value, plan: Option<markdown::Content>, decision: Option<String> },
    Result { label: String, err: bool },
    Sys { text: String, err: bool },
    /// A sub-agent (the Agent tool); its steps are in `ChatLog::subs`.
    Agent { id: String },
    /// The Concierge's own word (awak's, not Claude's: concierge.rs).
    Concierge(String),
}

impl Item {
    /// Its text, as searched (Search in the chat).
    pub fn search_text(&self) -> String {
        match self {
            Item::User { shown, .. } => shown.clone(),
            Item::Text { raw, .. } => raw.clone(),
            Item::Thinking(t) => t.clone(),
            Item::Tool { name, summary, input, result } => format!("{name} {summary} {input} {}", result.as_ref().map(|r| r.0.as_str()).unwrap_or("")),
            Item::Perm { req, .. } => req.to_string(),
            Item::Result { label, .. } => label.clone(),
            Item::Sys { text, .. } => text.clone(),
            Item::Agent { .. } => String::new(),
            Item::Concierge(t) => t.clone(),
        }
    }
}

/// The chat items holding `query` (case aside), oldest first.
pub fn search(items: &[Item], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    items.iter().enumerate().filter(|(_, it)| it.search_text().to_lowercase().contains(&q)).map(|(i, _)| i).collect()
}

/// A message as shown: without the `<pasted_content>` wrapper Claude Code
/// puts around a long paste (terminal and Remote Control chats), and with
/// awak's "[from …] " label taken off as who sent it.
pub fn user_text(from: Option<&str>, text: &str) -> (Option<String>, String) {
    let mut t = text.trim().to_string();
    if t.starts_with("<pasted_content") {
        if let Some(end) = t.find('>') {
            t = t[end + 1..].to_string();
        }
        if let Some(close) = t.rfind("</pasted_content") {
            t.truncate(close);
        }
        t = t.trim().to_string();
    }
    let mut from = from.map(str::to_string);
    if let Some(rest) = t.strip_prefix("[from ")
        && let Some(end) = rest.find("] ")
        && from.as_deref().is_none_or(|f| f == &rest[..end])
    {
        from = Some(rest[..end].to_string());
        t = rest[end + 2..].to_string();
    }
    (from, t)
}

/// A sub-agent's state and its own steps (sub-agents of its own included).
#[derive(Default)]
pub struct Sub {
    pub desc: String,
    pub kind: String,
    /// A shell command in the background, not an agent: no steps, nobody to
    /// message.
    pub command: bool,
    /// running, completed, failed or stopped.
    pub status: String,
    pub progress: String,
    pub tokens: u64,
    pub uses: u64,
    pub task_id: Option<String>,
    pub items: Vec<Item>,
    /// Its progress lines, in order. An agent started by a sub-agent sends
    /// no messages of its own, only these.
    pub history: Vec<String>,
    /// A forked command (a skill like /code-review): Claude sends its
    /// steps only when it is done.
    pub fork: bool,
}

/// The answer to one of Claude's questions: options picked, plus anything
/// typed in "Type your own answer".
#[derive(Default, Clone, Debug)]
pub struct Answer {
    pub picked: Vec<String>,
    pub typed: String,
}

impl Answer {
    /// What Claude receives: the picked options and the typed text, joined
    /// with ", " (Claude Code's format for several choices).
    pub fn text(&self) -> String {
        let mut parts = self.picked.clone();
        if !self.typed.trim().is_empty() {
            parts.push(self.typed.trim().to_string());
        }
        parts.join(", ")
    }
}

/// Where a message you sent is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    /// Waiting in awak (editable) until Claude's next step or turn.
    Queued,
    /// With Claude, not read yet (read when its current step ends).
    Sent,
    /// Read by Claude.
    Taken,
    /// Claude stopped before taking it: it was not delivered.
    Lost,
    /// From before awak tracked this.
    Old,
}

#[derive(Default)]
pub struct ChatLog {
    pub items: Vec<Item>,
    /// Tool calls by id: where they are (None: the main list, else the
    /// sub-agent's) and their index there.
    tools: HashMap<String, (Option<String>, usize)>,
    /// Sub-agents by the id of their Agent call.
    pub subs: HashMap<String, Sub>,
    /// Sub-agent task id → Agent call id.
    tasks: HashMap<String, String>,
    /// A forked command's messages carry "forked-command-<name>": its card.
    forks: HashMap<String, String>,
    /// Sub-agents folded open (or shut, when running).
    pub toggled: HashSet<String>,
    perms: HashMap<String, usize>,
    /// What the chat produced: links and files (the Outputs panel).
    pub outputs: crate::outputs::Outputs,
    /// Messages Claude has not taken yet, oldest first: shown after the
    /// chat; each joins it where Claude takes it.
    pub pending: Vec<(String, Item)>,
    /// Waiting ones already with Claude (sent during one of its steps): read
    /// when the step ends, no longer editable.
    pub with_claude: HashSet<String>,
    /// Streaming text of the reply being written.
    pub draft: Option<markdown::Content>,
    /// Expanded tool calls (by item index).
    pub expanded: HashSet<usize>,
    /// Answers to AskUserQuestion prompts: request id → question → answer.
    pub answers: HashMap<String, HashMap<String, Answer>>,
    /// Items shown as selectable text instead of their normal view.
    pub selecting: HashMap<usize, text_editor::Content>,
    /// Item whose right-click menu is open.
    pub menu: Option<usize>,
    /// Highest event sequence number seen. An event can reach the view twice:
    /// once in the log read from disk, once live from the event bus.
    last_seq: u64,
    /// A routine check's turn (a schedule, a watch) while it runs: held back
    /// until its reply says whether it found anything.
    routine: Option<Vec<Value>>,
    /// Routine checks' turns, newest last: the Routine panel. Quiet ones
    /// ("Nothing new") stay out of the chat.
    pub routines: Vec<Routine>,
}

/// One routine check's turn, for the Routine panel.
#[derive(Clone, Debug)]
pub struct Routine {
    /// What started it ("schedule Slack check", "awak watch").
    pub from: String,
    pub at: String,
    /// Its reply.
    pub text: String,
    /// It found nothing: kept out of the chat.
    pub quiet: bool,
}

/// A message from a routine check (a schedule, a watch), not from a person.
pub fn routine_from(from: Option<&str>) -> bool {
    from.is_some_and(|f| f.starts_with("schedule ") || f == "awak watch")
}

/// What a routine check did that the user should see: a post in Slack or
/// Teams, a reply drafted, a job, a review, a message to another chat, a
/// notification. A check that did none of these only looked, whatever its
/// reply says: it stays in the Routine panel.
pub fn acted(events: &[Value]) -> bool {
    const DOES: &[&str] = &["awak reply draft", "awak reply sent", "awak job add", "awak notify", "awak review request", "awak send ", "awak new ", "awak review logged"];
    // It asked the user something (a question, a permission).
    if events.iter().any(|e| e["type"] == "awak_perm") {
        return true;
    }
    events.iter().filter(|e| e["type"] == "assistant").flat_map(|e| e["message"]["content"].as_array().cloned().unwrap_or_default()).filter(|b| b["type"] == "tool_use").any(|b| {
        let name = b["name"].as_str().unwrap_or("");
        crate::posts::posting(name, &b["input"]).is_some() || (name == "Bash" && b["input"]["command"].as_str().is_some_and(|c| DOES.iter().any(|d| c.contains(d))))
    })
}


/// Longest tool output shown, to keep layout fast.
const MAX_SHOWN: usize = 4000;

fn clip(s: &str) -> String {
    if s.len() <= MAX_SHOWN {
        return s.to_string();
    }
    let cut: String = s.chars().take(MAX_SHOWN).collect();
    format!("{cut}\n…")
}

pub fn tool_summary(name: &str, i: &Value) -> String {
    let s = |k: &str| i[k].as_str().unwrap_or("").to_string();
    match name {
        "Bash" => s("command"),
        "Read" | "Write" | "Edit" | "NotebookEdit" => {
            let p = s("file_path");
            if p.is_empty() { s("notebook_path") } else { p }
        }
        "Grep" | "Glob" => {
            let path = s("path");
            if path.is_empty() { s("pattern") } else { format!("{}  in {path}", s("pattern")) }
        }
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Task" | "Agent" => s("description"),
        "TodoWrite" => format!("{} todos", i["todos"].as_array().map(Vec::len).unwrap_or(0)),
        _ => i
            .as_object()
            .and_then(|o| o.values().find_map(|v| v.as_str()))
            .unwrap_or("")
            .to_string(),
    }
    .lines()
    .next()
    .unwrap_or("")
    .to_string()
}

/// When an event was recorded, in local time: "14:32" today, else with
/// the day ("Wed 26 Nov 14:32").
pub fn when(ev: &Value) -> String {
    let Some(t) = ev["ts"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) else { return String::new() };
    let t = t.with_timezone(&chrono::Local);
    if t.date_naive() == chrono::Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%a %d %b %H:%M").to_string() }
}

fn account_and_when(ev: &Value) -> String {
    let at = when(ev);
    match ev["account"].as_str() {
        Some(a) if at.is_empty() => a.to_string(),
        Some(a) => format!("{a} · {at}"),
        None => at,
    }
}

fn duration(ms: Option<u64>) -> String {
    match ms {
        Some(ms) => {
            let s = ms / 1000;
            if s < 60 { format!(" · {s}s") } else { format!(" · {}m {}s", s / 60, s % 60) }
        }
        None => String::new(),
    }
}

/// Links in a message: Markdown `[text](url)` targets and bare http(s) URLs.
pub fn links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut push = |u: &str| {
        let u = u.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '"', '`']).to_string();
        if !u.is_empty() && !out.contains(&u) {
            out.push(u);
        }
    };
    for (i, _) in text.match_indices("](") {
        let rest = &text[i + 2..];
        if let Some(end) = rest.find(')') {
            let target = rest[..end].split_whitespace().next().unwrap_or("");
            if target.contains("://") || target.starts_with("mailto:") {
                push(target);
            }
        }
    }
    for scheme in ["https://", "http://"] {
        for (i, _) in text.match_indices(scheme) {
            let rest = &text[i..];
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '<' | '"' | '`' | ']')).unwrap_or(rest.len());
            push(&rest[..end]);
        }
    }
    out
}

/// A one-line "what is it doing" from a transcript event: the latest reply
/// text or tool call.
pub fn snippet(ev: &Value) -> Option<String> {
    match ev["type"].as_str()? {
        "assistant" => ev["message"]["content"].as_array()?.iter().rev().find_map(|b| match b["type"].as_str()? {
            "text" => b["text"].as_str().filter(|t| !t.trim().is_empty()).map(|t| t.trim().to_string()),
            "tool_use" => {
                let name = b["name"].as_str().unwrap_or("tool");
                Some(format!("{name}: {}", tool_summary(name, &b["input"])))
            }
            _ => None,
        }),
        "result" => ev["result"].as_str().filter(|t| !t.trim().is_empty()).map(|t| t.trim().to_string()),
        "awak_user" => ev["text"].as_str().map(|t| format!("You: {t}")),
        _ => None,
    }
}

impl ChatLog {
    /// The text of an item, as plain text (Markdown source for replies).
    pub fn plain(&self, i: usize) -> String {
        match self.items.get(i) {
            Some(Item::User { text, .. }) => text.clone(),
            Some(Item::Text { raw, .. }) => raw.clone(),
            Some(Item::Thinking(t)) => t.clone(),
            Some(Item::Tool { name, summary, input, result }) => {
                let mut s = format!("{name} {summary}");
                if name == "Bash" {
                    s = input["command"].as_str().unwrap_or(summary).to_string();
                }
                if let Some((out, _)) = result {
                    s.push_str("\n\n");
                    s.push_str(out);
                }
                s
            }
            Some(Item::Perm { req, .. }) => serde_json::to_string_pretty(&req["input"]).unwrap_or_default(),
            Some(Item::Result { label, .. }) => label.clone(),
            Some(Item::Concierge(t)) => t.clone(),
            Some(Item::Sys { text, .. }) => text.clone(),
            Some(Item::Agent { id }) => self.subs.get(id).map(|s| format!("{} {}: {}", s.kind, s.desc, s.progress)).unwrap_or_default(),
            None => String::new(),
        }
    }

    /// The main list, or a sub-agent's.
    /// The card a sub-agent's message goes in: its Agent call's, or a
    /// forked command's.
    fn card_of(&self, parent: &str) -> Option<String> {
        if self.subs.contains_key(parent) {
            return Some(parent.to_string());
        }
        self.forks.get(parent).cloned()
    }

    fn list(&mut self, at: &Option<String>) -> &mut Vec<Item> {
        match at.as_ref().and_then(|id| self.subs.get_mut(id)) {
            Some(s) => &mut s.items,
            None => &mut self.items,
        }
    }

    /// The sub-agents still running, in chat order, each after its parent:
    /// (depth, id). For the "Running now" strip above the message box, which
    /// stays in view however far the chat has scrolled.
    pub fn running(&self) -> Vec<(usize, String)> {
        fn walk(log: &ChatLog, items: &[Item], depth: usize, out: &mut Vec<(usize, String)>) {
            for it in items {
                if let Item::Agent { id } = it
                    && let Some(s) = log.subs.get(id) {
                        let running = s.status == "running";
                        if running {
                            out.push((depth, id.clone()));
                        }
                        walk(log, &s.items, depth + usize::from(running), out);
                    }
            }
        }
        let mut out = vec![];
        walk(self, &self.items, 0, &mut out);
        out
    }

    /// Claude's process ended (or a new one started): its sub-agents and
    /// background commands ended with it, though it never said so.
    pub fn stop_running(&mut self) {
        for s in self.subs.values_mut().filter(|s| s.status == "running") {
            s.status = "stopped".into();
        }
        // Its open tool calls too: their results never come.
        for it in self.items.iter_mut().chain(self.subs.values_mut().flat_map(|s| s.items.iter_mut())) {
            if let Item::Tool { result: r @ None, .. } = it {
                *r = Some(("Stopped before it finished.".into(), false));
            }
        }
    }

    /// Whether a sub-agent's card is open: running ones open, finished ones
    /// shut, unless toggled.
    pub fn sub_open(&self, id: &str) -> bool {
        let running = self.subs.get(id).is_some_and(|s| s.status == "running" && !s.command);
        running != self.toggled.contains(id)
    }

    pub fn select(&mut self, i: usize) {
        let text = self.plain(i);
        self.selecting.insert(i, text_editor::Content::with_text(&text));
        self.menu = None;
    }

    #[cfg(test)]
    pub fn from_events(evs: &[Value]) -> Self {
        Self::from_events_on(evs, None)
    }

    /// With the Jira site from Settings, for bare ticket keys until the
    /// chat names its own.
    pub fn from_events_on(evs: &[Value], jira_site: Option<String>) -> Self {
        let mut log = ChatLog::default();
        log.outputs.site = jira_site;
        for e in evs {
            log.push(e);
        }
        log
    }

    pub fn delta(&mut self, text: &str) {
        // A routine check's reply streams out of sight.
        if self.routine.is_some() {
            return;
        }
        self.draft.get_or_insert_with(markdown::Content::new).push_str(text);
    }

    pub fn push(&mut self, ev: &Value) {
        if let Some(seq) = ev["seq"].as_u64() {
            if seq <= self.last_seq {
                return;
            }
            self.last_seq = seq;
        }
        let kind = ev["type"].as_str().unwrap_or("");
        // A routine check's turn: held back until its reply.
        if kind == "awak_user" && routine_from(ev["from"].as_str()) {
            self.flush_routine();
            self.routine = Some(vec![ev.clone()]);
            return;
        }
        // About a message from before the check (one still waiting, not the
        // check's own): it is the chat's. Claude taking it in this turn makes
        // the turn more than the check's, so it shows after all.
        if self.routine.is_some()
            && matches!(kind, "awak_taken" | "awak_sent" | "awak_unqueued")
            && ev["uuid"].as_str().is_some_and(|u| self.pending.iter().any(|(p, _)| p == u))
        {
            if kind == "awak_taken" {
                self.flush_routine();
            }
            self.apply(ev);
            return;
        }
        if let Some(held) = self.routine.as_mut() {
            if kind == "awak_user" {
                // Someone wrote meanwhile: the check's turn shows after all.
                self.flush_routine();
            } else if kind == "awak_perm" {
                // It asks the user (a question, a permission): the turn waits
                // for them and cannot end, so it shows now, card and all.
                self.flush_routine();
            } else {
                held.push(ev.clone());
                if kind == "result" && ev["parent_tool_use_id"].is_null() && ev["subtype"] != "interim" {
                    let held = self.routine.take().unwrap_or_default();
                    let text = ev["result"].as_str().unwrap_or("").trim().to_string();
                    let quiet = !acted(&held);
                    let from = held.first().and_then(|e| e["from"].as_str()).unwrap_or("").to_string();
                    self.routines.push(Routine { from, at: when(ev), text: text.clone(), quiet });
                    if self.routines.len() > 50 {
                        self.routines.remove(0);
                    }
                    if !quiet {
                        for e in held {
                            self.apply(&e);
                        }
                    }
                }
                return;
            }
        }
        self.apply(ev);
    }

    /// A held routine turn shown after all (someone wrote during it).
    fn flush_routine(&mut self) {
        for e in self.routine.take().unwrap_or_default() {
            self.apply(&e);
        }
    }

    fn apply(&mut self, ev: &Value) {
        match ev["type"].as_str().unwrap_or("") {
            "awak_user" => {
                let (from, text) = user_text(ev["from"].as_str(), ev["text"].as_str().unwrap_or(""));
                self.outputs.add_asked(&text);
                let (shown, files) = crate::uploads::attachments(&text);
                // With an id, it waits until Claude says it took it (older
                // messages have none: taken).
                match ev["uuid"].as_str() {
                    Some(u) => {
                        let queue = if ev["held"] == false {
                            self.with_claude.insert(u.to_string());
                            Queue::Sent
                        } else {
                            Queue::Queued
                        };
                        self.pending.push((u.to_string(), Item::User { text, from, shown, files, queue, at: account_and_when(ev) }));
                    }
                    None => self.items.push(Item::User { text, from, shown, files, queue: Queue::Old, at: account_and_when(ev) }),
                }
            }
            "assistant" => {
                // A sub-agent's messages carry the id of the Agent call that
                // started it: they go in its card, not the main chat.
                let into = ev["parent_tool_use_id"].as_str().and_then(|p| self.card_of(p));
                if into.is_none() {
                    self.draft = None;
                }
                for b in ev["message"]["content"].as_array().into_iter().flatten() {
                    let item = match b["type"].as_str().unwrap_or("") {
                        "text" => {
                            let t = b["text"].as_str().unwrap_or("");
                            if t.trim().is_empty() {
                                continue;
                            }
                            self.outputs.add_text(t);
                            Item::Text { raw: t.to_string(), rich: super::rich::Rich::with_site(t, self.outputs.jira_site()) }
                        }
                        "thinking" => {
                            let t = b["thinking"].as_str().unwrap_or("");
                            if t.trim().is_empty() {
                                continue;
                            }
                            Item::Thinking(t.to_string())
                        }
                        "tool_use" => {
                            let name = b["name"].as_str().unwrap_or("tool").to_string();
                            let id = b["id"].as_str().unwrap_or("").to_string();
                            if let Some(f) = crate::outputs::written_file(&name, &b["input"]) {
                                self.outputs.add_file(&f);
                            }
                            self.outputs.add_text(&b["input"].to_string());
                            if matches!(name.as_str(), "Agent" | "Task") && !id.is_empty() {
                                let i = &b["input"];
                                self.subs.insert(
                                    id.clone(),
                                    Sub {
                                        desc: i["description"].as_str().unwrap_or("sub-agent").to_string(),
                                        kind: i["subagent_type"].as_str().unwrap_or("Agent").to_string(),
                                        command: false,
                                        status: "running".into(),
                                        ..Sub::default()
                                    },
                                );
                                let n = self.list(&into).len();
                                self.tools.insert(id.clone(), (into.clone(), n));
                                Item::Agent { id }
                            } else {
                                if !id.is_empty() {
                                    let n = self.list(&into).len();
                                    self.tools.insert(id, (into.clone(), n));
                                }
                                Item::Tool { summary: tool_summary(&name, &b["input"]), name, input: b["input"].clone(), result: None }
                            }
                        }
                        _ => continue,
                    };
                    self.list(&into).push(item);
                }
            }
            "system" => {
                let task = ev["task_id"].as_str().map(str::to_string);
                let tool = ev["tool_use_id"].as_str().map(str::to_string);
                // The card: the Agent call's, or (a task started some other way,
                // e.g. by a multi-agent step) its own, under the call that
                // started it or in the main list.
                let mut key = task.as_ref().and_then(|t| self.tasks.get(t).cloned()).or_else(|| tool.clone().filter(|t| self.subs.contains_key(t)));
                if key.is_none() && ev["subtype"] == "task_started"
                    && let Some(t) = &task {
                        let k = format!("task:{t}");
                        self.subs.insert(
                            k.clone(),
                            Sub {
                                desc: ev["description"].as_str().unwrap_or("task").to_string(),
                                kind: ev["subagent_type"].as_str().unwrap_or(match ev["task_type"].as_str() {
                                    // Claude's own words for them.
                                    Some("local_bash") => "Command",
                                    Some("local_agent") => "Agent",
                                    t => t.unwrap_or("Task"),
                                }).to_string(),
                                command: ev["task_type"] == "local_bash",
                                status: "running".into(),
                                ..Sub::default()
                            },
                        );
                        // A forked command ("/code-review"): its messages come
                        // as "forked-command-code-review", when it is done.
                        if let Some(name) = ev["description"].as_str().and_then(|d| d.strip_prefix('/')).filter(|_| tool.is_none()) {
                            let name = name.split_whitespace().next().unwrap_or(name);
                            self.forks.insert(format!("forked-command-{name}"), k.clone());
                            if let Some(s) = self.subs.get_mut(&k) {
                                s.fork = true;
                            }
                        }
                        let at = tool.as_ref().and_then(|t| self.tools.get(t)).map(|(c, _)| c.clone()).unwrap_or(None);
                        self.list(&at).push(Item::Agent { id: k.clone() });
                        key = Some(k);
                    }
                let Some(key) = key else { return };
                if let Some(t) = &task {
                    self.tasks.insert(t.clone(), key.clone());
                }
                let Some(s) = self.subs.get_mut(&key) else { return };
                match ev["subtype"].as_str().unwrap_or("") {
                    "task_started" => {
                        if let Some(d) = ev["description"].as_str() {
                            s.desc = d.to_string();
                        }
                        s.task_id = ev["task_id"].as_str().map(str::to_string);
                    }
                    "task_progress" => {
                        s.progress = ev["description"].as_str().unwrap_or("").to_string();
                        if !s.progress.is_empty() && s.history.last() != Some(&s.progress) {
                            s.history.push(s.progress.clone());
                        }
                        s.tokens = ev["usage"]["total_tokens"].as_u64().unwrap_or(s.tokens);
                        s.uses = ev["usage"]["tool_uses"].as_u64().unwrap_or(s.uses);
                    }
                    "task_updated" | "task_notification" => {
                        let st = ev["patch"]["status"].as_str().or(ev["status"].as_str()).unwrap_or("");
                        s.status = match st {
                            "completed" => "completed",
                            "failed" => "failed",
                            "killed" | "stopped" => "stopped",
                            _ => return,
                        }
                        .into();
                    }
                    _ => {}
                }
            }
            "user" => {
                for b in ev["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] != "tool_result" {
                        continue;
                    }
                    let Some((at, i)) = b["tool_use_id"].as_str().and_then(|id| self.tools.get(id)).cloned() else { continue };
                    let out = match &b["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(parts) => {
                            parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")
                        }
                        _ => String::new(),
                    };
                    self.outputs.add_text(&out);
                    if let Some(Item::Tool { result, .. }) = self.list(&at).get_mut(i) {
                        *result = Some((clip(&out), b["is_error"].as_bool().unwrap_or(false)));
                    }
                }
            }
            "awak_perm" => {
                let req = ev["request"].clone();
                if let Some(id) = req["request_id"].as_str() {
                    self.perms.insert(id.to_string(), self.items.len());
                }
                let plan = (req["tool_name"] == "ExitPlanMode")
                    .then(|| markdown::Content::parse(req["input"]["plan"].as_str().unwrap_or("")));
                self.items.push(Item::Perm { req, plan, decision: None });
            }
            "awak_perm_answer" => {
                let i = ev["request_id"].as_str().and_then(|id| self.perms.get(id)).copied();
                if let Some(Item::Perm { decision, .. }) = i.and_then(|i| self.items.get_mut(i)) {
                    *decision = ev["decision"].as_str().map(str::to_string);
                }
            }
            "result" => {
                self.draft = None;
                let err = ev["is_error"].as_bool().unwrap_or(false);
                let mut label = if err {
                    format!("stopped ({})", ev["subtype"].as_str().unwrap_or("error"))
                } else if ev["subtype"] == "interrupted" {
                    "stopped".to_string()
                } else if ev["subtype"] == "interim" {
                    // The turn ended, but sub-agents still run in the background.
                    let n = ev["background"].as_u64().unwrap_or(1);
                    format!("still working: waiting for {n} background task{}", if n == 1 { "" } else { "s" })
                } else {
                    "done".to_string()
                };
                // A turn that ended with nothing left in the background (awak
                // says "interim" otherwise): no sub-agent of it still runs,
                // even one whose end was never seen (it finished while the
                // chat was on the phone, say).
                if ev["subtype"] != "interim" {
                    let to = if err || ev["subtype"] == "interrupted" { "stopped" } else { "completed" };
                    for s in self.subs.values_mut().filter(|s| s.status == "running") {
                        s.status = to.into();
                    }
                }
                label.push_str(&duration(ev["duration_ms"].as_u64()));
                let at = account_and_when(ev);
                if !at.is_empty() {
                    label.push_str(&format!(" · {at}"));
                }
                self.items.push(Item::Result { label, err });
            }
            "awak_sent" => {
                if let Some(u) = ev["uuid"].as_str() {
                    self.with_claude.insert(u.to_string());
                    if let Some((_, Item::User { queue, .. })) = self.pending.iter_mut().find(|(x, _)| x == u) {
                        *queue = Queue::Sent;
                    }
                }
            }
            // Taken back to be edited: it was never sent.
            "awak_unqueued" => {
                let u = ev["uuid"].as_str().unwrap_or("");
                self.pending.retain(|(id, _)| id != u);
            }
            "awak_taken" => {
                let at = ev["uuid"].as_str().and_then(|u| self.pending.iter().position(|(id, _)| id == u));
                if let Some((_, mut it)) = at.map(|i| self.pending.remove(i)) {
                    if let Item::User { queue, .. } = &mut it {
                        *queue = Queue::Taken;
                    }
                    self.items.push(it);
                }
            }
            "awak_concierge" => self.items.push(Item::Concierge(ev["text"].as_str().unwrap_or("").to_string())),
            "awak_init" => {
                self.stop_running();
                let model = ev["model"].as_str().map(|m| format!(" · {m}")).unwrap_or_default();
                self.items.push(Item::Sys { text: format!("{} started{model}", ev["agent"].as_str().unwrap_or("Claude")), err: false });
            }
            "awak_exit" => {
                self.stop_running();
                // Messages Claude had not read stay waiting: awak sends them
                // to the next Claude (chat::redeliver), or they are edited.
                let ok = ev["ok"].as_bool().unwrap_or(false);
                let who = ev["agent"].as_str().unwrap_or("Claude");
                let text = match (ok, ev["detail"].as_str()) {
                    (true, _) => format!("{who} stopped"),
                    (false, Some(d)) => format!("{who} exited with an error ({d})"),
                    (false, None) => format!("{who} exited with an error"),
                };
                self.items.push(Item::Sys { text, err: !ok });
            }
            "awak_stderr" => {
                self.items.push(Item::Sys { text: clip(ev["text"].as_str().unwrap_or("")), err: true });
            }
            "awak_clear" => self.items.push(Item::Sys { text: "— new conversation —".into(), err: false }),
            "awak_note" => {
                // awak quit under it (chat::note_cut_off).
                if ev["ended"] == true {
                    self.stop_running();
                }
                self.items.push(Item::Sys { text: ev["text"].as_str().unwrap_or("").to_string(), err: false });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// awak's note just before a watch's check: Claude took it in the check's
    /// turn. It is read (not left waiting), and the turn, which answered it
    /// too, shows in the chat.
    #[test]
    fn a_note_taken_in_a_checks_turn_is_read() {
        let j = |v: serde_json::Value| v;
        let evs = [
            j(serde_json::json!({"seq": 1, "type": "awak_user", "from": "awak", "text": "[from awak] The crew's shared memory changed", "uuid": "note", "held": false})),
            j(serde_json::json!({"seq": 2, "type": "awak_user", "from": "awak watch", "text": "[from awak watch] Teams Activity: nothing new", "uuid": "check", "held": true})),
            j(serde_json::json!({"seq": 3, "type": "awak_taken", "uuid": "note"})),
            j(serde_json::json!({"seq": 4, "type": "awak_sent", "uuid": "check"})),
            j(serde_json::json!({"seq": 5, "type": "awak_taken", "uuid": "check"})),
            j(serde_json::json!({"seq": 6, "type": "assistant", "message": {"content": [{"type": "text", "text": "Read TEAM.md again; following it."}]}})),
            j(serde_json::json!({"seq": 7, "type": "result", "subtype": "success", "result": "Read TEAM.md again; following it."})),
        ];
        let log = ChatLog::from_events(&evs);
        assert!(log.pending.is_empty(), "nothing left waiting: {:?}", log.pending.iter().map(|p| &p.0).collect::<Vec<_>>());
        assert!(log.items.iter().any(|i| matches!(i, Item::Text { raw, .. } if raw.contains("TEAM.md"))), "the reply shows");
    }

    /// A routine check's quiet turn stays out of the chat and goes to the
    /// Routine panel; one that found something shows as usual; one that
    /// someone writes into shows too.
    #[test]
    fn quiet_routine_turns_leave_the_chat() {
        let mut log = ChatLog::default();
        let check = |seq: u64, from: &str| serde_json::json!({"seq": seq, "type": "awak_user", "text": "Check Slack", "from": from});
        let reply = |seq: u64, text: &str| serde_json::json!({"seq": seq, "type": "result", "subtype": "success", "result": text});
        let tool = |seq: u64| serde_json::json!({"seq": seq, "type": "assistant", "message": {"content": [{"type": "tool_use", "id": format!("t{seq}"), "name": "slack_search", "input": {}}]}});
        for e in [check(1, "schedule Slack check"), tool(2), reply(3, "Nothing new in Slack.")] {
            log.push(&e);
        }
        assert!(log.items.is_empty(), "a quiet check: nothing in the chat");
        assert!(log.routines.len() == 1 && log.routines[0].quiet && log.routines[0].from == "schedule Slack check");
        // Only looked, but said more than "Nothing new": still the panel's.
        for e in [check(4, "schedule Slack check"), tool(5), reply(6, "Nothing new in Slack. The review request for #272 went out at 14:23, and no one has replied yet.")] {
            log.push(&e);
        }
        assert!(log.items.is_empty() && log.routines.len() == 2 && log.routines[1].quiet, "a check that only looked stays out of the chat, however long its reply");
        // It did something (a review started): it shows.
        let review = serde_json::json!({"seq": 8, "type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t8", "name": "Bash", "input": {"command": "/Users/me/.local/bin/awak review request https://github.com/acme/api/pull/256 --reply-to https://acme.slack.com/archives/C1/p2"}}]}});
        for e in [check(7, "awak watch"), review, reply(9, "Lee asked for a review of #256; I started it.")] {
            log.push(&e);
        }
        assert!(!log.items.is_empty() && !log.routines[2].quiet, "a check that did something shows");
        // So does one that posted.
        let post = serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "p1", "name": "mcp__claude_ai_Slack__slack_send_message", "input": {"channel_id": "C1", "message": "On it."}}]}});
        assert!(acted(&[post]));
        // The user writes while a check runs: the check's turn shows after all.
        let before = log.items.len();
        log.push(&check(10, "schedule Slack check"));
        log.push(&tool(11));
        log.push(&serde_json::json!({"seq": 12, "type": "awak_user", "text": "any update?"}));
        assert!(log.items.len() > before);
    }

    /// A routine check's turn that asks the user (a question or a
    /// permission) waits for them and cannot end: it shows at once, its card
    /// in the chat, also when the log is read again.
    #[test]
    fn a_routine_turn_that_asks_shows_at_once() {
        let evs = vec![
            serde_json::json!({"seq": 1, "type": "awak_user", "text": "New comment on #147", "from": "awak watch"}),
            serde_json::json!({"seq": 2, "type": "assistant", "message": {"content": [{"type": "tool_use", "id": "q1", "name": "AskUserQuestion", "input": {"questions": [{"question": "Close #147 as a duplicate?", "options": [{"label": "Yes"}, {"label": "No"}]}]}}]}}),
            serde_json::json!({"seq": 3, "type": "awak_perm", "request_id": "r1", "tool_name": "AskUserQuestion", "input": {"questions": [{"question": "Close #147 as a duplicate?", "options": [{"label": "Yes"}, {"label": "No"}]}]}, "tool_use_id": "q1"}),
        ];
        let mut log = ChatLog::default();
        for e in &evs {
            log.push(e);
        }
        assert!(log.items.iter().any(|i| matches!(i, Item::Perm { .. })), "the question's card is in the chat");
        assert!(log.items.iter().any(|i| matches!(i, Item::User { .. })), "and the watch's message that led to it");
        let again = ChatLog::from_events(&evs);
        assert!(again.items.iter().any(|i| matches!(i, Item::Perm { .. })), "read again: still there");
        // A permission asked in a routine turn: the same.
        let mut log = ChatLog::default();
        log.push(&evs[0]);
        log.push(&serde_json::json!({"seq": 4, "type": "awak_perm", "request_id": "r2", "tool_name": "Bash", "input": {"command": "rm -rf build"}, "tool_use_id": "b1"}));
        assert!(log.items.iter().any(|i| matches!(i, Item::Perm { .. })));
        // A turn that asked and then ended (answered) counts as having acted.
        assert!(acted(&evs));
    }

    #[test]
    fn a_pasted_message_from_awak_reads_as_such() {
        let (from, t) = user_text(None, "<pasted_content id=\"5367\">\n[from schedule Slack check] Check Slack.\nThen handle it.\n</pasted_content id=\"5367\">");
        assert_eq!((from.as_deref(), t.as_str()), (Some("schedule Slack check"), "Check Slack.\nThen handle it."));
        assert_eq!(user_text(Some("awak"), "[from awak] hi"), (Some("awak".into()), "hi".into()));
        assert_eq!(user_text(None, "fix [from here] the bug"), (None, "fix [from here] the bug".into()), "only a label at the start");
    }

    #[test]
    fn a_turn_done_ends_its_sub_agents() {
        let log = ChatLog::from_events(&[
            serde_json::json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "Resolve conflicts", "subagent_type": "general-purpose", "run_in_background": true}}]}}),
            serde_json::json!({"type": "result", "subtype": "interim", "result": "", "background": 1}),
        ]);
        assert_eq!(log.running().len(), 1, "still in the background after an interim end");
        let mut log = log;
        log.push(&serde_json::json!({"type": "result", "subtype": "success", "result": "Both PRs are done."}));
        assert!(log.running().is_empty(), "a plain done: nothing runs any more");
    }

}
