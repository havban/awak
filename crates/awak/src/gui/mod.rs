//! The app window (iced): a sidebar of workspaces and a chat or terminal view.

mod log;
mod view;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use iced::futures::{SinkExt, StreamExt};
use iced::widget::{markdown, text_editor};
use iced::{Subscription, Task, Theme, event, keyboard, window};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::app::{Kind, Out, Shared, Status, Workspace};
use crate::sched::Schedule;
use crate::{chat, ops, term};
use log::ChatLog;

pub fn run(app: Shared) -> iced::Result {
    iced::application(move || Gui::new(app.clone()), Gui::update, Gui::view)
        .title(Gui::title)
        .theme(Gui::theme)
        .subscription(Gui::subscription)
        .window(window::Settings {
            size: iced::Size::new(1280.0, 820.0),
            icon: crate::icon::window(),
            ..window::Settings::default()
        })
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode(pub &'static str, pub &'static str);

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}

pub fn modes() -> Vec<Mode> {
    ops::MODES.iter().map(|(a, b)| Mode(a, b)).collect()
}

fn mode_of(id: &str) -> Mode {
    modes().into_iter().find(|m| m.0 == id).unwrap_or(Mode("default", "Ask before acting"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsChoice {
    pub id: String,
    pub name: String,
}

impl std::fmt::Display for WsChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Bus(Out),
    Resync,
    Select(String),
    Back,
    ShowNew,
    ShowQuick,
    Keep,
    ShowSchedules,
    Composer(text_editor::Action),
    Send,
    Done(Result<(), String>),
    Interrupt,
    StopProcess,
    StartTerminal,
    Clear,
    AskDelete,
    Delete,
    Mode(Mode),
    ToggleMenu,
    RenameInput(String),
    RenameSave,
    ModelInput(String),
    ModelSave,
    Perm(String, &'static str),
    Choose(String, String, String),
    Answer(String),
    ToggleTool(usize),
    /// Right-click on a chat item: open (or close) its menu.
    Menu(usize),
    /// Show an item as selectable text.
    SelectItem(usize),
    /// Back from selectable text to the normal view.
    EndSelect(usize),
    /// Selection and cursor actions in a selectable item (edits are ignored).
    SelAction(usize, text_editor::Action),
    CopyItem(usize),
    /// The chat log was scrolled; true when it is at (or near) the bottom.
    LogScrolled(bool),
    Copy(String),
    Link(markdown::Uri),
    Term(iced_term::Event),
    QuickInput(String),
    QuickSend,
    // New workspace form.
    NewName(String),
    NewCwd(String),
    Browse(String),
    NewKind(Kind),
    NewModel(String),
    NewMode(Mode),
    NewPrompt(text_editor::Action),
    Create,
    Created(Result<String, String>),
    // Schedules.
    SchedName(String),
    SchedCron(String),
    SchedWs(WsChoice),
    SchedPrompt(String),
    SchedSave,
    SchedEdit(String),
    SchedToggle(String),
    SchedDelete(String),
    SchedReset,
    /// Result of a check on awak.ployin.dev (None: up to date or offline).
    UpdateChecked(Option<crate::update::Latest>),
    CheckUpdate,
    DoUpdate,
    Updated(Result<String, String>),
    Restart,
    Keyboard(keyboard::Event),
    Focus(bool),
    Tick,
    Toast(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Workspace,
    New,
    Schedules,
}

pub struct Toast {
    pub ws: Option<String>,
    pub title: String,
    pub body: String,
    pub until: Instant,
}

pub struct NewForm {
    pub name: String,
    pub cwd: String,
    pub parent: Option<String>,
    pub dirs: Vec<String>,
    pub kind: Kind,
    pub model: String,
    pub mode: Mode,
    pub prompt: text_editor::Content,
    pub error: Option<String>,
    pub busy: bool,
    /// The form runs a one-time prompt instead of creating a workspace.
    pub quick: bool,
}

pub struct SchedForm {
    pub id: String,
    pub name: String,
    pub cron: String,
    pub ws: Option<WsChoice>,
    pub prompt: String,
    pub error: Option<String>,
}

impl SchedForm {
    fn blank(ws: Option<WsChoice>) -> Self {
        SchedForm { id: String::new(), name: String::new(), cron: "0 9 * * 1-5".into(), ws, prompt: String::new(), error: None }
    }
}

pub enum Update {
    None,
    Available(crate::update::Latest),
    Installing(String),
    /// Installed; takes effect after a restart.
    Ready(String),
    Failed(String),
}

pub struct TermView {
    pub id: u64,
    pub term: iced_term::Terminal,
}

pub struct Gui {
    pub app: Shared,
    pub theme: Theme,
    pub workspaces: Vec<Workspace>,
    pub schedules: Vec<Schedule>,
    pub selected: Option<String>,
    pub page: Page,
    pub logs: HashMap<String, ChatLog>,
    pub composer: text_editor::Content,
    pub quick: String,
    pub menu: bool,
    pub rename: String,
    pub model: String,
    pub confirm_delete: bool,
    pub terms: HashMap<String, TermView>,
    next_term: u64,
    pub new: NewForm,
    pub sched: SchedForm,
    pub toasts: Vec<Toast>,
    pub focused: bool,
    pub home: String,
    pub usage: Option<crate::app::Usage>,
    /// Keep the chat log scrolled to the newest message.
    pub follow: bool,
    pub update: Update,
}

/// Remembers the selected workspace and last folder between runs.
fn ui_state_path(app: &Shared) -> std::path::PathBuf {
    app.data.join("ui.json")
}

impl Gui {
    pub fn new(app: Shared) -> (Self, Task<Msg>) {
        crate::icon::set_dock_icon();
        let ui: serde_json::Value = std::fs::read_to_string(ui_state_path(&app))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let last_cwd = ui["last_cwd"].as_str().unwrap_or("~").to_string();
        let schedules = app.schedules.lock().unwrap().clone();
        let usage = app.usage.lock().unwrap().clone();
        let mut g = Gui {
            workspaces: app.list(),
            schedules,
            theme: view::theme(),
            selected: None,
            page: Page::Workspace,
            logs: HashMap::new(),
            composer: text_editor::Content::new(),
            quick: String::new(),
            menu: false,
            rename: String::new(),
            model: String::new(),
            confirm_delete: false,
            terms: HashMap::new(),
            next_term: 1,
            new: NewForm {
                name: String::new(),
                cwd: String::new(),
                parent: None,
                dirs: vec![],
                kind: Kind::Chat,
                model: String::new(),
                mode: mode_of("default"),
                prompt: text_editor::Content::new(),
                error: None,
                busy: false,
                quick: false,
            },
            sched: SchedForm::blank(None),
            toasts: vec![],
            focused: true,
            home: std::env::var("HOME").unwrap_or_default(),
            usage,
            follow: true,
            update: Update::None,
            app,
        };
        g.browse(&last_cwd);
        let task = match ui["selected"].as_str().filter(|id| g.workspaces.iter().any(|w| w.id == *id)) {
            Some(id) => g.select(id.to_string()),
            None => Task::none(),
        };
        (g, Task::batch([task, Task::done(Msg::CheckUpdate)]))
    }

    fn title(&self) -> String {
        let n = self.workspaces.iter().filter(|w| w.unread > 0 || w.status == Status::Waiting).count();
        if n > 0 { format!("({n}) awak") } else { "awak".into() }
    }

    fn theme(&self) -> Theme {
        self.theme.clone()
    }

    pub fn current(&self) -> Option<&Workspace> {
        let id = self.selected.as_ref()?;
        self.workspaces.iter().find(|w| &w.id == id)
    }

    pub fn short_path(&self, p: &str) -> String {
        if !self.home.is_empty() && p.starts_with(&self.home) { format!("~{}", &p[self.home.len()..]) } else { p.to_string() }
    }

    fn save_ui(&self) {
        let v = json!({"selected": self.selected, "last_cwd": self.new.parent.clone().unwrap_or_default()});
        let _ = std::fs::write(ui_state_path(&self.app), v.to_string());
    }

    fn browse(&mut self, path: &str) {
        match ops::list_dirs(path) {
            Ok((p, parent, dirs)) => {
                self.new.cwd = p;
                self.new.parent = parent;
                self.new.dirs = dirs;
                self.new.error = None;
            }
            Err(e) => self.new.error = Some(format!("{path}: {e}")),
        }
    }

    fn select(&mut self, id: String) -> Task<Msg> {
        self.page = Page::Workspace;
        self.menu = false;
        self.confirm_delete = false;
        self.selected = Some(id.clone());
        self.save_ui();
        ops::seen(&self.app, &id);
        let Some(w) = self.app.get(&id) else { return Task::none() };
        self.rename = w.name.clone();
        self.model = w.model.clone().unwrap_or_default();
        self.sched.ws = Some(WsChoice { id: w.id.clone(), name: w.name.clone() });
        match w.kind {
            Kind::Chat => {
                let log = ChatLog::from_events(&self.app.events(&id, 600));
                self.logs.insert(id, log);
                self.follow = true;
                iced::widget::operation::snap_to_end(view::LOG_ID)
            }
            Kind::Terminal => self.attach(&w),
        }
    }

    /// Opens a terminal widget on the workspace's tmux session.
    fn attach(&mut self, w: &Workspace) -> Task<Msg> {
        if let Some(t) = self.terms.get(&w.id) {
            return iced_term::TerminalView::focus(t.term.widget_id().clone());
        }
        if !term::available() {
            return Task::none();
        }
        if !term::alive(&w.id) {
            if let Err(e) = term::start(&self.app, w) {
                return Task::done(Msg::Toast(format!("Could not start Claude: {e}")));
            }
        }
        let (program, args) = term::attach_command(&w.id);
        let settings = iced_term::settings::Settings {
            backend: iced_term::settings::BackendSettings {
                program,
                args,
                env: HashMap::from([("TERM".to_string(), "xterm-256color".to_string())]),
                working_directory: Some(w.cwd.clone().into()),
            },
            font: iced_term::settings::FontSettings { size: 13.5, ..Default::default() },
            ..Default::default()
        };
        let id = self.next_term;
        self.next_term += 1;
        match iced_term::Terminal::new(id, settings) {
            Ok(t) => {
                let focus = iced_term::TerminalView::focus(t.widget_id().clone());
                self.terms.insert(w.id.clone(), TermView { id, term: t });
                focus
            }
            Err(e) => Task::done(Msg::Toast(format!("Could not open the terminal: {e}"))),
        }
    }

    fn notify(&mut self, id: Option<String>, title: String, body: String) {
        let looking = self.focused && self.page == Page::Workspace && id.is_some() && id == self.selected;
        if looking {
            return;
        }
        self.toasts.push(Toast {
            ws: id,
            title: title.clone(),
            body: crate::app::shorten(&body, 180),
            until: Instant::now() + Duration::from_secs(7),
        });
        if !self.focused {
            std::thread::spawn(move || {
                let _ = notify_rust::Notification::new().appname("awak").summary(&title).body(&body).show();
            });
        }
    }

    fn on_bus(&mut self, out: Out) -> Task<Msg> {
        match out {
            Out::Ws { ws } => {
                if Some(&ws.id) == self.selected.as_ref() && ws.unread > 0 && self.focused && self.page == Page::Workspace {
                    ops::seen(&self.app, &ws.id);
                }
                match self.workspaces.iter_mut().find(|w| w.id == ws.id) {
                    Some(w) => *w = ws,
                    None => self.workspaces.push(ws),
                }
            }
            Out::Del { id } => {
                self.workspaces.retain(|w| w.id != id);
                self.logs.remove(&id);
                self.terms.remove(&id);
                if self.selected.as_deref() == Some(&id) {
                    self.selected = None;
                    self.save_ui();
                }
            }
            Out::Ev { id, ev } => {
                if let Some(log) = self.logs.get_mut(&id) {
                    log.push(&ev);
                }
                if self.selected.as_deref() == Some(&id) {
                    if ev["type"] == "awak_user" {
                        self.follow = true;
                    }
                    return self.follow_log();
                }
            }
            Out::Delta { id, text } => {
                if let Some(log) = self.logs.get_mut(&id) {
                    log.delta(&text);
                }
                if self.selected.as_deref() == Some(&id) {
                    return self.follow_log();
                }
            }
            Out::Notify { id, title, body } => self.notify(id, title, body),
            Out::Scheds { list } => self.schedules = list,
            Out::Usage { usage } => self.usage = Some(usage),
            Out::Done { .. } => {}
        }
        Task::none()
    }

    fn current_log_mut(&mut self) -> Option<&mut ChatLog> {
        let id = self.selected.clone()?;
        self.logs.get_mut(&id)
    }

    /// Scrolls the chat log to the newest message if the user is following it.
    fn follow_log(&self) -> Task<Msg> {
        if self.follow && self.page == Page::Workspace {
            iced::widget::operation::snap_to_end(view::LOG_ID)
        } else {
            Task::none()
        }
    }

    fn with_ws(&self, f: impl FnOnce(&Shared, &str)) {
        if let Some(id) = &self.selected {
            f(&self.app, id);
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Bus(out) => return self.on_bus(out),
            Msg::Resync => {
                self.workspaces = self.app.list();
                if let Some(id) = self.selected.clone() {
                    return self.select(id);
                }
            }
            Msg::Select(id) => return self.select(id),
            Msg::Back => {
                self.page = Page::Workspace;
                self.selected = None;
                self.save_ui();
            }
            Msg::ShowNew => {
                self.page = Page::New;
                self.new.quick = false;
                self.new.error = None;
            }
            Msg::ShowQuick => {
                self.page = Page::New;
                self.new.quick = true;
                self.new.error = None;
            }
            Msg::Keep => {
                self.menu = false;
                self.with_ws(ops::keep);
            }
            Msg::ShowSchedules => {
                self.menu = false;
                self.page = Page::Schedules;
            }
            Msg::Composer(a) => self.composer.perform(a),
            Msg::Send => {
                let text = self.composer.text().trim().to_string();
                let Some(id) = self.selected.clone() else { return Task::none() };
                if text.is_empty() {
                    return Task::none();
                }
                self.composer = text_editor::Content::new();
                self.follow = true;
                let app = self.app.clone();
                return Task::perform(
                    async move { ops::deliver(&app, &id, &text, None).await.map(|_| ()).map_err(|e| e.to_string()) },
                    Msg::Done,
                );
            }
            Msg::Done(Err(e)) => return Task::done(Msg::Toast(e)),
            Msg::Done(Ok(())) => {}
            Msg::Interrupt => self.with_ws(ops::interrupt),
            Msg::StopProcess => {
                self.menu = false;
                self.with_ws(ops::stop);
            }
            Msg::StartTerminal => {
                self.menu = false;
                if let Some(w) = self.current().cloned() {
                    self.terms.remove(&w.id);
                    return self.attach(&w);
                }
            }
            Msg::Clear => {
                self.menu = false;
                if let Some(id) = self.selected.clone() {
                    self.terms.remove(&id);
                    ops::clear(&self.app, &id);
                }
            }
            Msg::AskDelete => self.confirm_delete = true,
            Msg::Delete => {
                self.menu = false;
                self.confirm_delete = false;
                if let Some(id) = self.selected.clone() {
                    self.terms.remove(&id);
                    ops::delete(&self.app, &id);
                }
            }
            Msg::Mode(m) => self.with_ws(|app, id| ops::set_mode(app, id, m.0)),
            Msg::ToggleMenu => {
                self.menu = !self.menu;
                self.confirm_delete = false;
                if let Some((name, model)) = self.current().map(|w| (w.name.clone(), w.model.clone())) {
                    self.rename = name;
                    self.model = model.unwrap_or_default();
                }
            }
            Msg::RenameInput(s) => self.rename = s,
            Msg::RenameSave => {
                let n = self.rename.clone();
                self.with_ws(|app, id| ops::rename(app, id, &n));
            }
            Msg::ModelInput(s) => self.model = s,
            Msg::ModelSave => {
                let m = self.model.clone();
                self.with_ws(|app, id| ops::set_model(app, id, &m));
                return Task::done(Msg::Toast("Model saved. It applies the next time Claude starts.".into()));
            }
            Msg::Perm(req, decision) => {
                if let Some(id) = self.selected.clone() {
                    if let Err(e) = chat::answer(&self.app, &id, &req, decision, None, None) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
                }
            }
            Msg::Choose(req, q, label) => {
                if let Some(log) = self.selected.as_ref().and_then(|id| self.logs.get_mut(id)) {
                    log.answers.entry(req).or_default().insert(q, label);
                }
            }
            Msg::Answer(req) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                let w = self.app.get(&id);
                let input = w.as_ref().and_then(|w| w.pending.iter().find(|p| p["request_id"] == req.as_str()));
                let answers = self.logs.get(&id).and_then(|l| l.answers.get(&req)).cloned().unwrap_or_default();
                if let Some(p) = input {
                    let mut input = p["input"].clone();
                    input["answers"] = json!(answers);
                    if let Err(e) = chat::answer(&self.app, &id, &req, "allow", None, Some(input)) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
                }
            }
            Msg::LogScrolled(at_bottom) => self.follow = at_bottom,
            Msg::Menu(i) => {
                if let Some(log) = self.current_log_mut() {
                    log.menu = if log.menu == Some(i) { None } else { Some(i) };
                }
            }
            Msg::SelectItem(i) => {
                if let Some(log) = self.current_log_mut() {
                    log.select(i);
                }
            }
            Msg::EndSelect(i) => {
                if let Some(log) = self.current_log_mut() {
                    log.selecting.remove(&i);
                }
            }
            Msg::SelAction(i, a) => {
                if !a.is_edit() {
                    if let Some(c) = self.current_log_mut().and_then(|l| l.selecting.get_mut(&i)) {
                        c.perform(a);
                    }
                }
            }
            Msg::CopyItem(i) => {
                let text = self.selected.as_ref().and_then(|id| self.logs.get(id)).map(|l| l.plain(i));
                if let Some(log) = self.current_log_mut() {
                    log.menu = None;
                }
                if let Some(t) = text {
                    return iced::clipboard::write(t).chain(Task::done(Msg::Toast("Copied".into())));
                }
            }
            Msg::ToggleTool(i) => {
                if let Some(log) = self.selected.as_ref().and_then(|id| self.logs.get_mut(id)) {
                    if !log.expanded.remove(&i) {
                        log.expanded.insert(i);
                    }
                }
            }
            Msg::Copy(s) => {
                if let Some(log) = self.current_log_mut() {
                    log.menu = None;
                }
                return iced::clipboard::write(s).chain(Task::done(Msg::Toast("Copied".into())));
            }
            Msg::Link(url) => {
                let _ = open::that_detached(url);
            }
            Msg::Term(iced_term::Event::BackendCall(tid, cmd)) => {
                let Some(ws) = self.terms.iter().find(|(_, t)| t.id == tid).map(|(k, _)| k.clone()) else {
                    return Task::none();
                };
                let action = self.terms.get_mut(&ws).map(|t| t.term.handle(iced_term::Command::ProxyToBackend(cmd)));
                if let Some(iced_term::actions::Action::Shutdown) = action {
                    self.terms.remove(&ws);
                    if !term::alive(&ws) {
                        self.app.update(&ws, |w| w.status = Status::Stopped);
                    }
                }
            }
            Msg::QuickInput(s) => self.quick = s,
            Msg::QuickSend => {
                let text = std::mem::take(&mut self.quick);
                let Some(id) = self.selected.clone() else { return Task::none() };
                if text.trim().is_empty() {
                    return Task::none();
                }
                let app = self.app.clone();
                return Task::perform(
                    async move { ops::deliver(&app, &id, &text, None).await.map(|_| ()).map_err(|e| e.to_string()) },
                    Msg::Done,
                );
            }
            Msg::NewName(s) => self.new.name = s,
            Msg::NewCwd(s) => {
                self.new.cwd = s.clone();
                if std::path::Path::new(&ops::expand(&s)).is_dir() {
                    self.browse(&s);
                }
            }
            Msg::Browse(p) => self.browse(&p),
            Msg::NewKind(k) => self.new.kind = k,
            Msg::NewModel(s) => self.new.model = s,
            Msg::NewMode(m) => self.new.mode = m,
            Msg::NewPrompt(a) => self.new.prompt.perform(a),
            Msg::Create => {
                self.new.busy = true;
                self.new.error = None;
                let b = ops::NewWs {
                    name: Some(self.new.name.clone()),
                    cwd: self.new.cwd.clone(),
                    kind: Some(self.new.kind),
                    model: Some(self.new.model.clone()),
                    permission_mode: Some(self.new.mode.0.to_string()),
                    prompt: Some(self.new.prompt.text()),
                    from: None,
                    oneshot: self.new.quick,
                };
                let app = self.app.clone();
                return Task::perform(
                    async move { ops::create(&app, b).await.map(|w| w.id).map_err(|e| e.to_string()) },
                    Msg::Created,
                );
            }
            Msg::Created(r) => {
                self.new.busy = false;
                match r {
                    Ok(id) => {
                        self.new.name.clear();
                        self.new.prompt = text_editor::Content::new();
                        self.save_ui();
                        return self.select(id);
                    }
                    Err(e) => self.new.error = Some(e),
                }
            }
            Msg::SchedName(s) => self.sched.name = s,
            Msg::SchedCron(s) => self.sched.cron = s,
            Msg::SchedWs(w) => self.sched.ws = Some(w),
            Msg::SchedPrompt(s) => self.sched.prompt = s,
            Msg::SchedSave => {
                let f = &self.sched;
                let s = Schedule {
                    id: f.id.clone(),
                    name: if f.name.trim().is_empty() { "schedule".into() } else { f.name.trim().to_string() },
                    cron: f.cron.trim().to_string(),
                    workspace: f.ws.as_ref().map(|w| w.id.clone()).unwrap_or_default(),
                    prompt: f.prompt.clone(),
                    enabled: true,
                    last_run: None,
                    next_run: None,
                    last_error: None,
                };
                match ops::save_schedule(&self.app, s) {
                    Ok(_) => self.sched = SchedForm::blank(self.sched.ws.clone()),
                    Err(e) => self.sched.error = Some(e.to_string()),
                }
            }
            Msg::SchedEdit(id) => {
                if let Some(s) = self.schedules.iter().find(|s| s.id == id) {
                    let ws = self.workspaces.iter().find(|w| w.id == s.workspace);
                    self.sched = SchedForm {
                        id: s.id.clone(),
                        name: s.name.clone(),
                        cron: s.cron.clone(),
                        ws: ws.map(|w| WsChoice { id: w.id.clone(), name: w.name.clone() }),
                        prompt: s.prompt.clone(),
                        error: None,
                    };
                }
            }
            Msg::SchedToggle(id) => {
                if let Some(mut s) = self.schedules.iter().find(|s| s.id == id).cloned() {
                    s.enabled = !s.enabled;
                    if let Err(e) = ops::save_schedule(&self.app, s) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
                }
            }
            Msg::SchedDelete(id) => ops::delete_schedule(&self.app, &id),
            Msg::SchedReset => self.sched = SchedForm::blank(self.sched.ws.clone()),
            Msg::CheckUpdate => {
                if matches!(self.update, Update::None | Update::Failed(_)) {
                    return Task::perform(async { crate::update::check().await.ok().flatten() }, Msg::UpdateChecked);
                }
            }
            Msg::UpdateChecked(l) => {
                if let Some(l) = l {
                    self.update = Update::Available(l);
                }
            }
            Msg::DoUpdate => {
                if let Update::Available(l) = &self.update {
                    let l = l.clone();
                    self.update = Update::Installing(l.version.clone());
                    return Task::perform(
                        async move { crate::update::install(&l).await.map(|_| l.version).map_err(|e| e.to_string()) },
                        Msg::Updated,
                    );
                }
            }
            Msg::Updated(r) => {
                self.update = match r {
                    Ok(v) => Update::Ready(v),
                    Err(e) => Update::Failed(e),
                }
            }
            Msg::Restart => crate::update::restart(&self.app.socket),
            Msg::Keyboard(e) => return self.on_key(e),
            Msg::Focus(f) => {
                self.focused = f;
                if f {
                    if let Some(id) = self.selected.clone() {
                        ops::seen(&self.app, &id);
                    }
                }
            }
            Msg::Tick => {
                let now = Instant::now();
                self.toasts.retain(|t| t.until > now);
            }
            Msg::Toast(body) => self.notify(None, "awak".into(), body),
        }
        Task::none()
    }

    /// Shortcuts: Alt+↑/↓ switch workspace, Alt+U jump to the one that needs
    /// you, Ctrl/Cmd+N new workspace.
    fn on_key(&mut self, e: keyboard::Event) -> Task<Msg> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = e else { return Task::none() };
        use keyboard::key::Named;
        if key == keyboard::Key::Named(Named::Escape) {
            if let Some(log) = self.current_log_mut() {
                log.menu = None;
                log.selecting.clear();
            }
            return Task::none();
        }
        if modifiers.alt() && !self.workspaces.is_empty() {
            let i = self.selected.as_ref().and_then(|s| self.workspaces.iter().position(|w| &w.id == s));
            let n = self.workspaces.len();
            let next = match key.as_ref() {
                keyboard::Key::Named(Named::ArrowDown) => Some(i.map(|i| (i + 1) % n).unwrap_or(0)),
                keyboard::Key::Named(Named::ArrowUp) => Some(i.map(|i| (i + n - 1) % n).unwrap_or(n - 1)),
                keyboard::Key::Character("u") => self
                    .workspaces
                    .iter()
                    .position(|w| w.status == Status::Waiting)
                    .or_else(|| self.workspaces.iter().position(|w| w.unread > 0)),
                _ => None,
            };
            if let Some(j) = next {
                return self.select(self.workspaces[j].id.clone());
            }
        }
        if modifiers.command() && key.as_ref() == keyboard::Key::Character("n") {
            self.page = Page::New;
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Msg> {
        let mut subs = vec![
            Subscription::run_with(Bus(self.app.clone()), bus_stream),
            keyboard::listen().map(Msg::Keyboard),
            event::listen_with(|e, _, _| match e {
                iced::Event::Window(window::Event::Focused) => Some(Msg::Focus(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Msg::Focus(false)),
                _ => None,
            }),
        ];
        subs.push(iced::time::every(Duration::from_secs(6 * 3600)).map(|_| Msg::CheckUpdate));
        if !self.toasts.is_empty() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Msg::Tick));
        }
        for t in self.terms.values() {
            subs.push(t.term.subscription().map(Msg::Term));
        }
        Subscription::batch(subs)
    }
}

/// The app's event bus as an iced subscription.
struct Bus(Shared);

impl Hash for Bus {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "awak-bus".hash(state);
    }
}

fn bus_stream(bus: &Bus) -> iced::futures::stream::BoxStream<'static, Msg> {
    let mut rx = bus.0.tx.subscribe();
    iced::stream::channel(256, async move |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        loop {
            let m = match rx.recv().await {
                Ok(o) => Msg::Bus(o),
                Err(RecvError::Lagged(_)) => Msg::Resync,
                Err(RecvError::Closed) => break,
            };
            if out.send(m).await.is_err() {
                break;
            }
        }
    })
    .boxed()
}

/// Renders the main screens headlessly to PNG files, so the layout can be
/// checked without a display: `cargo test --profile deploy snapshots`
/// writes them to $AWAK_SNAPSHOTS (default /tmp/awak-snapshots).
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_app(dir: &std::path::Path) -> Shared {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        let now = chrono::Utc::now();
        let ws = |id: &str, name: &str, kind: Kind, status: Status, unread: u32, preview: &str, activity: &str| Workspace {
            id: id.into(),
            name: name.into(),
            cwd: "/home/dev/projects/shop".into(),
            kind,
            model: Some("sonnet".into()),
            permission_mode: "default".into(),
            session_id: Some("s".into()),
            status,
            unread,
            preview: preview.into(),
            activity: activity.into(),
            pending: vec![],
            branch: Some("main".into()),
            cost_usd: 0.42,
            oneshot: false,
            created_at: now,
            updated_at: now,
        };
        let mut api = ws("a1", "api", Kind::Chat, Status::Waiting, 0, "", "Writing src/cart.rs");
        api.pending = vec![json!({"request_id": "r1", "tool_name": "Write", "description": "src/cart.rs",
            "input": {"file_path": "/home/dev/projects/shop/src/cart.rs", "content": "fn main() {}"},
            "permission_suggestions": [{"type": "setMode", "mode": "acceptEdits"}]})];
        let list = vec![
            api,
            ws("b2", "reviewer", Kind::Chat, Status::Idle, 2, "The diff looks good. Two small notes on error handling.", ""),
            ws("c3", "docs", Kind::Terminal, Status::Working, 0, "", "Using Edit"),
            ws("d4", "scratch", Kind::Chat, Status::Stopped, 0, "Done.", ""),
            Workspace { oneshot: true, ..ws("e5", "quick", Kind::Chat, Status::Stopped, 1, "The failing test was a timezone bug in parse_date.", "") },
        ];
        std::fs::write(dir.join("workspaces.json"), serde_json::to_string(&list).unwrap()).unwrap();
        let events = [
            json!({"type": "awak_user", "text": "Add a discount field to the cart and update the tests."}),
            json!({"type": "awak_init", "model": "claude-sonnet"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "I'll look at the cart module first.\n\n- `src/cart.rs` holds the totals\n- tests are in `tests/cart.rs`"}, {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/home/dev/projects/shop/src/cart.rs"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "pub struct Cart { items: Vec<Item> }"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t2", "name": "Edit", "input": {"file_path": "/home/dev/projects/shop/src/cart.rs", "old_string": "pub struct Cart { items: Vec<Item> }", "new_string": "pub struct Cart { items: Vec<Item>, discount: u32 }"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "content": "ok"}]}}),
            json!({"type": "awak_user", "text": "[from reviewer] Please also cover a 100% discount.", "from": "reviewer"}),
            json!({"type": "awak_perm", "request": {"request_id": "r1", "tool_name": "Write", "description": "src/cart.rs",
                "input": {"file_path": "/home/dev/projects/shop/src/cart.rs"}, "permission_suggestions": [{"type": "setMode"}]}}),
        ];
        let log: String = events.iter().map(|e| format!("{e}\n")).collect();
        std::fs::write(dir.join("logs/a1.jsonl"), log).unwrap();
        std::fs::write(
            dir.join("schedules.json"),
            serde_json::to_string(&json!([{"id": "s1", "name": "morning check", "cron": "0 9 * * 1-5", "workspace": "b2",
                "prompt": "Review yesterday's commits and list anything risky.", "enabled": true}]))
            .unwrap(),
        )
        .unwrap();
        // The folder picker browses a made-up projects folder, not the real home.
        let projects = dir.join("home/dev/projects");
        for d in ["shop", "shop-api", "docs-site", "mobile-app", "infra", "notes"] {
            std::fs::create_dir_all(projects.join(d)).unwrap();
        }
        std::fs::write(dir.join("ui.json"), json!({"last_cwd": projects}).to_string()).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.to_path_buf(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now().timestamp();
        *app.usage.lock().unwrap() =
            Some(crate::app::Usage { five_hour: Some((0.12, now + 7200)), seven_day: Some((0.42, now + 300_000)) });
        // Loading marks everything stopped (no live processes); restore the
        // live-looking state for the pictures.
        for w in list {
            app.update(&w.id, |x| {
                x.status = w.status;
                x.pending = w.pending.clone();
                x.activity = w.activity.clone();
            });
        }
        app
    }

    fn shot(gui: &Gui, out: &std::path::Path, name: &str) {
        let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
        let snap = sim.snapshot(&gui.theme).unwrap();
        // iced adds the renderer name to the file name and only writes the
        // file when it does not exist yet (the folder is emptied first).
        snap.matches_image(out.join(format!("{name}.png"))).unwrap();
    }

    fn user_items(gui: &Gui, id: &str) -> usize {
        gui.logs[id].items.iter().filter(|i| matches!(i, log::Item::User { .. })).count()
    }

    /// A prompt recorded before the view loads the log from disk, then
    /// delivered again live, shows once (the double prompt seen on macOS).
    #[test]
    fn prompt_shown_once() {
        let app = sample_app(&std::env::temp_dir().join("awak-dup-test"));
        let mut rx = app.tx.subscribe();
        let (mut gui, _) = Gui::new(app.clone());
        app.record("b2", json!({"type": "awak_user", "text": "Add a discount field to the cart"}));
        let _ = gui.select("b2".into());
        assert_eq!(user_items(&gui, "b2"), 1);
        while let Ok(out) = rx.try_recv() {
            let _ = gui.update(Msg::Bus(out));
        }
        assert_eq!(user_items(&gui, "b2"), 1, "the live copy of a loaded event was added again");
        app.record("b2", json!({"type": "awak_user", "text": "second"}));
        while let Ok(out) = rx.try_recv() {
            let _ = gui.update(Msg::Bus(out));
        }
        assert_eq!(user_items(&gui, "b2"), 2, "a new event was dropped");
    }

    /// Enter sends only from a focused message box.
    #[test]
    fn enter_sends_only_when_focused() {
        use iced_test::simulator;
        let app = sample_app(&std::env::temp_dir().join("awak-enter-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.select("b2".into());
        let sends = |focus: bool| {
            let mut sim = simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
            if focus {
                // The message box sits at the bottom of the chat view.
                sim.point_at((800.0, 770.0));
                let _ = sim.simulate(simulator::click());
            }
            sim.typewrite("hi");
            sim.tap_key(keyboard::key::Named::Enter);
            sim.into_messages().filter(|m| matches!(m, Msg::Send)).count()
        };
        assert_eq!(sends(false), 0, "Enter outside the message box sent a message");
        assert_eq!(sends(true), 1, "Enter in the message box should send exactly once");
    }

    #[test]
    fn snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&std::env::temp_dir().join("awak-snapshot-data"));
        let (mut gui, _) = Gui::new(app);
        shot(&gui, &out, "empty");
        let _ = gui.select("a1".into());
        shot(&gui, &out, "chat");
        let _ = gui.update(Msg::Menu(2));
        shot(&gui, &out, "menu");
        let _ = gui.update(Msg::SelectItem(2));
        shot(&gui, &out, "select");
        let _ = gui.update(Msg::EndSelect(2));
        let _ = gui.update(Msg::ToggleTool(3));
        let _ = gui.update(Msg::ToggleMenu);
        shot(&gui, &out, "chat-expanded");
        gui.page = Page::New;
        shot(&gui, &out, "new");
        gui.page = Page::Schedules;
        shot(&gui, &out, "schedules");
        let _ = gui.update(Msg::ShowQuick);
        shot(&gui, &out, "quick");
        gui.page = Page::Workspace;
        gui.notify(Some("b2".into()), "reviewer finished".into(), "The diff looks good.".into());
        let _ = gui.select("c3".into());
        shot(&gui, &out, "terminal-no-tmux");
    }
}
