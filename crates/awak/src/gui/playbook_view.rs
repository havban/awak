//! Knowledge → Playbooks: the playbooks (edit, run), their runs (each
//! repository × step, and its cost), drafts learned from repetitive work to
//! review, and the repetitive work awak noticed (also on the Team board).

use std::collections::BTreeMap;

use iced::widget::{Column, button, column, container, row, scrollable, space, text, text_editor, text_input};
use iced::{Alignment, Element, Length, Task};

use super::view::{FS_XS, ACCENT, BLUE, BOLD, BORDER, GREEN, MONO, MUTED, ORANGE, PANEL, PANEL2, PURPLE, RED, btn, check_box, hr, picker, editor_style, input_style, muted, panel, small};
use super::{Choice, Gui, Msg, Page};
use crate::learn::{Draft, Suggestion};
use crate::playbooks::{self, LaneState, Playbook, Run, StepState};

#[derive(Debug, Clone)]
pub enum PbMsg {
    Show,
    New,
    Edit(String),
    EditAction(text_editor::Action),
    EditSave,
    Delete(String),
    /// "Delete…": asked first (false: kept).
    AskDelete(bool),
    /// The run dialog for a playbook.
    RunDialog(String),
    Param(String, String),
    Repo(String, bool),
    RepoAdd(String),
    RepoAddSave,
    Crew(Choice),
    Model(String),
    Concurrency(String),
    Pilot(String),
    Start,
    ShowRun(String),
    Approve(String, Option<String>),
    GoOn(String),
    StopRun(String),
    Forget(String),
    /// Learning a suggestion: ask first (its cost), then go.
    Learn(String),
    LearnGo(String),
    LearnStarted(Result<String, String>),
    Dismiss(String),
    Review(String),
    DraftAction(text_editor::Action),
    /// Save the draft (and open the run dialog with what it left to do).
    SaveDraft(String, bool),
    DiscardDraft(String),
    /// Back to the list.
    List,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PbView {
    #[default]
    List,
    Edit,
    Run,
    Review,
}

/// The run dialog's form.
#[derive(Default)]
pub struct RunForm {
    pub playbook: Playbook,
    pub params: BTreeMap<String, String>,
    /// Folders offered, and whether each is ticked.
    pub repos: Vec<(String, bool)>,
    pub add: String,
    pub crew: Option<String>,
    pub model: String,
    pub concurrency: String,
    pub pilot: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct PbState {
    pub list: Vec<Playbook>,
    pub bad: Vec<(String, String)>,
    pub runs: Vec<Run>,
    pub drafts: Vec<Draft>,
    pub suggestions: Vec<Suggestion>,
    pub view: PbView,
    /// The playbook being edited (None: a new one) and its text.
    pub editing: Option<String>,
    pub editor: text_editor::Content,
    pub error: Option<String>,
    pub dialog: Option<RunForm>,
    /// The run shown.
    pub run: Option<String>,
    /// A suggestion whose learning waits for the user's OK: (key, prompt tokens, price).
    pub learn_ask: Option<(String, u64, f64)>,
    /// The draft reviewed, and its text.
    pub draft: Option<String>,
    pub draft_editor: text_editor::Content,
    /// The playbook being edited waits for a yes to its deletion.
    pub confirm_delete: bool,
}

/// A new playbook's text.
const BLANK: &str = "---\nname: my-playbook\ndescription: What it does, and when to use it.\nparam.example: What the value is | its default\n---\nWhat the agent should know first: the goal, what to watch for.\n\n## First step\nWhat the agent does in this step ({example}).\n\n## Check\n@gate\nRun the build and the tests.\n";

impl Gui {
    pub(super) fn pb_reload(&mut self) {
        let (list, bad) = playbooks::list_all(&self.app.data);
        self.pb.list = list;
        self.pb.bad = bad;
        self.pb.runs = playbooks::runs(&self.app);
        self.pb.drafts = crate::learn::drafts(&self.app);
    }

    pub(super) fn pb_update(&mut self, m: PbMsg) -> Task<Msg> {
        let toast = |t: String| Task::done(Msg::Toast(t));
        match m {
            PbMsg::Show => {
                self.page = Page::Playbooks;
                self.pb.view = PbView::List;
                self.pb_reload();
                let app = self.app.clone();
                self.pb.suggestions = crate::learn::suggestions(&app);
            }
            PbMsg::List => {
                self.pb.view = PbView::List;
                self.pb.dialog = None;
                self.pb_reload();
            }
            PbMsg::New => {
                self.pb.editing = None;
                self.pb.editor = text_editor::Content::with_text(BLANK);
                self.pb.error = None;
                self.pb.view = PbView::Edit;
            }
            PbMsg::Edit(name) => match playbooks::text(&self.app.data, &name) {
                Ok(t) => {
                    self.pb.editing = Some(name);
                    self.pb.confirm_delete = false;
                    self.pb.editor = text_editor::Content::with_text(&t);
                    self.pb.error = None;
                    self.pb.view = PbView::Edit;
                }
                Err(e) => return toast(e.to_string()),
            },
            PbMsg::EditAction(a) => {
                self.pb.editor.perform(a);
                // Checked as it is typed: its problems show under it.
                self.pb.error = playbooks::parse(&self.pb.editor.text()).err().map(|e| e.to_string());
            }
            PbMsg::EditSave => match playbooks::save(&self.app.data, &self.pb.editor.text(), self.pb.editing.as_deref()) {
                Ok(p) => {
                    self.pb.view = PbView::List;
                    self.pb_reload();
                    return toast(format!("Saved the playbook {}.", p.name));
                }
                Err(e) => self.pb.error = Some(e.to_string()),
            },
            PbMsg::AskDelete(on) => self.pb.confirm_delete = on,
            PbMsg::Delete(name) => {
                self.pb.confirm_delete = false;
                if let Err(e) = playbooks::delete(&self.app.data, &name) {
                    return toast(e.to_string());
                }
                self.pb.view = PbView::List;
                self.pb_reload();
            }
            PbMsg::RunDialog(name) => match playbooks::load(&self.app.data, &name) {
                Ok(p) => self.pb.dialog = Some(self.run_form(p)),
                Err(e) => return toast(e.to_string()),
            },
            PbMsg::Param(k, v) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.params.insert(k, v);
                }
            }
            PbMsg::Repo(r, on) => {
                if let Some(f) = &mut self.pb.dialog
                    && let Some(x) = f.repos.iter_mut().find(|x| x.0 == r)
                {
                    x.1 = on;
                }
            }
            PbMsg::RepoAdd(v) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.add = v;
                }
            }
            PbMsg::RepoAddSave => {
                if let Some(f) = &mut self.pb.dialog {
                    let d = crate::ops::expand(f.add.trim());
                    match std::fs::canonicalize(&d) {
                        Ok(p) if p.is_dir() => {
                            let p = p.display().to_string();
                            f.repos.retain(|x| x.0 != p);
                            f.repos.insert(0, (p, true));
                            f.add.clear();
                            f.error = None;
                        }
                        _ => f.error = Some(format!("{d} is not a folder")),
                    }
                }
            }
            PbMsg::Crew(c) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.crew = Some(c.0).filter(|c| !c.is_empty());
                }
            }
            PbMsg::Model(v) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.model = v;
                }
            }
            PbMsg::Concurrency(v) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.concurrency = v.chars().filter(char::is_ascii_digit).collect();
                }
            }
            PbMsg::Pilot(v) => {
                if let Some(f) = &mut self.pb.dialog {
                    f.pilot = v.chars().filter(char::is_ascii_digit).collect();
                }
            }
            PbMsg::Start => {
                let Some(f) = &mut self.pb.dialog else { return Task::none() };
                let ask = playbooks::RunAsk {
                    playbook: f.playbook.name.clone(),
                    repos: f.repos.iter().filter(|x| x.1).map(|x| x.0.clone()).collect(),
                    params: f.params.clone(),
                    crew: f.crew.clone(),
                    model: Some(f.model.clone()),
                    account: None,
                    concurrency: f.concurrency.parse().ok(),
                    pilot: f.pilot.parse().ok(),
                };
                match playbooks::start(&self.app, ask) {
                    Ok(r) => {
                        self.pb.dialog = None;
                        self.pb_reload();
                        self.pb.run = Some(r.id);
                        self.pb.view = PbView::Run;
                    }
                    Err(e) => f.error = Some(e.to_string()),
                }
            }
            PbMsg::ShowRun(id) => {
                self.page = Page::Playbooks;
                self.pb_reload();
                self.pb.run = Some(id);
                self.pb.view = PbView::Run;
            }
            PbMsg::Approve(id, repo) => {
                if let Err(e) = playbooks::approve(&self.app, &id, repo.as_deref()) {
                    return toast(e.to_string());
                }
            }
            PbMsg::GoOn(id) => {
                if let Err(e) = playbooks::go_on(&self.app, &id) {
                    return toast(e.to_string());
                }
            }
            PbMsg::StopRun(id) => {
                if let Err(e) = playbooks::stop(&self.app, &id) {
                    return toast(e.to_string());
                }
            }
            PbMsg::Forget(id) => {
                if let Err(e) = playbooks::forget(&self.app, &id) {
                    return toast(e.to_string());
                }
                self.pb.view = PbView::List;
            }
            PbMsg::Learn(key) => {
                let Some(s) = self.pb.suggestions.iter().find(|s| s.key == key) else { return Task::none() };
                let p = crate::learn::prompt(&self.app, s);
                let (tokens, usd) = crate::learn::estimate(&self.app, &p);
                self.pb.learn_ask = Some((key, tokens, usd));
            }
            PbMsg::LearnGo(key) => {
                self.pb.learn_ask = None;
                let app = self.app.clone();
                return Task::perform(async move { crate::learn::learn(&app, &key).await.map(|w| w.id).map_err(|e| e.to_string()) }, |r| Msg::Pb(PbMsg::LearnStarted(r)));
            }
            PbMsg::LearnStarted(r) => match r {
                Ok(id) => {
                    self.pb.suggestions = crate::learn::suggestions(&self.app);
                    return Task::done(Msg::Select(id)).chain(toast("Learning it: the chat drafts a playbook, scripts and a skill. The draft shows under Knowledge → Playbooks for you to review.".into()));
                }
                Err(e) => return toast(format!("Could not start learning: {e}")),
            },
            PbMsg::Dismiss(key) => {
                crate::learn::dismiss(&self.app, &key);
                self.pb.suggestions.retain(|s| s.key != key);
            }
            PbMsg::Review(id) => {
                if let Some(d) = self.pb.drafts.iter().find(|d| d.id == id) {
                    self.pb.draft_editor = text_editor::Content::with_text(&d.text);
                    self.pb.draft = Some(id);
                    self.pb.error = None;
                    self.pb.view = PbView::Review;
                    self.page = Page::Playbooks;
                }
            }
            PbMsg::DraftAction(a) => {
                self.pb.draft_editor.perform(a);
                self.pb.error = playbooks::parse(&self.pb.draft_editor.text()).err().map(|e| e.to_string());
            }
            PbMsg::SaveDraft(id, run) => match crate::learn::save_draft(&self.app, &id, Some(&self.pb.draft_editor.text())) {
                Ok(p) => {
                    self.pb.view = PbView::List;
                    self.pb_reload();
                    self.pb.suggestions = crate::learn::suggestions(&self.app);
                    if run {
                        self.pb.dialog = Some(self.run_form(p));
                    }
                    return toast("Saved. Its skill waits under Knowledge → Skills too, if it has one.".into());
                }
                Err(e) => self.pb.error = Some(e.to_string()),
            },
            PbMsg::DiscardDraft(id) => {
                crate::learn::discard_draft(&self.app, &id);
                self.pb.view = PbView::List;
                self.pb_reload();
            }
        }
        Task::none()
    }

    /// The run dialog for a playbook: its parameters' defaults, the
    /// repositories learning left ticked, the model it recommends.
    pub(super) fn run_form(&self, p: Playbook) -> RunForm {
        let pre = playbooks::preselect(&self.app, &p);
        let mut repos: Vec<(String, bool)> = pre.iter().map(|r| (r.clone(), true)).collect();
        for r in playbooks::known_repos(&self.app) {
            if !repos.iter().any(|x| x.0 == r) {
                repos.push((r, false));
            }
        }
        let model = p.model.clone().unwrap_or_else(|| self.app.settings().crew_worker_model);
        RunForm {
            params: p.params.iter().map(|x| (x.name.clone(), x.default.clone())).collect(),
            repos,
            model,
            concurrency: p.concurrency.unwrap_or_else(|| self.app.settings().crew_max_subagents.max(1)).to_string(),
            pilot: p.pilot.map(|n| n.to_string()).unwrap_or_else(|| if pre.len() > 3 { "2".into() } else { String::new() }),
            playbook: p,
            ..RunForm::default()
        }
    }

    pub(super) fn playbooks_view(&self) -> Element<'_, Msg> {
        let body: Element<'_, Msg> = match self.pb.view {
            PbView::Edit => self.pb_editor(),
            PbView::Run => self.pb_run_view(),
            PbView::Review => self.pb_review(),
            PbView::List => self.pb_list(),
        };
        let page = scrollable(container(body).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill);
        match &self.pb.dialog {
            Some(f) => iced::widget::stack![page, self.pb_dialog(f)].into(),
            None => page.into(),
        }
    }

    /// Repetitive work awak noticed, each with Learn it and Dismiss (on the
    /// Playbooks tab and the Team board).
    pub(super) fn suggestion_cards(&self) -> Column<'_, Msg> {
        let mut col = column![].spacing(8);
        for s in &self.pb.suggestions {
            let mut c = column![
                row![text("↻ Repetitive work").font(BOLD).size(13).color(PURPLE), space().width(Length::Fill), muted(format!("{} times · {} finished", s.times, s.finished)).size(FS_XS)]
                    .align_y(Alignment::Center),
                text(s.line()).size(13.5),
            ]
            .spacing(6);
            let asking = self.pb.learn_ask.as_ref().filter(|a| a.0 == s.key);
            let actions = if let Some(d) = &s.draft {
                row![button(text("Review the draft").size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Review(d.clone())))]
            } else if let Some(w) = &s.learning {
                row![muted("Learning it in a chat…").size(12.5), button(text("Open the chat").size(13)).padding([4, 10]).style(btn("ghost")).on_press(Msg::Select(w.clone()))]
            } else if let Some((_, tokens, usd)) = asking {
                row![
                    muted(format!("One agent turn reads what the finished runs did (about {} tokens of records) and drafts a playbook, scripts and a skill: ≈ ${usd:.2} at API prices.", crate::savings::k_tokens(*tokens))).size(12).width(Length::Fill),
                    button(text("Learn it").size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::LearnGo(s.key.clone()))),
                ]
            } else {
                row![
                    button(text("Learn it").size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Learn(s.key.clone()))),
                    button(text("Dismiss").size(13)).padding([4, 10]).style(btn("ghost")).on_press(Msg::Pb(PbMsg::Dismiss(s.key.clone()))),
                ]
            };
            c = c.push(actions.spacing(6).align_y(Alignment::Center));
            col = col.push(container(c).padding(12).width(Length::Fill).style(panel(PANEL, PURPLE)));
        }
        col
    }

    fn pb_list(&self) -> Element<'_, Msg> {
        let mut col = column![
            self.knowledge_tabs(),
            muted("Playbooks: saved multi-step workflows, run on one repository or on many at once. Each repository becomes a crew job; its steps go to the job's chat one at a time. A step can be a command awak runs itself, and can wait for your OK.").size(13),
        ]
        .spacing(12)
        .max_width(860);
        if !self.pb.suggestions.is_empty() {
            col = col.push(self.suggestion_cards());
        }
        if !self.pb.drafts.is_empty() {
            col = col.push(hr()).push(text("Drafts to review").font(BOLD).size(16));
            for d in self.pb.drafts.iter().rev() {
                let mut c = column![
                    row![text(&d.name).font(MONO).size(14).color(BLUE), space().width(Length::Fill), muted(format!("from {} · {}", d.chat, d.at.with_timezone(&chrono::Local).format("%a %d %b %H:%M"))).size(FS_XS)].align_y(Alignment::Center),
                    text(&d.description).size(13),
                ]
                .spacing(6);
                let mut has = vec![];
                if !d.scripts.is_empty() {
                    has.push(format!("scripts: {}", d.scripts.iter().map(|s| s.0.clone()).collect::<Vec<_>>().join(", ")));
                }
                if d.skill.is_some() {
                    has.push("a skill".into());
                }
                if !d.todo.is_empty() {
                    has.push(format!("{} repositories left to do", d.todo.len()));
                }
                if !has.is_empty() {
                    c = c.push(text(has.join(" · ")).size(12).color(ACCENT));
                }
                c = c.push(row![
                    button(text("Review").size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Review(d.id.clone()))),
                    space().width(Length::Fill),
                    small("Discard", "ghost", Msg::Pb(PbMsg::DiscardDraft(d.id.clone()))),
                ]);
                col = col.push(container(c).padding(12).width(Length::Fill).style(panel(PANEL, ORANGE)));
            }
        }
        if !self.pb.runs.is_empty() {
            col = col.push(hr()).push(text("Runs").font(BOLD).size(16));
            for r in self.pb.runs.iter().rev().take(8) {
                let wait = r.lanes.iter().any(|l| l.state == LaneState::Gate) || r.pilot_waiting();
                col = col.push(
                    button(
                        row![
                            text(&r.playbook.name).font(MONO).size(13.5).color(BLUE),
                            muted(format!("{} repositories · {}", r.lanes.len(), r.created_at.with_timezone(&chrono::Local).format("%d %b %H:%M"))).size(12),
                            space().width(Length::Fill),
                            text(r.summary()).size(12.5).color(if wait { ORANGE } else if r.done() { GREEN } else { BLUE }),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(btn("ghost"))
                    .on_press(Msg::Pb(PbMsg::ShowRun(r.id.clone()))),
                );
            }
        }
        col = col.push(hr()).push(
            row![text("Playbooks").font(BOLD).size(16), space().width(Length::Fill), small("New playbook", "", Msg::Pb(PbMsg::New))].align_y(Alignment::Center),
        );
        for p in &self.pb.list {
            let mut about = format!("{} step{}", p.steps.len(), if p.steps.len() == 1 { "" } else { "s" });
            if !p.params.is_empty() {
                about.push_str(&format!(" · {}", p.params.iter().map(|x| format!("{{{}}}", x.name)).collect::<Vec<_>>().join(" ")));
            }
            if p.steps.iter().any(|s| s.run.is_some()) {
                about.push_str(" · scripted steps");
            }
            if p.steps.iter().any(|s| s.gate) {
                about.push_str(" · waits for your OK");
            }
            if let Some(l) = &p.learned {
                about.push_str(&format!(" · learned from {} repos (${:.2} each by hand)", l.from.len(), l.usd));
            }
            col = col.push(
                container(
                    row![
                        column![text(&p.name).font(MONO).size(14).color(BLUE), text(&p.description).size(12.5), muted(about).size(FS_XS)].spacing(3).width(Length::Fill),
                        small("Edit", "ghost", Msg::Pb(PbMsg::Edit(p.name.clone()))),
                        small("Run…", "primary", Msg::Pb(PbMsg::RunDialog(p.name.clone()))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(panel(PANEL, BORDER)),
            );
        }
        for (name, why) in &self.pb.bad {
            col = col.push(
                row![text(name).font(MONO).size(13).color(RED), muted(crate::app::shorten(&why.replace('\n', "; "), 160)).size(12).width(Length::Fill), small("Edit", "ghost", Msg::Pb(PbMsg::Edit(name.clone())))]
                    .spacing(8)
                    .align_y(Alignment::Center),
            );
        }
        if self.pb.list.is_empty() && self.pb.bad.is_empty() {
            col = col.push(muted("No playbooks yet.").size(13));
        }
        col.into()
    }

    fn pb_editor(&self) -> Element<'_, Msg> {
        let title = match &self.pb.editing {
            Some(n) => format!("Edit {n}"),
            None => "New playbook".to_string(),
        };
        let mut col = column![
            row![small("‹ Playbooks", "ghost", Msg::Pb(PbMsg::List)), text(title).font(BOLD).size(20)].spacing(8).align_y(Alignment::Center),
            muted("Front matter: name, description, param.<name>: <what> | <default>, and optionally model, concurrency, pilot. Then the text the agent gets first, and a \"## \" section per step. At a step's top: @run: <command> (awak runs it in the repository; a step with only a command needs no agent), @gate (waits for your OK), @model: <model>. {repo}, {repo_name} and {scripts} are filled in.").size(12.5),
            text_editor(&self.pb.editor).on_action(|a| Msg::Pb(PbMsg::EditAction(a))).font(MONO).size(13).height(460).style(editor_style),
        ]
        .spacing(10)
        .max_width(860);
        match &self.pb.error {
            Some(e) => col = col.push(text(e).size(12.5).color(RED)),
            None => col = col.push(text("Reads well.").size(12.5).color(GREEN)),
        }
        let mut actions = row![button(text("Save").size(13)).padding([4, 12]).style(btn("primary")).on_press(Msg::Pb(PbMsg::EditSave)), small("Cancel", "ghost", Msg::Pb(PbMsg::List))].spacing(6);
        if let Some(n) = &self.pb.editing {
            actions = actions.push(space().width(Length::Fill)).push(small("Delete…", "danger", Msg::Pb(PbMsg::AskDelete(true))));
            if self.pb.confirm_delete {
                return col
                    .push(actions)
                    .push(
                        row![
                            text(format!("Delete playbook “{n}”? This can't be undone.")).size(13).color(RED).width(Length::Fill),
                            small("Delete", "danger", Msg::Pb(PbMsg::Delete(n.clone()))),
                            small("Keep", "ghost", Msg::Pb(PbMsg::AskDelete(false))),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .into();
            }
        }
        col.push(actions).into()
    }

    fn pb_review(&self) -> Element<'_, Msg> {
        let Some(d) = self.pb.draft.as_ref().and_then(|id| self.pb.drafts.iter().find(|d| &d.id == id)) else {
            return muted("That draft is gone.").into();
        };
        let mut col = column![
            row![small("‹ Playbooks", "ghost", Msg::Pb(PbMsg::List)), text(format!("Review {}", d.name)).font(BOLD).size(20)].spacing(8).align_y(Alignment::Center),
            muted(format!("Drafted by {} from the finished runs. Edit what needs it, then save it as a playbook.", d.chat)).size(12.5),
        ]
        .spacing(10)
        .max_width(860);
        if let Some(l) = &d.learned {
            col = col.push(text(format!("Learned from {} repositories: ${:.2} and {} tokens each, by hand.", l.from.len(), l.usd, crate::savings::k_tokens(l.tokens))).size(13));
        }
        if !d.recommend.is_empty() {
            col = col.push(container(column![text(&d.recommend).size(13).color(GREEN), muted(match &d.model { Some(m) => format!("Model for the rest: {m}"), None => "No model picked yet.".into() }).size(12)].spacing(3)).padding(10).width(Length::Fill).style(panel(PANEL2, GREEN)));
        }
        col = col.push(text("playbook.md").font(BOLD).size(14)).push(text_editor(&self.pb.draft_editor).on_action(|a| Msg::Pb(PbMsg::DraftAction(a))).font(MONO).size(12.5).height(320).style(editor_style));
        if let Some(e) = &self.pb.error {
            col = col.push(text(e).size(12.5).color(RED));
        }
        for (n, t) in &d.scripts {
            col = col.push(text(format!("scripts/{n}")).font(BOLD).size(14)).push(container(text(t).font(MONO).size(12)).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)));
        }
        if let Some(s) = &d.skill {
            col = col.push(text("SKILL.md (also offered on the Skills page)").font(BOLD).size(14)).push(container(text(s).font(MONO).size(12)).padding(10).width(Length::Fill).style(panel(PANEL2, BORDER)));
        }
        let run_label = if d.todo.is_empty() { "Save and run…".to_string() } else { format!("Save and run on the {} left…", d.todo.len()) };
        col.push(
            row![
                button(text(run_label).size(13)).padding([4, 12]).style(btn("primary")).on_press(Msg::Pb(PbMsg::SaveDraft(d.id.clone(), true))),
                button(text("Save").size(13)).padding([4, 12]).style(btn("")).on_press(Msg::Pb(PbMsg::SaveDraft(d.id.clone(), false))),
                space().width(Length::Fill),
                small("Discard", "ghost", Msg::Pb(PbMsg::DiscardDraft(d.id.clone()))),
            ]
            .spacing(6),
        )
        .into()
    }

    fn pb_run_view(&self) -> Element<'_, Msg> {
        let Some(r) = self.pb.run.as_ref().and_then(|id| self.pb.runs.iter().find(|r| &r.id == id)) else {
            return column![small("‹ Playbooks", "ghost", Msg::Pb(PbMsg::List)), muted("That run is gone.")].spacing(10).into();
        };
        let mut col = column![
            row![small("‹ Playbooks", "ghost", Msg::Pb(PbMsg::List)), text(format!("{} · run {}", r.playbook.name, r.id)).font(BOLD).size(20)].spacing(8).align_y(Alignment::Center),
            text(r.summary()).size(13.5),
        ]
        .spacing(10)
        .max_width(1100);
        let params: Vec<String> = r.params.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        let mut about = format!("{} at a time", r.concurrency);
        if let Some(m) = &r.model {
            about.push_str(&format!(" · model {m}"));
        }
        if r.pilot > 0 {
            about.push_str(&format!(" · pilot of {}", r.pilot));
        }
        if !params.is_empty() {
            about.push_str(&format!(" · {}", params.join(", ")));
        }
        col = col.push(muted(about).size(12.5));
        // The costs, against what the work cost by hand when it was learned.
        let costs: Vec<(f64, u64)> = r.lanes.iter().map(|l| playbooks::lane_cost(&self.app, l)).collect();
        let done: Vec<&(f64, u64)> = r.lanes.iter().zip(&costs).filter(|(l, _)| l.state == LaneState::Done).map(|(_, c)| c).collect();
        if !done.is_empty() {
            let avg = done.iter().map(|c| c.0).sum::<f64>() / done.len() as f64;
            let toks = done.iter().map(|c| c.1).sum::<u64>() / done.len() as u64;
            col = col.push(text(format!("Average per repository: {}", playbooks::cost_line(avg, toks, r.playbook.learned.as_ref()))).size(13).color(GREEN));
        }
        let mut actions = row![].spacing(6);
        if r.lanes.iter().any(|l| l.state == LaneState::Gate) {
            actions = actions.push(button(text("OK all waiting").size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Approve(r.id.clone(), None))));
        }
        if r.pilot_waiting() {
            let left = r.lanes.iter().filter(|l| l.state == LaneState::Queued).count();
            actions = actions.push(button(text(format!("Pilot done: run the other {left}")).size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::Pb(PbMsg::GoOn(r.id.clone()))));
        }
        if !r.done() && !r.stopped {
            actions = actions.push(small("Stop the run", "danger", Msg::Pb(PbMsg::StopRun(r.id.clone()))));
        } else {
            actions = actions.push(small("Remove from the list", "ghost", Msg::Pb(PbMsg::Forget(r.id.clone()))));
        }
        col = col.push(actions);
        // The grid: a row per repository, a column per step.
        let cell = |w: f32| Length::Fixed(w);
        let mut head = row![text("Repository").font(BOLD).size(12.5).width(cell(170.0))].spacing(4);
        for (i, s) in r.playbook.steps.iter().enumerate() {
            head = head.push(text(format!("{}. {}{}", i + 1, crate::app::shorten(&s.title, 16), if s.gate { " ⏸" } else { "" })).font(BOLD).size(FS_XS).width(cell(112.0)));
        }
        head = head.push(text("Cost").font(BOLD).size(12.5).width(cell(230.0)));
        let mut grid = column![head, hr()].spacing(6);
        for (l, c) in r.lanes.iter().zip(&costs) {
            let name = std::path::Path::new(&l.repo).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| l.repo.clone());
            let (state, color) = match l.state {
                LaneState::Queued => ("waiting its turn", MUTED),
                LaneState::Running => ("running", BLUE),
                LaneState::Gate => ("waits for your OK", ORANGE),
                LaneState::Done => ("done", GREEN),
                LaneState::Failed => ("failed", RED),
                LaneState::Stopped => ("stopped", MUTED),
            };
            let mut line = row![column![text(name).font(MONO).size(13), text(state).size(FS_XS).color(color)].spacing(1).width(cell(170.0))].spacing(4).align_y(Alignment::Center);
            for (i, s) in l.steps.iter().enumerate() {
                let (mark, color) = match s.state {
                    StepState::Pending if l.state == LaneState::Gate && i == l.step => ("⏸ your OK", ORANGE),
                    StepState::Pending => ("·", MUTED),
                    StepState::Running => ("… working", BLUE),
                    StepState::Done => ("✓ done", GREEN),
                    StepState::Scripted => ("⚙ by script", GREEN),
                    StepState::Failed => ("✗ failed", RED),
                };
                let cost = if s.usd > 0.0 { format!(" ${:.2}", s.usd) } else { String::new() };
                line = line.push(text(format!("{mark}{cost}")).size(12).color(color).width(cell(112.0)));
            }
            let mut end = row![text(if c.1 > 0 { playbooks::cost_line(c.0, c.1, r.playbook.learned.as_ref()) } else { "—".into() }).size(12).width(cell(230.0))].spacing(6).align_y(Alignment::Center);
            if l.state == LaneState::Gate {
                end = end.push(button(text("OK").size(12)).padding([2, 8]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Approve(r.id.clone(), Some(l.repo.clone())))));
            }
            if let Some(w) = l.job.as_ref().and_then(|j| self.jobs.iter().find(|x| &x.id == j)).and_then(|j| j.worker.clone()) {
                end = end.push(button(text("Chat").size(12)).padding([2, 8]).style(btn("ghost")).on_press(Msg::Select(w)));
            }
            grid = grid.push(line.push(end));
        }
        col.push(container(grid).padding(12).style(panel(PANEL, BORDER))).into()
    }

    fn pb_dialog<'a>(&'a self, f: &'a RunForm) -> Element<'a, Msg> {
        let mut col = column![text(format!("Run {}", f.playbook.name)).font(BOLD).size(18), muted(&f.playbook.description).size(12.5)].spacing(10);
        for p in &f.playbook.params {
            let v = f.params.get(&p.name).cloned().unwrap_or_default();
            let name = p.name.clone();
            col = col.push(
                row![
                    text(format!("{{{}}}", p.name)).font(MONO).size(13).width(140),
                    text_input(&p.description, &v).on_input(move |x| Msg::Pb(PbMsg::Param(name.clone(), x))).size(13).style(input_style),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let ticked = f.repos.iter().filter(|x| x.1).count();
        col = col.push(text(format!("Repositories · {ticked} ticked")).font(BOLD).size(14));
        let mut repos = column![].spacing(2);
        for (r, on) in &f.repos {
            let r2 = r.clone();
            repos = repos.push(check_box(*on).label(self.short_path(r)).text_size(12.5).on_toggle(move |b| Msg::Pb(PbMsg::Repo(r2.clone(), b))));
        }
        col = col.push(scrollable(repos).height(Length::Fixed((f.repos.len().max(1) as f32 * 26.0).min(220.0))));
        col = col.push(
            row![
                text_input("~/projects/another-repo", &f.add).on_input(|v| Msg::Pb(PbMsg::RepoAdd(v))).on_submit(Msg::Pb(PbMsg::RepoAddSave)).size(13).style(input_style),
                small("Add", "", Msg::Pb(PbMsg::RepoAddSave)),
            ]
            .spacing(6),
        );
        let mut crews = vec![Choice(String::new(), "The least busy, per job".into())];
        crews.extend(self.crews.iter().filter(|c| c.active()).map(|c| Choice(c.id.clone(), c.name.clone())));
        let crew = crews.iter().find(|c| Some(&c.0) == f.crew.as_ref()).cloned().or_else(|| crews.first().cloned());
        col = col.push(
            row![
                column![muted("Crew member"), picker(crews, crew, |c| Msg::Pb(PbMsg::Crew(c))).text_size(13)].spacing(3),
                column![muted("Model (empty: the crew worker model)"), text_input("", &f.model).on_input(|v| Msg::Pb(PbMsg::Model(v))).size(13).style(input_style)].spacing(3).width(Length::Fill),
                column![muted("At once"), text_input("3", &f.concurrency).on_input(|v| Msg::Pb(PbMsg::Concurrency(v))).size(13).width(70).style(input_style)].spacing(3),
                column![muted("Pilot first"), text_input("0", &f.pilot).on_input(|v| Msg::Pb(PbMsg::Pilot(v))).size(13).width(70).style(input_style)].spacing(3),
            ]
            .spacing(10),
        );
        if let Some(l) = &f.playbook.learned {
            col = col.push(text(format!("By hand it cost ${:.2} per repository; the run view compares.", l.usd)).size(12.5).color(GREEN));
        }
        if let Some(e) = &f.error {
            col = col.push(text(e).size(12.5).color(RED));
        }
        let start = format!("Run on {ticked} repositor{}", if ticked == 1 { "y" } else { "ies" });
        col = col.push(
            row![
                button(text(start).size(13)).padding([5, 12]).style(btn("primary")).on_press(Msg::Pb(PbMsg::Start)),
                space().width(Length::Fill),
                small("Cancel", "ghost", Msg::Pb(PbMsg::List)),
            ]
            .align_y(Alignment::Center),
        );
        container(container(col).padding(18).width(620).style(panel(PANEL, ACCENT)))
            .center(Length::Fill)
            .style(|_| container::Style { background: Some(iced::Color::from_rgba(0.0, 0.0, 0.0, 0.55).into()), ..container::Style::default() })
            .into()
    }
}
