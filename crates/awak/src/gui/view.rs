//! Drawing: sidebar, chat, terminal, forms, toasts.

use iced::border::Radius;
use iced::font::Weight;
use iced::widget::{
    Column, button, column, container, markdown, mouse_area, pick_list, progress_bar, radio, row, rule, scrollable, space, stack, svg,
    text, text_editor, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding, Theme, color, keyboard};

use super::log::{ChatLog, Item, tool_summary};
use super::{Choice, Gui, Msg, Page, SettingsField, WsChoice, modes};
use crate::app::{Kind, Status, Workspace};

pub const LOG_ID: &str = "chat-log";
/// The message box, focused again after a completion is picked.
pub(super) const COMPOSER_ID: &str = "composer";
pub(super) const SEARCH_ID: &str = "chat-search";
pub(super) const JOB_PROMPT_ID: &str = "job-prompt";
pub(super) const TITLE_ID: &str = "chat-title";
pub(super) const JOB_TITLE_ID: &str = "job-title";
pub(super) const JOB_TITLE_DIALOG_ID: &str = "job-title-dialog";

pub(super) const BG: Color = color!(0x16181d);
pub(super) const PANEL: Color = color!(0x1c1f26);
pub(super) const PANEL2: Color = color!(0x252933);
pub(super) const BORDER: Color = color!(0x323744);
/// Edges of things you type in or pick from (inputs, pick lists, check
/// boxes): at least 3:1 against the page and the panels (WCAG 1.4.11).
/// BORDER stays for decorative card edges.
pub(super) const INPUT_BORDER: Color = color!(0x646d82);
/// A stopped chat's dot: dim, yet 3:1 against the sidebar.
pub(super) const STOPPED: Color = color!(0x6b7385);
pub(super) const FG: Color = color!(0xe3e6ec);
pub(super) const MUTED: Color = color!(0x8d94a3);
pub(super) const ACCENT: Color = color!(0xe8a15c);
pub(super) const BLUE: Color = color!(0x7fb5ff);
pub(super) const GREEN: Color = color!(0x6fcf8e);
pub(super) const ORANGE: Color = color!(0xf0a04b);
pub(super) const RED: Color = color!(0xf07272);
pub(super) const PURPLE: Color = color!(0xb99cff);

/// The type scale: no text smaller than FS_XS.
pub(super) const FS_XS: f32 = 12.0;
pub(super) const FS_SM: f32 = 12.5;
pub(super) const FS_MD: f32 = 14.0;
pub(super) const FS_LG: f32 = 16.0;
pub(super) const FS_XL: f32 = 20.0;

/// macOS's own interface font has no bold the text library finds: it fell
/// back to Menlo, a typewriter face. Helvetica Neue comes with macOS.
#[cfg(target_os = "macos")]
pub(super) const BOLD: Font = Font { weight: Weight::Bold, family: iced::font::Family::Name("Helvetica Neue"), ..Font::DEFAULT };
#[cfg(not(target_os = "macos"))]
pub(super) const BOLD: Font = Font { weight: Weight::Bold, ..Font::DEFAULT };
pub(super) const MONO: Font = Font::MONOSPACE;

pub fn theme() -> Theme {
    Theme::custom(
        "awak",
        iced::theme::Palette { background: BG, text: FG, primary: ACCENT, success: GREEN, warning: ORANGE, danger: RED },
    )
}

/// A connection's state by shape too, not only by colour: ✓ fine, !
/// a problem, ○ not known or off.
fn mark(c: Color) -> &'static str {
    if c == GREEN {
        "✓"
    } else if c == RED {
        "!"
    } else {
        "○"
    }
}

fn status_color(s: Status) -> Color {
    match s {
        Status::Idle => GREEN,
        Status::Working => BLUE,
        Status::Waiting => ORANGE,
        Status::Error => RED,
        Status::Stopped => STOPPED,
    }
}

fn status_label(w: &Workspace) -> &'static str {
    match w.status {
        Status::Waiting if w.pending.first().is_some_and(|p| p["tool_name"] == "AskUserQuestion") => "has a question",
        Status::Waiting if !w.pending.is_empty() => "needs permission",
        Status::Waiting => "needs you",
        Status::Idle | Status::Stopped if w.watching.is_some() => "watching",
        Status::Idle => "idle",
        Status::Working => "working",
        Status::Error => "error",
        Status::Stopped => "stopped",
    }
}

fn dot<'a>(s: Status) -> Element<'a, Msg> {
    container(space().width(9).height(9))
        .style(move |_| container::Style {
            background: Some(status_color(s).into()),
            border: Border { radius: Radius::new(5), ..Border::default() },
            ..container::Style::default()
        })
        .into()
}

fn logo<'a>(size: f32) -> Element<'a, Msg> {
    svg(svg::Handle::from_memory(crate::icon::SVG)).width(size).height(size).into()
}

pub(super) fn muted<'a>(s: impl text::IntoFragment<'a>) -> text::Text<'a> {
    text(s).size(FS_SM).color(MUTED)
}

pub(super) fn panel(bg: Color, border: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        border: Border { color: border, width: 1.0, radius: Radius::new(8) },
        text_color: Some(FG),
        ..container::Style::default()
    }
}

pub(super) fn btn(kind: &'static str) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hover = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        // Resting, hovered, pressed (a shade darker than hovered).
        let pick = |rest: Color, h: Color, p: Color| if pressed { p } else if hover { h } else { rest };
        let (bg, fg, border) = match kind {
            "primary" => (pick(ACCENT, color!(0xf0b274), color!(0xcf8a48)), color!(0x1a1206), ACCENT),
            "danger" => (pick(PANEL2, color!(0x3a1d1d), color!(0x2c1616)), RED, color!(0x6b2b2b)),
            // Quiet, but still a button: a faint edge at rest.
            "ghost" => (pick(Color::TRANSPARENT, PANEL2, color!(0x20232b)), FG, Color { a: 0.8, ..BORDER }),
            // A line that can be clicked: no edge.
            "bare" => (pick(Color::TRANSPARENT, PANEL2, color!(0x20232b)), FG, Color::TRANSPARENT),
            _ => (pick(PANEL2, color!(0x2e3340), color!(0x22262f)), FG, BORDER),
        };
        if matches!(status, button::Status::Disabled) {
            // Plainly not clickable: no colour, muted words.
            let bg = if kind == "ghost" { Color::TRANSPARENT } else { PANEL2 };
            return button::Style {
                background: Some(Background::Color(bg)),
                text_color: MUTED,
                border: Border { color: Color { a: 0.8, ..BORDER }, width: 1.0, radius: Radius::new(7) },
                ..button::Style::default()
            };
        }
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border { color: border, width: 1.0, radius: Radius::new(7) },
            ..button::Style::default()
        }
    }
}

pub(super) const REVIEW_BOX_ID: &str = "review-box";

/// A messenger's tick: one (with Claude) or two overlapping (read).
fn ticks<'a>(double: bool, color: Color) -> Element<'a, Msg> {
    const ONE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 11"><path d="M1.5 6l3 3 7-7.5" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
    const TWO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 11"><path d="M1 6l3 3 7-7.5M6.5 8.3l.7.7 7-7.5" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#;
    iced::widget::svg(iced::widget::svg::Handle::from_memory(if double { TWO } else { ONE }))
        .width(16)
        .height(11)
        .style(move |_, _| iced::widget::svg::Style { color: Some(color) })
        .into()
}

/// Where a chat's Remote Control stands: its dot's color, a word, and what
/// to do.
fn rc_state(w: &Workspace) -> (Color, &'static str, &'static str) {
    let running = !matches!(w.status, Status::Stopped | Status::Error);
    match (&w.remote_url, running) {
        (Some(_), true) => (GREEN, "Connected", "Open it in the Claude app or at claude.ai/code; a click opens it."),
        (None, true) => (ORANGE, "Connecting", "Claude is starting Remote Control."),
        _ => (MUTED, "Not running", "It starts again with your next message."),
    }
}
pub(super) const PROMPTS_FILTER_ID: &str = "prompts-filter";

/// The id of a message in the chat log (its container), to scroll to it.
/// The inbox's persona.
const CONCIERGE: &str = "Concierge";

/// The inbox chat (awak's own): shown as the Concierge.
/// The inbox chat, whether or not it checks Slack and Teams (then it is a
/// review chat too).
fn is_concierge(w: &Workspace) -> bool {
    crate::review::is_inbox(w)
}

/// The Concierge's face (avatar.rs), round.
fn concierge_avatar<'a>(size: f32) -> Element<'a, Msg> {
    let handle = iced::widget::svg::Handle::from_memory(crate::avatar::concierge_svg().into_bytes());
    iced::widget::svg(handle).width(size).height(size).into()
}

fn item_id(i: usize) -> iced::widget::Id {
    iced::widget::Id::from(format!("chat-item-{i}"))
}

/// Scrolls the chat log so message `i` is near the top. The log's layout
/// is unscrolled during an operation, so the message's place in it is its
/// top less the content's.
pub(super) fn scroll_to_item(i: usize) -> iced::Task<Msg> {
    use iced::advanced::widget::operation::{Operation, Outcome, scrollable::AbsoluteOffset};
    use iced::{Rectangle, Vector};
    struct Find {
        item: iced::widget::Id,
        log: iced::widget::Id,
        content: Option<f32>,
        at: Option<f32>,
    }
    impl Operation for Find {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
            if id == Some(&self.item) {
                self.at = Some(bounds.y);
            }
        }
        fn scrollable(&mut self, id: Option<&iced::widget::Id>, _b: Rectangle, content: Rectangle, _t: Vector, _s: &mut dyn iced::advanced::widget::operation::Scrollable) {
            if id == Some(&self.log) {
                self.content = Some(content.y);
            }
        }
        fn finish(&self) -> Outcome<()> {
            match (self.content, self.at) {
                (Some(c), Some(a)) => Outcome::Chain(Box::new(iced::advanced::widget::operation::scrollable::scroll_to(
                    self.log.clone(),
                    AbsoluteOffset { x: None, y: Some((a - c - 12.0).max(0.0)) },
                ))),
                _ => Outcome::None,
            }
        }
    }
    iced::advanced::widget::operate(Find { item: item_id(i), log: iced::widget::Id::new(LOG_ID), content: None, at: None }).discard()
}

/// awak's own chats under Reviews: the Concierge (the inbox) and the daily
/// log, not one review's. A review's chat whose review is gone is not one.
pub(super) fn own_review_chat(w: &Workspace, reviews: &[crate::review::Review]) -> bool {
    w.review
        && !w.archived
        && (w.name == crate::review::LOG_CHAT || w.name == crate::review::INBOX_CHAT)
        && !reviews.iter().any(|r| r.workspace.as_deref() == Some(&w.id) && !r.dismissed)
}

/// An icon-only button: 28×28 (an easy target), its name on hover.
pub(super) fn icon_btn<'a>(icon: &'a str, hint: impl text::IntoFragment<'a>, msg: Msg) -> Element<'a, Msg> {
    tip(button(container(text(icon).size(13)).center(Length::Fill)).width(28).height(28).padding(0).style(btn("ghost")).on_press(msg), hint)
}

pub(super) fn small<'a>(label: &'a str, kind: &'static str, msg: Msg) -> button::Button<'a, Msg> {
    button(text(label).size(13)).padding([5, 10]).style(btn(kind)).on_press(msg)
}

pub(super) fn input_style(_: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: PANEL2.into(),
        border: Border { color: if focused { BLUE } else { INPUT_BORDER }, width: 1.0, radius: Radius::new(7) },
        icon: MUTED,
        placeholder: MUTED,
        value: FG,
        selection: color!(0x4a5268),
    }
}

/// The model menu's entry for typing one.
pub(super) const OTHER_MODEL: &str = "\u{0}other";

/// Claude's effort levels, "" (shown as `none`) first.
pub(super) fn effort_picker<'a>(none: &str, now: &str, on: impl Fn(Choice) -> Msg + 'a) -> iced::widget::PickList<'a, Choice, Vec<Choice>, Choice, Msg> {
    let mut choices = vec![Choice(String::new(), none.to_string())];
    choices.extend(crate::ops::EFFORTS.iter().map(|(k, l)| Choice(k.to_string(), l.to_string())));
    let sel = choices.iter().find(|c| c.0 == now).cloned();
    picker(choices, sel, on)
}

/// A pick list in awak's colours: a 3:1 edge at rest, blue while open.
pub(super) fn picker<'a, T, L, V>(options: L, selected: Option<V>, on: impl Fn(T) -> Msg + 'a) -> iced::widget::PickList<'a, T, L, V, Msg>
where
    T: ToString + PartialEq + Clone + 'a,
    L: std::borrow::Borrow<[T]> + 'a,
    V: std::borrow::Borrow<T> + 'a,
{
    pick_list(options, selected, on).style(pick_style).menu_style(menu_style)
}

fn pick_style(_: &Theme, status: pick_list::Status) -> pick_list::Style {
    let live = !matches!(status, pick_list::Status::Active);
    pick_list::Style {
        text_color: FG,
        background: PANEL2.into(),
        placeholder_color: MUTED,
        handle_color: MUTED,
        border: Border { color: if live { BLUE } else { INPUT_BORDER }, width: 1.0, radius: Radius::new(7) },
    }
}

fn menu_style(_: &Theme) -> iced::widget::overlay::menu::Style {
    iced::widget::overlay::menu::Style {
        background: PANEL2.into(),
        border: Border { color: INPUT_BORDER, width: 1.0, radius: Radius::new(7) },
        text_color: FG,
        selected_text_color: FG,
        selected_background: color!(0x3a4152).into(),
        shadow: iced::Shadow::default(),
    }
}

/// A check box in awak's colours: a 3:1 edge, blue when ticked.
pub(super) fn check_box<'a>(on: bool) -> iced::widget::Checkbox<'a, Msg> {
    iced::widget::checkbox(on).style(|_, status| {
        use iced::widget::checkbox::Status as S;
        let (ticked, hover, off) = match status {
            S::Active { is_checked } => (is_checked, false, false),
            S::Hovered { is_checked } => (is_checked, true, false),
            S::Disabled { is_checked } => (is_checked, false, true),
        };
        let edge = if off { BORDER } else if ticked { BLUE } else { INPUT_BORDER };
        iced::widget::checkbox::Style {
            background: (if ticked && !off { BLUE } else if hover { PANEL2 } else { BG }).into(),
            icon_color: color!(0x0e1420),
            border: Border { color: edge, width: 1.0, radius: Radius::new(3) },
            text_color: None,
        }
    })
}

/// A dividing line: decorative, so the quiet BORDER.
pub(super) fn hr<'a>() -> iced::widget::Rule<'a> {
    rule::horizontal(1).style(|_| rule::Style { color: BORDER, radius: Radius::default(), fill_mode: rule::FillMode::Full, snap: true })
}

/// A square 28×28 ghost button (review actions in the sidebar).
fn sq<'a>(b: button::Button<'a, Msg>) -> button::Button<'a, Msg> {
    b.width(28).height(28).padding(0).style(btn("ghost"))
}

fn sq_in<'a>(icon: &'a str) -> Element<'a, Msg> {
    container(muted(icon).size(12)).center(Length::Fill).into()
}

/// The modifier key of shortcuts, as named on this system.
pub(super) const MOD: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

/// A tool's name as people read it. A connector's tool
/// (`mcp__<server>__<tool>`) becomes "<Server>: <tool in words>", the
/// server without a `claude_ai_` prefix (claude.ai's connectors), its
/// underscores and dashes as spaces, its first letter upper case; the
/// tool's underscores as spaces. Anything else (Bash, Edit, …) stays.
pub(super) fn tool_label(id: &str) -> String {
    let Some(rest) = id.strip_prefix("mcp__") else { return id.to_string() };
    let Some((server, tool)) = rest.split_once("__") else { return id.to_string() };
    let server = server.strip_prefix("claude_ai_").unwrap_or(server).replace(['_', '-'], " ");
    let mut chars = server.trim().chars();
    let server: String = match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => return id.to_string(),
    };
    format!("{server}: {}", tool.replace('_', " "))
}

/// A hint on hover, below: for icon-only buttons and anything that needs
/// a word more.
pub(super) fn tip<'a>(content: impl Into<Element<'a, Msg>>, hint: impl text::IntoFragment<'a>) -> Element<'a, Msg> {
    iced::widget::tooltip(content, container(text(hint).size(12)).padding([4, 8]).max_width(320).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Bottom).into()
}

pub(super) fn editor_style(_: &Theme, status: text_editor::Status) -> text_editor::Style {
    let focused = matches!(status, text_editor::Status::Focused { .. });
    text_editor::Style {
        background: PANEL2.into(),
        border: Border { color: if focused { BLUE } else { INPUT_BORDER }, width: 1.0, radius: Radius::new(8) },
        placeholder: MUTED,
        value: FG,
        selection: color!(0x4a5268),
    }
}

impl Gui {
    pub fn view(&self) -> Element<'_, Msg> {
        let main: Element<Msg> = match self.page {
            Page::New => self.new_view(),
            Page::Schedules => self.schedules_view(),
            Page::Settings => self.settings_view(),
            Page::Knowledge => self.knowledge_view(),
            Page::Usage => self.usage_page(),
            Page::Plugin => self.plugin_page_view(),
            Page::Hire => self.hire_view(),
            Page::Crew => self.crew_view(),
            Page::Team => self.team_view(),
            Page::Replies => self.replies_view(),
            Page::Skills => self.skills_view(),
            Page::Playbooks => self.playbooks_view(),
            Page::Workspace => match self.current() {
                Some(w) if w.kind == Kind::Chat || (w.chat_view && !self.show_terminal.contains(&w.id)) => self.chat_view(w),
                Some(w) => self.term_view(w),
                None => self.under_toasts(self.empty_view()),
            },
        };
        let body = row![
            // Where the pointer is, for a job's menu (the sidebar starts at
            // the window's corner, so its points are the window's).
            mouse_area(self.sidebar()).on_move(Msg::Pointer),
            container(main).width(Length::Fill).height(Length::Fill).style(|_| container::Style {
                background: Some(BG.into()),
                text_color: Some(FG),
                ..container::Style::default()
            }),
        ];
        let mut layers = stack![body];
        if let Some(menu) = self.job_menu_view() {
            layers = layers.push(menu);
        }
        if let Some(card) = self.confirm_view() {
            // In the middle, over everything; a click outside is "no".
            layers = layers.push(iced::widget::opaque(
                mouse_area(container(iced::widget::opaque(card)).center(Length::Fill).padding(24).style(|_| container::Style {
                    background: Some(Color { a: 0.55, ..Color::BLACK }.into()),
                    ..container::Style::default()
                }))
                .on_press(Msg::ConfirmClose),
            ));
        }
        if self.job_dialog && self.page == Page::Crew
            && let Some(d) = self.job_dialog_view() {
                // Over everything; a click outside closes it (what was typed stays).
                let card = iced::widget::opaque(d);
                layers = layers.push(iced::widget::opaque(
                    mouse_area(container(card).center(Length::Fill).padding(24).style(|_| container::Style {
                        background: Some(Color { a: 0.55, ..Color::BLACK }.into()),
                        ..container::Style::default()
                    }))
                    .on_press(Msg::JobDialog(false)),
                ));
            }
        // A chat has them itself, under its header (under_toasts).
        if !self.toasts_in_chat() {
            layers = layers.push(self.toasts_view());
        }
        layers.into()
    }

    /// The question before something big in the open chat (its "⋯" row):
    /// trusting it, deleting it, starting its conversation over.
    fn confirm_view(&self) -> Option<Element<'_, Msg>> {
        if self.page != Page::Workspace {
            return None;
        }
        let w = self.current()?;
        let agent = self.app.agent(w).name();
        let (title, body, yes, kind, msg, no) = if self.confirm_trust {
            ("Trust this chat?", format!("awak will allow every action here (commands, edits, pushes, merges) without asking. {agent}'s questions and plans still wait for you."), "Yes, trust it", "danger", Msg::TrustConfirm, "Keep asking")
        } else if self.confirm_delete {
            ("Delete this chat?", "Its conversation is deleted. This can't be undone.".into(), "Delete", "danger", Msg::Delete, "Keep")
        } else if self.confirm_clear {
            ("Start a new conversation?", format!("{agent} forgets this one; its messages stay above."), "Start new conversation", "primary", Msg::Clear, "Cancel")
        } else {
            return None;
        };
        // Which chat it is about, then the answers together, by the question.
        let card = column![
            text(title).font(BOLD).size(18),
            text(crate::app::shorten(&self.ws_title(w), 80)).size(FS_MD).color(MUTED),
            text(body).size(FS_MD),
            row![space().width(Length::Fill), small(no, "", Msg::ConfirmClose), small(yes, kind, msg)].spacing(8),
        ]
        .spacing(12);
        Some(container(card).padding(20).width(440).style(panel(PANEL, BORDER)).into())
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        // Back and forward between the places shown (Settings: how many).
        let arrow = |t: &'static str, on: bool, m: Msg, tip: &'static str| {
            let b = button(container(text(t).size(FS_MD)).center(Length::Fill)).width(28).height(28).padding(0).style(btn("ghost"));
            iced::widget::tooltip(
                if on { b.on_press(m) } else { b },
                container(text(tip).size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            )
        };
        let nav = self.app.settings().nav_history > 0;
        let header = row![
            logo(26.0),
            text("awak").font(BOLD).size(17),
            space().width(Length::Fill),
            row![
                arrow("‹", nav && !self.nav_back.is_empty(), Msg::NavBack, "Back (Cmd/Ctrl+[)"),
                arrow("›", nav && !self.nav_fwd.is_empty(), Msg::NavForward, "Forward (Cmd/Ctrl+])"),
            ]
            .spacing(0),
            small("+ Hire", "primary", Msg::ShowHire),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([10, 12]);

        // Room at the bottom, so the last card is never cut by the footer, and
        // at the right for the scrollbar (10 wide), so it covers no card.
        let mut list = Column::new().spacing(3).padding(Padding { top: 6.0, right: 13.0, bottom: 16.0, left: 6.0 });
        if self.crews.is_empty() && self.workspaces.iter().all(is_concierge) {
            list = list.push(container(muted("Hire a crew member to hand out work.").size(13)).padding([6, 6]));
        }
        let section = |t: &'static str| container(muted(t).size(FS_XS)).padding(Padding { top: 10.0, right: 10.0, bottom: 2.0, left: 10.0 });
        // The sections in the user's order (Settings → Sidebar).
        for key in self.settings.sidebar_order() {
            match key {
                "crew" => {
                    if !self.crews.is_empty() {
                        let team_on = self.page == Page::Team;
                        list = list
                            .push(
                                row![
                                    section("CREW"),
                                    space().width(Length::Fill),
                                    button(text("Team board").size(12)).padding([2, 8]).style(btn(if team_on { "" } else { "ghost" })).on_press(Msg::ShowTeam),
                                ]
                                .align_y(Alignment::End),
                            )
                            .push(self.crew_cards());
                    }
                }
                "reviews" => list = list.push(self.reviews_section()),
                "replies" => list = list.push(self.replies_row()),
                _ => list = list.push(self.awak_chats()),
            }
        }
        list = list.push(self.plugin_sidebar());
        // One even row: each link an equal share of the width.
        let link = |t: String, on: bool, color: iced::Color, m: Msg| {
            // A share of the row as long as its words; one with a count
            // (Knowledge · 2) takes the room its words need, never clipped.
            let counted = t.contains(" · ");
            let share = t.chars().count().max(5) as u16;
            let label = text(t).size(12).color(color).wrapping(iced::widget::text::Wrapping::None);
            let b = if counted {
                button(container(label).center_x(Length::Shrink)).width(Length::Shrink).padding([3, 6])
            } else {
                button(container(label).center_x(Length::Fill)).width(Length::FillPortion(share)).padding([3, 0])
            };
            b
                .style(btn(if on { "" } else { "ghost" }))
                .on_press(m)
        };
        // Knowledge holds Skills too (its tabs): a skill waiting to be saved
        // shows here, and opens there.
        let drafts = self.skill_drafts.len();
        // Orange while one waits, with how many (not by colour alone).
        let knowledge = if drafts == 0 { "Knowledge".to_string() } else { format!("Knowledge · {drafts}") };
        let hint = row![
            link("Schedules".into(), self.page == Page::Schedules, FG, Msg::ShowSchedules),
            link(
                knowledge,
                matches!(self.page, Page::Knowledge | Page::Skills | Page::Playbooks),
                if drafts == 0 { FG } else { ORANGE },
                if drafts == 0 { Msg::ShowKnowledge } else { Msg::ShowSkills }
            ),
            link("Usage".into(), self.page == Page::Usage, FG, Msg::ShowUsage),
            link("Settings".into(), self.page == Page::Settings, FG, Msg::ShowSettings),
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        let usage = self.usage_view();
        container(column![
            header,
            hr(),
            scrollable(list).height(Length::Fill),
            // Where the list ends and the footer starts.
            hr(),
            self.update_view(),
            self.web_strip(),
            usage,
            container(hint).padding([6, 12])
        ])
        .width(300)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(PANEL.into()),
            border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// Slack and Teams: signed in (green), not (red), unknown (grey), from
    /// the last Test or the inbox's last look, whichever is newer.
    fn connections_row(&self) -> Element<'_, Msg> {
        let browser = self.app.settings().background_browser;
        let chip = |name: &'static str, watch: &str| -> Element<'_, Msg> {
            let from_watch = self.watches.iter().find(|w| w.name == watch).and_then(|w| {
                let at = w.last?;
                Some(match &w.problem {
                    Some(p) => (false, p.clone(), at),
                    None => (true, String::new(), at),
                })
            });
            let tested = self.connections.get(name).cloned();
            let known = match (tested, from_watch) {
                (Some(a), Some(b)) => Some(if a.2 >= b.2 { a } else { b }),
                (a, b) => a.or(b),
            };
            let (color, tip) = match (&known, browser) {
                (_, false) => (MUTED, "Reading Teams is off: turn on Settings → Slack and Teams → Read Teams with the Chrome extension.".to_string()),
                (Some((true, _, at)), _) => (GREEN, format!("{name} is signed in (checked {}).", at.with_timezone(&chrono::Local).format("%H:%M"))),
                (Some((false, why, _)), _) => (RED, format!("{name}: {why}.")),
                (None, _) => (MUTED, format!("{name}: not checked yet. Test connections checks it now.")),
            };
            iced::widget::tooltip(
                button(row![text(mark(color)).size(FS_XS).color(color), text(name).size(12)].spacing(4).align_y(Alignment::Center)).padding([1, 6]).style(btn("ghost")).on_press(Msg::TestConnections),
                container(text(tip).size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            )
            .into()
        };
        let test = button(text(if self.testing_connections { "Testing…" } else { "Test connections" }).size(FS_XS)).padding([1, 6]).style(btn("ghost"));
        let test = if self.testing_connections { test } else { test.on_press(Msg::TestConnections) };
        // Slack goes through its connector (MCP): connected on an account or not.
        let slack = {
            let (color, tip) = match self.app.slack_connector() {
                Some(true) => (GREEN, "The Slack connector is connected: agents read and post in Slack with it.".to_string()),
                Some(false) => (RED, "The Slack connector is not connected: connect Slack at claude.ai (Settings → Connectors) for your account.".to_string()),
                None => (MUTED, "Slack connector: not seen yet (it shows once a chat starts).".to_string()),
            };
            iced::widget::tooltip(
                container(row![text(mark(color)).size(FS_XS).color(color), text("Slack").size(12)].spacing(4).align_y(Alignment::Center)).padding([1, 6]),
                container(text(tip).size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            )
        };
        let reconnect = iced::widget::tooltip(
            button(text("↻").size(12)).padding([1, 6]).style(btn("ghost")).on_press(Msg::ReconnectTeams),
            container(text("Reconnect Teams: a new Teams tab in Chrome (when Teams is stuck loading)").size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Bottom,
        );
        let chips = row![slack, chip("Teams", "Teams Activity"), space().width(Length::Fill), reconnect, test].spacing(4).align_y(Alignment::Center);
        // The extension not connected: say how, right here.
        let teams_out = browser && !crate::ext::connected() && !crate::ext::connecting();
        let mut col = column![chips].spacing(2).padding(Padding { top: 0.0, right: 6.0, bottom: 2.0, left: 6.0 });
        // Testing: what it is doing, step by step.
        if self.testing_connections && !self.browser_step.is_empty() {
            col = col.push(text(self.browser_step.clone()).size(FS_XS).color(GREEN));
        }
        if teams_out {
            col = col.push(
                row![text("Teams: the Chrome extension is not connected").size(FS_XS).color(ORANGE).width(Length::Fill), small("Get the extension…", "primary", Msg::GetExtension)]
                    .spacing(6)
                    .align_y(Alignment::Center),
            );
        }
        col.into()
    }

    fn reviews_section(&self) -> Element<'_, Msg> {
        use crate::review::State as R;
        let head = row![
            container(muted("REVIEWS").size(FS_XS)).padding(Padding { top: 10.0, right: 10.0, bottom: 2.0, left: 10.0 }),
            space().width(Length::Fill),
            {
                // Auto review: Slack and Teams are checked for reviews asked
                // of you (review::ensure_inbox).
                let on = self.app.settings().review_inbox;
                iced::widget::tooltip(
                    button(row![text(if on { "✓" } else { "○" }).size(FS_XS).color(if on { GREEN } else { MUTED }), text(if on { "Auto: on" } else { "Auto: off" }).size(12)].spacing(4).align_y(Alignment::Center))
                        .padding([2, 8])
                        .style(btn("ghost"))
                        .on_press(Msg::AutoReview(!on)),
                    container(
                        text(if on {
                            "Auto review is on: awak looks in Slack and Teams for PRs you are asked to review and starts each here, answering in that thread. Click to turn it off."
                        } else {
                            "Auto review is off. Click to have awak look in Slack and Teams for PRs you are asked to review, and start each here."
                        })
                        .size(12),
                    )
                    .padding([4, 8])
                    .max_width(300)
                    .style(panel(PANEL2, BORDER)),
                    iced::widget::tooltip::Position::Bottom,
                )
            },
            button(text("+ Review").size(12)).padding([2, 8]).style(btn("ghost")).on_press(Msg::ReviewBox(if self.review_box.is_some() { None } else { Some(String::new()) })),
        ]
        .align_y(Alignment::End);
        let mut col = Column::new().spacing(6).push(head).push(self.connections_row());
        if let Some(url) = &self.review_box {
            col = col.push(
                column![
                    iced::widget::text_input("Pull request link", url)
                        .id(REVIEW_BOX_ID)
                        .on_input(|v| Msg::ReviewBox(Some(v)))
                        .on_submit(Msg::ReviewOpen)
                        .size(13)
                        .padding([5, 8]).style(input_style),
                    row![
                        iced::widget::text_input("Slack/Teams link (optional)", &self.review_reply)
                            .on_input(Msg::ReviewReply)
                            .on_submit(Msg::ReviewOpen)
                            .size(FS_SM)
                            .padding([5, 8]).style(input_style),
                        small("Review", "primary", Msg::ReviewOpen),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                ]
                .spacing(4)
                .padding([0, 6]),
            );
        }
        // Open ones on the list; finished ones (approved, commented, closed)
        // under History, newest first, their chats archived once done.
        let mut shown: Vec<&crate::review::Review> = self.reviews.iter().filter(|r| !r.dismissed).collect();
        shown.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        let (mut current, old): (Vec<_>, Vec<_>) = shown.into_iter().partition(|r| matches!(r.state, R::Reviewing | R::WaitingFix | R::Waiting));
        // Those that wait on the user first; then only a few, the rest folded.
        let chat_of = |r: &crate::review::Review| r.workspace.as_deref().and_then(|id| self.workspaces.iter().find(|w| w.id == id));
        let rings = |r: &crate::review::Review| chat_of(r).is_some_and(|w| w.status == Status::Waiting) || crate::review::needs_ok(r) || r.run.as_ref().is_some_and(|x| x.asks());
        let is_active = |r: &crate::review::Review| self.page == Page::Workspace && r.workspace.is_some() && self.selected == r.workspace;
        current.sort_by_key(|r| !rings(r));
        let line = |r: &crate::review::Review| -> Element<'_, Msg> {
            let (mark, label, color) = match r.state {
                R::Reviewing => ("●", "reviewing", BLUE),
                R::WaitingFix => ("◌", "monitoring", ORANGE),
                R::Waiting => ("◌", "waiting", ORANGE),
                R::Approved => ("✓", "approved", GREEN),
                R::Commented => ("✎", "commented", MUTED),
                R::Closed => ("×", "closed", MUTED),
            };
            let active = is_active(r);
            // Two lines, unless it is the open one or unfolded.
            let full = active || self.review_open.contains(&r.url);
            // On hold and nothing left for the author (every blocking comment
            // resolved, or not watching fixes): it waits for the user's OK,
            // ringed, with the buttons, also before awak's final look runs.
            let needs_ok = crate::review::needs_ok(r);
            let asks_run = r.run.as_ref().is_some_and(|x| x.asks());
            let (label, color) = match (r.state, r.blockers, &r.hold) {
                _ if r.paused => ("paused".to_string(), MUTED),
                _ if needs_ok => ("needs your OK".to_string(), ORANGE),
                _ if asks_run => ("needs you".to_string(), ORANGE),
                // Blocking comments still open: the author first, the user after.
                (R::WaitingFix, Some((open, total)), Some(_)) if total > 0 => (format!("monitoring · {open}/{total} open · then your OK"), color),
                (R::WaitingFix, _, Some(_)) => ("monitoring · then your OK".to_string(), color),
                (R::Waiting, _, Some(_)) => (format!("waiting for {} · then your OK", r.waiting_for.as_deref().unwrap_or("CI")), color),
                (_, _, Some(_)) => ("needs your OK".to_string(), ORANGE),
                (R::WaitingFix, Some((open, total)), _) if total > 0 => (format!("monitoring · {open}/{total} open"), color),
                (R::Waiting, _, _) => (format!("waiting for {}", r.waiting_for.as_deref().unwrap_or("CI")), color),
                _ => (label.to_string(), color),
            };
            // The review's chat: waiting on you (a permission, a question)
            // shows as on a workspace card, ringed; at work, what it does.
            let chat = chat_of(r);
            let asks = chat.is_some_and(|w| w.status == Status::Waiting);
            let (label, color) = if asks { (status_label(chat.unwrap()).to_string(), ORANGE) } else { (label, color) };
            let ring = rings(r);
            let name = format!("{}#{}", r.repo.rsplit('/').next().unwrap_or(&r.repo), r.number);
            let title = if r.title.is_empty() { String::new() } else { crate::app::shorten(&r.title, 160) };
            let by = if r.author.is_empty() { String::new() } else { format!(" · {}", r.author) };
            // Name on the first line, where it stands on the second: a narrow
            // sidebar has no room for both side by side. Everything wraps
            // (a long repository name too), so nothing is cut off.
            let mut top = row![text(mark).size(13).color(color), text(name).font(BOLD).size(13.5).wrapping(iced::widget::text::Wrapping::WordOrGlyph).width(Length::Fill)]
                .spacing(7)
                .align_y(Alignment::Center);
            if let Some(w) = chat.filter(|w| w.unread > 0) {
                top = top.push(
                    container(text(w.unread.to_string()).size(FS_XS).font(BOLD).color(color!(0x111111)))
                        .padding([0, 6])
                        .style(|_| container::Style { background: Some(ACCENT.into()), border: Border { radius: Radius::new(9), ..Border::default() }, ..container::Style::default() }),
                );
            }
            let short = {
                let (t, c) = match chat {
                    Some(w) if !ring && w.status == Status::Working && !w.activity.is_empty() => (w.activity.clone(), status_color(w.status)),
                    Some(w) if !ring && w.problem.is_some() => (w.problem.clone().unwrap_or_default(), RED),
                    _ => (label.clone(), color),
                };
                container(text(crate::app::shorten(&t, 42)).size(FS_XS).color(c).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true)
            };
            let state = iced::widget::rich_text::<String, Msg, Theme, iced::Renderer>([
                iced::widget::span(label).color(color),
                iced::widget::span(if title.is_empty() && by.is_empty() { String::new() } else { format!(" · {title}{by}") }).color(MUTED),
            ])
            .size(FS_XS)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph);
            let mut body = column![top].push(if full { Element::from(state) } else { short.into() }).spacing(2);
            // Where it runs; a Jenkins run opens in the browser.
            if let Some(run) = r.run.as_ref().filter(|_| full || ring) {
                let t = text(run.label()).size(FS_XS).color(MUTED);
                body = body.push(match &run.link {
                    Some(l) => Element::from(iced::widget::mouse_area(text(format!("{} ↗", run.label())).size(FS_XS).color(ACCENT)).on_press(Msg::OpenUrl(l.clone())).interaction(iced::mouse::Interaction::Pointer)),
                    None => t.into(),
                });
                if let Some(why) = run.note.as_ref().filter(|_| run.asks() || run.on == crate::review_run::On::Local) {
                    body = body.push(text(crate::app::shorten(why, 200)).size(FS_XS).color(if run.asks() { ORANGE } else { MUTED }).wrapping(iced::widget::text::Wrapping::WordOrGlyph));
                }
            }
            if let Some(why) = r.hold.as_ref().filter(|_| full || ring) {
                body = body.push(text(crate::app::shorten(why, 140)).size(FS_XS).color(ORANGE));
            }
            match chat.filter(|_| full || ring) {
                // Waiting: the label already says so; the line only for what it asks.
                Some(w) if w.status == Status::Working || (w.status == Status::Waiting && !w.activity.is_empty()) => {
                    let t = if w.activity.is_empty() { status_label(w).to_string() } else { w.activity.clone() };
                    body = body.push(text(crate::app::shorten(&t, 140)).size(FS_XS).color(status_color(w.status)).wrapping(iced::widget::text::Wrapping::WordOrGlyph));
                }
                Some(w) if w.problem.is_some() => {
                    body = body.push(text(crate::app::shorten(w.problem.as_deref().unwrap_or(""), 140)).size(FS_XS).color(RED).wrapping(iced::widget::text::Wrapping::WordOrGlyph));
                }
                _ => {}
            }
            let card = button(body).width(Length::Fill).padding([6, 10]).style(move |_, status| button::Style {
                background: Some(if matches!(status, button::Status::Hovered) { PANEL2 } else { Color::TRANSPARENT }.into()),
                text_color: FG,
                border: Border { radius: Radius::new(8), ..Border::default() },
                ..button::Style::default()
            });
            let card = match &r.workspace {
                Some(w) if self.workspaces.iter().any(|x| &x.id == w) => card.on_press(Msg::Select(w.clone())),
                _ => card.on_press(Msg::OpenUrl(r.url.clone())),
            };
            // Its buttons below, so the text has the full width: first what it
            // asks of you, then the small controls.
            let mut under = Column::new().spacing(4);
            let mut actions = row![].spacing(4).align_y(Alignment::Center);
            if needs_ok {
                under = under.push(row![small("OK to approve", "primary", Msg::ReviewOk(r.url.clone())), small("Don't approve", "ghost", Msg::ReviewSkip(r.url.clone()))].spacing(4).wrap());
            }
            if asks_run && !r.dismissed {
                under = under.push(row![small("Try Jenkins again", "primary", Msg::ReviewJenkins(r.url.clone())), small("Review locally", "ghost", Msg::ReviewLocal(r.url.clone()))].spacing(4).wrap());
            }
            // Under way: pause (or resume) and stop, for one not wanted.
            if matches!(r.state, R::Reviewing | R::WaitingFix | R::Waiting) {
                // To the right, over the main area: the sidebar's left has no room.
                let tip = |b: button::Button<'static, Msg>, t: &'static str| {
                    iced::widget::tooltip(b, container(text(t).size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Right).gap(6)
                };
                actions = actions.push(if r.paused {
                    tip(sq(button(sq_in("▶")).on_press(Msg::ReviewResume(r.url.clone()))), "Resume: watched again, and a review under way goes on")
                } else {
                    tip(sq(button(sq_in("⏸")).on_press(Msg::ReviewPause(r.url.clone()))), "Pause: its chat stops, and awak does not watch the PR until resumed")
                });
                actions = actions.push(tip(
                    sq(button(sq_in("■")).on_press(Msg::ReviewStop(r.url.clone()))),
                    "End review: not wanted. Its chat stops, nothing more is done, and it goes to History",
                ));
            }
            // Finished: can be reviewed again (e.g. after a new push).
            if !matches!(r.state, R::Reviewing | R::WaitingFix | R::Waiting) {
                actions = actions.push(iced::widget::tooltip(
                    sq(button(sq_in("↻")).on_press(Msg::ReviewAgain(r.url.clone()))),
                    container(text("Review again: back on the list, reviewed in its chat").size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
                    iced::widget::tooltip::Position::Right,
                ).gap(6));
            }
            actions = actions.push(iced::widget::tooltip(
                sq(button(sq_in("×")).on_press(Msg::ReviewDismiss(r.url.clone()))),
                container(text("Take off the list (Review again brings it back)").size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Right,
            ).gap(6));
            // Folded: only what it asks of you, not the small controls.
            let has_asks = needs_ok || (asks_run && !r.dismissed);
            if full {
                under = under.push(actions);
            }
            let under = (full || has_asks).then(|| container(under).padding(Padding { top: 2.0, right: 10.0, bottom: 8.0, left: 10.0 }));
            // The open one is in full anyway: no arrow.
            let arrow = (!active).then(|| {
                iced::widget::tooltip(
                    button(muted(if full { "▾" } else { "▸" }).size(12)).padding([8, 8]).style(btn("bare")).on_press(Msg::ReviewMore(r.url.clone())),
                    container(text(if full { "Show less" } else { "Title, author, why it waits, and its buttons" }).size(12)).padding([4, 8]).max_width(280).style(panel(PANEL2, BORDER)),
                    iced::widget::tooltip::Position::Right,
                )
                .gap(6)
            });
            // One box around a review and its buttons, so it is plain whose they
            // are; ringed when it waits on you.
            container(column![row![card].push(arrow)].push(under))
                .width(Length::Fill)
                .padding(1)
                .style(move |_| container::Style {
                    background: active.then(|| PANEL2.into()),
                    border: Border { color: if ring { ORANGE } else { BORDER }, width: if ring { 1.5 } else { 1.0 }, radius: Radius::new(8) },
                    ..container::Style::default()
                })
                .into()
        };
        if current.is_empty() && self.review_box.is_none() {
            col = col.push(container(muted("Paste a PR link with + Review: approved once nothing blocks, re-checked when the author pushes fixes.").size(FS_XS)).padding([0, 10]));
        }
        // Never folded away: what waits on the user, and the open one.
        const FEW: usize = 5;
        let (few, more): (Vec<_>, Vec<_>) = current.into_iter().enumerate().partition(|(i, r)| *i < FEW || rings(r) || is_active(r));
        for (_, r) in few {
            col = col.push(line(r));
        }
        if !more.is_empty() {
            if self.reviews_all {
                for (_, r) in &more {
                    col = col.push(line(r));
                }
            }
            let said = if self.reviews_all { "▾ Show fewer".to_string() } else { format!("▸ {} more", more.len()) };
            col = col.push(button(muted(said).size(FS_XS)).padding([2, 10]).style(btn("ghost")).on_press(Msg::ReviewsAll));
        }
        if !old.is_empty() {
            let arrow = if self.show_old_reviews { "▾" } else { "▸" };
            col = col.push(button(muted(format!("{arrow} History ({})", old.len())).size(FS_XS)).padding([2, 10]).style(btn("ghost")).on_press(Msg::ToggleOldReviews));
            if self.show_old_reviews {
                for r in old {
                    col = col.push(line(r));
                }
            }
        }
        col.into()
    }

    /// The Replies row: auto replies waiting for you, and their page.
    fn replies_row(&self) -> Element<'_, Msg> {
        let mut col = Column::new();
        // Auto replies: those waiting for you, and the page with them all.
        {
            let waiting = self.replies.iter().filter(|r| matches!(r.state, crate::replies::State::Pending | crate::replies::State::Failed)).count();
            let label = if waiting > 0 { format!("💬 Replies · {waiting} to approve") } else { "💬 Replies".into() };
            let active = self.page == Page::Replies;
            col = col.push(
                button(text(label).size(FS_SM).color(if waiting > 0 { ORANGE } else { FG }))
                    .width(Length::Fill)
                    .padding([5, 10])
                    .style(move |_, status| button::Style {
                        background: Some(if active || matches!(status, button::Status::Hovered) { PANEL2 } else { Color::TRANSPARENT }.into()),
                        text_color: FG,
                        border: Border { radius: Radius::new(8), ..Border::default() },
                        ..button::Style::default()
                    })
                    .on_press(Msg::ShowReplies),
            );
        }
        col.into()
    }

    /// awak's own chats: the Concierge (the inbox) and the review log,
    /// with what awak's own looking (no AI) is doing for them.
    fn awak_chats(&self) -> Element<'_, Msg> {
        let mut col = Column::new().spacing(3);
        // awak's own chats under Reviews, not one review's: the Concierge (the
        // inbox) and the daily log. A review's chat whose review is gone
        // (taken off for good) is not listed here.
        for w in self.workspaces.iter().filter(|w| own_review_chat(w, &self.reviews)) {
            col = col.push(self.ws_card(w));
        }
        // No workspaces or quick prompts any more: work is crew jobs. Only
        // awak's own chats show here; any other chat is reached from its
        // crew member, review or search.
        let own = |w: &&Workspace| w.crew.is_none() && !w.review && !w.archived && (w.name == crate::review::INBOX_CHAT || w.name == crate::review::LOG_CHAT);
        for w in self.workspaces.iter().filter(own) {
            col = col.push(self.ws_card(w));
        }
        col.into()
    }

    /// New version available / installing / ready to restart.
    /// The web app served from this window: plainly on or off, with Start
    /// and Stop right here (no trip to Settings).
    fn web_strip(&self) -> Element<'_, Msg> {
        let (serving, error) = crate::web::window_status();
        let on = self.app.settings().serve_web;
        let live = serving.is_some();
        let row = match (serving, error) {
            (Some(at), _) => row![
                text("●").size(FS_XS).color(GREEN),
                column![
                    text("Web app on").size(12).font(BOLD).color(GREEN),
                    muted(at.split(',').map(|a| a.trim().to_string()).collect::<Vec<_>>().join(", ")).size(FS_XS),
                ]
                .width(Length::Fill),
                button(text("Copy token").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::CopyWebToken),
                button(text("Stop web app").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::ToggleWeb),
            ],
            (None, Some(e)) if on => row![
                text("●").size(FS_XS).color(RED),
                column![text("Web app not running").size(12).font(BOLD).color(RED), muted(e).size(FS_XS)].width(Length::Fill),
                button(text("Retry").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::RetryWeb),
                button(text("Stop web app").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::ToggleWeb),
            ],
            _ => row![
                text("●").size(FS_XS).color(MUTED),
                muted("Web app off").size(12).width(Length::Fill),
                button(text("Start web app").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::ToggleWeb),
            ],
        };
        // On: a tinted, bordered strip, plain to see from anywhere.
        let strip = container(row.spacing(6).align_y(Alignment::Center)).padding([5, 10]).width(Length::Fill).style(move |_| container::Style {
            background: live.then(|| Color { a: 0.12, ..GREEN }.into()),
            border: Border { color: if live { Color { a: 0.5, ..GREEN } } else { Color::TRANSPARENT }, width: 1.0, radius: Radius::new(8) },
            ..container::Style::default()
        });
        container(strip).padding([2, 8]).into()
    }

    fn update_view(&self) -> Element<'_, Msg> {
        use super::Update;
        let version = muted(format!("awak v{}", crate::update::LABEL)).size(FS_XS);
        let check = || button(text("Check for updates").size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::CheckNow);
        let body: Element<Msg> = match &self.update {
            // Just updated: what is new in it, until dismissed.
            Update::None if crate::update::whats_new_now().is_some() => {
                let (v, notes) = crate::update::whats_new_now().unwrap_or_default();
                let mut c = column![
                    row![
                        text(format!("Updated to v{v}")).size(FS_SM).color(GREEN),
                        space().width(Length::Fill),
                        button(text(if self.whats_new_open { "Hide" } else { "What's new" }).size(FS_XS)).padding([2, 6]).style(btn("ghost")).on_press(Msg::ToggleWhatsNew),
                        icon_btn("✕", "Dismiss", Msg::DismissWhatsNew),
                    ]
                    .align_y(Alignment::Center)
                ]
                .spacing(4);
                if self.whats_new_open {
                    let body = if notes.is_empty() { "The release notes could not be fetched.".to_string() } else { notes };
                    c = c.push(muted(body).size(FS_XS));
                }
                c.into()
            }
            Update::None => row![version, space().width(Length::Fill), check()].align_y(Alignment::Center).into(),
            Update::Checking => muted("Checking for updates…").size(FS_XS).into(),
            Update::UpToDate => row![text(format!("v{} is the latest", crate::update::LABEL)).size(FS_XS).color(GREEN), space().width(Length::Fill), check()]
                .align_y(Alignment::Center)
                .into(),
            Update::Available(l) => button(text(format!("Update to v{}{}", l.version, if crate::update::is_beta(&l.version) { " (beta)" } else { "" })).font(BOLD).size(13))
                .width(Length::Fill)
                .padding([6, 10])
                .style(btn("primary"))
                .on_press(Msg::DoUpdate)
                .into(),
            Update::Installing(v) => {
                let p = crate::update::progress().unwrap_or_default();
                let mb = |b: u64| b as f32 / 1_048_576.0;
                let amount = match p.total {
                    Some(t) if t > 0 => format!("{:.1} of {:.1} MB · {}%", mb(p.done), mb(t), p.done * 100 / t),
                    _ if p.done > 0 => format!("{:.1} MB", mb(p.done)),
                    _ => String::new(),
                };
                let stage = if p.stage.is_empty() { "Starting".to_string() } else { p.stage };
                let v = if p.version.is_empty() { v.clone() } else { p.version.clone() };
                let mut c = column![text(format!("Updating to v{v}")).size(FS_SM)].spacing(4);
                if let Some(t) = p.total.filter(|t| *t > 0) {
                    c = c.push(progress_bar(0.0..=t as f32, p.done as f32).girth(4));
                }
                c = c.push(muted(if amount.is_empty() { format!("{stage}…") } else { format!("{stage}… {amount}") }).size(FS_XS));
                c.into()
            }
            Update::Ready(v) => {
                let busy = self.busy_chats();
                let when = if !self.restart_when_idle {
                    "Restart when it suits you. Conversations carry on after it.".to_string()
                } else if busy > 0 {
                    format!("Restarting by itself when {busy} busy chat{} finish{} — no reply is cut short.", if busy == 1 { "" } else { "s" }, if busy == 1 { "es" } else { "" })
                } else {
                    "Restarting…".to_string()
                };
                let mut buttons = row![button(text("Restart now").font(BOLD).size(13)).padding([6, 10]).style(btn("primary")).on_press(Msg::Restart)].spacing(6);
                if self.restart_when_idle && busy > 0 {
                    buttons = buttons.push(small("I'll restart it myself", "ghost", Msg::RestartLater));
                }
                column![
                    text(format!("v{v} is installed.")).size(FS_SM).color(GREEN),
                    muted(when).size(FS_XS),
                    muted("After it: the open chat and your drafts come back, and each chat resumes its conversation with your next message. Terminal workspaces keep running.").size(FS_XS),
                    buttons,
                ]
                .spacing(4)
                .into()
            }
            Update::Failed(e) => column![
                text(format!("Couldn't update: {}", crate::app::shorten(e, 160))).size(12).color(ORANGE),
                muted("Nothing changed: you are still on this version. awak checks again within the hour.").size(FS_XS),
                small("Try again", "", Msg::CheckNow),
            ]
            .spacing(4)
            .into(),
        };
        container(body).padding([6, 12]).into()
    }

    /// Plan usage, as Claude last reported it (5-hour and weekly limits).
    fn usage_view(&self) -> Element<'_, Msg> {
        let accounts = self.app.accounts();
        if accounts.len() > 2 {
            return self.plan_list(accounts);
        }
        if accounts.len() > 1 {
            // Per account: the 5-hour window, then the week, each with when it
            // resets, so "Auto" choices (and switches) make sense.
            let mut col = column![].spacing(8);
            for a in accounts {
                col = col.push(self.plan_bars(&a));
            }
            if let Some(d) = self.day_budget_line() {
                col = col.push(d);
            }
            return container(col).padding([6, 12]).into();
        }
        let Some(u) = &self.usage else {
            let text = if crate::app::use_api_key() {
                "Using an API key (AWAK_USE_API_KEY=1)"
            } else {
                "Using your Claude plan"
            };
            return container(muted(text).size(FS_XS)).padding([4, 12]).into();
        };
        let bar = |label: &'static str, w: Option<(f64, i64)>| -> Element<'_, Msg> {
            // A passed reset: the window is empty again.
            let Some((pct, resets)) = window(w) else { return space().into() };
            let color = if pct >= 90.0 { RED } else if pct >= 70.0 { ORANGE } else { GREEN };
            column![
                row![muted(label).size(FS_XS), space().width(Length::Fill), muted(if resets.is_empty() { format!("{pct:.0}%") } else { format!("{pct:.0}% · resets {resets}") }).size(FS_XS)],
                progress_bar(0.0..=100.0, pct as f32).girth(4).style(move |_| progress_bar::Style {
                    background: PANEL2.into(),
                    bar: color.into(),
                    border: Border { radius: Radius::new(2), ..Border::default() },
                }),
            ]
            .spacing(3)
            .into()
        };
        let mut col = column![bar("Plan · 5 hours", u.five_hour), bar("Plan · week", u.seven_day)].spacing(6);
        if let Some(f) = self.forecast_line(crate::app::DEFAULT_ACCOUNT) {
            col = col.push(f);
        }
        if let Some(d) = self.day_budget_line() {
            col = col.push(d);
        }
        container(col).padding([6, 12]).into()
    }

    /// An account's windows in full: each with its bar and when it resets.
    fn plan_bars(&self, a: &crate::app::Account) -> Element<'_, Msg> {
        let mut col = column![].spacing(8);
        let u = self.usages.get(&a.id);
        let five = window(u.and_then(|u| u.five_hour));
        let week = window(u.and_then(|u| u.seven_day));
        let line = |label: String, w: &Option<(f64, String)>, big: bool| -> Element<'_, Msg> {
            let pct = w.as_ref().map(|(p, _)| *p).unwrap_or(0.0);
            let color = if pct >= 90.0 { RED } else if pct >= 70.0 { ORANGE } else { GREEN };
            let right = match w {
                Some((p, r)) if r.is_empty() => format!("{p:.0}%"),
                Some((p, r)) => format!("{p:.0}% · resets {r}"),
                None => "–".into(),
            };
            let size = if big { 11.5 } else { 10.5 };
            column![
                row![muted(label).size(size), space().width(Length::Fill), muted(right).size(size)],
                progress_bar(0.0..=100.0, pct as f32).girth(if big { 4 } else { 3 }).style(move |_| progress_bar::Style {
                    background: PANEL2.into(),
                    bar: color.into(),
                    border: Border { radius: Radius::new(2), ..Border::default() },
                }),
            ]
            .spacing(2)
            .into()
        };
        let (short, long) = u.map(|u| (u.short_tag(), u.long_tag())).unwrap_or_else(|| ("5 h".into(), "week".into()));
        // A plan with one long window (Codex's Free plan): only that.
        if u.is_some_and(|u| u.five_hour.is_none() && u.seven_day.is_some()) {
            col = col.push(line(format!("{} · {long}", a.name), &week, true));
        } else {
            col = col.push(column![line(format!("{} · {short}", a.name), &five, true), line(long, &week, false)].spacing(3));
        }
        if let Some(f) = self.forecast_line(&a.id) {
            col = col.push(f);
        }
        col.into()
    }

    /// More than two accounts under the sidebar: one line each, by agent,
    /// with a click for the full bars. An account that ran out says when it
    /// is back instead. A long list scrolls.
    fn plan_list(&self, accounts: Vec<crate::app::Account>) -> Element<'_, Msg> {
        const BAR: f32 = 34.0;
        const PCT: f32 = 32.0;
        let closed = self.app.settings().plan_groups_closed;
        let meter = |w: Option<(f64, i64)>| -> Element<'_, Msg> {
            let Some((pct, _)) = window(w) else { return space().width(BAR + PCT + 4.0).into() };
            let color = if pct >= 90.0 { RED } else if pct >= 70.0 { ORANGE } else { GREEN };
            row![
                container(progress_bar(0.0..=100.0, pct as f32).girth(4).style(move |_| progress_bar::Style {
                    background: PANEL2.into(),
                    bar: color.into(),
                    border: Border { radius: Radius::new(2), ..Border::default() },
                }))
                .width(BAR),
                text(format!("{pct:.0}%")).size(FS_XS).color(if pct >= 70.0 { color } else { MUTED }).width(PCT),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
        };
        let out = |id: &str| self.app.room(id) <= 0.0 || self.app.is_limited(id);
        let short = |id: &str| !out(id) && crate::budget::account_forecast(&self.app, id, chrono::Utc::now().timestamp()).iter().any(|f| f.short_of_reset());
        let mut groups: Vec<(crate::agent::Agent, Vec<crate::app::Account>)> = vec![];
        for a in accounts {
            match groups.iter_mut().find(|g| g.0 == a.agent) {
                Some(g) => g.1.push(a),
                None => groups.push((a.agent, vec![a])),
            }
        }
        let many = groups.len() > 1;
        let head = |t: &'static str| muted(t).size(FS_XS).width(BAR + PCT + 4.0);
        let mut col = column![row![space().width(Length::Fill), head("5 h"), head("week")].spacing(6)].spacing(1);
        for (agent, list) in groups {
            let key = agent.to_string();
            let folded = many && closed.contains(&key);
            if many {
                let out = list.iter().filter(|a| out(&a.id)).count();
                // A folded group still warns.
                let warn = folded && list.iter().any(|a| short(&a.id));
                let said = match (out, list.len()) {
                    (0, n) => format!("{n}"),
                    (o, n) if o == n => "none has plan left".into(),
                    (o, n) => format!("{} of {n} have plan left", n - o),
                };
                col = col.push(
                    button(row![
                        text(format!("{} {key}", if folded { "▸" } else { "▾" })).size(FS_XS).font(BOLD).color(MUTED),
                        space().width(Length::Fill),
                        text(if warn { format!("⚠ {said}") } else { said }).size(FS_XS).color(if out == list.len() { RED } else { MUTED }),
                    ])
                    .padding([3, 0])
                    .width(Length::Fill)
                    .style(btn("bare"))
                    .on_press(Msg::PlanGroup(key)),
                );
            }
            if folded {
                continue;
            }
            for a in list {
                let open = self.plan_open.contains(&a.id);
                if open {
                    col = col.push(button(self.plan_bars(&a)).padding([4, 0]).width(Length::Fill).style(btn("bare")).on_press(Msg::PlanRow(a.id.clone())));
                    continue;
                }
                let u = self.usages.get(&a.id);
                let (out, short) = (out(&a.id), short(&a.id));
                // Quiet: a small grey sign; the opened bars say when it runs out.
                let name = row![].push(short.then(|| muted("⚠").size(FS_XS))).push(text(a.name.clone()).size(12).wrapping(text::Wrapping::None).color(if out { MUTED } else { FG })).spacing(4).align_y(Alignment::Center);
                let right: Element<'_, Msg> = if out {
                    text(self.app.free_at(&a.id).map_or("no plan left".into(), |t| format!("back {}", crate::budget::when(t)))).size(FS_XS).color(RED).into()
                } else {
                    row![meter(u.and_then(|u| u.five_hour)), meter(u.and_then(|u| u.seven_day))].spacing(6).into()
                };
                col = col.push(
                    button(row![container(name).width(Length::Fill).clip(true), right].spacing(6).align_y(Alignment::Center))
                        .padding([3, 0])
                        .width(Length::Fill)
                        .style(btn("bare"))
                        .on_press(Msg::PlanRow(a.id.clone())),
                );
            }
        }
        if let Some(d) = self.day_budget_line() {
            col = col.push(d);
        }
        container(scrollable(container(col).padding(iced::Padding::ZERO.right(8)))).max_height(260).padding([6, 12]).into()
    }

    /// Under an account's bars: a window that runs out before it resets,
    /// at the current pace ("⚠ week runs out Thu 14:00"); nothing otherwise.
    fn forecast_line(&self, account: &str) -> Option<Element<'_, Msg>> {
        let f = crate::budget::account_forecast(&self.app, account, chrono::Utc::now().timestamp()).into_iter().find(|f| f.short_of_reset())?;
        let said = match f.at {
            Some(at) if f.target < 0.985 => format!("⚠ {} reaches its {:.0}% cap {} at this pace", f.tag, f.target * 100.0, crate::budget::when(at)),
            Some(at) => format!("⚠ {} runs out {} at this pace", f.tag, crate::budget::when(at)),
            None => format!("⚠ {} at its cap", f.tag),
        };
        Some(text(said).size(FS_XS).color(ORANGE).into())
    }

    /// The day budget under the plan bars, when there is one.
    fn day_budget_line(&self) -> Option<Element<'_, Msg>> {
        let (used, limit, o) = crate::budget::day_forecast(&self.app, chrono::Local::now())?;
        let color = if used >= limit || matches!(o, crate::budget::Outlook::RunsOut(_)) { ORANGE } else { MUTED };
        Some(text(format!("Day budget · {}", crate::budget::day_text(used, limit, o))).size(FS_XS).color(color).into())
    }

    /// One of awak's own chats (the Concierge, the review log), in two lines.
    fn ws_card<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        use crate::pagewatch::Looking;
        let active = self.page == Page::Workspace && self.selected.as_deref() == Some(&w.id);
        let ring = w.status == Status::Waiting;
        // Between turns while awak watches pages for it (no AI): a green
        // dot, red if a page cannot be read.
        let looking = crate::pagewatch::status_of(&self.watches, &w.id).filter(|_| matches!(w.status, Status::Idle | Status::Stopped));
        let mark: Element<Msg> = match &looking {
            Some((_, state)) => container(space().width(9).height(9))
                .style({
                    let c = match state {
                        Looking::Checking => GREEN,
                        Looking::Waiting => BLUE,
                        Looking::Problem => RED,
                    };
                    move |_| container::Style { background: Some(c.into()), border: Border { radius: Radius::new(5), ..Border::default() }, ..container::Style::default() }
                })
                .into(),
            None => dot(w.status),
        };
        // The inbox is the Concierge: its face and name.
        let mut top = if is_concierge(w) {
            row![mark, concierge_avatar(24.0), text(CONCIERGE).font(BOLD).size(14.5), muted("inbox").size(FS_XS)].spacing(8).align_y(Alignment::Center)
        } else {
            row![mark, text(&w.name).font(BOLD).size(14.5)].spacing(8).align_y(Alignment::Center)
        };
        if w.remote_control {
            let (color, said, _) = rc_state(w);
            top = top.push(tip(row![text("●").size(FS_XS).color(color), muted("📱").size(FS_XS)].spacing(2).align_y(Alignment::Center), format!("Remote Control: {said}")));
        } else if w.kind == Kind::Terminal {
            top = top.push(muted("tty").size(FS_XS));
        }
        top = top.push(space().width(Length::Fill));
        if w.unread > 0 {
            top = top.push(
                container(text(w.unread.to_string()).size(FS_XS).font(BOLD).color(color!(0x111111)))
                    .padding([0, 6])
                    .style(|_| container::Style {
                        background: Some(ACCENT.into()),
                        border: Border { radius: Radius::new(9), ..Border::default() },
                        ..container::Style::default()
                    }),
            );
        }
        // One line on how it stands; the rest is in the tip.
        let one = |t: &str, c: Color| container(text(crate::app::shorten(t, 40)).size(FS_XS).color(c).wrapping(iced::widget::text::Wrapping::None)).width(Length::Fill).clip(true);
        let wraps = |t: String| container(text(crate::app::shorten(&t, 110)).size(FS_XS).color(RED).wrapping(iced::widget::text::Wrapping::WordOrGlyph)).width(Length::Fill);
        let watch = crate::pagewatch::status_of(&self.watches, &w.id);
        // While it looks, what it is doing; just after, how it went.
        let step = (!self.browser_step.is_empty() && self.browser_step_at.elapsed() < std::time::Duration::from_secs(30)).then_some(self.browser_step.as_str());
        let detail = match (&watch, w.status) {
            // A page that cannot be read shows whatever else goes on.
            (Some((line, Looking::Problem)), _) => Some(wraps(format!("⚠ {line}"))),
            (_, Status::Working | Status::Waiting) => Some(one(if w.activity.is_empty() { status_label(w) } else { &w.activity }, status_color(w.status))),
            // Why it stopped (the usage limit, an error), not its last words.
            _ if w.problem.is_some() => Some(wraps(w.problem.clone().unwrap_or_default())),
            (Some((line, Looking::Checking)), _) => Some(one(if self.browser_step.is_empty() { line } else { &self.browser_step }, GREEN)),
            (Some((line, _)), _) => Some(match crate::pagewatch::next_of(&self.watches, &w.id) {
                Some(at) => one(&format!("Next check {at}"), MUTED),
                None => one(line, MUTED),
            }),
            _ if !w.preview.trim().is_empty() => Some(one(&w.preview, MUTED)),
            _ => None,
        };
        let content = column![top].push(detail.map(|d| d.padding(Padding::ZERO.left(17)))).spacing(3);
        let card = button(content)
            .width(Length::Fill)
            .padding([6, 10])
            .on_press(Msg::Select(w.id.clone()))
            .style(move |_, status| {
                let hover = matches!(status, button::Status::Hovered);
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
            });
        let Some((line, _)) = watch else { return card.into() };
        let said: Vec<String> = [line, step.unwrap_or_default().to_string(), crate::app::shorten(&w.preview, 160)].into_iter().filter(|t| !t.trim().is_empty()).collect();
        let tipped = iced::widget::tooltip(card, container(text(said.join("\n")).size(12)).padding([4, 8]).max_width(320).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Right).gap(6);
        let check = iced::widget::tooltip(
            button(text("↻").size(12)).padding([4, 8]).style(btn("ghost")).on_press(Msg::WatchNow(w.id.clone())),
            container(text("Check now").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Right,
        )
        .gap(6);
        row![container(tipped).width(Length::Fill), check].spacing(4).align_y(Alignment::Center).padding(Padding::ZERO.right(6)).into()
    }

    pub(super) fn empty_view(&self) -> Element<'_, Msg> {
        container(
            column![
                logo(72.0),
                muted("Pick a crew member and give them a job, or hire someone.").size(15),
                row![small("Hire a crew member", "primary", Msg::ShowHire)].spacing(8),
            ]
            .spacing(14)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill)
        .into()
    }

    /// A job's chat is titled by its job; any other by its name.
    pub(super) fn ws_title(&self, w: &Workspace) -> String {
        if is_concierge(w) {
            return CONCIERGE.into();
        }
        w.job.as_ref().and_then(|id| self.jobs.iter().find(|j| &j.id == id)).map(|j| j.title.clone()).unwrap_or_else(|| w.name.clone())
    }

    /// The chat's title: a click edits it in place (Enter saves, Esc
    /// cancels); a job's chat renames its job.
    fn title_view<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        if self.title_edit {
            return text_input(if w.job.is_some() { "Job title" } else { "Name" }, &self.rename)
                .id(TITLE_ID)
                .on_input(Msg::RenameInput)
                .on_submit(Msg::RenameSave)
                .font(BOLD)
                .size(15)
                .width(Length::Fixed(420.0))
                .padding([2, 6])
                .style(input_style)
                .into();
        }
        // One line: a job named after its whole prompt (a link and all) would
        // wrap over three and push the header's other parts into each other.
        // The whole title shows on hover.
        let full = self.ws_title(w);
        // As many characters as the header has room for beside its menus
        // (about 8px each in bold 15), so a long one ends in "…" instead of
        // being cut off mid-letter.
        let room = self.win_w - 300.0 - 28.0 - 560.0 - if w.job.is_some() { 120.0 } else { 0.0 };
        let cap = ((room / 8.0) as usize).clamp(16, 90);
        let one = crate::app::shorten(&full.split_whitespace().collect::<Vec<_>>().join(" "), cap);
        let b = button(text(one.clone()).font(BOLD).size(15).wrapping(iced::widget::text::Wrapping::None))
            .padding([0, 4])
            .style(btn("ghost"))
            .on_press(Msg::EditTitle(true));
        if one == full {
            return b.into();
        }
        iced::widget::tooltip(b, container(text(full).size(FS_SM)).padding([4, 8]).max_width(520).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Bottom).into()
    }

    fn header<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        // Where it stands first, under the title (beside a long title it
        // was pushed onto the menus).
        let mut sub = row![text(status_label(w)).size(12).wrapping(iced::widget::text::Wrapping::None).color(
            if matches!(w.status, Status::Idle | Status::Stopped) { MUTED } else { status_color(w.status) }
        )]
        .spacing(6);
        if let Some(b) = &w.branch {
            sub = sub.push(text(format!("⎇ {b}")).size(12).color(PURPLE).wrapping(iced::widget::text::Wrapping::None));
        }
        // A long folder by its last two parts (the whole one on hover).
        let path = self.short_path(&w.cwd);
        let parts: Vec<&str> = path.trim_end_matches('/').rsplitn(3, '/').collect();
        let shown = if path.chars().count() > 36 && parts.len() == 3 { format!("…/{}/{}", parts[1], parts[0]) } else { path.clone() };
        let folder = muted(shown.clone()).size(12).wrapping(iced::widget::text::Wrapping::None);
        sub = sub.push(if shown == path {
            Element::from(folder)
        } else {
            iced::widget::tooltip(folder, container(text(path).size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Bottom).into()
        });
        // A job in its own worktree: whose checkout it is.
        if let Some(t) = w.job.as_ref().and_then(|j| self.jobs.iter().find(|x| &x.id == j)).and_then(|j| j.tree.as_ref()).filter(|t| !t.removed && w.cwd.starts_with(&t.path)) {
            sub = sub.push(iced::widget::tooltip(
                text("· own worktree").size(12).color(PURPLE).wrapping(iced::widget::text::Wrapping::None),
                container(text(format!("This job's own git worktree ({}), on branch {}, made from {} of {}", self.short_path(&t.path), t.branch, t.base, self.short_path(&t.repo))).size(12)).padding([4, 8]).max_width(520).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        if w.trusted {
            sub = sub.push(iced::widget::tooltip(
                text("· trusted").size(12).color(ORANGE).wrapping(iced::widget::text::Wrapping::None),
                container(text("Trusted: allows everything without asking").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        // The model and the account, always: which plan pays for this chat.
        sub = sub.push(muted(format!("· {}", w.model.as_deref().unwrap_or("default model"))).size(12).wrapping(iced::widget::text::Wrapping::None));
        sub = sub.push(muted(format!("· {}", self.account_name(w.account.as_deref()))).size(12).wrapping(iced::widget::text::Wrapping::None));
        if w.context_tokens > 0 {
            // Claude reads all of it on every turn; past ~120k a fresh
            // conversation is much cheaper.
            let k = (w.context_tokens as f64 / 1000.0).round();
            sub = sub.push(text(format!("· {k:.0}k context")).size(12).wrapping(iced::widget::text::Wrapping::None).color(if w.context_tokens > 120_000 { ORANGE } else { MUTED }));
        }
        // On a Claude plan the cost Claude reports is only what the API would
        // have charged, so it is shown only when an API key is in use.
        if self.usage.is_none() && crate::app::use_api_key() && w.api_usd > 0.0 {
            sub = sub.push(muted(format!("· ${:.2} API", w.api_usd)).size(12));
        }
        let title = column![
            {
                let mut r = row![dot(w.status)].spacing(8).align_y(Alignment::Center);
                if is_concierge(w) {
                    r = r.push(concierge_avatar(30.0));
                }
                r.push(container(self.title_view(w)).width(Length::Fill).clip(true))
            },
            sub.wrap()
        ]
        .spacing(2)
        .width(Length::Fill);
        let mut bar = row![].spacing(8).align_y(Alignment::Center);
        if let (Some(_), Some(c)) = (&w.job, w.crew.as_ref().and_then(|c| self.crews.iter().find(|x| &x.id == c))) {
            bar = bar.push(button(text(format!("‹ {}'s board", c.name)).size(13)).padding([4, 8]).style(btn("ghost")).on_press(Msg::OpenCrew(c.id.clone())));
        }
        let mut right = row![title].spacing(8).align_y(Alignment::Center);
        let agent = self.app.agent(w);
        // Busy or switching: it can not move now, so no menu (it would only
        // answer with an error).
        let busy = w.moving_to.is_some() || matches!(w.status, Status::Working | Status::Waiting);
        // Every account of every agent: one of another agent switches the
        // chat to it (a new conversation, told the chat so far).
        if (w.kind == Kind::Chat || w.chat_view) && self.app.accounts().len() > 1 {
            let choices = self.account_choices(false);
            let current = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
            let selected = choices.iter().find(|c| c.0 == current).cloned();
            if busy {
                let why = if w.moving_to.is_some() { "switching account" } else { "change it when the chat is idle" };
                let label = selected.as_ref().map(|c| c.1.clone()).unwrap_or_default();
                right = right.push(iced::widget::tooltip(
                    container(muted(label).size(13)).padding([5, 8]).style(panel(PANEL2, BORDER)),
                    container(text(format!("Account: {why}")).size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)),
                    iced::widget::tooltip::Position::Bottom,
                ));
            } else {
                right = right.push(picker(choices, selected, Msg::SetAccount).text_size(13).padding([5, 8]));
            }
        }
        right = right.push(picker(modes(), Some(super::mode_of(&w.permission_mode)), Msg::Mode).text_size(13).padding([5, 8]));
        let mut bar = bar.push(right);
        bar = bar.push(iced::widget::tooltip(
            button(text("Search").size(FS_SM)).padding([4, 10]).style(btn("")).on_press(Msg::SearchOpen),
            container(text("Search this chat (Ctrl/Cmd+F)").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Bottom,
        ));
        // The phone (Claude's Remote Control): to start it on a chat, or
        // where it stands (green: connected, orange: connecting, grey: off).
        // Remote Control is Claude's own.
        if w.kind == Kind::Chat && (!w.oneshot || w.job.is_some()) && agent == crate::agent::Agent::Claude {
            bar = bar.push(iced::widget::tooltip(
                button(text("📱 Phone").size(FS_SM)).padding([4, 10]).style(btn("")).on_press(Msg::ToPhone),
                container(text("Continue on phone: Remote Control in the Claude app. The chat stays here too.").size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        } else if w.remote_control {
            let (color, label, tip) = rc_state(w);
            let b = button(row![text("●").size(12).color(color), text("📱 Remote Control").size(FS_SM)].spacing(5).align_y(Alignment::Center)).padding([4, 10]).style(btn(""));
            let b = match &w.remote_url {
                Some(url) => b.on_press(Msg::OpenUrl(url.clone())),
                None => b,
            };
            bar = bar.push(iced::widget::tooltip(
                b,
                container(text(format!("{label}. {tip}")).size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        if w.chat_view {
            let label = if self.show_terminal.contains(&w.id) { "Chat" } else { "Terminal" };
            bar = bar.push(small(label, "ghost", Msg::ToggleTermView(w.id.clone())));
        }
        if matches!(w.status, Status::Working | Status::Waiting) {
            bar = bar.push(small("Stop", "danger", Msg::Interrupt));
        }
        bar = bar.push(tip(small("⋯", "ghost", Msg::ToggleMenu), "More: rename, model, schedule, archive, delete…"));
        let mut col = column![bar].spacing(8);
        if self.menu {
            // Remote Control's own action first: at the end of a long row it
            // was past the window's edge, so the row seemed to have none.
            let mut actions = row![].spacing(6).align_y(Alignment::Center);
            if w.kind == Kind::Terminal {
                // Shown as a chat already: what it does is end the phone.
                actions = actions.push(small(if w.chat_view { "Stop Remote Control" } else { "Back to chat mode" }, "", Msg::ToChat));
            }
            let actions = actions.push(row![
                text_input(if w.job.is_some() { "job title" } else { "name" }, &self.rename)
                    .on_input(Msg::RenameInput)
                    .on_submit(Msg::RenameSave)
                    .size(13)
                    .width(if w.job.is_some() { 260 } else { 150 })
                    .style(input_style),
                small(if w.job.is_some() { "Rename job" } else { "Rename" }, "", Msg::RenameSave),
                text_input(if self.app.agent(w).is_claude() { "model (opus, sonnet…)" } else { "model" }, &self.model).on_input(Msg::ModelInput).on_submit(Msg::ModelSave).size(13).width(170).style(input_style),
                small("Set model", "", Msg::ModelSave),
            ]
            .spacing(6)
            .align_y(Alignment::Center));
            // Codex has its own (config.toml).
            let actions = if self.app.agent(w) != crate::agent::Agent::Codex {
                actions.push(row![muted("Effort").size(FS_SM), effort_picker("Default", w.effort.as_deref().unwrap_or(""), Msg::SetEffort).text_size(13).padding([4, 8])].spacing(6).align_y(Alignment::Center))
            } else {
                actions
            };
            let mut actions = actions
                .push(small("Schedule a prompt…", "", Msg::ShowSchedules))
                .push(small("New conversation…", "", Msg::AskClear(!self.confirm_clear)))
                .push((!is_concierge(w)).then(|| if w.archived { small("Unarchive", "", Msg::Archive(w.id.clone(), false)) } else { small("Archive", "", Msg::Archive(w.id.clone(), true)) }));
            if w.oneshot {
                actions = actions.push(small("Keep as a chat", "", Msg::Keep));
            }
            if w.kind == Kind::Chat {
                actions = actions.push(if w.trusted { small("Stop trusting", "", Msg::Trust(false)) } else { small("Trust this chat…", "", Msg::Trust(true)) });
            }
            // Not while its terminal runs (after a restart the window has no
            // widget on it yet; a stopped terminal shows as Stopped).
            if w.kind == Kind::Terminal && !self.terms.contains_key(&w.id) && w.status == Status::Stopped {
                actions = actions.push(small("Start Claude", "", Msg::StartTerminal));
            }
            if w.status != Status::Stopped {
                actions = actions.push(tip(
                    small("End session", "", Msg::StopProcess),
                    format!("Ends {}'s process to free memory. The next message starts it again, in the same conversation.", agent.name()),
                ));
            }
            actions = actions.push(small("Delete chat…", "danger", Msg::AskDelete));
            // Wrapped, not scrolled sideways: every action in sight.
            col = col.push(actions.wrap().vertical_spacing(6));
            // What "Always allow … here" remembered, each removable.
            if !w.allow.is_empty() {
                let mut rules = row![muted("Always allowed here:").size(12)].spacing(6).align_y(Alignment::Center);
                for r in &w.allow {
                    let label = format!("{} ✕", crate::readonly::describe(std::slice::from_ref(r)));
                    rules = rules.push(button(text(label).size(FS_SM)).padding([3, 8]).style(btn("ghost")).on_press(Msg::RemoveRule(r.clone())));
                }
                col = col.push(rules.wrap());
            }
        }
        container(col)
            .padding([8, 14])
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                text_color: Some(FG),
                ..container::Style::default()
            })
            .into()
    }

    fn chat_view<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        column![self.header(w), self.under_toasts(self.chat_body(w, true))].into()
    }

    /// Chat log and, unless read-only, the message box (no header).
    pub(super) fn chat_body<'a>(&'a self, w: &'a Workspace, writable: bool) -> Element<'a, Msg> {
        let log = self.logs.get(&w.id);
        let mut items = Column::new().spacing(10).padding([16, 22]).max_width(900);
        // Search: its matches, and the one shown (outlined).
        let hits = self.search.as_deref().map(|q| self.search_hits(q)).unwrap_or_default();
        let hit = hits.get(self.search_hit).copied();
        // The Concierge's welcome, on top: awak's own words (no AI), from
        // what waits for the user.
        if is_concierge(w) {
            let next = self.watches.iter().filter_map(|x| x.next).min();
            let (title, mut lines) = crate::concierge::greeting_from(&self.replies, &self.reviews, &self.jobs, next);
            // Plan windows that run out early, the day budget, what is paused.
            lines.extend(crate::budget::lines(&self.app));
            let mut card = column![row![concierge_avatar(40.0), column![text(title).font(BOLD).size(15), muted("Concierge · the inbox").size(12)].spacing(2)].spacing(10).align_y(Alignment::Center)].spacing(6);
            for l in lines {
                card = card.push(text(format!("• {l}")).size(13.5));
            }
            items = items.push(container(card).padding([12, 14]).width(Length::Fill).style(panel(PANEL2, BORDER)));
        }
        if let Some(log) = log {
            for (i, it) in log.items.iter().enumerate() {
                let el = self.chat_item(w, log, i, it);
                // Each can be jumped to (Your prompts, Search).
                let el = container(el).id(item_id(i));
                items = items.push(if hit == Some(i) {
                    el.padding(6).style(|_| container::Style { border: Border { color: BLUE, width: 2.0, radius: Radius::new(8) }, ..container::Style::default() })
                } else {
                    el
                });
            }
            if let Some(d) = &log.draft {
                items = items.push(markdown::view(d.items(), &self.theme).map(Msg::Link));
            }
            if log.items.is_empty() && log.draft.is_none() && log.pending.is_empty() {
                items = items.push(muted(format!("Send a message to start {} in {}.", self.app.agent(w).name(), w.cwd)));
            }
        }
        if w.status == Status::Working {
            let a = if w.activity.is_empty() { "Working…".to_string() } else { w.activity.clone() };
            // Waiting for a message (`awak wait`): it can be ended here.
            items = items.push(if w.waiting_for.is_some() {
                Element::from(row![text(a).size(13).color(BLUE), small("Stop waiting", "ghost", Msg::Interrupt)].spacing(8).align_y(Alignment::Center))
            } else {
                text(a).size(13).color(BLUE).into()
            });
        }
        // Messages Claude has not read yet, last: each joins the chat where
        // Claude takes it.
        if let Some(log) = log {
            let gone = matches!(w.status, Status::Stopped | Status::Error);
            for (uuid, it) in &log.pending {
                items = items.push(self.item(w, log, usize::MAX, it));
                // Edit while it waits in awak (or Claude is not running); once
                // with Claude, only Send now.
                // Once with Claude, nothing more to do: it reads it at its
                // next chance.
                let mut acts = row![].spacing(4);
                if gone || !log.with_claude.contains(uuid) {
                    acts = acts.push(small("Edit", "ghost", Msg::EditQueued(Some(uuid.clone()))));
                }
                if !gone && !log.with_claude.contains(uuid) {
                    acts = acts.push(small("Send now", "ghost", Msg::SendNow(uuid.clone())));
                }
                items = items.push(container(acts).align_right(Length::Fill));
            }
        }
        let log_view = scrollable(container(items).center_x(Length::Fill))
            .id(LOG_ID)
            .on_scroll(|v| Msg::LogScrolled(v.absolute_offset_reversed().y < 48.0))
            .height(Length::Fill);
        // Scrolled up: a button back to the latest message. The log is in
        // the same stack either way (its layer holds the button or nothing):
        // a different tree would make a new scrollable, back at the top.
        let log_view: Element<Msg> = if self.follow {
            stack![log_view, space()].into()
        } else {
            let down = button(text("↓").size(18).font(BOLD))
                .padding([6, 12])
                .style(|_, status| button::Style {
                    background: Some(if matches!(status, button::Status::Hovered) { PANEL2 } else { PANEL }.into()),
                    text_color: FG,
                    border: Border { color: BORDER, width: 1.0, radius: Radius::new(20) },
                    shadow: iced::Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.4), offset: iced::Vector::new(0.0, 2.0), blur_radius: 8.0 },
                    ..button::Style::default()
                })
                .on_press(Msg::ToLatest);
            let tip = iced::widget::tooltip(down, container(text("Go to the latest message").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Left);
            stack![log_view, container(tip).align_right(Length::Fill).align_bottom(Length::Fill).padding(Padding { top: 0.0, right: 28.0, bottom: 16.0, left: 0.0 })].into()
        };

        // Search in the chat: above the log.
        let log_view: Element<Msg> = match &self.search {
            Some(q) => {
                let count = match (q.trim().is_empty(), hits.len()) {
                    (true, _) => String::new(),
                    (false, 0) => "no match".into(),
                    (false, n) => format!("{} of {n}", self.search_hit + 1),
                };
                let bar = row![
                    text_input("Search this chat", q).id(SEARCH_ID).on_input(Msg::SearchText).on_submit(Msg::SearchNext(true)).size(FS_MD).style(input_style).width(Length::Fill),
                    muted(count).size(FS_SM),
                    icon_btn("↑", "Earlier match (Enter)", Msg::SearchNext(true)),
                    icon_btn("↓", "Later match", Msg::SearchNext(false)),
                    icon_btn("×", "Close search (Esc)", Msg::SearchClose),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                column![container(container(bar).max_width(900)).padding([6, 22]).center_x(Length::Fill), log_view].into()
            }
            None => log_view,
        };
        let suggesting = !self.sugg.is_empty() && self.sugg_for == super::SuggFor::Composer;
        // ↑ in an empty box: the last queued message back, to edit it.
        let recall = self.composer.text().trim().is_empty() && log.is_some_and(|l| !l.pending.is_empty());
        // An empty box lets the permission shortcuts through (Cmd/Ctrl+Enter
        // and the rest); with text in it, Enter sends as always.
        let asking = self.composer.text().trim().is_empty() && w.pending.iter().any(|p| p["terminal"] != true);
        let editor = text_editor(&self.composer)
            .id(COMPOSER_ID)
            .placeholder(if w.status == Status::Working {
                "Queue a message…"
            } else {
                match self.app.agent(w) {
                    crate::agent::Agent::Claude => "Message Claude…  (Enter sends, Shift+Enter new line; paste or drop files to attach)",
                    crate::agent::Agent::Codex => "Message Codex…  (Enter sends, Shift+Enter new line; paste or drop files to attach)",
                    crate::agent::Agent::Antigravity => "Message Antigravity…  (Enter sends, Shift+Enter new line; paste or drop files to attach)",
                }
            })
            .on_action(Msg::Composer)
            .height(Length::Shrink)
            .min_height(44)
            .max_height(260)
            .padding(10)
            .style(editor_style)
            .key_binding(move |kp| {
                let focused = matches!(kp.status, text_editor::Status::Focused { .. });
                if focused && suggesting {
                    use keyboard::key::Named;
                    match kp.key {
                        keyboard::Key::Named(Named::ArrowDown) => return Some(text_editor::Binding::Custom(Msg::SuggMove(1))),
                        keyboard::Key::Named(Named::ArrowUp) => return Some(text_editor::Binding::Custom(Msg::SuggMove(-1))),
                        keyboard::Key::Named(Named::Tab | Named::Enter) if !kp.modifiers.shift() => {
                            return Some(text_editor::Binding::Custom(Msg::SuggPick(usize::MAX)));
                        }
                        keyboard::Key::Named(Named::Escape) => return Some(text_editor::Binding::Custom(Msg::SuggClose)),
                        _ => {}
                    }
                }
                if focused && asking && kp.modifiers.command() {
                    use keyboard::key::Named;
                    match kp.key {
                        keyboard::Key::Named(Named::Enter) => return Some(text_editor::Binding::Custom(Msg::PermShortcut(true, kp.modifiers.shift()))),
                        keyboard::Key::Named(Named::Backspace) => return Some(text_editor::Binding::Custom(Msg::PermShortcut(false, false))),
                        _ => {}
                    }
                }
                if focused && recall && kp.key == keyboard::Key::Named(keyboard::key::Named::ArrowUp) {
                    Some(text_editor::Binding::Custom(Msg::EditQueued(None)))
                } else if focused && kp.key == keyboard::Key::Named(keyboard::key::Named::Enter) && !kp.modifiers.shift() {
                    Some(text_editor::Binding::Custom(Msg::Send))
                } else if super::is_paste(&kp) {
                    Some(text_editor::Binding::Custom(Msg::Paste(super::Field::Composer)))
                } else {
                    text_editor::Binding::from_key_press(kp)
                }
            });
        let send = button(text("Send").font(BOLD)).padding([10, 18]).style(btn("primary")).on_press(Msg::Send);
        let composer = container(
            container(container(column![self.attached_view(), self.suggestions(super::SuggFor::Composer), row![editor, send].spacing(8).align_y(Alignment::End), self.status_line(w)].spacing(6)).max_width(900))
                .center_x(Length::Fill),
        )
        .padding([10, 16])
        .style(|_| container::Style {
            background: Some(PANEL.into()),
            border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
            ..container::Style::default()
        });
        if writable {
            // Always a row (the panel empty when closed), so the chat keeps
            // its scroll and the message box its focus.
            let panel: Element<Msg> = match log {
                Some(l) if self.outputs_open => self.outputs_panel(l),
                Some(l) if self.prompts_open => self.prompts_panel(l),
                Some(l) if self.routine_open => self.routine_panel(w, l),
                _ => Column::new().into(),
            };
            // Its edge, to drag it wider or narrower (always there, so the
            // row keeps its shape; no width while the panel is closed).
            let open = log.is_some() && (self.outputs_open || self.prompts_open || self.routine_open);
            let edge = mouse_area(container(Column::new()).width(if open { 6 } else { 0 }).height(Length::Fill).style(|_| container::Style {
                background: Some(BORDER.into()),
                ..container::Style::default()
            }))
            .on_press(Msg::PanelGrab)
            .interaction(iced::mouse::Interaction::ResizingHorizontally);
            column![row![log_view, edge, panel, self.side_tabs(log)], self.running_strip(w), self.budget_bar(w), self.waiting_bar(w), self.switch_bar(w), self.agent_switch_bar(w), self.mcp_bar(w), self.trust_bar(w), composer].into()
        } else {
            column![log_view, container(muted("Read-only: this crew member was let go.").size(FS_SM)).padding([10, 16])].into()
        }
    }

    /// Paused at a budget: what it reached, and Raise by …, Continue once,
    /// Stop. A job's chat acts on its job.
    fn budget_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        let job = w.job.as_ref().and_then(|j| self.jobs.iter().find(|x| &x.id == j));
        let Some(p) = w.budget_pause.clone().or_else(|| job.and_then(|j| j.paused.clone())) else { return Column::new().into() };
        let step = p.step();
        let act = |a| match job.filter(|j| j.paused.is_some()) {
            Some(j) => Msg::JobBudgetAct(j.id.clone(), a),
            None => Msg::BudgetAct(w.id.clone(), a),
        };
        let held = match p.held.len() {
            0 => String::new(),
            1 => " One message waits for it.".into(),
            n => format!(" {n} messages wait for it."),
        };
        let what = if p.daily() { format!("It starts nothing new until you raise it (for today), let it go on once, or stop it; at midnight the budget is fresh.{held}") } else { format!("It starts nothing new until you raise it, let it go on once, or stop it.{held}") };
        container(
            row![
                column![text(p.text()).size(13).font(BOLD).color(ORANGE), text(what).size(FS_SM)].spacing(2).width(Length::Fill),
                button(text(format!("Raise by {}", crate::budget::usd(step))).size(13)).padding([4, 10]).style(btn("primary")).on_press(act(crate::budget::Act::Raise(step))),
                small("Continue once", "", act(crate::budget::Act::Once)),
                small("Stop", "ghost", act(crate::budget::Act::Stop)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 16])
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// A Remote Control chat waiting for an answer: its question or
    /// permission is in the terminal and on the phone, not here.
    fn waiting_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        // Its question is in the chat, with its answers (term::answer_question).
        if !(w.chat_view && w.status == Status::Waiting) || w.pending.iter().any(|p| p["terminal"] == true) {
            return Column::new().into();
        }
        let what = if w.activity.is_empty() { format!("{} is waiting for you", self.app.agent(w).name()) } else { w.activity.clone() };
        // A permission read off its terminal: answered here too.
        let asking = crate::term::asking(&w.id);
        let mut info = column![text(what).size(13).font(BOLD).color(ORANGE)].spacing(2).width(Length::Fill);
        let mut buttons = row![].spacing(8).align_y(Alignment::Center);
        match &asking {
            Some(t) => {
                info = info.push(text(t.clone()).size(FS_SM).font(iced::Font::MONOSPACE));
                buttons = buttons.push(small("Allow", "primary", Msg::AnswerPermission(w.id.clone(), true))).push(small("Deny", "", Msg::AnswerPermission(w.id.clone(), false)));
            }
            None => info = info.push(text("Answer it in the Claude app on your phone, or in this chat's terminal.").size(FS_SM)),
        }
        buttons = buttons.push(small("Show terminal", if asking.is_some() { "ghost" } else { "primary" }, Msg::ToggleTermView(w.id.clone())));
        container(row![info, buttons].spacing(8).align_y(Alignment::Center))
        .padding([8, 16])
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// MCP servers this chat's Claude could not use (Slack signed out,
    /// Claude in Chrome not there), each with how to connect it.
    fn mcp_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        if w.mcp_issues.is_empty() {
            return Column::new().into();
        }
        let account = self.app.account(w.account.as_deref()).map(|a| a.name).unwrap_or_else(|| "Default".into());
        let mut col = column![].spacing(6);
        let mut sign_in = false;
        let mut connectors = false;
        for (name, status) in &w.mcp_issues {
            let (what, how) = crate::app::mcp_guidance(name, status, &account);
            if name.starts_with("claude.ai ") {
                connectors = true;
            } else {
                sign_in |= !name.contains("chrome");
            }
            col = col.push(column![text(what).size(13).font(BOLD).color(ORANGE), text(how).size(FS_SM)].spacing(2));
        }
        let mut buttons = row![].spacing(8);
        if sign_in {
            buttons = buttons.push(small("Connect…", "primary", Msg::McpConnect(w.id.clone())));
        }
        if connectors {
            buttons = buttons.push(small("claude.ai connectors", "", Msg::OpenUrl("https://claude.ai/settings/connectors".into())));
        }
        if w.mcp_issues.iter().any(|(n, _)| n.contains("chrome")) {
            buttons = buttons.push(small("Get Claude in Chrome", "", Msg::OpenUrl("https://claude.ai/chrome".into())));
        }
        buttons = buttons.push(small("Not now", "ghost", Msg::McpDismiss(w.id.clone())));
        container(column![col, buttons].spacing(8))
            .padding([8, 16])
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL2.into()),
                border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
                text_color: Some(FG),
                ..container::Style::default()
            })
            .into()
    }

    /// A chat switching account, step by step: compacting on the old account
    /// (so the new one starts from the summary), then moving and carrying on.
    fn switch_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        let Some(to) = &w.moving_to else { return Column::new().into() };
        let name = |a: Option<&str>| self.app.account(a).map(|x| x.name).unwrap_or_else(|| "Default".into());
        let (from, to) = (name(w.account.as_deref()), name(Some(to)));
        let spin = ["◐", "◓", "◑", "◒"][(self.frame / 4 % 4) as usize];
        container(
            column![
                text(format!("{spin} Switching this chat from {from} to {to}")).size(13).font(BOLD).color(ORANGE),
                text(format!("1. Compacting the conversation on {from}, so {to} starts from a summary   (now)")).size(FS_SM),
                muted(format!("2. Moving it to {to}")).size(FS_SM),
                muted("3. Carrying on there (your queued messages go next)").size(FS_SM),
            ]
            .spacing(3),
        )
        .padding([8, 16])
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// A switch to the other agent, before it happens: what carries over
    /// and what does not, then Switch or Cancel.
    fn agent_switch_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        let Some((_, account)) = self.agent_switch.as_ref().filter(|(id, _)| *id == w.id) else { return Column::new().into() };
        let (from, to) = (self.app.agent(w), self.app.agent_of(Some(account)));
        let name = self.app.account(Some(account)).map(|a| a.name).unwrap_or_default();
        container(
            column![
                text(format!("⚠ Switch this chat from {from} to {to} ({name})?")).size(13.5).font(BOLD).color(ORANGE),
                text(format!(
                    "{to} goes on with this conversation: its messages, the commands and tools {from} ran and their output \
(long output shortened) are carried over. What does not carry over: {from}'s own reasoning, images, and in a very long \
chat the oldest part, which {to} gets as a short summary. Switching may take a moment."
                ))
                .size(FS_SM),
                row![
                    button(text(format!("Switch to {to}")).size(13)).padding([4, 12]).style(btn("primary")).on_press(Msg::AgentSwitch(true)),
                    button(text("Cancel").size(13)).padding([4, 12]).style(btn("ghost")).on_press(Msg::AgentSwitch(false)),
                ]
                .spacing(8),
            ]
            .spacing(6),
        )
        .padding([10, 16])
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// Claude ignores this folder's own settings until its account trusts
    /// the folder (its dialog, which `-p` never shows): asked here instead.
    fn trust_bar<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        if !w.ask_trust {
            return Column::new().into();
        }
        let account = self.app.account(w.account.as_deref()).map(|a| a.name).unwrap_or_else(|| "Default".into());
        let msg = format!("Claude does not trust {} for {account}, so it ignores this folder's own settings (allowed commands, MCP servers).", self.short_path(&w.cwd));
        container(
            row![
                text(msg).size(13).width(Length::Fill),
                small("Trust folder", "primary", Msg::TrustFolder(w.id.clone(), true)),
                small("Not now", "ghost", Msg::TrustFolder(w.id.clone(), false)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 16])
        .style(|_| container::Style {
            background: Some(PANEL2.into()),
            border: Border { color: ORANGE, width: 1.0, radius: Radius::default() },
            text_color: Some(FG),
            ..container::Style::default()
        })
        .into()
    }

    /// The tabs on the chat's right edge, each opening a panel beside them
    /// (Outputs for now; room for more).
    fn side_tabs<'a>(&'a self, log: Option<&'a ChatLog>) -> Element<'a, Msg> {
        let made = log.map_or(0, |l| l.outputs.len());
        // Each tab: its icon, its name (an icon alone said little), and a
        // count; "!" where something went wrong.
        let face = |icon: &'static str, name: &'static str, n: usize, on: bool, bad: bool| {
            let count = if bad { "!".to_string() } else if n > 0 { n.to_string() } else { String::new() };
            column![
                text(icon).size(FS_LG),
                text(name).size(FS_XS).color(if on { FG } else { MUTED }).wrapping(iced::widget::text::Wrapping::None),
                text(count).size(FS_XS).font(if bad { BOLD } else { Font::DEFAULT }).color(if bad { ORANGE } else if on { FG } else { MUTED }),
            ]
            .spacing(1)
            .align_x(Alignment::Center)
        };
        let open = self.outputs_open;
        let tab = button(face("📦", "Outputs", made, open, false))
            .width(Length::Fill)
            .padding([8, 2])
            .style(btn(if open { "" } else { "ghost" }))
            .on_press(Msg::ToggleOutputs);
        let tab = iced::widget::tooltip(tab, container(text("Outputs: links and files this chat made").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Left);
        let mine = self.prompts.len();
        let on = self.prompts_open;
        let prompts = button(face("💬", "Prompts", mine, on, false))
            .width(Length::Fill)
            .padding([8, 2])
            .style(btn(if on { "" } else { "ghost" }))
            .on_press(Msg::TogglePrompts);
        let prompts = iced::widget::tooltip(prompts, container(text("Your prompts in this chat: find one and jump to it").size(12)).padding([4, 8]).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Left);
        // Routine checks (a schedule, a watch) on this chat: a dot says how
        // they run; quiet runs are listed there, not in the chat.
        let id = self.selected.clone().unwrap_or_default();
        let checks = self.app.schedules.lock().unwrap().iter().filter(|s| s.workspace == id && s.enabled).count() + self.watches.iter().filter(|w| w.workspace == id).count();
        let trouble = self.app.schedules.lock().unwrap().iter().any(|s| s.workspace == id && s.enabled && s.last_error.is_some()) || self.watches.iter().any(|w| w.workspace == id && w.problem.is_some());
        let ron = self.routine_open;
        let routine = button(face("⏱", "Routine", checks, ron, trouble))
            .width(Length::Fill)
            .padding([8, 2])
            .style(btn(if ron { "" } else { "ghost" }))
            .on_press(Msg::ToggleRoutine);
        let routine = iced::widget::tooltip(
            routine,
            container(text(if trouble { "Routine checks: one had a problem. Schedules and watches, and how their runs went" } else { "Routine checks: schedules and watches, and how their runs went" }).size(12)).padding([4, 8]).max_width(300).style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Left,
        );
        container(column![tab, prompts, routine].spacing(4).padding([8, 3]))
            .width(RAIL_W)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// Routine checks on this chat: its schedules and watches (when, how the
    /// last went, what is next) and their recent runs. Quiet runs ("Nothing
    /// new") are listed here instead of in the chat.
    fn routine_panel<'a>(&'a self, w: &'a Workspace, log: &'a ChatLog) -> Element<'a, Msg> {
        let head = row![text("ROUTINE CHECKS").size(FS_XS).color(MUTED).width(Length::Fill), icon_btn("✕", "Close (Esc)", Msg::ToggleRoutine)].align_y(Alignment::Center);
        let hm = |t: chrono::DateTime<chrono::Utc>| t.with_timezone(&chrono::Local).format("%H:%M").to_string();
        let mut list = Column::new().spacing(10);
        let schedules: Vec<crate::sched::Schedule> = self.app.schedules.lock().unwrap().iter().filter(|s| s.workspace == w.id && s.enabled).cloned().collect();
        let watches: Vec<&crate::pagewatch::PageWatch> = self.watches.iter().filter(|x| x.workspace == w.id).collect();
        let entry = |name: String, every: String, when: String, problem: Option<String>| {
            let (dot, c) = if problem.is_some() { ("!", ORANGE) } else { ("✓", GREEN) };
            let mut col = column![
                row![text(dot).size(FS_XS).color(c), text(name).size(13).font(BOLD), space().width(Length::Fill), muted(every).size(FS_XS)].spacing(6).align_y(Alignment::Center),
                muted(when).size(FS_XS),
            ]
            .spacing(2);
            if let Some(p) = problem {
                col = col.push(text(crate::app::shorten(&p, 140)).size(FS_XS).color(ORANGE));
            }
            col
        };
        for s in &schedules {
            let last = s.last_run.map(|t| format!("last {}", hm(t))).unwrap_or_else(|| "not run yet".into());
            let next = s.next_run.map(|t| format!(" · next {}", hm(t))).unwrap_or_default();
            list = list.push(entry(s.name.clone(), crate::sched::every(&s.cron), format!("{last}{next}"), s.last_error.clone()));
        }
        for x in &watches {
            let name = x.name.strip_prefix(crate::ops::WATCH).unwrap_or(&x.name).to_string();
            let last = x.last.map(|t| format!("last {}", hm(t))).unwrap_or_else(|| "not looked yet".into());
            let next = x.next.map(|t| format!(" · next {}", hm(t))).unwrap_or_default();
            let waiting = if x.waiting.is_empty() { String::new() } else { format!(" · {} new, waiting", x.waiting.len()) };
            list = list.push(entry(crate::app::shorten(&name, 40), format!("every {} min · no AI", x.every), format!("{last}{next}{waiting}"), x.problem.clone()));
        }
        if schedules.is_empty() && watches.is_empty() {
            list = list.push(muted("No routine checks on this chat.").size(FS_SM));
        }
        list = list.push(hr()).push(text("RECENT RUNS").size(FS_XS).color(MUTED));
        if log.routines.is_empty() {
            list = list.push(muted("None yet.").size(12));
        }
        for r in log.routines.iter().rev().take(30) {
            let from = r.from.strip_prefix("schedule ").unwrap_or(&r.from).to_string();
            let found = !r.quiet;
            list = list.push(
                column![
                    row![muted(r.at.clone()).size(FS_XS), muted(from).size(FS_XS), space().width(Length::Fill), if found { text("in the chat").size(FS_XS).color(BLUE) } else { muted("quiet").size(FS_XS) }].spacing(6),
                    text(crate::app::shorten(&r.text.split_whitespace().collect::<Vec<_>>().join(" "), 140)).size(12).color(if found { FG } else { MUTED }),
                ]
                .spacing(1),
            );
        }
        container(column![head, scrollable(list).height(Length::Fill)].spacing(8))
            .width(self.side_w(false))
            .height(Length::Fill)
            .padding([10, 10])
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// Every message you sent in this chat, newest first, filtered by what
    /// is typed; a click scrolls the chat to it, ⧉ copies it.
    fn prompts_panel<'a>(&'a self, _log: &'a ChatLog) -> Element<'a, Msg> {
        let head = row![text("YOUR PROMPTS").size(FS_XS).color(MUTED).width(Length::Fill), icon_btn("✕", "Close (Esc)", Msg::TogglePrompts)].align_y(Alignment::Center);
        let filter = iced::widget::text_input("Find…", &self.prompts_filter).id(PROMPTS_FILTER_ID).on_input(Msg::PromptsFilter).size(13).padding([5, 8]).style(input_style);
        let words: Vec<String> = self.prompts_filter.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut list = Column::new().spacing(2);
        let mut n = 0;
        // Yours (`prompts`, kept apart from the log), newest first: older ones too.
        for (k, (full, seq)) in self.prompts.iter().enumerate().rev() {
            let hay = full.to_lowercase();
            if !words.iter().all(|w| hay.contains(w)) {
                continue;
            }
            n += 1;
            let when = crate::app::App::sent_at(*seq)
                .map(|t| {
                    let t = t.with_timezone(&chrono::Local);
                    if t.date_naive() == chrono::Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%a %d %b %H:%M").to_string() }
                })
                .unwrap_or_default();
            let body = column![muted(when).size(FS_XS), text(crate::app::shorten(&full.split_whitespace().collect::<Vec<_>>().join(" "), 160)).size(FS_SM)].spacing(1);
            let line = button(body).width(Length::Fill).padding([5, 6]).style(btn("ghost")).on_press(Msg::JumpTo(k));
            list = list.push(row![line, icon_btn("⧉", "Copy this prompt", Msg::CopyText(full.clone()))].align_y(Alignment::Start));
        }
        if n == 0 {
            list = list.push(muted(if words.is_empty() { "Nothing sent yet." } else { "No prompt has those words." }).size(FS_SM));
        }
        // Out of the way at the bottom: what this chat worked out, kept as a skill.
        let make = button(text("Make a skill from this chat…").size(12))
            .width(Length::Fill)
            .padding([5, 8])
            .style(btn("ghost"))
            .on_press_maybe((!self.prompts.is_empty()).then_some(Msg::MakeSkill));
        let make = iced::widget::tooltip(
            make,
            container(text("The chat drafts a Claude Code skill (SKILL.md) of what worked here; you save it under Knowledge → Skills, for all projects or this one").size(12))
                .padding([4, 8])
                .max_width(300)
                .style(panel(PANEL2, BORDER)),
            iced::widget::tooltip::Position::Top,
        );
        container(column![head, filter, scrollable(list).height(Length::Fill), hr(), make].spacing(8))
            .width(self.side_w(false))
            .height(Length::Fill)
            .padding([10, 10])
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// The chat's outputs: its links by kind (pull requests, tickets,
    /// builds, artifacts, others) and the files it wrote; each opens.
    fn outputs_panel<'a>(&'a self, log: &'a ChatLog) -> Element<'a, Msg> {
        use crate::outputs::Kind;
        // A pull request, issue or ticket opened beside the chat: its tab instead.
        if let Some(url) = &self.item_tab {
            return self.item_panel(url);
        }
        let o = &log.outputs;
        let mut col = column![self.panel_tabs()].spacing(10);
        if o.is_empty() {
            col = col.push(muted("Links and files show here: the ones you give, and the pull requests, tickets, builds, artifacts, pages and files this chat makes.").size(FS_SM));
        }
        let link = |l: &'a crate::outputs::Link| {
            button(column![text(crate::app::shorten(&l.label, 44)).size(13).color(BLUE), muted(crate::app::shorten(&l.url, 52)).size(FS_XS)].spacing(1))
                .width(Length::Fill)
                .padding([3, 6])
                .style(btn("ghost"))
                .on_press(Msg::LinkOpen(l.url.clone()))
        };
        // The links you gave, then what the chat made or found.
        if !o.asked.is_empty() {
            let mut group = column![text("FROM YOU").size(FS_XS).color(MUTED)].spacing(2);
            for l in &o.asked {
                group = group.push(link(l));
            }
            col = col.push(group);
            if !o.links.is_empty() || !o.files.is_empty() {
                col = col.push(text("FROM THIS CHAT").size(FS_XS).color(MUTED));
            }
        }
        for kind in [Kind::Pr, Kind::Ticket, Kind::Build, Kind::Artifact, Kind::Web] {
            let links: Vec<_> = o.links.iter().filter(|l| l.kind == kind).collect();
            if links.is_empty() {
                continue;
            }
            let mut group = column![text(kind.title()).font(BOLD).size(FS_SM)].spacing(2);
            for l in links {
                group = group.push(
                    button(column![text(crate::app::shorten(&l.label, 44)).size(13).color(BLUE), muted(crate::app::shorten(&l.url, 52)).size(FS_XS)].spacing(1))
                        .width(Length::Fill)
                        .padding([3, 6])
                        .style(btn("ghost"))
                        .on_press(Msg::LinkOpen(l.url.clone())),
                );
            }
            col = col.push(group);
        }
        if !o.files.is_empty() {
            let mut group = column![text("Files written").font(BOLD).size(FS_SM)].spacing(2);
            for f in &o.files {
                let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.clone());
                group = group.push(
                    button(column![text(crate::app::shorten(&name, 44)).size(13), muted(crate::app::shorten(&self.short_path(f), 52)).size(FS_XS)].spacing(1))
                        .width(Length::Fill)
                        .padding([3, 6])
                        .style(btn("ghost"))
                        .on_press(Msg::OpenUrl(f.clone())),
                );
            }
            col = col.push(group);
        }
        container(scrollable(container(col).padding([12, 12])).height(Length::Fill))
            .width(self.side_w(false))
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// The files in the message being written: thumbnails (images) or
    /// chips, each with ✕ to take it out. Always a Column (empty when none):
    /// a different widget here would take the focus from the message box.
    fn attached_view(&self) -> Element<'_, Msg> {
        let (_, files) = crate::uploads::attachments(&self.composer.text());
        let mut col = Column::new();
        if files.is_empty() {
            return col.into();
        }
        let mut r = iced::widget::Row::new().spacing(6);
        for p in files {
            let name = crate::uploads::shown_name(&p);
            let body: Element<Msg> = if crate::uploads::is_image(&p) {
                iced::widget::image(iced::widget::image::Handle::from_path(&p)).height(64).content_fit(iced::ContentFit::Contain).into()
            } else {
                text(format!("📎 {}", crate::app::shorten(&name, 30))).size(FS_SM).into()
            };
            r = r.push(
                container(
                    row![
                        button(body).padding(2).style(btn("ghost")).on_press(Msg::OpenUrl(p.display().to_string())),
                        icon_btn("✕", "Remove this attachment", Msg::Unattach(p.clone())),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Start),
                )
                .padding(4)
                .style(panel(PANEL2, BORDER)),
            );
        }
        col = col.push(r.wrap().vertical_spacing(6));
        col.into()
    }

    /// "Running now": the sub-agents still at work, nested ones indented,
    /// with what each is doing. Always in view above the message box, so
    /// they stay visible when the chat scrolls on (empty when none run).
    fn running_strip<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        let Some(log) = self.logs.get(&w.id) else { return Column::new().into() };
        let running = log.running();
        if running.is_empty() {
            return Column::new().into();
        }
        // Over two, folded to one line unless opened by hand; opened, it
        // scrolls: however many run, the chat keeps its room.
        let open = self.run_open.unwrap_or(running.len() <= 2);
        let mut head = row![text(if open { "▾" } else { "▸" }).size(12).color(MUTED), muted(format!("RUNNING NOW · {}", running.len())).size(FS_XS)].spacing(6).align_y(Alignment::Center);
        if !open && let Some(s) = running.last().and_then(|(_, id)| log.subs.get(id)) {
            head = head.push(text(crate::app::shorten(&s.desc, 90)).size(FS_SM).wrapping(iced::widget::text::Wrapping::None));
        }
        let mut col = column![button(head).padding([3, 6]).width(Length::Fill).style(btn("ghost")).on_press(Msg::ToggleRunning(!open))].spacing(3);
        if open {
            let mut list = Column::new().spacing(3).padding(Padding { top: 0.0, right: 14.0, bottom: 0.0, left: 6.0 });
            for (depth, id) in &running {
                let Some(s) = log.subs.get(id) else { continue };
                let doing = match s.progress.as_str() {
                    "" if s.command => String::new(),
                    "" => "working…".into(),
                    p => crate::app::shorten(p, 90),
                };
                let mut line = row![
                    space().width(Length::Fixed((*depth.min(&4) * 18) as f32)),
                    text(if *depth > 0 { "↳" } else { "⎇" }).size(12).color(BLUE),
                    text(s.kind.clone()).font(BOLD).size(FS_SM).color(ACCENT),
                    text(crate::app::shorten(&s.desc, 48)).size(FS_SM),
                    text(doing).size(12).color(BLUE).width(Length::Fill),
                ]
                .spacing(6)
                .align_y(Alignment::Center);
                if s.uses > 0 || s.tokens > 0 {
                    line = line.push(muted(format!("{} tools · {}k", s.uses, s.tokens / 1000)).size(FS_XS));
                }
                list = list.push(line);
            }
            col = col.push(container(scrollable(list).width(Length::Fill)).max_height(150));
        }
        container(container(col).max_width(900))
            .center_x(Length::Fill)
            .padding([8, 16])
            .style(|_| container::Style {
                background: Some(PANEL.into()),
                border: Border { color: BORDER, width: 1.0, radius: Radius::default() },
                ..container::Style::default()
            })
            .into()
    }

    /// The completion list for a box (empty when closed or for another).
    pub(super) fn suggestions(&self, at: super::SuggFor) -> Element<'_, Msg> {
        // Always a Column, list or not: swapping the widget kind here made
        // iced rebuild the composer's state and drop its keyboard focus.
        let mut col = Column::new().spacing(2);
        if self.sugg.is_empty() || self.sugg_for != at {
            return col.into();
        }
        for (i, s) in self.sugg.iter().enumerate() {
            let kind = if i == self.sugg_sel { "primary" } else { "ghost" };
            col = col.push(button(text(s.as_str()).font(MONO).size(13)).padding([4, 10]).width(Length::Fill).style(btn(kind)).on_press(Msg::SuggPick(i)));
        }
        col.push(muted("↑↓ to choose · Tab or Enter to insert · Esc to close").size(FS_XS)).into()
    }

    /// A chat item with its right-click menu, or as selectable text.
    /// Reply drafts a message names (by id) that still wait for the user:
    /// sent or ignored right here, as on the Replies page.
    fn reply_buttons<'a>(&'a self, raw: &str) -> Element<'a, Msg> {
        let waiting = crate::replies::named_in(&self.replies, raw);
        let mut col = column![].spacing(4);
        for r in waiting {
            let who = if r.from.is_empty() { "the message".to_string() } else { r.from.clone() };
            col = col.push(
                container(
                    column![
                        text(format!("Reply to {who}{}:", if r.place.is_empty() { String::new() } else { format!(" in {}", r.place) })).size(FS_SM).color(MUTED),
                        text(crate::app::shorten(&r.text, 400)).size(13.5),
                        row![
                            small("Reply", "primary", Msg::ReplySend(r.id.clone())),
                            small("Discard", "", Msg::ReplyDiscard(r.id.clone())),
                            small("Edit in Replies", "ghost", Msg::ShowReplies),
                        ]
                        .spacing(6),
                    ]
                    .spacing(4),
                )
                .padding(10)
                .style(panel(PANEL2, BORDER)),
            );
        }
        col.into()
    }

    fn chat_item<'a>(&'a self, w: &'a Workspace, log: &'a ChatLog, i: usize, it: &'a Item) -> Element<'a, Msg> {
        if matches!(it, Item::Result { .. } | Item::Sys { .. }) {
            return self.item(w, log, i, it);
        }
        let body: Element<Msg> = match log.selecting.get(&i) {
            Some(content) => column![
                text_editor(content)
                    .on_action(move |a| Msg::SelAction(i, a))
                    .height(Length::Shrink)
                    .padding(10)
                    .font(if matches!(it, Item::Tool { .. }) { MONO } else { Font::DEFAULT })
                    .size(FS_MD)
                    .style(|t, s| text_editor::Style { border: Border { color: BLUE, width: 1.0, radius: Radius::new(8) }, ..editor_style(t, s) }),
                row![
                    muted("Drag to select, then Cmd/Ctrl+C").size(FS_XS),
                    space().width(Length::Fill),
                    small("Copy all", "ghost", Msg::CopyItem(i)),
                    small("Done", "", Msg::EndSelect(i)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(4)
            .into(),
            None => {
                let area = mouse_area(self.item(w, log, i, it)).on_right_press(Msg::Menu(i));
                // Double-click a message to select its text (tools toggle on click).
                if matches!(it, Item::Tool { .. }) { area.into() } else { area.on_double_click(Msg::SelectItem(i)).into() }
            }
        };
        if log.menu != Some(i) {
            return body;
        }
        let mut menu = row![small("Copy text", "", Msg::CopyItem(i)), small("Select text", "", Msg::SelectItem(i))]
            .spacing(6)
            .align_y(Alignment::Center);
        // Pull requests, issues and tickets: in awak (beside the chat) or in
        // the browser. The one right-clicked first, else each in the message.
        let sites = self.item_sites();
        let item = |u: &str| crate::items::Item::parse(u, &sites);
        let plain = log.plain(i);
        let mut links = super::log::links(&plain);
        if let Some(site) = log.outputs.jira_site() {
            for (_, k) in crate::outputs::ticket_keys(&plain) {
                let u = format!("{site}/browse/{k}");
                if !links.contains(&u) {
                    links.push(u);
                }
            }
        }
        let prs: Vec<String> = match &self.hover_url {
            Some(u) if item(u).is_some() => vec![u.clone()],
            _ => links.iter().filter(|u| item(u).is_some()).take(3).cloned().collect(),
        };
        for url in &prs {
            let name = item(url).map(|x| x.short()).unwrap_or_default();
            menu = menu.push(button(text(format!("Open {name} in awak")).size(13)).padding([4, 10]).style(btn("primary")).on_press(Msg::ItemShow(url.clone())));
            menu = menu.push(button(text(format!("Open {name} in the browser")).size(13)).padding([4, 10]).style(btn("")).on_press(Msg::OpenUrl(url.clone())));
        }
        for url in links.into_iter().take(6) {
            let label = format!("Copy link  {}", crate::app::shorten(&url, 48));
            menu = menu.push(button(text(label).size(13)).padding([4, 10]).style(btn("")).on_press(Msg::Copy(url)));
        }
        menu = menu.push(icon_btn("✕", "Close", Msg::Menu(i)));
        column![
            body,
            container(menu.wrap()).padding(6).style(panel(PANEL2, INPUT_BORDER)),
        ]
        .spacing(4)
        .into()
    }

    /// A sub-agent: what it is, how far along, and (open) its own steps,
    /// sub-agents of its own nested inside.
    fn sub_card<'a>(&'a self, log: &'a ChatLog, id: &'a str) -> Element<'a, Msg> {
        let Some(s) = log.subs.get(id) else { return space().height(0).into() };
        let color = match s.status.as_str() {
            "completed" => GREEN,
            "running" => BLUE,
            _ => RED,
        };
        let state = if s.status == "running" { if s.progress.is_empty() { "working…".to_string() } else { s.progress.clone() } } else { s.status.clone() };
        let mut head = row![
            text(if log.sub_open(id) { "▾" } else { "▸" }).size(12).color(MUTED),
            text(&s.kind).font(BOLD).size(13).color(ACCENT),
            text(&s.desc).size(13),
            text(crate::app::shorten(&state, 80)).size(12).color(color).width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if s.uses > 0 || s.tokens > 0 {
            head = head.push(muted(format!("{} tools · {}k tokens", s.uses, s.tokens / 1000)).size(FS_XS));
        }
        let mut col = column![button(head).padding([6, 10]).width(Length::Fill).style(btn("ghost")).on_press(Msg::ToggleSub(id.to_string()))].spacing(4);
        if log.sub_open(id) {
            let mut steps = Column::new().spacing(4).padding(Padding { top: 0.0, right: 10.0, bottom: 6.0, left: 18.0 });
            for it in &s.items {
                steps = steps.push(match it {
                    Item::Text { raw, .. } => Element::from(text(raw.as_str()).size(13.5)),
                    Item::Thinking(_) => muted("thinking…").size(12).into(),
                    Item::Tool { name, summary, result, .. } => row![
                        text(name.as_str()).font(BOLD).size(FS_SM).color(ACCENT),
                        text(crate::app::shorten(summary, 120)).font(MONO).size(12).color(MUTED).width(Length::Fill),
                        text(match result {
                            None => "…",
                            Some((_, true)) => "✗",
                            Some(_) => "✓",
                        })
                        .size(12)
                        .color(if matches!(result, Some((_, true))) { RED } else { MUTED }),
                    ]
                    .spacing(8)
                    .into(),
                    Item::Agent { id } => self.sub_card(log, id),
                    _ => space().height(0).into(),
                });
            }
            if s.items.is_empty() {
                // No messages of its own (an agent a sub-agent started): its
                // progress lines are its steps.
                if s.history.is_empty() {
                    steps = steps.push(muted(if s.fork { "Claude shows a forked command's steps when it finishes." } else if s.command { "Runs in the background; its output goes to the agent." } else { "No steps yet." }).size(12));
                }
                for h in &s.history {
                    steps = steps.push(muted(format!("· {}", crate::app::shorten(h, 140))).size(FS_SM));
                }
            }
            col = col.push(steps);
        }
        // A command has nobody to message.
        if s.status == "running" && !s.command {
            let typed = self.sub_msgs.get(id).map(String::as_str).unwrap_or("");
            col = col.push(
                container(
                    row![
                        text_input("Message this sub-agent…", typed)
                            .on_input(move |v| Msg::SubInput(id.to_string(), v))
                            .on_submit(Msg::SubSend(id.to_string()))
                            .size(13)
                            .style(input_style),
                        small("Send", "", Msg::SubSend(id.to_string())),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding(Padding { top: 0.0, right: 10.0, bottom: 8.0, left: 18.0 }),
            );
        }
        container(col).width(Length::Fill).style(panel(PANEL, color)).into()
    }

    fn item<'a>(&'a self, w: &'a Workspace, log: &'a ChatLog, i: usize, it: &'a Item) -> Element<'a, Msg> {
        match it {
            Item::Agent { id } => self.sub_card(log, id),
            // The Concierge's own word: its face beside it, no copy button.
            Item::Concierge(t) => row![concierge_avatar(22.0), text(t.as_str()).size(FS_MD).color(MUTED).font(Font { style: iced::font::Style::Italic, ..Font::DEFAULT })]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            Item::User { from, shown, files, queue, at, .. } => {
                let mut c = column![].spacing(4).align_x(Alignment::End);
                if let Some(f) = from {
                    c = c.push(text(format!("from {f}")).size(FS_XS).color(PURPLE));
                }
                // Where it is, as a messenger shows it, under the message:
                // ⏳ waiting in awak, ✓ with Claude, ✓✓ read. Waiting with no
                // Claude to read it (it stopped, awak was closed): not
                // delivered (awak sends it when Claude starts again).
                use super::log::Queue;
                let gone = matches!(w.status, Status::Stopped | Status::Error);
                let queue = if matches!(queue, Queue::Queued | Queue::Sent) && gone { Queue::Lost } else { *queue };
                let (mark, mark_color) = match queue {
                    Queue::Queued => ("⏳", ORANGE),
                    Queue::Sent => ("✓", MUTED),
                    Queue::Taken => ("✓✓", BLUE),
                    Queue::Lost => ("⚠ not delivered", RED),
                    Queue::Old => ("", MUTED),
                };
                let border = if queue == Queue::Lost { RED } else { BORDER };
                // Attached files: images as thumbnails, others as chips; a
                // click opens the file.
                if !files.is_empty() {
                    let mut r = iced::widget::Row::new().spacing(6);
                    for p in files {
                        let name = crate::uploads::shown_name(p);
                        let body: Element<Msg> = if crate::uploads::is_image(p) {
                            column![
                                iced::widget::image(iced::widget::image::Handle::from_path(p)).height(120).content_fit(iced::ContentFit::Contain),
                                muted(crate::app::shorten(&name, 28)).size(FS_XS),
                            ]
                            .spacing(3)
                            .align_x(Alignment::Center)
                            .into()
                        } else {
                            text(format!("📎 {}", crate::app::shorten(&name, 40))).size(13).into()
                        };
                        r = r.push(button(body).padding([6, 8]).style(btn("")).on_press(Msg::OpenUrl(p.display().to_string())));
                    }
                    c = c.push(r.wrap().vertical_spacing(6));
                }
                // awak's own long messages (a schedule's or a check's task):
                // one line, opened on demand.
                let folded = from.is_some() && shown.chars().count() > 280 && !log.expanded.contains(&i);
                if from.is_some() && shown.chars().count() > 280 {
                    let first = shown.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                    let line = if folded { crate::app::shorten(first, 110) } else { String::new() };
                    c = c.push(
                        row![muted(line).size(13), button(text(if folded { "show all" } else { "hide" }).size(12).color(BLUE)).padding([0, 4]).style(btn("ghost")).on_press(Msg::ToggleTool(i))]
                            .spacing(6)
                            .align_y(Alignment::Center),
                    );
                }
                if !folded && (!shown.is_empty() || files.is_empty()) {
                    // Commands, @-files and links stand out; links open.
                    let known = crate::complete::known(&self.app, &w.cwd);
                    let spans: Vec<iced::widget::text::Span<'_, String>> = super::rich::message_parts_with(shown, &known)
                        .into_iter()
                        .map(|(t, part)| {
                            use super::rich::Part;
                            let s = iced::widget::span(t.clone());
                            match part {
                                Part::Plain => s,
                                Part::Command => s.color(ACCENT).font(BOLD),
                                Part::Mention => s.color(PURPLE),
                                Part::Link => s.color(BLUE).underline(true).link(t),
                            }
                        })
                        .collect();
                    let msg = iced::widget::rich_text(spans).on_link_click(Msg::OpenUrl).size(FS_MD);
                    c = c.push(container(msg).padding([8, 12]).max_width(640).style(panel(PANEL2, border)));
                }
                // When it was sent, then where it is.
                let mut foot = row![].spacing(6).align_y(Alignment::Center);
                if !at.is_empty() {
                    foot = foot.push(muted(at.as_str()).size(FS_XS));
                }
                // With Claude: one tick; read: two overlapping, as a messenger
                // draws them (no single character for that).
                match queue {
                    Queue::Sent => foot = foot.push(ticks(false, mark_color)),
                    Queue::Taken => foot = foot.push(ticks(true, mark_color)),
                    _ if !mark.is_empty() => foot = foot.push(text(mark).size(FS_XS).color(mark_color)),
                    _ => {}
                }
                c = c.push(foot);
                container(c).align_right(Length::Fill).into()
            }
            // Selectable as it is: drag, then Cmd/Ctrl+C (rich.rs).
            Item::Text { raw, rich, .. } => column![
                super::rich::Hand::new(mouse_area(text_editor(&rich.content)
                    .on_action(move |a| Msg::RichAction(i, a))
                    .highlight_with::<super::rich::Hl>(rich.spans.clone(), super::rich::format)
                    .height(Length::Shrink)
                    .padding(0)
                    .size(15)
                    .line_height(1.45)
                    .style(|_, _| text_editor::Style {
                        background: Color::TRANSPARENT.into(),
                        border: Border::default(),
                        placeholder: MUTED,
                        value: FG,
                        selection: Color { a: 0.35, ..BLUE },
                    }))
                .on_release(Msg::RichRelease)
                .on_move(move |p| Msg::RichHover(i, Some(p)))
                .on_exit(Msg::RichHover(i, None)), self.hover_link == Some(i)),
                button(muted("Copy").size(FS_XS)).padding([4, 8]).style(btn("ghost")).on_press(Msg::Copy(raw.clone())),
                self.reply_buttons(raw),
            ]
            .spacing(2)
            .into(),
            Item::Thinking(t) => {
                let open = log.expanded.contains(&i);
                let mut c = column![button(text("thinking").size(12).color(MUTED).font(Font { style: iced::font::Style::Italic, ..Font::DEFAULT })).style(btn("ghost")).padding([2, 6]).on_press(Msg::ToggleTool(i))];
                if open {
                    c = c.push(text(t).size(FS_SM).color(MUTED));
                }
                c.into()
            }
            Item::Tool { name, summary, input, result } => {
                let open = log.expanded.contains(&i);
                let mut head = row![text(name).font(BOLD).size(13).color(ACCENT), text(summary).font(MONO).size(12).color(MUTED).width(Length::Fill)]
                    .spacing(8)
                    .align_y(Alignment::Center);
                match result {
                    None => head = head.push(text("running…").size(FS_XS).color(BLUE)),
                    Some((_, true)) => head = head.push(text("error").size(FS_XS).color(RED)),
                    _ => {}
                }
                let mut c = column![button(head).width(Length::Fill).padding([6, 10]).style(btn("ghost")).on_press(Msg::ToggleTool(i))];
                if open {
                    let mut body = column![].spacing(6).padding([6, 10]);
                    if name == "Edit" && input.get("old_string").is_some() {
                        body = body.push(
                            container(text(input["old_string"].as_str().unwrap_or("")).font(MONO).size(12).color(color!(0xf2b8b8)))
                                .width(Length::Fill).padding(6).style(panel(color!(0x3a1d1d), color!(0x3a1d1d))),
                        );
                        body = body.push(
                            container(text(input["new_string"].as_str().unwrap_or("")).font(MONO).size(12).color(color!(0xb8f2c6)))
                                .width(Length::Fill).padding(6).style(panel(color!(0x1b3322), color!(0x1b3322))),
                        );
                    } else if name == "Write" {
                        body = body.push(text(input["content"].as_str().unwrap_or("").chars().take(4000).collect::<String>()).font(MONO).size(12));
                    } else if name != "Bash" && name != "Read" {
                        body = body.push(text(serde_json::to_string_pretty(input).unwrap_or_default()).font(MONO).size(12));
                    } else if name == "Bash" {
                        body = body.push(text(input["command"].as_str().unwrap_or("")).font(MONO).size(12));
                    }
                    if let Some((out, err)) = result {
                        body = body.push(text(out).font(MONO).size(12).color(if *err { RED } else { MUTED }));
                    }
                    c = c.push(hr()).push(body);
                }
                container(c).width(Length::Fill).style(panel(PANEL, if matches!(result, Some((_, true))) { color!(0x6b2b2b) } else { BORDER })).into()
            }
            Item::Perm { req, plan, decision } => self.perm(w, log, req, plan.as_ref(), decision.as_deref()),
            Item::Result { label, err } => {
                container(text(label).size(12).color(if *err { RED } else { MUTED })).center_x(Length::Fill).into()
            }
            Item::Sys { text: t, err } => container(text(t).size(12).color(if *err { RED } else { MUTED })).center_x(Length::Fill).into(),
        }
    }

    fn perm<'a>(
        &'a self,
        w: &'a Workspace,
        log: &'a ChatLog,
        req: &'a serde_json::Value,
        plan: Option<&'a markdown::Content>,
        decision: Option<&'a str>,
    ) -> Element<'a, Msg> {
        let rid = req["request_id"].as_str().unwrap_or("").to_string();
        let open = w.pending.iter().any(|p| p["request_id"] == rid.as_str());
        let tool = req["tool_name"].as_str().unwrap_or("tool");
        let agent = self.app.agent(w).name();
        let mut head = row![].spacing(8).align_y(Alignment::Center);
        let friendly = tool_label(tool);
        head = head.push(match tool {
            "AskUserQuestion" => Element::from(text(format!("{agent} has a question")).font(BOLD)),
            "ExitPlanMode" => text(format!("{agent}'s plan")).font(BOLD).into(),
            // A connector's tool by a readable name; its id on hover.
            _ if friendly != tool => tip(text(format!("Allow {friendly}?")).font(BOLD), tool.to_string()),
            _ => text(format!("Allow {tool}?")).font(BOLD).into(),
        });
        // Several waiting: which one this is (each can be answered on its own).
        let waiting = w.pending.len();
        if open && waiting > 1
            && let Some(i) = w.pending.iter().position(|p| p["request_id"] == rid.as_str()) {
                head = head.push(muted(format!("{} of {waiting} waiting", i + 1)).size(FS_XS));
            }
        if !matches!(tool, "AskUserQuestion" | "ExitPlanMode") {
            head = head.push(muted(req["description"].as_str().unwrap_or("")).size(13));
        }
        head = head.push(space().width(Length::Fill));
        if let Some(d) = decision {
            head = head.push(text(if d == "deny" { "denied" } else { "allowed" }).size(12).color(if d == "deny" { RED } else { GREEN }));
        }
        let mut c = column![head].spacing(8);
        let questions = req["input"]["questions"].as_array().filter(|_| tool == "AskUserQuestion");
        if let Some(qs) = questions {
            let chosen = log.answers.get(&rid);
            for q in qs {
                let qt = q["question"].as_str().unwrap_or("");
                let multi = q["multiSelect"] == true;
                let answer = chosen.and_then(|m| m.get(qt));
                let mut opts = row![].spacing(6);
                for o in q["options"].as_array().into_iter().flatten() {
                    let label = o["label"].as_str().unwrap_or("");
                    let picked = answer.is_some_and(|a| a.picked.iter().any(|l| l == label));
                    // Picked: a ticked chip with an accent edge, not a second
                    // "Answer" button.
                    let shown = if multi { format!("{} {label}", if picked { "☑" } else { "☐" }) } else if picked { format!("✓ {label}") } else { label.to_string() };
                    let mut b = button(text(shown).size(13)).padding([4, 10]).style(move |t, st| {
                        let mut s = btn("")(t, st);
                        if picked {
                            s.border = Border { color: ACCENT, width: 1.5, radius: Radius::new(7) };
                            s.text_color = FG;
                        }
                        s
                    });
                    if open {
                        b = b.on_press(Msg::Choose(rid.clone(), qt.to_string(), label.to_string(), multi));
                    }
                    let desc = o["description"].as_str().unwrap_or("");
                    opts = opts.push(if desc.is_empty() {
                        Element::from(b)
                    } else {
                        iced::widget::tooltip(b, container(text(desc).size(FS_SM)).padding(8).max_width(360).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Bottom).into()
                    });
                }
                // Pull requests, tickets and links in the question: as in a
                // reply (beside the chat, or in the browser).
                let known: Vec<String> = log.outputs.links.iter().chain(log.outputs.asked.iter()).map(|l| l.url.clone()).collect();
                let site = log.outputs.jira_site();
                let spans: Vec<iced::widget::text::Span<'_, String>> = super::rich::question_spans(qt, &known, site)
                    .into_iter()
                    .map(|(t, url)| match url {
                        Some(u) => iced::widget::span(t).color(BLUE).underline(true).link(u),
                        None => iced::widget::span(t),
                    })
                    .collect();
                let mut block = column![
                    row![iced::widget::rich_text(spans).on_link_click(Msg::LinkOpen).size(FS_MD).width(Length::Fill), muted(if multi { "choose any" } else { "" }).size(FS_XS)].spacing(8).align_y(Alignment::Center),
                ]
                .spacing(6);
                // The tickets in the question and its options (an option is
                // a button, not a link): chips that open them.
                if let Some(site) = site {
                    let mut keys: Vec<String> = vec![];
                    let texts = std::iter::once(qt).chain(q["options"].as_array().into_iter().flatten().flat_map(|o| [o["label"].as_str().unwrap_or(""), o["description"].as_str().unwrap_or("")]));
                    for t in texts {
                        for (_, k) in crate::outputs::ticket_keys(t) {
                            if !keys.contains(&k) {
                                keys.push(k);
                            }
                        }
                    }
                    if !keys.is_empty() {
                        let mut chips = row![muted("Tickets").size(FS_XS)].spacing(4).align_y(Alignment::Center);
                        for (n, k) in keys.into_iter().enumerate() {
                            if n > 0 {
                                chips = chips.push(muted("·").size(FS_XS));
                            }
                            let url = format!("{site}/browse/{k}");
                            chips = chips.push(button(text(k).size(12).color(BLUE)).padding([1, 6]).style(btn("ghost")).on_press(Msg::LinkOpen(url)));
                        }
                        block = block.push(chips.wrap());
                    }
                }
                block = block.push(opts.wrap());
                if open {
                    let (r, qq) = (rid.clone(), qt.to_string());
                    let typed = answer.map(|a| a.typed.as_str()).unwrap_or("");
                    block = block.push(
                        text_input("Type your own answer…", typed)
                            .on_input(move |t| Msg::TypeAnswer(r.clone(), qq.clone(), t))
                            .on_submit(Msg::Answer(rid.clone()))
                            .size(13.5)
                            .style(input_style),
                    );
                } else if let Some(a) = answer.filter(|a| !a.typed.is_empty()) {
                    block = block.push(muted(format!("Answered: {}", a.text())).size(FS_SM));
                }
                c = c.push(block);
            }
        } else if let Some(p) = plan {
            c = c.push(markdown::view(p.items(), &self.theme).map(Msg::Link));
        } else {
            let detail = match tool {
                "Bash" | "Write" | "Edit" | "Read" => tool_summary(tool, &req["input"]),
                _ => serde_json::to_string_pretty(&req["input"]).unwrap_or_default(),
            };
            c = c.push(text(detail).font(MONO).size(FS_SM));
        }
        if open {
            let mut actions = row![].spacing(8);
            if let Some(qs) = questions {
                let done = qs.iter().all(|q| {
                    let qt = q["question"].as_str().unwrap_or("");
                    log.answers.get(&rid).and_then(|m| m.get(qt)).is_some_and(|a| !a.text().is_empty())
                });
                let b = button(text("Answer").font(BOLD)).padding([6, 14]).style(btn("primary"));
                actions = actions.push(if done {
                    tip(b.on_press(Msg::Answer(rid.clone())), format!("Send the answers ({MOD}+Enter)"))
                } else {
                    tip(b, "Answer every question first")
                });
            } else {
                let label = if tool == "ExitPlanMode" { "Approve plan" } else { "Allow" };
                actions = actions.push(tip(
                    button(text(label).font(BOLD)).padding([6, 14]).style(btn("primary")).on_press(Msg::Perm(rid.clone(), "allow")),
                    format!("{label} ({MOD}+Enter)"),
                ));
                // awak remembers "always" itself (some accounts ignore Claude's
                // own saved rules); the button says what it will allow.
                let rules: Vec<String> = req["awak_rules"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
                if !rules.is_empty() || req["permission_suggestions"].as_array().is_some_and(|a| !a.is_empty()) {
                    let label = if rules.is_empty() {
                        "Always allow".to_string()
                    } else {
                        format!("Always allow {} here", crate::app::shorten(&crate::readonly::describe(&rules), 48))
                    };
                    actions = actions.push(tip(
                        button(text(label)).padding([6, 14]).style(btn("")).on_press(Msg::Perm(rid.clone(), "always")),
                        format!("Allow, and don't ask again here ({MOD}+Shift+Enter)"),
                    ));
                }
            }
            // Like the web app: optionally tell the agent why, or what to do
            // instead. On a line of its own, so a narrow chat never squeezes it.
            let why = self.deny_reason.get(&rid).map(String::as_str).unwrap_or("");
            let r2 = rid.clone();
            let deny = row![
                text_input(&format!("Tell {agent} why, or what to do instead (optional)"), why)
                    .on_input(move |v| Msg::DenyReason(r2.clone(), v))
                    .on_submit(Msg::Perm(rid.clone(), "deny"))
                    .size(13)
                    .width(Length::Fill)
                    .style(input_style),
                tip(button(text("Deny")).padding([6, 14]).style(btn("danger")).on_press(Msg::Perm(rid.clone(), "deny")), format!("Deny ({MOD}+Backspace)")),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            c = c.push(actions.wrap().vertical_spacing(6)).push(deny);
        }
        container(c).padding([10, 12]).width(Length::Fill).style(panel(PANEL, if open { ORANGE } else { BORDER })).into()
    }

    fn term_view<'a>(&'a self, w: &'a Workspace) -> Element<'a, Msg> {
        let body: Element<Msg> = match self.terms.get(&w.id) {
            Some(t) => iced_term::TerminalView::show(&t.term).map(Msg::Term),
            None => container(column![muted("Claude is not running here.").size(FS_MD), small("Start Claude", "primary", Msg::StartTerminal)].spacing(10).align_x(Alignment::Center))
                .center(Length::Fill)
                .into(),
        };
        let quick = container(
            row![
                text_input("Send a prompt to this terminal…", &self.quick).on_input(Msg::QuickInput).on_submit(Msg::QuickSend).size(13).style(input_style),
                small("Send", "", Msg::QuickSend),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([6, 10])
        .style(|_| container::Style { background: Some(PANEL.into()), ..container::Style::default() });
        column![self.header(w), self.under_toasts(container(body).padding([6, 4]).height(Length::Fill).into()), quick].into()
    }

    fn new_view(&self) -> Element<'_, Msg> {
        let f = &self.new;
        let mut dirs = row![].spacing(6);
        if let Some(p) = &f.parent {
            dirs = dirs.push(small("‹ ..", "", Msg::Browse(p.clone())));
        }
        for d in &f.dirs {
            dirs = dirs.push(small(d, "", Msg::Browse(format!("{}/{d}", f.cwd))));
        }
        let label = |s: &'static str| muted(s).size(13);
        let kinds = column![
            radio("Chat: rendered messages, permission buttons, tool output", Kind::Chat, Some(f.kind), Msg::NewKind).size(16).text_size(14),
            radio("Terminal: Claude Code's own interface (keeps running when awak quits)", Kind::Terminal, Some(f.kind), Msg::NewKind).size(16).text_size(14),
        ]
        .spacing(8);
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text(if f.quick { "Quick prompt" } else { "New chat" }).font(BOLD).size(FS_XL)].spacing(8).align_y(Alignment::Center),
            label("Folder"),
            text_input("folder", &f.cwd).on_input(Msg::NewCwd).size(FS_MD).style(input_style),
            container(scrollable(dirs.wrap()).height(150)).padding(6).style(panel(PANEL, BORDER)),
        ]
        .spacing(10)
        .max_width(720);
        // Left empty: what this account's new chats start with.
        let on = if f.account.is_empty() { let s = self.app.settings(); if f.quick { s.quick_account } else { s.account } } else { f.account.clone() };
        let model = text_input(&self.starts_with(&self.app.account_for_new(&on, &[]), f.quick), &f.model).on_input(Msg::NewModel).size(FS_MD).style(input_style);
        if f.quick {
            col = col.push(muted("It answers once in this folder and stops. The answer opens in a chat of its own; to keep that chat, use ⋯ → Keep as a chat.").size(13));
            col = col.push(row![
                column![label("Model"), model].spacing(4).width(Length::Fill),
                column![label("Permissions"), picker(modes(), Some(f.mode), Msg::NewMode).text_size(14)].spacing(4).width(Length::Fill),
            ].spacing(12));
            if let Some(p) = self.account_picker(&f.account, true, Msg::NewAccount) {
                col = col.push(p);
            }
            col = col.push(label("Prompt"));
        } else {
            col = col.push(row![
                column![label("Name"), text_input("folder name", &f.name).on_input(Msg::NewName).size(FS_MD).style(input_style)].spacing(4).width(Length::Fill),
                column![label("Model"), model].spacing(4).width(Length::Fill),
            ].spacing(12));
            col = col.push(label("Interface")).push(kinds);
            col = col.push(label("Permissions")).push(picker(modes(), Some(f.mode), Msg::NewMode).text_size(14));
            if let Some(p) = self.account_picker(&f.account, true, Msg::NewAccount) {
                col = col.push(p);
            }
            col = col.push(label("First prompt (optional)"));
        }
        col = col.push(text_editor(&f.prompt).on_action(Msg::NewPrompt).height(if f.quick { 180 } else { 110 }).padding(8).style(editor_style));
        if let Some(e) = &f.error {
            col = col.push(text(e).color(RED).size(13));
        }
        let label = match (f.busy, f.quick) {
            (true, true) => "Starting…",
            (true, false) => "Creating…",
            (false, true) => "Ask",
            (false, false) => "Create",
        };
        let mut create = button(text(label).font(BOLD)).padding([8, 18]).style(btn("primary"));
        if !f.busy && !f.cwd.is_empty() {
            create = create.on_press(Msg::Create);
        }
        col = col.push(create);
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    /// Auto replies to mentions in Slack and Teams: the switch, the ones
    /// waiting for approval (editable), and what was sent.
    fn replies_view(&self) -> Element<'_, Msg> {
        use crate::replies::State as S;
        let on = self.app.settings().auto_reply;
        let when = |t: chrono::DateTime<chrono::Utc>| t.with_timezone(&chrono::Local).format("%a %d %b %H:%M").to_string();
        let mut col = column![
            row![
                small("‹ Back", "ghost", Msg::Back),
                text("Replies").font(BOLD).size(FS_XL),
                space().width(Length::Fill),
                button(row![text("●").size(12).color(if on { GREEN } else { MUTED }), text(if on { "Auto reply on" } else { "Auto reply off" }).size(13)].spacing(6).align_y(Alignment::Center))
                    .padding([4, 10])
                    .style(btn(""))
                    .on_press(Msg::AutoReply(!on)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            muted(format!(
                "Every {} minutes awak looks in Slack and Teams for messages that mention you. A direct message, or a thread you wrote in before, is answered right away, unless you ask to see it first; others wait here for you. Each reply says Claude posted it.",
                self.app.settings().review_inbox_minutes.max(5)
            ))
            .size(13),
            check_box(self.app.settings().auto_send_answers)
                .label("Send answers without asking, in channels too")
                .on_toggle(Msg::AutoSendAnswers)
                .text_size(13.5),
            {
                let first = self.app.settings().reply_ask_first;
                let one = |label: &'static str, name: &'static str| check_box(first.iter().any(|a| a == name)).label(label).on_toggle(move |on| Msg::ReplyAskFirst(name, on)).text_size(13.5);
                row![text("Always ask me first in").size(13.5), one("Slack", "slack"), one("Teams", "teams")].spacing(12).align_y(Alignment::Center)
            },
            {
                // Requests for work: a job right away for someone, or ask.
                let mut choices = vec![Choice(String::new(), "Ask me".into())];
                choices.extend(self.crews.iter().filter(|c| c.active()).map(|c| Choice(c.name.clone(), c.name.clone())));
                let now = self.app.settings().auto_job_crew;
                row![
                    text("Requests for work become jobs for").size(13.5),
                    picker(choices.clone(), choices.iter().find(|c| c.0 == now).cloned(), |c: Choice| Msg::AutoJobCrew(c.0)).text_size(13).padding([3, 8]),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            },
        ]
        .spacing(10)
        .max_width(820);
        // Who wrote what it answers, or where a new post goes; then which
        // chat drafted it.
        let head = |r: &crate::replies::Reply| -> Element<'_, Msg> {
            let h = row![text(r.title()).font(BOLD).size(FS_MD), muted(r.where_line()).size(FS_SM), space().width(Length::Fill), muted(when(r.at)).size(12), small("Open", "ghost", Msg::OpenUrl(r.posted_link.clone().unwrap_or_else(|| r.link.clone())))]
                .spacing(8)
                .align_y(Alignment::Center);
            match r.by_line() {
                Some(by) => column![h, muted(by).size(FS_SM)].spacing(2).into(),
                None => h.into(),
            }
        };
        let waiting: Vec<&crate::replies::Reply> = self.replies.iter().rev().filter(|r| matches!(r.state, S::Pending | S::Failed)).collect();
        col = col.push(text(format!("Waiting for you ({})", waiting.len())).font(BOLD).size(FS_LG));
        if waiting.is_empty() {
            col = col.push(muted("Nothing to approve.").size(13));
        }
        for r in waiting {
            let draft = self.reply_edits.get(&r.id).cloned().unwrap_or_else(|| r.text.clone());
            let id = r.id.clone();
            let mut card = column![head(r)].spacing(6);
            if !r.message.is_empty() {
                card = card.push(muted(format!("“{}”", r.message)).size(13));
            }
            if let Some(e) = &r.error {
                card = card.push(text(if r.unconfirmed { format!("Not confirmed: {e}") } else { format!("Not sent: {e}") }).size(FS_SM).color(RED));
            }
            if let Some(j) = r.job.as_ref().filter(|j| j.id.is_none()) {
                // A job request: its title (editable), what it does, who does it.
                let title = self.reply_edits.get(&r.id).cloned().unwrap_or_else(|| j.title.clone());
                let crews: Vec<Choice> = self.crews.iter().filter(|c| c.active()).map(|c| Choice(c.name.clone(), c.name.clone())).collect();
                let picked = self.reply_crew.get(&r.id).cloned().or_else(|| crews.first().map(|c| c.0.clone()));
                let rid = r.id.clone();
                card = card
                    .push(text("Job request").size(12).font(BOLD).color(ACCENT))
                    .push(text_input("job title", &title).on_input(move |t| Msg::ReplyEdit(id.clone(), t)).size(FS_MD).style(input_style))
                    .push(muted(crate::app::shorten(&j.prompt, 400)).size(FS_SM))
                    .push(muted(format!("{}: {}", if r.acked { "Posted in the thread already" } else { "Then posted in the thread" }, crate::app::shorten(&r.text, 200))).size(12));
                // Or no job: the user's own answer, posted instead.
                let alt = self.reply_alts.get(&r.id).cloned().unwrap_or_default();
                let aid = r.id.clone();
                card = card.push(
                    row![
                        text_input("Or answer it yourself instead (no job)…", &alt).on_input(move |t| Msg::ReplyAlt(aid.clone(), t)).size(13.5).style(input_style),
                        small("Send my answer", "", Msg::ReplyAnswer(r.id.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
                // Or to a job (or chat) already on it: related ones first, marked.
                let targets = crate::replies::targets(&self.app, r);
                if !targets.is_empty() {
                    let choices: Vec<Choice> = targets.iter().map(|t| Choice(t.workspace.clone(), if t.related { format!("★ {} (same PR, ticket or thread)", t.label) } else { t.label.clone() })).collect();
                    let chosen = self.reply_target.get(&r.id).cloned().or_else(|| targets.iter().find(|t| t.related).map(|t| t.workspace.clone()));
                    let tid = r.id.clone();
                    card = card.push(
                        row![
                            text("Or send to existing work").size(FS_SM),
                            picker(choices.clone(), choices.iter().find(|c| Some(&c.0) == chosen.as_ref()).cloned(), move |c: Choice| Msg::ReplyTarget(tid.clone(), c.0)).placeholder("a job or chat").text_size(13),
                            small("Send to it", "", Msg::ReplySendTo(r.id.clone())),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
                card = card.push(
                    row![
                        picker(crews.clone(), crews.iter().find(|c| Some(&c.0) == picked.as_ref()).cloned(), move |c: Choice| Msg::ReplyCrew(rid.clone(), c.0))
                            .placeholder("crew member")
                            .text_size(13),
                        small("Create job", "primary", Msg::ReplyMakeJob(r.id.clone())),
                        small("Discard", "", Msg::ReplyDiscard(r.id.clone()))
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            } else {
                // As tall as its text (3 to 12 lines), then it scrolls.
                card = card.push(match self.reply_boxes.get(&r.id) {
                    Some(c) => Element::from(
                        iced::widget::text_editor(c)
                            .on_action(move |a| Msg::ReplyDraft(id.clone(), a))
                            .size(FS_MD)
                            .padding([6, 10])
                            .height(Length::Fixed(reply_box_height(&draft)))
                            .style(editor_style),
                    ),
                    None => text_input("your reply", &draft).on_input(move |t| Msg::ReplyEdit(id.clone(), t)).size(FS_MD).style(input_style).into(),
                });
                let mut acts = row![small(if r.unconfirmed { "Send again" } else { "Send" }, "primary", Msg::ReplySend(r.id.clone()))].spacing(8);
                if r.unconfirmed {
                    acts = acts.push(small("It is posted", "", Msg::ReplyPosted(r.id.clone())));
                }
                card = card.push(acts.push(small("Discard", "", Msg::ReplyDiscard(r.id.clone()))));
            }
            col = col.push(container(card).padding([10, 12]).width(Length::Fill).style(panel(PANEL, ORANGE)));
        }
        // Discarded: kept to look back at, and restorable (folded away).
        let gone: Vec<&crate::replies::Reply> = self.replies.iter().rev().filter(|r| r.state == S::Discarded).collect();
        if !gone.is_empty() {
            col = col.push(
                row![
                    text(format!("Discarded ({})", gone.len())).font(BOLD).size(FS_LG),
                    small(if self.show_discarded { "Hide" } else { "Show" }, "ghost", Msg::ToggleDiscarded),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        if self.show_discarded {
            for r in gone.into_iter().take(200) {
                let mut card = column![head(r)].spacing(6);
                if !r.message.is_empty() {
                    card = card.push(muted(format!("“{}”", r.message)).size(13));
                }
                if let Some(j) = &r.job {
                    card = card.push(text(format!("Job request: {}", j.title)).size(FS_SM).color(ACCENT)).push(muted(crate::app::shorten(&j.prompt, 400)).size(FS_SM));
                }
                card = card.push(text(&r.text).size(FS_MD));
                let when_gone = r.discarded_at.map(|t| format!("discarded {}", when(t))).unwrap_or_else(|| "discarded".into());
                card = card.push(row![muted(when_gone).size(12), space().width(Length::Fill), small("Restore", "", Msg::ReplyRestore(r.id.clone()))].spacing(8).align_y(Alignment::Center));
                col = col.push(container(card).padding([10, 12]).width(Length::Fill).style(panel(PANEL, BORDER)));
            }
        }
        // Everything agents posted, whatever the task (posts.rs).
        let posts: Vec<&crate::posts::Post> = self.posts.iter().rev().filter(|p| self.posts_filter.is_empty() || p.app == self.posts_filter).collect();
        col = col.push(hr()).push(
            row![
                text(format!("Posted in Slack and Teams ({})", posts.len())).font(BOLD).size(FS_LG),
                space().width(Length::Fill),
                small(if self.posts_filter.is_empty() { "• All" } else { "All" }, "ghost", Msg::PostsFilter(String::new())),
                small(if self.posts_filter == "slack" { "• Slack" } else { "Slack" }, "ghost", Msg::PostsFilter("slack".into())),
                small(if self.posts_filter == "teams" { "• Teams" } else { "Teams" }, "ghost", Msg::PostsFilter("teams".into())),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        if posts.is_empty() {
            col = col.push(muted("Nothing posted yet. Every post an agent makes in Slack or Teams shows here.").size(13));
        }
        for p in posts.into_iter().take(200) {
            let (label, color) = match p.state.as_str() {
                "posted" => ("posted", GREEN),
                "failed" => ("not posted", RED),
                _ => ("posting…", ORANGE),
            };
            let mut h = row![
                text(if p.app == "slack" { "Slack" } else { "Teams" }).font(BOLD).size(13.5),
                muted(crate::app::shorten(&p.place, 70)).size(FS_SM),
                space().width(Length::Fill),
                muted(when(p.at)).size(12),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(l) = &p.link {
                h = h.push(small("Open", "ghost", Msg::OpenUrl(l.clone())));
            }
            if self.workspaces.iter().any(|w| w.id == p.workspace) {
                let label = if p.chat.is_empty() { "Chat".to_string() } else { format!("Chat: {}", crate::app::shorten(&p.chat, 24)) };
                h = h.push(button(text(label).size(12)).padding([2, 8]).style(btn("ghost")).on_press(Msg::Select(p.workspace.clone())));
            }
            let mut card = column![h, text(&p.text).size(FS_MD), text(label).size(12).color(color)].spacing(6);
            if let Some(e) = &p.error {
                card = card.push(text(crate::app::shorten(e, 200)).size(12).color(RED));
            }
            col = col.push(container(card).padding([10, 12]).width(Length::Fill).style(panel(PANEL, BORDER)));
        }
        let done: Vec<&crate::replies::Reply> = self.replies.iter().rev().filter(|r| matches!(r.state, S::Sent | S::Sending)).collect();
        col = col.push(hr()).push(text(format!("Auto replies sent ({})", done.len())).font(BOLD).size(FS_LG));
        if done.is_empty() {
            col = col.push(muted("Nothing sent yet.").size(13));
        }
        for r in done.into_iter().take(200) {
            let made = r.sent_to.as_ref().map(|to| format!("sent to {to}")).or_else(|| r.job.as_ref().and_then(|j| j.crew.as_ref().map(|c| format!("job for {c}: {}", j.title))));
            let (label, color): (String, Color) = match r.state {
                _ if made.is_some() && r.state != S::Discarded => (made.clone().unwrap_or_default(), ACCENT),
                S::Sending => ("sending…".into(), ORANGE),
                S::Discarded => ("discarded".into(), MUTED),
                _ if r.auto => ("sent by itself".into(), GREEN),
                _ => ("sent, approved".into(), GREEN),
            };
            let mut card = column![head(r)].spacing(6);
            if !r.message.is_empty() {
                card = card.push(muted(format!("“{}”", r.message)).size(13));
            }
            card = card.push(text(&r.text).size(FS_MD)).push(text(label).size(12).color(color));
            col = col.push(container(card).padding([10, 12]).width(Length::Fill).style(panel(PANEL, BORDER)));
        }
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    fn schedules_view(&self) -> Element<'_, Msg> {
        let name_of = |id: &str| self.workspaces.iter().find(|w| w.id == id).map(|w| w.name.clone()).unwrap_or(id.to_string());
        let when = |t: &Option<chrono::DateTime<chrono::Utc>>| {
            t.map(|t| t.with_timezone(&chrono::Local).format("%a %d %b %H:%M").to_string()).unwrap_or("—".into())
        };
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text("Scheduled prompts").font(BOLD).size(FS_XL)].spacing(8).align_y(Alignment::Center),
            muted(format!("Send a prompt to a chat on a schedule (cron, in this computer's time zone, UTC{}).", chrono::Local::now().format("%:z"))).size(13),
        ]
        .spacing(10)
        .max_width(760);
        if self.schedules.is_empty() {
            col = col.push(muted("No schedules yet. A schedule sends a prompt to a chat at set times; add one below."));
        }
        for s in &self.schedules {
            let mut info = format!("next {} · last {}", when(&s.next_run), when(&s.last_run));
            if let Some(e) = &s.last_error {
                info.push_str(&format!(" · {e}"));
            }
            let card = column![
                row![
                    text(&s.name).font(BOLD),
                    text(&s.cron).font(MONO).size(13).color(BLUE),
                    muted(format!("→ {}", name_of(&s.workspace))),
                    space().width(Length::Fill),
                    small(if s.enabled { "Pause" } else { "Resume" }, "", Msg::SchedToggle(s.id.clone())),
                    small("Edit", "", Msg::SchedEdit(s.id.clone())),
                    small("Delete", "danger", Msg::SchedDelete(s.id.clone())),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(&s.prompt).size(FS_MD),
                muted(info).size(12),
            ]
            .spacing(6);
            col = col.push(container(card).padding([10, 12]).width(Length::Fill).style(panel(if s.enabled { PANEL } else { BG }, BORDER)));
        }
        let f = &self.sched;
        let choices: Vec<WsChoice> = self.workspaces.iter().map(|w| WsChoice { id: w.id.clone(), name: w.name.clone() }).collect();
        col = col.push(hr()).push(text(if f.id.is_empty() { "New schedule" } else { "Edit schedule" }).font(BOLD).size(FS_LG)).push(
            row![
                column![muted("Name").size(13), text_input("e.g. Morning summary", &f.name).on_input(Msg::SchedName).size(FS_MD).style(input_style)].spacing(4).width(Length::FillPortion(2)),
                column![muted("When (cron)").size(13), text_input("e.g. 0 9 * * 1-5", &f.cron).on_input(Msg::SchedCron).size(FS_MD).font(MONO).style(input_style)].spacing(4).width(Length::FillPortion(2)),
                column![muted("Chat").size(13), picker(choices, f.ws.clone(), Msg::SchedWs).placeholder("Pick a chat").text_size(14).width(Length::Fill)].spacing(4).width(Length::FillPortion(2)),
            ]
            .spacing(8),
        );
        col = col.push(column![muted("Prompt").size(13), text_input("What to send", &f.prompt).on_input(Msg::SchedPrompt).on_submit(Msg::SchedSave).size(FS_MD).style(input_style)].spacing(4));
        col = col.push(muted("0 9 * * 1-5 weekdays 09:00 · */30 * * * * every 30 minutes · 0 2 * * * daily 02:00 (this computer's time)").size(12));
        if let Some(e) = &f.error {
            col = col.push(text(e).color(RED).size(13));
        }
        let mut actions = row![small(if f.id.is_empty() { "Add schedule" } else { "Save" }, "primary", Msg::SchedSave)].spacing(8);
        if !f.id.is_empty() {
            actions = actions.push(small("Cancel", "", Msg::SchedReset));
        }
        col = col.push(actions);
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    /// Settings → General: the web app from this window, for the phone,
    /// the tablet and other computers, on the same chats.
    fn web_section(&self) -> Element<'_, Msg> {
        use super::SettingsField as F;
        let s = &self.settings;
        let (serving, error) = crate::web::window_status();
        let status = match (&serving, &error) {
            (Some(at), _) => text(format!("Serving on {}", at.split(',').map(|a| format!("http://{}", a.trim())).collect::<Vec<_>>().join(", "))).size(FS_SM).color(GREEN),
            (None, Some(e)) if s.serve_web => text(format!("Not serving: {e}")).size(FS_SM).color(RED),
            _ => muted("Off").size(FS_SM),
        };
        column![
            column![text("Web app").font(BOLD).size(FS_LG), muted("Use awak from your phone, tablet or another computer while this window runs: the same chats, crew and reviews.").size(FS_SM)].spacing(2),
            check_box(s.serve_web).label("Also serve the web app from this window").on_toggle(|v| Msg::SetField(F::ServeWeb(v))).text_size(14),
            row![
                muted("Listen on").size(13),
                text_input("127.0.0.1:3200", &s.serve_bind).on_input(|v| Msg::SetField(F::ServeBind(v))).size(FS_MD).width(260).style(input_style),
                small("Copy token", "ghost", Msg::CopyWebToken),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            muted("127.0.0.1 is this computer only. Add a private address (a VPN, your home network) to reach it from other devices; comma separated. Sign in with the token. Starts when you Save.").size(12),
            status,
        ]
        .spacing(8)
        .into()
    }

    /// Settings → General: which releases updates offer.
    fn updates_section(&self) -> Element<'_, Msg> {
        use super::SettingsField as F;
        let on = if crate::update::beta_channel(&self.settings) { "beta" } else { "stable" };
        let pick = |c: &'static str| Msg::SetField(F::UpdateChannel(c));
        column![
            column![text("Updates").font(BOLD).size(FS_LG), muted(format!("This is awak v{}. awak checks for a new version every hour; the button under the sidebar installs it.", crate::update::LABEL)).size(FS_SM)].spacing(2),
            text("Release channel").size(FS_MD),
            radio("Stable", "stable", Some(on), pick).size(16).text_size(14),
            radio("Beta: early versions, may have bugs", "beta", Some(on), pick).size(16).text_size(14),
            muted("Back to Stable: you stay on your version until a newer stable one is out (never an older one).").size(12),
        ]
        .spacing(8)
        .into()
    }

    fn settings_view(&self) -> Element<'_, Msg> {
        use super::SettingsField as F;
        let s = &self.settings;
        let label = |t: &'static str| muted(t).size(13);
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text("Settings").font(BOLD).size(FS_XL)].spacing(8).align_y(Alignment::Center),
            muted("Work is done as crew jobs: hire someone, then give them jobs on their board or the team board.").size(13),
        ]
        .spacing(12)
        .max_width(720);
        // The sidebar's sections, top to bottom.
        let order = s.sidebar_order();
        let mut sidebar = column![text("Sidebar").font(BOLD).size(FS_LG), muted("The order of the sidebar's sections, top to bottom.").size(FS_SM)].spacing(6);
        for (i, key) in order.iter().enumerate() {
            let name = crate::app::SIDEBAR_SECTIONS.iter().find(|(k, _)| k == key).map(|(_, n)| *n).unwrap_or(key);
            let mut up = button(text("↑").size(13)).padding([2, 10]).style(btn("ghost"));
            let mut down = button(text("↓").size(13)).padding([2, 10]).style(btn("ghost"));
            if i > 0 {
                up = up.on_press(Msg::SidebarMove(i, true));
            }
            if i + 1 < order.len() {
                down = down.on_press(Msg::SidebarMove(i, false));
            }
            sidebar = sidebar.push(row![text(name).size(FS_MD), space().width(Length::Fill), up, down].spacing(4).align_y(Alignment::Center));
        }
        let crew = column![
            column![text("Crew").font(BOLD).size(FS_LG), muted("Applies to every crew member").size(FS_SM)].spacing(2),
            column![
                row![
                    label("Jobs each crew member runs at once"),
                    space().width(Length::Fill),
                    text(s.crew_max_subagents.to_string()).font(BOLD).size(FS_MD),
                ],
                iced::widget::slider(1..=10u8, s.crew_max_subagents, |v| Msg::SetField(F::CrewLimit(v))).step(1u8),
            ]
            .spacing(6),
            column![
                check_box(s.job_worktrees).label("A worktree per job").on_toggle(|v| Msg::SetField(F::JobWorktrees(v))).text_size(14),
                muted("Each job in a git repository runs on its own branch, in its own git worktree, so jobs working at once never step on each other or on your checkout. A crew member (their page) or a job can say otherwise.").size(12),
            ]
            .spacing(4),
            column![
                row![
                    label("Back/Forward history length (0 hides the buttons)"),
                    space().width(Length::Fill),
                    text(s.nav_history.to_string()).font(BOLD).size(FS_MD),
                ],
                iced::widget::slider(0..=20u8, s.nav_history, |v| Msg::SetField(F::NavHistory(v))).step(1u8),
            ]
            .spacing(6),
        ]
        .spacing(12);
        // One tab at a time: the page was too long to read.
        let tab = |key: &'static str, name: &'static str| {
            let active = self.settings_tab == key;
            // Narrow enough for all seven on one line beside the toasts' room.
            button(text(name).size(13).font(if active { BOLD } else { iced::Font::DEFAULT }))
                .padding([6, 8])
                .style(btn(if active { "" } else { "ghost" }))
                .on_press(Msg::SettingsTab(key))
        };
        col = col.push(
            row![
                tab("general", "General"),
                tab("accounts", "Accounts"),
                tab("speed", "Speed and tokens"),
                tab("chat", "Slack and Teams"),
                tab("jira", "Jira"),
                tab("backup", "Backup"),
                tab("plugins", "Plugins"),
            ]
            .spacing(2)
            .wrap(),
        );
        col = col.push(hr());
        col = match self.settings_tab {
            "accounts" => col.push(self.accounts_section()),
            "speed" | "chat" | "jira" | "backup" => col.push(self.speed_section(self.settings_tab)),
            "plugins" => col.push(self.plugins_settings()),
            _ => col
                .push(sidebar)
                .push(hr())
                .push(crew)
                .push(hr())
                .push(
                    column![
                        text("Pull requests, issues and tickets").font(BOLD).size(FS_LG),
                        check_box(s.items_in_browser)
                            .label("Open pull requests, issues, tickets and Jenkins runs in the browser (off: in awak, beside the chat)")
                            .on_toggle(|v| Msg::SetField(F::ItemsInBrowser(v)))
                            .text_size(14),
                        muted("Right-clicking a message offers both.").size(FS_SM),
                    ]
                    .spacing(6),
                )
                .push(hr())
                .push(self.web_section())
                .push(hr())
                .push(self.updates_section()),
        };
        if let Some(e) = &self.settings_error {
            col = col.push(text(e).color(RED).size(13));
        }
        let changed = *s != self.app.settings();
        let mut save = button(text("Save").font(BOLD)).padding([8, 18]).style(btn("primary"));
        if changed {
            save = save.on_press(Msg::SaveSettings);
        }
        col = col.push(row![save, small("Reset to defaults", "ghost", Msg::ResetSettings)].spacing(10).align_y(Alignment::Center));
        let page = scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill);
        // Leaving with changes not saved: asked here, above the page.
        if self.leaving.is_none() {
            return page.into();
        }
        let ask = container(container(
            row![
                text("You changed settings without saving them.").size(13.5).width(Length::Fill),
                small("Save and leave", "primary", Msg::LeaveSettings(true)),
                small("Discard", "", Msg::LeaveSettings(false)),
                small("Stay", "ghost", Msg::StayInSettings),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .max_width(760)
        .padding([10, 20])
        .style(panel(PANEL2, ORANGE)))
        .padding([8, 20])
        .center_x(Length::Fill);
        column![ask, page].into()
    }

    /// An account pick list, shown only when there is a choice to make.
    pub(super) fn account_picker(&self, current: &str, inherit: bool, on: fn(Choice) -> Msg) -> Option<Element<'_, Msg>> {
        if self.app.accounts().len() < 2 && current != crate::app::AUTO_ACCOUNT {
            return None;
        }
        let choices = self.account_choices(inherit);
        let selected = choices.iter().find(|c| c.0 == current).cloned().or_else(|| choices.first().cloned());
        Some(column![muted("Account").size(13), picker(choices, selected, on).text_size(14)].spacing(4).into())
    }

    fn account_state(&self, id: &str) -> Element<'_, Msg> {
        match self.account_status.get(id) {
            None => space().width(0).into(),
            Some(None) => muted("checking…").size(FS_SM).into(),
            Some(Some(s)) if s.logged_in => text(s.email.clone().unwrap_or_else(|| "signed in".into())).size(FS_SM).color(GREEN).into(),
            Some(Some(_)) => text("not signed in").size(FS_SM).color(ORANGE).into(),
        }
    }

    /// Where an account's windows are headed at the current pace, one line
    /// (nothing while it is idle).
    fn account_outlook(&self, id: &str) -> Option<Element<'_, Msg>> {
        let f = crate::budget::account_forecast(&self.app, id, chrono::Utc::now().timestamp());
        let said: Vec<String> = f.iter().filter(|f| !f.text.is_empty()).map(|f| f.text.clone()).collect();
        if said.is_empty() {
            return None;
        }
        let color = if f.iter().any(|f| f.short_of_reset()) { ORANGE } else { MUTED };
        Some(text(format!("Forecast: {}", said.join(" · "))).size(12).color(color).into())
    }

    /// The model new work on an account starts with, and its effort where it
    /// has one, as one line: "opus · High".
    fn starts_with(&self, account: &str, quick: bool) -> String {
        let s = self.app.settings();
        let agent = self.app.agent_of(Some(account));
        let own = self.account_status.get(account).and_then(|x| x.as_ref());
        let model = crate::models::default_for(&s, agent, account, quick);
        let takes = crate::models::efforts(&self.app, agent, model.as_deref().unwrap_or(""));
        let effort = [s.account_efforts.get(account).cloned().unwrap_or_default(), s.effort.clone(), own.and_then(|o| o.effort.clone()).unwrap_or_default()].into_iter().find(|e| takes.contains(&e.as_str()));
        let model = model.or_else(|| own.and_then(|o| o.model.clone())).unwrap_or_else(|| format!("{agent}'s default model"));
        match effort {
            Some(e) => format!("{model} · {} effort", crate::models::effort_name(&e)),
            None => model,
        }
    }

    /// One account: who it is and its buttons, its settings, its plan's use
    /// with the caps, and where that is headed. `at`: its place in
    /// Settings::accounts (None: the default account).
    fn account_card<'a>(&'a self, at: Option<usize>, a: &crate::app::Account, saved: bool) -> Element<'a, Msg> {
        use crate::agent::Agent;
        const CAP: f32 = 50.0;
        let s = &self.settings;
        let id = a.id.clone();
        let agent = a.agent;
        let field = |label: &'static str, control: Element<'a, Msg>| column![muted(label).size(12), control].spacing(3).width(Length::Fill);

        // Who.
        let mut top = row![].spacing(8).align_y(Alignment::Center);
        top = match at {
            None => top.push(text("Default").font(BOLD).size(FS_MD)),
            Some(i) => top.push(
                text_input(match agent { Agent::Claude => "Name, e.g. Work", Agent::Codex => "Name, e.g. Codex", Agent::Antigravity => "Name, e.g. Google" }, &a.name)
                    .on_input(move |v| Msg::AccountName(i, v))
                    .size(FS_MD)
                    .width(170)
                    .style(input_style),
            ),
        };
        top = top.push(container(if saved { self.account_state(&id) } else { muted("Save settings to sign in").size(FS_SM).into() }).width(Length::Fill));
        if saved {
            let signed_in = matches!(self.account_status.get(&id), Some(Some(st)) if st.logged_in);
            top = match (signed_in, agent) {
                // Still checking: not known to need it.
                (false, _) if matches!(self.account_status.get(&id), Some(None)) => top,
                (false, _) if at.is_none() && !matches!(self.account_status.get(&id), Some(Some(_))) => top,
                (false, _) => top.push(small("Sign in", "primary", Msg::AccountSignIn(id.clone()))),
                (true, Agent::Claude) if at.is_none() => top,
                (true, Agent::Claude) => top.push(small("Open", "", Msg::AccountSignIn(id.clone()))),
                (true, _) => top.push(small("Check", "", Msg::AccountCheck(id.clone()))),
            };
        }
        if let Some(i) = at {
            top = top.push(icon_btn("✕", "Remove this account", Msg::AccountRemove(i)));
        }
        let mut col = column![top].spacing(10);
        // Slack, as its chats get it: a chat that needs it goes where it is.
        if let Some(yes) = self.account_status.get(&id).and_then(|x| x.as_ref()).filter(|st| st.logged_in).and_then(|st| st.slack) {
            let mut line = row![text(if yes { "Slack connected" } else { "Slack not connected" }).size(FS_SM).color(if yes { GREEN } else { MUTED }), small("Check again", "ghost", Msg::AccountCheck(id.clone()))]
                .spacing(8)
                .align_y(Alignment::Center);
            if !yes {
                line = line.push(muted(SLACK_HINT).size(FS_XS).width(Length::Fill));
            }
            col = col.push(line);
        }

        // Its folder, model and effort.
        let mut fields = row![].spacing(12);
        match at {
            None => fields = fields.push(field("Config folder", container(muted("~/.claude").size(13)).padding([6, 0]).into())),
            Some(i) if agent != Agent::Antigravity => {
                let base = if agent == Agent::Codex { "codex" } else { "claude" };
                let placeholder = format!("~/.{base}-{}", if a.name.trim().is_empty() { "name".into() } else { a.name.trim().to_lowercase().replace(' ', "-") });
                fields = fields.push(field("Config folder", text_input(&placeholder, &a.config_dir).on_input(move |v| Msg::AccountDir(i, v)).size(13).style(input_style).into()));
            }
            _ => {}
        }
        if saved {
            let own = self.account_status.get(&id).and_then(|x| x.as_ref());
            let now = s.account_models.get(&id).cloned().unwrap_or_default();
            // What "default" comes to: the setting for new work, else what
            // the agent itself is set to.
            let without = crate::models::default_for(&crate::app::Settings { account_models: Default::default(), ..s.clone() }, agent, &id, false);
            let default = match (&without, own.and_then(|o| o.model.as_ref())) {
                (Some(m), _) => format!("As new work ({m})"),
                (None, Some(m)) => format!("{agent}'s default ({m})"),
                (None, None) => format!("{agent}'s default"),
            };
            let id2 = id.clone();
            let control: Element<'a, Msg> = if self.model_typing.contains(&id) {
                text_input("the model's name", &now).on_input(move |v| Msg::AccountModel(id2.clone(), v)).size(13).style(input_style).into()
            } else {
                let mut all = vec![Choice(String::new(), default)];
                all.extend(crate::models::choices(&self.app, agent).into_iter().map(|m| Choice(m.clone(), m)));
                if !all.iter().any(|c| c.0 == now) {
                    all.push(Choice(now.clone(), now.clone()));
                }
                all.push(Choice(OTHER_MODEL.into(), "Another, by name…".into()));
                let sel = all.iter().find(|c| c.0 == now).cloned();
                picker(all, sel, move |c: Choice| Msg::AccountModel(id2.clone(), c.0)).text_size(13).width(Length::Fill).into()
            };
            fields = fields.push(field("Model for new chats", control));
            let model = if now.trim().is_empty() { without.unwrap_or_default() } else { now };
            let takes = crate::models::efforts(&self.app, agent, &model);
            if !takes.is_empty() {
                let default = match (s.effort.as_str(), own.and_then(|o| o.effort.as_ref())) {
                    ("", None) => format!("{agent}'s default"),
                    ("", Some(e)) => format!("{agent}'s default ({})", crate::models::effort_name(e)),
                    (e, _) => format!("As new work ({})", crate::models::effort_name(e)),
                };
                let mut all = vec![Choice(String::new(), default)];
                all.extend(takes.iter().map(|e| Choice(e.to_string(), crate::models::effort_name(e))));
                let now = s.account_efforts.get(&id).map_or("", |e| e.as_str());
                let sel = all.iter().find(|c| c.0 == now).cloned();
                let id2 = id.clone();
                fields = fields.push(field("Effort", picker(all, sel, move |c: Choice| Msg::AccountEffort(id2.clone(), c.0)).text_size(13).width(Length::Fill).into()));
            }
        }
        col = col.push(fields);

        // Its plan: each window's use beside its cap.
        if saved {
            let u = self.usages.get(&id);
            let (short, long) = self.app.used(&id);
            let window = |week: bool| -> Element<'a, Msg> {
                let (known, x) = if week { (u.and_then(|u| u.seven_day).is_some(), long) } else { (u.and_then(|u| u.five_hour).is_some(), short) };
                let label = match (agent, u) {
                    (Agent::Claude, _) | (_, None) => if week { "Week".to_string() } else { "5 hours".to_string() },
                    (_, Some(u)) => {
                        let tag = if week { u.long_tag() } else { u.short_tag() };
                        match tag.to_string().as_str() { "week" => "Week".into(), "5 h" => "5 hours".into(), t => t.to_string() }
                    }
                };
                let caps = if week { s.account_week_caps.as_ref().unwrap_or(&s.account_caps) } else { &s.account_caps };
                let cap = caps.get(&id).copied();
                let color = if known && x >= f64::from(cap.unwrap_or(100)) / 100.0 { RED } else if x >= 0.8 { ORANGE } else { FG };
                let used = if known { format!("{:.0}% used", x * 100.0) } else { "no use yet".into() };
                let id2 = id.clone();
                let hint = if week {
                    "Use up to this much of its week. Past it, chats move to another account, and nothing new starts on it until the week resets. It is not a hard stop: a long turn, background work or Claude run outside awak can still go over it."
                } else {
                    "Use up to this much of its 5-hour window. Past it, chats move to another account (compacting here first), and nothing new starts on it. It is not a hard stop: a long turn, background work or Claude run outside awak can still go over it."
                };
                let input = text_input("100", &cap.map(|p| p.to_string()).unwrap_or_default())
                    .on_input(move |x| if week { Msg::AccountWeekCap(id2.clone(), x) } else { Msg::AccountCap(id2.clone(), x) })
                    .size(13)
                    .padding([3, 6])
                    .width(CAP)
                    .style(input_style);
                row![
                    muted(label).size(13),
                    text(used).size(13).color(color),
                    muted("· stop at").size(13),
                    iced::widget::tooltip(input, container(text(hint).size(12)).padding([4, 8]).max_width(320).style(panel(PANEL2, BORDER)), iced::widget::tooltip::Position::Top),
                    muted("%").size(13),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .into()
            };
            // A plan with one window (Codex's Free: 30 days) shows that one.
            let only_long = agent != Agent::Claude && u.is_some_and(|u| u.five_hour.is_none() && u.seven_day.is_some());
            col = col.push(row![].push((!only_long).then(|| window(false))).push(window(true)).spacing(12));
            col = col.push(self.account_outlook(&id));
        }
        // A Codex sign-in under way: the link to open, the code to enter there.
        if let Some(l) = self.codex_login.get(&id).filter(|_| saved) {
            col = col.push(
                row![
                    text("Open").size(13),
                    button(text(l.url.clone()).size(13).color(PURPLE)).padding(0).style(btn("ghost")).on_press(Msg::OpenUrl(l.url.clone())),
                    text("and enter the code").size(13),
                    text(l.code.clone()).font(MONO).size(15).color(GREEN),
                    muted("(15 min)").size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        container(col).padding(12).width(Length::Fill).style(panel(PANEL, BORDER)).into()
    }

    fn accounts_section(&self) -> Element<'_, Msg> {
        use crate::agent::Agent;
        const NAME: f32 = 150.0;
        const CONF: f32 = 160.0;
        let s = &self.settings;
        let saved = self.app.settings().accounts;
        let of = |agent: Agent| -> Vec<Element<'_, Msg>> {
            let mut v = vec![];
            if agent == Agent::Claude {
                v.push(self.account_card(None, &crate::app::Account { id: crate::app::DEFAULT_ACCOUNT.into(), name: "Default".into(), ..Default::default() }, true));
            }
            v.extend(s.accounts.iter().enumerate().filter(|(_, a)| a.agent == agent).map(|(i, a)| self.account_card(Some(i), a, !a.id.is_empty() && saved.iter().any(|x| x.id == a.id))));
            v
        };
        let head = |t: &'static str, sub: &'static str| column![text(t).font(BOLD).size(FS_LG), muted(sub).size(FS_SM)].spacing(2);
        let add = |label: &'static str, msg: Msg, how: &'static str| row![small(label, "", msg), muted(how).size(12)].spacing(10).align_y(Alignment::Center);
        let mut col = column![head("Claude accounts", "Each signs in with its own config folder (CLAUDE_CONFIG_DIR), so several plans work side by side.")].spacing(10);
        col = col.extend(of(Agent::Claude));
        col = col.push(add("+ Add account", Msg::AccountAdd, "Sign in opens Claude in a terminal: follow it, open the link, paste the code back."));
        col = col.push(space().height(6));
        col = col.push(head("Codex accounts", "A chat runs on Codex when its account is a Codex one (the Agent menu in a chat switches). Each signs in with its own folder (CODEX_HOME). Its effort is set in its config.toml."));
        col = col.extend(of(Agent::Codex));
        col = col.push(add("+ Add Codex account", Msg::CodexAccountAdd, "Sign in shows a link and a code: open the link, sign in with your ChatGPT account, enter the code."));
        col = col.push(space().height(6));
        // Antigravity: one account, on agy's own sign-in.
        col = col.push(head("Antigravity account", "Google's agent, run through its own command line (agy), which must be installed. It keeps one sign-in, so awak has one account for it."));
        let google = s.accounts.iter().find(|a| a.agent == Agent::Antigravity);
        if google.is_some() {
            col = col.extend(of(Agent::Antigravity));
        } else {
            col = col.push(add("+ Add Antigravity account", Msg::AntigravityAccountAdd, "Sign in opens a terminal: open the link, sign in with your Google account, paste the code back there."));
        }
        if google.is_some() && crate::agy_store::supported() {
            col = col.push(
                column![
                    check_box(s.agy_in_memory).label("Keep its conversations in memory").on_toggle(|v| Msg::SetField(SettingsField::AgyInMemory(v))).text_size(14),
                    muted("agy writes long replies to disk many times over; this avoids it. A restart of the computer clears them: awak's chats then go on from awak's own record, but conversations started with agy in a terminal are lost. Takes effect once no Antigravity chat is running.").size(12),
                ]
                .spacing(4),
            );
        }
        let mut all = self.app.accounts();
        crate::app::in_order(&mut all, &s.account_order);
        if all.len() > 1 {
            let mut c = column![column![text("Order").font(BOLD).size(FS_LG), muted("How the sidebar's plan bars and the account menus list them.").size(FS_SM)].spacing(2)].spacing(4);
            for (i, a) in all.iter().enumerate() {
                let mut r = row![text(a.name.clone()).size(FS_MD).width(NAME)].spacing(4).align_y(Alignment::Center);
                r = r.push(if i > 0 { icon_btn("↑", "Move up", Msg::AccountMove(i, true)) } else { space().width(30).into() });
                if i + 1 < all.len() {
                    r = r.push(icon_btn("↓", "Move down", Msg::AccountMove(i, false)));
                }
                c = c.push(r);
            }
            c = c.push(check_box(s.accounts_in_order).label("Use them in this order").on_toggle(|v| Msg::SetField(SettingsField::AccountsInOrder(v))).text_size(14));
            c = c.push(muted("Auto, and chats that move at a limit or cap, use the first account here that is signed in and has plan left, then the next one, across Claude, Codex and Antigravity. A chat that changes agent takes its conversation along. Once an earlier one has plan again, they go back to it with their next message; a chat whose account you picked stays. Off: the one with the most plan left.").size(12));
            // Only Auto follows it: a fixed account is used as it is.
            if s.accounts_in_order && s.account != crate::app::AUTO_ACCOUNT {
                c = c.push(text("New work and crew is set to one account (below): set it to Auto for new work to follow this order.").size(12).color(ORANGE));
            }
            // Nor does a crew member with an account of their own.
            let fixed: Vec<String> = self.crews.iter().filter(|c| c.active()).filter_map(|c| Some((c, c.account.as_deref().filter(|a| *a != crate::app::AUTO_ACCOUNT && !a.is_empty())?))).map(|(c, a)| format!("{} ({})", c.name, self.account_name(Some(a)))).collect();
            if s.accounts_in_order && !fixed.is_empty() {
                c = c.push(text(format!("Set to one account, so not in this order: {}. Pick Auto on their page to change that.", fixed.join(", "))).size(12).color(ORANGE));
            }
            col = col.push(c);
        }
        // Where an account's chats go when its agent has no plan left.
        let name = |a: &crate::app::Account| format!("{} · {}", a.agent, a.name);
        if s.accounts_in_order {
            // The order says it, across agents.
        } else if all.iter().any(|a| a.agent != all[0].agent) {
            col = col.push(
                column![
                    text("When an account runs out").font(BOLD).size(FS_LG),
                    muted("Chats first move to another account of the same agent that has plan left. If there is none, they do this. The new agent is told the conversation so far.").size(FS_SM),
                ]
                .spacing(2),
            );
            let mut sorted = all.clone();
            sorted.sort_by_key(|a| a.agent as u8);
            for a in &sorted {
                let mut to = vec![
                    Choice(String::new(), "Wait for its reset".into()),
                    Choice(crate::app::AUTO_ACCOUNT.into(), "Move to the most plan left".into()),
                ];
                to.extend(sorted.iter().filter(|b| b.agent != a.agent).map(|b| Choice(b.id.clone(), format!("Move to {}", name(b)))));
                let now = s.account_fallback.get(&a.id).map_or("", |x| x.as_str());
                let sel = to.iter().find(|c| c.0 == now).cloned();
                let id = a.id.clone();
                col = col.push(
                    row![
                        text(name(a)).size(FS_MD).width(NAME + CONF),
                        picker(to, sel, move |c: Choice| Msg::SetField(SettingsField::Fallback(id.clone(), c.0))).text_size(13.5).width(Length::Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            if !s.auto_switch_account {
                col = col.push(muted("Chats stay where they are now: “Switch account at a usage limit” is off (Speed and tokens).").size(12));
            }
        }
        let choices = self.account_choices(false);
        let pick = |cur: &str, f: fn(String) -> SettingsField| {
            let sel = choices.iter().find(|c| c.0 == cur).cloned();
            picker(choices.clone(), sel, move |c: Choice| Msg::SetField(f(c.0))).text_size(13.5).width(Length::Fill)
        };
        col.push(
            row![
                column![muted("New work and crew").size(13), pick(&s.account, SettingsField::Account)].spacing(4).width(Length::Fill),
                column![muted("Reviews").size(13), {
                    let mut rc = self.account_choices(true);
                    rc[0].1 = "Same as new work".into();
                    let sel = rc.iter().find(|c| c.0 == s.review_account).cloned();
                    picker(rc, sel, |c: Choice| Msg::SetField(SettingsField::ReviewAccount(c.0))).text_size(13.5).width(Length::Fill)
                }]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(12),
        )
        .push(muted("Auto starts new work on the account with the most plan left, or the first in your order (above). For reviews, pick the account where Slack or Teams is connected.").size(12))
        .push(
            column![
                muted("Review model").size(13),
                text_input("same as new work, e.g. opus or sonnet", &s.review_model).on_input(|v| Msg::SetField(SettingsField::ReviewModel(v))).size(FS_MD).style(input_style),
                muted("The model new review chats use. Empty: the Model for new work, else Claude Code's default for the review's account.").size(12),
                muted("Review effort").size(13),
                effort_picker("Same as other chats", &s.review_effort, |c: Choice| Msg::SetField(SettingsField::ReviewEffort(c.0))).text_size(13.5),
            ]
            .spacing(4),
        )
        .push(self.review_runner_fields())
        .into()
    }

    /// Where code reviews run, and the Jenkins job for them.
    fn review_runner_fields(&self) -> Element<'_, Msg> {
        let s = &self.settings;
        let choice = |k: &str, l: &str| Choice(k.into(), l.into());
        let runners = vec![choice("jenkins", "On Jenkins"), choice("local", "Here, in the review's chat")];
        let sel = runners.iter().find(|c| c.0 == s.review_runner).cloned();
        let mut c = column![
            muted("Code reviews run").size(13),
            picker(runners, sel, |c: Choice| Msg::SetField(SettingsField::ReviewRunner(c.0))).text_size(13.5),
        ]
        .spacing(4);
        if s.review_runner != "jenkins" {
            return c.into();
        }
        // The environment's, where Settings has none.
        let env = crate::jenkins::env_status().unwrap_or_default();
        let or = |v: &str, else_: &str| if v.is_empty() { else_.to_string() } else { format!("{v} (from the environment)") };
        let efforts = vec![choice("", "The job's own"), choice("low", "Low"), choice("medium", "Medium"), choice("high", "High")];
        let sel = efforts.iter().find(|c| c.0 == s.jenkins_review_effort).cloned();
        c = c
            .push(muted(if s.jenkins_review_job.trim().is_empty() && env.job.is_empty() {
                "No Jenkins job is set yet, so reviews run here. The review's chat still checks the findings and posts the verdict."
            } else {
                "awak starts this job and waits without using Claude; the review's chat then checks the findings and posts the verdict. With Auto review on, that is every PR you are asked to review, other people's too."
            }).size(12))
            .push(muted("Jenkins job").size(13))
            .push(text_input(&or(&env.job, "JENKINS_REVIEW_JOB, else e.g. https://jenkins.example.com/job/code-review"), &s.jenkins_review_job).on_input(|v| Msg::SetField(SettingsField::JenkinsJob(v))).size(FS_MD).style(input_style))
            .push(muted("Jenkins user").size(13))
            .push(text_input(&or(&env.user, "JENKINS_USER, else your Jenkins user id"), &s.jenkins_user).on_input(|v| Msg::SetField(SettingsField::JenkinsUser(v))).size(FS_MD).style(input_style))
            .push(muted(format!("Its API token: JENKINS_TOKEN in the environment ({}). awak stores no Jenkins secret. A job and user here are used instead of the environment's.", if env.token_set { "set" } else { "not set" })).size(12))
            .push(muted("Its parameters").size(13))
            .push(text_input("PR_URL={pr_url}; HEAD_SHA={head}", &s.jenkins_review_params).on_input(|v| Msg::SetField(SettingsField::JenkinsParams(v))).size(FS_MD).style(input_style))
            .push(muted("NAME=value, separated by semicolons. awak fills in {pr_url}, {repo}, {number}, {base}, {head}, {model}, {effort}, and {own} and {others} (true for your own pull requests, and for other people's). awak's docs have a ready job.").size(12))
            .push(muted("Run log (optional)").size(13))
            .push(text_input("e.g. git@github.com:acme/runs.git log", &s.jenkins_run_log).on_input(|v| Msg::SetField(SettingsField::JenkinsRunLog(v))).size(FS_MD).style(input_style))
            .push(muted("A repository and a branch: an empty commit there for each run awak starts, with its parameters. A log that cannot be written does not stop the review.").size(12))
            .push(muted("Model on Jenkins").size(13))
            .push(text_input("the job's own, e.g. opus or sonnet", &s.jenkins_review_model).on_input(|v| Msg::SetField(SettingsField::JenkinsModel(v))).size(FS_MD).style(input_style))
            .push(muted("Effort on Jenkins").size(13))
            .push(picker(efforts, sel, |c: Choice| Msg::SetField(SettingsField::JenkinsEffort(c.0))).text_size(13.5))
            .push(muted("Save before you test. The test also reads the environment again.").size(12))
            .push(
                row![
                    small("Test connection", "", Msg::JenkinsTest),
                    match &self.jenkins_test {
                        None => muted("").size(FS_SM),
                        Some(Ok(m)) => text(m.clone()).size(FS_SM).color(GREEN),
                        Some(Err(e)) => text(e.clone()).size(FS_SM).color(RED),
                    },
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        c.into()
    }

    fn speed_section(&self, which: &str) -> Element<'_, Msg> {
        let s = &self.settings;
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        struct Idle(u32);
        impl std::fmt::Display for Idle {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self.0 {
                    0 => f.write_str("Never"),
                    m if m < 60 => write!(f, "After {m} minutes"),
                    60 => f.write_str("After an hour"),
                    m => write!(f, "After {} hours", m / 60),
                }
            }
        }
        #[derive(Clone, PartialEq)]
        struct Compact(u64);
        impl std::fmt::Display for Compact {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self.0 {
                    0 => f.write_str("Never (Claude's own limit only)"),
                    t => write!(f, "{}k tokens", t / 1000),
                }
            }
        }
        let mut compacts: Vec<Compact> = [0, 80_000, 120_000, 150_000, 200_000].into_iter().map(Compact).collect();
        if !compacts.contains(&Compact(s.compact_at_tokens)) {
            compacts.push(Compact(s.compact_at_tokens));
        }
        let mut idles: Vec<Idle> = [0, 10, 30, 60, 120].into_iter().map(Idle).collect();
        if !idles.contains(&Idle(s.idle_stop_minutes)) {
            idles.push(Idle(s.idle_stop_minutes));
        }
        // Each setting on its own: a short label, its control, a note under
        // it; no sentences that run into an input.
        let check = |on: bool, label: &'static str, f: fn(bool) -> SettingsField| check_box(on).label(label).on_toggle(move |v| Msg::SetField(f(v))).text_size(14);
        let note = |t: &'static str| container(muted(t).size(12)).padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 });
        let num = |v: u32, f: fn(String) -> SettingsField| iced::widget::text_input("", &v.to_string()).on_input(move |x| Msg::SetField(f(x))).size(13.5).padding([3, 6]).width(56).style(input_style);
        let head = |t: &'static str, sub: &'static str| column![text(t).font(BOLD).size(FS_LG), muted(sub).size(FS_SM)].spacing(2);
        let speed = column![
            head("Speed and tokens", "Applies to chats started from now on"),
            row![
                column![
                    muted("Model for new work").size(13),
                    text_input("e.g. claude-opus-5-6", &s.model).on_input(|v| Msg::SetField(SettingsField::Model(v))).size(FS_MD).style(input_style),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    muted("Effort").size(13),
                    effort_picker("Claude Code's default", &s.effort, |c: Choice| Msg::SetField(SettingsField::Effort(c.0))).text_size(14).width(Length::Fill),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    muted("Effort for crew jobs").size(13),
                    effort_picker("Same as other chats", &s.crew_worker_effort, |c: Choice| Msg::SetField(SettingsField::WorkerEffort(c.0))).text_size(14).width(Length::Fill),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(12),
            muted("Higher effort thinks longer and uses more of the plan. A chat (⋯) or a job can have its own. For Claude and Antigravity; Codex has its own setting.").size(12),
            row![
                column![
                    muted("Model for crew jobs").size(13),
                    text_input("the crew member's model", &s.crew_worker_model).on_input(|v| Msg::SetField(SettingsField::WorkerModel(v))).size(FS_MD).style(input_style),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    muted("End idle sessions").size(13),
                    picker(idles, Some(Idle(s.idle_stop_minutes)), |i: Idle| Msg::SetField(SettingsField::IdleStop(i.0))).text_size(14),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(12),
            column![
                muted("Compact a chat when its context is over").size(13),
                picker(compacts, Some(Compact(s.compact_at_tokens)), |c: Compact| Msg::SetField(SettingsField::CompactAt(c.0))).text_size(14),
            ]
            .spacing(4),
            {
                let rate = crate::budget::rate(&self.app);
                let typed = self.day_budget_text.clone().unwrap_or_else(|| crate::budget::input((s.day_budget > 0.0).then_some(s.day_budget)));
                let said = match crate::budget::parse(&typed, rate) {
                    Ok(Some(b)) => crate::budget::show(b, rate),
                    Ok(None) => "none".into(),
                    Err(_) => "say $10, or 20M tokens".into(),
                };
                column![
                    muted("Budget for all of awak in a day").size(13),
                    row![
                        text_input("none", &typed).on_input(|v| Msg::SetField(SettingsField::DayBudget(v))).size(FS_MD).width(140).style(input_style),
                        muted(said).size(FS_SM),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(4)
            },
            note("At API prices ($10) or in tokens (20M). Reached, work pauses instead of going over: a turn under way finishes, nothing new starts until you raise it or let it go on. Jobs and crew members have budgets of their own."),
            check(s.budget_resume_next_day, "Go on at midnight", SettingsField::BudgetResume),
            note("Work paused by a day budget goes on by itself when the day's budget is fresh."),
            row![muted("Warn when a week may run out").size(13), num(s.forecast_warn_hours, SettingsField::ForecastWarn), muted("hours or more before it resets (0: never)").size(13)]
                .spacing(8)
                .align_y(Alignment::Center),
            check(s.auto_switch_account, "Switch account at a usage limit", SettingsField::AutoSwitch),
            note("The chat moves to the account with the most plan left (or the next in your order, Accounts) and carries on."),
            check(s.compact_on_switch, "Compact before a chat moves to another account", SettingsField::CompactOnSwitch),
            note("The new account starts from the summary."),
            check(s.keep_free, "Keep agents free", SettingsField::KeepFree),
            note("Long or possibly hanging shell work (builds, tests, deploys, waiting) runs in the background or a sub-agent, so they can still answer you."),
            check(s.auto_approve_readonly, "Allow read-only commands without asking", SettingsField::AutoReadonly),
            note("ls, cat, grep, git log/status/diff, gh pr view… For accounts that ask before every command; anything that writes still asks."),
            check(s.rag, "Search tool for agents", SettingsField::Rag),
            note("Over their folder and your knowledge folders, so they read less to find things. With it, a map of the project (find a function, a file's outline, who uses what), built without AI."),
            check(s.project_brief, "Project brief at chat start", SettingsField::ProjectBrief),
            note("A short summary of the repository (commands, main folders, recent changes), made without AI, so agents do not explore it again in every chat."),
            check(s.remote_control, "Remote Control for terminal workspaces", SettingsField::RemoteControl),
            note("They show in the Claude app (Code) on your phone and at claude.ai/code."),
            small("Knowledge folders…", "", Msg::ShowKnowledge),
        ]
        .spacing(8);
        let chat_apps = column![
            head("Slack and Teams", "Teams through the Chrome extension, Slack through its connector"),
            check(s.background_browser, "Read Teams with the Chrome extension", SettingsField::BackgroundBrowser),
            note("The awak for Teams extension keeps a pinned Teams tab of its own in your Chrome, with your sign-in, and does there what awak asks (no tokens for looking). It talks only to awak on this computer."),
            {
                let (dot, said) = if crate::ext::connected() && crate::ext::outdated().is_some() {
                    (ORANGE, "Extension out of date: reload it in chrome://extensions")
                } else if crate::ext::connected() {
                    (GREEN, "Extension connected")
                } else if crate::ext::connecting() {
                    (BLUE, "Extension connecting…")
                } else {
                    (ORANGE, "Extension not connected")
                };
                row![
                    text(format!("● {said}")).size(FS_SM).color(dot),
                    small("Reconnect Teams", "", Msg::ReconnectTeams),
                    small("Get the extension…", "primary", Msg::GetExtension),
                    small("Copy token", "ghost", Msg::CopyExtToken),
                ]
            }
            .spacing(8)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            row![
                muted("Extension folder").size(13),
                iced::widget::text_input(&crate::ext::dir(&self.app).map(|d| d.display().to_string()).unwrap_or_default(), s.teams_extension_dir.as_deref().unwrap_or("")).on_input(|v| Msg::SetField(SettingsField::TeamsExtensionDir(v))).size(FS_MD).padding([4, 8]).width(Length::Fill).style(input_style),
                small("Choose…", "", Msg::ChooseExtensionDir),
                small("Sync now", "", Msg::SyncExtension),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 26.0 }),
            note("Point Chrome's Load unpacked at this folder; awak keeps it up to date."),
            check(s.review_inbox, "Auto review", SettingsField::ReviewInbox),
            note("PRs you are asked to review in Slack or Teams start in Reviews and answer in that thread."),
            row![muted("Check Slack and Teams every").size(13), num(s.review_inbox_minutes, SettingsField::ReviewInboxMinutes), muted("minutes").size(13)]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            row![muted("A review's thread, while it waits for fixes, every").size(13), num(s.review_thread_minutes, SettingsField::ReviewThreadMinutes), muted("minutes (0: never)").size(13)]
                .spacing(8)
                .align_y(Alignment::Center)
                .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            check(s.inbox_remote_control, "Inbox on your phone (Remote Control)", SettingsField::InboxRemoteControl),
            note("Talk to the inbox chat from the Claude app on your phone: ask what came in, or have it add or steer jobs."),
            check(s.slack_with_teams, "Check Slack together with Teams", SettingsField::SlackWithTeams),
            note("Each time Teams is checked, Slack is too, through its connector (a short Claude turn each time)."),
            if s.slack_with_teams {
                row![]
            } else {
                row![muted("Slack, through its connector, every").size(13), num(s.slack_minutes, SettingsField::SlackMinutes), muted("minutes (0: only when Teams has something new)").size(13)]
            }
            .spacing(8)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            check(s.chrome_in_chats, "Claude in Chrome in every chat", SettingsField::ChromeInChats),
            note("Browser control in your own Chrome (with its extension). Review chats always have it."),
        ]
        .spacing(8);
        let env = self.jira_env.clone().unwrap_or_default();
        // A value found, and the variable it came from when another name.
        let found = |name: &str, var: &str, shown: String| -> Element<'_, Msg> {
            if var.is_empty() {
                return muted("not set").size(13).into();
            }
            let from = if var == name { String::new() } else { format!("(from {var})") };
            row![text(shown).size(13).color(GREEN), muted(from).size(12)].spacing(6).into()
        };
        let jira_read = column![
            head("Reading tickets", "Ticket keys and Jira links in a chat open beside it, read with your own Jira credentials"),
            row![
                muted("Site").size(13),
                iced::widget::text_input("JIRA_URL, else e.g. https://acme.atlassian.net", &s.jira_site).on_input(|v| Msg::SetField(SettingsField::JiraSite(v))).size(FS_MD).padding([4, 8]).width(Length::Fill).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                muted("Email").size(13),
                iced::widget::text_input("your Jira login email (Cloud)", &s.jira_user).on_input(|v| Msg::SetField(SettingsField::JiraUser(v))).size(FS_MD).padding([4, 8]).width(Length::Fill).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            note("Filled in at start from your shell's JIRA_* variables when empty; used when no variable gives them. Empty site: the Jira Cloud site a chat's links name."),
            text("From the environment (awak stores no Jira secret)").size(13),
            column![
                row![muted("JIRA_TOKEN").size(13).width(110), found("JIRA_TOKEN", &env.token_var, "set".into())].spacing(8),
                row![muted("JIRA_USER").size(13).width(110), found("JIRA_USER", &env.email_var, env.email.clone())].spacing(8),
                row![muted("JIRA_URL").size(13).width(110), found("JIRA_URL", &env.url_var, env.url.clone())].spacing(8),
            ]
            .spacing(4)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 26.0 }),
            note(if self.jira_env.is_none() {
                "Reading them…"
            } else if env.from_shell {
                "Found in your login shell's environment."
            } else {
                "JIRA_USER (your login email) makes it Jira Cloud (API token); without it, JIRA_TOKEN is a Server/Data Center personal access token. Export them in ~/.zshrc or ~/.bashrc; awak reads them from your login shell too."
            }),
            row![
                small("Test connection", "", Msg::JiraTest),
                match &self.jira_test {
                    None => muted("").size(FS_SM),
                    Some(Ok(m)) => text(m.clone()).size(FS_SM).color(GREEN),
                    Some(Err(e)) => text(e.clone()).size(FS_SM).color(RED),
                },
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        let jira = column![
            jira_read,
            hr(),
            head("Jira", "Tickets for crew jobs and the daily review log"),
            row![
                muted("Project key").size(13),
                iced::widget::text_input("e.g. PROJ", &s.jira_project).on_input(|v| Msg::SetField(SettingsField::JiraProject(v))).size(FS_MD).padding([4, 8]).width(140).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            check(s.jira_for_jobs, "A Jira ticket for every crew job", SettingsField::JiraForJobs),
            note("Found or created in that project; each job can turn it off."),
            check(s.review_log, "Daily work log", SettingsField::ReviewLog),
            row![
                muted("The day's work (pull requests, crew jobs, code reviews, replies) goes in a ticket, marked Done, on weekdays at").size(13),
                iced::widget::text_input("17:30", &s.review_log_time).on_input(|v| Msg::SetField(SettingsField::ReviewLogTime(v))).size(13.5).padding([3, 6]).width(70).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            row![
                muted("Labels").size(13),
                iced::widget::text_input("awak-work-log", &s.review_log_labels).on_input(|v| Msg::SetField(SettingsField::ReviewLogLabels(v))).size(13.5).padding([3, 6]).width(Length::Fill).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 4.0, left: 26.0 }),
            note("On every daily ticket, comma separated, so a Jira filter finds them all (labels = awak-work-log)."),
        ]
        .spacing(8);
        let backup = column![
            head("Backup", "To move to another computer: chats, crew memory, settings, and the Claude accounts' sessions and memory (not their sign-in)"),
            row![
                muted("Automatic backups to").size(13),
                iced::widget::text_input("a folder, e.g. iCloud Drive's", &s.backup_folder).on_input(|v| Msg::SetField(SettingsField::BackupFolder(v))).size(FS_MD).padding([4, 8]).width(Length::Fill).style(input_style),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![muted("every").size(13), num(s.backup_hours, SettingsField::BackupHours), muted("hours (0: never; the last 7 are kept)").size(13)].spacing(8).align_y(Alignment::Center),
            note("A synced folder (iCloud Drive, Dropbox) brings them to the other computer by itself."),
            row![
                small(if self.backing_up { "Backing up…" } else { "Back up now" }, "", Msg::BackupNow),
                muted("to that folder, else Downloads").size(FS_SM),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                iced::widget::text_input("A backup file (.tar.gz) to restore", &self.restore_path).on_input(Msg::RestorePath).size(FS_MD).padding([4, 8]).width(Length::Fill).style(input_style),
                small("Restore…", "", Msg::AskRestore(true)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            note("Restoring replaces this computer's awak data (it is kept aside, next to it) and restarts awak."),
        ]
        .spacing(8);
        let backup = if self.restore_confirm {
            backup.push(
                container(
                    column![
                        text(format!(
                            "Restore {}? awak restarts and replaces its chats, crew and settings with the backup's. What's here now is kept aside, next to it.",
                            self.restore_path.trim()
                        ))
                        .size(13),
                        row![small("Restore and restart", "danger", Msg::RestoreNow), small("Cancel", "ghost", Msg::AskRestore(false))].spacing(8),
                    ]
                    .spacing(8),
                )
                .padding([10, 12])
                .style(panel(PANEL2, color!(0x6b2b2b))),
            )
        } else {
            backup
        };
        // One of them, for its Settings tab.
        match which {
            "chat" => chat_apps.into(),
            "jira" => jira.into(),
            "backup" => backup.into(),
            _ => speed.into(),
        }
    }

    fn usage_page(&self) -> Element<'_, Msg> {
        let r = self.usage_report.clone().unwrap_or_default();
        let k = |v: &serde_json::Value| crate::savings::k_tokens(v.as_u64().unwrap_or(0));
        let usd = |v: &serde_json::Value| {
            let n = v.as_f64().unwrap_or(0.0);
            if n >= 100.0 { format!("${n:.0}") } else { format!("${n:.2}") }
        };
        let tile = |label: &'static str, big: String, sub: String, accent: bool| {
            container(column![muted(label).size(12), text(big).font(BOLD).size(26).color(if accent { ORANGE } else { FG }), muted(sub).size(FS_SM)].spacing(2))
                .padding(14)
                .width(Length::Fill)
                .style(panel(PANEL, BORDER))
        };
        let (used, saved) = (&r["used"], &r["saved"]);
        // Dollars and savings are counted from the same day (awak 0.2.59, or
        // the first check); token totals from the first run.
        let short = |d: &str| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
        let ranged = r["range"].is_object();
        let since = if ranged {
            let (f, t) = (short(r["range"]["from"].as_str().unwrap_or("")), short(r["range"]["to"].as_str().unwrap_or("")));
            match (f.is_empty(), t.is_empty()) {
                (false, false) if f == t => format!(" on {f}"),
                (false, false) => format!(", {f} – {t}"),
                (false, true) => format!(" since {f}"),
                (true, false) => format!(" until {t}"),
                _ => String::new(),
            }
        } else {
            r["compare"]["since"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| format!(" since {}", t.with_timezone(&chrono::Local).format("%-d %b")))
                .unwrap_or_default()
        };
        // The dates: presets, or a range typed as 2026-12-01.
        let preset = |label: &'static str, key: &'static str| small(label, if self.usage_preset == key { "" } else { "ghost" }, Msg::UsagePreset(key));
        let mut dates = row![
            preset("All time", "all"),
            preset("Today", "today"),
            preset("7 days", "7"),
            preset("30 days", "30"),
            preset("This month", "month"),
            preset("Range…", "custom"),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        if self.usage_preset == "custom" {
            dates = dates
                .push(text_input("2026-12-01", &self.usage_from).on_input(Msg::UsageFrom).size(13).width(110).style(input_style))
                .push(muted("to").size(12))
                .push(text_input("2026-12-11", &self.usage_to).on_input(Msg::UsageTo).size(13).width(110).style(input_style));
        }
        // Day-by-day counts start on their first day; earlier ones are only
        // in All time.
        let first = r["days_from"].as_str().unwrap_or("");
        let from = r["range"]["from"].as_str().unwrap_or("");
        let estimated = r["estimated_until"].as_str().unwrap_or("");
        let early_note = if ranged && !estimated.is_empty() && from < estimated {
            Some(muted(format!("Before {}, each chat's tokens are estimated from its turns per day (awak kept totals only then); checks without AI are counted from {} on.", short(estimated), short(estimated))).size(12))
        } else if ranged && (first.is_empty() || from < first) {
            Some(muted(if first.is_empty() { "Usage by date is counted from today on; All time has everything before.".to_string() } else { format!("Usage by date is counted from {} on; All time has everything before.", short(first)) }).size(12))
        } else {
            None
        };
        let line = |name: String, extra: String, tokens: String, dollars: String| {
            row![
                text(name).size(13.5).width(Length::Fill),
                muted(extra).size(12),
                text(tokens).size(13.5).width(70).align_x(iced::alignment::Horizontal::Right),
                text(dollars).size(13.5).width(70).align_x(iced::alignment::Horizontal::Right),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        };
        let mut col = column![
            row![small("‹ Back", "ghost", Msg::Back), text("Usage").font(BOLD).size(FS_XL), space().width(Length::Fill), small("Refresh", "ghost", Msg::UsageRefresh)].spacing(8).align_y(Alignment::Center),
            muted("awak runs Claude on your plan. The dollars show what the same tokens would cost through the API, to compare.").size(13),
            dates,
        ]
        .spacing(12)
        .max_width(820);
        if let Some(n) = early_note {
            col = col.push(n);
        }
        col = col.push(
            row![
                tile("Used", usd(&used["usd"]), format!("at API prices{since} · {} tokens{}", k(&used["tokens"]), if ranged { "" } else { " all time" }), false),
                tile(
                    "Saved by awak",
                    format!("{} · {}%", usd(&saved["usd"]), saved["percent"].as_f64().unwrap_or(0.0)),
                    format!("{}% less than without awak, at API prices{since} · {} tokens", saved["percent"].as_f64().unwrap_or(0.0), k(&saved["tokens"])),
                    true,
                ),
                tile("Checks without AI", saved["checks"].as_u64().unwrap_or(0).to_string(), "Claude turns not needed".into(), false),
            ]
            .spacing(10),
        );
        // Where the plan windows and the day budget are headed, and the budgets.
        col = col.push(self.usage_outlook(&r));
        // The same work in bare Claude CLI sessions: what awak used plus
        // every turn it saved, in dollars (counted over the same time).
        let cmp = &r["compare"];
        let money = |v: &serde_json::Value| v.as_f64().unwrap_or(0.0);
        let (cli, mine) = (money(&cmp["cli_usd"]), money(&cmp["awak_usd"]));
        if cli > 0.0 {
            let bar = |label: &'static str, dollars: f64, color: Color| {
                let part = ((dollars / cli) * 1000.0).round().max(1.0) as u16;
                column![
                    row![text(label).size(13.5), space().width(Length::Fill), muted(format!("{} at API prices", usd(&serde_json::json!(dollars)))).size(13)],
                    row![
                        container(space().height(12)).width(Length::FillPortion(part)).style(move |_| container::Style {
                            background: Some(color.into()),
                            border: Border { radius: 4.0.into(), ..Border::default() },
                            ..container::Style::default()
                        }),
                        space().width(Length::FillPortion(1000u16.saturating_sub(part).max(1))),
                    ],
                ]
                .spacing(4)
            };
            let less = 100.0 * (1.0 - mine / cli);
            col = col.push(hr()).push(text(format!("Compared with the bare Claude CLI{}", since)).font(BOLD).size(FS_LG)).push(
                column![
                    bar("Bare Claude CLI (estimated)", cli, MUTED),
                    bar("awak", mine, ORANGE),
                    muted(format!("{less:.0}% less for the same work, at API prices: what awak used, plus a Claude turn for every check it did without AI.")).size(FS_SM),
                ]
                .spacing(10),
            );
        }
        col = col.push(hr()).push(text("Saved by awak").font(BOLD).size(FS_LG)).push(
            muted("Each check awak did itself, without AI, instead of waking Claude. A bare Claude CLI session would spend a turn on each, reading the whole chat again. Counted at the chat's size, read from the cache, plus a short answer: an estimate on the low side.").size(FS_SM),
        );
        let kinds = saved["kinds"].as_array().cloned().unwrap_or_default();
        if kinds.is_empty() {
            col = col.push(muted("Nothing yet: watches, Teams activity and reviews waiting for fixes count here once they run.").size(13));
        }
        for x in &kinds {
            col = col.push(line(x["label"].as_str().unwrap_or("").into(), format!("{} checks", x["checks"]), k(&x["tokens"]), usd(&x["usd"])));
        }
        // Other savings, each estimated by its own rule; not in the
        // comparison above.
        let estimates = saved["estimates"].as_array().cloned().unwrap_or_default();
        if estimates.iter().any(|e| e["usd"].as_f64().unwrap_or(0.0) > 0.0) {
            col = col.push(text("Other savings (estimates)").font(BOLD).size(FS_MD)).push(
                muted("Search tool: files the hits came from, read whole (each up to what Claude's Read takes at once), minus what the search returned. Compaction: tokens it removed, read again on every later turn. Cheaper model: jobs priced on their crew member's model. Not in the comparison above.").size(12),
            );
            for e in &estimates {
                let tokens = if e["tokens"].as_u64().unwrap_or(0) > 0 { k(&e["tokens"]) } else { "—".into() };
                let extra = e["checks"].as_u64().filter(|n| *n > 0).map(|n| format!("{n} searches")).unwrap_or_default();
                col = col.push(line(e["label"].as_str().unwrap_or("").into(), extra, tokens, usd(&e["usd"])));
            }
        }
        col = col.push(hr()).push(text("Used").font(BOLD).size(FS_LG)).push(
            muted(format!("{} in · {} out · {} read from cache", k(&used["tokens_in"]), k(&used["tokens_out"]), k(&used["tokens_cached"]))).size(FS_SM),
        );
        for c in r["crew"].as_array().into_iter().flatten() {
            let name = format!("{}{}", c["name"].as_str().unwrap_or(""), if c["active"] == true { "" } else { " (let go)" });
            col = col.push(line(name, String::new(), k(&c["tokens"]), usd(&c["usd"])));
        }
        // Each Claude account: what it ran, and its plan windows now.
        if let Some(accts) = r["accounts"].as_array().filter(|a| !a.is_empty()) {
            let since = r["accounts_since"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&chrono::Local).format("%-d %b").to_string());
            col = col.push(hr()).push(text("Accounts").font(BOLD).size(FS_LG)).push(
                muted(match &since {
                    Some(d) => format!("Tokens and their API price per account since {d}, counted on the account that ran each turn; then its 5-hour and weekly windows now."),
                    None => "Counted per account from the next turn on; then each account's 5-hour and weekly windows now.".into(),
                })
                .size(FS_SM),
            );
            for a in accts {
                let pct = |x: &serde_json::Value| format!("{:.0}%", x.as_f64().unwrap_or(0.0) * 100.0);
                let cap = a["cap"].as_f64().filter(|c| *c < 1.0).map(|c| format!(" (cap {:.0}%)", c * 100.0)).unwrap_or_default();
                let tag = |k: &str, d: &str| a[k].as_str().unwrap_or(d).to_string();
                let windows = if a["has_short"] == false && a["agent"].as_str().is_some_and(|g| g != "claude") {
                    format!("{} {}", tag("long", "week"), pct(&a["week"]))
                } else {
                    format!("{} {}{cap} · {} {}", tag("short", "5 h"), pct(&a["five_hour"]), tag("long", "week"), pct(&a["week"]))
                };
                col = col.push(line(a["name"].as_str().unwrap_or("").into(), windows, k(&a["tokens"]), usd(&a["usd"])));
            }
        }
        // Claude, Codex and Antigravity side by side (compare.rs).
        let cmp = &r["agents"];
        if let Some(agents) = cmp["agents"].as_array().filter(|a| a.len() > 1) {
            col = col.push(hr()).push(text("Agents compared").font(BOLD).size(FS_LG)).push(muted(COMPARE_NOTE).size(FS_SM));
            let cell = |t: String, best: bool| text(t).size(FS_MD).font(if best { BOLD } else { Font::DEFAULT }).color(if best { GREEN } else { FG }).width(Length::FillPortion(2));
            let head = agents.iter().fold(row![text("").width(Length::FillPortion(3))].spacing(8), |h, a| h.push(text(a["name"].as_str().unwrap_or("").to_string()).font(BOLD).size(FS_MD).width(Length::FillPortion(2))));
            col = col.push(head);
            for t in cmp["table"].as_array().into_iter().flatten() {
                let mut line = row![muted(t["label"].as_str().unwrap_or("").to_string()).size(FS_SM).width(Length::FillPortion(3))].spacing(8);
                for (i, c) in t["cells"].as_array().into_iter().flatten().enumerate() {
                    line = line.push(cell(c.as_str().unwrap_or("").into(), t["best"].as_u64() == Some(i as u64)));
                }
                col = col.push(line);
            }
            for a in agents {
                for p in a["plans"].as_array().into_iter().flatten() {
                    col = col.push(line(
                        format!("{} · {}", a["name"].as_str().unwrap_or(""), p["name"].as_str().unwrap_or("")),
                        format!("a full {} of this plan does about {}; a month", p["window"].as_str().unwrap_or("week"), usd(&p["holds_usd"])),
                        String::new(),
                        usd(&p["month_usd"]),
                    ));
                }
            }
            if cmp["comparable"] != true {
                col = col.push(muted(format!("Too early to name a better one: that needs {} finished jobs on at least two agents.", cmp["enough_jobs"])).size(FS_SM));
            }
            if let Some(n) = cmp["mixed_jobs"].as_u64().filter(|n| *n > 0) {
                col = col.push(muted(format!("{n} jobs that changed agent are left out.")).size(FS_SM));
            }
            if let Some(n) = cmp["unpriced_note"].as_str() {
                col = col.push(muted(n.to_string()).size(FS_SM));
            }
        }
        // The project map: input per turn in each repository, before and since.
        if let Some(maps) = r["maps"].as_array().filter(|m| !m.is_empty()) {
            col = col.push(hr()).push(text("Project map").font(BOLD).size(FS_LG)).push(
                muted("Input tokens of an average turn (new and read from cache) in each repository's chats, before awak first mapped it and since. All time.").size(FS_SM),
            );
            for m in maps {
                let built = m["built"].as_str().and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
                let turns = format!("mapped {built} · {} turns before, {} since", m["before"]["turns"], m["after"]["turns"]);
                let change = m["change_pct"].as_f64().map(|c| format!("{c:+.0}%")).unwrap_or_else(|| "—".into());
                col = col.push(line(m["name"].as_str().unwrap_or("").into(), turns, format!("{} → {}", k(&m["before"]["input_per_turn"]), k(&m["after"]["input_per_turn"])), change));
            }
        }
        if let Some(jobs) = r["jobs"].as_array().filter(|j| !j.is_empty()) {
            col = col.push(hr()).push(text("Recent jobs").font(BOLD).size(FS_LG)).push(
                muted(if ranged { "The costliest first: jobs last updated in these days, with all they used." } else { "The costliest first." }).size(FS_SM),
            );
            for j in jobs {
                col = col.push(line(j["title"].as_str().unwrap_or("").into(), j["crew"].as_str().unwrap_or("").into(), k(&j["tokens"]), usd(&j["usd"])));
            }
        }
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    /// The Usage page's forecast and budgets: each account's windows at the
    /// current pace, the day budget, crew members' and jobs' budgets, and
    /// what is paused at one.
    fn usage_outlook(&self, r: &serde_json::Value) -> Element<'_, Msg> {
        let money = |v: &serde_json::Value| crate::budget::usd(v.as_f64().unwrap_or(0.0));
        let mut col = column![
            text("Forecast and budgets").font(BOLD).size(FS_LG),
            muted("Each plan window at the pace of recent use (the last hour for short windows; the last day and the window so far for a week or longer).").size(FS_SM),
        ]
        .spacing(8);
        for a in r["forecasts"]["accounts"].as_array().into_iter().flatten() {
            for w in a["windows"].as_array().into_iter().flatten() {
                let said = w["text"].as_str().filter(|t| !t.is_empty()).unwrap_or("no use lately").to_string();
                let color = if matches!(w["outlook"].as_str(), Some("runs_out" | "at_cap")) { ORANGE } else { FG };
                col = col.push(
                    row![
                        text(format!("{} · {}", a["name"].as_str().unwrap_or(""), w["tag"].as_str().unwrap_or(""))).size(13.5).width(180),
                        muted(format!("{:.0}%", w["used"].as_f64().unwrap_or(0.0) * 100.0)).size(13).width(50),
                        text(said).size(13.5).color(color).width(Length::Fill),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                );
            }
        }
        let b = &r["budgets"];
        match r["forecasts"]["day"].as_object() {
            Some(d) => col = col.push(row![text("Day budget").size(13.5).width(180), text(d.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string()).size(13.5)].spacing(12)),
            None => col = col.push(muted("No day budget (Settings → Speed and tokens).").size(FS_SM)),
        }
        for c in b["crew"].as_array().into_iter().flatten() {
            let mut parts = vec![];
            if !c["job"].is_null() {
                parts.push(format!("{} per job", money(&c["job"])));
            }
            if !c["day"].is_null() {
                parts.push(format!("{} of {} today", money(&c["day_used"]), money(&c["day"])));
            }
            col = col.push(row![text(c["name"].as_str().unwrap_or("").to_string()).size(13.5).width(180), muted(parts.join(" · ")).size(13)].spacing(12));
        }
        for j in b["jobs"].as_array().into_iter().flatten() {
            let paused = j["paused"].as_str().map(|p| format!(" · {p}")).unwrap_or_default();
            col = col.push(
                row![
                    text(crate::app::shorten(j["title"].as_str().unwrap_or(""), 40)).size(13.5).width(Length::Fill),
                    text(format!("{} of {}{paused}", money(&j["used"]), money(&j["limit"]))).size(13).color(if paused.is_empty() { MUTED } else { ORANGE }),
                ]
                .spacing(12),
            );
        }
        for p in b["paused"].as_array().into_iter().flatten() {
            col = col.push(text(format!("{}: {}", p["name"].as_str().unwrap_or(""), p["text"].as_str().unwrap_or(""))).size(13).color(ORANGE));
        }
        column![hr(), col].spacing(12).into()
    }

    /// Skills: drafts waiting to be saved, then every skill (all projects,
    /// then each project's), each with its text, Use and Delete.
    /// Knowledge's two tabs: what agents search, and their skills.
    pub(super) fn knowledge_tabs(&self) -> Element<'_, Msg> {
        let tab = |t: String, on: bool, m: Msg| button(text(t).size(FS_MD)).padding([4, 12]).style(btn(if on { "" } else { "ghost" })).on_press(m);
        let skills = if self.skill_drafts.is_empty() { "Skills".to_string() } else { format!("Skills · {}", self.skill_drafts.len()) };
        row![
            small("‹ Back", "ghost", Msg::Back),
            text("Knowledge").font(BOLD).size(FS_XL),
            space().width(12),
            tab("Search".into(), self.page == Page::Knowledge, Msg::ShowKnowledge),
            tab(skills, self.page == Page::Skills, Msg::ShowSkills),
            tab(
                if self.pb.drafts.is_empty() && self.pb.suggestions.is_empty() { "Playbooks".to_string() } else { format!("Playbooks · {}", self.pb.drafts.len() + self.pb.suggestions.len()) },
                self.page == Page::Playbooks,
                Msg::Pb(super::playbook_view::PbMsg::Show)
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    fn skills_view(&self) -> Element<'_, Msg> {
        let mut col = column![
            self.knowledge_tabs(),
            muted("Claude Code skills: procedures Claude picks up when a task matches their description, or that you start with /name. Make one from a chat: open its Prompts panel (💬 on the chat's right edge), then Make a skill from this chat. Saved for all projects, it goes to every account, so a chat keeps it when it moves to another account.").size(13),
        ]
        .spacing(12)
        .max_width(820);
        let body = |t: &str| {
            container(text(t.to_string()).font(MONO).size(12))
                .padding(10)
                .width(Length::Fill)
                .style(panel(PANEL2, BORDER))
        };
        if !self.skill_drafts.is_empty() {
            col = col.push(hr()).push(text("Drafts to save").font(BOLD).size(FS_LG));
        }
        for d in self.skill_drafts.iter().rev() {
            let open = self.skill_open.contains(&d.id);
            let project = std::path::Path::new(&d.cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| d.cwd.clone());
            let replaces = self.skills.iter().any(|s| s.name == d.name && match &s.place {
                crate::skills::Place::Everywhere => true,
                crate::skills::Place::Plugin(_) => false,
                crate::skills::Place::Project(p) => *p == d.cwd,
            });
            let mut card = column![
                row![text(&d.name).font(MONO).size(FS_MD).color(BLUE), space().width(Length::Fill), muted(format!("from {} · {}", d.chat, d.at.with_timezone(&chrono::Local).format("%a %d %b %H:%M"))).size(FS_XS)]
                    .align_y(Alignment::Center),
                text(&d.description).size(13),
            ]
            .spacing(6);
            if replaces {
                card = card.push(text("A skill with this name exists: saving replaces it.").size(12).color(ORANGE));
            }
            if open {
                card = card.push(body(&d.text));
            }
            card = card.push(
                row![
                    small("Save for all projects", "primary", Msg::SkillSave(d.id.clone(), true)),
                    button(text(format!("Save for {project}")).size(13)).padding([4, 10]).style(btn("")).on_press(Msg::SkillSave(d.id.clone(), false)),
                    small(if open { "Hide text" } else { "Read it" }, "ghost", Msg::SkillToggle(d.id.clone())),
                    space().width(Length::Fill),
                    small("Discard", "ghost", Msg::SkillDiscard(d.id.clone())),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
            col = col.push(container(card).padding(12).width(Length::Fill).style(panel(PANEL, ORANGE)));
        }
        let many = self.app.accounts().len() > 1;
        let mut last: Option<String> = None;
        for s in &self.skills {
            let group = s.group();
            if last.as_ref() != Some(&group) {
                let head = match &s.place {
                    crate::skills::Place::Project(p) => self.short_path(p),
                    _ => group.clone(),
                };
                col = col.push(hr()).push(text(head).font(BOLD).size(FS_LG));
                if matches!(s.place, crate::skills::Place::Plugin(_)) {
                    col = col.push(muted("Managed with /plugin in Claude Code: read here, not changed.").size(12));
                }
                last = Some(group);
            }
            // Where it is from, and which accounts have it (chats move between them).
            let mut about = vec![];
            if let Some(m) = &s.made {
                about.push(m.clone());
            }
            if many && !s.accounts.is_empty() {
                about.push(format!("on {}", s.accounts.join(", ")));
            }
            let key = s.path.display().to_string();
            let open = self.skill_open.contains(&key);
            let deleting = self.skill_delete.as_ref() == Some(&s.path);
            let mut row_ = row![
                button({
                    let mut c = column![text(&s.name).font(MONO).size(13.5).color(BLUE), muted(crate::app::shorten(&s.description, 220)).size(12)].spacing(2);
                    if !about.is_empty() {
                        c = c.push(text(about.join(" · ")).size(FS_XS).color(ACCENT));
                    }
                    c
                })
                    .width(Length::Fill)
                    .padding([4, 6])
                    .style(btn("ghost"))
                    .on_press(Msg::SkillToggle(key.clone())),
                small("Use", "ghost", Msg::SkillUse(s.command())),
            ]
            .spacing(4)
            .align_y(Alignment::Center);
            row_ = if matches!(s.place, crate::skills::Place::Plugin(_)) {
                row_
            } else if deleting {
                row_.push(small("Delete it", "danger", Msg::SkillDelete(s.path.clone())))
            } else {
                row_.push(small("Delete", "ghost", Msg::SkillAskDelete(s.path.clone())))
            };
            col = col.push(row_);
            if open {
                let text_ = std::fs::read_to_string(&s.path).unwrap_or_default();
                col = col.push(
                    column![
                        body(&text_),
                        row![muted(self.short_path(&key)).font(MONO).size(FS_XS), space().width(Length::Fill), small("Open file", "ghost", Msg::OpenUrl(key.clone()))]
                            .align_y(Alignment::Center),
                    ]
                    .spacing(4),
                );
            }
        }
        if self.skills.is_empty() && self.skill_drafts.is_empty() {
            col = col.push(muted("No skills yet.").size(13));
        }
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    fn knowledge_view(&self) -> Element<'_, Msg> {
        let k = &self.knowledge;
        let folders = self.app.settings().knowledge;
        let mut col = column![
            self.knowledge_tabs(),
            muted("What agents find with the search tool: their own workspace folder, crew memory, and these folders (docs, notes, other projects). Files ignored by git, build output and binaries are skipped.").size(13),
        ]
        .spacing(12)
        .max_width(820);
        if !self.app.settings().rag {
            col = col.push(text("The search tool is off. Turn it on in Settings → Speed and tokens.").size(13).color(ORANGE));
        }
        // Is the search tool used? Counted from every agent's tool calls.
        let searches: u32 = self.workspaces.iter().map(|w| w.search_calls).sum();
        let greps: u32 = self.workspaces.iter().map(|w| w.grep_calls).sum();
        let mut top: Vec<&Workspace> = self.workspaces.iter().filter(|w| w.search_calls + w.grep_calls > 0).collect();
        top.sort_by_key(|w| std::cmp::Reverse(w.search_calls + w.grep_calls));
        let mut usage = column![text("How agents search").font(BOLD).size(FS_LG), muted(format!("search tool {searches}× · grep-style {greps}× (grep, rg, find, Grep, Glob), all agents")).size(13)].spacing(4);
        for w in top.into_iter().take(6) {
            usage = usage.push(muted(format!("{}: search {}× · grep {}×", w.name, w.search_calls, w.grep_calls)).size(12));
        }
        col = col.push(hr()).push(usage);
        col = col.push(hr()).push(text("Knowledge folders").font(BOLD).size(FS_LG));
        for (i, f) in folders.iter().enumerate() {
            col = col.push(
                row![text(self.short_path(&ops_expand(f))).font(MONO).size(13), space().width(Length::Fill), small("Remove", "ghost", Msg::KnowledgeRemove(i))]
                    .align_y(Alignment::Center),
            );
        }
        if folders.is_empty() {
            col = col.push(muted("None yet.").size(13));
        }
        col = col.push(
            row![
                text_input("~/projects/docs", &k.add).on_input(Msg::KnowledgeAdd).on_submit(Msg::KnowledgeAddSave).size(FS_MD).style(input_style),
                small("Add folder", "", Msg::KnowledgeAddSave),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        col = col.push(hr()).push(row![text("Indexes").font(BOLD).size(FS_LG), space().width(Length::Fill), small("Refresh", "ghost", Msg::KnowledgeRefresh)].align_y(Alignment::Center));
        match &k.indexes {
            None => col = col.push(muted("Loading…").size(13)),
            Some(ix) if ix.is_empty() => col = col.push(muted("Nothing indexed yet. Folders are indexed the first time something searches them.").size(13)),
            Some(ix) => {
                for x in ix {
                    let when = x.built_at.with_timezone(&chrono::Local).format("%H:%M").to_string();
                    col = col.push(
                        column![
                            text(self.short_path(&x.root)).font(MONO).size(13),
                            muted(format!("{} files · {} chunks · indexed {when}{}", x.files, x.chunks, if x.truncated { " · too big, partly indexed" } else { "" })).size(12),
                        ]
                        .spacing(2),
                    );
                }
            }
        }
        let mut scopes = vec![Choice(String::new(), "Knowledge folders".into())];
        scopes.extend(self.workspaces.iter().filter(|w| !w.oneshot && w.job.is_none()).map(|w| Choice(w.id.clone(), format!("{} + knowledge", w.name))));
        let scope = scopes.iter().find(|c| Some(&c.0) == k.scope.as_ref()).cloned().or_else(|| scopes.first().cloned());
        col = col.push(hr()).push(text("Try a search").font(BOLD).size(FS_LG)).push(
            row![
                text_input("invoice tax rounding", &k.query).on_input(Msg::KnowledgeQuery).on_submit(Msg::KnowledgeSearch).size(FS_MD).style(input_style),
                picker(scopes, scope, Msg::KnowledgeScope).text_size(14),
                small(if k.searching { "Searching…" } else { "Search" }, "primary", Msg::KnowledgeSearch),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if let Some(e) = &k.error {
            col = col.push(text(e).color(RED).size(13));
        }
        if let Some(hits) = &k.hits {
            if hits.is_empty() {
                col = col.push(muted("No matches.").size(13));
            }
            for h in hits {
                col = col.push(
                    container(column![
                        row![text(format!("{}:{}-{}", self.short_path(&h.path), h.start, h.end)).font(MONO).size(FS_SM).color(BLUE), space().width(Length::Fill), muted(format!("score {:.1}", h.score)).size(12)],
                        // Not shortened with trim: the line numbers are right-aligned.
                        text(if h.text.chars().count() > 900 { format!("{}…", h.text.chars().take(900).collect::<String>()) } else { h.text.clone() }).font(MONO).size(12),
                    ].spacing(6))
                    .padding(10)
                    .width(Length::Fill)
                    .style(panel(PANEL, BORDER)),
                );
            }
        }
        scrollable(container(col.width(Length::Fill)).padding(20).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
    }

    /// Whether the page is a chat, which shows the toasts over its messages.
    fn toasts_in_chat(&self) -> bool {
        self.chat_shown()
    }

    /// A chat's part below its header, with the toasts over its top right:
    /// clear of the header however many rows it has open (the ⋯ row, a
    /// confirmation's buttons). The same shape with none, so the message box
    /// keeps its focus as one comes or goes.
    pub(super) fn under_toasts<'a>(&'a self, body: Element<'a, Msg>) -> Element<'a, Msg> {
        stack![body, self.toasts_view()].into()
    }

    fn toasts_view(&self) -> Element<'_, Msg> {
        let mut col = column![].spacing(8).width(TOASTS_W);
        for (k, t) in self.toasts.iter().enumerate() {
            let head = row![
                text(&t.title).font(BOLD).size(FS_MD).width(Length::Fill),
                tip(
                    button(container(muted("×").size(FS_LG)).center(Length::Fill)).width(28).height(28).padding(0).style(btn("ghost")).on_press(Msg::DismissToast(k)),
                    "Dismiss (Esc)",
                ),
            ]
            .align_y(Alignment::Start);
            let card = container(column![head, muted(&t.body).size(13)].spacing(2))
                .padding([10, 12])
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(PANEL2.into()),
                    border: Border { color: INPUT_BORDER, width: 1.0, radius: Radius::new(8) },
                    text_color: Some(FG),
                    shadow: iced::Shadow { color: Color::from_rgba(0.0, 0.0, 0.0, 0.5), offset: iced::Vector::new(0.0, 4.0), blur_radius: 16.0 },
                    ..container::Style::default()
                });
            // Opens its chat; one with none: Replies for a reply to approve,
            // else it just goes.
            col = col.push(mouse_area(card).on_press(match &t.ws {
                Some(id) => Msg::Select(id.clone()),
                None if t.title.starts_with("Reply") => Msg::ShowReplies,
                None => Msg::DismissToast(k),
            }));
        }
        // In a chat: top right, under its header (its menus stay reachable)
        // and clear of its icon rail, so they never cover what is typed. On
        // a page: over its bottom right corner, away from the buttons at its
        // top; the page keeps no room for them, so it never moves.
        let rail = self.toasts_in_chat();
        let right = if rail { RAIL_W + 14.0 } else { 14.0 };
        let over = container(col).align_right(Length::Fill).padding(Padding { top: 14.0, right, bottom: 14.0, left: 14.0 });
        if rail { over.align_top(Length::Fill) } else { over.align_bottom(Length::Fill) }.into()
    }
}

/// A usage window as (percent, "resets …"): a window whose reset time has
/// passed is empty again (Claude reports it again with the next reply).
fn window(w: Option<(f64, i64)>) -> Option<(f64, String)> {
    let (used, reset) = w?;
    let now = chrono::Utc::now().timestamp();
    if reset > 0 && reset <= now {
        return Some((0.0, String::new()));
    }
    let when = chrono::DateTime::from_timestamp(reset, 0).filter(|_| reset > 0).map(|t| {
        let t = t.with_timezone(&chrono::Local);
        // Today: just the time; later: the day too.
        if t.date_naive() == chrono::Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%a %H:%M").to_string() }
    });
    Some(((used * 100.0).round().clamp(0.0, 100.0), when.unwrap_or_default()))
}

/// Beside an account without Slack.
const SLACK_HINT: &str = "awak's chats use the connectors of this account on claude.ai: connect Slack there (Settings → Connectors). A sign-in to the Slack plugin in the terminal may not count.";

/// Under "Agents compared" on the Usage page.
const COMPARE_NOTE: &str = "Half of the jobs cost less, half more (the median). Dollars are the tokens at each maker's API prices, as each agent counts tokens its own way. Green: the lowest. What a plan does counts only work in awak, so use the account elsewhere and it shows too low.";

/// The tabs on a chat's right edge (Outputs, Prompts, Routine).
pub(super) const RAIL_W: f32 = 64.0;

/// The toasts' width.
const TOASTS_W: f32 = 340.0;

/// A reply's text box: as tall as its lines (long ones wrapped, about 95
/// characters to a line of the card), at least 3 and at most 12; then it
/// scrolls.
pub(super) fn reply_box_height(text: &str) -> f32 {
    let lines: usize = text.split('\n').map(|l| l.chars().count().div_ceil(95).max(1)).sum();
    lines.clamp(3, 12) as f32 * 14.0 * 1.3 + 14.0
}

fn ops_expand(p: &str) -> String {
    crate::ops::expand(p)
}

/// "12k", "1.2M".
pub(super) fn ktok(n: u64) -> String {
    if n >= 1_000_000 { format!("{:.1}M", n as f64 / 1e6) } else if n >= 1000 { format!("{}k", (n as f64 / 1000.0).round()) } else { n.to_string() }
}

/// "45k tokens (+300k cached)": what a session used; cached input is cheap.
impl Gui {
    /// Under the message box: what this chat has used so far (from the
    /// numbers kept on the chat; nothing is counted here).
    fn status_line(&self, w: &Workspace) -> Element<'_, Msg> {
        if w.tokens_in + w.tokens_out == 0 {
            return Column::new().into();
        }
        let mut line = tokens_line(w.tokens_in, w.tokens_out, w.tokens_cached, w.api_usd);
        if w.context_tokens > 0 {
            line = format!("{} in context · {line}", ktok(w.context_tokens));
        }
        muted(line).size(FS_XS).into()
    }
}

pub(super) fn tokens_line(tin: u64, tout: u64, tcached: u64, usd: f64) -> String {
    let main = format!("{} tokens", ktok(tin + tout));
    let line = if tcached > 0 { format!("{main} (+{} cached)", ktok(tcached)) } else { main };
    // What the same tokens would cost through the API, to compare.
    if usd > 0.0 { format!("{line} · ≈ ${usd:.2} at API prices") } else { line }
}

#[cfg(test)]
mod tool_label_tests {
    use super::tool_label;

    /// A connector's tool by a readable name; Claude's own as they are.
    #[test]
    fn friendly_tool_names() {
        assert_eq!(tool_label("mcp__claude_ai_Slack__send_message"), "Slack: send message");
        assert_eq!(tool_label("mcp__jira-cloud__get_issue"), "Jira cloud: get issue");
        assert_eq!(tool_label("mcp__awak__ask"), "Awak: ask");
        assert_eq!(tool_label("Bash"), "Bash");
        assert_eq!(tool_label("mcp__broken"), "mcp__broken");
    }
}
