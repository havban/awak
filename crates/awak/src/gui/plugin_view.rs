//! Plugins in the window (plugins.rs): their pages (blocks drawn here),
//! sidebar sections, and their part of the Settings page.

use std::collections::HashMap;

use iced::border::Radius;
use iced::widget::{Column, button, column, container, row, space, text, text_input};
use iced::{Alignment, Border, Color, Element, Length, Padding, Task};
use serde_json::{Value, json};

use super::view::{FS_XS, ACCENT, BLUE, BOLD, BORDER, GREEN, MONO, MUTED, ORANGE, PANEL2, RED, btn, check_box, hr, picker, input_style, muted, panel, small};
use super::{Gui, Msg, Page};

/// A plugin page open in the window.
#[derive(Debug, Clone, Default)]
pub struct OpenPage {
    pub plugin: String,
    pub page: String,
    /// Its content (`page/get`), or None while loading.
    pub view: Option<Value>,
    pub error: Option<String>,
    /// Form values, by "<form>.<key>".
    pub form: HashMap<String, String>,
}

/// Settings → Plugins → Add from git: the repo, its ref, the plugin
/// folders found there and the ones picked; refs typed for git plugins.
#[derive(Debug, Clone)]
pub struct GitForm {
    pub url: String,
    pub git_ref: String,
    pub auto: bool,
    pub found: Option<Result<crate::plugin_git::Listing, String>>,
    pub pick: std::collections::BTreeSet<String>,
    /// "Finding…" or "Installing…" while it runs.
    pub busy: Option<&'static str>,
    /// A new ref typed for a git plugin, by plugin.
    pub refs: HashMap<String, String>,
}

impl Default for GitForm {
    fn default() -> Self {
        GitForm { url: String::new(), git_ref: String::new(), auto: true, found: None, pick: Default::default(), busy: None, refs: HashMap::new() }
    }
}

/// A commit's first 7 characters.
fn short(c: &str) -> &str {
    &c[..c.len().min(7)]
}

/// An RFC 3339 time as local "15 Dec 14:05".
fn when(t: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(t).map(|t| t.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or_default()
}

fn status_color(s: &str) -> Color {
    match s {
        "ok" => GREEN,
        "failed" => RED,
        "running" => BLUE,
        "waiting" => ORANGE,
        "info" => ACCENT,
        _ => MUTED,
    }
}

/// An item's state: a shape (not colour alone), its word on hover.
fn dot<'a>(s: &str) -> Element<'a, Msg> {
    let shape = match s {
        "ok" => "✓",
        "failed" => "!",
        _ => "●",
    };
    let d = text(shape).size(FS_XS).color(status_color(s));
    if s.is_empty() { d.into() } else { super::view::tip(d, s.to_string()) }
}

impl Gui {
    pub(super) fn plugin_update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::OpenPluginPage(plugin, page) => {
                self.page = Page::Plugin;
                self.plugin_page = Some(OpenPage { plugin: plugin.clone(), page: page.clone(), ..OpenPage::default() });
                return self.load_plugin_page();
            }
            Msg::PluginLoaded(plugin, page, r) => {
                if let Some(o) = self.plugin_page.as_mut().filter(|o| o.plugin == plugin && o.page == page) {
                    match r {
                        Ok(v) => {
                            // A form's starting values, unless typed already.
                            for b in v["blocks"].as_array().into_iter().flatten().filter(|b| b["type"] == "form") {
                                let id = b["id"].as_str().unwrap_or("");
                                for f in b["fields"].as_array().into_iter().flatten() {
                                    let k = format!("{id}.{}", f["key"].as_str().unwrap_or(""));
                                    o.form.entry(k).or_insert_with(|| f["value"].as_str().unwrap_or("").to_string());
                                }
                            }
                            o.view = Some(v);
                            o.error = None;
                        }
                        Err(e) => o.error = Some(e),
                    }
                }
            }
            Msg::PluginForm(key, value) => {
                if let Some(o) = self.plugin_page.as_mut() {
                    o.form.insert(key, value);
                }
            }
            Msg::PluginAction { plugin, source, action, item, form } => {
                let values: HashMap<String, String> = match (&form, &self.plugin_page) {
                    (Some(f), Some(o)) => o.form.iter().filter_map(|(k, v)| k.strip_prefix(&format!("{f}.")).map(|k| (k.to_string(), v.clone()))).collect(),
                    _ => HashMap::new(),
                };
                let app = self.app.clone();
                let call = json!({"source": source, "action": action, "item": item, "values": values});
                return Task::perform(
                    async move { crate::plugins::action(&app, &plugin, call).await.map_err(|e| e.to_string()) },
                    Msg::PluginActed,
                );
            }
            Msg::PluginActed(r) => match r {
                Err(e) => return Task::done(Msg::Toast(e)),
                Ok(v) => {
                    let mut tasks = vec![];
                    if let Some(t) = v["toast"].as_str() {
                        tasks.push(Task::done(Msg::Toast(t.to_string())));
                    }
                    if let Some(u) = v["open"].as_str() {
                        let _ = open::that_detached(u);
                    }
                    if v["refresh"] == true {
                        tasks.push(self.load_plugin_page());
                    }
                    return Task::batch(tasks);
                }
            },
            Msg::PluginSetting(plugin, key, value) => {
                self.plugin_settings.insert((plugin, key), value);
            }
            Msg::PluginSaveSettings(plugin) => {
                let values: HashMap<String, String> =
                    self.plugin_settings.iter().filter(|((p, _), _)| *p == plugin).map(|((_, k), v)| (k.clone(), v.clone())).collect();
                self.plugin_settings.retain(|(p, _), _| *p != plugin);
                return match crate::plugins::save_settings(&self.app, &plugin, values) {
                    Ok(()) => Task::done(Msg::Toast(format!("{plugin}: settings saved"))),
                    Err(e) => Task::done(Msg::Toast(e.to_string())),
                };
            }
            Msg::PluginRestart(plugin) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::plugins::restart(&app, &plugin).await.map_err(|e| e.to_string()) }, Msg::Done);
            }
            Msg::PluginMove(name, up) => {
                // Takes effect now, without the settings page's Save.
                let names: Vec<String> = self.plugins.iter().map(|p| p.name.clone()).collect();
                let mut s = self.app.settings();
                s.plugin_order = s.plugin_moved(&names, &name, up);
                self.settings.plugin_order = s.plugin_order.clone();
                self.settings_base.plugin_order = s.plugin_order.clone();
                self.app.save_settings(s);
            }
            Msg::PluginInstallPath(p) => self.plugin_install = p,
            Msg::PluginInstallLink(on) => self.plugin_link = on,
            Msg::PluginInstall => {
                let folder = crate::ops::expand(self.plugin_install.trim());
                if folder.is_empty() {
                    return Task::done(Msg::Toast("Type the folder of a plugin (or its Rust project) first.".into()));
                }
                let (app, link) = (self.app.clone(), self.plugin_link);
                return Task::done(Msg::Toast(format!("Installing from {folder}… (a Rust project is built first)"))).chain(Task::perform(
                    async move {
                        let data = app.data.clone();
                        let (name, dest) = tokio::task::spawn_blocking(move || crate::plugins::install(&data, std::path::Path::new(&folder), link))
                            .await
                            .map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?;
                        crate::plugins::start(&app, &dest).await.map_err(|e| e.to_string())?;
                        Ok(name)
                    },
                    Msg::PluginInstalled,
                ));
            }
            Msg::PluginInstalled(r) => {
                return Task::done(Msg::Toast(match r {
                    Ok(name) => {
                        self.plugin_install.clear();
                        format!("Installed and started {name}.")
                    }
                    Err(e) => format!("Not installed: {e}"),
                }));
            }
            Msg::GitUrl(u) => {
                self.git.url = u;
                self.git.found = None;
                self.git.pick.clear();
            }
            Msg::GitRef(r) => {
                self.git.git_ref = r;
                self.git.found = None;
                self.git.pick.clear();
            }
            Msg::GitAuto(on) => self.git.auto = on,
            Msg::GitFind => {
                let url = crate::ops::expand(self.git.url.trim());
                if url.is_empty() {
                    return Task::done(Msg::Toast("Type a git repository first.".into()));
                }
                self.git.busy = Some("Finding…");
                let (data, r) = (self.app.data.clone(), self.git.git_ref.trim().to_string());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || crate::plugin_git::find(&data, &url, &r)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
                    },
                    Msg::GitFound,
                );
            }
            Msg::GitFound(r) => {
                self.git.busy = None;
                self.git.pick.clear();
                // One plugin: picked already.
                if let Ok(l) = &r
                    && let [one] = l.plugins.as_slice() {
                    self.git.pick.insert(one.path.clone());
                }
                self.git.found = Some(r);
            }
            Msg::GitPick(path, on) => {
                if on {
                    self.git.pick.insert(path);
                } else {
                    self.git.pick.remove(&path);
                }
            }
            Msg::GitInstall => {
                let Some(Ok(l)) = &self.git.found else { return Task::none() };
                if self.git.pick.is_empty() {
                    return Task::done(Msg::Toast("Pick the plugin folders to install.".into()));
                }
                self.git.busy = Some("Installing…");
                let (app, url, r, paths, auto) = (self.app.clone(), l.url.clone(), l.git_ref.clone(), self.git.pick.iter().cloned().collect(), self.git.auto);
                return Task::done(Msg::Toast(format!("Installing from {url}… (a Rust plugin is built first)"))).chain(Task::perform(
                    async move { crate::plugin_git::install_and_start(&app, url, r, paths, auto).await.map_err(|e| e.to_string()) },
                    Msg::GitInstalled,
                ));
            }
            Msg::GitInstalled(r) => {
                self.git.busy = None;
                return Task::done(Msg::Toast(match r {
                    Ok(names) => {
                        self.git = GitForm { refs: std::mem::take(&mut self.git.refs), ..GitForm::default() };
                        format!("Installed and started {}.", names.join(", "))
                    }
                    Err(e) => format!("Not installed: {e}"),
                }));
            }
            Msg::PluginReloadRepo(name) => {
                let app = self.app.clone();
                return Task::perform(
                    async move { crate::plugin_git::update(&app, vec![name], true).await.pop().ok_or_else(|| "nothing updated".to_string()) },
                    Msg::PluginGitDone,
                );
            }
            Msg::PluginAutoUpdate(name, on) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::plugin_git::change(&app, &name, None, Some(on)).await.map_err(|e| e.to_string()) }, Msg::PluginGitDone);
            }
            Msg::PluginRefEdit(name, r) => {
                self.git.refs.insert(name, r);
            }
            Msg::PluginRefSet(name) => {
                let Some(r) = self.git.refs.remove(&name) else { return Task::none() };
                let app = self.app.clone();
                return Task::done(Msg::Toast(format!("{name}: switching to {}…", if r.trim().is_empty() { "the default branch" } else { r.trim() }))).chain(Task::perform(
                    async move { crate::plugin_git::change(&app, &name, Some(r), None).await.map_err(|e| e.to_string()) },
                    Msg::PluginGitDone,
                ));
            }
            Msg::PluginGitDone(r) => match r {
                Err(e) => return Task::done(Msg::Toast(e)),
                Ok(o) if !o.error.is_empty() => return Task::done(Msg::Toast(format!("{}: not updated: {}", o.name, o.error))),
                Ok(o) if o.changed => return Task::done(Msg::Toast(format!("{}: installed {} and restarted", o.name, short(&o.to)))),
                Ok(_) => {}
            },
            Msg::AskPluginRemove(name) => self.plugin_remove = name,
            Msg::PluginRemove(name) => {
                self.plugin_remove = None;
                if let Err(e) = crate::plugins::remove(&self.app, &name) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
                if self.plugin_page.as_ref().is_some_and(|o| o.plugin == name) {
                    self.plugin_page = None;
                    self.page = Page::Workspace;
                }
            }
            Msg::PluginsReload => {
                let app = self.app.clone();
                return Task::perform(
                    async move {
                        crate::plugins::start_all(app).await;
                        Ok(())
                    },
                    Msg::Done,
                );
            }
            _ => {}
        }
        Task::none()
    }

    pub(super) fn load_plugin_page(&mut self) -> Task<Msg> {
        let Some(o) = self.plugin_page.clone() else { return Task::none() };
        let app = self.app.clone();
        let (p, pg) = (o.plugin.clone(), o.page.clone());
        Task::perform(async move { crate::plugins::page(&app, &o.plugin, &o.page).await.map_err(|e| e.to_string()) }, move |r| {
            Msg::PluginLoaded(p.clone(), pg.clone(), r)
        })
    }

    /// The sidebar: each plugin's pages, then its section and items.
    /// The plugins in the user's order (Settings → Plugins, ▲▼).
    pub(super) fn ordered_plugins(&self) -> Vec<&crate::plugins::View> {
        let names: Vec<String> = self.plugins.iter().map(|p| p.name.clone()).collect();
        self.app.settings().plugin_rank(&names).iter().filter_map(|n| self.plugins.iter().find(|p| &p.name == n)).collect()
    }

    pub(super) fn plugin_sidebar(&self) -> Column<'_, Msg> {
        let mut col = Column::new().spacing(2);
        let running: Vec<&crate::plugins::View> = self.ordered_plugins().into_iter().filter(|p| p.status == "running").collect();
        if running.is_empty() {
            return col;
        }
        col = col.push(container(muted("PLUGINS").size(FS_XS)).padding(Padding { top: 12.0, right: 10.0, bottom: 2.0, left: 10.0 }));
        for p in running {
            let c = &p.info["contributes"];
            for pg in c["pages"].as_array().into_iter().flatten() {
                let id = pg["id"].as_str().unwrap_or("").to_string();
                let on = self.page == Page::Plugin && self.plugin_page.as_ref().is_some_and(|o| o.plugin == p.name && o.page == id);
                let icon = pg["icon"].as_str().filter(|i| !i.is_empty()).unwrap_or("▸");
                let label = format!("{icon} {}", pg["title"].as_str().unwrap_or(&id));
                col = col.push(
                    button(text(label).size(13))
                        .width(Length::Fill)
                        .padding([4, 10])
                        .style(btn(if on { "" } else { "ghost" }))
                        .on_press(Msg::OpenPluginPage(p.name.clone(), id)),
                );
            }
            if let Some(title) = c["sidebar"]["title"].as_str() {
                col = col.push(container(text(title).size(12).font(BOLD).color(MUTED)).padding(Padding { top: 6.0, right: 10.0, bottom: 0.0, left: 10.0 }));
                for it in &p.sidebar {
                    let mut line = column![
                        row![dot(it["status"].as_str().unwrap_or("")), text(it["title"].as_str().unwrap_or("").to_string()).size(12.5)].spacing(6).align_y(Alignment::Center),
                    ];
                    if let Some(s) = it["subtitle"].as_str().filter(|s| !s.is_empty()) {
                        line = line.push(muted(s.to_string()).size(FS_XS));
                    }
                    // Click: its link, or the plugin's first page.
                    let msg = match (it["url"].as_str(), c["pages"][0]["id"].as_str()) {
                        (Some(u), _) => Some(Msg::OpenUrl(u.to_string())),
                        (None, Some(pg)) => Some(Msg::OpenPluginPage(p.name.clone(), pg.to_string())),
                        _ => None,
                    };
                    let b = button(line).width(Length::Fill).padding(Padding { top: 2.0, right: 8.0, bottom: 2.0, left: 18.0 }).style(btn("ghost"));
                    col = col.push(match msg {
                        Some(m) => b.on_press(m),
                        None => b,
                    });
                }
                if p.sidebar.is_empty() {
                    col = col.push(container(muted("Nothing yet.").size(FS_XS)).padding(Padding { top: 0.0, right: 8.0, bottom: 2.0, left: 18.0 }));
                }
            }
        }
        col
    }

    /// A plugin's page: its blocks.
    pub(super) fn plugin_page_view(&self) -> Element<'_, Msg> {
        let Some(o) = &self.plugin_page else { return self.empty_view() };
        let plugin = o.plugin.clone();
        let source = format!("page:{}", o.page);
        let title = o.view.as_ref().and_then(|v| v["title"].as_str()).unwrap_or(&o.page).to_string();
        let head = row![
            column![text(title).font(BOLD).size(18), muted(format!("plugin {}", o.plugin)).size(12)].spacing(2).width(Length::Fill),
            small("Refresh", "", Msg::OpenPluginPage(o.plugin.clone(), o.page.clone())),
        ]
        .align_y(Alignment::Center);
        let mut col = Column::new().spacing(14).padding([18, 22]).max_width(1000);
        col = col.push(head);
        if let Some(e) = &o.error {
            col = col.push(text(format!("The plugin could not show this page: {e}")).size(13).color(RED));
        }
        let Some(v) = &o.view else {
            return container(col.push(muted("Loading…").size(13))).width(Length::Fill).into();
        };
        for b in v["blocks"].as_array().into_iter().flatten() {
            col = col.push(self.block(&plugin, &source, b, &o.form));
        }
        iced::widget::scrollable(container(col.width(Length::Fill)).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    fn action_button<'a>(&self, plugin: &str, source: &str, a: &Value, item: Option<String>, form: Option<String>) -> Element<'a, Msg> {
        let label = a["label"].as_str().unwrap_or("").to_string();
        let style = match a["style"].as_str().unwrap_or("") {
            "primary" => "primary",
            "danger" => "danger",
            _ => "",
        };
        button(text(label).size(13))
            .padding([4, 10])
            .style(btn(style))
            .on_press(Msg::PluginAction {
                plugin: plugin.to_string(),
                source: source.to_string(),
                action: a["id"].as_str().unwrap_or("").to_string(),
                item,
                form,
            })
            .into()
    }

    fn block<'a>(&self, plugin: &str, source: &str, b: &Value, form: &HashMap<String, String>) -> Element<'a, Msg> {
        match b["type"].as_str().unwrap_or("") {
            "text" => text(b["text"].as_str().unwrap_or("").to_string()).size(14).into(),
            "items" => {
                let mut list = Column::new().spacing(8);
                for it in b["items"].as_array().into_iter().flatten() {
                    let id = it["id"].as_str().map(str::to_string);
                    let mut head = row![dot(it["status"].as_str().unwrap_or("")), text(it["title"].as_str().unwrap_or("").to_string()).font(BOLD).size(14)]
                        .spacing(8)
                        .align_y(Alignment::Center);
                    if let Some(s) = it["status"].as_str().filter(|s| *s != "none" && !s.is_empty()) {
                        head = head.push(text(s.to_string()).size(12).color(status_color(s)));
                    }
                    let mut c = column![head].spacing(4);
                    if let Some(s) = it["subtitle"].as_str().filter(|s| !s.is_empty()) {
                        c = c.push(muted(s.to_string()).size(12.5));
                    }
                    let mut acts = row![].spacing(6);
                    if let Some(u) = it["url"].as_str() {
                        acts = acts.push(button(text("Open").size(13)).padding([4, 10]).style(btn("ghost")).on_press(Msg::OpenUrl(u.to_string())));
                    }
                    for a in it["actions"].as_array().into_iter().flatten() {
                        acts = acts.push(self.action_button(plugin, source, a, id.clone(), None));
                    }
                    c = c.push(acts);
                    list = list.push(container(c).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)));
                }
                list.into()
            }
            "table" => {
                let cols: Vec<String> = b["columns"].as_array().into_iter().flatten().map(|c| c.as_str().unwrap_or("").to_string()).collect();
                let mut t = Column::new().spacing(4);
                let mut header = row![].spacing(12);
                for c in &cols {
                    header = header.push(text(c.clone()).font(BOLD).size(12.5).color(MUTED).width(Length::FillPortion(1)));
                }
                t = t.push(header).push(hr());
                for r in b["rows"].as_array().into_iter().flatten() {
                    let mut line = row![].spacing(12);
                    for cell in r.as_array().into_iter().flatten() {
                        line = line.push(text(cell.as_str().map(str::to_string).unwrap_or_else(|| cell.to_string())).size(13).font(MONO).width(Length::FillPortion(1)));
                    }
                    t = t.push(line);
                }
                container(t).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)).into()
            }
            "form" => {
                let id = b["id"].as_str().unwrap_or("").to_string();
                let mut c = Column::new().spacing(8);
                for f in b["fields"].as_array().into_iter().flatten() {
                    let key = format!("{id}.{}", f["key"].as_str().unwrap_or(""));
                    let value = form.get(&key).cloned().unwrap_or_default();
                    c = c.push(field_input(f, value, move |v| Msg::PluginForm(key.clone(), v)));
                }
                let submit = json!({"id": id, "label": b["submit"].as_str().unwrap_or("Submit"), "style": "primary"});
                c = c.push(self.action_button(plugin, source, &submit, None, Some(id)));
                container(c).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)).into()
            }
            "buttons" => {
                let mut r = row![].spacing(6);
                for a in b["actions"].as_array().into_iter().flatten() {
                    r = r.push(self.action_button(plugin, source, a, None, None));
                }
                r.into()
            }
            other => muted(format!("(unknown block {other})")).size(12).into(),
        }
    }

    /// Settings → Plugins: the folder, and each plugin's state and fields.
    pub(super) fn plugins_settings(&self) -> Element<'_, Msg> {
        let folder = crate::plugins::dir(&self.app.data).display().to_string();
        let mut col = column![
            column![text("Plugins").font(BOLD).size(16), muted(format!("Programs in {folder}, one folder each. How to make one: awak.sh/docs/plugins")).size(12.5)].spacing(2),
            row![
                text_input("Install from folder: a plugin, or its Rust project (built for you)", &self.plugin_install)
                    .on_input(Msg::PluginInstallPath)
                    .on_submit(Msg::PluginInstall)
                    .size(13.5)
                    .style(input_style),
                check_box(self.plugin_link).label("for development (link)").on_toggle(Msg::PluginInstallLink).text_size(12.5),
                small("Install", "primary", Msg::PluginInstall),
                small("Reload plugins", "", Msg::PluginsReload),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            muted("Or in a terminal: awak plugin install <folder> [--link]. Linked: runs from the project; rebuild, then Restart.").size(FS_XS),
        ]
        .spacing(10);
        col = col.push(self.git_form());
        if self.plugins.is_empty() {
            col = col.push(muted("No plugins yet.").size(13));
        }
        let all = self.ordered_plugins();
        let last = all.len().saturating_sub(1);
        for (i, p) in all.into_iter().enumerate() {
            let version = p.info["version"].as_str().unwrap_or("");
            let color = match p.status.as_str() {
                "running" => GREEN,
                "error" => RED,
                _ => MUTED,
            };
            let mut c = column![
                row![
                    text(p.name.clone()).font(BOLD).size(14),
                    muted(version.to_string()).size(12),
                    text(p.status.clone()).size(12).color(color),
                    space().width(Length::Fill),
                    {
                        let mut up = button(container(text("▲").size(FS_XS)).center(Length::Fill)).width(28).height(28).padding(0).style(btn("ghost"));
                        if i > 0 {
                            up = up.on_press(Msg::PluginMove(p.name.clone(), true));
                        }
                        super::view::tip(up, "Move up (its place in the sidebar)")
                    },
                    {
                        let mut down = button(container(text("▼").size(FS_XS)).center(Length::Fill)).width(28).height(28).padding(0).style(btn("ghost"));
                        if i < last {
                            down = down.on_press(Msg::PluginMove(p.name.clone(), false));
                        }
                        super::view::tip(down, "Move down")
                    },
                    small("Restart", "", Msg::PluginRestart(p.name.clone())),
                    small("Remove…", "danger", Msg::AskPluginRemove(Some(p.name.clone()))),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(6);
            if self.plugin_remove.as_deref() == Some(p.name.as_str()) {
                c = c.push(
                    row![
                        text(format!("Remove plugin “{}”? It stops, and its folder is deleted.", p.name)).size(13).color(RED).width(Length::Fill),
                        small("Remove", "danger", Msg::PluginRemove(p.name.clone())),
                        small("Keep", "ghost", Msg::AskPluginRemove(None)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            if let Some(d) = p.info["description"].as_str().filter(|d| !d.is_empty()) {
                c = c.push(muted(d.to_string()).size(12.5));
            }
            if !p.error.is_empty() {
                c = c.push(text(p.error.clone()).size(12).color(if p.status == "error" { RED } else { MUTED }));
            }
            if let Some(src) = &p.source {
                c = c.push(self.git_source(p, src));
            }
            let fields: Vec<Value> = p.info["contributes"]["settings"].as_array().cloned().unwrap_or_default();
            for f in &fields {
                let key = f["key"].as_str().unwrap_or("").to_string();
                let edited = self.plugin_settings.get(&(p.name.clone(), key.clone())).cloned();
                let secret = f["type"] == "secret";
                let value = edited.unwrap_or_else(|| if secret { String::new() } else { p.settings.get(&key).cloned().unwrap_or_default() });
                let mut f = f.clone();
                if secret && p.secret_set.contains(&key) {
                    f["help"] = json!(format!("{} (set; leave empty to keep it)", f["help"].as_str().unwrap_or("")).trim().to_string());
                }
                let (name, k) = (p.name.clone(), key.clone());
                c = c.push(field_input(&f, value, move |v| Msg::PluginSetting(name.clone(), k.clone(), v)));
            }
            if !fields.is_empty() {
                c = c.push(small("Save", "primary", Msg::PluginSaveSettings(p.name.clone())));
            }
            col = col.push(container(c).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)));
        }
        col.into()
    }
}

impl Gui {
    /// Add from git: repo and ref, Find, the plugin folders with boxes,
    /// Update automatically, Install.
    fn git_form(&self) -> Element<'_, Msg> {
        let g = &self.git;
        let busy = g.busy.is_some();
        let mut find = button(text(if g.busy == Some("Finding…") { "Finding…" } else { "Find plugins" }).size(13)).padding([4, 10]).style(btn(""));
        if !busy {
            find = find.on_press(Msg::GitFind);
        }
        let mut c = column![
            text("Add from git").font(BOLD).size(14),
            row![
                text_input("Repository: https://…, git@host:owner/repo, or a folder", &g.url).on_input(Msg::GitUrl).on_submit(Msg::GitFind).size(13.5).style(input_style),
                text_input("branch, tag or commit; empty: default branch", &g.git_ref)
                    .on_input(Msg::GitRef)
                    .on_submit(Msg::GitFind)
                    .size(13.5)
                    .width(Length::Fixed(300.0))
                    .style(input_style),
                find,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        match &g.found {
            Some(Err(e)) => c = c.push(text(e.clone()).size(12.5).color(RED)),
            Some(Ok(l)) => {
                let at = if l.git_ref.is_empty() { "the default branch".to_string() } else { format!("{} {}", l.kind, l.git_ref) };
                let n = l.plugins.len();
                c = c.push(muted(format!("{n} plugin{} at {at} ({})", if n == 1 { "" } else { "s" }, short(&l.commit))).size(12));
                if n == 0 {
                    c = c.push(muted("No folder with a plugin.json in this repo.").size(12.5));
                }
                for f in &l.plugins {
                    let folder = if f.path.is_empty() { "(the repo's root)".to_string() } else { f.path.clone() };
                    let label = if f.name.is_empty() { folder.clone() } else { f.name.clone() };
                    let path = f.path.clone();
                    let mut line = row![
                        check_box(g.pick.contains(&f.path)).label(label).on_toggle(move |on| Msg::GitPick(path.clone(), on)).text_size(13.5),
                        text(folder).size(12).font(MONO).color(MUTED),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center);
                    if !f.description.is_empty() {
                        line = line.push(muted(f.description.clone()).size(12.5));
                    }
                    c = c.push(container(line).padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 6.0 }));
                }
                let mut install = button(text(if g.busy == Some("Installing…") { "Installing…" } else { "Install" }).size(13)).padding([4, 10]).style(btn("primary"));
                if !busy && !g.pick.is_empty() {
                    install = install.on_press(Msg::GitInstall);
                }
                c = c.push(
                    row![
                        check_box(g.auto).label("Update automatically (a branch is checked every few hours)").on_toggle(Msg::GitAuto).text_size(12.5),
                        space().width(Length::Fill),
                        install,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            None => {}
        }
        c = c.push(
            muted("Installing runs the repo's build for a Rust plugin (its build script too): add only repos you trust. git uses your own access (ssh keys, credential helper). Or: awak plugin find --git <url>, awak plugin install --git <url> --path <folder>.")
                .size(FS_XS),
        );
        container(c).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)).into()
    }

    /// A git plugin's source: url · ref · commit, auto update, a ref to
    /// switch to, Reload from repo, the last check.
    fn git_source<'a>(&'a self, p: &'a crate::plugins::View, src: &'a crate::plugin_git::Source) -> Element<'a, Msg> {
        let r = if src.git_ref.is_empty() { "default branch".to_string() } else { src.git_ref.clone() };
        let path = if src.path.is_empty() { String::new() } else { format!(" · {}", src.path) };
        let name = p.name.clone();
        let auto: Element<'a, Msg> = if src.pinned() {
            muted(format!("Pinned to a {} (no updates)", src.kind)).size(12.5).into()
        } else {
            let n = name.clone();
            let mut cb = check_box(src.auto_update).label("Update automatically").text_size(12.5);
            if !p.updating {
                cb = cb.on_toggle(move |on| Msg::PluginAutoUpdate(n.clone(), on));
            }
            cb.into()
        };
        let typed = self.git.refs.get(&name).cloned();
        let n2 = name.clone();
        let mut ref_input = text_input("branch, tag or commit", typed.as_deref().unwrap_or(&src.git_ref)).on_input(move |v| Msg::PluginRefEdit(n2.clone(), v)).size(12.5).width(Length::Fixed(200.0)).style(input_style);
        let mut switch = button(text("Switch").size(12.5)).padding([3, 9]).style(btn("ghost"));
        if typed.as_ref().is_some_and(|t| t.trim() != src.git_ref) && !p.updating {
            ref_input = ref_input.on_submit(Msg::PluginRefSet(name.clone()));
            switch = switch.on_press(Msg::PluginRefSet(name.clone()));
        }
        let mut reload = button(text(if p.updating { "Updating…" } else { "Reload from repo" }).size(13)).padding([4, 10]).style(btn(""));
        if !p.updating {
            reload = reload.on_press(Msg::PluginReloadRepo(name.clone()));
        }
        let mut c = column![
            row![
                text("git").size(FS_XS).font(BOLD).color(MUTED),
                text(format!("{}{path} · {r} · {}", src.url, short(&src.commit))).size(12).font(MONO),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![auto, space().width(Length::Fill), ref_input, switch, reload].spacing(8).align_y(Alignment::Center),
        ]
        .spacing(6);
        if !src.checked.is_empty() {
            c = c.push(muted(format!("Checked {}", when(&src.checked))).size(FS_XS));
        }
        if !src.error.is_empty() {
            c = c.push(text(format!("Last update failed (this version keeps running): {}", src.error)).size(12).color(RED));
        }
        container(c).padding(Padding { top: 6.0, right: 0.0, bottom: 2.0, left: 0.0 }).into()
    }
}

/// One field (form or settings), by type: string, secret, number, bool, select.
fn field_input<'a>(f: &Value, value: String, on: impl Fn(String) -> Msg + Clone + 'a) -> Element<'a, Msg> {
    let label = f["label"].as_str().unwrap_or("").to_string();
    let help = f["help"].as_str().unwrap_or("").to_string();
    let input: Element<'a, Msg> = match f["type"].as_str().unwrap_or("string") {
        "bool" => {
            let on2 = on.clone();
            check_box(value == "true").label(label.clone()).on_toggle(move |b| on2(b.to_string())).text_size(13.5).into()
        }
        "select" => {
            let opts: Vec<String> = f["options"].as_array().into_iter().flatten().filter_map(|o| o.as_str().map(str::to_string)).collect();
            let sel = opts.iter().find(|o| **o == value).cloned();
            picker(opts, sel, on).text_size(13.5).into()
        }
        kind => {
            let mut t = text_input(&label, &value).on_input(on).size(13.5).style(input_style);
            if kind == "secret" {
                t = t.secure(true);
            }
            t.into()
        }
    };
    let mut c = Column::new().spacing(3);
    if f["type"] != "bool" {
        c = c.push(text(label).size(12.5).color(MUTED));
    }
    c = c.push(input);
    if !help.is_empty() {
        c = c.push(muted(help).size(FS_XS));
    }
    container(c).style(|_| container::Style { border: Border { radius: Radius::new(0), ..Border::default() }, ..container::Style::default() }).into()
}
