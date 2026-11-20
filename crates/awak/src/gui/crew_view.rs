//! Crew mode screens: hiring, a crew member's page (chat, board, report,
//! memory) and their update logic.

use iced::border::Radius;
use iced::widget::{
    Column, button, column, container, pick_list, radio, row, rule, scrollable, slider, space, text, text_editor,
    text_input,
};
use iced::{Alignment, Border, Color, Element, Length, Task, color};

use super::view::{ACCENT, BLUE, BOLD, BORDER, GREEN, MUTED, ORANGE, PANEL, PANEL2, RED, btn, editor_style, input_style, muted, panel, small};
use super::{CrewTab, Gui, Msg, Page, PresetChoice, mode_of, modes};
use crate::app::{Status, shorten};
use crate::crew::{self, Column as Col, Crew, Gender, Job, PRESETS, TRAIT_LABELS};

/// A colored circle with the crew member's initial.
pub fn avatar<'a>(name: &str, size: f32) -> Element<'a, Msg> {
    const COLORS: [Color; 6] = [color!(0xe8a15c), color!(0x7fb5ff), color!(0x6fcf8e), color!(0xb99cff), color!(0xf07272), color!(0x5fd1c9)];
    let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let bg = COLORS[(h as usize) % COLORS.len()];
    let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    container(text(initial).font(BOLD).size(size * 0.48).color(color!(0x16181d)))
        .width(size)
        .height(size)
        .center_x(size)
        .center_y(size)
        .style(move |_| container::Style {
            background: Some(bg.into()),
            border: Border { radius: Radius::new(size / 2.0), ..Border::default() },
            ..container::Style::default()
        })
        .into()
}

impl Gui {
    pub fn crew_jobs(&self, crew: &str) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(move |j| j.crew == crew)
    }

    fn crew(&self) -> Option<&Crew> {
        let id = self.crew_sel.as_ref()?;
        self.crews.iter().find(|c| &c.id == id)
    }

    /// One line about what a crew member is doing.
    pub fn crew_status(&self, c: &Crew) -> (String, Color) {
        let jobs: Vec<&Job> = self.crew_jobs(&c.id).collect();
        let n = |col| jobs.iter().filter(|j| j.column == col).count();
        let waiting_perm = jobs
            .iter()
            .filter(|j| j.column == Col::Doing)
            .filter_map(|j| j.worker.as_ref())
            .chain(std::iter::once(&c.desk))
            .any(|w| self.workspaces.iter().any(|x| &x.id == w && x.status == Status::Waiting));
        if waiting_perm {
            return ("needs your permission".into(), ORANGE);
        }
        let (doing, review, backlog) = (n(Col::Doing), n(Col::Review), n(Col::Backlog));
        let mut parts = vec![];
        if doing > 0 {
            parts.push(format!("{doing} working"));
        }
        if review > 0 {
            parts.push(format!("{review} to review"));
        }
        if backlog > 0 {
            parts.push(format!("{backlog} queued"));
        }
        if parts.is_empty() {
            ("available".into(), GREEN)
        } else {
            (parts.join(" · "), if review > 0 { ORANGE } else { BLUE })
        }
    }

    pub fn open_crew(&mut self, id: String, tab: CrewTab) -> Task<Msg> {
        let Some(c) = self.crews.iter().find(|c| c.id == id).cloned() else { return Task::none() };
        let task = self.select(c.desk.clone());
        self.page = Page::Crew;
        self.crew_sel = Some(id);
        self.crew_tab = tab;
        self.confirm_fire = false;
        if tab == CrewTab::Memory {
            self.load_memory(c.id.clone());
        }
        task
    }

    fn load_memory(&mut self, crew: String) {
        let text = std::fs::read_to_string(crew::memory_path(&self.app, &crew)).unwrap_or_else(|_| "(no memory yet)".into());
        self.memory = Some((crew, text));
    }

    pub fn crew_update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::ShowHire => {
                self.open_form(false);
                self.page = Page::Hire;
                self.crew_sel = None;
                self.hire.error = None;
                if self.hire.name.is_empty() {
                    let taken: Vec<String> = self.crews.iter().map(|c| c.name.clone()).collect();
                    self.hire.name = crew::random_name(self.hire.gender, &taken);
                }
            }
            Msg::HireName(s) => self.hire.name = s,
            Msg::HireRandomName => {
                let taken: Vec<String> = self.crews.iter().map(|c| c.name.clone()).collect();
                self.hire.name = crew::random_name(self.hire.gender, &taken);
            }
            Msg::HireGender(g) => self.hire.gender = g,
            Msg::HirePreset(p) => {
                if let Some(pr) = PRESETS.iter().find(|x| x.name == p.0) {
                    self.hire.traits = pr.traits;
                }
                self.hire.preset = p.0;
            }
            Msg::HireTrait(i, v) => {
                self.hire.traits.set(i, v);
                // Moved off the preset's values: it is now a custom character.
                let matches = PRESETS.iter().find(|x| x.name == self.hire.preset).is_some_and(|x| x.traits == self.hire.traits);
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
                    name: self.hire.name.clone(),
                    gender: self.hire.gender,
                    preset: self.hire.preset.clone(),
                    traits: self.hire.traits,
                    cwd: self.new.cwd.clone(),
                    model: Some(self.hire.model.clone()).filter(|m| !m.trim().is_empty()),
                    permission_mode: self.hire.mode.map(|m| m.0.to_string()),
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
                        self.crews = self.app.crews.lock().unwrap().clone();
                        self.workspaces = self.app.list();
                        return self.open_crew(id, CrewTab::Chat);
                    }
                    Err(e) => self.hire.error = Some(e),
                }
            }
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
                self.confirm_fire = false;
                if t == CrewTab::Memory {
                    if let Some(id) = self.crew_sel.clone() {
                        self.load_memory(id);
                    }
                }
                if t == CrewTab::Chat {
                    self.follow = true;
                    return iced::widget::operation::snap_to_end(super::view::LOG_ID);
                }
            }
            Msg::JobTitle(s) => self.job_title = s,
            Msg::JobPrompt(a) => self.job_prompt.perform(a),
            Msg::AddJob => {
                let Some(c) = self.crew().cloned() else { return Task::none() };
                match crew::add_job(&self.app, &c.id, &self.job_title, &self.job_prompt.text()) {
                    Ok(_) => {
                        self.job_title.clear();
                        self.job_prompt = text_editor::Content::new();
                    }
                    Err(e) => return Task::done(Msg::Toast(e.to_string())),
                }
            }
            Msg::ApproveJob(id) => crew::approve(&self.app, &id),
            Msg::Feedback(id, s) => {
                self.feedback.insert(id, s);
            }
            Msg::SendBack(id) => {
                let fb = self.feedback.remove(&id).unwrap_or_default();
                let app = self.app.clone();
                return Task::perform(async move { crew::send_back(&app, &id, &fb).await.map_err(|e| e.to_string()) }, Msg::Done);
            }
            Msg::DeleteJob(id) => crew::delete_job(&self.app, &id),
            Msg::OpenJob(ws) => return self.select(ws),
            Msg::AskReport => {
                let Some(c) = self.crew().cloned() else { return Task::none() };
                self.crew_tab = CrewTab::Chat;
                let app = self.app.clone();
                let prompt = "Write a short report of your work: what is done, what is in progress, what waits for my \
review, and what is next. Use `awak job list` for your board."
                    .to_string();
                return Task::perform(
                    async move { crate::ops::deliver(&app, &c.desk, &prompt, None).await.map(|_| ()).map_err(|e| e.to_string()) },
                    Msg::Done,
                );
            }
            Msg::AskFire => self.confirm_fire = true,
            Msg::Fire => {
                if let Some(id) = self.crew_sel.take() {
                    crew::fire(&self.app, &id);
                }
                self.confirm_fire = false;
                self.page = Page::Workspace;
                self.selected = None;
            }
            Msg::ShowMemory(id) => self.load_memory(id),
            _ => {}
        }
        Task::none()
    }

    // ---------- views ----------

    pub fn hire_view(&self) -> Element<'_, Msg> {
        let f = &self.hire;
        let label = |s: &'static str| muted(s).size(13);
        let presets: Vec<PresetChoice> =
            PRESETS.iter().map(|p| PresetChoice(p.name.to_string())).chain([PresetChoice("Custom".into())]).collect();
        let blurb = PRESETS.iter().find(|p| p.name == f.preset).map(|p| p.blurb).unwrap_or("Your own mix.");
        let mut sliders = Column::new().spacing(10);
        for (i, (name, low, high)) in TRAIT_LABELS.iter().enumerate() {
            let v = f.traits.get(i);
            sliders = sliders.push(
                column![
                    row![text(*name).size(14), space().width(Length::Fill), muted(format!("{v}/10")).size(12.5)],
                    slider(0..=10u8, v, move |x| Msg::HireTrait(i, x)).step(1u8),
                    row![muted(*low).size(11.5), space().width(Length::Fill), muted(*high).size(11.5)],
                ]
                .spacing(3),
            );
        }
        let genders = Gender::ALL.iter().fold(row![].spacing(18), |r, g| {
            r.push(radio(g.label(), *g, Some(f.gender), Msg::HireGender).size(16).text_size(14))
        });
        let mode = f.mode.unwrap_or_else(|| mode_of(f.traits.permission_mode()));
        let mut dirs = row![].spacing(6);
        if let Some(p) = &self.new.parent {
            dirs = dirs.push(small("‹ ..", "", Msg::Browse(p.clone())));
        }
        for d in &self.new.dirs {
            dirs = dirs.push(small(d, "", Msg::Browse(format!("{}/{d}", self.new.cwd))));
        }
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text("Hire a crew member").font(BOLD).size(20)].spacing(8).align_y(Alignment::Center),
            muted("A crew member is someone you talk to and hand work to. They put each job on their board and run it in a sub-agent, so they stay available.").size(13),
            row![
                avatar(&f.name, 44.0),
                column![
                    label("Name"),
                    row![
                        text_input("name", &f.name).on_input(Msg::HireName).size(15).style(input_style),
                        small("Random", "", Msg::HireRandomName),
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
            rule::horizontal(1),
            row![
                column![label("Character"), pick_list(presets, Some(PresetChoice(f.preset.clone())), Msg::HirePreset).text_size(14)].spacing(4),
                container(muted(blurb).size(13)).padding(Padding8),
            ]
            .spacing(12)
            .align_y(Alignment::End),
            container(sliders).padding(14).style(panel(PANEL, BORDER)),
            rule::horizontal(1),
            label("Works in folder"),
            text_input("folder", &self.new.cwd).on_input(Msg::NewCwd).size(14).style(input_style),
            container(scrollable(dirs.wrap()).height(110)).padding(6).style(panel(PANEL, BORDER)),
            row![
                column![label("Model"), text_input("default (opus, sonnet, haiku…)", &f.model).on_input(Msg::HireModel).size(14).style(input_style)].spacing(4).width(Length::Fill),
                column![label("Permissions (follows autonomy)"), pick_list(modes(), Some(mode), Msg::HireMode).text_size(14)].spacing(4).width(Length::Fill),
            ]
            .spacing(12),
        ]
        .spacing(12)
        .max_width(720);
        if let Some(e) = &f.error {
            col = col.push(text(e).color(RED).size(13));
        }
        let mut hire = button(text(if f.busy { "Hiring…" } else { "Hire" }).font(BOLD)).padding([8, 18]).style(btn("primary"));
        if !f.busy && !f.name.trim().is_empty() && !self.new.cwd.is_empty() {
            hire = hire.on_press(Msg::Hire);
        }
        col = col.push(row![hire, small("Plain workspace instead", "ghost", Msg::ShowNew)].spacing(10).align_y(Alignment::Center));
        scrollable(container(col).padding(20).center_x(Length::Fill)).height(Length::Fill).into()
    }

    pub fn crew_view(&self) -> Element<'_, Msg> {
        let Some(c) = self.crew() else { return self.empty_view() };
        let (status, scolor) = self.crew_status(c);
        let count = |col| self.crew_jobs(&c.id).filter(|j| j.column == col).count();
        let mut header = row![
            avatar(&c.name, 40.0),
            column![
                row![text(&c.name).font(BOLD).size(17), muted(c.gender.pronouns()).size(12), text(status).size(12.5).color(scolor)]
                    .spacing(8)
                    .align_y(Alignment::Center),
                muted(format!("{} · {}", c.preset, self.short_path(&c.cwd))).size(12.5),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        header = header.push(if self.confirm_fire {
            small("Really let go? (deletes board and memory)", "danger", Msg::Fire)
        } else {
            small("Let go", "ghost", Msg::AskFire)
        });
        let tab = |t: CrewTab, label: String| {
            let active = self.crew_tab == t;
            button(text(label).size(13.5).font(if active { BOLD } else { iced::Font::DEFAULT }))
                .padding([6, 14])
                .style(btn(if active { "" } else { "ghost" }))
                .on_press(Msg::CrewTab(t))
        };
        let review = count(Col::Review);
        let tabs = row![
            tab(CrewTab::Chat, "Chat".into()),
            tab(CrewTab::Board, format!("Board ({})", self.crew_jobs(&c.id).filter(|j| j.column != Col::Done).count())),
            tab(CrewTab::Report, if review > 0 { format!("Report · {review} to review") } else { "Report".into() }),
            tab(CrewTab::Memory, "Memory".into()),
        ]
        .spacing(4);
        let top = container(column![header, tabs].spacing(10)).padding([10, 14]).width(Length::Fill).style(|_| container::Style {
            background: Some(PANEL.into()),
            border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
            ..container::Style::default()
        });
        let body: Element<Msg> = match self.crew_tab {
            CrewTab::Chat => match self.workspaces.iter().find(|w| w.id == c.desk) {
                Some(w) => self.chat_body(w),
                None => self.empty_view(),
            },
            CrewTab::Board => self.board_view(c),
            CrewTab::Report => self.report_view(c),
            CrewTab::Memory => self.memory_view(c),
        };
        column![top, body].into()
    }

    fn job_status(&self, j: &Job) -> Option<(String, Color)> {
        let w = j.worker.as_ref().and_then(|w| self.workspaces.iter().find(|x| &x.id == w))?;
        Some(match w.status {
            Status::Waiting => ("needs your permission".into(), ORANGE),
            Status::Working => (if w.activity.is_empty() { "working…".into() } else { w.activity.clone() }, BLUE),
            Status::Error => ("error".into(), RED),
            _ => return None,
        })
    }

    fn job_card<'a>(&'a self, j: &'a Job) -> Element<'a, Msg> {
        let mut c = column![text(&j.title).font(BOLD).size(14)].spacing(6);
        if j.failed {
            c = c.push(text("could not finish").size(12).color(RED));
        }
        match j.column {
            Col::Backlog | Col::Doing => {
                if j.prompt != j.title {
                    c = c.push(muted(shorten(&j.prompt, 140)).size(12.5));
                }
            }
            Col::Review | Col::Done => {
                if !j.result.is_empty() {
                    c = c.push(text(shorten(&j.result, if j.column == Col::Review { 320 } else { 140 })).size(12.5));
                }
            }
        }
        if let Some((s, color)) = self.job_status(j) {
            c = c.push(text(s).size(12).color(color));
        }
        if !j.feedback.is_empty() {
            c = c.push(muted(format!("sent back {}×", j.feedback.len())).size(11.5));
        }
        let with_open = |r: iced::widget::Row<'a, Msg>| match j.worker.clone() {
            Some(w) => r.push(small("Open", "ghost", Msg::OpenJob(w))),
            None => r,
        };
        let actions: Element<Msg> = match j.column {
            Col::Backlog => row![small("Remove", "ghost", Msg::DeleteJob(j.id.clone()))].into(),
            Col::Doing => with_open(row![].spacing(4)).push(small("Stop", "ghost", Msg::DeleteJob(j.id.clone()))).into(),
            Col::Review => {
                let fb = self.feedback.get(&j.id).map(String::as_str).unwrap_or("");
                let id = j.id.clone();
                column![
                    with_open(row![small("Approve", "primary", Msg::ApproveJob(j.id.clone()))].spacing(4)),
                    text_input("What should change?", fb)
                        .on_input(move |s| Msg::Feedback(id.clone(), s))
                        .on_submit(Msg::SendBack(j.id.clone()))
                        .size(12.5)
                        .style(input_style),
                    small("Send back", "", Msg::SendBack(j.id.clone())),
                ]
                .spacing(6)
                .into()
            }
            Col::Done => with_open(row![]).into(),
        };
        c = c.push(actions);
        let border = match j.column {
            Col::Review if j.failed => RED,
            Col::Review => ORANGE,
            _ => BORDER,
        };
        container(c).padding(10).width(Length::Fill).style(panel(PANEL2, border)).into()
    }

    fn board_view<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let add = container(
            column![
                row![
                    text_input("New job: a short title", &self.job_title).on_input(Msg::JobTitle).on_submit(Msg::AddJob).size(14).style(input_style),
                    small("Add to backlog", "primary", Msg::AddJob),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text_editor(&self.job_prompt)
                    .placeholder(format!("Instructions for the sub-agent (optional). Or just tell {} in Chat.", c.name))
                    .on_action(Msg::JobPrompt)
                    .height(64)
                    .padding(8)
                    .style(editor_style),
            ]
            .spacing(6),
        )
        .padding([10, 14]);
        let limit = self.app.settings().crew_max_subagents;
        let mut cols = row![].spacing(10).height(Length::Fill);
        for col in Col::ALL {
            let mut jobs: Vec<&Job> = self.crew_jobs(&c.id).filter(|j| j.column == col).collect();
            jobs.sort_by_key(|j| std::cmp::Reverse(j.finished_at.or(j.started_at).unwrap_or(j.created_at)));
            if col == Col::Backlog {
                jobs.reverse();
            }
            let title = match col {
                Col::Doing => format!("{} ({}/{limit})", col.label(), jobs.len()),
                _ => format!("{} ({})", col.label(), jobs.len()),
            };
            let mut list = Column::new().spacing(8);
            for j in jobs {
                list = list.push(self.job_card(j));
            }
            cols = cols.push(
                container(column![text(title).font(BOLD).size(13.5).color(if col == Col::Review { ORANGE } else { MUTED }), scrollable(list).height(Length::Fill)].spacing(8))
                    .padding(8)
                    .width(Length::FillPortion(1))
                    .height(Length::Fill)
                    .style(panel(PANEL, BORDER)),
            );
        }
        column![add, container(cols).padding([0, 14]).height(Length::Fill), space().height(10)].into()
    }

    fn report_view<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let jobs: Vec<&Job> = self.crew_jobs(&c.id).collect();
        let n = |col| jobs.iter().filter(|j| j.column == col).count();
        let stat = |label: &'static str, v: usize, color: Color| {
            container(column![text(v.to_string()).font(BOLD).size(24).color(color), muted(label).size(12.5)].spacing(2))
                .padding([10, 16])
                .style(panel(PANEL, BORDER))
        };
        let week = chrono::Utc::now() - chrono::Duration::days(7);
        let section = |title: String, items: Vec<&'a Job>, results: bool| -> Element<'a, Msg> {
            let mut col = column![text(title).font(BOLD).size(15)].spacing(6);
            if items.is_empty() {
                col = col.push(muted("Nothing.").size(13));
            }
            for j in items {
                let when = j.finished_at.or(j.started_at).unwrap_or(j.created_at).with_timezone(&chrono::Local).format("%a %H:%M");
                let mut line = column![row![text(&j.title).size(14), muted(when.to_string()).size(12)].spacing(8).align_y(Alignment::Center)].spacing(2);
                if results && !j.result.is_empty() {
                    line = line.push(muted(shorten(&j.result, 240)).size(12.5));
                }
                col = col.push(line);
            }
            col.into()
        };
        let pick = |col: Col| -> Vec<&'a Job> { jobs.iter().copied().filter(|j| j.column == col).collect() };
        let done: Vec<&Job> = jobs.iter().copied().filter(|j| j.column == Col::Done && j.finished_at.is_some_and(|t| t > week)).collect();
        let body = column![
            row![
                stat("working", n(Col::Doing), BLUE),
                stat("to review", n(Col::Review), ORANGE),
                stat("queued", n(Col::Backlog), MUTED),
                stat("done", n(Col::Done), GREEN),
                space().width(Length::Fill),
                small(&"Ask for a written report", "", Msg::AskReport),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            section("Waiting for your review".into(), pick(Col::Review), true),
            section("Working on".into(), pick(Col::Doing), false),
            section("Done in the last 7 days".into(), done, true),
            section("Up next".into(), pick(Col::Backlog), false),
        ]
        .spacing(18)
        .max_width(900);
        scrollable(container(body).padding(20).center_x(Length::Fill)).height(Length::Fill).into()
    }

    fn memory_view<'a>(&'a self, c: &'a Crew) -> Element<'a, Msg> {
        let (shown, text_) = match &self.memory {
            Some((id, t)) => (id.as_str(), t.as_str()),
            None => (c.id.as_str(), ""),
        };
        let whose = self.crews.iter().find(|x| x.id == shown).map(|x| x.name.as_str()).unwrap_or("");
        let mut others = row![muted("Show:").size(12.5)].spacing(6).align_y(Alignment::Center);
        for x in &self.crews {
            let style = if x.id == shown { "" } else { "ghost" };
            others = others.push(button(text(&x.name).size(12.5)).padding([3, 9]).style(btn(style)).on_press(Msg::ShowMemory(x.id.clone())));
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
            container(text(text_).font(super::view::MONO).size(13)).padding(14).width(Length::Fill).style(panel(PANEL, BORDER)),
            row![
                small("Reload", "", Msg::ShowMemory(shown.to_string())),
                small("Open in editor", "ghost", Msg::Link(path.display().to_string())),
                muted(path.display().to_string()).size(11.5),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .max_width(900);
        scrollable(container(body).padding(20).center_x(Length::Fill)).height(Length::Fill).into()
    }

    /// Crew members in the sidebar.
    pub fn crew_cards(&self) -> Column<'_, Msg> {
        let mut list = Column::new().spacing(3);
        for c in &self.crews {
            let active = self.page == Page::Crew && self.crew_sel.as_ref() == Some(&c.id);
            let (status, scolor) = self.crew_status(c);
            let review = self.crew_jobs(&c.id).filter(|j| j.column == Col::Review).count();
            let ring = scolor == ORANGE;
            let mut top = row![avatar(&c.name, 22.0), text(&c.name).font(BOLD).size(14.5), muted(&c.preset).size(11)]
                .spacing(8)
                .align_y(Alignment::Center);
            top = top.push(space().width(Length::Fill));
            if review > 0 {
                top = top.push(
                    container(text(review.to_string()).size(11).font(BOLD).color(color!(0x111111))).padding([0, 6]).style(|_| container::Style {
                        background: Some(ACCENT.into()),
                        border: Border { radius: Radius::new(9), ..Border::default() },
                        ..container::Style::default()
                    }),
                );
            }
            let content = column![top, container(text(status).size(12.5).color(scolor)).padding(iced::Padding::ZERO.left(30))].spacing(3);
            list = list.push(
                button(content).width(Length::Fill).padding([8, 10]).on_press(Msg::OpenCrew(c.id.clone())).style(move |_, st| {
                    let hover = matches!(st, button::Status::Hovered);
                    button::Style {
                        background: Some(if active || hover { PANEL2 } else { Color::TRANSPARENT }.into()),
                        text_color: super::view::FG,
                        border: Border {
                            color: if ring { ORANGE } else if active { BORDER } else { Color::TRANSPARENT },
                            width: if ring { 1.5 } else { 1.0 },
                            radius: Radius::new(8),
                        },
                        ..button::Style::default()
                    }
                }),
            );
        }
        list
    }
}

/// Padding constant used next to the preset picker.
#[allow(non_upper_case_globals)]
const Padding8: [u16; 2] = [0, 8];
