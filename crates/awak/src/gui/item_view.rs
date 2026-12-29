//! A GitHub issue or a Jira ticket beside the chat (items.rs, jira.rs): a
//! tab in the side panel like a pull request's, opened from its link or a
//! ticket key in the chat. Its facts, its description and its comments
//! (newest last), each linked ticket or pull request one click away.

use iced::border::Radius;
use iced::widget::{Column, button, column, container, row, scrollable, space, text};
use iced::{Alignment, Border, Color, Element, Length};

use super::view::{FS_XS, BLUE, BOLD, BORDER, GREEN, MUTED, ORANGE, PANEL, PANEL2, PURPLE, RED, btn, hr, muted, panel, small};
use super::{Gui, Msg};
use crate::items::{Comment, Item, when};
use crate::jira::{Fail, Rel};

/// Comments shown before "Show all".
const SHOWN: usize = 10;

/// A status's color by its Jira category: to do, in progress, done.
fn category_color(c: &str) -> Color {
    match c {
        "done" => GREEN,
        "indeterminate" => BLUE,
        _ => MUTED,
    }
}

/// A Jenkins run's or stage's color by how it is going.
fn run_color(state: &str) -> Color {
    match state {
        "success" => GREEN,
        "failed" => RED,
        "unstable" => ORANGE,
        "running" => BLUE,
        _ => MUTED,
    }
}

/// A small rounded label.
fn pill<'a>(t: String, fg: Color, bg: Color) -> Element<'a, Msg> {
    container(text(t).size(FS_XS).color(fg)).padding([1, 7]).style(move |_| container::Style {
        background: Some(bg.into()),
        border: Border { color: fg.scale_alpha(0.5), width: 1.0, radius: Radius::new(9) },
        ..container::Style::default()
    })
    .into()
}

fn fact<'a>(name: &'static str, value: Element<'a, Msg>) -> Element<'a, Msg> {
    row![muted(name).size(12).width(78), value].spacing(6).align_y(Alignment::Center).into()
}

fn hex(c: &str) -> Color {
    let n = u32::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0x8d94a3);
    Color::from_rgb8((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

impl Gui {
    /// The tab for an item's link: a pull request, an issue or a ticket.
    pub(super) fn item_panel<'a>(&'a self, url: &'a str) -> Element<'a, Msg> {
        match Item::parse(url, &self.item_sites()) {
            Some(Item::Jenkins { .. }) => self.jenkins_panel(url),
            Some(Item::Issue { .. }) => self.issue_panel(url),
            Some(Item::Ticket { key, .. }) => self.ticket_panel(url, key),
            _ => self.pr_panel(url),
        }
    }

    /// The panel around a tab's body, as wide as a pull request's.
    fn item_frame<'a>(&'a self, url: &'a str, body: Column<'a, Msg>) -> Element<'a, Msg> {
        let col = column![
            self.panel_tabs(),
            row![space().width(Length::Fill), small("↻ Refresh", "ghost", Msg::ItemRefresh(url.to_string())), small("Open in browser ↗", "ghost", Msg::OpenUrl(url.to_string()))]
                .spacing(4)
                .align_y(Alignment::Center),
            body,
        ]
        .spacing(8);
        container(scrollable(container(col).padding([12, 12])).height(Length::Fill))
            .width(self.side_w(true))
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// Markdown as rich text: links (and ticket keys) open as in a chat.
    fn md<'a>(&self, md: &str) -> Element<'a, Msg> {
        let site = self.jira_site();
        let spans: Vec<iced::widget::text::Span<'a, String>> = super::rich::pieces(md, site.as_deref())
            .into_iter()
            .map(|(t, sty, link)| {
                let mut s = iced::widget::span(t);
                if let Some(st) = sty {
                    let f = super::rich::format(&st, &self.theme);
                    if let Some(c) = f.color {
                        s = s.color(c);
                    }
                    if let Some(font) = f.font {
                        s = s.font(font);
                    }
                }
                if let Some(u) = link {
                    s = s.underline(true).link(u);
                }
                s
            })
            .collect();
        iced::widget::rich_text(spans).on_link_click(Msg::LinkOpen).size(13.5).width(Length::Fill).into()
    }

    /// Comments, oldest first: the newest `SHOWN`, or all.
    fn comments<'a>(&self, url: &str, list: &[Comment], total: usize) -> Column<'a, Msg> {
        let mut col = column![text(format!("Comments ({total})")).font(BOLD).size(13)].spacing(8);
        if list.is_empty() {
            return col.push(muted("None yet.").size(12.5));
        }
        let all = self.all_comments.contains(url);
        let skip = if all { 0 } else { list.len().saturating_sub(SHOWN) };
        if skip > 0 || total > list.len() {
            let older = total - list.len() + skip;
            let mut r = row![muted(format!("{older} older not shown")).size(12)].spacing(8).align_y(Alignment::Center);
            if skip > 0 {
                r = r.push(button(text(format!("Show all {}", list.len())).size(12)).padding([2, 8]).style(btn("ghost")).on_press(Msg::AllComments(url.to_string())));
            }
            col = col.push(r);
        }
        for c in &list[skip..] {
            col = col.push(
                container(column![row![text(c.author.clone()).font(BOLD).size(12.5), muted(when(&c.created)).size(FS_XS)].spacing(8), self.md(&c.body)].spacing(4))
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(panel(PANEL2, BORDER)),
            );
        }
        col
    }

    /// A ticket it names (parent, sub-task, linked): opens in a new tab.
    fn rel<'a>(&self, site: &str, r: &Rel) -> Element<'a, Msg> {
        let url = format!("{site}/browse/{}", r.key);
        button(
            row![
                text(r.key.clone()).size(12.5).color(BLUE),
                text(crate::app::shorten(&r.summary, 60)).size(12.5).width(Length::Fill),
                text(r.status.clone()).size(FS_XS).color(category_color(&r.category)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([3, 6])
        .style(btn("ghost"))
        .on_press(Msg::ItemShow(url))
        .into()
    }

    /// A Jira ticket: its key, type, status, people, labels, parent,
    /// sub-tasks and links, pull requests, description, comments.
    fn ticket_panel<'a>(&'a self, url: &'a str, key: String) -> Element<'a, Msg> {
        let mut col = Column::new().spacing(10);
        match self.ticket_info.get(url) {
            None => col = col.push(muted(format!("Reading {key} from Jira…")).size(13)),
            Some(Err(e)) => {
                let setup = matches!(e, Fail::NoToken { .. } | Fail::OtherSite { .. } | Fail::Status { code: 401 | 403, .. });
                col = col.push(text(e.to_string()).size(13).color(if setup { ORANGE } else { RED }));
                if setup {
                    col = col.push(
                        column![
                            muted("awak reads tickets with your Jira token from the environment (JIRA_TOKEN), and your login and site from JIRA_USER and JIRA_URL or Settings → Jira. It never stores the token.").size(12.5),
                            row![small("Jira settings", "primary", Msg::JiraSettings), small("Open in browser ↗", "", Msg::OpenUrl(url.to_string()))].spacing(8),
                        ]
                        .spacing(8),
                    );
                }
            }
            Some(Ok(t)) => {
                let mut head = row![].spacing(8).align_y(Alignment::Center);
                if !t.kind.is_empty() {
                    head = head.push(pill(t.kind.clone(), MUTED, PANEL2));
                }
                head = head.push(text(t.key.clone()).font(BOLD).size(14));
                if !t.status.is_empty() {
                    let c = category_color(&t.category);
                    head = head.push(pill(t.status.clone(), c, c.scale_alpha(0.12)));
                }
                col = col.push(column![head.wrap(), text(t.summary.clone()).font(BOLD).size(15)].spacing(6));
                let mut facts = Column::new().spacing(4);
                if !t.priority.is_empty() {
                    facts = facts.push(fact("Priority", text(t.priority.clone()).size(12.5).into()));
                }
                facts = facts.push(fact("Assignee", text(t.assignee.clone()).size(12.5).into()));
                if !t.reporter.is_empty() {
                    facts = facts.push(fact("Reporter", text(t.reporter.clone()).size(12.5).into()));
                }
                if !t.labels.is_empty() {
                    let mut r = row![].spacing(4);
                    for l in &t.labels {
                        r = r.push(pill(l.clone(), BLUE, PANEL2));
                    }
                    facts = facts.push(fact("Labels", r.wrap().into()));
                }
                if !t.fix_versions.is_empty() {
                    facts = facts.push(fact("Fix version", text(t.fix_versions.join(", ")).size(12.5).into()));
                }
                facts = facts.push(fact("Updated", muted(format!("{} (created {})", when(&t.updated), when(&t.created))).size(12).into()));
                col = col.push(facts);
                if let Some(p) = &t.parent {
                    col = col.push(column![muted(if p.kind.is_empty() { "Parent".to_string() } else { format!("Parent · {}", p.kind) }).size(12), self.rel(&t.site, p)].spacing(2));
                }
                if !t.subtasks.is_empty() {
                    let mut c = column![muted(format!("Sub-tasks ({})", t.subtasks.len())).size(12)].spacing(2);
                    for r in &t.subtasks {
                        c = c.push(self.rel(&t.site, r));
                    }
                    col = col.push(c);
                }
                if !t.links.is_empty() {
                    let mut c = column![muted("Linked").size(12)].spacing(2);
                    let mut last = "";
                    for r in &t.links {
                        if r.relation != last {
                            c = c.push(text(r.relation.clone()).size(FS_XS).color(MUTED));
                            last = &r.relation;
                        }
                        c = c.push(self.rel(&t.site, r));
                    }
                    col = col.push(c);
                }
                if !t.prs.is_empty() {
                    let mut c = column![muted("Pull requests").size(12)].spacing(2);
                    for p in &t.prs {
                        let color = match p.status.as_str() {
                            "MERGED" => PURPLE,
                            "DECLINED" => RED,
                            _ => GREEN,
                        };
                        let short = Item::parse(&p.url, &[]).map(|i| i.short()).unwrap_or_else(|| p.url.clone());
                        c = c.push(
                            button(row![text(short).size(12.5).color(BLUE), text(crate::app::shorten(&p.name, 56)).size(12.5).width(Length::Fill), text(p.status.to_lowercase()).size(FS_XS).color(color)].spacing(8))
                                .width(Length::Fill)
                                .padding([3, 6])
                                .style(btn("ghost"))
                                .on_press(Msg::LinkOpen(p.url.clone())),
                        );
                    }
                    col = col.push(c);
                }
                col = col.push(hr());
                col = col.push(if t.description.trim().is_empty() { muted("No description.").size(12.5).into() } else { self.md(&t.description) });
                col = col.push(hr());
                col = col.push(self.comments(url, &t.comments, t.comments_total));
            }
        }
        self.item_frame(url, col)
    }

    /// A Jenkins run: its result, what it was started with, its stages and
    /// the end of its log; or a job's newest runs, a folder's jobs.
    fn jenkins_panel<'a>(&'a self, url: &'a str) -> Element<'a, Msg> {
        use crate::jenkins_page::{Page, took};
        let mut col = Column::new().spacing(10);
        let ago = |t: i64| chrono::DateTime::from_timestamp_millis(t).map(|t| t.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).unwrap_or_default();
        // A run or job in a list: opens in a tab of its own.
        let line = |state: &str, name: String, right: String, to: &str| {
            button(row![text("●").size(9).color(run_color(state)), text(name).size(12.5).color(BLUE).width(Length::Fill), muted(right).size(FS_XS)].spacing(8).align_y(Alignment::Center))
                .width(Length::Fill)
                .padding([3, 6])
                .style(btn("ghost"))
                .on_press(Msg::ItemShow(to.to_string()))
        };
        if let Some(why) = self.jenkins_stale.get(url) {
            col = col.push(text(why.clone()).size(12.5).color(ORANGE));
        }
        match self.jenkins_info.get(url) {
            None => col = col.push(muted("Reading it from Jenkins…").size(13)),
            Some(Err(m)) => {
                col = col.push(text(m.message.clone()).size(13).color(if m.setup { ORANGE } else { RED }));
                if m.setup {
                    col = col.push(muted("awak signs in with JENKINS_USER and JENKINS_TOKEN from the environment it runs in, and only at the Jenkins in JENKINS_URL (that not set: the one your review job is on). It stores no token.").size(12.5));
                    col = col.push(small("Jenkins settings", "primary", Msg::JenkinsSettings));
                }
            }
            Some(Ok(Page::Job(j))) => {
                col = col.push(text(j.name.clone()).font(BOLD).size(15));
                if !j.description.is_empty() {
                    col = col.push(text(j.description.clone()).size(12.5));
                }
                if !j.jobs.is_empty() {
                    let mut c = column![muted(format!("Jobs ({})", j.jobs.len())).size(12)].spacing(2);
                    for (name, to, state) in &j.jobs {
                        c = c.push(line(state, name.clone(), state.clone(), to));
                    }
                    col = col.push(c);
                }
                if !j.runs.is_empty() {
                    let mut c = column![muted("Newest runs").size(12)].spacing(2);
                    for r in &j.runs {
                        c = c.push(line(&r.state, format!("#{} · {}", r.url.rsplit('/').next().unwrap_or(""), r.state), format!("{} · {}", ago(r.started), took(r.ms)), &r.url));
                    }
                    col = col.push(c);
                } else if j.jobs.is_empty() {
                    col = col.push(muted("No runs yet.").size(12.5));
                }
            }
            Some(Ok(Page::Run(r))) => {
                let running = r.head.state == "running";
                let c = run_color(&r.head.state);
                let mut time = format!("{} · {}", ago(r.head.started), took(r.head.ms));
                if running && r.expected_ms > 0 {
                    time.push_str(&format!(" of about {}", took(r.expected_ms)));
                }
                let mut h = row![pill(r.head.state.clone(), c, c.scale_alpha(0.12)), muted(time).size(12)].spacing(8).align_y(Alignment::Center);
                if running {
                    if self.jenkins_stop.as_deref() == Some(url) {
                        h = h.push(text("Stop this run?").size(12.5)).push(small("Stop it", "danger", Msg::JenkinsStop(url.to_string(), true))).push(small("Keep it", "ghost", Msg::JenkinsStop(url.to_string(), false)));
                    } else {
                        h = h.push(small("Stop run", "", Msg::JenkinsAskStop(url.to_string())));
                    }
                }
                col = col.push(column![text(r.head.name.clone()).font(BOLD).size(15), h.wrap()].spacing(6));
                let mut facts = Column::new().spacing(4);
                if !r.causes.is_empty() {
                    facts = facts.push(fact("Started", text(r.causes.join("; ")).size(12.5).into()));
                }
                if let Some((failed, all)) = r.tests {
                    facts = facts.push(fact("Tests", text(format!("{failed} failed of {all}")).size(12.5).color(if failed > 0 { RED } else { GREEN }).into()));
                }
                let mut links = row![button(text("All its runs").size(12.5).color(BLUE)).padding([1, 4]).style(btn("ghost")).on_press(Msg::ItemShow(r.job.clone()))].spacing(4);
                for p in &r.prs {
                    let short = Item::parse(p, &[]).map(|x| x.short()).unwrap_or_else(|| p.clone());
                    links = links.push(button(text(short).size(12.5).color(BLUE)).padding([1, 4]).style(btn("ghost")).on_press(Msg::LinkOpen(p.clone())));
                }
                facts = facts.push(fact("See also", links.wrap().into()));
                col = col.push(facts);
                if !r.description.is_empty() {
                    col = col.push(text(r.description.clone()).size(12.5));
                }
                if !r.stages.is_empty() {
                    let mut c = column![muted("Stages").size(12)].spacing(3);
                    for g in &r.stages {
                        let right = match g.state.as_str() {
                            "success" => took(g.ms),
                            "skipped" => "skipped".into(),
                            s => format!("{s} · {}", took(g.ms)),
                        };
                        c = c.push(row![text("●").size(9).color(run_color(&g.state)), text(g.name.clone()).size(12.5).width(Length::Fill), muted(right).size(FS_XS)].spacing(8).align_y(Alignment::Center));
                    }
                    col = col.push(c);
                }
                // Folded: a job can take many, some of them long.
                let shown = self.all_comments.contains(url);
                if !r.params.is_empty() || !r.artifacts.is_empty() {
                    if shown {
                        let mut c = Column::new().spacing(4);
                        for (k, v) in &r.params {
                            c = c.push(column![muted(k.clone()).size(12), text(if v.is_empty() { "(empty)".to_string() } else { v.clone() }).size(12).font(iced::Font::MONOSPACE)]);
                        }
                        for (n, u) in &r.artifacts {
                            c = c.push(button(text(format!("{n} ↗")).size(12.5).color(BLUE)).padding([1, 4]).style(btn("ghost")).on_press(Msg::OpenUrl(u.clone())));
                        }
                        col = col.push(c);
                    } else {
                        col = col.push(small("Show parameters and files", "ghost", Msg::AllComments(url.to_string())));
                    }
                }
                col = col.push(hr());
                let mut h = row![text("Log").font(BOLD).size(13)].spacing(8).align_y(Alignment::Center);
                if r.log_cut {
                    h = h.push(muted("its end only").size(12));
                    if !self.jenkins_more.contains(url) {
                        h = h.push(small("Show more", "ghost", Msg::JenkinsMore(url.to_string())));
                    }
                }
                h = h.push(small("Copy", "ghost", Msg::Copy(r.log.clone())));
                col = col.push(h);
                col = col.push(match &r.log_error {
                    Some(e) => Element::from(muted(e.clone()).size(12.5)),
                    None => container(
                        scrollable(container(text(if r.log.is_empty() { "Nothing written yet." } else { &r.log }).size(12).font(iced::Font::MONOSPACE).width(Length::Fill)).padding([8, 10]))
                            .height(420)
                            .anchor_bottom(),
                    )
                    .width(Length::Fill)
                    .style(panel(PANEL2, BORDER))
                    .into(),
                });
            }
        }
        self.item_frame(url, col)
    }

    /// A GitHub issue: its state, labels, people, linked pull requests,
    /// body and comments.
    fn issue_panel<'a>(&'a self, url: &'a str) -> Element<'a, Msg> {
        let mut col = Column::new().spacing(10);
        match self.issue_info.get(url) {
            None => col = col.push(muted("Reading the issue from GitHub…").size(13)),
            Some(Err(e)) => col = col.push(text(format!("Could not read it from GitHub: {e}")).size(13).color(RED)),
            Some(Ok(i)) => {
                let (state, color) = match (i.state.as_str(), i.reason.as_str()) {
                    ("open", _) => ("Open".to_string(), GREEN),
                    (_, "not_planned") => ("Closed · not planned".to_string(), MUTED),
                    (_, "duplicate") => ("Closed · duplicate".to_string(), MUTED),
                    _ => ("Closed".to_string(), PURPLE),
                };
                col = col.push(
                    column![
                        row![text(i.repo.clone()).font(BOLD).size(14), muted(format!("#{}", i.number)).size(13), pill(state, color, color.scale_alpha(0.12))].spacing(8).align_y(Alignment::Center),
                        text(i.title.clone()).font(BOLD).size(15),
                    ]
                    .spacing(6),
                );
                let mut facts = Column::new().spacing(4);
                facts = facts.push(fact("Opened by", text(format!("{} · {}", i.author, when(&i.created))).size(12.5).into()));
                facts = facts.push(fact("Assignees", text(if i.assignees.is_empty() { "None".to_string() } else { i.assignees.join(", ") }).size(12.5).into()));
                if !i.labels.is_empty() {
                    let mut r = row![].spacing(4);
                    for l in &i.labels {
                        let c = hex(&l.color);
                        r = r.push(pill(l.name.clone(), Color { a: 1.0, ..c }, c.scale_alpha(0.18)));
                    }
                    facts = facts.push(fact("Labels", r.wrap().into()));
                }
                facts = facts.push(fact("Updated", muted(when(&i.updated)).size(12).into()));
                col = col.push(facts);
                if !i.prs.is_empty() {
                    let mut c = column![muted("Linked pull requests").size(12)].spacing(2);
                    for p in &i.prs {
                        let short = Item::parse(p, &[]).map(|x| x.short()).unwrap_or_else(|| p.clone());
                        c = c.push(button(text(short).size(12.5).color(BLUE)).padding([3, 6]).style(btn("ghost")).on_press(Msg::LinkOpen(p.clone())));
                    }
                    col = col.push(c);
                }
                col = col.push(hr());
                col = col.push(if i.body.trim().is_empty() { muted("No description.").size(12.5).into() } else { self.md(&i.body) });
                col = col.push(hr());
                col = col.push(self.comments(url, &i.comments, i.comments_total));
            }
        }
        self.item_frame(url, col)
    }
}
