//! Crew mode screens: hiring, a crew member's page (who is working on what,
//! chat, board, report, memory), the team board, and their update logic.

use iced::border::Radius;
use iced::widget::{
    Column, Row, button, column, container, radio, row, scrollable, slider, space, text, text_editor,
    text_input,
};
use iced::{Alignment, Border, Color, Element, Length, Task};

use super::view::{
    BLUE, BOLD, BORDER, FG, FS_XS, GREEN, MONO, MUTED, ORANGE, PANEL, PANEL2, PURPLE, RED, btn, editor_style, input_style, muted,
    check_box, hr, panel, picker, small,
};
use super::{Choice, CrewTab, Gui, HandoverChoice, Msg, Page, PresetChoice, mode_of, modes};
use crate::app::{Status, shorten};
use crate::crew::{self, Column as Col, Crew, Gender, Handover, Job, PRESETS, TRAIT_LABELS};

/// small() with a label made on the spot.
fn small_owned<'a>(label: String, kind: &'static str, msg: Msg) -> button::Button<'a, Msg> {
    button(text(label).size(13)).padding([4, 10]).style(btn(kind)).on_press(msg)
}

/// The crew member's portrait (see avatar.rs), round.
pub fn avatar<'a>(name: &str, gender: Gender, look: u32, size: f32) -> Element<'a, Msg> {
    let handle = iced::widget::svg::Handle::from_memory(crate::avatar::svg(name, gender, look).into_bytes());
    iced::widget::svg(handle).width(size).height(size).into()
}

/// A crew member's portrait.
pub fn crew_avatar<'a>(c: &Crew, size: f32) -> Element<'a, Msg> {
    avatar(&c.name, c.gender, c.look, size)
}

impl Gui {
    pub fn crew_jobs(&self, crew: &str) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(move |j| j.crew == crew)
    }

    fn crew(&self) -> Option<&Crew> {
        let id = self.crew_sel.as_ref()?;
        self.crews.iter().find(|c| &c.id == id)
    }

    fn crew_name(&self, id: &str) -> &str {
        self.crews.iter().find(|c| c.id == id).map(|c| c.name.as_str()).unwrap_or("?")
    }

    /// Jobs running right now, oldest first.
    fn running<'a>(&'a self, crew: &'a str) -> Vec<&'a Job> {
        let mut v: Vec<&Job> = self.crew_jobs(crew).filter(|j| j.column == Col::Doing).collect();
        v.sort_by_key(|j| j.started_at);
        v
    }

    /// Fills in the latest snippet of every running sub-agent not seen yet.
    pub fn load_snippets(&mut self) {
        let workers: Vec<String> =
            self.jobs.iter().filter(|j| j.column == Col::Doing).filter_map(|j| j.worker.clone()).collect();
        for w in workers {
            if !self.snippets.contains_key(&w) {
                let mut steps: Vec<String> = self.app.events(&w, 60).iter().filter_map(super::log::snippet).collect();
                steps.dedup();
                let n = steps.len();
                if n > 3 {
                    steps.drain(..n - 3);
                }
                if let Some(s) = steps.last().cloned() {
                    self.snippets.insert(w.clone(), s);
                }
                self.steps.insert(w, steps);
            }
        }
    }

    /// "◐ working · 1m 20s" for a running job: shows it is alive.
    fn alive(&self, j: &Job) -> String {
        const SPIN: [&str; 4] = ["◐", "◓", "◑", "◒"];
        let secs = j.started_at.map(|t| (chrono::Utc::now() - t).num_seconds().max(0)).unwrap_or(0);
        let took = if secs < 60 { format!("{secs}s") } else if secs < 3600 { format!("{}m {}s", secs / 60, secs % 60) } else { format!("{}h {}m", secs / 3600, secs / 60 % 60) };
        format!("{} running · {took}", SPIN[(self.frame % 4) as usize])
    }

    /// The last few steps of a running job's sub-agent, oldest first.
    /// A running job's last steps: always STEP_LINES lines of one line each
    /// (cut, never wrapped), so the card keeps its height and the buttons
    /// under it stay where they are.
    fn steps_view<'a>(&'a self, j: &Job) -> Column<'a, Msg> {
        const STEP_LINES: usize = 3;
        let mut col = Column::new().spacing(2);
        let steps = j.worker.as_ref().and_then(|w| self.steps.get(w)).cloned().unwrap_or_default();
        let steps = &steps[steps.len().saturating_sub(STEP_LINES)..];
        let n = steps.len();
        for i in 0..STEP_LINES {
            let line = match steps.get(i) {
                Some(s) => {
                    let last = i + 1 == n;
                    // As much as a card's width shows (monospace, about 7px a
                    // character): cut with "…", whole on hover.
                    let one = s.replace('\n', " ");
                    let shown = shorten(&one, 34);
                    let t = text(format!("{} {}", if last { "›" } else { "·" }, shown)).color(if last { FG } else { MUTED });
                    if shown != one {
                        col = col.push(super::view::tip(
                            container(t.size(FS_XS).font(MONO).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true),
                            shorten(&one, 400),
                        ));
                        continue;
                    }
                    t
                }
                None => text(" "),
            };
            col = col.push(container(line.size(FS_XS).font(MONO).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true));
        }
        col
    }

    /// One line about what a crew member is doing.
    pub fn crew_status(&self, c: &Crew) -> (String, Color) {
        if !c.active() {
            return ("let go".into(), MUTED);
        }
        let jobs: Vec<&Job> = self.crew_jobs(&c.id).collect();
        let n = |col| jobs.iter().filter(|j| j.column == col).count();
        // One of theirs waits for you: a question, or a permission.
        let waiting: Vec<&crate::app::Workspace> = jobs
            .iter()
            .filter(|j| j.column == Col::Doing)
            .filter_map(|j| j.worker.as_ref())
            .chain(std::iter::once(&c.desk))
            .filter_map(|w| self.workspaces.iter().find(|x| &x.id == w && x.status == Status::Waiting))
            .collect();
        if !waiting.is_empty() {
            let question = waiting.iter().any(|w| w.pending.first().is_some_and(|p| p["tool_name"] == "AskUserQuestion"));
            return (if question { "has a question" } else { "needs your permission" }.into(), ORANGE);
        }
        // Their chat could not go on (the usage limit, an error).
        if let Some(p) = self.workspaces.iter().find(|x| x.id == c.desk).filter(|x| !matches!(x.status, Status::Working | Status::Waiting)).and_then(|x| x.problem.clone())
            && n(Col::Doing) == 0 {
                return (p, RED);
            }
        let (doing, backlog) = (n(Col::Doing), n(Col::Backlog));
        let mut parts = vec![];
        if doing > 0 {
            parts.push(format!("{doing} doing"));
        }
        if backlog > 0 {
            parts.push(format!("{backlog} in backlog"));
        }
        if parts.is_empty() {
            ("available".into(), GREEN)
        } else {
            (parts.join(" · "), BLUE)
        }
    }

    pub fn open_crew(&mut self, id: String, tab: CrewTab) -> Task<Msg> {
        let Some(c) = self.crews.iter().find(|c| c.id == id).cloned() else { return Task::none() };
        let task = self.select(c.desk.clone());
        self.page = Page::Crew;
        self.crew_sel = Some(id);
        self.crew_tab = tab;
        self.confirm_fire = false;
        self.load_snippets();
        if tab == CrewTab::Memory {
            self.load_memory(c.id.clone());
        }
        task
    }

    fn load_memory(&mut self, crew: String) {
        let text = crew::memory_view(&self.app, &crew);
        self.memory = Some((crew, text));
    }

    fn handover_choices(&self, leaving: &str) -> Vec<HandoverChoice> {
        let mut v: Vec<HandoverChoice> = self
            .crews
            .iter()
            .filter(|c| c.active() && c.id != leaving)
            .map(|c| HandoverChoice(Some(c.id.clone()), format!("Hand them over to {}", c.name)))
            .collect();
        v.push(HandoverChoice(None, "Stop them".into()));
        v
    }

    pub fn crew_update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::ShowHire => {
                self.open_form(false);
                self.page = Page::Hire;
                self.crew_sel = None;
                self.hire.error = None;
                if self.hire.name.is_empty() {
                    let taken: Vec<String> = self.crews.iter().filter(|c| c.active()).map(|c| c.name.clone()).collect();
                    self.hire.name = crew::random_name(self.hire.gender, &taken);
                }
            }
            Msg::HireBrief(a) => self.hire.brief.perform(a),
            Msg::SuggestCharacter => {
                let brief = self.hire.brief.text();
                if brief.trim().is_empty() {
                    return Task::done(Msg::Toast("Describe what you need this crew member for first.".into()));
                }
                self.hire.suggesting = true;
                let app = self.app.clone();
                return Task::perform(async move { crew::suggest(&app, &brief).await }, Msg::Suggested);
            }
            Msg::Suggested(s) => {
                self.hire.suggesting = false;
                self.hire.traits = s.traits;
                self.hire.preset = s.preset;
                self.hire.why = s.why;
                self.hire.mode = None;
                if let Some(g) = s.gender {
                    self.hire.gender = g;
                }
                if let Some(n) = s.name.filter(|n| !n.trim().is_empty()) {
                    self.hire.name = n.trim().to_string();
                }
            }
            Msg::HireName(s) => self.hire.name = s,
            Msg::HireRandomName => {
                let taken: Vec<String> = self.crews.iter().filter(|c| c.active()).map(|c| c.name.clone()).collect();
                self.hire.name = crew::random_name(self.hire.gender, &taken);
            }
            Msg::HireGender(g) => self.hire.gender = g,
            Msg::HireLook => self.hire.look = self.hire.look.wrapping_add(1),
            Msg::DoneRange(r) => self.done_range = r,
            Msg::CrewFolderEdit => self.crew_folder = self.crew().map(|c| c.cwd.clone()),
            Msg::CharEdit(open) => self.char_edit = open.then(Default::default),
            Msg::CharAsk(s) => {
                if let Some(e) = self.char_edit.as_mut() {
                    e.ask = s;
                }
            }
            Msg::CharSuggest => {
                let (Some(c), Some(e)) = (self.crew().cloned(), self.char_edit.as_mut()) else { return Task::none() };
                if e.ask.trim().is_empty() || e.busy {
                    return Task::none();
                }
                e.busy = true;
                let (app, ask) = (self.app.clone(), e.ask.clone());
                return Task::perform(
                    async move { crew::suggest_character(&app, &c.id, &ask).await.map_err(|e| e.to_string()) },
                    Msg::CharSuggested,
                );
            }
            Msg::CharSuggested(r) => {
                if let Some(e) = self.char_edit.as_mut() {
                    e.busy = false;
                    match r {
                        Ok(p) => e.proposal = Some(p),
                        Err(err) => return Task::done(Msg::Toast(format!("No suggestion: {err}"))),
                    }
                }
            }
            Msg::CharApply => {
                let (Some(c), Some(p)) = (self.crew().cloned(), self.char_edit.as_ref().and_then(|e| e.proposal.clone())) else { return Task::none() };
                match crew::set_character(&self.app, &c.id, &p) {
                    Ok(_) => {
                        self.char_edit = None;
                        return Task::done(Msg::Toast(format!("{}'s character changed", c.name)));
                    }
                    Err(e) => return Task::done(Msg::Toast(e.to_string())),
                }
            }
            Msg::CrewFolderInput(v) => self.crew_folder = Some(v),
            Msg::CrewFolderCancel => self.crew_folder = None,
            Msg::CrewFolderSave => {
                let (Some(id), Some(dir)) = (self.crew_sel.clone(), self.crew_folder.clone()) else { return Task::none() };
                match crew::set_folder(&self.app, &id, &dir) {
                    Ok(c) => {
                        self.crew_folder = None;
                        self.crews = self.app.crews.lock().unwrap().clone();
                        return Task::done(Msg::Toast(format!("{} now works in {}", c.name, self.short_path(&c.cwd))));
                    }
                    Err(e) => return Task::done(Msg::Toast(e.to_string())),
                }
            }
            Msg::NewLook(id) => {
                if let Err(e) = crew::new_look(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::HirePreset(p) => {
                if let Some(pr) = PRESETS.iter().find(|x| x.name == p.0) {
                    self.hire.traits = pr.traits;
                }
                self.hire.preset = p.0;
                self.hire.why.clear();
            }
            Msg::HireTrait(i, v) => {
                self.hire.traits.set(i, v);
                let matches =
                    PRESETS.iter().find(|x| x.name == self.hire.preset).is_some_and(|x| x.traits == self.hire.traits);
                if !matches {
                    self.hire.preset = "Custom".into();
                }
            }
            Msg::HireModel(s) => self.hire.model = s,
            Msg::HireMode(m) => self.hire.mode = Some(m),
            Msg::Hire => {
                self.hire.busy = true;
                self.hire.error = None;
                let h = crew::Hire {
                    brief: self.hire.brief.text(),
                    name: self.hire.name.clone(),
                    gender: self.hire.gender,
                    preset: self.hire.preset.clone(),
                    traits: self.hire.traits,
                    cwd: self.new.cwd.clone(),
                    model: Some(self.hire.model.clone()).filter(|m| !m.trim().is_empty()),
                    permission_mode: self.hire.mode.map(|m| m.0.to_string()),
                    account: Some(self.hire.account.clone()).filter(|a| !a.is_empty()),
                    look: self.hire.look,
                };
                let app = self.app.clone();
                return Task::perform(
                    async move { crew::hire(&app, h).await.map(|c| c.id).map_err(|e| e.to_string()) },
                    Msg::Hired,
                );
            }
            Msg::Hired(r) => {
                self.hire.busy = false;
                match r {
                    Ok(id) => {
                        self.hire.name.clear();
                        self.hire.mode = None;
                        self.hire.why.clear();
                        self.hire.brief = text_editor::Content::new();
                        self.crews = self.app.crews.lock().unwrap().clone();
                        self.workspaces = self.app.list();
                        return self.open_crew(id, CrewTab::Chat);
                    }
                    Err(e) => self.hire.error = Some(e),
                }
            }
            Msg::OpenCrewBoard(id) => return self.open_crew(id, CrewTab::Board),
            Msg::OpenCrew(id) => {
                // From a job's chat, go back to the board.
                let from_job = self.current().is_some_and(|w| w.job.is_some());
                let tab = if from_job {
                    CrewTab::Board
                } else if self.crew_sel.as_ref() == Some(&id) {
                    self.crew_tab
                } else {
                    CrewTab::Chat
                };
                return self.open_crew(id, tab);
            }
            Msg::CrewTab(t) => {
                self.crew_tab = t;
                if t == CrewTab::Memory
                    && let Some(id) = self.crew_sel.clone() {
                        self.load_memory(id);
                    }
                if t == CrewTab::Chat {
                    self.follow = true;
                    return iced::widget::operation::snap_to_end(super::view::LOG_ID);
                }
            }
            Msg::JobTitle(s) => {
                self.job_title = s;
                self.refresh_sugg(super::SuggFor::JobTitle);
            }
            Msg::JobEffort(c) => self.job_effort = c.0,
            Msg::JobAccount(c) => self.job_account = Some(c.0).filter(|a| !a.is_empty()),
            Msg::CrewAccount(a) => {
                if let Some(c) = self.crew().cloned()
                    && let Err(e) = crew::set_account(&self.app, &c.id, Some(a.0)) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
            }
            Msg::JobPrompt(a) => {
                self.job_prompt.perform(a);
                self.refresh_sugg(super::SuggFor::JobPrompt);
            }
            Msg::JobPin(on) => self.job_pin = on,
            Msg::JobWorktree(on) => self.job_worktree = Some(on),
            Msg::CrewWorktree(choice) => {
                let on = match choice.0.as_str() {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                };
                if let Some(c) = self.crew().cloned()
                    && let Err(e) = crew::set_worktree(&self.app, &c.id, on) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
            }
            Msg::RemoveTree(id, step) => {
                let dirty = self.jobs.iter().find(|j| j.id == id).and_then(|j| j.tree.as_ref()).is_some_and(|t| t.dirty > 0);
                // Asked first; over uncommitted changes, asked again.
                if step == 1 || (step == 2 && dirty) {
                    self.tree_confirm = Some((id, step));
                    return Task::none();
                }
                self.tree_confirm = None;
                let (app, force) = (self.app.clone(), step >= 3);
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || crew::remove_tree(&app, &id, force).map(|_| ()).map_err(|e| e.to_string()))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Msg::TreeRemoved,
                );
            }
            Msg::RemoveTreeCancel => self.tree_confirm = None,
            Msg::TreeRemoved(r) => {
                return Task::done(Msg::Toast(match r {
                    Ok(()) => "Worktree removed".into(),
                    Err(e) => format!("Worktree not removed: {e}"),
                }));
            }
            Msg::JobBudget(v) => self.job_budget = v,
            Msg::CrewBudgetEdit => {
                let c = self.crew().cloned();
                self.crew_budget = match (&self.crew_budget, c) {
                    (None, Some(c)) => Some((crate::budget::input(c.job_budget), crate::budget::input(c.day_budget))),
                    _ => None,
                };
            }
            Msg::CrewBudgetJob(v) => {
                if let Some(b) = &mut self.crew_budget {
                    b.0 = v;
                }
            }
            Msg::CrewBudgetDay(v) => {
                if let Some(b) = &mut self.crew_budget {
                    b.1 = v;
                }
            }
            Msg::CrewBudgetCancel => self.crew_budget = None,
            Msg::CrewBudgetSave => {
                let (Some(id), Some((job, day))) = (self.crew_sel.clone(), self.crew_budget.clone()) else { return Task::none() };
                let rate = crate::budget::rate(&self.app);
                let parsed = crate::budget::parse(&job, rate).and_then(|j| Ok((j, crate::budget::parse(&day, rate)?)));
                match parsed.map_err(anyhow::Error::msg).and_then(|(j, d)| crew::set_budgets(&self.app, &id, j, d)) {
                    Ok(c) => {
                        self.crew_budget = None;
                        self.crews = self.app.crews.lock().unwrap().clone();
                        let said = match (c.job_budget, c.day_budget) {
                            (None, None) => format!("{} has no budget now", c.name),
                            (j, d) => format!("{}'s budget: {}", c.name, [j.map(|j| format!("{} per job", crate::budget::usd(j))), d.map(|d| format!("{} a day", crate::budget::usd(d)))].into_iter().flatten().collect::<Vec<_>>().join(", ")),
                        };
                        return Task::done(Msg::Toast(said));
                    }
                    Err(e) => return Task::done(Msg::Toast(e.to_string())),
                }
            }
            Msg::JobJira(on) => self.job_jira = on,
            Msg::JobJiraProject(p) => self.job_jira_project = p.trim().to_uppercase(),
            Msg::JobJiraDefault => {
                let mut s = self.app.settings();
                s.jira_project = self.job_jira_project.clone();
                self.app.save_settings(s.clone());
                self.settings.jira_project = s.jira_project.clone();
                return Task::done(Msg::Toast(format!("{} is the default Jira project now", s.jira_project)));
            }
            Msg::JobDialog(open) => {
                self.job_dialog = open;
                if open {
                    return iced::widget::operation::focus(super::view::JOB_PROMPT_ID);
                }
            }
            Msg::AddJob => {
                // Enter in the title with suggestions open picks one.
                if !self.sugg.is_empty() && self.sugg_for == super::SuggFor::JobTitle {
                    return self.update(Msg::SuggPick(usize::MAX));
                }
                let Some(c) = self.crew().cloned() else { return Task::none() };
                if self.job_jira && self.job_jira_project.trim().is_empty() {
                    return Task::done(Msg::Toast("Name the Jira project for the job's ticket (its key, e.g. PROJ)".into()));
                }
                let budget = match crate::budget::parse(&self.job_budget, crate::budget::rate(&self.app)) {
                    Ok(b) => b,
                    Err(e) => return Task::done(Msg::Toast(e)),
                };
                match crew::add_job_with(&self.app, &c.id, &self.job_title, &self.job_prompt.text(), crew::JobExtra { account: self.job_account.clone(), jira: Some(if self.job_jira { self.job_jira_project.clone() } else { String::new() }), budget, worktree: self.job_worktree, effort: Some(self.job_effort.clone()), ..Default::default() }) {
                    Ok(j) => {
                        self.job_budget.clear();
                        if self.job_pin {
                            let _ = crew::set_pinned(&self.app, &j.id, true);
                        }
                        self.job_worktree = None;
                        self.job_effort.clear();
                        self.job_title.clear();
                        self.job_prompt = text_editor::Content::new();
                        self.job_dialog = false;
                    }
                    Err(e) => return Task::done(Msg::Toast(e.to_string())),
                }
            }
            Msg::Feedback(id, s) => {
                self.feedback.insert(id, s);
            }
            Msg::SendBack(id) => {
                let fb = self.feedback.remove(&id).unwrap_or_default();
                let app = self.app.clone();
                return Task::perform(
                    async move { crew::send_back(&app, &id, &fb).await.map_err(|e| e.to_string()) },
                    Msg::Done,
                );
            }
            Msg::DeleteJob(id) => {
                self.stop_confirm = None;
                crew::delete_job(&self.app, &id);
            }
            Msg::AskStopJob(id) => self.stop_confirm = id,
            Msg::OpenJob(ws) => return self.select(ws),
            Msg::AskReport => {
                let Some(c) = self.crew().cloned() else { return Task::none() };
                self.crew_tab = CrewTab::Chat;
                let app = self.app.clone();
                let prompt = "Write a short report of your work: what is done, what is in progress, and what is next. \
Include the results of finished jobs. Use `awak job list` for your board."
                    .to_string();
                return Task::perform(
                    async move {
                        crate::ops::deliver(&app, &c.desk, &prompt, None).await.map(|_| ()).map_err(|e| e.to_string())
                    },
                    Msg::Done,
                );
            }
            Msg::AskFire => {
                self.confirm_fire = true;
                let leaving = self.crew_sel.clone().unwrap_or_default();
                self.handover = self.handover_choices(&leaving).first().and_then(|c| c.0.clone());
            }
            Msg::CancelFire => self.confirm_fire = false,
            Msg::Handover(c) => self.handover = c.0,
            Msg::LetGo => {
                let Some(id) = self.crew_sel.clone() else { return Task::none() };
                let h = match self.handover.clone() {
                    Some(t) => Handover::To(t),
                    None => Handover::Stop,
                };
                self.confirm_fire = false;
                if let Err(e) = crew::let_go(&self.app, &id, h) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
                self.crews = self.app.crews.lock().unwrap().clone();
                self.jobs = self.app.jobs.lock().unwrap().clone();
                self.crew_tab = CrewTab::Report;
            }
            Msg::ShowTeam => {
                self.page = Page::Team;
                self.crew_sel = None;
                self.load_snippets();
            }
            Msg::TeamFilter(f) => self.team_filter = f,
            Msg::ToggleArchived => self.show_archived = !self.show_archived,
            Msg::ShowMemory(id) => self.load_memory(id),
            _ => {}
        }
        Task::none()
    }

    // ---------- hiring ----------

    pub fn hire_view(&self) -> Element<'_, Msg> {
        let f = &self.hire;
        let label = |s: &'static str| muted(s).size(13);
        let presets: Vec<PresetChoice> =
            PRESETS.iter().map(|p| PresetChoice(p.name.to_string())).chain([PresetChoice("Custom".into())]).collect();
        let blurb = if !f.why.is_empty() {
            f.why.as_str()
        } else {
            PRESETS.iter().find(|p| p.name == f.preset).map(|p| p.blurb).unwrap_or("Your own mix.")
        };
        let mut sliders = Column::new().spacing(10);
        for (i, (name, low, high)) in TRAIT_LABELS.iter().enumerate() {
            let v = f.traits.get(i);
            sliders = sliders.push(
                column![
                    row![text(*name).size(14), space().width(Length::Fill), muted(format!("{v}/10")).size(12.5)],
                    slider(0..=10u8, v, move |x| Msg::HireTrait(i, x)).step(1u8),
                    row![muted(*low).size(FS_XS), space().width(Length::Fill), muted(*high).size(FS_XS)],
                ]
                .spacing(3),
            );
        }
        let genders = Gender::ALL.iter().fold(row![].spacing(18), |r, g| {
            r.push(radio(g.label(), *g, Some(f.gender), Msg::HireGender).size(16).text_size(14))
        });
        let mode = f.mode.unwrap_or_else(|| mode_of(&self.app.settings().permission_mode));
        let mut dirs = row![].spacing(6);
        if let Some(p) = &self.new.parent {
            dirs = dirs.push(small("‹ ..", "", Msg::Browse(p.clone())));
        }
        for d in &self.new.dirs {
            dirs = dirs.push(small(d, "", Msg::Browse(format!("{}/{d}", self.new.cwd))));
        }
        let mut pick =
            button(text(if f.suggesting { "Thinking…" } else { "Suggest a personality" }).size(13)).padding([5, 12]).style(btn(""));
        if !f.suggesting {
            pick = pick.on_press(Msg::SuggestCharacter);
        }
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text("Hire a crew member").font(BOLD).size(20)]
                .spacing(8)
                .align_y(Alignment::Center),
            muted("A crew member is someone you talk to and hand work to. They put each job on their board and run it in the background, so they stay available.").size(13),
            label("What do you need them for? (optional)"),
            text_editor(&f.brief)
                .placeholder("e.g. Someone careful who reviews our payment code for security issues before we merge.")
                .on_action(Msg::HireBrief)
                .height(84)
                .padding(8)
                .style(editor_style),
            row![
                pick,
                muted("Claude picks a personality from your description; you can still adjust it below. The description also becomes their role.").size(12),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            hr(),
            row![
                column![avatar(&f.name, f.gender, f.look, 72.0), small("New look", "ghost", Msg::HireLook)].spacing(4).align_x(Alignment::Center),
                column![
                    label("Name"),
                    row![
                        text_input("name", &f.name).on_input(Msg::HireName).size(15).style(input_style),
                        small("Another name", "", Msg::HireRandomName),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(14)
            .align_y(Alignment::End),
            column![label("Gender"), genders].spacing(6),
            row![
                column![label("Personality"), picker(presets, Some(PresetChoice(f.preset.clone())), Msg::HirePreset).text_size(14)].spacing(4),
                container(muted(blurb).size(13)).padding([0, 8]).width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::End),
            container(column![
                muted("How they talk to you. Everyone works to the same standard: thorough, verified, the best solution they can find.").size(12.5),
                sliders,
            ].spacing(12)).padding(14).style(panel(PANEL, BORDER)),
            hr(),
            label("Folder"),
            text_input("folder", &self.new.cwd).on_input(Msg::NewCwd).size(14).style(input_style),
            container(scrollable(dirs.wrap()).height(110)).padding(6).style(panel(PANEL, BORDER)),
            row![
                column![label("Model"), text_input("default (opus, sonnet, haiku…)", &f.model).on_input(Msg::HireModel).size(14).style(input_style)].spacing(4).width(Length::Fill),
                column![label("Permissions"), picker(modes(), Some(mode), Msg::HireMode).text_size(14)].spacing(4).width(Length::Fill),
            ]
            .spacing(12),
        ]
        .spacing(12)
        .max_width(720);
        if let Some(p) = self.account_picker(&f.account, true, Msg::HireAccount) {
            col = col.push(p);
        }
        if let Some(e) = &f.error {
            col = col.push(text(e).color(RED).size(13));
        }
        let mut hire =
            button(text(if f.busy { "Hiring…" } else { "Hire" }).font(BOLD)).padding([8, 18]).style(btn("primary"));
        if !f.busy && !f.name.trim().is_empty() && !self.new.cwd.is_empty() {
            hire = hire.on_press(Msg::Hire);
        }
        col = col.push(hire);
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    // ---------- crew page ----------

    pub fn crew_view(&self) -> Element<'_, Msg> {
        let Some(c) = self.crew() else { return self.empty_view() };
        let (status, scolor) = self.crew_status(c);
        // Two rows: who they are (never squeezed), then what can be changed.
        let header = row![
            if c.active() {
                Element::from(column![crew_avatar(c, 56.0), small("New look", "ghost", Msg::NewLook(c.id.clone()))].spacing(2).align_x(Alignment::Center))
            } else {
                crew_avatar(c, 56.0)
            },
            column![
                row![
                    text(&c.name).font(BOLD).size(17).wrapping(iced::widget::text::Wrapping::None),
                    muted(c.gender.pronouns()).size(12).wrapping(iced::widget::text::Wrapping::None),
                    text(status).size(12.5).color(scolor).wrapping(iced::widget::text::Wrapping::None)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                muted(format!("{} · {}", c.preset, self.short_path(&c.cwd))).size(12.5),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let mut actions = Row::new().spacing(8).align_y(Alignment::Center);
        if c.active() && !self.confirm_fire && self.app.accounts().len() > 1 {
            // Their account: Auto starts each job on the one with the most
            // room left, so running out of plan on one does not stop them.
            let mut choices = self.account_choices(true);
            choices[0].1 = format!("Settings ({})", self.account_name(Some(self.app.settings().account.as_str())));
            let current = c.account.clone().unwrap_or_default();
            let sel = choices.iter().find(|x| x.0 == current).cloned();
            actions = actions.push(iced::widget::tooltip(
                picker(choices, sel, Msg::CrewAccount).placeholder("Account").text_size(13).padding([4, 8]).width(220),
                container(text(format!("The account new jobs start on (a job can pick another). Auto: {}.", if self.app.settings().accounts_in_order { "the first in your order with plan left" } else { "the one with the most room left" })).size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        if c.active() && !self.confirm_fire {
            // A worktree per job: theirs, or the setting.
            let on = self.app.settings().job_worktrees;
            let choices = vec![
                Choice(String::new(), format!("Worktrees: Settings ({})", if on { "on" } else { "off" })),
                Choice("on".into(), "A worktree per job".into()),
                Choice("off".into(), "Jobs in the folder itself".into()),
            ];
            let current = match c.worktree {
                None => "",
                Some(true) => "on",
                Some(false) => "off",
            };
            let sel = choices.iter().find(|x| x.0 == current).cloned();
            actions = actions.push(iced::widget::tooltip(
                picker(choices, sel, Msg::CrewWorktree).placeholder("Worktrees").text_size(13).padding([4, 8]).width(220),
                container(text(format!("In a git repository, each of {}'s jobs runs on its own branch in its own git worktree, so jobs at once never step on each other.", c.name)).size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        if c.active() && !self.confirm_fire {
            actions = actions
                .push(small("Character…", "ghost", Msg::CharEdit(self.char_edit.is_none())))
                .push(small("Folder…", "ghost", Msg::CrewFolderEdit))
                .push(small("Budget…", "ghost", Msg::CrewBudgetEdit))
                .push(space().width(12))
                .push(small("Let go…", "danger", Msg::AskFire));
        }
        let mut top = column![header].spacing(10);
        if c.active() && !self.confirm_fire {
            top = top.push(actions.wrap());
        }
        if let Some(dir) = &self.crew_folder {
            top = top.push(
                column![
                    row![
                        text_input("~/projects/my-app", dir).on_input(Msg::CrewFolderInput).on_submit(Msg::CrewFolderSave).size(14).style(input_style),
                        small("Save", "primary", Msg::CrewFolderSave),
                        small("Cancel", "ghost", Msg::CrewFolderCancel),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    muted(format!("Where {} and their jobs work, and what their search covers. Their chat starts a new conversation there; their memory stays.", c.name)).size(12),
                ]
                .spacing(4),
            );
        }
        if let Some((job, day)) = &self.crew_budget {
            let rate = crate::budget::rate(&self.app);
            let said = |t: &str| match crate::budget::parse(t, rate) {
                Ok(Some(b)) => crate::budget::show(b, rate),
                Ok(None) => "none".into(),
                Err(_) => "say $5, or 2M tokens".into(),
            };
            top = top.push(
                column![
                    row![
                        muted("Per job").size(13),
                        text_input("none", job).on_input(Msg::CrewBudgetJob).on_submit(Msg::CrewBudgetSave).size(14).width(110).style(input_style),
                        muted(said(job)).size(12),
                        space().width(12),
                        muted("Per day").size(13),
                        text_input("none", day).on_input(Msg::CrewBudgetDay).on_submit(Msg::CrewBudgetSave).size(14).width(110).style(input_style),
                        muted(said(day)).size(12),
                        space().width(Length::Fill),
                        small("Save", "primary", Msg::CrewBudgetSave),
                        small("Cancel", "ghost", Msg::CrewBudgetCancel),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    muted(format!("At API prices ($5) or in tokens (2M). Per job: for each of {}'s jobs without a budget of its own. Per day: all of their work today (their chat and jobs). Reached, the work pauses instead of going over.", c.name)).size(12),
                ]
                .spacing(4),
            );
        } else if c.job_budget.is_some() || c.day_budget.is_some() {
            let today = crate::usage_db::today();
            let mut parts = vec![];
            if let Some(j) = c.job_budget {
                parts.push(format!("{} per job", crate::budget::usd(j)));
            }
            if let Some(d) = crate::budget::crew_day_limit(&self.app, c, &today) {
                let used = crate::budget::day_used(&self.app, &today).1.get(&c.id).copied().unwrap_or(0.0);
                parts.push(format!("{} of {} today", crate::budget::usd(used), crate::budget::usd(d)));
            }
            top = top.push(muted(format!("Budget: {}", parts.join(" · "))).size(12.5));
        }
        if let Some(e) = &self.char_edit {
            top = top.push(self.char_edit_view(c, e));
        }
        if !c.brief.is_empty() {
            top = top.push(muted(format!("Role: {}", c.brief)).size(12.5));
        }
        // How they talk (the web app's About tab shows the same).
        let talk: Vec<String> = TRAIT_LABELS
            .iter()
            .enumerate()
            .map(|(i, (_, low, high))| {
                let v = c.traits.get(i);
                if v <= 3 { low.to_string() } else if v >= 7 { high.to_string() } else { String::new() }
            })
            .filter(|s| !s.is_empty())
            .collect();
        if !talk.is_empty() {
            top = top.push(muted(format!("Talks: {}", talk.join(" · "))).size(12.5));
        }
        if let Some(at) = c.archived_at {
            top = top.push(
                container(
                    muted(format!(
                        "Let go on {}. Their past jobs, chats and memory are kept here, read-only.",
                        at.with_timezone(&chrono::Local).format("%a %d %b %H:%M")
                    ))
                    .size(12.5),
                )
                .padding([6, 10])
                .style(panel(PANEL2, BORDER)),
            );
        }
        if self.confirm_fire && c.active() {
            top = top.push(self.let_go_panel(c));
        }
        // On the Chat tab, one line per running job, so the chat keeps its room.
        if let Some(w) = self.working_now(c, self.crew_tab == CrewTab::Chat) {
            top = top.push(w);
        }
        let tab = |t: CrewTab, label: String| {
            let active = self.crew_tab == t;
            button(text(label).size(13.5).font(if active { BOLD } else { iced::Font::DEFAULT }))
                .padding([6, 14])
                .style(btn(if active { "" } else { "ghost" }))
                .on_press(Msg::CrewTab(t))
        };
        top = top.push(
            row![
                tab(CrewTab::Chat, "Chat".into()),
                tab(CrewTab::Board, format!("Board ({})", self.crew_jobs(&c.id).filter(|j| j.column != Col::Done).count())),
                tab(CrewTab::Report, "Report".into()),
                tab(CrewTab::Memory, "Memory".into()),
            ]
            .spacing(4),
        );
        let top = container(top).padding([10, 14]).width(Length::Fill).style(|_| container::Style {
            background: Some(PANEL.into()),
            border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
            ..container::Style::default()
        });
        let body: Element<Msg> = match self.crew_tab {
            CrewTab::Chat => match self.workspaces.iter().find(|w| w.id == c.desk) {
                Some(w) => self.under_toasts(self.chat_body(w, c.active())),
                None => self.under_toasts(self.empty_view()),
            },
            CrewTab::Board => {
                let jobs: Vec<&Job> = self.crew_jobs(&c.id).collect();
                let mut col = column![];
                if c.active() {
                    col = col.push(self.add_job_box(c));
                } else {
                    col = col.push(space().height(12));
                }
                col.push(self.columns(jobs, false, c.active())).into()
            }
            CrewTab::Report => self.report_view(c),
            CrewTab::Memory => self.memory_view(c),
        };
        column![top, body].into()
    }

    fn let_go_panel<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let open: Vec<&Job> = self.crew_jobs(&c.id).filter(|j| j.column != Col::Done).collect();
        let n = |col| open.iter().filter(|j| j.column == col).count();
        let mut col = column![text(format!("Let {} go", c.name)).font(BOLD).size(15)].spacing(8);
        if open.is_empty() {
            col = col.push(muted("No unfinished jobs. Their past jobs, chats and memory stay, read-only.").size(13));
        } else {
            col = col.push(
                muted(format!(
                    "Unfinished: {} in backlog, {} doing. Running jobs are stopped either way.",
                    n(Col::Backlog),
                    n(Col::Doing)
                ))
                .size(13),
            );
            let choices = self.handover_choices(&c.id);
            let sel = choices.iter().find(|x| x.0 == self.handover).cloned();
            col = col.push(picker(choices, sel, Msg::Handover).text_size(14));
            col = col.push(
                muted(if self.handover.is_some() {
                    "Queued and running jobs restart with the new owner."
                } else {
                    "Every unfinished job is closed and marked as stopped."
                })
                .size(12),
            );
        }
        col = col.push(
            row![
                button(text(format!("Let {} go", c.name)).size(13)).padding([4, 10]).style(btn("danger")).on_press(Msg::LetGo),
                small("Cancel", "ghost", Msg::CancelFire)
            ]
            .spacing(8),
        );
        container(col).padding(12).width(Length::Fill).style(panel(PANEL2, RED)).into()
    }

    /// Each running sub-agent: its job, what it is doing, the latest bit of
    /// its session, and a way in.
    fn working_now<'a>(&'a self, c: &'a Crew, compact: bool) -> Option<Element<'a, Msg>> {
        let running = self.running(&c.id);
        if running.is_empty() {
            return None;
        }
        let total = running.len();
        let head = muted(format!("WORKING NOW · {total}/{} jobs", self.app.settings().crew_max_subagents)).size(FS_XS);
        if compact {
            let mut lines = column![head].spacing(4);
            for j in running {
                let w = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w));
                let (s, color) = self.job_status(j).unwrap_or(("starting…".into(), MUTED));
                let mut line = row![
                    text(shorten(&j.title, 60)).font(BOLD).size(13).wrapping(iced::widget::text::Wrapping::None),
                    container(text(shorten(&s, 120)).size(12).color(color).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true),
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                if let Some(w) = w {
                    let waiting = w.status == Status::Waiting;
                    line = line.push(small(if waiting { "Answer" } else { "Open chat" }, if waiting { "primary" } else { "" }, Msg::OpenJob(w.id.clone())));
                }
                lines = lines.push(line);
            }
            return Some(lines.into());
        }
        let mut cards = Row::new().spacing(8);
        for j in running {
            let w = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w));
            let (s, color) = self.job_status(j).unwrap_or(("starting…".into(), MUTED));
            // One line each, so every card has the same height.
            let one = |t: iced::widget::Text<'a>| container(t.wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true);
            let mut card = column![
                one(text(shorten(&j.title, 60)).font(BOLD).size(13)),
                one(text(self.alive(j)).size(12).color(BLUE)),
                one(text(shorten(&s, 90)).size(12).color(color)),
                self.steps_view(j),
            ]
            .spacing(4);
            if let Some(w) = w {
                let label = if w.status == Status::Waiting { "Answer" } else { "Open chat" };
                let mut buttons = row![small(label, if w.status == Status::Waiting { "primary" } else { "" }, Msg::OpenJob(w.id.clone()))].spacing(6);
                buttons = match (&w.kind, &w.remote_url) {
                    (crate::app::Kind::Chat, _) => buttons.push(small("📱 Continue on phone", "ghost", Msg::JobToPhone(w.id.clone()))),
                    // Already there: the link to its Remote Control session.
                    (_, Some(url)) => buttons.push(small("📱 Remote Control", "ghost", Msg::OpenUrl(url.clone()))),
                    _ => buttons,
                };
                card = card.push(buttons);
            }
            cards = cards.push(
                container(card).padding(10).width(300).style(panel(PANEL2, if color == ORANGE { ORANGE } else { BORDER })),
            );
        }
        Some(
            column![
                head,
                scrollable(cards)
                    .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(4).scroller_width(4))),
            ]
            .spacing(6)
            .into(),
        )
    }

    fn job_status(&self, j: &Job) -> Option<(String, Color)> {
        let w = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w))?;
        if let Some(p) = w.problem.as_ref().filter(|_| !matches!(w.status, Status::Working | Status::Waiting)) {
            return Some((p.clone(), RED));
        }
        Some(match w.status {
            // Still in progress: it waits for your answer or permission.
            Status::Waiting => match w.pending.first() {
                Some(p) if p["tool_name"] == "AskUserQuestion" => {
                    let q = p["input"]["questions"][0]["question"].as_str().unwrap_or("");
                    (format!("has a question: {}", shorten(q, 120)), ORANGE)
                }
                Some(p) => (format!("needs your permission: {}", super::view::tool_label(p["tool_name"].as_str().unwrap_or("a tool"))), ORANGE),
                None => ("needs you".into(), ORANGE),
            },
            Status::Working => (if w.activity.is_empty() { "working…".into() } else { w.activity.clone() }, BLUE),
            Status::Error => ("error".into(), RED),
            // Between turns while still in progress: what it waits for, not
            // "starting…" (it was not starting).
            Status::Idle | Status::Stopped => match &w.watching {
                Some(next) => (format!("watching · {next}"), BLUE),
                None if !w.activity.is_empty() => (w.activity.clone(), ORANGE),
                None if w.status == Status::Stopped => ("paused: goes on with the next message".into(), MUTED),
                None => ("idle".into(), MUTED),
            },
        })
    }

    fn job_card<'a>(&'a self, j: &'a Job, show_crew: bool, editable: bool) -> Element<'a, Msg> {
        let mut c = column![].spacing(6);
        if show_crew {
            let name = self.crew_name(&j.crew);
            let face: Element<Msg> = match self.crews.iter().find(|x| x.id == j.crew) {
                Some(x) => crew_avatar(x, 18.0),
                None => space().width(18).into(),
            };
            c = c.push(row![face, muted(name).size(12)].spacing(6).align_y(Alignment::Center));
        }
        c = c.push(text(&j.title).font(BOLD).size(14));
        if j.failed {
            c = c.push(text("did not finish").size(12).color(RED));
        }
        if let Some(t) = &j.tree {
            c = c.push(self.tree_line(j, t, editable));
        }
        match j.column {
            Col::Backlog | Col::Doing => {
                if j.prompt != j.title {
                    c = c.push(muted(shorten(&j.prompt, 140)).size(12.5));
                }
            }
            Col::Review | Col::Done => {
                if !j.result.is_empty() {
                    c = c.push(text(shorten(&j.result, 320)).size(12.5));
                }
            }
        }
        if j.column == Col::Doing && j.worker.is_some() {
            c = c.push(text(self.alive(j)).size(12).color(BLUE));
        }
        if j.column == Col::Doing {
            // A running card keeps its height: its status always one line
            // (blank between steps), then its steps.
            let (s, color) = self.job_status(j).unwrap_or((" ".into(), MUTED));
            c = c.push(container(text(s).size(12).color(color).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true));
            c = c.push(self.steps_view(j));
        } else if let Some((s, color)) = self.job_status(j) {
            c = c.push(text(s).size(12).color(color));
        }
        if let Some(w) = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w)).filter(|w| w.tokens_in + w.tokens_out > 0) {
            c = c.push(muted(super::view::tokens_line(w.tokens_in, w.tokens_out, w.tokens_cached, w.api_usd)).size(FS_XS));
        }
        if let Some(limit) = crate::budget::job_budget(&self.app, j) {
            let used = crate::budget::job_used(&self.app, &j.id);
            // A finished job that used nothing of it: nothing to say.
            if j.column != Col::Done || used > 0.0 {
                c = c.push(text(format!("Budget: {} of {}", crate::budget::usd(used), crate::budget::usd(limit))).size(FS_XS).color(if used >= limit { ORANGE } else { MUTED }));
            }
        }
        // Paused at a budget: what it reached, and the way on.
        let paused = j.paused.clone().or_else(|| j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w)).and_then(|w| w.budget_pause.clone()).filter(|p| p.cut));
        if let Some(p) = paused.filter(|_| editable && j.column != Col::Done) {
            let step = p.step();
            c = c.push(text(p.text()).size(12.5).font(BOLD).color(ORANGE));
            c = c.push(
                row![
                    small_owned(format!("Raise by {}", crate::budget::usd(step)), "primary", Msg::JobBudgetAct(j.id.clone(), crate::budget::Act::Raise(step))),
                    small("Continue once", "", Msg::JobBudgetAct(j.id.clone(), crate::budget::Act::Once)),
                    small("Stop", "ghost", Msg::JobBudgetAct(j.id.clone(), crate::budget::Act::Stop)),
                ]
                .spacing(4),
            );
        }
        for n in j.notes.iter().filter(|n| !n.starts_with("Paused: ")) {
            c = c.push(muted(n).size(FS_XS));
        }
        if !j.feedback.is_empty() {
            c = c.push(muted(format!("sent back {}×", j.feedback.len())).size(FS_XS));
        }
        let waiting = j.worker.as_ref().is_some_and(|w| self.workspaces.iter().any(|x| &x.id == w && x.status == Status::Waiting));
        // On the phone already: its Remote Control session's link.
        let rc = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w)).and_then(|x| x.remote_url.clone());
        let with_open = move |r: Row<'a, Msg>| {
            let r = match j.worker.clone() {
                Some(w) if waiting => r.push(small("Answer", "primary", Msg::OpenJob(w))),
                Some(w) => r.push(small("Open", "ghost", Msg::OpenJob(w))),
                None => r,
            };
            match rc.clone() {
                Some(url) => r.push(small("📱 Remote Control", "ghost", Msg::OpenUrl(url))),
                None => r,
            }
        };
        // Pinned jobs stay in the sidebar, queued, running or finished.
        let pin = if j.pinned { small("Unpin from sidebar", "ghost", Msg::PinJob(j.id.clone(), false)) } else { small("📌 Pin to sidebar", "ghost", Msg::PinJob(j.id.clone(), true)) };
        let actions: Element<Msg> = match (j.column, editable) {
            (_, false) => with_open(row![]).into(),
            (Col::Backlog, true) => row![pin, small("Remove", "ghost", Msg::DeleteJob(j.id.clone()))].spacing(4).into(),
            (Col::Doing, true) => {
                // A running job can go on in the Claude app too (its current
                // step is cut short and Claude goes on there).
                let phone = j.worker.clone().filter(|w| self.workspaces.iter().any(|x| &x.id == w && x.kind == crate::app::Kind::Chat));
                let mut r = with_open(row![].spacing(4));
                if let Some(w) = phone {
                    r = r.push(small("📱 Continue on phone", "ghost", Msg::JobToPhone(w)));
                }
                // Up to four buttons: they wrap rather than squeeze out Stop.
                let r = r.push(pin).push(small("Stop and remove…", "danger", Msg::AskStopJob(Some(j.id.clone())))).wrap().vertical_spacing(4);
                if self.stop_confirm.as_deref() == Some(j.id.as_str()) {
                    // Its chat goes with it (crew::delete_job); a worktree
                    // with work not saved elsewhere is kept, the job in Done.
                    let tree = if j.tree.as_ref().is_some_and(|t| !t.removed) { " Its worktree is removed too, unless it holds unsaved work." } else { "" };
                    column![
                        r,
                        text(format!("Stop and remove “{}”? Its chat is deleted too.{tree} This can't be undone.", shorten(&j.title, 60))).size(12.5).color(RED),
                        row![
                            small("Stop and remove", "danger", Msg::DeleteJob(j.id.clone())),
                            small("Keep running", "ghost", Msg::AskStopJob(None)),
                        ]
                        .spacing(6),
                    ]
                    .spacing(6)
                    .into()
                } else {
                    r.into()
                }
            }
            // Finished: the result, and a way to send it back with feedback.
            (Col::Review | Col::Done, true) => {
                let fb = self.feedback.get(&j.id).map(String::as_str).unwrap_or("");
                let id = j.id.clone();
                let phone = j.worker.clone().filter(|w| self.workspaces.iter().any(|x| &x.id == w && x.kind == crate::app::Kind::Chat)).map(|w| small("📱 Continue on phone", "ghost", Msg::JobToPhone(w)));
                column![
                    match phone {
                        Some(p) => with_open(row![].spacing(4)).push(pin).push(p),
                        None => with_open(row![].spacing(4)).push(pin),
                    },
                    text_input("Not right? Say what should change", fb)
                        .on_input(move |s| Msg::Feedback(id.clone(), s))
                        .on_submit(Msg::SendBack(j.id.clone()))
                        .size(12.5)
                        .style(input_style),
                    small("Send back", "", Msg::SendBack(j.id.clone())),
                ]
                .spacing(6)
                .into()
            }
        };
        c = c.push(actions);
        let border = if j.failed { RED } else if j.column == Col::Doing { BLUE } else { BORDER };
        let card = container(c).padding(10).width(Length::Fill).style(panel(PANEL2, border));
        // The whole card opens the sub-agent's chat (buttons and fields inside
        // still do their own thing).
        match j.worker.clone() {
            Some(w) => iced::widget::mouse_area(card).on_press(Msg::OpenJob(w)).interaction(iced::mouse::Interaction::Pointer).into(),
            None => card.into(),
        }
    }

    /// A job's branch, its worktree's state (uncommitted, ahead, not pushed),
    /// and, when it was kept after the job ended, why, with a way to remove it.
    fn tree_line<'a>(&'a self, j: &'a Job, t: &'a crate::worktree::Tree, editable: bool) -> Element<'a, Msg> {
        // The branch on a line of its own (a long name is cut), its state under it.
        let mut line = row![].spacing(8).align_y(Alignment::Center);
        if t.removed {
            line = line.push(muted("worktree removed").size(FS_XS));
        } else {
            if t.dirty > 0 {
                line = line.push(text(format!("● {} changed", t.dirty)).size(FS_XS).color(ORANGE));
            }
            if t.ahead > 0 {
                line = line.push(muted(format!("↑{} ahead", t.ahead)).size(FS_XS));
            }
            if t.unpushed > 0 {
                line = line.push(muted("not pushed").size(FS_XS));
            }
        }
        let branch = super::view::tip(
            container(text(format!("⎇ {}", shorten(&t.branch, 38))).font(MONO).size(FS_XS).color(PURPLE).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true),
            format!("Branch {}", t.branch),
        );
        let line = column![branch, line].spacing(3);
        let finished = matches!(j.column, Col::Done | Col::Review);
        if t.removed || !finished {
            return line.into();
        }
        let mut col = column![line].spacing(6);
        if let Some(k) = &t.kept {
            col = col.push(
                container(column![text(format!("Worktree kept: {k}")).size(12).color(ORANGE), muted(self.short_path(&t.path)).size(FS_XS)].spacing(2))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(panel(PANEL, ORANGE)),
            );
        }
        if !editable {
            return col.into();
        }
        col = col.push(match self.tree_confirm.as_ref().filter(|(id, _)| id == &j.id).map(|x| x.1) {
            None => Element::from(row![small("Remove worktree…", "ghost", Msg::RemoveTree(j.id.clone(), 1))]),
            Some(1) => column![
                text(format!("Remove its worktree? The branch {} stays{}.", t.branch, if t.unpushed > 0 { ", with its unpushed commits" } else { "" })).size(12),
                row![small("Remove worktree", "danger", Msg::RemoveTree(j.id.clone(), 2)), small("Cancel", "ghost", Msg::RemoveTreeCancel)].spacing(6),
            ]
            .spacing(4)
            .into(),
            Some(_) => column![
                text(if t.dirty == 1 { "It has 1 uncommitted change: removing the worktree discards it for good.".to_string() } else { format!("It has {} uncommitted changes: removing the worktree discards them for good.", t.dirty) }).size(12).color(RED),
                row![small("Discard and remove", "danger", Msg::RemoveTree(j.id.clone(), 3)), small("Cancel", "ghost", Msg::RemoveTreeCancel)].spacing(6),
            ]
            .spacing(4)
            .into(),
        });
        col.into()
    }

    /// Which account the next job runs on: the crew member's, or another.
    /// The new job's options: its account (with more than one) and
    /// whether it starts pinned to the sidebar.
    fn job_account_picker<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let pin = check_box(self.job_pin).label("📌 Pin to sidebar").on_toggle(Msg::JobPin).text_size(13);
        let jira = check_box(self.job_jira).label("🎫 Jira ticket").on_toggle(Msg::JobJira).text_size(13);
        let jira: Element<'a, Msg> = if self.job_jira {
            let mut r = row![
                jira,
                iced::widget::text_input("Project key", &self.job_jira_project).on_input(Msg::JobJiraProject).size(13).padding([3, 6]).width(110).style(input_style),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            // Not the default yet: one click makes it so.
            if !self.job_jira_project.is_empty() && self.job_jira_project != self.app.settings().jira_project {
                r = r.push(button(text("Set as default").size(12)).padding([2, 6]).style(super::view::btn("ghost")).on_press(Msg::JobJiraDefault));
            }
            r.into()
        } else {
            jira.into()
        };
        let own = self.job_worktree.unwrap_or_else(|| c.worktree.unwrap_or_else(|| self.app.settings().job_worktrees));
        let tree = iced::widget::tooltip(
            check_box(own).label("⎇ Own worktree").on_toggle(Msg::JobWorktree).text_size(13),
            container(text("Its own branch and git worktree (in a git repository), so it never steps on other jobs or your checkout").size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Bottom,
        );
        // Its budget: dollars or tokens; empty, the crew member's per job.
        let hint = match c.job_budget {
            Some(b) => format!("{} (per job)", crate::budget::usd(b)),
            None => "$ or tokens".into(),
        };
        let budget = iced::widget::tooltip(
            row![muted("Budget").size(12.5), text_input(&hint, &self.job_budget).on_input(Msg::JobBudget).size(13).padding([3, 6]).width(120).style(input_style)].spacing(6).align_y(Alignment::Center),
            container(text("At API prices: $5, or tokens: 2M, 500k. Reached, the job pauses instead of going over.").size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Top,
        );
        // How hard Claude thinks on it.
        let effort = row![muted("Effort").size(12.5), super::view::effort_picker("Default", &self.job_effort, Msg::JobEffort).text_size(13).padding([4, 8])].spacing(6).align_y(Alignment::Center);
        let pin = row![pin, space().width(12), jira, space().width(12), effort, space().width(12), budget, space().width(12), tree].align_y(Alignment::Center).wrap().vertical_spacing(6);
        if self.app.accounts().len() < 2 {
            return pin.into();
        }
        let mut choices = self.account_choices(true);
        choices[0].1 = format!("{}'s account ({})", c.name, self.account_name(c.account.as_deref()));
        let current = self.job_account.clone().unwrap_or_default();
        let selected = choices.iter().find(|x| x.0 == current).cloned();
        row![muted("Runs on").size(12.5), picker(choices, selected, Msg::JobAccount).text_size(13).padding([4, 8]), space().width(12), pin]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    }

    /// Changing the character in words: Claude proposes, the change is
    /// shown (old → new), then applied.
    fn char_edit_view<'a>(&'a self, c: &'a Crew, e: &'a super::CharEdit) -> Element<'a, Msg> {
        let mut col = column![
            row![
                text_input(&format!("Change {}: e.g. \"less formal, a bit of humor\", \"also reviews infra changes\"", c.name), &e.ask)
                    .on_input(Msg::CharAsk)
                    .on_submit(Msg::CharSuggest)
                    .size(14)
                    .style(input_style),
                if e.busy { small("Asking Claude…", "", Msg::CharSuggest) } else { small("Suggest", "primary", Msg::CharSuggest) },
                small("Cancel", "ghost", Msg::CharEdit(false)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6);
        if let Some(p) = &e.proposal {
            let word = |v: u8, low: &str, high: &str| if v <= 3 { low.to_string() } else if v >= 7 { high.to_string() } else { "in between".to_string() };
            let mut changes = column![text(if p.why.is_empty() { "Proposed change".to_string() } else { p.why.clone() }).font(BOLD).size(13)].spacing(3);
            if p.preset != c.preset {
                changes = changes.push(text(format!("Preset: {} → {}", c.preset, p.preset)).size(12.5));
            }
            for (i, (name, low, high)) in TRAIT_LABELS.iter().enumerate() {
                let (a, b) = (c.traits.get(i), p.traits.get(i));
                if a != b {
                    changes = changes.push(text(format!("{name}: {} → {} ({a} → {b})", word(a, low, high), word(b, low, high))).size(12.5));
                }
            }
            if p.brief != c.brief {
                changes = changes.push(text(format!("Role: {} → {}", if c.brief.is_empty() { "(none)" } else { &c.brief }, p.brief)).size(12.5));
            }
            changes = changes
                .push(row![small("Apply", "primary", Msg::CharApply), small("Discard", "ghost", Msg::CharEdit(true))].spacing(6))
                .push(muted(format!("{}'s chat picks it up when their session next starts (now, if idle). New jobs use it; running ones keep theirs.", c.name)).size(FS_XS));
            col = col.push(container(changes).padding([8, 12]).style(panel(PANEL2, BLUE)));
        }
        col.into()
    }

    fn add_job_box<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        container(
            column![
                row![
                    text_input("New job: a short title (/ for skills, @ for files)", &self.job_title)
                        .id(super::view::JOB_TITLE_ID)
                        .on_input(Msg::JobTitle)
                        .on_submit(Msg::AddJob)
                        .size(14)
                        .style(input_style),
                    button(text(self.instructions_label()).size(13)).padding([4, 10]).style(btn("")).on_press(Msg::JobDialog(true)),
                    small("Add to backlog", "primary", Msg::AddJob),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                if self.job_dialog { Column::new().into() } else { self.suggestions(super::SuggFor::JobTitle) },
                self.job_account_picker(c),
            ]
            .spacing(6),
        )
        .padding([10, 14])
        .into()
    }

    fn instructions_label(&self) -> String {
        let n = self.job_prompt.text().trim().lines().count();
        match n {
            0 => "✎ Instructions…".into(),
            1 => "✎ Instructions · 1 line".into(),
            n => format!("✎ Instructions · {n} lines"),
        }
    }

    /// The new job in a dialog: title, account and the instructions in a
    /// large box. Closing it keeps what was typed.
    pub(super) fn job_dialog_view(&self) -> Option<Element<'_, Msg>> {
        let c = self.crew()?;
        let suggesting = !self.sugg.is_empty() && self.sugg_for == super::SuggFor::JobPrompt;
        let editor = text_editor(&self.job_prompt)
            .id(super::view::JOB_PROMPT_ID)
            .placeholder(format!("Instructions for the job (optional; the title is used if empty). Paste or drop files to attach them. Or just tell {} in Chat.", c.name))
            .on_action(Msg::JobPrompt)
            .key_binding(move |kp| {
                use iced::keyboard::{Key, key::Named};
                let focused = matches!(kp.status, text_editor::Status::Focused { .. });
                if focused && suggesting {
                    match kp.key {
                        Key::Named(Named::ArrowDown) => return Some(text_editor::Binding::Custom(Msg::SuggMove(1))),
                        Key::Named(Named::ArrowUp) => return Some(text_editor::Binding::Custom(Msg::SuggMove(-1))),
                        Key::Named(Named::Tab | Named::Enter) if !kp.modifiers.shift() => return Some(text_editor::Binding::Custom(Msg::SuggPick(usize::MAX))),
                        Key::Named(Named::Escape) => return Some(text_editor::Binding::Custom(Msg::SuggClose)),
                        _ => {}
                    }
                }
                if super::is_paste(&kp) {
                    Some(text_editor::Binding::Custom(Msg::Paste(super::Field::JobPrompt)))
                } else {
                    text_editor::Binding::from_key_press(kp)
                }
            })
            .height(Length::Fill)
            .padding(10)
            .size(14.5)
            .style(editor_style);
        let body = column![
            text(format!("New job for {}", c.name)).font(BOLD).size(17),
            text_input("A short title", &self.job_title).id(super::view::JOB_TITLE_DIALOG_ID).on_input(Msg::JobTitle).size(14).style(input_style),
            self.suggestions(super::SuggFor::JobTitle),
            self.job_account_picker(c),
            self.suggestions(super::SuggFor::JobPrompt),
            editor,
            row![space().width(Length::Fill), small("Close", "ghost", Msg::JobDialog(false)), small("Add to backlog", "primary", Msg::AddJob)].spacing(8),
        ]
        .spacing(10);
        Some(container(body).padding(16).width(Length::Fill).max_width(860).height(Length::Fill).max_height(620).style(panel(PANEL, BORDER)).into())
    }

    /// Backlog / Doing / Done columns for the given jobs.
    fn columns<'a>(&'a self, jobs: Vec<&'a Job>, show_crew: bool, editable: bool) -> Element<'a, Msg> {
        let limit = self.app.settings().crew_max_subagents;
        let mut cols = row![].spacing(10).height(Length::Fill);
        for col in [Col::Backlog, Col::Doing, Col::Done] {
            // (Review no longer exists; old jobs that hold it count as done.)
            let mut list: Vec<&Job> = jobs
                .iter()
                .copied()
                .filter(|j| j.column == col || (col == Col::Done && j.column == Col::Review))
                .filter(|j| {
                    col != Col::Done
                        || if self.done_query.trim().is_empty() {
                            self.done_range.keeps(j.finished_at)
                        } else {
                            // A search looks through every finished job, any date.
                            crew::job_matches(j, &self.done_query)
                        }
                })
                .collect();
            list.sort_by_key(|j| std::cmp::Reverse(j.finished_at.or(j.started_at).unwrap_or(j.created_at)));
            if col == Col::Backlog {
                list.reverse();
            }
            let title = match col {
                Col::Doing if !show_crew => format!("{} ({}/{limit})", col.label(), list.len()),
                _ => format!("{} ({})", col.label(), list.len()),
            };
            let mut items = Column::new().spacing(8);
            if list.is_empty() {
                let empty = match col {
                    Col::Backlog if editable => "Nothing in the backlog. Add a job above.",
                    Col::Backlog => "Nothing in the backlog.",
                    Col::Doing => "Nothing doing.",
                    _ => "",
                };
                if !empty.is_empty() {
                    items = items.push(muted(empty).size(13));
                }
            }
            for j in list {
                let can_edit = editable && self.crews.iter().any(|c| c.id == j.crew && c.active());
                items = items.push(self.job_card(j, show_crew, can_edit));
            }
            cols = cols.push(
                container(
                    column![
                        if col == Col::Done {
                            Element::from(column![
                                row![
                                    text(title).font(BOLD).size(13.5).color(MUTED),
                                    space().width(Length::Fill),
                                    picker(super::DoneRange::ALL, Some(self.done_range), Msg::DoneRange).text_size(12).padding([2, 6]),
                                ]
                                .align_y(Alignment::Center),
                                text_input("Search done jobs (any date)…", &self.done_query).on_input(Msg::DoneQuery).size(12.5).padding([4, 8]).style(input_style),
                            ]
                            .spacing(6))
                        } else {
                            text(title).font(BOLD).size(13.5).color(MUTED).into()
                        },
                        // Room for the scroll bar beside the cards, not over them.
                        scrollable(items).spacing(6).height(Length::Fill)
                    ]
                    .spacing(8),
                )
                .padding(8)
                .width(Length::FillPortion(1))
                .height(Length::Fill)
                .style(panel(PANEL, BORDER)),
            );
        }
        column![container(cols).padding([0, 14]).height(Length::Fill), space().height(10)].into()
    }

    fn report_view<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let jobs: Vec<&'a Job> = self.crew_jobs(&c.id).collect();
        let n = |col| jobs.iter().filter(|j| j.column == col).count();
        let stat = |label: &'static str, v: usize, color: Color| {
            container(column![text(v.to_string()).font(BOLD).size(24).color(color), muted(label).size(12.5)].spacing(2))
                .padding([10, 16])
                .style(panel(PANEL, BORDER))
        };
        let section = |title: String, items: Vec<&'a Job>, results: bool| -> Element<'a, Msg> {
            let mut col = column![text(title).font(BOLD).size(15)].spacing(6);
            if items.is_empty() {
                col = col.push(muted("Nothing.").size(13));
            }
            for j in items {
                let when =
                    j.finished_at.or(j.started_at).unwrap_or(j.created_at).with_timezone(&chrono::Local).format("%a %d %b %H:%M");
                let mut head =
                    row![text(&j.title).size(14), muted(when.to_string()).size(12)].spacing(8).align_y(Alignment::Center);
                if j.failed {
                    head = head.push(text("did not finish").size(12).color(RED));
                }
                if let Some(w) = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w))
                    && w.tokens_in + w.tokens_out > 0 {
                        head = head.push(muted(super::view::tokens_line(w.tokens_in, w.tokens_out, w.tokens_cached, w.api_usd)).size(12));
                    }
                if let Some(w) = j.worker.clone() {
                    head = head.push(small("Open", "ghost", Msg::OpenJob(w)));
                }
                let mut line = column![head].spacing(2);
                if results && !j.result.is_empty() {
                    line = line.push(muted(shorten(&j.result, 240)).size(12.5));
                }
                col = col.push(line);
            }
            col.into()
        };
        let pick = |col: Col| -> Vec<&'a Job> { jobs.iter().copied().filter(|j| j.column == col).collect() };
        let mut stats = row![
            stat("doing", n(Col::Doing), BLUE),
            stat("in backlog", n(Col::Backlog), MUTED),
            stat("done", n(Col::Done), GREEN),
            space().width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        stats = stats.push(picker(super::DoneRange::ALL, Some(self.done_range), Msg::DoneRange).text_size(13).padding([4, 8]));
        if c.active() {
            stats = stats.push(small("Ask for a written report", "", Msg::AskReport));
        }
        let mut done: Vec<&Job> = pick(Col::Done).into_iter().filter(|j| self.done_range.keeps(j.finished_at)).collect();
        // Everything this crew member used: their chat and every job.
        let mine: Vec<&crate::app::Workspace> =
            self.workspaces.iter().filter(|w| w.id == c.desk || (w.crew.as_deref() == Some(c.id.as_str()) && w.job.is_some())).collect();
        let sum = |f: fn(&crate::app::Workspace) -> u64| mine.iter().map(|w| f(w)).sum::<u64>();
        let (tin, tout, tcached) = (sum(|w| w.tokens_in), sum(|w| w.tokens_out), sum(|w| w.tokens_cached));
        done.sort_by_key(|j| std::cmp::Reverse(j.finished_at));
        let usd: f64 = mine.iter().map(|w| w.api_usd).sum();
        let usage = muted(format!(
            "Tokens used: {} in, {} out, {} read from cache (chat and all jobs; cached input costs far less){}",
            super::view::ktok(tin),
            super::view::ktok(tout),
            super::view::ktok(tcached),
            if usd > 0.0 { format!(" · ≈ ${usd:.2} at API prices") } else { String::new() }
        ))
        .size(12.5);
        let body = if c.active() {
            column![
                stats,
                usage,
                section("Working on".into(), pick(Col::Doing), false),
                section("Results".into(), done, true),
                section("Up next".into(), pick(Col::Backlog), false),
            ]
        } else {
            column![stats, usage, section("Past jobs".into(), done, true)]
        }
        .spacing(18)
        .max_width(900);
        scrollable(container(body.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    fn memory_view<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let (shown, text_) = match &self.memory {
            Some((id, t)) => (id.as_str(), t.as_str()),
            None => (c.id.as_str(), ""),
        };
        let whose = self.crew_name(shown);
        let mut others = row![muted("Show:").size(12.5)].spacing(6).align_y(Alignment::Center);
        for x in &self.crews {
            let style = if x.id == shown { "" } else { "ghost" };
            others = others
                .push(button(text(&x.name).size(12.5)).padding([3, 9]).style(btn(style)).on_press(Msg::ShowMemory(x.id.clone())));
        }
        let note = if shown == c.id {
            format!("{} keeps this file up to date; you can edit it too.", c.name)
        } else {
            format!("{whose}'s memory. {} can read it but never edits it.", c.name)
        };
        let path = crew::memory_path(&self.app, shown);
        let body = column![
            others.wrap(),
            muted(note).size(12.5),
            container(text(text_).font(MONO).size(13)).padding(14).width(Length::Fill).style(panel(PANEL, BORDER)),
            row![
                small("Reload", "", Msg::ShowMemory(shown.to_string())),
                small("Open in editor", "ghost", Msg::Link(path.display().to_string())),
                muted(path.display().to_string()).size(FS_XS),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .max_width(900);
        scrollable(container(body.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    // ---------- team board ----------

    pub fn team_view(&self) -> Element<'_, Msg> {
        let chip = |label: String, f: Option<String>| {
            let on = self.team_filter == f;
            button(text(label).size(12.5)).padding([4, 10]).style(btn(if on { "primary" } else { "" })).on_press(Msg::TeamFilter(f))
        };
        let mut chips = row![chip("Everyone".into(), None)].spacing(6).align_y(Alignment::Center);
        for c in &self.crews {
            if c.active() || self.jobs.iter().any(|j| j.crew == c.id) {
                let label = if c.active() { c.name.clone() } else { format!("{} (let go)", c.name) };
                chips = chips.push(chip(label, Some(c.id.clone())));
            }
        }
        let jobs: Vec<&Job> = self.jobs.iter().filter(|j| self.team_filter.as_ref().is_none_or(|f| &j.crew == f)).collect();
        let head = container(
            column![
                row![small("‹ Back", "ghost", Msg::Back), text("Team board").font(BOLD).size(20)]
                    .spacing(8)
                    .align_y(Alignment::Center),
                chips.wrap(),
            ]
            .spacing(10),
        )
        .padding([12, 14]);
        // Repetitive work awak noticed: learn it here too.
        let mut col = column![head];
        if !self.pb.suggestions.is_empty() {
            col = col.push(container(self.suggestion_cards()).padding([0, 14]));
        }
        col.push(self.columns(jobs, true, true)).into()
    }

    // ---------- sidebar ----------

    fn crew_card<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let active = self.page == Page::Crew && self.crew_sel.as_ref() == Some(&c.id);
        let (status, scolor) = self.crew_status(c);
        let ring = c.active() && scolor == ORANGE;
        let mut top = row![crew_avatar(c, 30.0), text(&c.name).font(BOLD).size(14.5), muted(&c.preset).size(FS_XS)]
            .spacing(8)
            .align_y(Alignment::Center);
        top = top.push(space().width(Length::Fill));
        let content =
            column![top, container(text(status).size(12.5).color(scolor)).padding(iced::Padding::ZERO.left(30))].spacing(3);
        let card = button(content).width(Length::Fill).padding([8, 10]).on_press(Msg::OpenCrew(c.id.clone())).style(
            move |_, st| {
                let hover = matches!(st, button::Status::Hovered);
                button::Style {
                    background: Some(if active || hover { PANEL2 } else { Color::TRANSPARENT }.into()),
                    text_color: FG,
                    border: Border {
                        color: if ring { ORANGE } else if active { BORDER } else { Color::TRANSPARENT },
                        width: if ring { 1.5 } else { 1.0 },
                        radius: Radius::new(8),
                    },
                    ..button::Style::default()
                }
            },
        );
        // Running sub-agents, each a way into its session.
        let mut col = column![card].spacing(2);
        for j in self.running(&c.id) {
            let Some(w) = j.worker.clone() else { continue };
            let (s, color) = self.job_status(j).unwrap_or(("starting…".into(), MUTED));
            let line = column![text(shorten(&j.title, 34)).size(12.5), text(shorten(&s, 38)).size(FS_XS).color(color)].spacing(1);
            let b = button(row![if j.pinned { text("📌").size(FS_XS) } else { text("↳").size(12).color(MUTED) }, line].spacing(6))
                .width(Length::Fill)
                .padding(iced::Padding { top: 3.0, right: 8.0, bottom: 3.0, left: 30.0 })
                .style(btn(if self.job_open(j) { "" } else { "ghost" }))
                .on_press(Msg::OpenJob(w.clone()));
            col = col.push(self.job_line(j, b, Msg::OpenJob(w)));
        }
        // Pinned jobs not running: queued ones (they open the board), then
        // finished ones (they open their chat). A failed job stays too,
        // pinned or not, until its chat is opened.
        let pinned = self.crew_jobs(&c.id).filter(|j| (j.pinned || (j.failed && !j.error_seen)) && j.column != Col::Doing);
        let (queued, finished): (Vec<&Job>, Vec<&Job>) = pinned.partition(|j| j.column == Col::Backlog);
        for j in queued.into_iter().chain(finished) {
            let (state, color, open) = match (j.column, j.worker.clone()) {
                (Col::Backlog, _) => ("in backlog".to_string(), MUTED, Msg::OpenCrewBoard(c.id.clone())),
                // Finished, but Claude could not go on (the usage limit, an error).
                (_, Some(w)) if self.job_status(j).is_some_and(|(_, c)| c == RED) => (self.job_status(j).unwrap().0, RED, Msg::OpenJob(w)),
                (Col::Review, Some(w)) => ("to review".into(), GREEN, Msg::OpenJob(w)),
                (_, Some(w)) => ("done".into(), GREEN, Msg::OpenJob(w)),
                // No chat of its own (it never started): its board.
                (_, None) => ("done".into(), GREEN, Msg::OpenCrewBoard(c.id.clone())),
            };
            let (state, color) = if j.failed && state == "done" { ("did not finish".to_string(), RED) } else { (state, color) };
            let line = column![text(shorten(&j.title, 34)).size(12.5), text(shorten(&state, 38)).size(FS_XS).color(color)].spacing(1);
            let b = button(row![if j.pinned { text("📌").size(FS_XS) } else { text("⚠").size(12).color(RED) }, line].spacing(6))
                .width(Length::Fill)
                .padding(iced::Padding { top: 3.0, right: 8.0, bottom: 3.0, left: 28.0 })
                .style(btn(if self.job_open(j) { "" } else { "ghost" }))
                .on_press(open.clone());
            col = col.push(self.job_line(j, b, open));
        }
        col.into()
    }

    /// Whether a job's chat is the one on screen (its sidebar line shows it).
    fn job_open(&self, j: &Job) -> bool {
        self.page == Page::Workspace && j.worker.is_some() && j.worker == self.selected
    }

    /// A job's line in the sidebar; a right click opens its menu under it:
    /// open, pin or unpin, rename.
    fn job_line<'a>(&'a self, j: &'a Job, line: iced::widget::Button<'a, Msg>, _open: Msg) -> Element<'a, Msg> {
        iced::widget::mouse_area(line).on_right_press(Msg::JobMenu(Some(j.id.clone()))).into()
    }

    /// The open job menu: a card at the pointer, over everything; a click
    /// outside it (or Esc) closes it.
    pub(super) fn job_menu_view(&self) -> Option<Element<'_, Msg>> {
        let j = self.jobs.iter().find(|j| Some(&j.id) == self.job_menu.as_ref())?;
        let open = match (j.column, j.worker.clone()) {
            (Col::Backlog, _) | (_, None) => Msg::OpenCrewBoard(j.crew.clone()),
            (_, Some(w)) => Msg::OpenJob(w),
        };
        let item = |label: String, msg: Msg| {
            button(text(label).size(13.5)).width(Length::Fill).padding([6, 12]).style(btn("ghost")).on_press(msg)
        };
        let mut items = column![
            item("Open".into(), open),
            item(if j.pinned { "Unpin from sidebar".into() } else { "📌 Pin to sidebar".into() }, Msg::PinJob(j.id.clone(), !j.pinned)),
        ]
        .spacing(1);
        if let Some(w) = j.worker.clone() {
            items = items.push(item("Rename…".into(), Msg::RenameJobChat(w)));
        }
        // Hand it to someone else.
        for c in self.crews.iter().filter(|c| c.active() && c.id != j.crew) {
            items = items.push(item(format!("Move to {}", c.name), Msg::MoveJob(j.id.clone(), c.name.clone())));
        }
        let card = container(items).padding(4).width(210).style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: BORDER, width: 1.0, radius: 8.0.into() },
            shadow: iced::Shadow { color: Color { a: 0.5, ..Color::BLACK }, offset: iced::Vector::new(0.0, 6.0), blur_radius: 18.0 },
            ..container::Style::default()
        });
        let at = iced::widget::pin(iced::widget::opaque(card)).x(self.menu_at.x + 2.0).y(self.menu_at.y + 2.0);
        Some(iced::widget::opaque(iced::widget::mouse_area(container(at).width(Length::Fill).height(Length::Fill)).on_press(Msg::JobMenu(None)).on_right_press(Msg::JobMenu(None))))
    }

    /// Crew members in the sidebar: the active ones, then (folded) the ones
    /// let go.
    pub fn crew_cards(&self) -> Column<'_, Msg> {
        let mut list = Column::new().spacing(3);
        for c in self.crews.iter().filter(|c| c.active()) {
            list = list.push(self.crew_card(c));
        }
        let archived: Vec<&Crew> = self.crews.iter().filter(|c| !c.active()).collect();
        if !archived.is_empty() {
            let arrow = if self.show_archived { "▾" } else { "▸" };
            list = list.push(
                button(muted(format!("{arrow} Let go ({})", archived.len())).size(FS_XS))
                    .padding([2, 10])
                    .style(btn("ghost"))
                    .on_press(Msg::ToggleArchived),
            );
            if self.show_archived {
                for c in archived {
                    list = list.push(self.crew_card(c));
                }
            }
        }
        list
    }
}
