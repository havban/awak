//! The window's side of `awak mcp-control`: requests that need the UI (what
//! is on screen, going to a page, a screenshot, clicking a plugin's button,
//! typing in the message box) come from the control socket through
//! `App::ui` and are answered here.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use iced::futures::{SinkExt, StreamExt};
use iced::widget::text_editor;
use iced::{Size, Task, window};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Gui, Msg, Page};
use crate::app::Shared;

type Reply = oneshot::Sender<Result<Value, String>>;

/// One request from the control socket; answered once.
#[derive(Clone)]
pub struct Req {
    pub call: Value,
    reply: Arc<Mutex<Option<Reply>>>,
}

impl std::fmt::Debug for Req {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "control::Req({})", self.call)
    }
}

impl Req {
    #[cfg(test)]
    pub fn new(call: Value) -> (Self, oneshot::Receiver<Result<Value, String>>) {
        let (tx, rx) = oneshot::channel();
        (Req { call, reply: Arc::new(Mutex::new(Some(tx))) }, rx)
    }

    fn answer(&self, r: Result<Value, String>) {
        if let Some(t) = self.reply.lock().unwrap().take() {
            let _ = t.send(r);
        }
    }

    fn s(&self, k: &str) -> Option<String> {
        self.call[k].as_str().map(str::to_string)
    }
}

/// The control channel as an iced subscription: while it runs, `App::ui`
/// reaches this window.
pub struct Channel(pub Shared);

impl Hash for Channel {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "awak-control".hash(state);
    }
}

pub fn stream(c: &Channel) -> iced::futures::stream::BoxStream<'static, Msg> {
    let app = c.0.clone();
    iced::stream::channel(16, async move |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        *app.ui.lock().unwrap() = Some(tx);
        while let Some((call, reply)) = rx.recv().await {
            let r = Req { call, reply: Arc::new(Mutex::new(Some(reply))) };
            if out.send(Msg::Control(r)).await.is_err() {
                break;
            }
        }
    })
    .boxed()
}

impl Gui {
    pub(super) fn control(&mut self, r: Req) -> Task<Msg> {
        let what = r.s("do").unwrap_or_default();
        match what.as_str() {
            "state" => r.answer(Ok(self.control_state())),
            "navigate" => return self.control_navigate(r),
            "screenshot" => {
                return window::latest().then(move |id| match id {
                    Some(id) => window::screenshot(id).map({
                        let r = r.clone();
                        move |shot| Msg::ControlShot(r.clone(), Arc::new(shot))
                    }),
                    None => {
                        r.answer(Err("no window".into()));
                        Task::none()
                    }
                });
            }
            "resize" => {
                let (w, h) = (r.call["width"].as_f64().unwrap_or(1280.0) as f32, r.call["height"].as_f64().unwrap_or(800.0) as f32);
                r.answer(Ok(json!({"width": w, "height": h})));
                return window::latest().then(move |id| id.map_or(Task::none(), |id| window::resize(id, Size::new(w, h))));
            }
            "plugin_action" => {
                let Some(plugin) = r.s("plugin") else {
                    r.answer(Err("missing plugin".into()));
                    return Task::none();
                };
                let Some(action) = r.s("action") else {
                    r.answer(Err("missing action".into()));
                    return Task::none();
                };
                // A form on the open page: what is typed there, then the
                // values given (as if typed).
                let mut values = serde_json::Map::new();
                if let (Some(f), Some(o)) = (r.s("form"), self.plugin_page.as_mut().filter(|o| o.plugin == plugin)) {
                    for (k, v) in r.call["values"].as_object().into_iter().flatten() {
                        o.form.insert(format!("{f}.{k}"), v.as_str().map_or_else(|| v.to_string(), str::to_string));
                    }
                    for (k, v) in &o.form {
                        if let Some(k) = k.strip_prefix(&format!("{f}.")) {
                            values.insert(k.to_string(), json!(v));
                        }
                    }
                } else if let Some(v) = r.call["values"].as_object() {
                    values = v.clone();
                }
                let call = json!({"source": r.s("source").unwrap_or_else(|| "page".into()), "action": action, "item": r.call["item"], "values": values});
                let app = self.app.clone();
                return Task::perform(
                    async move { crate::plugins::action(&app, &plugin, call).await.map_err(|e| e.to_string()) },
                    move |res| Msg::ControlActed(r.clone(), res),
                );
            }
            "compose" => {
                if self.selected.is_none() {
                    r.answer(Err("open a workspace first (navigate to it)".into()));
                    return Task::none();
                }
                self.composer = text_editor::Content::with_text(r.call["text"].as_str().unwrap_or(""));
                let send = r.call["send"].as_bool().unwrap_or(false);
                let t = if send { self.update(Msg::Send) } else { self.update(Msg::Composer(text_editor::Action::Move(text_editor::Motion::DocumentEnd))) };
                r.answer(Ok(json!({"sent": send})));
                return t;
            }
            "clear_toasts" => {
                self.toasts.clear();
                r.answer(Ok(json!({})));
            }
            other => r.answer(Err(format!("unknown window request {other:?}"))),
        }
        Task::none()
    }

    fn control_navigate(&mut self, r: Req) -> Task<Msg> {
        let to = r.s("to").unwrap_or_default();
        let t = match to.as_str() {
            "workspace" => {
                let key = r.s("workspace").unwrap_or_default();
                match self.app.resolve(&key) {
                    Some(w) => self.update(Msg::Select(w.id)),
                    None => {
                        r.answer(Err(format!("no workspace {key:?}")));
                        return Task::none();
                    }
                }
            }
            "plugin" => {
                let Some(p) = r.s("plugin") else {
                    r.answer(Err("missing plugin".into()));
                    return Task::none();
                };
                self.update(Msg::OpenPluginPage(p, r.s("page").unwrap_or_else(|| "main".into())))
            }
            "crew" => match r.s("crew").and_then(|k| crate::crew::resolve(&self.app, &k)) {
                Some(c) => self.update(Msg::OpenCrew(c.id)),
                None => {
                    r.answer(Err("no such crew member".into()));
                    return Task::none();
                }
            },
            "settings" => self.update(Msg::ShowSettings),
            "schedules" => self.update(Msg::ShowSchedules),
            "knowledge" => self.update(Msg::ShowKnowledge),
            "skills" => self.update(Msg::ShowSkills),
            "usage" => self.update(Msg::ShowUsage),
            "team" => self.update(Msg::ShowTeam),
            "new" => self.update(Msg::ShowNew),
            "hire" => self.update(Msg::ShowHire),
            other => {
                r.answer(Err(format!("unknown page {other:?}: workspace, plugin, crew, settings, schedules, knowledge, team, new, hire")));
                return Task::none();
            }
        };
        r.answer(Ok(self.control_state()));
        t
    }

    pub(super) fn control_done(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::ControlShot(r, shot) => {
                let path = r.s("path");
                let res = png(&shot).and_then(|bytes| {
                    let mut out = json!({"width": shot.size.width, "height": shot.size.height, "scale": shot.scale_factor});
                    match path {
                        Some(p) => {
                            std::fs::write(&p, &bytes).map_err(|e| format!("{p}: {e}"))?;
                            out["path"] = json!(p);
                        }
                        None => out["png_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes)),
                    }
                    Ok(out)
                });
                r.answer(res);
            }
            Msg::ControlActed(r, res) => {
                r.answer(res.clone());
                return self.update(Msg::PluginActed(res));
            }
            _ => {}
        }
        Task::none()
    }

    /// What the window shows, for an agent driving it.
    pub(super) fn control_state(&self) -> Value {
        let page = match self.page {
            Page::Workspace => "workspace",
            Page::New => "new",
            Page::Schedules => "schedules",
            Page::Settings => "settings",
            Page::Hire => "hire",
            Page::Crew => "crew",
            Page::Knowledge => "knowledge",
            Page::Usage => "usage",
            Page::Team => "team",
            Page::Plugin => "plugin",
            Page::Replies => "replies",
            Page::Skills => "skills",
            Page::Playbooks => "playbooks",
        };
        let ws = self.selected.as_ref().and_then(|id| self.app.get(id));
        let running: Vec<Value> = ws
            .as_ref()
            .and_then(|w| self.logs.get(&w.id))
            .map(|log| {
                log.running()
                    .into_iter()
                    .filter_map(|(depth, id)| log.subs.get(&id).map(|s| json!({"depth": depth, "kind": s.kind, "desc": s.desc, "doing": s.progress, "tools": s.uses, "tokens": s.tokens})))
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "page": page,
            "workspace": ws.as_ref().filter(|_| self.page == Page::Workspace).map(|w| json!({"id": w.id, "name": w.name, "kind": w.kind, "status": w.status, "activity": w.activity, "cwd": w.cwd})),
            "running_subagents": running,
            "composer": self.composer.text().trim_end(),
            "plugin_page": self.plugin_page.as_ref().filter(|_| self.page == Page::Plugin).map(|o| json!({
                "plugin": o.plugin, "page": o.page, "loading": o.view.is_none() && o.error.is_none(),
                "view": o.view, "error": o.error, "form": o.form,
            })),
            "toasts": self.toasts.iter().map(|t| json!({"title": t.title, "body": t.body})).collect::<Vec<_>>(),
            "plugins": self.plugins.iter().map(|p| json!({"name": p.name, "status": p.status, "error": p.error, "sidebar": p.sidebar})).collect::<Vec<_>>(),
            "focused": self.focused,
        })
    }
}

fn png(shot: &window::Screenshot) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut enc = png::Encoder::new(&mut out, shot.size.width, shot.size.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&shot.rgba).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}
