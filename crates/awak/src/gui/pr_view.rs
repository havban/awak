//! A pull request beside the chat (prs.rs): a tab in the side panel next to
//! Outputs, opened from a PR link in the chat or in Outputs. It shows the
//! PR's state and checks, its files, and their diff as on GitHub; large
//! files start folded.

use iced::border::Radius;
use iced::widget::{Column, button, column, container, row, scrollable, space, text};
use iced::{Alignment, Border, Color, Element, Length, Padding, color};

use super::view::{BLUE, BOLD, BORDER, GREEN, MONO, MUTED, ORANGE, PANEL, PURPLE, RED, btn, muted, small};
use super::{Gui, Msg, pr_key};
use crate::prs::Kind;

/// A file this long (lines changed) starts folded.
const BIG: u64 = 400;
/// Lines shown before "Show all".
const SHOWN: usize = 600;
/// The panel's width with a pull request shown (Outputs keeps its own).
const WIDE: f32 = 600.0;

fn plus_minus<'a>(a: u64, d: u64, size: f32) -> Element<'a, Msg> {
    row![text(format!("+{a}")).size(size).color(GREEN), text(format!("−{d}")).size(size).color(RED)].spacing(5).into()
}

/// "web#412" for a pull request link.
fn short(url: &str) -> String {
    crate::review::parse_pr(url).map(|(r, n)| format!("{}#{n}", r.rsplit('/').next().unwrap_or(&r))).unwrap_or_else(|| url.to_string())
}

impl Gui {
    /// The side panel's tabs: Outputs, then each pull request opened, and ✕
    /// to close the panel.
    pub(super) fn panel_tabs(&self) -> Element<'_, Msg> {
        let tab = |label: String, on: bool, m: Msg| button(text(label).size(12.5)).padding([3, 8]).style(btn(if on { "" } else { "ghost" })).on_press(m);
        let mut r = row![tab("Outputs".into(), self.pr_tab.is_none(), Msg::PrTab(None))].spacing(2).align_y(Alignment::Center);
        for u in &self.pr_tabs {
            let on = self.pr_tab.as_deref() == Some(u.as_str());
            r = r.push(
                row![
                    tab(short(u), on, Msg::PrTab(Some(u.clone()))),
                    button(text("✕").size(10.5).color(MUTED)).padding([2, 4]).style(btn("ghost")).on_press(Msg::PrClose(u.clone())),
                ]
                .align_y(Alignment::Center),
            );
        }
        row![r.wrap(), space().width(Length::Fill), small("✕", "ghost", Msg::ToggleOutputs)].align_y(Alignment::Start).into()
    }

    /// A pull request's tab: its title, state, branches and checks, its
    /// files, then each file's diff.
    pub(super) fn pr_panel<'a>(&'a self, url: &'a str) -> Element<'a, Msg> {
        let mut col = column![
            self.panel_tabs(),
            row![
                space().width(Length::Fill),
                small("↻ Refresh", "ghost", Msg::PrRefresh(url.to_string())),
                small("Open in browser ↗", "ghost", Msg::OpenUrl(url.to_string())),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        match self.pr_info.get(url) {
            None => col = col.push(muted("Reading the pull request from GitHub…").size(13)),
            Some(Err(e)) => {
                col = col.push(text(format!("Could not read it from GitHub: {e}")).size(13).color(RED));
            }
            Some(Ok(p)) => {
                let (state, color) = match (p.state.as_str(), p.draft) {
                    ("merged", _) => ("Merged", PURPLE),
                    ("closed", _) => ("Closed", RED),
                    (_, true) => ("Draft", MUTED),
                    _ => ("Open", GREEN),
                };
                let mut facts = row![text(p.branch.clone()).font(MONO).size(12).color(BLUE), muted(format!("→ {}", p.base)).size(12)].spacing(6).align_y(Alignment::Center);
                if let Some((ok, bad, run)) = p.checks {
                    facts = facts.push(muted("· checks").size(12));
                    if ok > 0 {
                        facts = facts.push(text(format!("● {ok} passed")).size(12).color(GREEN));
                    }
                    if bad > 0 {
                        facts = facts.push(text(format!("● {bad} failed")).size(12).color(RED));
                    }
                    if run > 0 {
                        facts = facts.push(text(format!("● {run} running")).size(12).color(ORANGE));
                    }
                    if ok + bad + run == 0 {
                        facts = facts.push(muted("none").size(12));
                    }
                }
                facts = facts.push(muted(format!("· {} file{}", p.files, if p.files == 1 { "" } else { "s" })).size(12));
                col = col.push(
                    column![
                        row![
                            text(p.repo.clone()).font(BOLD).size(14),
                            muted(format!("#{}", p.number)).size(13),
                            text(state).size(12.5).color(color),
                            space().width(Length::Fill),
                            plus_minus(p.additions, p.deletions, 13.0),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        text(p.title.clone()).size(13.5),
                        facts.wrap(),
                    ]
                    .spacing(4),
                );
                let key = pr_key(p);
                col = match self.pr_files.get(&key) {
                    None => col.push(muted("Reading the files…").size(13)),
                    Some(Err(e)) => col.push(text(format!("Could not read the files: {e}")).size(13).color(RED)),
                    Some(Ok(list)) => {
                        // The files first, as a list; then their diffs.
                        let mut names = Column::new().spacing(1);
                        for f in list {
                            let (mark, c) = mark(&f.status);
                            names = names.push(
                                row![text(mark).font(BOLD).size(12).color(c), text(f.path.clone()).size(12.5).width(Length::Fill), plus_minus(f.additions, f.deletions, 11.5)]
                                    .spacing(6)
                                    .align_y(Alignment::Center),
                            );
                        }
                        let mut c = col.push(names);
                        for f in list {
                            c = c.push(self.file_view(&key, f));
                        }
                        c
                    }
                };
            }
        }
        container(scrollable(container(col).padding([12, 12])).height(Length::Fill))
            .width(WIDE)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    fn file_view<'a>(&'a self, pr: &str, f: &'a crate::prs::FileDiff) -> Element<'a, Msg> {
        let key = format!("{pr}:{}", f.path);
        let big = f.additions + f.deletions > BIG;
        let open = big == self.pr_toggled.contains(&key);
        let (m, mark_color) = mark(&f.status);
        let path = match &f.previous {
            Some(old) if f.status == "renamed" => format!("{old} → {}", f.path),
            _ => f.path.clone(),
        };
        let head = button(
            row![
                text(if open { "▾" } else { "▸" }).size(12).color(MUTED),
                text(m).font(BOLD).size(12).color(mark_color),
                text(path).font(MONO).size(12).width(Length::Fill),
                plus_minus(f.additions, f.deletions, 11.5),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([5, 8])
        .style(btn("ghost"))
        .on_press(Msg::PrFold(key.clone()));
        let mut col = column![head];
        if open {
            match &f.patch {
                None => col = col.push(container(muted("No preview: a binary file, or too large to show.").size(12)).padding([6, 12])),
                Some(patch) => {
                    let lines = crate::prs::lines(patch);
                    let all = self.pr_full.contains(&key);
                    let mut body = Column::new();
                    for l in lines.iter().take(if all { usize::MAX } else { SHOWN }) {
                        body = body.push(line_view(l));
                    }
                    col = col.push(body);
                    if !all && lines.len() > SHOWN {
                        let more = button(text(format!("Show all {} lines", lines.len())).size(12.5)).padding([3, 10]).style(btn("ghost")).on_press(Msg::PrFull(key));
                        col = col.push(container(more).padding([6, 10]));
                    }
                }
            }
        } else if big {
            col = col.push(container(muted(format!("Large diff ({} lines changed): click the file to show it.", f.additions + f.deletions)).size(12)).padding([2, 12]));
        }
        container(col)
            .width(Length::Fill)
            .style(|_| container::Style {
                border: Border { color: BORDER, width: 1.0, radius: Radius::new(6) },
                ..container::Style::default()
            })
            .into()
    }
}

fn mark(status: &str) -> (&'static str, Color) {
    match status {
        "added" => ("A", GREEN),
        "removed" => ("D", RED),
        "renamed" => ("R", BLUE),
        _ => ("M", ORANGE),
    }
}

fn line_view<'a>(l: &crate::prs::Line) -> Element<'a, Msg> {
    let (bg, fg, sign) = match l.kind {
        Kind::Added => (Some(color!(0x1d3527)), color!(0xd3f5dc), "+"),
        Kind::Removed => (Some(color!(0x3b2124)), color!(0xf7d4d6), "-"),
        Kind::Hunk => (Some(color!(0x1c2535)), BLUE, ""),
        Kind::Context => (None, color!(0xc9ced8), " "),
    };
    let num = |n: Option<u32>| text(n.map(|n| n.to_string()).unwrap_or_default()).font(MONO).size(11).color(MUTED).width(34).align_x(Alignment::End);
    let body = format!("{sign}{}", l.text.replace('\t', "    "));
    container(row![num(l.old), num(l.new), text(body).font(MONO).size(11.5).color(fg).width(Length::Fill)].spacing(8))
        .padding(Padding { top: 0.0, right: 6.0, bottom: 0.0, left: 2.0 })
        .width(Length::Fill)
        .style(move |_| container::Style { background: bg.map(|c: Color| c.into()), ..container::Style::default() })
        .into()
}
