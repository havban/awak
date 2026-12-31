//! The app window (iced): a sidebar of workspaces and a chat or terminal view.

mod clip;
mod control;
mod crew_view;
mod log;
mod playbook_view;
mod plugin_view;
mod item_view;
mod pr_view;
mod rich;
mod view;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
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

/// The window's size as last left (ui.json), within reason; else the default.
fn window_size(app: &Shared) -> iced::Size {
    let ui: serde_json::Value = std::fs::read(ui_state_path(app)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let side = |k: &str, least: f64, default: f32| ui["win"][k].as_f64().filter(|v| (least..=8000.0).contains(v)).map_or(default, |v| v as f32);
    iced::Size::new(side("w", 480.0, 1280.0), side("h", 360.0, 820.0))
}

pub fn run(app: Shared) -> iced::Result {
    let size = window_size(&app);
    iced::application(move || Gui::new(app.clone()), Gui::update, Gui::view)
        .title(Gui::title)
        .theme(Gui::theme)
        .subscription(Gui::subscription)
        .window(window::Settings {
            size,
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
    /// `awak mcp-control` asks the window something (control.rs).
    Control(control::Req),
    ControlShot(control::Req, std::sync::Arc<window::Screenshot>),
    ControlActed(control::Req, Result<serde_json::Value, String>),
    Resync,
    Select(String),
    Back,
    ShowNew,
    ShowSettings,
    // Crew mode.
    ShowHire,
    HireName(String),
    HireRandomName,
    HireGender(crate::crew::Gender),
    HirePreset(PresetChoice),
    HireTrait(usize, u8),
    HireModel(String),
    HireMode(Mode),
    Hire,
    Hired(Result<String, String>),
    OpenCrew(String),
    CrewTab(CrewTab),
    JobTitle(String),
    JobAccount(Choice),
    JobEffort(Choice),
    /// The crew member's account (new jobs, their chat).
    CrewAccount(Choice),
    /// Move the open chat to another account; one of the other agent
    /// switches it there (fresh, with a brief of the chat).
    SetAccount(Choice),
    /// A switch to the other agent's account, confirmed (or not) after its
    /// warning: what does not carry over.
    AgentSwitch(bool),
    /// Archive (hide) the open workspace, or bring one back.
    Archive(String, bool),
    /// Reviews section: the PR link box, open a review, take one off, show older ones.
    ReviewBox(Option<String>),
    ReviewReply(String),
    ReviewOpen,
    ReviewDismiss(String),
    /// Pause, resume or stop a review (its chat and awak's watching).
    ReviewPause(String),
    ReviewResume(String),
    ReviewStop(String),
    ReviewAgain(String),
    ReviewOk(String),
    /// Jenkins could not review it: here, or Jenkins again.
    ReviewLocal(String),
    ReviewJenkins(String),
    JenkinsTest,
    JenkinsTested(Result<String, String>),
    ReviewSkip(String),
    /// The Replies page (auto replies to mentions).
    ShowReplies,
    DismissToast(usize),
    PostsFilter(String),
    ReconnectTeams,
    AutoReply(bool),
    ReplyEdit(String, String),
    /// Typing in a waiting reply's text box (many lines).
    ReplyDraft(String, text_editor::Action),
    ReplySend(String),
    /// A job request answered by the user instead (their text), no job.
    ReplyAlt(String, String),
    ReplyAnswer(String),
    ReplyDiscard(String),
    ReplyRestore(String),
    /// Discarded replies shown (Replies page).
    ToggleDiscarded,
    AutoSendAnswers(bool),
    /// Settings: the account at this place moved up (true) or down.
    AccountMove(usize, bool),
    ReplyAskFirst(&'static str, bool),
    ReplyPosted(String),
    AutoJobCrew(String),
    /// A job request: who does it, then make the job.
    ReplyCrew(String, String),
    ReplyMakeJob(String),
    /// A Remote Control chat's permission, answered in its terminal.
    AnswerPermission(String, bool),
    /// A job request's existing chat to go to (reply id, workspace id).
    ReplyTarget(String, String),
    ReplySendTo(String),
    /// Test whether Slack and Teams are signed in (background browser).
    TestConnections,
    ConnectionsTested(Vec<(String, bool, String)>),
    /// Look at a chat's watched pages now.
    WatchNow(String),
    /// Open the background browser's window to sign in to Teams and Slack.
    GetExtension,
    SyncExtension,
    /// Choose… beside the extension folder: the system's folder picker.
    ChooseExtensionDir,
    ExtensionDirChosen(Option<String>),
    CopyExtToken,
    /// Hand a job to another crew member (its menu).
    MoveJob(String, String),
    /// Auto review (Settings: review requests) on or off.
    AutoReview(bool),
    ToggleOldReviews,
    /// A review's details in the sidebar, shown or folded.
    ReviewMore(String),
    /// All open reviews, or the first few.
    ReviewsAll,
    /// Keep a done job in the sidebar, or stop.
    PinJob(String, bool),
    /// The right-click menu of a job in the sidebar (None: closed).
    JobMenu(Option<String>),
    /// Where the pointer is over the sidebar (where a job's menu opens).
    Pointer(iced::Point),
    /// The side panel's edge grabbed, the pointer moved while it is held
    /// (its x), and let go: the panel is as wide as it was dragged.
    PanelGrab,
    PanelMove(f32),
    PanelDrop,
    /// The window's width (to keep the chat beside the panel readable).
    Resized(iced::Size),
    /// Resized a moment ago: kept, if that is still its size.
    KeepSize(iced::Size),
    /// Rename a job from that menu: its chat opens with the title to edit.
    RenameJobChat(String),
    /// A crew member's board (a pinned queued job in the sidebar).
    OpenCrewBoard(String),
    JobPrompt(text_editor::Action),
    /// Open or close the new job's dialog.
    JobDialog(bool),
    /// The new job's "Pin to sidebar" box.
    JobPin(bool),
    /// The new job's budget, as typed ("$5", "2M").
    JobBudget(String),
    /// Raise, go on once or stop a chat (or a job) paused at its budget.
    BudgetAct(String, crate::budget::Act),
    JobBudgetAct(String, crate::budget::Act),
    BudgetDone(Result<(), String>),
    /// A crew member's budgets: open the form, per job, per day, save, cancel.
    CrewBudgetEdit,
    CrewBudgetJob(String),
    CrewBudgetDay(String),
    CrewBudgetSave,
    CrewBudgetCancel,
    JobJira(bool),
    JobJiraProject(String),
    /// The new job's "Own worktree" box.
    JobWorktree(bool),
    /// A crew member's jobs get a worktree each: "on", "off", "" (Settings).
    CrewWorktree(Choice),
    /// A finished job's "Remove worktree": step 1 asks, 2 confirms (and,
    /// over uncommitted changes, asks again), 3 discards them.
    RemoveTree(String, u8),
    RemoveTreeCancel,
    TreeRemoved(Result<(), String>),
    /// The project typed in the job form becomes the Settings default.
    JobJiraDefault,
    AddJob,
    Feedback(String, String),
    SendBack(String),
    DeleteJob(String),
    /// "Stop and remove…" on a running job: asked first (None: kept running).
    AskStopJob(Option<String>),
    /// Open a job's worker chat (to answer its permission prompts).
    OpenJob(String),
    AskReport,
    AskFire,
    CancelFire,
    Handover(HandoverChoice),
    LetGo,
    ShowTeam,
    TeamFilter(Option<String>),
    ToggleArchived,
    HireBrief(text_editor::Action),
    SuggestCharacter,
    Suggested(crate::crew::Suggestion),
    ShowMemory(String),
    /// Edit a field of the settings form.
    SetField(SettingsField),
    SaveSettings,
    /// Leaving Settings with changes: save them (true) or discard them.
    LeaveSettings(bool),
    StayInSettings,
    ResetSettings,
    Keep,
    ShowSchedules,
    ShowKnowledge,
    ShowSkills,
    /// Knowledge → Playbooks (playbook_view.rs).
    Pb(playbook_view::PbMsg),
    /// Ask the open chat to draft a skill of what it did.
    MakeSkill,
    /// Save a draft: for all projects (true) or its chat's project.
    SkillSave(String, bool),
    SkillDiscard(String),
    /// Show or fold a draft's or skill's text (its id or path).
    SkillToggle(String),
    SkillAskDelete(std::path::PathBuf),
    SkillDelete(std::path::PathBuf),
    /// Put `/name ` in the open chat's composer.
    SkillUse(String),
    ShowUsage,
    ToggleRoutine,
    /// Settings → Sidebar: move section i up (true) or down.
    SidebarMove(usize, bool),
    /// Settings: which tab shows.
    SettingsTab(&'static str),
    /// The web app from this window started (where) or failed (why).
    Served(Result<String, String>),
    CopyWebToken,
    /// The sidebar's web app strip: start or stop it (saved at once).
    ToggleWeb,
    RetryWeb,
    UsageRefresh,
    /// An account's line under the sidebar: its full bars, or one line again.
    PlanRow(String),
    /// An agent's accounts there: folded away or shown.
    PlanGroup(String),
    /// The Usage page's dates: a preset (all, today, 7, 30, month, custom),
    /// or the custom range's ends ("2026-12-01"), then Apply.
    UsagePreset(&'static str),
    UsageFrom(String),
    UsageTo(String),
    KnowledgeAdd(String),
    KnowledgeAddSave,
    KnowledgeRemove(usize),
    KnowledgeQuery(String),
    KnowledgeScope(Choice),
    KnowledgeSearch,
    KnowledgeHits(Result<Vec<crate::rag::Hit>, String>),
    KnowledgeRefresh,
    KnowledgeIndexes(Vec<crate::rag::Status>),
    AccountAdd,
    /// A new Codex account (its own CODEX_HOME).
    CodexAccountAdd,
    /// The Antigravity account (one: agy keeps one sign-in).
    AntigravityAccountAdd,
    /// A Codex sign-in started: the link and code to show, or why not.
    CodexLogin(String, Result<crate::codex::Login, String>),
    /// A Codex sign-in ended (finished in the browser, or ran out).
    CodexLoginDone(String, Result<(), String>),
    AccountName(usize, String),
    /// An account's cap on its 5-hour window, in percent (empty: none).
    AccountCap(String, String),
    /// An account's cap on its week, in percent (empty: none).
    AccountWeekCap(String, String),
    /// An account's own model (OTHER_MODEL: typed from now on) and effort.
    AccountModel(String, String),
    AccountEffort(String, String),
    AccountDir(usize, String),
    AccountRemove(usize),
    AccountCheck(String),
    AccountChecked(String, Result<ops::AccountStatus, String>),
    AccountSignIn(String),
    NewAccount(Choice),
    HireAccount(Choice),
    HireLook,
    NewLook(String),
    DoneRange(DoneRange),
    /// Change the open crew member's folder: start, type, save, cancel.
    CrewFolderEdit,
    /// Change a crew member's character in words: open/close, the words,
    /// ask Claude, its proposal, apply it.
    CharEdit(bool),
    CharAsk(String),
    CharSuggest,
    CharSuggested(Result<crate::crew::Character, String>),
    CharApply,
    CrewFolderInput(String),
    CrewFolderSave,
    CrewFolderCancel,
    Composer(text_editor::Action),
    Send,
    Done(Result<(), String>),
    Interrupt,
    StopProcess,
    StartTerminal,
    Clear,
    /// A permission shortcut from the empty message box: (Enter, Shift).
    PermShortcut(bool, bool),
    /// "New conversation" pressed: asked first (or the asking taken back).
    AskClear(bool),
    AskDelete,
    /// The delete confirmation taken back.
    Delete,
    Mode(Mode),
    ToggleMenu,
    /// The "Running now" list opened (true) or folded.
    ToggleRunning(bool),
    RenameInput(String),
    /// Show or hide the chat's Outputs panel (links and files it made).
    ToggleOutputs,
    /// The Your prompts tab: open or close, its filter, jump to a message.
    TogglePrompts,
    /// Copy a text (a prompt) to the clipboard.
    CopyText(String),
    /// The chat's folder trust (Claude's dialog, asked here): yes, or not now.
    TrustFolder(String, bool),
    /// An MCP server this chat could not use: open Claude to connect it, or not now.
    McpConnect(String),
    McpDismiss(String),
    PromptsFilter(String),
    /// Jump to a prompt (its place in `prompts`), loading further back if needed.
    JumpTo(usize),
    /// Take an attached file out of the message being written.
    Unattach(std::path::PathBuf),
    /// A queued message back into the message box (its id, or the last).
    EditQueued(Option<String>),
    /// Send a queued message now (Claude's current step is cut short).
    SendNow(String),
    /// Edit the chat's title in its header (a click on it).
    EditTitle(bool),
    RenameSave,
    ModelInput(String),
    ModelSave,
    /// The chat's own effort (empty: the setting).
    SetEffort(Choice),
    Perm(String, &'static str),
    /// Why a permission is denied (optional), per request.
    DenyReason(String, String),
    /// Pick an option: request id, question, label, whether several may be picked.
    Choose(String, String, String, bool),
    /// Typed answer: request id, question, text.
    TypeAnswer(String, String, String),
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
    /// Selecting in a reply (read-only: edits are ignored).
    RichAction(usize, text_editor::Action),
    /// The mouse let go over a reply: open the link pressed, if no drag.
    RichRelease,
    /// The pointer moved over reply `i` (or left it): is it over a link?
    RichHover(usize, Option<iced::Point>),
    /// Sub-agent cards: fold open/shut, type to one, send it.
    ToggleSub(String),
    /// Plugins (plugin_view.rs).
    OpenPluginPage(String, String),
    PluginLoaded(String, String, Result<serde_json::Value, String>),
    PluginForm(String, String),
    PluginAction { plugin: String, source: String, action: String, item: Option<String>, form: Option<String> },
    PluginActed(Result<serde_json::Value, String>),
    PluginSetting(String, String, String),
    PluginSaveSettings(String),
    PluginRestart(String),
    /// A plugin one place up (true) or down in the order (Settings → Plugins).
    PluginMove(String, bool),
    PluginsReload,
    PluginInstallPath(String),
    PluginInstallLink(bool),
    PluginInstall,
    PluginInstalled(Result<String, String>),
    PluginRemove(String),
    /// "Remove…" on a plugin: asked first (None: kept).
    AskPluginRemove(Option<String>),
    /// Settings → Plugins → Add from git (plugin_git.rs): the form, Find,
    /// the folders picked, Install.
    GitUrl(String),
    GitRef(String),
    GitAuto(bool),
    GitFind,
    GitFound(Result<crate::plugin_git::Listing, String>),
    GitPick(String, bool),
    GitInstall,
    GitInstalled(Result<Vec<String>, String>),
    /// A git plugin: Reload from repo, auto update on/off, its ref typed, switched.
    PluginReloadRepo(String),
    PluginAutoUpdate(String, bool),
    PluginRefEdit(String, String),
    PluginRefSet(String),
    PluginGitDone(Result<crate::plugin_git::Outcome, String>),
    /// Reopen this chat with Remote Control (the Claude app on a phone).
    ToPhone,
    /// A terminal workspace back to a chat (the same conversation).
    ToChat,
    /// A chat-view terminal workspace: show its terminal, or its chat.
    ToggleTermView(String),
    /// Continue a job's conversation on the phone (from its board card).
    JobToPhone(String),
    /// Trust this workspace (true asks first), stop trusting, or confirm.
    Trust(bool),
    /// "No" to the open chat's question (view::confirm_view).
    ConfirmClose,
    TrustConfirm,
    RemoveRule(String),
    OpenUrl(String),
    /// Search in the board's Done column.
    DoneQuery(String),
    SubInput(String, String),
    SubSend(String),
    CopyItem(usize),
    /// The chat log was scrolled; true when it is at (or near) the bottom.
    LogScrolled(bool),
    /// Back to the latest message (the ↓ button).
    ToLatest,
    /// Search in the chat: open, the text, the next (true: older) match, close.
    SearchOpen,
    SearchText(String),
    SearchNext(bool),
    SearchClose,
    BackupNow,
    BackupDone(Result<String, String>),
    RestorePath(String),
    /// "Restore…": asked first (false: not now).
    AskRestore(bool),
    RestoreNow,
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
    /// Result of a check on awak.sh (None: up to date or offline).
    UpdateChecked(Option<crate::update::Latest>),
    CheckUpdate,
    /// After an update: show or hide what is new, or put it away.
    ToggleWhatsNew,
    DismissWhatsNew,
    /// The "Check for updates" button: like CheckUpdate, but says so when
    /// there is nothing newer or the check fails.
    CheckNow,
    CheckedNow(Result<Option<crate::update::Latest>, String>),
    /// Restart now / not by itself after an update.
    RestartLater,
    DoUpdate,
    Updated(Result<String, String>),
    Restart,
    Keyboard(keyboard::Event),
    /// Completion list: move the highlight, insert one (usize::MAX: the
    /// highlighted one), or close it.
    SuggMove(i32),
    SuggPick(usize),
    SuggClose,
    /// The window is up (macOS has finished launching the app).
    /// The window opened, this wide.
    Opened(f32),
    /// A file dropped on the window: its path goes in the open message box.
    Dropped(PathBuf),
    /// Cmd/Ctrl+V in a message box: copied files attach, anything else pastes.
    Paste(Field),
    Pasted(Field, Option<String>),
    Focus(bool),
    Tick,
    /// A link clicked in a chat or its Outputs: a pull request, issue or
    /// ticket opens beside the chat (unless set to the browser), anything
    /// else outside.
    LinkOpen(String),
    /// A pull request, issue or ticket beside the chat: shown, and read now
    /// if not yet.
    ItemShow(String),
    PrInfo(String, Result<crate::prs::Pr, String>),
    IssueInfo(String, Result<crate::items::Issue, String>),
    TicketInfo(String, Result<crate::jira::Ticket, crate::jira::Fail>),
    JenkinsInfo(String, Result<crate::jenkins_page::Page, crate::jenkins_page::Miss>),
    /// A run shown is read again while it runs (its link; which reading).
    JenkinsPoll(String, u64),
    JenkinsMore(String),
    JenkinsAskStop(String),
    /// The answer: stop it, or not.
    JenkinsStop(String, bool),
    JenkinsStopped(String, Result<(), String>),
    JenkinsSettings,
    /// The side panel's tab: Outputs (None) or an item's link.
    ItemTab(Option<String>),
    ItemClose(String),
    ItemRefresh(String),
    /// An issue's or ticket's comments shown all (by its link).
    AllComments(String),
    /// Settings → Jira: the JIRA_* variables found (read off the UI
    /// thread); Test.
    JiraEnv(crate::jira::EnvStatus),
    JiraTest,
    JiraTested(Result<String, String>),
    /// Settings, on its Jira tab (from a ticket without a token).
    JiraSettings,
    PrFiles(String, Result<Vec<crate::prs::FileDiff>, String>),
    /// A file picked in a pull request's list (its key; None: all files).
    PrFile(String, Option<String>),
    /// A file's diff folded or unfolded (key: PR key and path).
    PrFold(String),
    /// A long file's diff shown whole.
    PrFull(String),
    Toast(String),
    /// Back and forward between the places the window showed.
    NavBack,
    NavForward,
}

/// A side panel's width as dragged from `was`: at least 240, and the chat
/// beside it keeps 320 of the window (less the sidebar and the tabs), but a
/// drag never makes it narrower than it was by itself.
pub(crate) fn panel_width(w: f32, was: f32, window: f32) -> f32 {
    let most = (window - 300.0 - view::RAIL_W - 4.0 - 320.0).max(240.0).max(was);
    w.clamp(240.0, most)
}

impl Gui {
    /// The side panel's width as drawn: as dragged, but the chat keeps 320
    /// of a window made smaller since.
    pub(crate) fn side_w(&self, pr: bool) -> f32 {
        let w = if pr { self.pr_w } else { self.panel_w };
        w.min((self.win_w - 300.0 - view::RAIL_W - 4.0 - 320.0).max(240.0))
    }
}

/// A place the window showed: a page, and on the chat page its chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub page: Page,
    pub chat: Option<String>,
}

/// A chat's side panel as it was left: which one was open, and its tabs.
#[derive(Default)]
struct SidePanel {
    outputs: bool,
    prompts: bool,
    routine: bool,
    tabs: Vec<String>,
    tab: Option<String>,
}

/// A PR's files, by head commit: read again once it moves.
pub(crate) fn pr_key(p: &crate::prs::Pr) -> String {
    format!("{}#{}@{}", p.repo, p.number, p.head)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Workspace,
    New,
    Schedules,
    Settings,
    Hire,
    Crew,
    Knowledge,
    /// Tokens used (at API prices) and what awak saved.
    Usage,
    /// All crew members' jobs on one board.
    Team,
    /// A plugin's page (which: `Gui::plugin_page`).
    Plugin,
    /// Auto replies: waiting for approval, and sent.
    Replies,
    /// Claude Code skills, and drafts waiting to be saved.
    Skills,
    /// Playbooks, their runs, drafts learned from repetitive work.
    Playbooks,
}

/// A crew member's character change, asked in words (crew page).
#[derive(Default)]
pub struct CharEdit {
    pub ask: String,
    pub busy: bool,
    pub proposal: Option<crate::crew::Character>,
}

/// The boxes that complete `/commands` and `@files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggFor {
    Composer,
    /// A new job's title (completed at its end: a one-line box keeps its
    /// cursor to itself).
    JobTitle,
    /// A new job's instructions.
    JobPrompt,
}

/// Who gets a leaving crew member's unfinished jobs (None: stop them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverChoice(pub Option<String>, pub String);

impl std::fmt::Display for HandoverChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// The message boxes that take files (pasted or dropped).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Composer,
    JobPrompt,
}

/// Cmd+V (Ctrl+V elsewhere) in a focused text editor.
pub(super) fn is_paste(kp: &text_editor::KeyPress) -> bool {
    matches!(kp.status, text_editor::Status::Focused { .. })
        && kp.modifiers.command()
        && !kp.modifiers.alt()
        && kp.key.to_latin(kp.physical_key) == Some('v')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrewTab {
    Chat,
    Board,
    Report,
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetChoice(pub String);

impl std::fmt::Display for PresetChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub struct HireForm {
    /// What the user needs this crew member for.
    pub brief: text_editor::Content,
    pub suggesting: bool,
    /// Why the suggested character fits.
    pub why: String,
    pub name: String,
    pub gender: crate::crew::Gender,
    pub preset: String,
    pub traits: crate::crew::Traits,
    pub model: String,
    /// None: the default from Settings.
    pub mode: Option<Mode>,
    /// Account id, "auto", or "" for the default from Settings.
    pub account: String,
    /// Avatar look (bumped by New look).
    pub look: u32,
    pub error: Option<String>,
    pub busy: bool,
}

/// How far back the Done column goes, so a long history stays readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DoneRange {
    #[default]
    All,
    Today,
    Week,
    Month,
}

impl DoneRange {
    pub const ALL: [DoneRange; 4] = [DoneRange::All, DoneRange::Today, DoneRange::Week, DoneRange::Month];

    /// Whether a job finished at `t` is shown.
    pub fn keeps(self, t: Option<chrono::DateTime<chrono::Utc>>) -> bool {
        let Some(t) = t else { return self == DoneRange::All };
        let now = chrono::Utc::now();
        match self {
            DoneRange::All => true,
            DoneRange::Today => t.with_timezone(&chrono::Local).date_naive() == now.with_timezone(&chrono::Local).date_naive(),
            DoneRange::Week => now - t <= chrono::Duration::days(7),
            DoneRange::Month => now - t <= chrono::Duration::days(30),
        }
    }
}

impl std::fmt::Display for DoneRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            DoneRange::All => "All",
            DoneRange::Today => "Today",
            DoneRange::Week => "Last 7 days",
            DoneRange::Month => "Last 30 days",
        })
    }
}

/// An entry in a pick list: a value and how it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice(pub String, pub String);

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// The Knowledge page: folders every agent can search, and a search to try.
#[derive(Default)]
pub struct KnowledgeForm {
    pub add: String,
    pub query: String,
    /// Workspace whose folder is searched too; None: knowledge folders only.
    pub scope: Option<String>,
    pub hits: Option<Vec<crate::rag::Hit>>,
    pub indexes: Option<Vec<crate::rag::Status>>,
    pub searching: bool,
    pub error: Option<String>,
}

pub struct Toast {
    pub ws: Option<String>,
    pub title: String,
    pub body: String,
    pub until: Instant,
    /// An agent waits for the user: stays until answered or opened.
    pub sticky: bool,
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
    /// Account id, "auto", or "" for the default from Settings.
    pub account: String,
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

#[derive(Debug, Clone)]
pub enum SettingsField {
    /// "stable" or "beta".
    UpdateChannel(&'static str),
    Account(String),
    ReviewAccount(String),
    ChromeInChats(bool),
    BackgroundBrowser(bool),
    SlackWithTeams(bool),
    BackupFolder(String),
    TeamsExtensionDir(String),
    InboxRemoteControl(bool),
    ServeWeb(bool),
    ItemsInBrowser(bool),
    ServeBind(String),
    BackupHours(String),
    Model(String),
    Effort(String),
    WorkerModel(String),
    WorkerEffort(String),
    ReviewEffort(String),
    NavHistory(u8),
    ReviewModel(String),
    ReviewRunner(String),
    JenkinsJob(String),
    JenkinsUser(String),
    JenkinsParams(String),
    JenkinsRunLog(String),
    JenkinsModel(String),
    JenkinsEffort(String),
    IdleStop(u32),
    CompactAt(u64),
    CompactOnSwitch(bool),
    KeepFree(bool),
    AutoSwitch(bool),
    AccountsInOrder(bool),
    /// Antigravity's conversations in memory (agy_store.rs).
    AgyInMemory(bool),
    /// Where an account's chats go when it runs out ("": they wait).
    Fallback(String, String),
    JiraProject(String),
    JiraSite(String),
    JiraUser(String),
    JiraForJobs(bool),
    ReviewLog(bool),
    ReviewLogTime(String),
    ReviewLogLabels(String),
    ReviewThreadMinutes(String),
    SlackMinutes(String),
    ReviewInbox(bool),
    ReviewInboxMinutes(String),
    AutoReadonly(bool),
    RemoteControl(bool),
    Rag(bool),
    ProjectBrief(bool),
    CrewLimit(u8),
    JobWorktrees(bool),
    /// awak's budget for a day, as typed.
    DayBudget(String),
    BudgetResume(bool),
    ForecastWarn(String),
}

pub enum Update {
    None,
    /// A check started from the button.
    Checking,
    /// The button's check found nothing newer.
    UpToDate,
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
    /// Completions for the `/command` or `@path` at the composer's cursor
    /// (complete.rs), the highlighted one, and the token's byte range.
    pub sugg: Vec<String>,
    pub sugg_sel: usize,
    sugg_tok: (usize, usize),
    /// Which box the suggestions are for.
    pub sugg_for: SuggFor,
    pub quick: String,
    pub menu: bool,
    pub rename: String,
    /// The Outputs panel is open (right of the chat).
    pub outputs_open: bool,
    /// The chat's Your prompts panel is open, and what it is filtered by.
    pub prompts_open: bool,
    /// The Routine panel: the chat's scheduled checks and watches.
    pub routine_open: bool,
    pub prompts_filter: String,
    /// The open chat's prompts, yours only (text, seq), from their own file
    /// (App::prompts): a chat view loads only its last events.
    pub prompts: Vec<(String, u64)>,
    /// Chat-view terminal workspaces shown as their terminal for now.
    pub show_terminal: std::collections::HashSet<String>,
    /// The header's title is being edited (into `rename`).
    pub title_edit: bool,
    pub model: String,
    pub confirm_delete: bool,
    /// "New conversation" waits for a yes.
    pub confirm_clear: bool,
    pub terms: HashMap<String, TermView>,
    next_term: u64,
    pub new: NewForm,
    pub sched: SchedForm,
    pub toasts: Vec<Toast>,
    pub focused: bool,
    pub home: String,
    pub usage: Option<crate::app::Usage>,
    /// Plan usage per account id.
    pub usages: HashMap<String, crate::app::Usage>,
    /// Sign-in state per account; None while it is being checked.
    pub account_status: HashMap<String, Option<ops::AccountStatus>>,
    /// Codex sign-ins waiting for the user: the link and the code, by account.
    pub codex_login: HashMap<String, crate::codex::Login>,
    pub knowledge: KnowledgeForm,
    /// The Usage page's numbers (savings::report), read when it opens.
    pub usage_report: Option<serde_json::Value>,
    /// Accounts whose full bars are open under the sidebar.
    pub plan_open: std::collections::HashSet<String>,
    /// The Usage page's dates: preset, and a custom range's ends.
    pub usage_preset: &'static str,
    pub usage_from: String,
    pub usage_to: String,
    /// The Settings page's tab (general, accounts, speed, chat, jira, backup, plugins).
    pub settings_tab: &'static str,
    /// Reasons typed for denying permission requests, by request id.
    pub deny_reason: HashMap<String, String>,
    /// Keep the chat log scrolled to the newest message.
    pub follow: bool,
    /// Search in the chat: what is looked for (None: closed), and which
    /// match is shown (an index in its matches).
    pub search: Option<String>,
    pub search_hit: usize,
    /// Settings → Backup: a backup being made; the file to restore.
    pub backing_up: bool,
    pub restore_path: String,
    /// Restoring waits for a yes.
    pub restore_confirm: bool,
    pub update: Update,
    /// The Settings page's form (saved with Save).
    pub settings: crate::app::Settings,
    pub settings_error: Option<String>,
    /// Accounts whose model is typed, not picked.
    pub model_typing: HashSet<String>,
    /// Settings as the page opened (or last saved): changes are what differs.
    pub settings_base: crate::app::Settings,
    /// Where the user went with Settings changed but not saved: the page
    /// stays and asks to save or discard first.
    pub leaving: Option<(Page, Option<String>)>,
    pub crews: Vec<crate::crew::Crew>,
    pub jobs: Vec<crate::crew::Job>,
    /// Crew member whose page is open.
    pub crew_sel: Option<String>,
    pub crew_tab: CrewTab,
    pub hire: HireForm,
    pub job_title: String,
    pub job_prompt: text_editor::Content,
    /// The new job's dialog (instructions in a large box) is open.
    pub job_dialog: bool,
    /// Account for the next job added (None: the crew member's).
    pub job_account: Option<String>,
    /// The new job's own effort (empty: the setting).
    pub job_effort: String,
    /// New jobs start pinned to the sidebar (the last choice).
    pub job_pin: bool,
    /// The next job's budget, as typed (empty: the crew member's per job).
    pub job_budget: String,
    /// A crew member's budgets being edited: per job and per day, as typed.
    pub crew_budget: Option<(String, String)>,
    /// Settings → Speed and tokens: the day budget as typed, while edited
    /// (None: as saved).
    pub day_budget_text: Option<String>,
    /// The next job finds or creates its Jira ticket, in this project
    /// (from Settings until changed).
    pub job_jira: bool,
    pub job_jira_project: String,
    /// The next job's own worktree, when chosen (None: the crew member's).
    pub job_worktree: Option<bool>,
    /// A job whose "Remove worktree" is being confirmed, and the step.
    pub tree_confirm: Option<(String, u8)>,
    /// A running job whose "Stop and remove" is being confirmed.
    pub stop_confirm: Option<String>,
    /// Unsent text per chat, swapped in when another chat is shown.
    drafts: HashMap<String, String>,
    draft_for: Option<String>,
    /// Send-back feedback being typed, per job.
    pub feedback: HashMap<String, String>,
    /// Memory shown on the Memory tab: (crew id, text).
    pub memory: Option<(String, String)>,
    pub confirm_fire: bool,
    /// Where a leaving crew member's unfinished jobs go.
    pub handover: Option<String>,
    pub team_filter: Option<String>,
    pub show_archived: bool,
    /// Archived workspaces folded open in the sidebar.
    /// Code reviews (Reviews section), the PR link being typed, older ones shown.
    pub reviews: Vec<crate::review::Review>,
    pub replies: Vec<crate::replies::Reply>,
    pub skill_drafts: Vec<crate::skills::Draft>,
    /// The release notes after an update, unfolded.
    pub whats_new_open: bool,
    /// The Skills page: what is on disk (read when it opens), the texts
    /// shown, and the skill waiting for a second click to be deleted.
    pub skills: Vec<crate::skills::Skill>,
    /// The side panel's widths (dragged by its edge, kept): Outputs and the
    /// other lists, and a pull request.
    pub panel_w: f32,
    /// "Running now" opened or folded by hand; None: by how many run.
    pub run_open: Option<bool>,
    pub pr_w: f32,
    /// A drag of the panel's edge: (pointer x when it started, width then).
    panel_drag: Option<(Option<f32>, f32)>,
    win_w: f32,
    /// The window's size, for the next start.
    win_size: iced::Size,
    /// A switch to another agent waiting for the user's OK: (chat, account).
    pub agent_switch: Option<(String, String)>,
    /// Pull requests, issues and tickets open beside the chat (their
    /// links), and the one shown (None: Outputs).
    pub item_tabs: Vec<String>,
    /// The places before (newest last) and after, for back and forward.
    pub nav_back: Vec<Place>,
    pub nav_fwd: Vec<Place>,
    nav_depth: u32,
    /// The file picked in each pull request's list (by its key).
    pub pr_file: HashMap<String, String>,
    /// The other chats' side panels, as each was left.
    panels: HashMap<String, SidePanel>,
    pub item_tab: Option<String>,
    /// Each pull request's, issue's and ticket's details, by link.
    pub pr_info: HashMap<String, Result<crate::prs::Pr, String>>,
    pub issue_info: HashMap<String, Result<crate::items::Issue, String>>,
    pub ticket_info: HashMap<String, Result<crate::jira::Ticket, crate::jira::Fail>>,
    pub jenkins_info: HashMap<String, Result<crate::jenkins_page::Page, crate::jenkins_page::Miss>>,
    /// Why the last reading failed, where an older one is shown.
    pub jenkins_stale: HashMap<String, String>,
    /// Runs whose log is shown longer.
    pub jenkins_more: std::collections::HashSet<String>,
    /// The run asked about: stop it?
    pub jenkins_stop: Option<String>,
    /// Each run's newest reading: an older one's poll ends.
    jenkins_turn: HashMap<String, u64>,
    /// Issues and tickets with all their comments shown (by link).
    pub all_comments: std::collections::HashSet<String>,
    /// Settings → Jira: the JIRA_* variables found (None: not read yet);
    /// what Test said.
    pub jira_env: Option<crate::jira::EnvStatus>,
    pub jenkins_test: Option<Result<String, String>>,
    pub jira_test: Option<Result<String, String>>,
    /// The link under the pointer in a reply (for its right-click menu).
    pub hover_url: Option<String>,
    /// Each PR's files, by `repo#number@head`: read once per head commit.
    pub pr_files: HashMap<String, Result<Vec<crate::prs::FileDiff>, String>>,
    /// Files folded by the user, or unfolded when large (folded by default).
    pub pr_toggled: std::collections::HashSet<String>,
    pub pr_full: std::collections::HashSet<String>,
    pub skill_open: Vec<String>,
    pub skill_delete: Option<std::path::PathBuf>,
    /// Knowledge → Playbooks.
    pub pb: playbook_view::PbState,
    /// Answers typed instead of a job request's job, by reply id.
    pub reply_alts: HashMap<String, String>,
    /// Everything agents posted in Slack and Teams (Replies → Posted).
    pub posts: Vec<crate::posts::Post>,
    /// Replies → Posted: "", "slack" or "teams".
    pub posts_filter: String,
    pub show_discarded: bool,
    /// Watched pages (awak looks at them without AI).
    pub watches: Vec<crate::pagewatch::PageWatch>,
    /// What the background browser is doing (or last did), and when.
    pub browser_step: String,
    pub browser_step_at: Instant,
    /// Replies being edited before sending: id → text.
    pub reply_edits: HashMap<String, String>,
    /// The text boxes of replies waiting for approval: id → its editor.
    pub reply_boxes: HashMap<String, text_editor::Content>,
    pub reply_target: HashMap<String, String>,
    /// Slack and Teams signed in in the background browser, as last tested
    /// (Test): name → (signed in, what was wrong, when).
    pub connections: HashMap<String, (bool, String, chrono::DateTime<chrono::Utc>)>,
    pub testing_connections: bool,
    /// Job requests: the crew member picked for each (reply id → crew name).
    pub reply_crew: HashMap<String, String>,
    pub review_box: Option<String>,
    /// Where the new review's result is posted too (Slack, Teams link).
    pub review_reply: String,
    pub show_old_reviews: bool,
    /// The reviews (by link) shown in full in the sidebar.
    pub review_open: std::collections::HashSet<String>,
    pub reviews_all: bool,
    /// When the last update check ran (another runs when the window comes
    /// back after 30 minutes).
    last_check: Instant,
    /// After an update: restart by itself once no chat is busy.
    restart_when_idle: bool,
    /// A link pressed in a reply; opened on release unless a drag follows.
    pending_link: Option<String>,
    /// The reply whose link the pointer is over (hand pointer).
    pub hover_link: Option<usize>,
    /// Text typed to running sub-agents, by Agent call id.
    pub sub_msgs: HashMap<String, String>,
    /// The Done column's search (all dates while set).
    pub done_query: String,
    /// "Trust this workspace?" is showing.
    pub confirm_trust: bool,
    /// Plugins, as plugins.rs reports them; the plugin page open; settings
    /// typed but not saved, by (plugin, key).
    pub plugins: Vec<crate::plugins::View>,
    pub plugin_page: Option<plugin_view::OpenPage>,
    pub plugin_settings: HashMap<(String, String), String>,
    /// Settings → Plugins: a folder to install from, and how.
    pub plugin_install: String,
    pub plugin_link: bool,
    /// The plugin whose removal is being confirmed.
    pub plugin_remove: Option<String>,
    /// Settings → Plugins → Add from git, and refs typed for git plugins.
    pub git: plugin_view::GitForm,
    /// Latest bit of each running sub-agent's session, by workspace id.
    pub snippets: HashMap<String, String>,
    /// The last few steps of each running sub-agent (newest last).
    pub steps: HashMap<String, Vec<String>>,
    /// Advances every second while jobs run (spinners, elapsed time).
    pub frame: u64,
    pub done_range: DoneRange,
    /// The crew member's folder being edited, if the field is open.
    pub crew_folder: Option<String>,
    /// The job whose right-click menu is open in the sidebar.
    pub job_menu: Option<String>,
    /// The pointer over the sidebar, and where the open menu sits.
    pub pointer: iced::Point,
    pub menu_at: iced::Point,
    /// The character change being written (crew page).
    pub char_edit: Option<CharEdit>,
}

/// Tells macOS which app sends awak's notifications, before the first one.
/// Without it, mac-notification-sys asks AppleScript for the id of an app
/// named "use_default", and macOS shows a "Where is use_default?" picker.
/// awak.app (from `awak install`) when it is there, so notifications carry
/// awak's icon; otherwise Finder, the library's own fallback.
#[cfg(target_os = "macos")]
fn notify_as_awak() {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let installed = [home.join("Applications/awak.app"), "/Applications/awak.app".into()].iter().any(|p| p.exists());
    let _ = notify_rust::set_application(if installed { "dev.awak.app" } else { "com.apple.Finder" });
}

#[cfg(not(target_os = "macos"))]
fn notify_as_awak() {}

/// Remembers the selected workspace and last folder between runs.
fn ui_state_path(app: &Shared) -> std::path::PathBuf {
    app.data.join("ui.json")
}

impl Gui {
    pub fn new(app: Shared) -> (Self, Task<Msg>) {
        let usages = app.usages.lock().unwrap().clone();
        crate::icon::set_dock_icon();
        notify_as_awak();
        let win_size = window_size(&app);
        let ui: serde_json::Value = std::fs::read_to_string(ui_state_path(&app))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let last_cwd = ui["last_cwd"].as_str().unwrap_or("~").to_string();
        let schedules = app.schedules.lock().unwrap().clone();
        let usage = app.usage.lock().unwrap().clone();
        let crews = app.crews.lock().unwrap().clone();
        let jobs = app.jobs.lock().unwrap().clone();
        let mut g = Gui {
            workspaces: app.list(),
            schedules,
            theme: view::theme(),
            selected: None,
            page: Page::Workspace,
            logs: HashMap::new(),
            composer: text_editor::Content::new(),
            sugg: vec![],
            sugg_sel: 0,
            sugg_tok: (0, 0),
            sugg_for: SuggFor::Composer,
            quick: String::new(),
            menu: false,
            rename: String::new(),
            outputs_open: false,
            prompts_open: false,
            routine_open: false,
            prompts_filter: String::new(),
            prompts: vec![],
            show_terminal: Default::default(),
            title_edit: false,
            model: String::new(),
            confirm_delete: false,
            confirm_clear: false,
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
                account: String::new(),
            },
            sched: SchedForm::blank(None),
            toasts: vec![],
            focused: true,
            home: std::env::var("HOME").unwrap_or_default(),
            usage,
            usages,
            account_status: HashMap::new(),
            codex_login: HashMap::new(),
            knowledge: KnowledgeForm::default(),
            usage_report: None,
            plan_open: Default::default(),
            usage_preset: "all",
            usage_from: String::new(),
            usage_to: String::new(),
            settings_tab: "general",
            deny_reason: HashMap::new(),
            follow: true,
            search: None,
            search_hit: 0,
            backing_up: false,
            restore_path: String::new(),
            restore_confirm: false,
            update: Update::None,
            settings: app.settings(),
            settings_error: None,
            model_typing: HashSet::new(),
            settings_base: app.settings(),
            leaving: None,
            crews,
            jobs,
            crew_sel: None,
            crew_tab: CrewTab::Chat,
            hire: HireForm {
                brief: text_editor::Content::new(),
                suggesting: false,
                why: String::new(),
                name: String::new(),
                gender: crate::crew::Gender::Female,
                preset: "Balanced".into(),
                traits: crate::crew::Traits::default(),
                model: String::new(),
                mode: None,
                account: String::new(),
                look: 0,
                error: None,
                busy: false,
            },
            job_title: String::new(),
            job_prompt: text_editor::Content::new(),
            job_dialog: false,
            job_account: None,
            job_effort: String::new(),
            drafts: ui["drafts"].as_object().map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default(),
            draft_for: None,
            feedback: HashMap::new(),
            memory: None,
            confirm_fire: false,
            handover: None,
            team_filter: None,
            show_archived: false,
            reviews: crate::review::load(&app),
            replies: crate::replies::load(&app),
            skill_drafts: crate::skills::drafts(&app),
            whats_new_open: false,
            skills: vec![],
            run_open: None,
            panel_w: ui["panel_w"].as_f64().map(|v| v as f32).unwrap_or(320.0),
            pr_w: ui["pr_w"].as_f64().map(|v| v as f32).unwrap_or(600.0),
            panel_drag: None,
            win_w: win_size.width,
            win_size,
            agent_switch: None,
            item_tabs: vec![],
            nav_back: vec![],
            nav_fwd: vec![],
            nav_depth: 0,
            pr_file: HashMap::new(),
            panels: HashMap::new(),
            item_tab: None,
            pr_info: HashMap::new(),
            issue_info: HashMap::new(),
            ticket_info: HashMap::new(),
            jenkins_info: HashMap::new(),
            jenkins_stale: HashMap::new(),
            jenkins_more: Default::default(),
            jenkins_stop: None,
            jenkins_turn: HashMap::new(),
            all_comments: Default::default(),
            jira_env: crate::jira::env_cached().map(|e| e.1),
            jenkins_test: None,
            jira_test: None,
            hover_url: None,
            pr_files: HashMap::new(),
            pr_toggled: Default::default(),
            pr_full: Default::default(),
            skill_open: vec![],
            skill_delete: None,
            pb: playbook_view::PbState { drafts: crate::learn::drafts(&app), runs: crate::playbooks::runs(&app), ..Default::default() },
            reply_alts: HashMap::new(),
            reply_target: HashMap::new(),
            posts: crate::posts::load(&app),
            posts_filter: String::new(),
            show_discarded: false,
            watches: crate::pagewatch::load(&app),
            browser_step: String::new(),
            browser_step_at: Instant::now(),
            reply_edits: HashMap::new(),
            reply_boxes: HashMap::new(),
            connections: HashMap::new(),
            testing_connections: false,
            reply_crew: HashMap::new(),
            review_box: None,
            review_reply: String::new(),
            show_old_reviews: false,
            review_open: Default::default(),
            reviews_all: false,
            last_check: Instant::now(),
            restart_when_idle: true,
            pending_link: None,
            hover_link: None,
            sub_msgs: HashMap::new(),
            done_query: String::new(),
            confirm_trust: false,
            plugins: crate::plugins::views(&app),
            plugin_page: None,
            plugin_settings: HashMap::new(),
            plugin_install: String::new(),
            plugin_link: false,
            plugin_remove: None,
            git: plugin_view::GitForm::default(),
            snippets: HashMap::new(),
            steps: HashMap::new(),
            frame: 0,
            done_range: DoneRange::All,
            job_pin: false,
            job_budget: String::new(),
            crew_budget: None,
            day_budget_text: None,
            job_jira: app.settings().jira_for_jobs,
            job_jira_project: app.settings().jira_project,
            job_worktree: None,
            tree_confirm: None,
            stop_confirm: None,
            pointer: iced::Point::ORIGIN,
            menu_at: iced::Point::ORIGIN,
            job_menu: None,
            char_edit: None,
            crew_folder: None,
            app,
        };
        g.browse(&last_cwd);
        g.load_snippets();
        g.sync_reply_boxes();
        let task = match ui["selected"].as_str().filter(|id| g.workspaces.iter().any(|w| w.id == *id)) {
            Some(id) => g.select(id.to_string()),
            None => Task::none(),
        };
        // The JIRA_* variables: maybe from the login shell, so off this thread.
        let jira = Task::perform(async { tokio::task::spawn_blocking(crate::jira::env).await.map(|e| e.1).unwrap_or_default() }, Msg::JiraEnv);
        (g, Task::batch([task, Task::done(Msg::CheckUpdate), jira]))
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

    /// Checks the sign-in state of every saved account.
    fn check_accounts(&mut self) -> Task<Msg> {
        Task::batch(self.app.accounts().into_iter().map(|a| Task::done(Msg::AccountCheck(a.id))))
    }

    /// Account choices for pick lists. With `inherit`, a first entry keeps
    /// the default from Settings.
    pub fn account_choices(&self, inherit: bool) -> Vec<Choice> {
        self.account_choices_of(None, inherit)
    }

    /// The account choices, all or one agent's: with "Auto" (Claude's
    /// accounts, or the chat's agent's) and how much of its plan each used.
    pub fn account_choices_of(&self, agent: Option<crate::agent::Agent>, inherit: bool) -> Vec<Choice> {
        let mut v = vec![];
        if inherit {
            v.push(Choice(String::new(), "From Settings".into()));
        }
        v.push(Choice(crate::app::AUTO_ACCOUNT.into(), if self.app.settings().accounts_in_order { "Auto: the first in your order".into() } else { "Auto: the most plan left".into() }));
        // Claude's accounts, then Codex's, then Antigravity's.
        let mut all: Vec<crate::app::Account> = self.app.accounts().into_iter().filter(|a| agent.is_none_or(|g| a.agent == g)).collect();
        all.sort_by_key(|a| a.agent as u8);
        for a in all {
            // As the sidebar shows it: a window past its reset is empty again.
            let cap = self.app.cap(&a.id);
            let cap = if cap < 1.0 { format!(" (cap {:.0}%)", cap * 100.0) } else { String::new() };
            let (short, long) = self.app.used(&a.id);
            let used = match self.usages.get(&a.id) {
                Some(u) if u.five_hour.is_some() => format!(" · {:.0}% of {}{cap}", short * 100.0, u.short_tag()),
                Some(u) if u.seven_day.is_some() => format!(" · {:.0}% of {}", long * 100.0, u.long_tag()),
                _ => String::new(),
            };
            // Each marked with its agent: "Claude · Work", "Codex · Team".
            v.push(Choice(a.id, format!("{} · {}{used}", a.agent, a.name)));
        }
        v
    }

    pub fn account_name(&self, id: Option<&str>) -> String {
        let id = id.unwrap_or(crate::app::DEFAULT_ACCOUNT);
        self.app.accounts().into_iter().find(|a| a.id == id).map(|a| a.name).unwrap_or_else(|| id.to_string())
    }

    /// A chat's log from its events. In a stopped chat nothing runs, even
    /// when no event ever said it ended (awak quit under it, before the
    /// cut-off note said so).
    fn log_of(&self, id: &str, evs: &[serde_json::Value]) -> ChatLog {
        let mut log = ChatLog::from_events_on(evs, self.settings_jira_site());
        if self.app.get(id).is_some_and(|w| w.kind == Kind::Chat && w.status == Status::Stopped) {
            log.stop_running();
        }
        log
    }

    fn save_ui(&self) {
        let mut drafts = self.drafts.clone();
        if let Some(id) = &self.draft_for {
            let t = self.composer.text();
            if t.trim().is_empty() {
                drafts.remove(id);
            } else {
                drafts.insert(id.clone(), t);
            }
        }
        let v = json!({"selected": self.selected, "last_cwd": self.new.parent.clone().unwrap_or_default(), "drafts": drafts, "panel_w": self.panel_w, "pr_w": self.pr_w, "win": {"w": self.win_size.width, "h": self.win_size.height}});
        let _ = std::fs::write(ui_state_path(&self.app), v.to_string());
    }

    /// Opens the New workspace / Quick prompt form with the defaults from
    /// Settings.
    fn open_form(&mut self, quick: bool) {
        let s = self.app.settings();
        let (folder, mode) = if quick { (s.quick_folder, s.quick_permission_mode) } else { (s.folder, s.permission_mode) };
        self.page = Page::New;
        self.new.quick = quick;
        self.new.account = String::new();
        self.new.error = None;
        // Empty: its account's (the box says which).
        self.new.model = String::new();
        self.new.mode = mode_of(&mode);
        self.new.kind = s.kind;
        if !folder.is_empty() {
            self.browse(&folder);
        }
    }

    /// The open chat's agent, by name.
    fn agent_name(&self) -> &'static str {
        self.current().map(|w| self.app.agent(w).name()).unwrap_or("Claude")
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

    /// The Usage page's dates (local days, both ends included); None: all time.
    /// A custom end that is not a date yet ("2026-12-") leaves that end open.
    fn usage_dates(&self) -> Option<(String, String)> {
        let today = chrono::Local::now().date_naive();
        let back = |n: u64| (today - chrono::Days::new(n)).to_string();
        let day = |s: &str| chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok().map(|d| d.to_string());
        match self.usage_preset {
            "today" => Some((back(0), back(0))),
            "7" => Some((back(6), back(0))),
            "30" => Some((back(29), back(0))),
            "month" => Some((chrono::Datelike::with_day(&today, 1).unwrap_or(today).to_string(), back(0))),
            "custom" => Some((day(&self.usage_from).unwrap_or_else(|| "0000-01-01".into()), day(&self.usage_to).unwrap_or_else(|| "9999-12-31".into()))),
            _ => None,
        }
    }

    fn select(&mut self, id: String) -> Task<Msg> {
        // Opened: its waiting toast has done its job.
        self.toasts.retain(|t| !(t.sticky && t.ws.as_deref() == Some(id.as_str())));
        if self.selected.as_deref() != Some(id.as_str()) {
            // Another chat: its own side panel (open or not, its tabs), as
            // it was left; this one's is kept for when it is back.
            let mine = SidePanel {
                outputs: self.outputs_open,
                prompts: self.prompts_open,
                routine: self.routine_open,
                tabs: std::mem::take(&mut self.item_tabs),
                tab: self.item_tab.take(),
            };
            if let Some(old) = self.selected.clone() {
                self.panels.insert(old, mine);
            }
            let theirs = self.panels.remove(&id).unwrap_or_default();
            self.outputs_open = theirs.outputs;
            self.prompts_open = theirs.prompts;
            self.routine_open = theirs.routine;
            self.item_tabs = theirs.tabs;
            self.item_tab = theirs.tab;
        }
        self.page = Page::Workspace;
        self.title_edit = false;
        self.crew_sel = None;
        self.menu = false;
        self.confirm_delete = false;
        self.confirm_clear = false;
        self.confirm_trust = false;
        self.selected = Some(id.clone());
        self.save_ui();
        ops::seen(&self.app, &id);
        let Some(w) = self.app.get(&id) else { return Task::none() };
        // A job's chat renames its job (the title its page shows).
        self.rename = w.job.as_ref().and_then(|j| self.jobs.iter().find(|x| &x.id == j)).map(|j| j.title.clone()).unwrap_or_else(|| w.name.clone());
        self.model = w.model.clone().unwrap_or_default();
        self.sched.ws = Some(WsChoice { id: w.id.clone(), name: w.name.clone() });
        match w.kind {
            // Opened: at its end, with the message box focused to type at once.
            Kind::Chat => {
                let log = self.log_of(&id, &self.app.events(&id, 600));
                self.prompts = self.app.prompts(&id);
                self.logs.insert(id, log);
                self.follow = true;
                Task::batch([iced::widget::operation::snap_to_end(view::LOG_ID), iced::widget::operation::focus(view::COMPOSER_ID)])
            }
            Kind::Terminal => {
                // Remote Control with the chat view: its log too.
                if w.chat_view {
                    self.logs.insert(id.clone(), self.log_of(&id, &self.app.events(&id, 600)));
                    self.prompts = self.app.prompts(&id);
                    self.follow = true;
                    // Its terminal widget only while the terminal is shown:
                    // the chat needs none (awak types through the terminal host and reads
                    // Claude's file), and a hidden one only costs.
                    if !self.show_terminal.contains(&id) {
                        return Task::batch([iced::widget::operation::snap_to_end(view::LOG_ID), iced::widget::operation::focus(view::COMPOSER_ID)]);
                    }
                }
                self.attach(&w)
            }
        }
    }

    /// Opens a terminal widget on the workspace's terminal (`awak pty attach`).
    fn attach(&mut self, w: &Workspace) -> Task<Msg> {
        if let Some(t) = self.terms.get(&w.id) {
            return iced_term::TerminalView::focus(t.term.widget_id().clone());
        }
        if !term::alive(&w.id)
            && let Err(e) = term::start(&self.app, w) {
                return Task::done(Msg::Toast(format!("Could not start Claude: {e}")));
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

    /// A notification: a toast in the window and, when the user is not
    /// looking, one from the system. `urgent` (an agent waits for a
    /// permission or an answer): the system one even while the window has
    /// focus but shows something else, with a sound, the toast until it is
    /// answered, and the dock icon or taskbar entry asking for attention.
    fn notify(&mut self, id: Option<String>, title: String, body: String, urgent: bool) -> Task<Msg> {
        let on_ws = self.chat_shown();
        let looking = self.focused && on_ws && id.is_some() && id == self.selected;
        if looking {
            return Task::none();
        }
        if urgent {
            self.toasts.retain(|t| !(t.sticky && t.ws == id));
        }
        // Said again while it shows: once is enough.
        let short = crate::app::shorten(&body, 180);
        self.toasts.retain(|t| !(t.ws == id && t.title == title && t.body == short));
        self.toasts.push(Toast {
            ws: id,
            title: title.clone(),
            body: short,
            until: Instant::now() + Duration::from_secs(7),
            sticky: urgent,
        });
        if !self.focused || urgent {
            std::thread::spawn(move || {
                let mut n = notify_rust::Notification::new();
                n.appname("awak").summary(&title).body(&body);
                if urgent {
                    #[cfg(target_os = "macos")]
                    n.sound_name("default");
                    #[cfg(all(unix, not(target_os = "macos")))]
                    n.sound_name("message-new-instant").urgency(notify_rust::Urgency::Critical);
                }
                let _ = n.show();
            });
        }
        if urgent && !self.focused {
            return iced::window::latest().then(|w| match w {
                Some(w) => iced::window::request_user_attention(w, Some(iced::window::UserAttention::Critical)),
                None => Task::none(),
            });
        }
        Task::none()
    }

    /// The Usage page's report, with the budgets and forecasts.
    fn full_usage_report(&self) -> serde_json::Value {
        let mut r = crate::savings::report_in(&self.app, self.usage_dates());
        r["budgets"] = crate::budget::report(&self.app);
        r["forecasts"] = crate::budget::forecasts(&self.app);
        r
    }

    fn on_bus(&mut self, out: Out) -> Task<Msg> {
        match out {
            Out::Plugins { list } => {
                self.plugins = list;
                return Task::none();
            }
            Out::PluginPage { plugin, page } => {
                if self.page == Page::Plugin && self.plugin_page.as_ref().is_some_and(|o| o.plugin == plugin && o.page == page) {
                    return self.load_plugin_page();
                }
                return Task::none();
            }
            Out::Ws { ws } => {
                // Answered (or gone back to work): its waiting toast goes.
                if ws.status != Status::Waiting {
                    self.toasts.retain(|t| !(t.sticky && t.ws.as_deref() == Some(ws.id.as_str())));
                }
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
                if ev["type"] == "awak_user" && ev["from"].is_null() && self.selected.as_deref() == Some(id.as_str()) {
                    self.prompts.push((ev["text"].as_str().unwrap_or("").to_string(), ev["seq"].as_u64().unwrap_or(0)));
                }
                if self.workspaces.iter().any(|w| w.id == id && w.job.is_some())
                    && let Some(s) = log::snippet(&ev) {
                        let steps = self.steps.entry(id.clone()).or_default();
                        if steps.last() != Some(&s) {
                            steps.push(s.clone());
                            let n = steps.len();
                            if n > 3 {
                                steps.drain(..n - 3);
                            }
                        }
                        self.snippets.insert(id.clone(), s);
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
            Out::Notify { id, title, body, urgent } => return self.notify(id, title, body, urgent),
            Out::Scheds { list } => self.schedules = list,
            Out::Reviews { list } => self.reviews = list,
            Out::Replies { list } => {
                self.replies = list;
                self.sync_reply_boxes();
            }
            Out::Posts { list } => self.posts = list,
            Out::Watches { list } => self.watches = list,
            Out::Skills { drafts } => self.skill_drafts = drafts,
            Out::Playbooks { runs, drafts, suggestions } => {
                self.pb.runs = runs;
                self.pb.drafts = drafts;
                self.pb.suggestions = suggestions;
            }
            Out::BrowserStep { text } => {
                self.browser_step = text;
                self.browser_step_at = Instant::now();
            }
            Out::Reload { id } => {
                if self.logs.contains_key(&id) {
                    self.logs.insert(id.clone(), self.log_of(&id, &self.app.events(&id, 600)));
                }
            }
            Out::Usage { usage } => self.usage = Some(usage),
            // The window works them out itself, as it draws (budget.rs).
            Out::Forecasts { .. } => {}
            Out::AccountUsage { account, usage } => {
                self.usages.insert(account, usage);
            }
            Out::Crews { crews, jobs } => {
                self.crews = crews;
                self.jobs = jobs;
                self.load_snippets();
                if self.crew_sel.as_ref().is_some_and(|id| !self.crews.iter().any(|c| &c.id == id)) {
                    self.crew_sel = None;
                    if self.page == Page::Crew {
                        self.page = Page::Workspace;
                        self.selected = None;
                    }
                }
            }
            Out::Done { .. } => {}
        }
        Task::none()
    }

    /// The Jira site from the environment (JIRA_URL), else Settings', if any.
    fn settings_jira_site(&self) -> Option<String> {
        let url = self.jira_env.as_ref().map(|e| e.url.clone()).unwrap_or_default();
        Some(if url.is_empty() { crate::jira::norm_site(&self.app.settings().jira_site) } else { url }).filter(|s| !s.is_empty())
    }

    fn current_log(&self) -> Option<&ChatLog> {
        self.logs.get(self.selected.as_ref()?)
    }

    fn current_log_mut(&mut self) -> Option<&mut ChatLog> {
        let id = self.selected.clone()?;
        self.logs.get_mut(&id)
    }

    /// Scrolls the chat log to the newest message if the user is following it.
    fn follow_log(&self) -> Task<Msg> {
        let chat_open = self.chat_shown();
        if self.follow && chat_open {
            iced::widget::operation::snap_to_end(view::LOG_ID)
        } else {
            Task::none()
        }
    }

    /// Looks for a `/command` or `@path` at the cursor of a box (the
    /// composer, or a new job's title or instructions) and lists what it
    /// completes to, from the chat's folder or the crew member's.
    fn refresh_sugg(&mut self, at: SuggFor) {
        self.sugg.clear();
        self.sugg_for = at;
        let cwd = match at {
            SuggFor::Composer => self.selected.as_ref().and_then(|id| self.app.get(id)).map(|w| w.cwd),
            _ => self.crew_sel.as_ref().and_then(|id| crate::crew::get(&self.app, id)).map(|c| c.cwd),
        };
        let Some(cwd) = cwd else { return };
        let (text, off) = match at {
            SuggFor::JobTitle => (self.job_title.clone(), self.job_title.len()),
            _ => {
                let content = if at == SuggFor::Composer { &self.composer } else { &self.job_prompt };
                let c = content.cursor();
                if c.selection.is_some() {
                    return;
                }
                let text = content.text();
                let off = text.split('\n').take(c.position.line).map(|l| l.len() + 1).sum::<usize>() + c.position.column;
                (text, off)
            }
        };
        let Some((start, tok)) = crate::complete::token_at(&text, off) else { return };
        let items = crate::complete::suggest(&self.app, &cwd, tok);
        if items.len() == 1 && items[0] == tok {
            return;
        }
        self.sugg = items;
        self.sugg_sel = 0;
        self.sugg_tok = (start, off.min(text.len()));
    }

    /// Replaces the token being typed with suggestion `i`, in the box the
    /// suggestions are for.
    fn pick_sugg(&mut self, i: usize) {
        let Some(item) = self.sugg.get(i).cloned() else { return };
        let at = self.sugg_for;
        let text = match at {
            SuggFor::Composer => self.composer.text(),
            SuggFor::JobPrompt => self.job_prompt.text(),
            SuggFor::JobTitle => self.job_title.clone(),
        };
        let (start, end) = self.sugg_tok;
        let (Some(a), Some(b)) = (text.get(..start), text.get(end..)) else { return };
        // A folder keeps completing; anything else ends with a space.
        let add = if item.ends_with('/') { item } else { format!("{item} ") };
        let new = format!("{a}{add}{b}");
        let pos = a.len() + add.len();
        let line = new[..pos].matches('\n').count();
        let column = pos - new[..pos].rfind('\n').map_or(0, |i| i + 1);
        let cursor = text_editor::Cursor { position: text_editor::Position { line, column }, selection: None };
        match at {
            SuggFor::Composer => {
                self.composer = text_editor::Content::with_text(&new);
                self.composer.move_to(cursor);
            }
            SuggFor::JobPrompt => {
                self.job_prompt = text_editor::Content::with_text(&new);
                self.job_prompt.move_to(cursor);
            }
            SuggFor::JobTitle => self.job_title = new,
        }
        self.sugg.clear();
        if add.ends_with('/') {
            self.refresh_sugg(at);
        }
    }

    /// The box the suggestions are for, to give the focus back to.
    fn sugg_box(&self) -> &'static str {
        match self.sugg_for {
            SuggFor::Composer => view::COMPOSER_ID,
            SuggFor::JobPrompt => view::JOB_PROMPT_ID,
            SuggFor::JobTitle if self.job_dialog => view::JOB_TITLE_DIALOG_ID,
            SuggFor::JobTitle => view::JOB_TITLE_ID,
        }
    }

    /// Chats in the middle of a turn (a restart would cut it short).
    pub fn busy_chats(&self) -> usize {
        self.workspaces.iter().filter(|w| w.kind == Kind::Chat && matches!(w.status, Status::Working | Status::Waiting)).count()
    }

    /// After an update: restart once no chat is busy, so no reply is cut
    /// short. Conversations resume with the next message either way.
    fn restart_if_idle(&mut self) -> Task<Msg> {
        if self.restart_when_idle && matches!(self.update, Update::Ready(_)) && self.busy_chats() == 0 {
            return Task::done(Msg::Restart);
        }
        Task::none()
    }

    /// A text box for each reply waiting for approval; one not being edited
    /// follows its draft.
    fn sync_reply_boxes(&mut self) {
        use crate::replies::State as S;
        let waiting: Vec<&crate::replies::Reply> = self.replies.iter().filter(|r| matches!(r.state, S::Pending | S::Failed) && !r.job.as_ref().is_some_and(|j| j.id.is_none())).collect();
        self.reply_boxes.retain(|id, _| waiting.iter().any(|r| &r.id == id));
        for r in waiting {
            if !self.reply_edits.contains_key(&r.id) && self.reply_boxes.get(&r.id).is_none_or(|c| c.text().trim_end() != r.text) {
                self.reply_boxes.insert(r.id.clone(), text_editor::Content::with_text(&r.text));
            }
        }
    }

    fn field(&mut self, f: Field) -> &mut text_editor::Content {
        match f {
            Field::Composer => &mut self.composer,
            Field::JobPrompt => &mut self.job_prompt,
        }
    }

    /// Inserts file paths at the cursor, on a line of their own.
    fn attach_files(&mut self, f: Field, paths: &[PathBuf]) {
        let c = self.field(f);
        let cur = c.text();
        // Each path on a line of its own (after "how do I start the run? " too).
        let sep = if cur.trim().is_empty() || cur.ends_with('\n') { "" } else { "\n" };
        let add = format!("{sep}{}\n", crate::uploads::mention(paths));
        c.perform(text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(add))));
    }

    fn with_ws(&self, f: impl FnOnce(&Shared, &str)) {
        if let Some(id) = &self.selected {
            f(&self.app, id);
        }
    }

    /// Every message goes through here: a change of place (page, chat)
    /// is remembered for the back and forward buttons.
    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::NavBack => return self.nav(true),
            Msg::NavForward => return self.nav(false),
            _ => {}
        }
        self.nav_depth += 1;
        let before = self.place();
        let task = self.update_guarded(msg);
        self.nav_depth -= 1;
        // Only the outermost message (one inside another sees halfway states).
        if self.nav_depth == 0 && self.place() != before {
            let keep = self.app.settings().nav_history as usize;
            self.nav_back.push(before);
            let over = self.nav_back.len().saturating_sub(keep);
            self.nav_back.drain(..over);
            self.nav_fwd.clear();
        }
        task
    }

    /// Where the window is: its page and the chat shown.
    fn place(&self) -> Place {
        Place { page: self.page, chat: self.selected.clone().filter(|_| self.page == Page::Workspace) }
    }

    /// Back (or forward) to the place before: the other way remembers this one.
    fn nav(&mut self, back: bool) -> Task<Msg> {
        let Some(to) = (if back { self.nav_back.pop() } else { self.nav_fwd.pop() }) else { return Task::none() };
        let here = self.place();
        if back { self.nav_fwd.push(here) } else { self.nav_back.push(here) }
        self.nav_depth += 1;
        let task = match (to.page, to.chat) {
            (Page::Workspace, Some(id)) if self.app.get(&id).is_some() => self.select(id),
            (page, _) => {
                self.menu = false;
                self.page = page;
                Task::none()
            }
        };
        self.nav_depth -= 1;
        task
    }

    /// Unsaved Settings keep the window there (it asks first).
    fn update_guarded(&mut self, msg: Msg) -> Task<Msg> {
        let (page, selected) = (self.page, self.selected.clone());
        let mut task = self.update_inner(msg);
        // Left Settings with changes not saved: stay, and ask.
        if page == Page::Settings && self.page != Page::Settings && self.settings != self.settings_base {
            self.leaving = Some((self.page, self.selected.clone()));
            self.page = Page::Settings;
            self.selected = selected;
            task = Task::none();
        }
        self.sync_draft();
        task
    }

    /// The chat items that match a search, oldest first.
    pub(super) fn search_hits(&self, q: &str) -> Vec<usize> {
        self.selected.as_ref().and_then(|id| self.logs.get(id)).map(|l| log::search(&l.items, q)).unwrap_or_default()
    }

    /// Scrolls to the match shown.
    fn show_hit(&mut self, hits: &[usize]) -> Task<Msg> {
        match hits.get(self.search_hit) {
            Some(&i) => {
                self.follow = false;
                view::scroll_to_item(i)
            }
            None => Task::none(),
        }
    }

    /// Goes where the user was going when Settings asked.
    fn leave_settings(&mut self) -> Task<Msg> {
        let Some((page, selected)) = self.leaving.take() else { return Task::none() };
        match (page, selected) {
            (Page::Workspace, Some(id)) => self.select(id),
            (page, selected) => {
                self.page = page;
                self.selected = selected;
                Task::none()
            }
        }
    }

    /// Keeps each chat's unsent text: when the chat shown changes, the
    /// composer's text is put away and the new chat's comes back.
    fn sync_draft(&mut self) {
        if self.draft_for == self.selected {
            return;
        }
        if let Some(old) = self.draft_for.take() {
            let t = self.composer.text();
            if t.trim().is_empty() {
                self.drafts.remove(&old);
            } else {
                self.drafts.insert(old, t);
            }
        }
        let t = self.selected.as_ref().and_then(|id| self.drafts.get(id)).cloned().unwrap_or_default();
        self.composer = text_editor::Content::with_text(&t);
        self.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        self.sugg.clear();
        self.draft_for = self.selected.clone();
        self.save_ui();
    }

    /// The web app from this window: on or off (`flip`), or started again;
    /// saved at once.
    fn web_toggle(&mut self, flip: bool) -> Task<Msg> {
        let mut s = self.app.settings();
        if flip {
            s.serve_web = !s.serve_web;
        }
        let (on, bind) = (s.serve_web, s.serve_bind.trim().to_string());
        self.app.save_settings(s);
        // The Settings page's draft and saved copy follow, so it shows no
        // unsaved change.
        self.settings.serve_web = on;
        self.settings_base.serve_web = on;
        if !on {
            crate::web::stop_window();
            return Task::done(Msg::Toast("The web app stopped".into()));
        }
        let app = self.app.clone();
        Task::perform(async move { crate::web::serve_window(app, bind).await.map_err(|e| e.to_string()) }, Msg::Served)
    }

    fn update_inner(&mut self, msg: Msg) -> Task<Msg> {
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
            Msg::ShowNew => self.open_form(false),
            Msg::ShowSettings => {
                self.menu = false;
                self.settings = self.app.settings();
                self.day_budget_text = None;
                self.settings_base = self.settings.clone();
                self.leaving = None;
                self.settings_error = None;
                self.model_typing.clear();
                self.page = Page::Settings;
                return self.check_accounts();
            }
            Msg::ShowUsage => {
                self.menu = false;
                self.page = Page::Usage;
                self.usage_report = Some(self.full_usage_report());
            }
            Msg::PlanRow(id) => {
                if !self.plan_open.remove(&id) {
                    self.plan_open.insert(id);
                }
            }
            Msg::PlanGroup(agent) => {
                // Takes effect now, without the settings page's Save.
                let mut s = self.app.settings();
                let had = s.plan_groups_closed.len();
                s.plan_groups_closed.retain(|a| *a != agent);
                if s.plan_groups_closed.len() == had {
                    s.plan_groups_closed.push(agent);
                }
                self.settings.plan_groups_closed = s.plan_groups_closed.clone();
                self.settings_base.plan_groups_closed = s.plan_groups_closed.clone();
                self.app.save_settings(s);
            }
            Msg::UsageRefresh => self.usage_report = Some(self.full_usage_report()),
            Msg::UsagePreset(p) => {
                self.usage_preset = p;
                if p == "custom" && self.usage_from.is_empty() {
                    let today = chrono::Local::now().date_naive();
                    self.usage_from = (today - chrono::Days::new(6)).to_string();
                    self.usage_to = today.to_string();
                }
                self.usage_report = Some(self.full_usage_report());
            }
            Msg::UsageFrom(v) => {
                self.usage_from = v;
                self.usage_report = Some(self.full_usage_report());
            }
            Msg::UsageTo(v) => {
                self.usage_to = v;
                self.usage_report = Some(self.full_usage_report());
            }
            Msg::SettingsTab(t) => self.settings_tab = t,
            Msg::SidebarMove(i, up) => self.settings.sidebar_order = self.settings.sidebar_moved(i, up),
            Msg::Pb(m) => return self.pb_update(m),
            Msg::ShowSkills => {
                self.menu = false;
                self.page = Page::Skills;
                self.skills = crate::skills::list(&self.app);
                self.skill_delete = None;
            }
            Msg::MakeSkill => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                self.follow = true;
                let app = self.app.clone();
                return Task::perform(
                    async move { ops::deliver(&app, &id, crate::skills::ASK, None).await.map(|_| ()).map_err(|e| e.to_string()) },
                    Msg::Done,
                )
                .chain(Task::done(Msg::Toast("The chat is drafting a skill of what it did. It shows under Knowledge → Skills, for you to save or discard.".into())));
            }
            Msg::SkillSave(id, everywhere) => match crate::skills::save(&self.app, &id, everywhere) {
                Ok(file) => {
                    self.skills = crate::skills::list(&self.app);
                    return Task::done(Msg::Toast(format!("Saved {}", self.short_path(&file.display().to_string()))));
                }
                Err(e) => return Task::done(Msg::Toast(e.to_string())),
            },
            Msg::SkillDiscard(id) => {
                if let Err(e) = crate::skills::discard(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::SkillToggle(k) => {
                if let Some(i) = self.skill_open.iter().position(|x| *x == k) {
                    self.skill_open.remove(i);
                } else {
                    self.skill_open.push(k);
                }
            }
            Msg::SkillAskDelete(p) => self.skill_delete = Some(p),
            Msg::SkillDelete(p) => {
                self.skill_delete = None;
                let r = crate::skills::delete(&self.app, &p);
                self.skills = crate::skills::list(&self.app);
                if let Err(e) = r {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::SkillUse(name) => {
                if self.selected.is_none() {
                    return Task::done(Msg::Toast("Open a chat first, then use the skill there.".into()));
                }
                self.page = Page::Workspace;
                self.composer = text_editor::Content::with_text(&format!("/{name} "));
                self.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                return iced::widget::operation::focus(view::COMPOSER_ID);
            }
            Msg::ShowKnowledge => {
                self.menu = false;
                self.page = Page::Knowledge;
                self.knowledge.add.clear();
                return Task::done(Msg::KnowledgeRefresh);
            }
            Msg::KnowledgeAdd(v) => self.knowledge.add = v,
            Msg::KnowledgeAddSave => {
                let folder = self.knowledge.add.trim().to_string();
                if folder.is_empty() {
                    return Task::none();
                }
                if !std::path::Path::new(&ops::expand(&folder)).is_dir() {
                    self.knowledge.error = Some(format!("{folder} is not a folder"));
                    return Task::none();
                }
                let mut s = self.app.settings();
                if !s.knowledge.contains(&folder) {
                    s.knowledge.push(folder);
                }
                self.app.save_settings(s);
                self.settings.knowledge = self.app.settings().knowledge;
                self.knowledge.add.clear();
                self.knowledge.error = None;
                return Task::done(Msg::KnowledgeRefresh);
            }
            Msg::KnowledgeRemove(i) => {
                let mut s = self.app.settings();
                if i < s.knowledge.len() {
                    let gone = s.knowledge.remove(i);
                    self.app.rag.forget(std::path::Path::new(&ops::expand(&gone)));
                }
                self.app.save_settings(s);
                self.settings.knowledge = self.app.settings().knowledge;
                return Task::done(Msg::KnowledgeRefresh);
            }
            Msg::KnowledgeQuery(q) => self.knowledge.query = q,
            Msg::KnowledgeScope(c) => self.knowledge.scope = Some(c.0).filter(|id| !id.is_empty()),
            Msg::KnowledgeSearch => {
                let q = self.knowledge.query.trim().to_string();
                if q.is_empty() || self.knowledge.searching {
                    return Task::none();
                }
                self.knowledge.searching = true;
                let (app, ws) = (self.app.clone(), self.knowledge.scope.clone());
                return Task::perform(
                    async move {
                        let scope = if ws.is_some() { "all" } else { "knowledge" };
                        ops::rag_search(&app, ws.as_deref(), &q, 10, scope).await.map_err(|e| e.to_string())
                    },
                    Msg::KnowledgeHits,
                );
            }
            Msg::KnowledgeHits(r) => {
                self.knowledge.searching = false;
                match r {
                    Ok(h) => {
                        self.knowledge.hits = Some(h);
                        self.knowledge.error = None;
                    }
                    Err(e) => self.knowledge.error = Some(e),
                }
            }
            Msg::KnowledgeRefresh => {
                let app = self.app.clone();
                return Task::perform(
                    async move {
                        let roots = ops::rag_roots(&app, None, "knowledge");
                        let a = app.clone();
                        let _ = tokio::task::spawn_blocking(move || a.rag.refresh(&roots)).await;
                        app.rag.status()
                    },
                    Msg::KnowledgeIndexes,
                );
            }
            Msg::KnowledgeIndexes(ix) => self.knowledge.indexes = Some(ix),
            Msg::AccountAdd => self.settings.accounts.push(crate::app::Account::default()),
            Msg::CodexAccountAdd => {
                // The first one on Codex's own login (~/.codex), if no account has it.
                let taken = self.settings.accounts.iter().any(|a| a.agent == crate::agent::Agent::Codex && ops::expand(a.config_dir.trim()) == ops::expand("~/.codex"));
                let first = !self.settings.accounts.iter().any(|a| a.agent == crate::agent::Agent::Codex);
                self.settings.accounts.push(crate::app::Account {
                    name: if first { "Codex".into() } else { String::new() },
                    config_dir: if first && !taken { "~/.codex".into() } else { String::new() },
                    agent: crate::agent::Agent::Codex,
                    ..Default::default()
                });
            }
            Msg::AntigravityAccountAdd => {
                if !self.settings.accounts.iter().any(|a| a.agent == crate::agent::Agent::Antigravity) {
                    self.settings.accounts.push(crate::app::Account { name: "Google".into(), agent: crate::agent::Agent::Antigravity, ..Default::default() });
                }
            }
            Msg::CodexLogin(id, r) => match r {
                Ok(l) => {
                    self.codex_login.insert(id.clone(), l);
                    let app = self.app.clone();
                    return Task::perform(
                        async move {
                            let r = crate::codex::login_wait(&app, &id).await.map_err(|e| e.to_string());
                            (id, r)
                        },
                        |(id, r)| Msg::CodexLoginDone(id, r),
                    );
                }
                Err(e) => return Task::done(Msg::Toast(format!("Couldn't sign in: {e}"))),
            },
            Msg::CodexLoginDone(id, r) => {
                self.codex_login.remove(&id);
                if let Err(e) = r {
                    return Task::batch([Task::done(Msg::Toast(format!("Codex sign-in failed: {e}"))), Task::done(Msg::AccountCheck(id))]);
                }
                return Task::done(Msg::AccountCheck(id));
            }
            Msg::AccountCap(id, v) => {
                let v: String = v.chars().filter(|c| c.is_ascii_digit()).take(3).collect();
                match v.parse::<u8>() {
                    Ok(p) if (1..100).contains(&p) => {
                        self.settings.account_caps.insert(id, p);
                    }
                    _ => {
                        self.settings.account_caps.remove(&id);
                    }
                }
            }
            Msg::AccountWeekCap(id, v) => {
                let v: String = v.chars().filter(|c| c.is_ascii_digit()).take(3).collect();
                // Set apart from the 5-hour caps from now on (they counted for both).
                let caps = self.settings.account_week_caps.get_or_insert_with(|| self.settings.account_caps.clone());
                match v.parse::<u8>() {
                    Ok(p) if (1..100).contains(&p) => {
                        caps.insert(id, p);
                    }
                    _ => {
                        caps.remove(&id);
                    }
                }
            }
            Msg::AccountModel(id, m) => {
                if m == view::OTHER_MODEL {
                    self.model_typing.insert(id);
                } else {
                    let s = &mut self.settings;
                    if m.trim().is_empty() {
                        s.account_models.remove(&id);
                    } else {
                        s.account_models.insert(id.clone(), m);
                    }
                    // An effort the new model does not take goes.
                    let agent = self.app.agent_of(Some(&id));
                    let m = crate::models::default_for(s, agent, &id, false).unwrap_or_default();
                    let takes = crate::models::efforts(&self.app, agent, &m);
                    if !self.model_typing.contains(&id) && s.account_efforts.get(&id).is_some_and(|e| !takes.contains(&e.as_str())) {
                        s.account_efforts.remove(&id);
                    }
                }
            }
            Msg::AccountEffort(id, e) => {
                if e.is_empty() {
                    self.settings.account_efforts.remove(&id);
                } else {
                    self.settings.account_efforts.insert(id, e);
                }
            }
            Msg::AccountName(i, v) => {
                if let Some(a) = self.settings.accounts.get_mut(i) {
                    a.name = v;
                }
            }
            Msg::AccountDir(i, v) => {
                if let Some(a) = self.settings.accounts.get_mut(i) {
                    a.config_dir = v;
                }
            }
            Msg::AccountRemove(i) => {
                if i < self.settings.accounts.len() {
                    self.settings.accounts.remove(i);
                }
            }
            Msg::AccountCheck(id) => {
                self.account_status.insert(id.clone(), None);
                let app = self.app.clone();
                return Task::perform(
                    async move {
                        let r = ops::account_status(&app, &id).await.map_err(|e| e.to_string());
                        (id, r)
                    },
                    |(id, r)| Msg::AccountChecked(id, r),
                );
            }
            Msg::AccountChecked(id, r) => match r {
                Ok(s) => {
                    self.account_status.insert(id, Some(s));
                }
                Err(_) => {
                    self.account_status.remove(&id);
                }
            },
            Msg::AccountSignIn(id) if self.app.agent_of(Some(&id)) == crate::agent::Agent::Codex => {
                // A device code: the link and code show in Settings.
                let app = self.app.clone();
                return Task::perform(
                    async move {
                        let r = crate::codex::login_start(&app, &id).await.map_err(|e| e.to_string());
                        (id, r)
                    },
                    |(id, r)| Msg::CodexLogin(id, r),
                );
            }
            Msg::AccountSignIn(id) => {
                let app = self.app.clone();
                // In awak's own terminal; what went wrong shows here
                // (Created shows errors on the New page only).
                return Task::perform(async move { ops::account_login(&app, &id).await.map(|w| w.id).map_err(|e| e.to_string()) }, |r| match r {
                    Ok(id) => Msg::Created(Ok(id)),
                    Err(e) => Msg::Toast(format!("Couldn't sign in: {e}")),
                });
            }
            Msg::NewAccount(c) => self.new.account = c.0,
            Msg::HireAccount(c) => self.hire.account = c.0,
            Msg::SetField(f) => {
                let s = &mut self.settings;
                match f {
                    SettingsField::CrewLimit(n) => s.crew_max_subagents = n.clamp(1, 10),
                    SettingsField::JobWorktrees(on) => s.job_worktrees = on,
                    SettingsField::Account(a) => s.account = a,
                    SettingsField::ReviewAccount(a) => s.review_account = a,
                    SettingsField::ChromeInChats(on) => s.chrome_in_chats = on,
                    SettingsField::BackgroundBrowser(on) => s.background_browser = on,
                    SettingsField::Model(m) => s.model = m,
                    SettingsField::Effort(e) => s.effort = e,
                    SettingsField::WorkerModel(m) => s.crew_worker_model = m,
                    SettingsField::WorkerEffort(e) => s.crew_worker_effort = e,
                    SettingsField::ReviewEffort(e) => s.review_effort = e,
                    SettingsField::NavHistory(n) => s.nav_history = n,
                    SettingsField::ReviewModel(v) => s.review_model = v,
                    SettingsField::ReviewRunner(v) => s.review_runner = v,
                    SettingsField::JenkinsJob(v) => s.jenkins_review_job = v,
                    SettingsField::JenkinsUser(v) => s.jenkins_user = v,
                    SettingsField::JenkinsParams(v) => s.jenkins_review_params = v,
                    SettingsField::JenkinsRunLog(v) => s.jenkins_run_log = v,
                    SettingsField::JenkinsModel(v) => s.jenkins_review_model = v,
                    SettingsField::JenkinsEffort(v) => s.jenkins_review_effort = v,
                    SettingsField::IdleStop(m) => s.idle_stop_minutes = m,
                    SettingsField::CompactAt(t) => s.compact_at_tokens = t,
                    SettingsField::CompactOnSwitch(on) => s.compact_on_switch = on,
                    SettingsField::KeepFree(on) => s.keep_free = on,
                    SettingsField::Fallback(from, to) => {
                        if to.is_empty() {
                            s.account_fallback.remove(&from);
                        } else {
                            s.account_fallback.insert(from, to);
                        }
                    }
                    SettingsField::AgyInMemory(on) => s.agy_in_memory = on,
                    SettingsField::AutoSwitch(on) => s.auto_switch_account = on,
                    SettingsField::AccountsInOrder(on) => s.accounts_in_order = on,
                    SettingsField::JiraProject(v) => s.jira_project = v.trim().to_uppercase(),
                    SettingsField::JiraSite(v) => s.jira_site = v,
                    SettingsField::JiraUser(v) => s.jira_user = v,
                    SettingsField::JiraForJobs(on) => s.jira_for_jobs = on,
                    SettingsField::ReviewLog(on) => s.review_log = on,
                    SettingsField::ReviewLogTime(v) => s.review_log_time = v,
                    SettingsField::ReviewLogLabels(v) => s.review_log_labels = v,
                    SettingsField::ReviewInbox(on) => s.review_inbox = on,
                    SettingsField::SlackWithTeams(on) => s.slack_with_teams = on,
                    SettingsField::BackupFolder(v) => s.backup_folder = v,
                    SettingsField::TeamsExtensionDir(v) => s.teams_extension_dir = Some(v),
                    SettingsField::InboxRemoteControl(on) => s.inbox_remote_control = on,
                    SettingsField::ServeWeb(on) => s.serve_web = on,
                    SettingsField::ItemsInBrowser(on) => s.items_in_browser = on,
                    SettingsField::ServeBind(b) => s.serve_bind = b,
                    SettingsField::UpdateChannel(c) => s.update_channel = c.into(),
                    SettingsField::BackupHours(v) => {
                        if let Ok(n) = v.trim().parse() {
                            s.backup_hours = n;
                        } else if v.trim().is_empty() {
                            s.backup_hours = 0;
                        }
                    }
                    SettingsField::ReviewInboxMinutes(v) => {
                        if let Ok(n) = v.trim().parse() {
                            s.review_inbox_minutes = n;
                        }
                    }
                    SettingsField::SlackMinutes(v) => {
                        if let Ok(n) = v.trim().parse() {
                            s.slack_minutes = n;
                        } else if v.trim().is_empty() {
                            s.slack_minutes = 0;
                        }
                    }
                    SettingsField::ReviewThreadMinutes(v) => {
                        if let Ok(n) = v.trim().parse() {
                            s.review_thread_minutes = n;
                        } else if v.trim().is_empty() {
                            s.review_thread_minutes = 0;
                        }
                    }
                    SettingsField::AutoReadonly(on) => s.auto_approve_readonly = on,
                    SettingsField::RemoteControl(on) => s.remote_control = on,
                    SettingsField::Rag(on) => s.rag = on,
                    SettingsField::ProjectBrief(on) => s.project_brief = on,
                    SettingsField::DayBudget(v) => {
                        if let Ok(b) = crate::budget::parse(&v, crate::budget::rate(&self.app)) {
                            s.day_budget = b.unwrap_or(0.0);
                        }
                        self.day_budget_text = Some(v);
                    }
                    SettingsField::BudgetResume(on) => s.budget_resume_next_day = on,
                    SettingsField::ForecastWarn(v) => {
                        if let Ok(n) = v.trim().parse() {
                            s.forecast_warn_hours = n;
                        } else if v.trim().is_empty() {
                            s.forecast_warn_hours = 0;
                        }
                    }
                }
            }
            Msg::SaveSettings => {
                let mut s = self.settings.clone();
                for f in [&mut s.folder, &mut s.quick_folder, &mut s.model, &mut s.quick_model] {
                    *f = f.trim().to_string();
                }
                for f in [&s.folder, &s.quick_folder] {
                    if !f.is_empty() && !std::path::Path::new(&ops::expand(f)).is_dir() {
                        self.settings_error = Some(format!("{f} is not a folder"));
                        return Task::none();
                    }
                }
                if let Err(e) = ops::normalize_settings(&self.app, &mut s) {
                    self.settings_error = Some(e.to_string());
                    return Task::none();
                }
                if let Some(Err(e)) = self.day_budget_text.as_deref().map(|t| crate::budget::parse(t, crate::budget::rate(&self.app))) {
                    self.settings_error = Some(e);
                    return Task::none();
                }
                self.day_budget_text = None;
                self.settings_error = None;
                self.model_typing.clear();
                // The web app from this window: started, moved or stopped.
                let before = self.app.settings();
                let serve = if (before.serve_web, before.serve_bind.as_str()) != (s.serve_web, s.serve_bind.as_str()) {
                    if s.serve_web {
                        let (app, bind) = (self.app.clone(), s.serve_bind.trim().to_string());
                        Task::perform(async move { crate::web::serve_window(app, bind).await.map_err(|e| e.to_string()) }, Msg::Served)
                    } else {
                        crate::web::stop_window();
                        Task::none()
                    }
                } else {
                    Task::none()
                };
                self.app.save_settings(s.clone());
                // Another release channel: what the old one offered goes, and
                // the new one is asked.
                let channel = if before.update_channel != s.update_channel && matches!(self.update, Update::None | Update::UpToDate | Update::Failed(_) | Update::Available(_)) {
                    self.update = Update::None;
                    Task::done(Msg::CheckUpdate)
                } else {
                    Task::none()
                };
                // A new extension folder: written at once.
                let saved_note = match crate::ext::settings_saved(&self.app, &before) {
                    Some(Ok((dir, v))) => format!("Settings saved. The Teams extension {v} is in {}: point Chrome's Load unpacked at it.", dir.display()),
                    Some(Err(e)) => format!("Settings saved, but the Teams extension folder was not written: {e}"),
                    None => "Settings saved".into(),
                };
                self.settings_base = s.clone();
                self.job_jira = s.jira_for_jobs;
                self.job_jira_project = s.jira_project.clone();
                self.settings = s;
                crate::crew::dispatch(&self.app);
                // New accounts got ids and folders: check their sign-in.
                let checks = self.check_accounts();
                return Task::batch([checks, serve, channel, Task::done(Msg::Toast(saved_note))]);
            }
            Msg::LeaveSettings(save) => {
                if save {
                    let saved = self.update_inner(Msg::SaveSettings);
                    if self.settings_error.is_some() {
                        self.leaving = None;
                        return saved;
                    }
                    return Task::batch([saved, self.leave_settings()]);
                }
                self.settings = self.settings_base.clone();
                self.day_budget_text = None;
                self.settings_error = None;
                self.model_typing.clear();
                return self.leave_settings();
            }
            Msg::StayInSettings => self.leaving = None,
            Msg::ResetSettings => {
                // Accounts and knowledge folders are not "defaults": keep them.
                let keep = self.settings.clone();
                self.settings = crate::app::Settings { accounts: keep.accounts, knowledge: keep.knowledge, ..crate::app::Settings::default() };
                self.settings_error = None;
                self.model_typing.clear();
            }
            Msg::Keep => {
                self.menu = false;
                self.with_ws(ops::keep);
            }
            Msg::ShowSchedules => {
                self.menu = false;
                self.page = Page::Schedules;
            }
            Msg::Composer(a) => {
                self.composer.perform(a);
                self.refresh_sugg(SuggFor::Composer);
            }
            Msg::SuggMove(d) => {
                let n = self.sugg.len().max(1) as i32;
                self.sugg_sel = (self.sugg_sel as i32 + d).rem_euclid(n) as usize;
            }
            Msg::SuggPick(i) => {
                self.pick_sugg(if i == usize::MAX { self.sugg_sel } else { i });
                // A click on the list took the focus; give it back to the box.
                return iced::widget::operation::focus(self.sugg_box());
            }
            Msg::SuggClose => self.sugg.clear(),
            Msg::Send => {
                let text = self.composer.text().trim().to_string();
                let Some(id) = self.selected.clone() else { return Task::none() };
                if text.is_empty() {
                    return Task::none();
                }
                self.composer = text_editor::Content::new();
                self.sugg.clear();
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
            Msg::PermShortcut(enter, shift) => {
                if let Some(m) = self.perm_key(enter, shift) {
                    return self.update(m);
                }
            }
            Msg::AskClear(on) => {
                self.confirm_clear = on;
                if on {
                    self.confirm_delete = false;
                }
            }
            Msg::Clear => {
                self.menu = false;
                self.confirm_clear = false;
                if let Some(id) = self.selected.clone() {
                    self.terms.remove(&id);
                    ops::clear(&self.app, &id);
                }
            }
            Msg::AskDelete => {
                self.confirm_delete = true;
                self.confirm_clear = false;
            }
            Msg::Delete => {
                self.menu = false;
                self.confirm_delete = false;
                if let Some(id) = self.selected.clone() {
                    self.terms.remove(&id);
                    ops::delete(&self.app, &id);
                }
            }
            Msg::Mode(m) => self.with_ws(|app, id| ops::set_mode(app, id, m.0)),
            Msg::ToggleRunning(open) => self.run_open = Some(open),
            Msg::ToggleMenu => {
                self.menu = !self.menu;
                self.confirm_delete = false;
                self.confirm_clear = false;
                if let Some((name, model)) = self.current().map(|w| (w.name.clone(), w.model.clone())) {
                    self.rename = name;
                    self.model = model.unwrap_or_default();
                }
            }
            Msg::RenameInput(s) => self.rename = s,
            Msg::ToggleOutputs => {
                self.outputs_open = !self.outputs_open;
                self.prompts_open = false;
                self.routine_open = false;
            }
            Msg::ToggleRoutine => {
                self.routine_open = !self.routine_open;
                self.outputs_open = false;
                self.prompts_open = false;
            }
            Msg::TogglePrompts => {
                self.prompts_open = !self.prompts_open;
                self.outputs_open = false;
                self.routine_open = false;
                if self.prompts_open {
                    return iced::widget::operation::focus(view::PROMPTS_FILTER_ID);
                }
            }
            Msg::PromptsFilter(v) => self.prompts_filter = v,
            Msg::CopyText(t) => return iced::clipboard::write(t).chain(Task::done(Msg::Toast("Copied".into()))),
            Msg::McpConnect(id) => {
                let app = self.app.clone();
                return Task::perform(async move { ops::connect_mcp(&app, &id).await.map(|w| w.id).map_err(|e| e.to_string()) }, Msg::Created);
            }
            Msg::McpDismiss(id) => {
                self.app.update(&id, |w| {
            let gone: Vec<String> = w.mcp_issues.drain(..).map(|(n, _)| n).collect();
            w.mcp_dismissed.extend(gone);
        });
            }
            Msg::TrustFolder(id, yes) => {
                if !yes {
                    crate::trust::dismiss(&self.app, &id);
                } else if let Err(e) = crate::trust::accept(&self.app, &id) {
                    return Task::done(Msg::Toast(format!("Could not trust the folder: {e}")));
                }
            }
            Msg::JumpTo(k) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                let Some((text, seq)) = self.prompts.get(k).cloned() else { return Task::none() };
                // The same text sent again later: count from the newest.
                let later = self.prompts[k + 1..].iter().filter(|p| p.0 == text).count();
                let find = |log: &ChatLog| {
                    log.items.iter().enumerate().rev().filter(|(_, it)| matches!(it, log::Item::User { text: t, .. } if *t == text)).nth(later).map(|(i, _)| i)
                };
                let at = match self.logs.get(&id).and_then(find) {
                    Some(i) => Some(i),
                    None => {
                        // Older than what is loaded: load back to it.
                        let log = self.log_of(&id, &self.app.events_from(&id, seq, 20));
                        let at = find(&log);
                        self.logs.insert(id, log);
                        self.follow = false;
                        at
                    }
                };
                return match at {
                    Some(i) => view::scroll_to_item(i),
                    None => Task::none(),
                };
            }
            Msg::Unattach(p) => {
                let path = p.display().to_string();
                let text: Vec<String> = self
                    .composer
                    .text()
                    .lines()
                    .filter_map(|l| if l.contains(&path) { Some(l.replace(&path, "").trim_end().to_string()).filter(|l| !l.trim().is_empty()) } else { Some(l.to_string()) })
                    .collect();
                self.composer = text_editor::Content::with_text(&text.join("\n"));
                self.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                return iced::widget::operation::focus(view::COMPOSER_ID);
            }
            Msg::EditQueued(uuid) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                match crate::chat::unqueue(&self.app, &id, uuid.as_deref()) {
                    Some(t) => {
                        // What was typed stays, after it.
                        let typed = self.composer.text();
                        let text = if typed.trim().is_empty() { t } else { format!("{t}\n{}", typed.trim_end()) };
                        self.composer = text_editor::Content::with_text(&text);
                        self.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
                        return iced::widget::operation::focus(view::COMPOSER_ID);
                    }
                    None => return Task::done(Msg::Toast("Claude already has it; it reads it next.".into())),
                }
            }
            Msg::SendNow(uuid) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                if !crate::chat::send_now(&self.app, &id, &uuid) {
                    return Task::done(Msg::Toast("Claude already has it; it reads it next.".into()));
                }
            }
            Msg::EditTitle(on) => {
                self.title_edit = on;
                if on {
                    self.rename = self.current().map(|w| self.ws_title(w)).unwrap_or_default();
                    return iced::widget::operation::focus(view::TITLE_ID).chain(iced::widget::operation::select_all(view::TITLE_ID));
                }
            }
            Msg::RenameSave => {
                self.title_edit = false;
                let n = self.rename.clone();
                if n.trim().is_empty() || self.current().is_some_and(|w| self.ws_title(w) == n.trim()) {
                    return Task::none();
                }
                match self.current().and_then(|w| w.job.clone()) {
                    Some(job) => {
                        if let Err(e) = crate::crew::rename_job(&self.app, &job, &n) {
                            return Task::done(Msg::Toast(e.to_string()));
                        }
                    }
                    None => self.with_ws(|app, id| ops::rename(app, id, &n)),
                }
            }
            Msg::ModelInput(s) => self.model = s,
            Msg::ModelSave => {
                let m = self.model.clone();
                self.with_ws(|app, id| ops::set_model(app, id, &m));
                return Task::done(Msg::Toast(format!("Model saved. It applies the next time {} starts.", self.agent_name())));
            }
            Msg::SetEffort(c) => {
                self.with_ws(|app, id| {
                    let _ = ops::set_effort(app, id, &c.0);
                });
                return Task::done(Msg::Toast(format!("Effort saved. It applies the next time {} starts (⋯ → End session, then send a message, to use it now).", self.agent_name())));
            }
            Msg::DenyReason(req, why) => {
                self.deny_reason.insert(req, why);
            }
            Msg::Perm(req, decision) => {
                if let Some(id) = self.selected.clone() {
                    let why = self.deny_reason.remove(&req).filter(|w| !w.trim().is_empty() && decision == "deny");
                    if let Err(e) = chat::answer(&self.app, &id, &req, decision, why, None) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
                }
            }
            Msg::Choose(req, q, label, multi) => {
                if let Some(log) = self.current_log_mut() {
                    let a = log.answers.entry(req).or_default().entry(q).or_default();
                    if multi {
                        if let Some(i) = a.picked.iter().position(|l| *l == label) {
                            a.picked.remove(i);
                        } else {
                            a.picked.push(label);
                        }
                    } else if a.picked == [label.clone()] {
                        // Clicking the picked option again unpicks it.
                        a.picked.clear();
                    } else {
                        // One choice: an option replaces any typed answer.
                        a.picked = vec![label];
                        a.typed.clear();
                    }
                }
            }
            Msg::TypeAnswer(req, q, text) => {
                // One-choice questions: typing replaces the picked option.
                let multi = self
                    .current()
                    .and_then(|w| {
                        w.pending.iter().find_map(|p| {
                            p["input"]["questions"].as_array()?.iter().find(|x| x["question"] == q.as_str()).map(|x| x["multiSelect"] == true)
                        })
                    })
                    .unwrap_or(false);
                if let Some(log) = self.current_log_mut() {
                    let a = log.answers.entry(req).or_default().entry(q).or_default();
                    a.typed = text;
                    if !multi && !a.typed.is_empty() {
                        a.picked.clear();
                    }
                }
            }
            Msg::Answer(req) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                let w = self.app.get(&id);
                let input = w.as_ref().and_then(|w| w.pending.iter().find(|p| p["request_id"] == req.as_str()));
                let answers: HashMap<String, String> = self
                    .logs
                    .get(&id)
                    .and_then(|l| l.answers.get(&req))
                    .map(|m| m.iter().map(|(q, a)| (q.clone(), a.text())).filter(|(_, t)| !t.is_empty()).collect())
                    .unwrap_or_default();
                if let Some(p) = input {
                    let asked = p["input"]["questions"].as_array().map(Vec::len).unwrap_or(0);
                    if answers.len() < asked {
                        return Task::done(Msg::Toast("Answer every question first.".into()));
                    }
                    let mut input = p["input"].clone();
                    input["answers"] = json!(answers);
                    if let Err(e) = chat::answer(&self.app, &id, &req, "allow", None, Some(input)) {
                        return Task::done(Msg::Toast(e.to_string()));
                    }
                }
            }
            Msg::LogScrolled(at_bottom) => self.follow = at_bottom,
            Msg::SearchOpen => {
                // The whole chat, not only what is loaded.
                if let Some(id) = self.selected.clone() {
                    let all = self.log_of(&id, &self.app.events(&id, usize::MAX));
                    if all.items.len() > self.logs.get(&id).map_or(0, |l| l.items.len()) {
                        self.logs.insert(id, all);
                    }
                }
                self.search.get_or_insert_default();
                return iced::widget::operation::focus(view::SEARCH_ID);
            }
            Msg::SearchText(q) => {
                let hits = self.search_hits(&q);
                self.search = Some(q);
                // The newest first.
                self.search_hit = hits.len().saturating_sub(1);
                return self.show_hit(&hits);
            }
            Msg::SearchNext(older) => {
                let hits = self.search_hits(self.search.as_deref().unwrap_or(""));
                if hits.is_empty() {
                    return Task::none();
                }
                let n = hits.len();
                self.search_hit = if older { (self.search_hit + n - 1) % n } else { (self.search_hit + 1) % n };
                return self.show_hit(&hits);
            }
            Msg::SearchClose => self.search = None,
            Msg::BackupNow => {
                if self.backing_up {
                    return Task::none();
                }
                self.backing_up = true;
                // The folder as typed, saved or not.
                let (app, to) = (self.app.clone(), self.settings.backup_folder.clone());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || crate::backup::make(&app, &crate::backup::folder(&app, Some(&to))).map(|f| f.display().to_string()).map_err(|e| format!("{e:#}")))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Msg::BackupDone,
                );
            }
            Msg::BackupDone(r) => {
                self.backing_up = false;
                return Task::done(Msg::Toast(match r {
                    Ok(f) => format!("Backed up to {f}. On the other computer: Settings → Backup → Restore, or awak restore <file>."),
                    Err(e) => format!("Backup failed: {e}"),
                }));
            }
            Msg::RestorePath(p) => {
                self.restore_path = p;
                self.restore_confirm = false;
            }
            Msg::AskRestore(on) => self.restore_confirm = on && !self.restore_path.trim().is_empty(),
            Msg::RestoreNow => {
                self.restore_confirm = false;
                let file = crate::ops::expand(self.restore_path.trim().trim_matches(['"', '\'']));
                if let Err(e) = crate::backup::schedule_restore(&self.app.data, std::path::Path::new(&file)) {
                    return Task::done(Msg::Toast(format!("Couldn't restore: {e:#}")));
                }
                crate::update::restart(&self.app);
            }
            Msg::ToLatest => {
                self.follow = true;
                return iced::widget::operation::snap_to_end(view::LOG_ID);
            }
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
            Msg::RichAction(i, a) => {
                if !a.is_edit() {
                    let click = matches!(a, text_editor::Action::Click(_));
                    let drag = matches!(a, text_editor::Action::Drag(_));
                    let mut link = None;
                    let mut selected = false;
                    if let Some(log::Item::Text { rich, .. }) = self.current_log_mut().and_then(|l| l.items.get_mut(i)) {
                        rich.content.perform(a);
                        if click {
                            link = rich.link_at_cursor();
                        }
                        selected = rich.content.selection().is_some_and(|s| !s.is_empty());
                    }
                    if click {
                        self.pending_link = link;
                    } else if drag && selected {
                        // Selecting text that starts on a link, not opening it.
                        // (A click on a trackpad moves a little too: that alone
                        // selects nothing and still opens the link.)
                        self.pending_link = None;
                    }
                }
            }
            Msg::DoneQuery(q) => self.done_query = q,
            Msg::Control(r) => return self.control(r),
            m @ (Msg::ControlShot(..) | Msg::ControlActed(..)) => return self.control_done(m),
            m @ (Msg::OpenPluginPage(..)
            | Msg::PluginLoaded(..)
            | Msg::PluginForm(..)
            | Msg::PluginAction { .. }
            | Msg::PluginActed(..)
            | Msg::PluginSetting(..)
            | Msg::PluginSaveSettings(..)
            | Msg::PluginRestart(..)
            | Msg::PluginMove(..)
            | Msg::PluginsReload
            | Msg::PluginInstallPath(..)
            | Msg::PluginInstallLink(..)
            | Msg::PluginInstall
            | Msg::PluginInstalled(..)
            | Msg::PluginRemove(..)
            | Msg::AskPluginRemove(..)
            | Msg::GitUrl(..)
            | Msg::GitRef(..)
            | Msg::GitAuto(..)
            | Msg::GitFind
            | Msg::GitFound(..)
            | Msg::GitPick(..)
            | Msg::GitInstall
            | Msg::GitInstalled(..)
            | Msg::PluginReloadRepo(..)
            | Msg::PluginAutoUpdate(..)
            | Msg::PluginRefEdit(..)
            | Msg::PluginRefSet(..)
            | Msg::PluginGitDone(..)) => return self.plugin_update(m),
            Msg::Trust(on) => {
                if on {
                    self.confirm_trust = true;
                } else {
                    self.confirm_trust = false;
                    self.with_ws(|app, id| ops::trust(app, id, false));
                }
            }
            Msg::ConfirmClose => {
                self.confirm_trust = false;
                self.confirm_delete = false;
                self.confirm_clear = false;
            }
            Msg::TrustConfirm => {
                self.confirm_trust = false;
                self.menu = false;
                self.with_ws(|app, id| ops::trust(app, id, true));
            }
            Msg::RemoveRule(r) => self.with_ws(|app, id| ops::remove_rule(app, id, &r)),
            Msg::OpenUrl(u) => {
                let _ = open::that_detached(u);
            }
            Msg::JobToPhone(ws) => {
                let app = self.app.clone();
                return Task::perform(async move { ops::to_phone(&app, &ws).await.map_err(|e| e.to_string()) }, Msg::Done)
                    .chain(Task::done(Msg::Toast("The job's conversation goes on in the Claude app (Code), as \"awak · <its name>\". When it finishes there, the job is done again here.".into())));
            }
            Msg::ToggleTermView(id) => {
                if self.show_terminal.remove(&id) {
                    // Back to the chat: its terminal widget goes.
                    self.terms.remove(&id);
                } else {
                    self.show_terminal.insert(id.clone());
                    if let Some(w) = self.app.get(&id) {
                        return self.attach(&w);
                    }
                }
            }
            Msg::ToChat => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                self.menu = false;
                self.terms.remove(&id);
                if let Err(e) = ops::to_chat(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
                return self.select(id);
            }
            Msg::ToPhone => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                self.menu = false;
                let app = self.app.clone();
                return Task::perform(async move { ops::to_phone(&app, &id).await.map_err(|e| e.to_string()) }, Msg::Done)
                    .chain(Task::done(Msg::Toast("Reopened with Remote Control: open it in the Claude app (Code), or use the link in the header.".into())));
            }
            Msg::ToggleSub(id) => {
                if let Some(log) = self.current_log_mut()
                    && !log.toggled.remove(&id) {
                        log.toggled.insert(id);
                    }
            }
            Msg::SubInput(id, s) => {
                self.sub_msgs.insert(id, s);
            }
            // Claude Code has no way in to a sub-agent's conversation from
            // outside: the main agent passes it on (SendMessage), as in the CLI.
            Msg::SubSend(id) => {
                let t = self.sub_msgs.get(&id).map(|s| s.trim().to_string()).unwrap_or_default();
                let (Some(ws), false) = (self.selected.clone(), t.is_empty()) else { return Task::none() };
                let who = self.current_log_mut().and_then(|l| l.subs.get(&id)).map(|s| match &s.task_id {
                    Some(tid) => format!("sub-agent {tid} (\"{}\")", s.desc),
                    None => format!("the sub-agent \"{}\"", s.desc),
                });
                let Some(who) = who else { return Task::none() };
                self.sub_msgs.remove(&id);
                let text = format!("[For {who}] {t}\n\n(Pass this on to that sub-agent with SendMessage, word for word; do not act on it yourself.)");
                let app = self.app.clone();
                return Task::perform(async move { ops::deliver(&app, &ws, &text, None).await.map(|_| ()).map_err(|e| e.to_string()) }, Msg::Done);
            }
            Msg::RichHover(i, at) => {
                let over = at.and_then(|p| match self.current_log_mut().and_then(|l| l.items.get_mut(i)) {
                    Some(log::Item::Text { rich, .. }) => rich.link_under(p),
                    _ => None,
                });
                self.hover_link = over.as_ref().map(|_| i);
                self.hover_url = over;
            }
            Msg::RichRelease => {
                if let Some(url) = self.pending_link.take() {
                    return self.open_link(url);
                }
            }
            Msg::SelAction(i, a) => {
                if !a.is_edit()
                    && let Some(c) = self.current_log_mut().and_then(|l| l.selecting.get_mut(&i)) {
                        c.perform(a);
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
                if let Some(log) = self.selected.as_ref().and_then(|id| self.logs.get_mut(id))
                    && !log.expanded.remove(&i) {
                        log.expanded.insert(i);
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
                    // As typed: a slash at its end is on the way to the next folder.
                    self.new.cwd = s;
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
                    effort: None,
                    permission_mode: Some(self.new.mode.0.to_string()),
                    prompt: Some(self.new.prompt.text()),
                    from: None,
                    oneshot: self.new.quick,
                    account: Some(self.new.account.clone()).filter(|a| !a.is_empty()),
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
                    held_since: None,
                    held_told: false,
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
                // Also while one waits or is installed: a newer release takes its place.
                if matches!(self.update, Update::None | Update::UpToDate | Update::Failed(_) | Update::Available(_) | Update::Ready(_)) {
                    self.last_check = Instant::now();
                    let beta = crate::update::beta_channel(&self.app.settings());
                    return Task::perform(async move { crate::update::check(beta).await.ok().flatten() }, Msg::UpdateChecked);
                }
            }
            Msg::CheckNow => {
                if !matches!(self.update, Update::Installing(_) | Update::Ready(_)) {
                    self.update = Update::Checking;
                    self.last_check = Instant::now();
                    let beta = crate::update::beta_channel(&self.app.settings());
                    return Task::perform(async move { crate::update::check(beta).await.map_err(|e| e.to_string()) }, Msg::CheckedNow);
                }
            }
            Msg::CheckedNow(r) => {
                self.update = match r {
                    Ok(Some(l)) => Update::Available(l),
                    Ok(None) => Update::UpToDate,
                    Err(e) => Update::Failed(e),
                }
            }
            Msg::RestartLater => self.restart_when_idle = false,
            Msg::ToggleWhatsNew => self.whats_new_open = !self.whats_new_open,
            Msg::DismissWhatsNew => {
                self.whats_new_open = false;
                crate::update::dismiss_whats_new();
            }
            Msg::UpdateChecked(l) => {
                if let Some(l) = l {
                    // Not an older or the same version over one waiting or installed.
                    let have = match &self.update {
                        Update::Available(a) => Some(a.version.clone()),
                        Update::Ready(v) => Some(v.clone()),
                        _ => None,
                    };
                    if have.is_none_or(|h| crate::update::newer(&l.version, &h)) {
                        self.update = Update::Available(l);
                    }
                }
            }
            Msg::DoUpdate => {
                if let Update::Available(l) = &self.update {
                    let l = l.clone();
                    self.update = Update::Installing(l.version.clone());
                    let beta = crate::update::beta_channel(&self.app.settings());
                    return Task::perform(
                        async move { crate::update::install(&l, beta).await.map(|i| i.version).map_err(|e| e.to_string()) },
                        Msg::Updated,
                    );
                }
            }
            Msg::Updated(r) => {
                self.update = match r {
                    Ok(v) => Update::Ready(v),
                    Err(e) => Update::Failed(e),
                };
                self.restart_when_idle = true;
                return self.restart_if_idle();
            }
            Msg::Restart => {
                // The open chat and every draft come back after the restart.
                self.save_ui();
                crate::update::restart(&self.app)
            }
            Msg::Keyboard(e) => return self.on_key(e),
            // macOS gives a binary outside an app bundle the generic "exec"
            // icon when it finishes launching, which happens after `new`:
            // set ours again once the window is up.
            Msg::Opened(w) => {
                self.win_w = w;
                crate::icon::set_dock_icon();
            }
            Msg::SetAccount(c) => {
                let Some(id) = self.selected.clone() else { return Task::none() };
                // Another agent: a new conversation, so the user is told first.
                let other = self.app.get(&id).is_some_and(|w| c.0 != crate::app::AUTO_ACCOUNT && self.app.agent_of(Some(&c.0)) != self.app.agent(&w));
                if other {
                    self.agent_switch = Some((id, c.0));
                    return Task::none();
                }
                self.agent_switch = None;
                // Between Codex accounts the conversation is carried over
                // (it asks Codex): off the window's thread, as a switch.
                if self.app.get(&id).is_some_and(|w| self.app.agent(&w) == crate::agent::Agent::Codex) {
                    self.agent_switch = Some((id, c.0));
                    return Task::done(Msg::AgentSwitch(true));
                }
                if let Err(e) = ops::set_account(&self.app, &id, &c.0) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::AgentSwitch(go) => {
                if let Some((id, account)) = self.agent_switch.take()
                    && go
                {
                    // Carrying the conversation over reads and writes the
                    // agents' files (and may ask Codex): off the window's thread.
                    let app = self.app.clone();
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || ops::set_account(&app, &id, &account).map_err(|e| e.to_string()))
                                .await
                                .unwrap_or_else(|e| Err(e.to_string()))
                        },
                        |r| match r {
                            Ok(()) => Msg::Tick,
                            Err(e) => Msg::Toast(e),
                        },
                    );
                }
            }
            Msg::Archive(id, on) => {
                ops::archive(&self.app, &id, on);
                self.menu = false;
            }
            Msg::ReviewsAll => self.reviews_all = !self.reviews_all,
            Msg::ReviewMore(url) => {
                if !self.review_open.remove(&url) {
                    self.review_open.insert(url);
                }
            }
            Msg::ToggleOldReviews => self.show_old_reviews = !self.show_old_reviews,
            Msg::ReviewBox(v) => {
                let opening = self.review_box.is_none() && v.is_some();
                self.review_box = v;
                if opening {
                    return iced::widget::operation::focus(view::REVIEW_BOX_ID);
                }
            }
            Msg::ReviewReply(v) => self.review_reply = v,
            Msg::ReviewOpen => {
                let url = self.review_box.clone().unwrap_or_default();
                if crate::review::parse_pr(url.trim()).is_none() {
                    return Task::done(Msg::Toast("Paste a GitHub pull request link".into()));
                }
                self.review_box = None;
                let reply = Some(std::mem::take(&mut self.review_reply));
                let app = self.app.clone();
                return Task::perform(async move { crate::review::open(&app, &url, reply).await.map(|w| w.id).map_err(|e| e.to_string()) }, |r| match r {
                    Ok(id) => Msg::Select(id),
                    Err(e) => Msg::Toast(e),
                });
            }
            Msg::TestConnections => {
                if !self.app.settings().background_browser {
                    return Task::done(Msg::Toast("Turn on Settings → Slack and Teams → Read Teams with the Chrome extension first: Teams is read with it.".into()));
                }
                self.testing_connections = true;
                let app = self.app.clone();
                return Task::perform(async move { crate::browser::connections(&app).await }, Msg::ConnectionsTested);
            }
            Msg::ConnectionsTested(list) => {
                self.testing_connections = false;
                let now = chrono::Utc::now();
                let said: Vec<String> = list.iter().map(|(n, ok, why)| if *ok { format!("{n}: signed in") } else { format!("{n}: {why}") }).collect();
                for (n, ok, why) in list {
                    self.connections.insert(n, (ok, why, now));
                }
                return Task::done(Msg::Toast(said.join(" · ")));
            }
            Msg::WatchNow(id) => {
                crate::pagewatch::check_now(&self.app, &id);
                return Task::done(Msg::Toast("Checking now: within half a minute.".into()));
            }
            Msg::ChooseExtensionDir => {
                let start = crate::ext::dir(&self.app).ok().map(|d| d.display().to_string()).unwrap_or_default();
                return Task::perform(crate::ops::pick_folder("Choose the folder Chrome loads awak for Teams from".into(), start), Msg::ExtensionDirChosen);
            }
            Msg::ExtensionDirChosen(Some(dir)) => {
                self.settings.teams_extension_dir = Some(dir);
                return Task::done(Msg::Toast("Folder chosen: press Save, and awak writes the extension there.".into()));
            }
            Msg::ExtensionDirChosen(None) => {}
            Msg::SyncExtension => {
                return Task::done(Msg::Toast(match crate::ext::sync_now(&self.app) {
                    Ok((dir, v)) => format!("The Teams extension {v} is in {}. In chrome://extensions, click reload on it if Chrome has it loaded.", dir.display()),
                    Err(e) => format!("Could not write the Teams extension: {e}"),
                }));
            }
            Msg::GetExtension => {
                let app = self.app.clone();
                return Task::perform(async move { crate::ext::fetch_files(&app).await.map_err(|e| e.to_string()) }, |r| {
                    Msg::Toast(match r {
                        Ok((dir, from)) => {
                            let _ = open::that_detached(&dir);
                            format!(
                                "The extension (from {from}) is in {} (opened). In Chrome: open chrome://extensions, turn on Developer mode, Load unpacked, pick that folder (or click reload on it if it is loaded already). Then Copy token here and paste it in the extension's options.",
                                dir.display()
                            )
                        }
                        Err(e) => format!("Could not get the extension: {e}"),
                    })
                });
            }
            Msg::Served(r) => {
                let msg = match r {
                    Ok(at) => format!("The web app is served on {at}"),
                    Err(e) => format!("Cannot serve the web app: {e}"),
                };
                return Task::done(Msg::Toast(msg));
            }
            Msg::ToggleWeb => return self.web_toggle(true),
            Msg::RetryWeb => return self.web_toggle(false),
            Msg::CopyWebToken => {
                return match crate::web::token(&self.app.data) {
                    Ok(t) => iced::clipboard::write(t).chain(Task::done(Msg::Toast("Token copied: sign in with it in the browser.".into()))),
                    Err(e) => Task::done(Msg::Toast(e.to_string())),
                };
            }
            Msg::CopyExtToken => {
                return match crate::web::token(&self.app.data) {
                    Ok(t) => iced::clipboard::write(t).chain(Task::done(Msg::Toast("Token copied: paste it in the extension's options (its icon → Token → Save).".into()))),
                    Err(e) => Task::done(Msg::Toast(e.to_string())),
                };
            }
            Msg::MoveJob(job, to) => {
                self.job_menu = None;
                return Task::done(Msg::Toast(match crate::crew::move_job(&self.app, &job, &to) {
                    Ok(_) => format!("Moved to {to}'s board."),
                    Err(e) => e.to_string(),
                }));
            }
            Msg::AutoReview(on) => {
                let mut s = self.app.settings();
                s.review_inbox = on;
                self.settings.review_inbox = on;
                self.app.save_settings(s);
                let every = self.settings.review_inbox_minutes.max(5);
                return Task::done(Msg::Toast(if on {
                    format!("Auto review on: every {every} minutes awak looks in Slack and Teams for PRs you are asked to review, and starts each here.")
                } else {
                    "Auto review off.".into()
                }));
            }
            Msg::ReconnectTeams => {
                let app = self.app.clone();
                return Task::batch([
                    Task::done(Msg::Toast("Reconnecting Teams: a new Teams tab in Chrome…".into())),
                    Task::perform(
                        async move {
                            let r = crate::browser::reset_teams(&app).await.map_err(|e| e.to_string());
                            let status = crate::browser::teams_status().await.ok();
                            (r, status)
                        },
                        |(r, status)| {
                        Msg::Toast(match r {
                            Ok(_) => format!("Teams reconnected. {}", status.unwrap_or_default()),
                            Err(e) => format!("Could not reconnect Teams: {e}"),
                        })
                    }),
                ]);
            }
            Msg::PostsFilter(f) => self.posts_filter = f,
            Msg::DismissToast(k) => {
                if k < self.toasts.len() {
                    self.toasts.remove(k);
                }
            }
            Msg::ShowReplies => {
                self.menu = false;
                self.page = Page::Replies;
                // Seen there: the reminders to approve go.
                self.toasts.retain(|t| !(t.ws.is_none() && t.title.starts_with("Reply")));
            }
            Msg::AutoReply(on) => {
                let mut s = self.app.settings();
                s.auto_reply = on;
                self.settings.auto_reply = on;
                self.app.save_settings(s);
            }
            Msg::ReplyEdit(id, t) => {
                self.reply_edits.insert(id, t);
            }
            Msg::ReplyDraft(id, a) => {
                if let Some(c) = self.reply_boxes.get_mut(&id) {
                    let edit = a.is_edit();
                    c.perform(a);
                    if edit {
                        self.reply_edits.insert(id, c.text());
                    }
                }
            }
            Msg::ReplyAlt(id, t) => {
                self.reply_alts.insert(id, t);
            }
            Msg::ReplyAnswer(id) => {
                let text = self.reply_alts.get(&id).cloned().unwrap_or_default();
                if text.trim().is_empty() {
                    return Task::done(Msg::Toast("Write your answer first.".into()));
                }
                self.reply_alts.remove(&id);
                let app = self.app.clone();
                return Task::perform(async move { crate::replies::answer_instead(&app, &id, &text).await.map_err(|e| e.to_string()) }, |r| {
                    Msg::Toast(match r {
                        Ok(_) => "Your answer goes in the thread now (no job).".into(),
                        Err(e) => e,
                    })
                });
            }
            Msg::ReplySend(id) => {
                let (app, text) = (self.app.clone(), self.reply_edits.remove(&id));
                return Task::perform(async move { crate::replies::approve(&app, &id, text).await.map_err(|e| e.to_string()) }, |r| {
                    Msg::Toast(match r {
                        Ok(_) => "Approved: the inbox chat posts it now.".into(),
                        Err(e) => e,
                    })
                });
            }
            Msg::AutoSendAnswers(on) => {
                let mut s = self.app.settings();
                s.auto_send_answers = on;
                self.settings.auto_send_answers = on;
                self.app.save_settings(s);
            }
            Msg::AccountMove(i, up) => {
                let mut all = self.app.accounts();
                crate::app::in_order(&mut all, &self.settings.account_order);
                self.settings.account_order = crate::app::moved(&all, i, up);
            }
            Msg::ReplyAskFirst(name, on) => {
                let mut s = self.app.settings();
                s.reply_ask_first.retain(|a| a != name);
                if on {
                    s.reply_ask_first.push(name.into());
                }
                self.settings.reply_ask_first = s.reply_ask_first.clone();
                self.app.save_settings(s);
            }
            Msg::ReplyPosted(id) => {
                self.reply_edits.remove(&id);
                if let Err(e) = crate::replies::posted(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::AutoJobCrew(crew) => {
                let mut s = self.app.settings();
                s.auto_job_crew = crew.clone();
                self.settings.auto_job_crew = crew;
                self.app.save_settings(s);
            }
            Msg::ReplyCrew(id, crew) => {
                self.reply_crew.insert(id, crew);
            }
            Msg::ReplyMakeJob(id) => {
                let Some(crew) = self.reply_crew.get(&id).cloned().or_else(|| self.crews.iter().find(|c| c.active()).map(|c| c.name.clone())) else {
                    return Task::done(Msg::Toast("Hire a crew member first: jobs go to one.".into()));
                };
                let (app, title) = (self.app.clone(), self.reply_edits.remove(&id));
                return Task::perform(async move { crate::replies::make_job(&app, &id, &crew, title, None).await.map(|_| crew).map_err(|e| e.to_string()) }, |r| {
                    Msg::Toast(match r {
                        Ok(crew) => format!("Job added to {crew}'s board; the thread hears it is picked up."),
                        Err(e) => e,
                    })
                });
            }
            Msg::AnswerPermission(id, allow) => {
                return Task::perform(async move { tokio::task::spawn_blocking(move || crate::term::answer_permission(&id, allow)).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string())) }, move |r| {
                    Msg::Toast(match r {
                        Ok(()) => if allow { "Allowed: Claude carries on." } else { "Denied: Claude is told no." }.into(),
                        Err(e) => e,
                    })
                });
            }
            Msg::ReplyTarget(id, ws) => {
                self.reply_target.insert(id, ws);
            }
            Msg::ReplySendTo(id) => {
                let Some(r) = self.replies.iter().find(|r| r.id == id).cloned() else { return Task::none() };
                let picked = self.reply_target.get(&id).cloned().or_else(|| crate::replies::targets(&self.app, &r).into_iter().find(|t| t.related).map(|t| t.workspace));
                let Some(ws) = picked else {
                    return Task::done(Msg::Toast("Pick the job or chat to send it to.".into()));
                };
                let app = self.app.clone();
                return Task::perform(async move { crate::replies::send_to(&app, &id, &ws).await.map(|r| r.sent_to.unwrap_or_default()).map_err(|e| e.to_string()) }, |r| {
                    Msg::Toast(match r {
                        Ok(to) => format!("Sent to {to}: it takes it from here and answers in the thread."),
                        Err(e) => e,
                    })
                });
            }
            Msg::ReplyRestore(id) => {
                if let Err(e) = crate::replies::restore(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::ToggleDiscarded => self.show_discarded = !self.show_discarded,
            Msg::ReplyDiscard(id) => {
                self.reply_edits.remove(&id);
                if let Err(e) = crate::replies::discard(&self.app, &id) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::ReviewAgain(url) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::review::again(&app, &url).await.map(|w| w.id).map_err(|e| e.to_string()) }, |r| match r {
                    Ok(id) => Msg::Select(id),
                    Err(e) => Msg::Toast(e),
                });
            }
            Msg::ReviewSkip(url) => {
                return Task::done(Msg::Toast(match crate::review::skip_approval(&self.app, &url) {
                    Ok(()) => "Not approved: moved to History. Nothing was posted.".into(),
                    Err(e) => e.to_string(),
                }));
            }
            Msg::ReviewOk(url) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::review::ok_to_approve(&app, &url).await.map(|w| w.id).map_err(|e| e.to_string()) }, |r| match r {
                    Ok(id) => Msg::Select(id),
                    Err(e) => Msg::Toast(e),
                });
            }
            Msg::ReviewLocal(url) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::review_run::local(&app, &url).await.map_err(|e| e.to_string()) }, Msg::Done);
            }
            Msg::ReviewJenkins(url) => {
                if let Err(e) = crate::review_run::retry(&self.app, &url) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::JenkinsTest => {
                self.jenkins_test = None;
                let app = self.app.clone();
                return Task::perform(async move { crate::review_run::test(&app).await }, Msg::JenkinsTested);
            }
            Msg::JenkinsTested(r) => self.jenkins_test = Some(r),
            Msg::ReviewDismiss(url) => {
                if let Err(e) = crate::review::dismiss(&self.app, &url) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::ReviewPause(url) => {
                if let Err(e) = crate::review::pause(&self.app, &url) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::ReviewStop(url) => {
                if let Err(e) = crate::review::stop(&self.app, &url) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::ReviewResume(url) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::review::resume(&app, &url).await.map_err(|e| e.to_string()) }, Msg::Done);
            }
            Msg::JobMenu(j) => {
                self.menu_at = self.pointer;
                self.job_menu = j;
            }
            Msg::Pointer(p) => self.pointer = p,
            Msg::PanelGrab => self.panel_drag = Some((None, if self.item_tab.is_some() { self.pr_w } else { self.panel_w })),
            Msg::PanelMove(x) => {
                if let Some((start, w0)) = self.panel_drag.as_mut() {
                    let x0 = *start.get_or_insert(x);
                    let w = panel_width(*w0 + (x0 - x), *w0, self.win_w);
                    if self.item_tab.is_some() { self.pr_w = w } else { self.panel_w = w }
                }
            }
            Msg::PanelDrop => {
                if self.panel_drag.take().is_some() {
                    self.save_ui();
                }
            }
            Msg::Resized(size) => {
                self.win_w = size.width;
                self.win_size = size;
                // Once the dragging stops, not at every step of it.
                return Task::perform(async { tokio::time::sleep(std::time::Duration::from_millis(600)).await }, move |()| Msg::KeepSize(size));
            }
            Msg::KeepSize(size) => {
                if size == self.win_size {
                    self.save_ui();
                }
            }
            Msg::RenameJobChat(w) => {
                self.job_menu = None;
                return self.select(w).chain(Task::done(Msg::EditTitle(true)));
            }
            Msg::PinJob(id, on) => {
                self.job_menu = None;
                if let Err(e) = crate::crew::set_pinned(&self.app, &id, on) {
                    return Task::done(Msg::Toast(e.to_string()));
                }
            }
            Msg::Dropped(path) => {
                let chat_open = self.chat_shown();
                if chat_open {
                    self.attach_files(Field::Composer, &[path]);
                } else if self.page == Page::Crew && self.crew_tab == CrewTab::Board {
                    self.attach_files(Field::JobPrompt, &[path]);
                }
            }
            Msg::Paste(f) => {
                if let Some(paths) = clip::files(&self.app.data) {
                    self.attach_files(f, &paths);
                    return Task::none();
                }
                return iced::clipboard::read().map(move |t| Msg::Pasted(f, t));
            }
            Msg::Pasted(f, Some(t)) => match crate::uploads::file_urls(&t) {
                Some(paths) => self.attach_files(f, &paths),
                None => self.field(f).perform(text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(t)))),
            },
            Msg::Pasted(_, None) => {}
            Msg::BudgetAct(id, act) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::budget::act(&app, &id, act).await.map_err(|e| e.to_string()) }, Msg::BudgetDone);
            }
            Msg::JobBudgetAct(id, act) => {
                let app = self.app.clone();
                return Task::perform(async move { crate::budget::act_job(&app, &id, act).await.map_err(|e| e.to_string()) }, Msg::BudgetDone);
            }
            Msg::BudgetDone(Ok(())) => {}
            Msg::BudgetDone(Err(e)) => return Task::done(Msg::Toast(e)),
            m @ (Msg::ShowHire
            | Msg::HireName(_)
            | Msg::HireRandomName
            | Msg::HireGender(_)
            | Msg::HireLook
            | Msg::NewLook(_)
            | Msg::DoneRange(_)
            | Msg::CrewFolderEdit
            | Msg::CrewFolderInput(_)
            | Msg::CrewFolderSave
            | Msg::CrewFolderCancel
            | Msg::CharEdit(_)
            | Msg::CharAsk(_)
            | Msg::CharSuggest
            | Msg::CharSuggested(_)
            | Msg::CharApply
            | Msg::HirePreset(_)
            | Msg::HireTrait(..)
            | Msg::HireModel(_)
            | Msg::HireMode(_)
            | Msg::Hire
            | Msg::Hired(_)
            | Msg::OpenCrew(_)
            | Msg::OpenCrewBoard(_)
            | Msg::CrewTab(_)
            | Msg::JobTitle(_)
            | Msg::JobAccount(_)
            | Msg::JobEffort(_)
            | Msg::CrewAccount(_)
            | Msg::JobPrompt(_)
            | Msg::JobDialog(_)
            | Msg::JobPin(_)
            | Msg::JobBudget(_)
            | Msg::CrewBudgetEdit
            | Msg::CrewBudgetJob(_)
            | Msg::CrewBudgetDay(_)
            | Msg::CrewBudgetSave
            | Msg::CrewBudgetCancel
            | Msg::JobJira(_)
            | Msg::JobWorktree(_)
            | Msg::CrewWorktree(_)
            | Msg::RemoveTree(..)
            | Msg::RemoveTreeCancel
            | Msg::TreeRemoved(_)
            | Msg::JobJiraProject(_)
            | Msg::JobJiraDefault
            | Msg::AddJob
            | Msg::Feedback(..)
            | Msg::SendBack(_)
            | Msg::DeleteJob(_)
            | Msg::AskStopJob(_)
            | Msg::OpenJob(_)
            | Msg::AskReport
            | Msg::AskFire
            | Msg::CancelFire
            | Msg::Handover(_)
            | Msg::LetGo
            | Msg::ShowTeam
            | Msg::TeamFilter(_)
            | Msg::ToggleArchived
            | Msg::HireBrief(_)
            | Msg::SuggestCharacter
            | Msg::Suggested(_)
            | Msg::ShowMemory(_)) => return self.crew_update(m),
            Msg::Focus(f) => {
                // Back at the window after a while: the update offered is
                // checked again, so the button names the newest release.
                let check = if f && self.last_check.elapsed() > Duration::from_secs(10 * 60) { self.update(Msg::CheckUpdate) } else { Task::none() };
                if !f {
                    // Leaving the window: keep the unsent text if awak is quit.
                    self.save_ui();
                }
                self.focused = f;
                if f
                    && let Some(id) = self.selected.clone() {
                        ops::seen(&self.app, &id);
                    }
                return check;
            }
            Msg::Tick => {
                self.frame = self.frame.wrapping_add(1);
                let now = Instant::now();
                self.toasts.retain(|t| t.sticky || t.until > now);
                return self.restart_if_idle();
            }
            Msg::Toast(body) => return self.notify(None, "awak".into(), body, false),
            // Handled before (update).
            Msg::NavBack | Msg::NavForward => {}
            Msg::LinkOpen(url) => return self.open_link(url),
            Msg::ItemShow(url) => {
                let Some(item) = crate::items::Item::parse(&url, &self.item_sites()) else { return Task::none() };
                let url = item.url();
                if !self.item_tabs.contains(&url) {
                    self.item_tabs.push(url.clone());
                }
                self.item_tab = Some(url.clone());
                self.outputs_open = true;
                self.prompts_open = false;
                self.routine_open = false;
                let read = match item {
                    crate::items::Item::Pr { .. } => !matches!(self.pr_info.get(&url), Some(Ok(_))),
                    crate::items::Item::Issue { .. } => !matches!(self.issue_info.get(&url), Some(Ok(_))),
                    crate::items::Item::Ticket { .. } => !matches!(self.ticket_info.get(&url), Some(Ok(_))),
                    // Changes by the minute: always as it is now.
                    crate::items::Item::Jenkins { .. } => true,
                };
                if read {
                    return self.item_read(url);
                }
            }
            Msg::IssueInfo(url, r) => {
                self.issue_info.insert(url, r);
            }
            Msg::TicketInfo(url, r) => {
                self.ticket_info.insert(url, r);
            }
            Msg::JenkinsInfo(url, r) => {
                let running = match r {
                    Err(m) if matches!(self.jenkins_info.get(&url), Some(Ok(_))) => {
                        self.jenkins_stale.insert(url.clone(), format!("Not up to date: {}", m.message));
                        matches!(self.jenkins_info.get(&url), Some(Ok(p)) if p.running())
                    }
                    r => {
                        self.jenkins_stale.remove(&url);
                        let running = r.as_ref().is_ok_and(|p| p.running());
                        self.jenkins_info.insert(url.clone(), r);
                        running
                    }
                };
                if running {
                    let turn = self.jenkins_turn.entry(url.clone()).or_default();
                    *turn += 1;
                    let turn = *turn;
                    return Task::perform(async { tokio::time::sleep(Duration::from_secs(5)).await }, move |_| Msg::JenkinsPoll(url.clone(), turn));
                }
            }
            Msg::JenkinsPoll(url, turn) => {
                if self.jenkins_turn.get(&url) != Some(&turn) {
                    return Task::none();
                }
                let open = self.item_tabs.contains(&url) || self.panels.values().any(|p| p.tabs.contains(&url));
                if self.outputs_open && self.panel_shown() && self.item_tab.as_deref() == Some(url.as_str()) {
                    return self.item_read(url);
                }
                // Not on the screen now: looked at again when it is.
                if open {
                    return Task::perform(async { tokio::time::sleep(Duration::from_secs(5)).await }, move |_| Msg::JenkinsPoll(url.clone(), turn));
                }
            }
            Msg::JenkinsMore(url) => {
                self.jenkins_more.insert(url.clone());
                return self.item_read(url);
            }
            Msg::JenkinsAskStop(url) => self.jenkins_stop = Some(url),
            Msg::JenkinsStop(url, yes) => {
                self.jenkins_stop = None;
                if yes && let Some(crate::items::Item::Jenkins { job, number: Some(n) }) = crate::items::Item::parse(&url, &self.item_sites()) {
                    let app = self.app.clone();
                    return Task::perform(async move { crate::jenkins_page::stop(&app, &job, n).await.map_err(|m| m.message) }, move |r| Msg::JenkinsStopped(url.clone(), r));
                }
            }
            Msg::JenkinsStopped(url, r) => match r {
                Ok(()) => return self.item_read(url),
                Err(e) => return Task::done(Msg::Toast(e)),
            },
            Msg::JenkinsSettings => {
                let t = self.update(Msg::ShowSettings);
                self.settings_tab = "accounts";
                return t;
            }
            Msg::AllComments(url) => {
                self.all_comments.insert(url);
            }
            Msg::JiraEnv(st) => self.jira_env = Some(st),
            Msg::JiraTest => {
                self.jira_test = Some(Ok("Testing…".into()));
                let app = self.app.clone();
                return Task::perform(async move { crate::jira::myself(&app).await }, Msg::JiraTested);
            }
            Msg::JiraTested(r) => {
                self.jira_test = Some(r);
                self.jira_env = crate::jira::env_cached().map(|e| e.1);
                // Tickets that could not be read: read again when shown.
                self.ticket_info.retain(|_, r| r.is_ok());
            }
            Msg::JiraSettings => {
                let t = self.update(Msg::ShowSettings);
                self.settings_tab = "jira";
                return t;
            }
            Msg::PrInfo(url, r) => {
                let files = match &r {
                    Ok(p) if !matches!(self.pr_files.get(&pr_key(p)), Some(Ok(_))) => Some(p.clone()),
                    _ => None,
                };
                self.pr_info.insert(url, r);
                if let Some(p) = files {
                    let app = self.app.clone();
                    let key = pr_key(&p);
                    self.pr_files.remove(&key);
                    return Task::perform(async move { crate::prs::files(&app, &p.repo, p.number).await.map_err(|e| format!("{e:#}")) }, move |r| Msg::PrFiles(key.clone(), r));
                }
            }
            Msg::ItemTab(t) => self.item_tab = t,
            Msg::PrFile(key, file) => {
                match file {
                    Some(f) => self.pr_file.insert(key, f),
                    None => self.pr_file.remove(&key),
                };
                return iced::widget::operation::snap_to(pr_view::pr_scroll_id(), iced::widget::scrollable::RelativeOffset::START);
            }
            Msg::ItemClose(url) => {
                self.item_tabs.retain(|u| *u != url);
                if self.item_tab.as_deref() == Some(url.as_str()) {
                    self.item_tab = self.item_tabs.last().cloned();
                }
            }
            Msg::ItemRefresh(url) => {
                self.all_comments.remove(&url);
                return self.item_read(url);
            }
            Msg::PrFiles(key, r) => {
                self.pr_files.insert(key, r);
            }
            Msg::PrFold(k) => {
                if !self.pr_toggled.remove(&k) {
                    self.pr_toggled.insert(k);
                }
            }
            Msg::PrFull(k) => {
                self.pr_full.insert(k);
            }
        }
        Task::none()
    }

    /// An item read (again): a pull request (then its files at that
    /// head), an issue, a ticket.
    fn item_read(&mut self, url: String) -> Task<Msg> {
        use crate::items::Item;
        let app = self.app.clone();
        match Item::parse(&url, &self.item_sites()) {
            Some(Item::Pr { repo, number }) => {
                self.pr_info.remove(&url);
                Task::perform(async move { crate::prs::pr(&app, &repo, number).await.map_err(|e| format!("{e:#}")) }, move |r| Msg::PrInfo(url.clone(), r))
            }
            Some(Item::Issue { repo, number }) => {
                self.issue_info.remove(&url);
                Task::perform(async move { crate::items::issue(&app, &repo, number).await.map_err(|e| format!("{e:#}")) }, move |r| Msg::IssueInfo(url.clone(), r))
            }
            Some(Item::Ticket { site, key }) => {
                self.ticket_info.remove(&url);
                Task::perform(async move { crate::jira::ticket(&app, &site, &key).await }, move |r| Msg::TicketInfo(url.clone(), r))
            }
            // What was read before stays until the new one is there.
            Some(Item::Jenkins { job, number }) => {
                let more = self.jenkins_more.contains(&url);
                let size = match self.jenkins_info.get(&url) {
                    Some(Ok(crate::jenkins_page::Page::Run(r))) => r.log_size,
                    _ => 0,
                };
                Task::perform(async move { crate::jenkins_page::read(&app, &job, number, more, size).await }, move |r| Msg::JenkinsInfo(url.clone(), r))
            }
            None => Task::none(),
        }
    }

    /// Whether the page is a chat: its own page, or a crew member's.
    pub(crate) fn chat_shown(&self) -> bool {
        self.page == Page::Workspace || (self.page == Page::Crew && self.crew_tab == CrewTab::Chat)
    }

    /// Whether that chat has its side panel: not the chat of a crew member
    /// who was let go, which is only to read.
    fn panel_shown(&self) -> bool {
        let gone = || self.crews.iter().any(|c| self.crew_sel.as_ref() == Some(&c.id) && !c.active());
        self.chat_shown() && !(self.page == Page::Crew && gone())
    }

    /// Where a link is known to be a ticket or a Jenkins run.
    pub(crate) fn item_sites(&self) -> Vec<String> {
        let mut out = self.jira_sites();
        out.extend(crate::jenkins_page::roots(&self.app.settings(), crate::jenkins::env_status().as_ref()));
        out
    }

    /// The Jira sites links may be on: the chat's, and the one in Settings.
    pub(crate) fn jira_sites(&self) -> Vec<String> {
        let mut out: Vec<String> = self.current_log().map(|l| l.outputs.jira.clone()).unwrap_or_default();
        out.extend(self.settings_jira_site());
        out
    }

    /// The site bare ticket keys link to: the chat's, else Settings'.
    pub(crate) fn jira_site(&self) -> Option<String> {
        self.jira_sites().into_iter().next()
    }

    /// A pull request, issue or ticket link opens beside the chat
    /// (Settings: or in the browser); any other link outside awak.
    fn open_link(&mut self, url: String) -> Task<Msg> {
        let item = crate::items::Item::parse(&url, &self.item_sites()).is_some();
        if item && !self.app.settings().items_in_browser && self.panel_shown() {
            return self.update(Msg::ItemShow(url));
        }
        // A file's path (rich.rs link_paths): opened in its app.
        let url = if url.starts_with("~/") { crate::ops::expand(&url) } else { url };
        let _ = open::that_detached(url);
        Task::none()
    }

    /// Shortcuts: Alt+↑/↓ switch workspace, Alt+U jump to the one that needs
    /// you, Ctrl/Cmd+N new work (the team board).
    /// Escape with no overlay open: closes the nearest confirmation,
    /// editor, panel or toast (one per press), or leaves the Hire page.
    fn escape(&mut self) -> Task<Msg> {
        if self.stop_confirm.take().is_some() {
            return Task::none();
        }
        if self.confirm_delete || self.confirm_clear || self.confirm_trust || self.restore_confirm || self.pb.confirm_delete {
            self.confirm_delete = false;
            self.confirm_clear = false;
            self.confirm_trust = false;
            self.restore_confirm = false;
            self.pb.confirm_delete = false;
            return Task::none();
        }
        if self.plugin_remove.take().is_some() || self.tree_confirm.take().is_some() {
            return Task::none();
        }
        if self.confirm_fire {
            return self.update(Msg::CancelFire);
        }
        if self.char_edit.is_some() {
            return self.update(Msg::CharEdit(false));
        }
        if self.crew_folder.is_some() {
            return self.update(Msg::CrewFolderCancel);
        }
        if self.crew_budget.is_some() {
            return self.update(Msg::CrewBudgetCancel);
        }
        if self.leaving.is_some() {
            return self.update(Msg::StayInSettings);
        }
        if self.page == Page::Hire {
            return self.update(Msg::Back);
        }
        let chat = self.chat_shown();
        if chat && self.routine_open {
            return self.update(Msg::ToggleRoutine);
        }
        if chat && self.prompts_open {
            return self.update(Msg::TogglePrompts);
        }
        if chat && self.outputs_open {
            return self.update(Msg::ToggleOutputs);
        }
        if !self.toasts.is_empty() {
            return self.update(Msg::DismissToast(self.toasts.len() - 1));
        }
        Task::none()
    }

    /// The message a permission shortcut sends for the chat shown, if it
    /// has an open request this window can answer.
    fn perm_key(&self, enter: bool, shift: bool) -> Option<Msg> {
        let chat = self.chat_shown();
        if !chat {
            return None;
        }
        let id = self.selected.as_ref()?;
        let w = self.workspaces.iter().find(|w| &w.id == id)?;
        let p = w.pending.iter().find(|p| p["terminal"] != true)?;
        let rid = p["request_id"].as_str()?.to_string();
        if !enter {
            return (p["tool_name"] != "AskUserQuestion").then(|| Msg::Perm(rid, "deny"));
        }
        if p["tool_name"] == "AskUserQuestion" {
            return (!shift).then_some(Msg::Answer(rid));
        }
        if shift {
            // Only where the card offers "Always allow".
            let offered = p["awak_rules"].as_array().is_some_and(|a| !a.is_empty()) || p["permission_suggestions"].as_array().is_some_and(|a| !a.is_empty());
            return offered.then_some(Msg::Perm(rid, "always"));
        }
        Some(Msg::Perm(rid, "allow"))
    }

    fn on_key(&mut self, e: keyboard::Event) -> Task<Msg> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = e else { return Task::none() };
        use keyboard::key::Named;
        // A one-line title box keeps its keys: the list's go through here.
        if !self.sugg.is_empty() && self.sugg_for == SuggFor::JobTitle {
            match key.as_ref() {
                keyboard::Key::Named(Named::ArrowDown) => return self.update(Msg::SuggMove(1)),
                keyboard::Key::Named(Named::ArrowUp) => return self.update(Msg::SuggMove(-1)),
                keyboard::Key::Named(Named::Tab) => return self.update(Msg::SuggPick(usize::MAX)),
                keyboard::Key::Named(Named::Escape) => {
                    self.sugg.clear();
                    return Task::none();
                }
                _ => {}
            }
        }
        if key == keyboard::Key::Named(Named::Escape) && !self.sugg.is_empty() && self.sugg_for == SuggFor::JobPrompt {
            return Task::none();
        }
        if key == keyboard::Key::Named(Named::Escape) && self.search.is_some() {
            self.search = None;
            return Task::none();
        }
        if modifiers.command() && key.as_ref() == keyboard::Key::Character("f") && self.page == Page::Workspace && self.selected.is_some() {
            return Task::done(Msg::SearchOpen);
        }
        if key == keyboard::Key::Named(Named::Escape) {
            // The overlays first, all at once, as before.
            let menu_open = self.current_log().is_some_and(|l| l.menu.is_some() || !l.selecting.is_empty());
            if self.job_dialog || self.job_menu.is_some() || self.title_edit || menu_open {
                self.job_dialog = false;
                self.job_menu = None;
                self.title_edit = false;
                if let Some(log) = self.current_log_mut() {
                    log.menu = None;
                    log.selecting.clear();
                }
                return Task::none();
            }
            // Else the nearest open thing, one per press.
            return self.escape();
        }
        // Tab and Shift+Tab: from one field or button to the next.
        if key == keyboard::Key::Named(Named::Tab) && !modifiers.command() && !modifiers.alt() {
            return if modifiers.shift() { iced::widget::operation::focus_previous() } else { iced::widget::operation::focus_next() };
        }
        // The open permission request or question of the chat shown:
        // Cmd/Ctrl+Enter allows (or answers), with Shift always allows,
        // Cmd/Ctrl+Backspace denies. A text box that has the keys (the
        // message box, a typed answer) keeps them: only keys no box took
        // come here.
        if modifiers.command() {
            let enter = key == keyboard::Key::Named(Named::Enter);
            let back = key == keyboard::Key::Named(Named::Backspace);
            if (enter || back) && let Some(m) = self.perm_key(enter, modifiers.shift()) {
                return self.update(m);
            }
        }
        // Cmd/Ctrl+[ and ]: back and forward.
        if modifiers.command() {
            match key.as_ref() {
                keyboard::Key::Character("[") => return self.update(Msg::NavBack),
                keyboard::Key::Character("]") => return self.update(Msg::NavForward),
                _ => {}
            }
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
        // Ctrl/Cmd+N: new work is a crew job, on the team board.
        if modifiers.command() && key.as_ref() == keyboard::Key::Character("n") {
            return Task::done(if self.crews.is_empty() { Msg::ShowHire } else { Msg::ShowTeam });
        }
        if modifiers.command() && key.as_ref() == keyboard::Key::Character(",") {
            return Task::done(Msg::ShowSettings);
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Msg> {
        let mut subs = vec![
            Subscription::run_with(Bus(self.app.clone()), bus_stream),
            Subscription::run_with(control::Channel(self.app.clone()), control::stream),
            keyboard::listen().map(Msg::Keyboard),
            event::listen_with(|e, _, _| match e {
                iced::Event::Window(window::Event::Focused) => Some(Msg::Focus(true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Msg::Focus(false)),
                iced::Event::Window(window::Event::FileDropped(p)) => Some(Msg::Dropped(p)),
                iced::Event::Window(window::Event::Opened { size, .. }) => Some(Msg::Opened(size.width)),
                iced::Event::Window(window::Event::Resized(size)) => Some(Msg::Resized(size)),
                _ => None,
            }),
        ];
        // Dragging the side panel's edge: the pointer, wherever it goes.
        if self.panel_drag.is_some() {
            subs.push(event::listen_with(|e, _, _| match e {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => Some(Msg::PanelMove(position.x)),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => Some(Msg::PanelDrop),
                _ => None,
            }));
        }
        subs.push(iced::time::every(Duration::from_secs(3600)).map(|_| Msg::CheckUpdate));
        // Plan usage windows reset on the clock: redrawn each minute, so a
        // passed reset shows as 0% without waiting for something to happen.
        subs.push(iced::time::every(Duration::from_secs(60)).map(|_| Msg::Tick));
        // Toasts expire, and running jobs show a spinner and elapsed time;
        // nothing ticks when idle.
        let running = self.jobs.iter().any(|j| j.column == crate::crew::Column::Doing);
        let waiting_to_restart = self.restart_when_idle && matches!(self.update, Update::Ready(_));
        let switching = self.workspaces.iter().any(|w| w.moving_to.is_some());
        let updating = matches!(self.update, Update::Installing(_));
        if !self.toasts.is_empty() || running || waiting_to_restart || switching || updating {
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
            effort: None,
            permission_mode: "default".into(),
            session_id: Some("s".into()),
            status,
            unread,
            preview: preview.into(),
            activity: activity.into(),
            pending: vec![],
            branch: Some("main".into()),
            api_usd: 0.42,
            oneshot: false,
            persona: String::new(),
            crew: None,
            job: None,
            account: None,
            context_tokens: 0, archived: false, review: false, ask_trust: false, moving_to: None, brief: None, chrome: false, chat_view: false, team_stale: false, waiting_for: None, watching: None, limit_paused: false, roams: None, models_left: Default::default(), budget_pause: None, mcp_issues: vec![], mcp_dismissed: vec![], problem: None, remote_control: false, remote_url: None, remote_name: None, remote_old: vec![], trusted: false, allow: vec![],
            tokens_in: 0,
            tokens_out: 0,
            tokens_cached: 0,
            tokens_cache_write: 0,
            last_model: String::new(),
            compacted_away: 0,
            saved_compact: 0,
            saved_compact_usd: 0.0,
            saved_model_usd: 0.0,
            search_calls: 0,
            grep_calls: 0,
            created_at: now,
            updated_at: now,
        };
        let mut api = ws("a1", "api", Kind::Chat, Status::Waiting, 0, "", "Writing src/cart.rs");
        api.pending = vec![json!({"request_id": "r1", "tool_name": "Write", "description": "src/cart.rs",
            "input": {"file_path": "/home/dev/projects/shop/src/cart.rs", "content": "fn main() {}"},
            "permission_suggestions": [{"type": "setMode", "mode": "acceptEdits"}]})];
        let question = json!({"request_id": "r2", "tool_name": "AskUserQuestion", "description": "",
            "input": {"questions": [
                {"question": "Which database should the cart use?", "options": [
                    {"label": "Postgres", "description": "Same as the orders service"}, {"label": "SQLite"}]},
                {"question": "Which checks should run before merging?", "multiSelect": true, "options": [
                    {"label": "Lint"}, {"label": "Unit tests"}, {"label": "End-to-end"}]}]},
            "permission_suggestions": []});
        let mut reviewer = ws("b2", "reviewer", Kind::Chat, Status::Waiting, 2, "The diff looks good. Two small notes on error handling.", "");
        reviewer.pending = vec![question.clone()];
        std::fs::write(dir.join("logs/b2.jsonl"), format!("{}\n{}\n",
            json!({"type": "awak_user", "text": "Plan the cart storage and the merge checks."}),
            json!({"type": "awak_perm", "request": question}))).unwrap();
        // Crew: Rina (jobs in every column) and Kai (none yet).
        let desk = |id: &str, name: &str, crew: &str| Workspace { crew: Some(crew.into()), ..ws(id, name, Kind::Chat, Status::Idle, 0, "", "") };
        let worker = Workspace {
            crew: Some("c1".into()),
            job: Some("j2".into()),
            oneshot: true,
            ..ws("g7", "rina-job", Kind::Chat, Status::Working, 0, "", "Using Edit")
        };
        let at = |h: i64| (now - chrono::Duration::hours(h)).to_rfc3339();
        std::fs::write(dir.join("crews.json"), json!([
            {"id": "c1", "name": "Rina", "gender": "female", "preset": "Professional",
             "traits": {"verbosity": 4, "formality": 9, "warmth": 4, "directness": 6, "humor": 0, "updates": 5},
             "cwd": "/home/dev/projects/shop", "model": null, "permission_mode": "default", "desk": "f6", "created_at": at(48)},
            {"id": "c2", "name": "Kai", "gender": "nonbinary", "preset": "Straight shooter",
             "traits": {"verbosity": 2, "formality": 4, "warmth": 3, "directness": 9, "humor": 1, "updates": 3},
             "cwd": "/home/dev/projects/shop-api", "model": null, "permission_mode": "default", "desk": "h8", "created_at": at(24)},
            {"id": "c3", "name": "Leo", "gender": "male", "preset": "Cheerful",
             "traits": {"verbosity": 5, "formality": 2, "warmth": 9, "directness": 4, "humor": 7, "updates": 6},
             "cwd": "/home/dev/projects/shop", "model": null, "permission_mode": "auto", "desk": "i9", "created_at": at(200),
             "archived_at": at(30), "brief": "Quick prototypes of checkout ideas"}
        ]).to_string()).unwrap();
        std::fs::write(dir.join("logs/g7.jsonl"), format!("{}\n", json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "x1", "name": "Edit", "input": {"file_path": "/home/dev/projects/shop/tests/cart.rs", "old_string": "a", "new_string": "b"}}]}}))).unwrap();
        std::fs::write(dir.join("jobs.json"), json!([
            {"id": "j1", "crew": "c1", "title": "Add rate limiting to the cart API", "prompt": "Limit each client to 60 requests a minute on /cart endpoints.", "column": "backlog", "created_at": at(2)},
            {"id": "j2", "crew": "c1", "title": "Write tests for the discount field", "prompt": "Cover 0%, 50% and 100% discounts.", "column": "doing", "worker": "g7", "created_at": at(3), "started_at": at(1)},
            {"id": "j3", "crew": "c1", "title": "Update the README for discounts", "prompt": "Document the discount field.", "column": "done", "result": "Added a Discounts section to the README with an example request and the 0-100 range. Please check the wording of the limits paragraph.", "created_at": at(5), "started_at": at(4), "finished_at": at(1)},
            {"id": "j5", "crew": "c3", "title": "Prototype one-click checkout", "prompt": "A rough version behind a flag.", "column": "done", "result": "Added a one-click checkout behind ONE_CLICK=1. Rough: no tests yet.", "notes": [], "created_at": at(60), "started_at": at(59), "finished_at": at(58)},
            {"id": "j4", "crew": "c1", "title": "Fix the flaky timezone test", "prompt": "parse_date fails around midnight UTC.", "column": "done", "result": "parse_date used local time; it now uses UTC. Ran the suite 50 times, no failures.", "created_at": at(30), "started_at": at(29), "finished_at": at(28)}
        ]).to_string()).unwrap();
        std::fs::create_dir_all(dir.join("crew/c1")).unwrap();
        std::fs::write(dir.join("crew/c1/MEMORY.md"), "# Rina's memory\n\n- The user prefers small commits with tests.\n- Discounts are whole percentages, 0 to 100.\n\n## Notes from jobs\n- parse_date must use UTC (flaky test, fixed).\n").unwrap();
        let list = vec![
            desk("f6", "rina", "c1"),
            worker,
            desk("h8", "kai", "c2"),
            desk("i9", "leo", "c3"),
            api,
            reviewer,
            // The inbox (the Concierge), on Remote Control.
            ws("c3", crate::review::INBOX_CHAT, Kind::Terminal, Status::Working, 0, "", "Checking Slack and Teams"),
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
            Some(crate::app::Usage { five_hour: Some((0.12, now + 7200)), seven_day: Some((0.42, now + 300_000)), ..Default::default() });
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
        shot_sized(gui, out, name, 800.0);
    }

    /// A taller window, for long pages (the simulator cannot scroll).
    fn shot_sized(gui: &Gui, out: &std::path::Path, name: &str, height: f32) {
        let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, height), gui.view());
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
        let app = sample_app(&crate::test_dir().join("awak-dup-test"));
        let mut rx = app.tx.subscribe();
        let (mut gui, _) = Gui::new(app.clone());
        app.record("d4", json!({"type": "awak_user", "text": "Add a discount field to the cart"}));
        let _ = gui.select("d4".into());
        assert_eq!(user_items(&gui, "d4"), 1);
        while let Ok(out) = rx.try_recv() {
            let _ = gui.update(Msg::Bus(out));
        }
        assert_eq!(user_items(&gui, "d4"), 1, "the live copy of a loaded event was added again");
        app.record("d4", json!({"type": "awak_user", "text": "second"}));
        while let Ok(out) = rx.try_recv() {
            let _ = gui.update(Msg::Bus(out));
        }
        assert_eq!(user_items(&gui, "d4"), 2, "a new event was dropped");
    }

    fn app_rc(gui: &mut Gui, id: &str) {
        gui.app.update(id, |w| w.remote_url = Some("https://claude.ai/code/session_01TXpgbm9d9PEKEMDc1M716G".into()));
        gui.workspaces = gui.app.list();
    }

    fn subagent2_events() -> Vec<serde_json::Value> {
        include_str!("testdata/subagent2.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn subagent_events() -> Vec<serde_json::Value> {
        include_str!("testdata/subagent.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// A real stream with an Explore sub-agent: its steps go in its card,
    /// not the main chat, and the card follows its status.
    #[test]
    fn subagents_nest() {
        let log = ChatLog::from_events(&subagent_events());
        let agents: Vec<&str> = log.items.iter().filter_map(|i| if let log::Item::Agent { id } = i { Some(id.as_str()) } else { None }).collect();
        assert_eq!(agents.len(), 1);
        let s = &log.subs[agents[0]];
        assert_eq!((s.kind.as_str(), s.desc.as_str(), s.status.as_str()), ("Explore", "List files in current folder", "completed"));
        assert_eq!(s.uses, 3);
        let tools: Vec<&str> = s.items.iter().filter_map(|i| if let log::Item::Tool { name, result, .. } = i { assert!(result.is_some(), "{name} has its result"); Some(name.as_str()) } else { None }).collect();
        assert_eq!(tools, ["Bash", "Bash", "SubagentHandback"]);
        assert!(!log.items.iter().any(|i| matches!(i, log::Item::Tool { name, .. } if name == "Bash")), "no sub-agent step in the main chat");
        assert!(!log.sub_open(agents[0]), "a finished sub-agent starts folded");
    }

    /// A sub-agent that starts its own (real recording, two levels): the
    /// inner one nests in the outer card, with its progress lines as steps.
    #[test]
    fn subagent_of_a_subagent() {
        let evs: Vec<serde_json::Value> = include_str!("testdata/subagent2.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let log = ChatLog::from_events(&evs);
        let top: Vec<&str> = log.items.iter().filter_map(|i| if let log::Item::Agent { id } = i { Some(id.as_str()) } else { None }).collect();
        assert_eq!(top.len(), 1, "one card in the main chat");
        let outer = &log.subs[top[0]];
        let inner: Vec<&str> = outer.items.iter().filter_map(|i| if let log::Item::Agent { id } = i { Some(id.as_str()) } else { None }).collect();
        assert_eq!(inner.len(), 1, "the inner agent's card is inside the outer one");
        let i = &log.subs[inner[0]];
        assert_eq!((i.kind.as_str(), i.status.as_str()), ("Explore", "completed"));
        assert!(i.history.iter().any(|h| h.starts_with("Running Count regular files")), "{:?}", i.history);
        assert_eq!(outer.status, "completed");
    }

    /// A message is queued until Claude takes it, and not delivered if
    /// Claude stops first; older messages (no id) count as taken.
    #[test]
    fn queued_messages() {
        // (text, state) in the chat, then the ones waiting below it.
        let q = |log: &ChatLog| -> (Vec<(String, log::Queue)>, Vec<String>) {
            let users = |items: Vec<&log::Item>| items.into_iter().filter_map(|i| if let log::Item::User { text, queue, .. } = i { Some((text.clone(), *queue)) } else { None }).collect::<Vec<_>>();
            (users(log.items.iter().collect()), users(log.pending.iter().map(|(_, i)| i).collect()).into_iter().map(|(t, _)| t).collect())
        };
        let s = |t: &str, q| (t.to_string(), q);
        let user = |t: &str, u: Option<&str>| json!({"type": "awak_user", "text": t, "uuid": u});
        let mut log = ChatLog::from_events(&[json!({"type": "awak_user", "text": "an old message"}), user("first", Some("u1")), user("second", Some("u2"))]);
        assert_eq!(q(&log), (vec![s("an old message", log::Queue::Old)], vec!["first".into(), "second".into()]));
        log.push(&json!({"type": "awak_taken", "uuid": "u1"}));
        log.push(&json!({"type": "result", "result": "1 2 3", "is_error": false}));
        log.push(&json!({"type": "awak_taken", "uuid": "u2"}));
        assert_eq!(q(&log).0, [s("an old message", log::Queue::Old), s("first", log::Queue::Taken), s("second", log::Queue::Taken)]);
        assert!(matches!(log.items[2], log::Item::Result { .. }), "the second joins the chat after the first reply, where Claude took it");
        log.push(&user("third", Some("u3")));
        log.push(&json!({"type": "awak_exit", "ok": true}));
        assert_eq!(q(&log).1, ["third"], "Claude stopped before taking it: it still waits (awak sends it again)");
        log.push(&json!({"type": "awak_unqueued", "uuid": "u3"}));
        assert!(log.pending.is_empty(), "taken back to edit");
        log.push(&json!({"type": "awak_taken", "uuid": "unknown"}));
    }

    /// A file pasted after some text starts a line of its own; ✕ on its
    /// thumbnail takes it out of the message, and the text stays.
    #[test]
    fn pasted_file_and_unattach() {
        let app = sample_app(&crate::test_dir().join("awak-unattach-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("a1".into()));
        gui.composer = text_editor::Content::with_text("how do I start the run? ");
        gui.composer.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        let shot = crate::uploads::save(&app.data, "pasted.png", b"png").unwrap();
        gui.attach_files(Field::Composer, std::slice::from_ref(&shot));
        let typed = gui.composer.text();
        assert!(typed.starts_with("how do I start the run? \n") && typed.contains(&shot.display().to_string()), "{typed:?}");
        assert_eq!(crate::uploads::attachments(&typed).1, std::slice::from_ref(&shot));
        let _ = gui.update(Msg::Unattach(shot));
        assert_eq!(gui.composer.text().trim_end(), "how do I start the run?");
    }

    /// A running job's card keeps its height as its steps change (short or
    /// long lines, two or three of them): the buttons under it do not move,
    /// so a click lands where it was aimed.
    #[test]
    fn running_card_keeps_its_height() {
        let app = sample_app(&crate::test_dir().join("awak-cardheight-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        let stop_at = |gui: &Gui| {
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 1000.0), gui.view());
            let t = sim.find("Stop and remove…").expect("the Stop and remove button");
            t.visible_bounds().expect("on screen").y
        };
        gui.steps.insert("g7".into(), vec!["Bash: ls".into(), "Read: src/cart.rs".into()]);
        let short = stop_at(&gui);
        gui.steps.insert("g7".into(), vec![
            "Bash: S=~/.claude/skills/ci-job; cd /Users/me/projects; gh api 'repos/acme/shop-app/branches?per_page=100'".into(),
            "Bash: gh repo view acme/mobile-ci-jobs --json description,defaultBranchRef,visibility".into(),
            "Bash: gh api 'repos/acme/shop-app/contents/Jenkinsfile' --jq '.content' | base64 -d | head -200".into(),
        ]);
        assert_eq!(stop_at(&gui), short, "the buttons moved");
    }

    /// The new-job form completes /commands like the message box: in the
    /// title (Enter picks, it does not add the job yet) and in the
    /// instructions, from the crew member's folder.
    #[test]
    fn job_form_completes() {
        let app = sample_app(&crate::test_dir().join("awak-jobcomplete-test"));
        crate::complete::learn(&app, "/home/dev/projects/shop", vec!["code-review".into(), "compact".into(), "security-review".into()]);
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        let jobs_before = app.jobs.lock().unwrap().len();
        let _ = gui.update(Msg::JobTitle("/code".into()));
        assert_eq!((gui.sugg_for, gui.sugg.first().map(String::as_str)), (SuggFor::JobTitle, Some("/code-review")));
        let _ = gui.update(Msg::AddJob);
        assert_eq!(gui.job_title, "/code-review ", "Enter picked the suggestion");
        assert_eq!(app.jobs.lock().unwrap().len(), jobs_before, "and did not add the job");
        assert!(gui.sugg.is_empty());

        let _ = gui.update(Msg::JobDialog(true));
        for c in "/comp".chars() {
            let _ = gui.update(Msg::JobPrompt(text_editor::Action::Edit(text_editor::Edit::Insert(c))));
        }
        assert_eq!((gui.sugg_for, gui.sugg.first().map(String::as_str)), (SuggFor::JobPrompt, Some("/compact")));
        let _ = gui.update(Msg::SuggPick(usize::MAX));
        assert_eq!(gui.job_prompt.text().trim_end(), "/compact");
    }

    /// "Pin to sidebar" on the new-job form: the job starts pinned; off,
    /// it does not.
    #[test]
    fn new_job_can_start_pinned() {
        // Adding a job may start it (a task on the runtime).
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _in = rt.enter();
        let app = sample_app(&crate::test_dir().join("awak-pinnew-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::OpenCrew("c2".into()));
        let pinned = |gui: &Gui, t: &str| gui.app.jobs.lock().unwrap().iter().find(|j| j.title == t).map(|j| j.pinned);
        let _ = gui.update(Msg::JobPin(true));
        let _ = gui.update(Msg::JobTitle("Pinned from the start".into()));
        let _ = gui.update(Msg::AddJob);
        assert_eq!(pinned(&gui, "Pinned from the start"), Some(true));
        assert!(gui.job_pin, "the choice stays for the next job");
        let _ = gui.update(Msg::JobPin(false));
        let _ = gui.update(Msg::JobTitle("Not pinned".into()));
        let _ = gui.update(Msg::AddJob);
        assert_eq!(pinned(&gui, "Not pinned"), Some(false));
    }

    /// A right click on a job in the sidebar opens its menu; Unpin closes
    /// it; Rename… opens the job's chat with its title to edit.
    #[test]
    fn job_menu_in_the_sidebar() {
        let app = sample_app(&crate::test_dir().join("awak-jobmenu-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::PinJob("j2".into(), true));
        let _ = gui.update(Msg::JobMenu(Some("j2".into())));
        assert_eq!(gui.job_menu.as_deref(), Some("j2"));
        let _ = gui.update(Msg::PinJob("j2".into(), false));
        assert!(gui.job_menu.is_none() && !app.jobs.lock().unwrap().iter().find(|j| j.id == "j2").unwrap().pinned);
        let _ = gui.update(Msg::JobMenu(Some("j2".into())));
        let t = gui.update(Msg::RenameJobChat("g7".into()));
        drop(t);
        assert_eq!(gui.selected.as_deref(), Some("g7"));
        assert!(gui.job_menu.is_none());
    }

    /// A click on a chat's title edits it in place: a job's chat renames
    /// its job, another chat itself; Esc cancels.
    #[test]
    fn rename_from_the_title() {
        let app = sample_app(&crate::test_dir().join("awak-title-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("g7".into()));
        let before = gui.ws_title(&app.get("g7").unwrap());
        let _ = gui.update(Msg::EditTitle(true));
        assert!(gui.title_edit);
        assert_eq!(gui.rename, before, "starts from the title");
        let _ = gui.update(Msg::RenameInput("Discount field tests".into()));
        let _ = gui.update(Msg::RenameSave);
        assert!(!gui.title_edit);
        assert_eq!(app.jobs.lock().unwrap().iter().find(|j| j.id == "j2").unwrap().title, "Discount field tests", "the job renamed");

        let _ = gui.update(Msg::Select("a1".into()));
        let _ = gui.update(Msg::EditTitle(true));
        let _ = gui.update(Msg::RenameInput("checkout-api".into()));
        let _ = gui.update(Msg::RenameSave);
        assert_eq!(app.get("a1").unwrap().name, "checkout-api");
        let _ = gui.update(Msg::EditTitle(true));
        let _ = gui.update(Msg::RenameInput("never saved".into()));
        let _ = gui.update(Msg::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }));
        assert!(!gui.title_edit);
        assert_eq!(app.get("a1").unwrap().name, "checkout-api", "Esc keeps the old name");
    }

    /// The window's side of `awak mcp-control`: what is on screen, going to
    /// pages, typing, a plugin button, a screenshot's PNG.
    #[test]
    fn control_requests() {
        let app = sample_app(&crate::test_dir().join("awak-control-gui-test"));
        let (mut gui, _) = Gui::new(app);
        let ask = |gui: &mut Gui, call: serde_json::Value| {
            let (r, mut rx) = control::Req::new(call);
            let _ = gui.update(Msg::Control(r));
            rx.try_recv()
        };
        let st = ask(&mut gui, json!({"do": "state"})).unwrap().unwrap();
        assert_eq!(st["page"], "workspace");
        assert!(ask(&mut gui, json!({"do": "compose", "text": "hi"})).unwrap().is_err(), "no workspace open yet");

        let st = ask(&mut gui, json!({"do": "navigate", "to": "workspace", "workspace": "api"})).unwrap().unwrap();
        assert_eq!((st["page"].as_str(), st["workspace"]["name"].as_str()), (Some("workspace"), Some("api")));
        ask(&mut gui, json!({"do": "compose", "text": "/rev"})).unwrap().unwrap();
        assert_eq!(gui.composer.text().trim_end(), "/rev");
        assert_eq!(ask(&mut gui, json!({"do": "state"})).unwrap().unwrap()["composer"], "/rev");
        assert!(ask(&mut gui, json!({"do": "navigate", "to": "workspace", "workspace": "nope"})).unwrap().is_err());

        let st = ask(&mut gui, json!({"do": "navigate", "to": "plugin", "plugin": "hello"})).unwrap().unwrap();
        assert_eq!((st["page"].as_str(), st["plugin_page"]["plugin"].as_str(), st["plugin_page"]["page"].as_str()), (Some("plugin"), Some("hello"), Some("main")));
        // A form's values go into the open page as if typed.
        let (r, mut rx) = control::Req::new(json!({"do": "plugin_action", "plugin": "hello", "action": "greet", "form": "greet", "values": {"name": "Ana"}}));
        let _ = gui.update(Msg::Control(r.clone()));
        assert_eq!(gui.plugin_page.as_ref().unwrap().form.get("greet.name").map(String::as_str), Some("Ana"));
        let _ = gui.update(Msg::ControlActed(r, Err("no plugin named hello".into())));
        assert_eq!(rx.try_recv().unwrap(), Err("no plugin named hello".into()));

        assert_eq!(ask(&mut gui, json!({"do": "navigate", "to": "settings"})).unwrap().unwrap()["page"], "settings");
        assert!(ask(&mut gui, json!({"do": "fly"})).unwrap().is_err());

        let (r, mut rx) = control::Req::new(json!({"do": "screenshot"}));
        let shot = window::Screenshot::new(vec![255u8; 4 * 6 * 4], iced::Size::new(6, 4), 2.0);
        let _ = gui.update(Msg::ControlShot(r, std::sync::Arc::new(shot)));
        let v = rx.try_recv().unwrap().unwrap();
        assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(6), Some(4)));
        let png = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, v["png_base64"].as_str().unwrap()).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    /// "Running now" lists the running sub-agents, each after its parent
    /// and one level deeper; finished ones drop out.
    #[test]
    fn running_strip_lists_nested_running_agents() {
        let all = subagent2_events();
        let mid = ChatLog::from_events(&all[..10]);
        let r = mid.running();
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!((r[0].0, r[1].0), (0, 1));
        assert_eq!(mid.subs[&r[1].1].kind, "Explore");
        assert!(ChatLog::from_events(&all).running().is_empty());
        // A background command Claude never reported finished: it ends when
        // Claude stops.
        let mut evs = vec![json!({"type": "system", "subtype": "task_started", "task_id": "b1", "description": "Wait for AIVA's reply", "task_type": "local_bash"})];
        assert_eq!(ChatLog::from_events(&evs).running().len(), 1);
        evs.push(json!({"type": "awak_exit", "ok": true}));
        let log = ChatLog::from_events(&evs);
        assert!(log.running().is_empty());
        assert_eq!(log.subs["task:b1"].status, "stopped");
        // awak quit under it: the cut-off note ends it, open tool calls too.
        *evs.last_mut().unwrap() = json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t9", "name": "Bash", "input": {"command": "sleep 251"}}]}});
        let open = |l: &ChatLog| l.items.iter().any(|i| matches!(i, log::Item::Tool { result: None, .. }));
        assert!(open(&ChatLog::from_events(&evs)));
        evs.push(json!({"type": "awak_note", "text": "an ordinary note"}));
        assert!(open(&ChatLog::from_events(&evs)));
        evs.push(json!({"type": "awak_note", "text": "awak quit", "ended": true}));
        let log = ChatLog::from_events(&evs);
        assert!(log.running().is_empty() && !open(&log));
    }

    /// However many run, the "Running now" list leaves the chat its room:
    /// one line, or opened, a list that scrolls. A command says so.
    #[test]
    fn many_running_keep_the_chats_room() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("running");
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join(format!("awak-many-running-{}", std::process::id())));
        let id = app.workspaces.lock().unwrap().iter().find(|w| w.kind == Kind::Chat && w.job.is_none() && w.crew.is_none()).unwrap().id.clone();
        app.update(&id, |w| w.status = Status::Working);
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select(id.clone()));
        let task = |n: usize| json!({"type": "system", "subtype": "task_started", "task_id": format!("b{n}"), "description": format!("Background step {n}"), "task_type": if n.is_multiple_of(4) { "local_agent" } else { "local_bash" }});
        let y = |gui: &Gui, what: &str| {
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
            sim.find(what).ok().and_then(|t| t.visible_bounds()).map(|b| b.y)
        };
        let with = |n: usize| ChatLog::from_events(&(1..=n).map(task).collect::<Vec<_>>());
        gui.logs.insert(id.clone(), with(2));
        assert!(y(&gui, "RUNNING NOW · 2").is_some() && !gui.logs[&id].sub_open("task:b1"));
        gui.logs.insert(id.clone(), with(20));
        assert_eq!(gui.logs[&id].subs["task:b1"].kind, "Command");
        let send = y(&gui, "Send").unwrap();
        let folded = y(&gui, "RUNNING NOW · 20").unwrap();
        assert!(send - folded < 90.0, "one line: {folded}..{send}");
        shot(&gui, &out, "folded");
        let _ = gui.update(Msg::ToggleRunning(true));
        let opened = y(&gui, "RUNNING NOW · 20").unwrap();
        assert!(folded - opened > 60.0 && folded - opened < 170.0, "a short list: {opened}, folded {folded}");
        shot(&gui, &out, "opened");
    }

    /// A forked command (a skill like /code-review), as real Claude sends it:
    /// its card from the start, its steps (all at the end) inside the card,
    /// not in the main chat.
    #[test]
    fn forked_command_steps_go_in_its_card() {
        let p = "forked-command-countfiles";
        let log = ChatLog::from_events(&[
            json!({"type": "awak_user", "text": "/countfiles", "uuid": "u1"}),
            json!({"type": "awak_taken", "uuid": "u1"}),
            json!({"type": "system", "subtype": "task_started", "task_id": "a1", "description": "/countfiles", "task_type": "local_agent", "subagent_type": "general-purpose"}),
            json!({"type": "system", "subtype": "task_notification", "task_id": "a1", "status": "completed"}),
            json!({"type": "user", "parent_tool_use_id": p, "message": {"content": [{"type": "text", "text": "Base directory for this skill: …"}]}}),
            json!({"type": "assistant", "parent_tool_use_id": p, "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls -1 | wc -l"}}]}}),
            json!({"type": "user", "parent_tool_use_id": p, "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "4"}]}}),
            json!({"type": "assistant", "parent_tool_use_id": p, "message": {"content": [{"type": "text", "text": "4"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "There are 4 files."}]}}),
        ]);
        let card = &log.subs["task:a1"];
        assert!(card.fork && card.status == "completed");
        assert!(matches!(&card.items[..], [log::Item::Tool { name, result: Some(_), .. }, log::Item::Text { .. }] if name == "Bash"), "{:?}", card.items.len());
        assert!(!log.items.iter().any(|i| matches!(i, log::Item::Tool { .. })), "no fork step in the main chat");
        assert!(matches!(log.items.last(), Some(log::Item::Text { raw, .. }) if raw == "There are 4 files."));
    }

    /// Agents started by something other than an Agent call (a multi-agent
    /// step, as a code review runs) get cards too, with their progress.
    #[test]
    fn tasks_from_a_multi_agent_step() {
        let evs = vec![
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "toolu_W", "name": "Workflow", "input": {"name": "review"}}]}}),
            json!({"type": "system", "subtype": "task_started", "task_id": "t1", "tool_use_id": "toolu_W", "description": "Review correctness", "subagent_type": "general-purpose", "task_type": "local_agent"}),
            json!({"type": "system", "subtype": "task_started", "task_id": "t2", "tool_use_id": "toolu_W", "description": "Review security", "subagent_type": "general-purpose", "task_type": "local_agent"}),
            json!({"type": "system", "subtype": "task_progress", "task_id": "t2", "tool_use_id": "toolu_W", "description": "Reading auth.rs", "usage": {"total_tokens": 9000, "tool_uses": 2}}),
            json!({"type": "system", "subtype": "task_notification", "task_id": "t1", "tool_use_id": "toolu_W", "status": "completed"}),
        ];
        let log = ChatLog::from_events(&evs);
        let cards: Vec<&log::Sub> = log.items.iter().filter_map(|i| if let log::Item::Agent { id } = i { log.subs.get(id) } else { None }).collect();
        let got: Vec<(&str, &str, &str)> = cards.iter().map(|s| (s.desc.as_str(), s.status.as_str(), s.progress.as_str())).collect();
        assert_eq!(got, [("Review correctness", "completed", ""), ("Review security", "running", "Reading auth.rs")]);
        assert_eq!(cards[1].uses, 2);
        assert!(matches!(&log.items[0], log::Item::Tool { name, .. } if name == "Workflow"), "the step itself stays, cards after it");
    }

    /// The update button's states; after an install the restart waits for
    /// busy chats (a restart would cut their reply short).
    #[test]
    fn update_states_and_idle_restart() {
        let app = sample_app(&crate::test_dir().join("awak-update-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::CheckedNow(Ok(None)));
        assert!(matches!(gui.update, Update::UpToDate));
        let _ = gui.update(Msg::CheckedNow(Err("offline".into())));
        assert!(matches!(gui.update, Update::Failed(_)));
        assert!(gui.busy_chats() > 0, "the sample has chats at work");
        let _ = gui.update(Msg::Updated(Ok("9.9.9".into())));
        assert!(matches!(gui.update, Update::Ready(_)) && gui.restart_when_idle);
        // The same version seen again: still installed; a newer one: offered instead.
        let l = |v: &str| crate::update::Latest { version: v.into(), url: format!("https://awak.sh/v{v}") };
        let _ = gui.update(Msg::UpdateChecked(Some(l("9.9.9"))));
        assert!(matches!(gui.update, Update::Ready(_)));
        let _ = gui.update(Msg::UpdateChecked(Some(l("9.9.10"))));
        assert!(matches!(&gui.update, Update::Available(a) if a.version == "9.9.10"));
        let _ = gui.update(Msg::UpdateChecked(Some(l("9.9.9"))));
        assert!(matches!(&gui.update, Update::Available(a) if a.version == "9.9.10"), "not back to an older one");
        let _ = gui.update(Msg::Updated(Ok("9.9.10".into())));
        // Busy: no restart yet; "Not by itself" turns the automatic restart off.
        let _ = gui.update(Msg::RestartLater);
        assert!(!gui.restart_when_idle);
        // Once idle (and allowed), the restart is due.
        for w in app.workspaces.lock().unwrap().iter_mut() {
            w.status = Status::Idle;
        }
        gui.workspaces = app.workspaces.lock().unwrap().clone();
        assert_eq!(gui.busy_chats(), 0);
    }

    /// The window opens at the size it was left at; a size out of reason, or
    /// none kept, gives the default.
    #[test]
    fn window_size_is_kept() {
        let dir = crate::test_dir().join(format!("awak-window-size-{}", std::process::id()));
        let app = sample_app(&dir);
        assert_eq!(window_size(&app), iced::Size::new(1280.0, 820.0));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Resized(iced::Size::new(1500.0, 900.0)));
        let _ = gui.update(Msg::Resized(iced::Size::new(1747.0, 1098.0)));
        let _ = gui.update(Msg::KeepSize(iced::Size::new(1500.0, 900.0)));
        assert_eq!(window_size(&app), iced::Size::new(1280.0, 820.0), "still being dragged");
        let _ = gui.update(Msg::KeepSize(iced::Size::new(1747.0, 1098.0)));
        assert_eq!(window_size(&app), iced::Size::new(1747.0, 1098.0));
        assert_eq!(Gui::new(app.clone()).0.win_w, 1747.0);
        std::fs::write(dir.join("ui.json"), json!({"win": {"w": 3, "h": 900}}).to_string()).unwrap();
        assert_eq!(window_size(&app), iced::Size::new(1280.0, 900.0));
    }

    /// A chat awak quit under before the cut-off note marked its work as
    /// ended: stopped, so nothing in it shows as running.
    #[test]
    fn nothing_runs_in_a_stopped_chat() {
        let app = sample_app(&crate::test_dir().join(format!("awak-stopped-log-{}", std::process::id())));
        let id = app.workspaces.lock().unwrap().iter().find(|w| w.kind == Kind::Chat).unwrap().id.clone();
        let (gui, _) = Gui::new(app.clone());
        let evs = [json!({"type": "system", "subtype": "task_started", "task_id": "b1", "description": "Wait", "task_type": "local_bash"}), json!({"type": "awak_note", "text": "awak quit while Claude was at work here"})];
        app.update(&id, |w| w.status = Status::Working);
        assert_eq!(gui.log_of(&id, &evs).running().len(), 1);
        app.update(&id, |w| w.status = Status::Stopped);
        assert!(gui.log_of(&id, &evs).running().is_empty());
    }

    /// Each chat keeps its unsent text when another one is shown.
    #[test]
    fn drafts_follow_the_chat() {
        let app = sample_app(&crate::test_dir().join("awak-draft-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let ids: Vec<String> = app.workspaces.lock().unwrap().iter().filter(|w| w.kind == Kind::Chat).map(|w| w.id.clone()).take(2).collect();
        let (a, b) = (ids[0].clone(), ids[1].clone());
        let _ = gui.update(Msg::Select(a.clone()));
        for c in "half a thought".chars() {
            let _ = gui.update(Msg::Composer(text_editor::Action::Edit(text_editor::Edit::Insert(c))));
        }
        let _ = gui.update(Msg::Select(b.clone()));
        assert_eq!(gui.composer.text(), "", "the other chat has its own (empty) box");
        let _ = gui.update(Msg::Composer(text_editor::Action::Edit(text_editor::Edit::Insert('x'))));
        let _ = gui.update(Msg::Select(a.clone()));
        assert_eq!(gui.composer.text(), "half a thought");
        let _ = gui.update(Msg::Select(b));
        assert_eq!(gui.composer.text(), "x");
        // Kept across restarts (ui.json).
        let _ = gui.update(Msg::Select(a));
        let (gui2, _) = Gui::new(app);
        assert_eq!(gui2.drafts.get(&ids[1]).map(String::as_str), Some("x"));
    }

    /// `/` in the composer lists commands; Down + Enter inserts the second.
    #[test]
    fn completes_commands() {
        let app = sample_app(&crate::test_dir().join("awak-complete-test"));
        crate::complete::learn(&app, "/home/dev/projects/shop", vec!["compact".into(), "code-review".into(), "simplify".into()]);
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("d4".into()));
        for c in "/co".chars() {
            let _ = gui.update(Msg::Composer(text_editor::Action::Edit(text_editor::Edit::Insert(c))));
        }
        assert_eq!(gui.sugg, ["/compact", "/code-review"]);
        let _ = gui.update(Msg::SuggMove(1));
        let _ = gui.update(Msg::SuggPick(usize::MAX));
        assert_eq!(gui.composer.text(), "/code-review ");
        assert!(gui.sugg.is_empty());
        let _ = gui.update(Msg::Composer(text_editor::Action::Edit(text_editor::Edit::Insert('x'))));
        assert_eq!(gui.composer.text(), "/code-review x", "the cursor is after the inserted command");
        // Mid-message, `/` is just a slash.
        gui.composer = text_editor::Content::with_text("see a/");
        let _ = gui.update(Msg::Composer(text_editor::Action::Move(text_editor::Motion::DocumentEnd)));
        assert!(gui.sugg.is_empty());
    }

    /// A click on a link in a reply (real mouse events through the widgets)
    /// makes it the link to open on release.
    #[test]
    fn clicking_a_link_in_a_reply() {
        use iced_test::simulator::Simulator;
        let app = sample_app(&crate::test_dir().join("awak-linkclick-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        let md = "- **Tools:** [acme-ops/tools#3](https://github.com/acme-ops/tools/pull/3) and more text here";
        let log = ChatLog::from_events(&[json!({"type": "assistant", "message": {"content": [{"type": "text", "text": md}]}})]);
        gui.logs.insert("a1".into(), log);
        let mut kinds = std::collections::BTreeSet::new();
        let mut hit = None;
        'scan: for y in (90..260).step_by(8) {
            for x in (480..1100).step_by(12) {
                let msgs: Vec<Msg> = {
                    let mut sim = Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
                    // Press, a one-pixel wobble (as on a trackpad), release.
                    sim.point_at((x as f32, y as f32));
                    sim.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))]);
                    sim.point_at((x as f32 + 1.0, y as f32));
                    sim.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: iced::Point::new(x as f32 + 1.0, y as f32) })]);
                    sim.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))]);
                    sim.into_messages().collect()
                };
                for m in msgs {
                    let name = format!("{m:?}");
                    // e.g. "RichAction(0, Drag(…" → "RichAction Drag"
                    let mut words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()));
                    kinds.insert(format!("{} {}", words.next().unwrap_or(""), words.next().unwrap_or("")).trim().to_string());
                    if matches!(m, Msg::RichRelease) {
                        if let Some(u) = gui.pending_link.clone() {
                            hit = Some((x, y, u));
                            break 'scan;
                        }
                    } else if matches!(m, Msg::RichAction(..)) {
                        let _ = gui.update(m);
                    }
                }
            }
        }
        eprintln!("messages seen: {kinds:?}");
        assert_eq!(hit.map(|h| h.2).as_deref(), Some("https://github.com/acme-ops/tools/pull/3"), "no click reached the link");
    }

    /// Runs frames like the real app: the widget tree (focus included) is
    /// kept from one frame to the next, and messages are applied in between.
    fn run_frames(gui: &mut Gui, frames: Vec<(iced::Point, Vec<iced::Event>)>) {
        use iced::advanced::renderer::Headless;
        use iced_runtime::user_interface::{Cache, UserInterface};
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::with_name("Fira Sans"),
            iced::Pixels(16.0),
            None,
        ))
        .unwrap();
        let mut cache = Cache::default();
        for (at, events) in frames {
            let mut msgs = vec![];
            {
                let mut ui = UserInterface::build(gui.view(), iced::Size::new(1280.0, 800.0), cache, &mut renderer);
                let _ = ui.update(&events, iced::mouse::Cursor::Available(at), &mut renderer, &mut iced::advanced::clipboard::Null, &mut msgs);
                cache = ui.into_cache();
            }
            for m in msgs {
                let _ = gui.update(m);
            }
        }
    }

    /// Over a link in a reply the pointer is the hand; over plain text, the
    /// text cursor. Real frames: move the mouse, apply the messages, ask the
    /// interface which pointer it wants.
    #[test]
    fn hand_pointer_over_links() {
        use iced::advanced::renderer::Headless;
        use iced::mouse::Interaction;
        use iced_runtime::user_interface::{Cache, State, UserInterface};
        let app = sample_app(&crate::test_dir().join("awak-hand-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        let md = "See [acme-ops/tools#3](https://github.com/acme-ops/tools/pull/3) and plain words after it";
        gui.logs.insert("a1".into(), ChatLog::from_events(&[json!({"type": "assistant", "message": {"content": [{"type": "text", "text": md}]}})]));
        let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(iced::Font::with_name("Fira Sans"), iced::Pixels(16.0), None)).unwrap();
        let mut cache = Cache::default();
        let size = iced::Size::new(1280.0, 800.0);
        let mut pointer_at = |gui: &mut Gui, p: iced::Point| -> Interaction {
            // Move there; apply what it sends; ask again with the new state.
            let mut msgs = vec![];
            let mut ui = UserInterface::build(gui.view(), size, std::mem::take(&mut cache), &mut renderer);
            let _ = ui.update(&[iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: p })], iced::mouse::Cursor::Available(p), &mut renderer, &mut iced::advanced::clipboard::Null, &mut msgs);
            cache = ui.into_cache();
            for m in msgs {
                let _ = gui.update(m);
            }
            let mut ui = UserInterface::build(gui.view(), size, std::mem::take(&mut cache), &mut renderer);
            let (state, _) = ui.update(&[], iced::mouse::Cursor::Available(p), &mut renderer, &mut iced::advanced::clipboard::Null, &mut vec![]);
            cache = ui.into_cache();
            match state {
                State::Updated { mouse_interaction, .. } => mouse_interaction,
                State::Outdated => Interaction::None,
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        for y in (90..200).step_by(6) {
            for x in (480..1200).step_by(10) {
                seen.insert(format!("{:?}", pointer_at(&mut gui, iced::Point::new(x as f32, y as f32))));
            }
        }
        assert!(seen.contains("Pointer"), "no hand over the link: {seen:?}");
        assert!(seen.contains("Text"), "text cursor over plain words: {seen:?}");
    }

    /// Typing "/" opens the command list; what is typed next still goes in
    /// the box (the list must not take the keyboard away).
    #[test]
    fn typing_on_after_slash() {
        let app = sample_app(&crate::test_dir().join("awak-slash-focus-test"));
        crate::complete::learn(&app, "/home/dev/projects/shop", vec!["compact".into(), "code-review".into(), "mcp".into()]);
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        let boxp = iced::Point::new(800.0, 772.0);
        let typed = |t: &str| iced_test::simulator::typewrite(t).collect::<Vec<_>>();
        run_frames(
            &mut gui,
            vec![
                (boxp, vec![]),
                (boxp, iced_test::simulator::click().collect()),
                (boxp, typed("/")),
                (boxp, vec![]),
                (boxp, typed("co")),
            ],
        );
        assert_eq!(gui.composer.text(), "/co", "keys typed after the list opened were lost");
        assert_eq!(gui.sugg, ["/compact", "/code-review"]);
    }

    /// A one-choice option clicked again is unpicked.
    #[test]
    fn one_choice_unpicks() {
        let app = sample_app(&crate::test_dir().join("awak-unpick-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        let pick = |gui: &mut Gui| gui.update(Msg::Choose("r1".into(), "How?".into(), "Merge as is now".into(), false));
        let picked = |gui: &mut Gui| gui.current_log_mut().unwrap().answers["r1"]["How?"].picked.clone();
        let _ = pick(&mut gui);
        assert_eq!(picked(&mut gui), ["Merge as is now"]);
        let _ = pick(&mut gui);
        assert!(picked(&mut gui).is_empty(), "clicked again: unpicked");
    }

    /// Claude's questions: options, multi-select and typed answers.
    #[test]
    fn question_answers() {
        let app = sample_app(&crate::test_dir().join("awak-question-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.select("b2".into());
        let (q1, q2) = ("Which database should the cart use?", "Which checks should run before merging?");
        let answer = |gui: &Gui, q: &str| gui.logs["b2"].answers.get("r2").and_then(|m| m.get(q)).map(|a| a.text()).unwrap_or_default();
        let _ = gui.update(Msg::Choose("r2".into(), q1.into(), "Postgres".into(), false));
        assert_eq!(answer(&gui, q1), "Postgres");
        let _ = gui.update(Msg::TypeAnswer("r2".into(), q1.into(), "MySQL 8".into()));
        assert_eq!(answer(&gui, q1), "MySQL 8", "a typed answer replaces the option");
        let _ = gui.update(Msg::Choose("r2".into(), q1.into(), "SQLite".into(), false));
        assert_eq!(answer(&gui, q1), "SQLite", "an option replaces the typed answer");
        for l in ["Lint", "End-to-end", "Lint"] {
            let _ = gui.update(Msg::Choose("r2".into(), q2.into(), l.into(), true));
        }
        assert_eq!(answer(&gui, q2), "End-to-end", "multi-select toggles");
        let _ = gui.update(Msg::TypeAnswer("r2".into(), q2.into(), "security scan".into()));
        assert_eq!(answer(&gui, q2), "End-to-end, security scan", "typed text adds to the picks");
    }

    /// Settings fill in what new workspaces leave out, and prefill the forms.
    #[tokio::test]
    async fn settings_are_defaults() {
        let dir = crate::test_dir().join("awak-settings-test");
        let app = sample_app(&dir);
        app.save_settings(crate::app::Settings {
            model: "haiku".into(),
            permission_mode: "acceptEdits".into(),
            quick_model: "sonnet".into(),
            quick_permission_mode: "plan".into(),
            ..Default::default()
        });
        let w = ops::create(&app, ops::NewWs { cwd: dir.join("home/dev/projects/shop").display().to_string(), ..Default::default() })
            .await
            .unwrap();
        assert_eq!(w.model.as_deref(), Some("haiku"));
        assert_eq!(w.permission_mode, "acceptEdits");
        let w = ops::create(&app, ops::NewWs {
            cwd: dir.join("home/dev/projects/shop").display().to_string(),
            model: Some("opus".into()),
            ..Default::default()
        })
        .await
        .unwrap();
        assert_eq!(w.model.as_deref(), Some("opus"), "an explicit model wins");
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::ShowNew);
        assert_eq!((gui.new.model.as_str(), gui.new.mode.0), ("", "acceptEdits"));
        iced_test::simulator(gui.view()).find("haiku").expect("the box says which model it will be");
        // Saved to disk and read back on the next start.
        let again = crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap();
        assert_eq!(again.settings().model, "haiku");
    }

    /// ⋯ → Archive, by clicks: the chat is archived, and stays so on disk.
    #[test]
    fn archive_from_the_menu() {
        let app = sample_app(&crate::test_dir().join("awak-archive-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.select("b2".into());
        let _ = gui.update(Msg::ToggleMenu);
        let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
        sim.click("Archive").unwrap();
        for m in sim.into_messages().collect::<Vec<_>>() {
            let _ = gui.update(m);
        }
        assert!(!gui.menu && app.get("b2").unwrap().archived);
        let disk: serde_json::Value = serde_json::from_slice(&std::fs::read(app.data.join("workspaces.json")).unwrap()).unwrap();
        assert!(disk.as_array().unwrap().iter().any(|w| w["id"] == "b2" && w["archived"] == true));
        // The same notice twice shows once.
        for _ in 0..2 {
            let _ = gui.update(Msg::Toast("Checking now".into()));
        }
        assert_eq!(gui.toasts.iter().filter(|t| t.body == "Checking now").count(), 1);
    }

    /// Enter sends only from a focused message box.
    #[test]
    fn enter_sends_only_when_focused() {
        use iced_test::simulator;
        let app = sample_app(&crate::test_dir().join("awak-enter-test"));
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

    /// Your messages and each turn's end say when (today: just the time).
    #[test]
    fn messages_show_when() {
        let now = chrono::Utc::now().to_rfc3339();
        let log = ChatLog::from_events(&[
            json!({"type": "awak_user", "text": "hi", "ts": now}),
            json!({"type": "result", "subtype": "success", "is_error": false, "duration_ms": 61000, "ts": now}),
        ]);
        let hm = chrono::Local::now().format("%H:%M").to_string();
        assert!(matches!(&log.items[0], log::Item::User { at, .. } if *at == hm));
        assert!(matches!(&log.items[1], log::Item::Result { label, .. } if *label == format!("done · 1m 1s · {hm}")));
        let old = log::when(&json!({"ts": "2026-01-05T10:00:00Z"}));
        assert!(old.contains("Jan") && old.contains(':'), "{old}");
    }

    /// Your prompts: kept apart from the log (an old chat's made once from
    /// it), yours only, and the first one reachable in a long chat.
    #[test]
    fn prompts_reach_back_to_the_first() {
        let app = sample_app(&crate::test_dir().join(format!("awak-prompts-test-{}", std::process::id())));
        let _ = std::fs::remove_file(app.log_path("d4"));
        app.record("d4", json!({"type": "awak_user", "text": "The very first prompt", "uuid": "p1"}));
        app.record("d4", json!({"type": "awak_taken", "uuid": "p1"}));
        app.record("d4", json!({"type": "awak_user", "text": "Jenkins run finished", "from": "jenkins", "uuid": "p2"}));
        for i in 0..700 {
            app.record("d4", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": format!("step {i}")}]}}));
        }
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("d4".into()));
        assert_eq!(gui.prompts.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["The very first prompt"], "yours only, from the whole chat");
        assert!(app.data.join("prompts/d4.jsonl").is_file(), "kept in its own file");
        let first_loaded = |g: &Gui| g.logs["d4"].items.iter().any(|i| matches!(i, log::Item::User { text, .. } if text == "The very first prompt"));
        assert!(!first_loaded(&gui), "a long chat loads only its end");
        let _ = gui.update(Msg::JumpTo(0));
        assert!(first_loaded(&gui), "jumping loads back to it");
        // A new one is added to the file as it is sent, and shows at once.
        app.record("d4", json!({"type": "awak_user", "text": "A second one", "uuid": "p3"}));
        let _ = gui.on_bus(Out::Ev { id: "d4".into(), ev: app.events("d4", 1)[0].clone() });
        assert_eq!(gui.prompts.len(), 2);
        assert_eq!(app.prompts("d4").len(), 2, "kept in the file");
    }

    /// A permission request's toast stays until the chat is answered (or
    /// opened); an ordinary one goes after its seconds.
    #[test]
    fn waiting_toast_stays_until_answered() {
        let app = sample_app(&crate::test_dir().join(format!("awak-toast-test-{}", std::process::id())));
        let (mut gui, _) = Gui::new(app);
        gui.focused = true;
        let _ = gui.update(Msg::Select("a1".into()));
        let _ = gui.notify(Some("b2".into()), "reviewer needs permission".into(), "Bash: gh pr diff 7".into(), true);
        let _ = gui.notify(Some("c3".into()), "Concierge finished".into(), "Done.".into(), false);
        for t in gui.toasts.iter_mut() {
            t.until = Instant::now() - Duration::from_secs(1);
        }
        let _ = gui.update(Msg::Tick);
        assert_eq!(gui.toasts.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["reviewer needs permission"], "only the waiting one stays");
        // Asked again: still one toast for that chat.
        let _ = gui.notify(Some("b2".into()), "reviewer needs permission".into(), "Bash: gh pr view 7".into(), true);
        assert_eq!(gui.toasts.len(), 1);
        let mut w = gui.app.get("b2").unwrap();
        w.status = Status::Working;
        let _ = gui.on_bus(Out::Ws { ws: w });
        assert!(gui.toasts.is_empty(), "answered: the toast goes");
        // Looking at that chat: no toast at all.
        let _ = gui.update(Msg::Select("b2".into()));
        let _ = gui.notify(Some("b2".into()), "reviewer needs permission".into(), "x".into(), true);
        assert!(gui.toasts.is_empty());
    }

    /// Escape closes the nearest thing open, one per press; the permission
    /// shortcuts answer the chat's open request.
    #[test]
    fn escape_and_permission_shortcuts() {
        let app = sample_app(&crate::test_dir().join(format!("awak-esc-keys-{}", std::process::id())));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        gui.confirm_delete = true;
        gui.outputs_open = true;
        let _ = gui.escape();
        assert!(!gui.confirm_delete, "the confirmation first");
        assert!(gui.outputs_open, "one thing per press");
        let _ = gui.escape();
        assert!(!gui.outputs_open);
        assert!(matches!(gui.perm_key(true, false), Some(Msg::Perm(r, "allow")) if r == "r1"));
        assert!(matches!(gui.perm_key(true, true), Some(Msg::Perm(r, "always")) if r == "r1"));
        assert!(matches!(gui.perm_key(false, false), Some(Msg::Perm(r, "deny")) if r == "r1"));
        let _ = gui.update(Msg::Select("b2".into()));
        assert!(matches!(gui.perm_key(true, false), Some(Msg::Answer(r)) if r == "r2"), "a question is answered");
        assert!(gui.perm_key(false, false).is_none(), "a question is not denied by a key");
        let _ = gui.update(Msg::ShowSettings);
        assert!(gui.perm_key(true, false).is_none(), "not on another page");
    }

    /// A toast on a page never moves it, and the page keeps no room for one:
    /// it is centred in the window beside the sidebar.
    #[test]
    fn a_toast_does_not_move_a_wide_page() {
        let app = sample_app(&crate::test_dir().join(format!("awak-toast-page-{}", std::process::id())));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::ShowSettings);
        let x = |gui: &Gui, w: f32| {
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (w, 900.0), gui.view());
            sim.find("Release channel").expect("on the page").visible_bounds().map(|b| b.x)
        };
        for w in [2000.0, 1700.0, 1100.0] {
            gui.win_w = w;
            gui.toasts.clear();
            let before = x(&gui, w);
            let _ = gui.notify(None, "awak".into(), "Settings saved".into(), false);
            assert_eq!(x(&gui, w), before, "a {w} px window");
            // Settings' column: 720 px, in the middle.
            let left = before.expect("in view");
            let col = 300.0 + (w - 300.0 - 720.0) / 2.0;
            assert!((left - col).abs() < 12.0, "a {w} px window: at {left}, the column at {col}");
        }
    }

    /// In a chat, notifications stay clear of the header's open rows (the
    /// "⋯" row) and of the message box, and one coming or going moves
    /// nothing; a question's dialog is over them.
    #[test]
    fn a_toast_covers_no_button_of_a_chat() {
        let app = sample_app(&crate::test_dir().join(format!("awak-toast-chat-{}", std::process::id())));
        let id = app.workspaces.lock().unwrap().iter().find(|w| w.kind == Kind::Chat && w.job.is_none() && w.crew.is_none()).unwrap().id.clone();
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select(id));
        let _ = gui.update(Msg::ToggleMenu);
        for (w, h) in [(1747.0, 1098.0), (1280.0, 820.0), (1000.0, 700.0)] {
            gui.win_w = w;
            for ask in [false, true] {
                gui.confirm_delete = ask;
                gui.toasts.clear();
                let at = |gui: &Gui, what: &str| {
                    let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (w, h), gui.view());
                    sim.find(what).ok().and_then(|t| t.visible_bounds())
                };
                let what = "Delete chat…";
                assert_eq!(at(&gui, "Delete this chat?").is_some(), ask);
                let (button, send) = (at(&gui, what).expect(what), at(&gui, "Send").expect("Send"));
                for n in ["first finished", "second finished"] {
                    let _ = gui.notify(None, n.into(), "Done.".into(), false);
                }
                assert_eq!((at(&gui, what), at(&gui, "Send")), (Some(button), Some(send)), "nothing moves");
                let (a, b) = (at(&gui, "first finished").expect("shown"), at(&gui, "second finished").expect("shown"));
                // A card's edge is 10 px above its title.
                assert!(a.y.min(b.y) - 10.0 > button.y + button.height, "{w}x{h}, asking {ask}: below {what}");
                assert!(a.y.max(b.y) + 60.0 < send.y, "{w}x{h}, asking {ask}: above the message box");
            }
        }
    }

    /// Under the Concierge's section: the Concierge and the daily log, never
    /// a review's chat whose review was removed.
    #[test]
    fn the_concierge_stays_in_its_section() {
        let now = chrono::Utc::now();
        let ws = |id: &str, name: &str| -> Workspace {
            serde_json::from_value(json!({"id": id, "name": name, "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "idle", "review": true, "created_at": now, "updated_at": now})).unwrap()
        };
        assert!(view::own_review_chat(&ws("i", crate::review::INBOX_CHAT), &[]), "the Concierge");
        assert!(view::own_review_chat(&ws("l", crate::review::LOG_CHAT), &[]), "the daily log");
        assert!(!view::own_review_chat(&ws("r", "review-shop#7"), &[]), "an orphaned review chat");
    }

    /// Codex in the desktop app, as PNGs in $AWAK_CODEX_SNAPSHOTS (default
    /// /tmp/awak-codex-snapshots): a Codex chat streaming its reply with an
    /// approval card, its account menu open (both agents' accounts), and
    /// Settings with Codex accounts.
    /// Knowledge → Playbooks: the list (with repetitive work noticed, a
    /// draft and a run), the editor, the run dialog, a run (repository ×
    /// step), the draft review, and the suggestion on the Team board.
    /// Written to $AWAK_SNAPSHOTS/playbook-snaps.
    #[test]
    fn playbook_snapshots() {
        use crate::playbooks::{Lane, LaneState, Learned, Run, StepLog, StepState};
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("playbook-snaps");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let dir = crate::test_dir().join("awak-playbook-snapshot-data");
        let app = sample_app(&dir);
        let src = dir.join("home/dev/projects");
        let mut s = app.settings();
        s.crew_worker_model = "small".into();
        app.save_settings(s);
        // A learned playbook, with what is left to do.
        let todo: Vec<String> = ["docs-site", "mobile-app", "infra"].iter().map(|r| src.join(r).display().to_string()).collect();
        let mut text = String::from("---\nname: upgrade-http-client\ndescription: Upgrades the HTTP client to 1.x and fixes its callers.\nparam.version: The version | 1.7.0\nmodel: small\nlearned_from:\n  - /home/dev/projects/shop\n  - /home/dev/projects/shop-api\nlearned_usd: 2.05\nlearned_tokens: 52000\ntodo:\n");
        for t in &todo {
            text.push_str(&format!("  - {t}\n"));
        }
        text.push_str("---\nUpgrade the HTTP client in {repo_name}.\n\n## Bump it\n@run: sh {scripts}/bump.sh {version}\n\n## Fix the callers\nFix what the new interceptors API broke.\n\n## Test\nRun the tests.\n\n## Commit\n@gate\nCommit on deps/http-{version}.\n");
        crate::playbooks::save(&app.data, &text, None).unwrap();
        let p = crate::playbooks::load(&app.data, "upgrade-http-client").unwrap();
        let step = |st: StepState, usd: f64| StepLog { state: st, usd, tokens: (usd * 20000.0) as u64, ..StepLog::default() };
        let lane = |r: &str, state: LaneState, steps: Vec<StepLog>, at: usize| Lane { repo: src.join(r).display().to_string(), state, step: at, steps, ..Lane::default() };
        app.playbook_runs.lock().unwrap().push(Run {
            id: "a1b2c3d4".into(),
            params: [("version".to_string(), "1.7.0".to_string())].into(),
            crew: None,
            model: Some("small".into()),
            account: None,
            concurrency: 2,
            pilot: 0,
            pilot_ok: false,
            pilot_told: false,
            stopped: false,
            lanes: vec![
                lane("shop", LaneState::Done, vec![step(StepState::Scripted, 0.0), step(StepState::Done, 0.31), step(StepState::Done, 0.12), step(StepState::Done, 0.05)], 4),
                lane("shop-api", LaneState::Gate, vec![step(StepState::Scripted, 0.0), step(StepState::Done, 0.42), step(StepState::Done, 0.09), step(StepState::Pending, 0.0)], 3),
                lane("docs-site", LaneState::Running, vec![step(StepState::Scripted, 0.0), step(StepState::Running, 0.0), step(StepState::Pending, 0.0), step(StepState::Pending, 0.0)], 1),
                lane("infra", LaneState::Queued, vec![StepLog::default(); 4], 0),
            ],
            created_at: chrono::Utc::now(),
            playbook: p.clone(),
        });
        for (i, usd) in [(0, 0.48), (1, 0.51)] {
            app.playbook_runs.lock().unwrap()[0].lanes[i].usd = usd;
            app.playbook_runs.lock().unwrap()[0].lanes[i].tokens = (usd * 60000.0) as u64;
        }
        // A draft learned from repetitive work.
        let draft = crate::learn::Draft {
            id: "d1".into(),
            name: "rotate-log-config".into(),
            description: "Moves a service's logging to the shared JSON format.".into(),
            text: "---\nname: rotate-log-config\ndescription: Moves a service's logging to the shared JSON format.\n---\n## Rewrite the config\n@run: sh {scripts}/logs.sh\n\n## Check\nStart the service and check one log line is JSON.\n".into(),
            scripts: vec![("logs.sh".into(), "#!/bin/sh\nset -e\nsed -i 's/format: text/format: json/' config/logging.yml\n".into())],
            skill: Some("---\nname: rotate-log-config\ndescription: The shared JSON log format. Use when changing a service's logging.\n---\n## Pitfalls\n- Old services read LOG_FORMAT first.\n".into()),
            workspace: "a1".into(),
            chat: "learn-rotate-the-logs-config".into(),
            key: Some("k1".into()),
            learned: Some(Learned { from: vec!["/home/dev/projects/shop".into(), "/home/dev/projects/infra".into()], usd: 1.10, tokens: 31000 }),
            todo: todo.clone(),
            model: Some("small".into()),
            recommend: "Run the rest on the crew worker model: its scripts do the mechanical part, so the agent only does the rest and checks it.".into(),
            at: chrono::Utc::now(),
        };
        std::fs::write(app.data.join("playbook-drafts.json"), serde_json::to_string(&vec![draft]).unwrap()).unwrap();
        let sugg = crate::learn::Suggestion {
            key: "j9".into(),
            title: "Upgrade the HTTP client to 1.x in shop".into(),
            repos: vec!["/home/dev/projects/shop".into(), "/home/dev/projects/shop-api".into(), "/home/dev/projects/infra".into()],
            times: 3,
            finished: 3,
            usd_each: 4.10 / 3.0,
            tokens_each: 52_000,
            remaining: (0..27).map(|i| format!("/home/dev/projects/svc-{i}")).collect(),
            members: vec![],
            learning: None,
            draft: None,
            text: String::new(),
        };
        let sugg = crate::learn::Suggestion { text: sugg.line(), ..sugg };
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::Show));
        gui.pb.suggestions = vec![sugg.clone()];
        assert_eq!(gui.pb.list.len(), 4, "the starters and the learned one");
        shot_sized(&gui, &out, "playbooks-list", 1300.0);
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::Learn("j9".into())));
        assert!(gui.pb.learn_ask.is_some(), "learning asks first, with its cost");
        shot(&gui, &out, "suggestion-learn-cost");
        gui.pb.learn_ask = None;
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::Edit("release".into())));
        shot(&gui, &out, "playbook-editor");
        // A mistake shows under the text as it is typed.
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::EditAction(text_editor::Action::Move(text_editor::Motion::DocumentEnd))));
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::EditAction(text_editor::Action::Edit(text_editor::Edit::Paste(std::sync::Arc::new("\n## Extra\nUse {nope}.\n".into()))))));
        assert!(gui.pb.error.as_deref().is_some_and(|e| e.contains("{nope}")));
        shot(&gui, &out, "playbook-editor-problem");
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::List));
        // The run dialog: the repositories left ticked, the cheaper model.
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::RunDialog("upgrade-http-client".into())));
        let f = gui.pb.dialog.as_ref().unwrap();
        let ticked: Vec<&String> = f.repos.iter().filter(|x| x.1).map(|x| &x.0).collect();
        assert_eq!(ticked, todo.iter().collect::<Vec<_>>());
        assert_eq!((f.model.as_str(), f.params["version"].as_str()), ("small", "1.7.0"));
        shot(&gui, &out, "playbook-run-dialog");
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::List));
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::ShowRun("a1b2c3d4".into())));
        shot(&gui, &out, "playbook-run-view");
        let _ = gui.update(Msg::Pb(playbook_view::PbMsg::Review("d1".into())));
        shot_sized(&gui, &out, "playbook-draft-review", 1300.0);
        let _ = gui.update(Msg::ShowTeam);
        gui.pb.suggestions = vec![sugg];
        shot(&gui, &out, "team-suggestion");
    }

    #[test]
    fn codex_snapshots() {
        const ACCOUNT_MENU_X: f32 = 848.0;
        use crate::agent::Agent;
        let out = std::path::PathBuf::from(std::env::var("AWAK_CODEX_SNAPSHOTS").unwrap_or("/tmp/awak-codex-snapshots".into()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-codex-snapshot-data"));
        let mut s = app.settings();
        s.accounts = vec![
            crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: "~/.claude-work".into(), agent: Agent::Claude },
            crate::app::Account { id: "free".into(), name: "ChatGPT Free".into(), config_dir: "~/.codex".into(), agent: Agent::Codex },
            crate::app::Account { id: "team".into(), name: "Team".into(), config_dir: "~/.codex-team".into(), agent: Agent::Codex },
        ];
        app.save_settings(s);
        let now = chrono::Utc::now();
        // The Free plan: one 30-day window, a quarter used.
        let free = crate::app::Usage { seven_day: Some((0.25, now.timestamp() + 20 * 86_400)), long_mins: Some(43_200), ..Default::default() };
        app.set_usage(Some("free"), free.clone());
        let mut w: Workspace = serde_json::from_value(json!({"id": "cx1", "name": "hello-file", "cwd": "/home/dev/projects/shop", "kind": "chat",
            "permission_mode": "default", "status": "waiting", "account": "free", "session_id": "th-1", "last_model": "gpt-test",
            "context_tokens": 11_000, "created_at": now, "updated_at": now})).unwrap();
        let ask = json!({"request_id": "codex-0", "tool_name": "Bash", "description": null,
            "input": {"command": "printf 'hi' > hello.txt && cat hello.txt", "cwd": "/home/dev/projects/shop"}, "awak_rules": ["Bash:printf"]});
        w.pending = vec![ask.clone()];
        app.insert(w);
        for e in [
            json!({"type": "awak_init", "agent": "Codex", "model": "gpt-test", "cwd": "/home/dev/projects/shop", "permission_mode": "default"}),
            json!({"type": "awak_user", "text": "Write hi into hello.txt, then show it."}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "I'll write the file and print it."}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "exec-1", "name": "Bash", "input": {"command": "printf 'hi' > hello.txt && cat hello.txt"}}]}}),
            json!({"type": "awak_perm", "request": ask}),
        ] {
            app.record("cx1", e);
        }
        let (mut gui, _) = Gui::new(app.clone());
        gui.usages.insert("free".into(), free);
        let _ = gui.update(Msg::Select("cx1".into()));
        assert_eq!(gui.app.agent(&gui.app.get("cx1").unwrap()), Agent::Codex);
        // Its reply streaming in, while it waits on the card.
        let _ = gui.update(Msg::Bus(Out::Delta { id: "cx1".into(), text: "Running it once you allow it: it writes hello.txt and prints".into() }));
        shot(&gui, &out, "codex-chat-approval");
        // Allowed: it writes on, idle again, and the Agent menu opens.
        let _ = gui.update(Msg::Bus(Out::Ev { id: "cx1".into(), ev: json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "exec-1", "content": "hi"}]}}) }));
        let _ = gui.update(Msg::Bus(Out::Delta { id: "cx1".into(), text: " hi.".into() }));
        gui.app.update("cx1", |x| {
            x.status = Status::Idle;
            x.pending.clear();
        });
        gui.workspaces = gui.app.list();
        shot(&gui, &out, "codex-chat-idle");
        {
            // The account menu, open: both agents' accounts, each with its use.
            let later = now.timestamp() + 7200;
            for (id, five, week) in [("default", 0.22, 0.56), ("work", 0.64, 0.31), ("team", 0.12, 0.18)] {
                let u = crate::app::Usage { five_hour: Some((five, later)), seven_day: Some((week, later + 200_000)), ..Default::default() };
                gui.app.set_usage(Some(id), u.clone());
                gui.usages.insert(id.into(), u);
            }
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
            sim.point_at(iced::Point::new(ACCOUNT_MENU_X, 26.0));
            sim.simulate(iced_test::simulator::click());
            sim.snapshot(&gui.theme).unwrap().matches_image(out.join("codex-account-menu.png")).unwrap();
            drop(sim);
            gui.usages.retain(|id, _| id == "free");
            gui.app.usages.lock().unwrap().retain(|id, _| id == "free");
        }
        // Picking a Claude account in this Codex chat: a warning first, and
        // nothing moves until Switch; Cancel leaves it as it was.
        let _ = gui.update(Msg::Select("cx1".into()));
        let _ = gui.update(Msg::SetAccount(Choice("work".into(), String::new())));
        assert_eq!(gui.agent_switch.as_ref().map(|x| x.1.as_str()), Some("work"));
        assert_eq!(gui.app.get("cx1").unwrap().account.as_deref(), Some("free"), "not switched yet");
        shot(&gui, &out, "codex-switch-warning");
        let _ = gui.update(Msg::AgentSwitch(false));
        assert!(gui.agent_switch.is_none() && gui.app.get("cx1").unwrap().account.as_deref() == Some("free"));
        // Settings: Codex accounts, one signed in, one showing its code.
        gui.account_status.insert("free".into(), Some(ops::AccountStatus { logged_in: true, email: Some("dev@example.com".into()), method: Some("ChatGPT free".into()), ..Default::default() }));
        gui.account_status.insert("team".into(), Some(ops::AccountStatus { logged_in: false, email: None, ..Default::default() }));
        gui.codex_login.insert("team".into(), crate::codex::Login { url: "https://auth.example.com/codex/device".into(), code: "ABCD-12345".into() });
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SettingsTab("accounts"));
        shot_sized(&gui, &out, "codex-settings-accounts", 1000.0);
        // The menu: Claude's accounts, then Codex's, each marked.
        let choices = gui.account_choices(false);
        assert_eq!(choices.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["auto", "default", "work", "free", "team"]);
        assert_eq!((choices[1].1.as_str(), choices[2].1.as_str()), ("Claude · Default", "Claude · Work"));
        assert_eq!(choices[3].1, "Codex · ChatGPT Free · 25% of 30 days");
        assert_eq!(choices[4].1, "Codex · Team");
        // An Antigravity account, once, and where chats go when one runs out.
        let _ = gui.update(Msg::AntigravityAccountAdd);
        let _ = gui.update(Msg::AntigravityAccountAdd);
        let google: Vec<usize> = gui.settings.accounts.iter().enumerate().filter(|(_, a)| a.agent == Agent::Antigravity).map(|(i, _)| i).collect();
        assert_eq!(google.len(), 1, "one: agy keeps one sign-in");
        gui.settings.accounts[google[0]].id = "agy".into();
        let _ = gui.update(Msg::SetField(SettingsField::Fallback("agy".into(), "work".into())));
        let _ = gui.update(Msg::SetField(SettingsField::Fallback("free".into(), "auto".into())));
        let _ = gui.update(Msg::SetField(SettingsField::Fallback("free".into(), String::new())));
        assert_eq!(gui.settings.account_fallback, HashMap::from([("agy".to_string(), "work".to_string())]));
        gui.app.save_settings(gui.settings.clone());
        gui.account_status.insert("agy".into(), Some(ops::AccountStatus { logged_in: true, email: Some("dev@example.com".into()), method: Some("Google".into()), ..Default::default() }));
        shot_sized(&gui, &out, "antigravity-settings-accounts", 1500.0);
        assert_eq!(gui.account_choices(false)[5].1, "Antigravity · Google");
        // Its models, as its last chat said; the effort goes with a model
        // that has none to set.
        crate::models::learn(&gui.app, &serde_json::json!({"has": {"models": ["gemini-4-neon", "gemini-4-neon-high"], "efforts": ["low", "high"]}}));
        let _ = gui.update(Msg::AccountModel("agy".into(), "gemini-4-neon".into()));
        let _ = gui.update(Msg::AccountEffort("agy".into(), "high".into()));
        assert_eq!(gui.settings.account_efforts.get("agy").map(|e| e.as_str()), Some("high"));
        let _ = gui.update(Msg::AccountModel("agy".into(), "gemini-4-neon-high".into()));
        assert_eq!((gui.settings.account_models["agy"].as_str(), gui.settings.account_efforts.get("agy")), ("gemini-4-neon-high", None));
        let _ = gui.update(Msg::AccountModel("free".into(), view::OTHER_MODEL.into()));
        let _ = gui.update(Msg::AccountModel("free".into(), "gpt-x".into()));
        assert_eq!(gui.settings.account_models["free"], "gpt-x", "typed by name");
        gui.app.save_settings(gui.settings.clone());
        // Its order: Google first, once saved.
        while gui.app.accounts()[0].id != "agy" {
            let i = gui.app.accounts().iter().position(|a| a.id == "agy").unwrap();
            let _ = gui.update(Msg::AccountMove(i, true));
            gui.app.save_settings(gui.settings.clone());
        }
        assert_eq!(gui.app.accounts().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["agy", "default", "work", "free", "team"]);
        // Used in that order: the menus say so.
        let _ = gui.update(Msg::SetField(SettingsField::AccountsInOrder(true)));
        gui.app.save_settings(gui.settings.clone());
        assert_eq!(gui.account_choices(false)[0].1, "Auto: the first in your order");
        shot_sized(&gui, &out, "accounts-in-order", 1700.0);
        // Many accounts under the sidebar: a line each, by agent.
        {
            let later = chrono::Utc::now().timestamp() + 7200;
            let mut use_ = |id: &str, five: f64, week: f64| {
                let u = crate::app::Usage { five_hour: Some((five, later)), seven_day: Some((week, later + 200_000)), ..Default::default() };
                gui.app.set_usage(Some(id), u.clone());
                gui.usages.insert(id.into(), u);
            };
            use_("default", 0.02, 0.56);
            use_("work", 1.0, 0.11);
            use_("agy", 0.0, 0.01);
            use_("team", 0.74, 0.31);
        }
        shot(&gui, &out, "plans");
        let _ = gui.update(Msg::PlanRow("work".into()));
        let _ = gui.update(Msg::PlanGroup("Codex".into()));
        assert_eq!(gui.app.settings().plan_groups_closed, ["Codex"]);
        shot(&gui, &out, "plans-open");
        let _ = gui.update(Msg::PlanRow("work".into()));
        let _ = gui.update(Msg::PlanGroup("Codex".into()));
        assert!(gui.plan_open.is_empty() && gui.app.settings().plan_groups_closed.is_empty());
        // Usage: the agents side by side, with jobs each one finished.
        let now = chrono::Utc::now();
        for (i, (account, usd, minutes)) in [("work", 2.4, 14), ("free", 1.3, 19), ("agy", 1.9, 11)].into_iter().flat_map(|x| std::iter::repeat_n(x, 6)).enumerate() {
            let (w, j) = (format!("cmp{i}"), format!("cmpjob{i}"));
            gui.app.insert(serde_json::from_value(serde_json::json!({"id": w, "name": w, "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now, "job": j})).unwrap());
            gui.app.jobs.lock().unwrap().push(serde_json::from_value(serde_json::json!({"id": j, "crew": "c1", "title": j, "prompt": "", "column": "done", "created_at": now, "finished_at": now, "feedback": if i % 4 == 0 { vec!["again"] } else { vec![] }})).unwrap());
            crate::usage_db::add(&gui.app, &w, account, "turn", crate::usage_db::Add { n: 8, tin: 90_000, tout: 14_000, cached: 1_400_000, tokens: 1_504_000, usd });
            crate::compare::turn_ended(&gui.app, &w, account, minutes * 60_000, false);
        }
        for (d, x) in [(3, 0.10), (2, 0.25), (1, 0.50)] {
            crate::budget::note_usage(&gui.app, "work", &crate::app::Usage { seven_day: Some((x, 0)), ..Default::default() }, now.timestamp() - d * 86_400);
            crate::usage_db::add_on(&gui.app, &(chrono::Local::now() - chrono::Duration::days(d)).format("%Y-%m-%d").to_string(), "cmp0", "work", "turn", crate::usage_db::Add { n: 1, usd: 31.0, ..Default::default() });
        }
        let _ = gui.update(Msg::ShowUsage);
        let _ = gui.update(Msg::LeaveSettings(false));
        shot_sized(&gui, &out, "agents-compared", 1900.0);
        shot_sized(&gui, &out, "account-order", 1500.0);
    }

    /// A worktree per job, as PNGs in $AWAK_SNAPSHOTS/worktree-snaps: the
    /// board with each job's branch (uncommitted, ahead, not pushed), a
    /// finished job whose worktree was kept with "Remove worktree…" and its
    /// two confirmations, the new-job box's "Own worktree", a job's chat
    /// header, and Settings → Crew.
    #[test]
    fn worktree_snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("worktree-snaps");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-worktree-snapshot-data"));
        let tree = |job: &str, title: &str, dirty: u32, ahead: u32, unpushed: u32| crate::worktree::Tree {
            repo: "/home/dev/projects/shop".into(),
            path: format!("/home/dev/.local/share/awak/worktrees/shop-{job}"),
            cwd: format!("/home/dev/.local/share/awak/worktrees/shop-{job}"),
            branch: format!("awak/{job}-{title}"),
            base: "origin/main".into(),
            dirty,
            ahead,
            unpushed,
            ..Default::default()
        };
        {
            let mut jobs = app.jobs.lock().unwrap();
            for j in jobs.iter_mut() {
                match j.id.as_str() {
                    // Running: two files changed, a commit not pushed yet.
                    "j2" => j.tree = Some(tree("j2a1b2", "write-tests-for-the-discount-field", 2, 1, 1)),
                    // Done with unsaved work: kept, and says so.
                    "j3" => {
                        let mut t = tree("j3c4d5", "update-the-readme-for-discounts", 1, 2, 2);
                        t.kept = Some("1 uncommitted change, 2 unpushed commits".into());
                        j.tree = Some(t);
                    }
                    // Done, pushed and clean: removed, the branch stays.
                    "j4" => j.tree = Some(crate::worktree::Tree { removed: true, ahead: 1, ..tree("j4e6f7", "fix-the-flaky-timezone-test", 0, 1, 0) }),
                    _ => {}
                }
            }
        }
        app.update("g7", |w| {
            w.cwd = "/home/dev/.local/share/awak/worktrees/shop-j2a1b2".into();
            w.branch = Some("awak/j2a1b2-write-tests-for-the-discount-field".into());
        });
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        let _ = gui.update(Msg::JobTitle("Add a coupon endpoint".into()));
        shot_sized(&gui, &out, "board-branches", 1000.0);
        let kept = |gui: &Gui| gui.jobs.iter().find(|j| j.id == "j3").and_then(|j| j.tree.clone()).unwrap();
        assert_eq!(kept(&gui).kept.as_deref(), Some("1 uncommitted change, 2 unpushed commits"));
        // Remove worktree…: asked, then (uncommitted changes) asked again.
        let _ = gui.update(Msg::RemoveTree("j3".into(), 1));
        assert_eq!(gui.tree_confirm, Some(("j3".into(), 1)));
        shot_sized(&gui, &out, "remove-confirm", 1000.0);
        let _ = gui.update(Msg::RemoveTree("j3".into(), 2));
        assert_eq!(gui.tree_confirm, Some(("j3".into(), 2)), "uncommitted changes: a second confirmation");
        shot_sized(&gui, &out, "remove-confirm-discard", 1000.0);
        let _ = gui.update(Msg::RemoveTreeCancel);
        assert!(gui.tree_confirm.is_none() && !kept(&gui).removed, "cancelled: nothing removed");
        // The new job's own choice, and the crew member's.
        let _ = gui.update(Msg::JobWorktree(false));
        assert_eq!(gui.job_worktree, Some(false));
        let _ = gui.update(Msg::CrewWorktree(Choice("off".into(), String::new())));
        assert_eq!(gui.app.crews.lock().unwrap().iter().find(|c| c.id == "c1").unwrap().worktree, Some(false));
        gui.crews = gui.app.crews.lock().unwrap().clone();
        shot_sized(&gui, &out, "member-off-job-unchecked", 1000.0);
        // The running job's chat: its worktree and branch in the header.
        let _ = gui.update(Msg::OpenJob("g7".into()));
        shot(&gui, &out, "job-chat-header");
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SettingsTab("general"));
        assert!(gui.settings.job_worktrees, "on by default");
        let _ = gui.update(Msg::SetField(SettingsField::JobWorktrees(false)));
        assert!(!gui.settings.job_worktrees);
        shot_sized(&gui, &out, "settings-crew", 1400.0);
    }

    /// Back and forward between the places shown, as many as set (3).
    #[test]
    fn back_and_forward_between_places() {
        let app = sample_app(&crate::test_dir().join("awak-nav-test"));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("a1".into()));
        let _ = gui.update(Msg::ShowUsage);
        let _ = gui.update(Msg::Select("b2".into()));
        let _ = gui.update(Msg::ShowSchedules);
        let _ = gui.update(Msg::ShowKnowledge);
        assert_eq!(gui.nav_back.len(), 3, "the last 3 kept");
        let _ = gui.update(Msg::NavBack);
        assert_eq!(gui.page, Page::Schedules);
        let _ = gui.update(Msg::NavBack);
        assert_eq!((gui.page, gui.selected.as_deref()), (Page::Workspace, Some("b2")));
        let _ = gui.update(Msg::NavBack);
        assert_eq!(gui.page, Page::Usage);
        let _ = gui.update(Msg::NavBack);
        assert_eq!(gui.page, Page::Usage, "nothing older is kept");
        let _ = gui.update(Msg::NavForward);
        assert_eq!(gui.selected.as_deref(), Some("b2"));
        // Going somewhere new drops what was ahead.
        let _ = gui.update(Msg::Select("a1".into()));
        assert!(gui.nav_fwd.is_empty());
        // Set to 0: nothing kept, no buttons.
        let mut s = app.settings();
        s.nav_history = 0;
        app.save_settings(s);
        let _ = gui.update(Msg::ShowUsage);
        assert!(gui.nav_back.is_empty());
    }

    /// The Concierge on Remote Control: its "⋯" opens the action row with
    /// Stop Remote Control in sight (it was past the window's edge), in the
    /// chat view and in the terminal view.
    #[test]
    fn concierge_more_menu() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("concierge-menu");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-concierge-menu-data"));
        let mut inbox = app.get("a1").unwrap();
        inbox.id = "in1".into();
        inbox.name = crate::review::INBOX_CHAT.into();
        inbox.kind = Kind::Terminal;
        inbox.chat_view = true;
        inbox.remote_control = true;
        inbox.remote_url = Some("https://claude.ai/code/session_x".into());
        inbox.status = Status::Idle;
        inbox.pending.clear();
        inbox.activity.clear();
        inbox.review = true;
        app.insert(inbox);
        app.record("in1", json!({"type": "awak_user", "text": "Anything new on Slack?"}));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("in1".into()));
        let _ = gui.update(Msg::ToggleMenu);
        assert!(gui.menu);
        for (name, terminal) in [("chat", false), ("terminal", true)] {
            if terminal {
                // The terminal view, without a widget on a real terminal.
                gui.show_terminal.insert("in1".into());
            }
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
            let b = sim.find("Stop Remote Control").expect("in the action row").visible_bounds().expect("on screen");
            assert!(b.x + b.width <= 1280.0 && b.width > 100.0, "{name}: the whole button in sight: {b:?}");
            if !terminal {
                // Its terminal runs (idle): nothing to start.
                assert!(sim.find("Start Claude").is_err(), "no Start Claude while its terminal runs");
            }
            sim.snapshot(&gui.theme).unwrap().matches_image(out.join(format!("{name}.png"))).unwrap();
        }
        // Stopped: Start Claude is offered.
        gui.show_terminal.clear();
        gui.app.update("in1", |w| w.status = Status::Stopped);
        gui.workspaces = gui.app.list();
        let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
        assert!(sim.find("Start Claude").is_ok());
    }

    /// A reply with a table: columns line up, long cells wrap in place.
    #[test]
    fn table_snapshot() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("table");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-table-snapshot-data"));
        let md = "All four are open and none are merged yet:\n\n| Repo | PR | Ticket | Status |\n|---|---|---|---|\n| shop-core | [shop-core#429](https://github.com/acme/shop-core/pull/429) | SHOP-5784 | Approved by Dana; needs a 2nd approver or a code owner. Its base branch has moved since, so it needs a rebuild before merge. |\n| content-api | [content-api#856](https://github.com/acme/content-api/pull/856) | SHOP-5782 | Build #12 passed (16m20s, Sonar OK). Dana's approval was dismissed by the new push, so it needs her re-approval. |\n| auth | [auth#137](https://github.com/acme/auth/pull/137) | SHOP-5783 | Build #8 passed. No human review yet. |\n| campaign | [campaign#147](https://github.com/acme/campaign/pull/147) | SHOP-5792 | Build #9 still running after the base-branch merge and the Sonar fix. No human review yet. |\n\nEach ticket is linked to SHOP-5524.";
        app.record("a1", json!({"type": "awak_user", "text": "Status of the four PRs?"}));
        app.record("a1", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": md}]}}));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::Select("a1".into()));
        shot_sized(&gui, &out, "reply-table", 1500.0);
    }

    /// Settings → Plugins with git: the Add from git form with the plugin
    /// folders found in a repo (one picked), and two installed git plugins
    /// (one on a branch with a failed update, one pinned to a tag).
    #[test]
    fn plugin_git_snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("plugin-snaps");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-plugin-git-snapshot-data"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SettingsTab("plugins"));
        shot(&gui, &out, "plugins-empty");
        let _ = gui.update(Msg::GitUrl("git@example.com:acme/awak-plugins.git".into()));
        let _ = gui.update(Msg::GitRef("main".into()));
        let found = crate::plugin_git::Listing {
            url: "git@example.com:acme/awak-plugins.git".into(),
            git_ref: "main".into(),
            kind: "branch".into(),
            commit: "4f2a9c1e7b3d5a6f8e9d0c1b2a3f4e5d6c7b8a90".into(),
            plugins: vec![
                crate::plugin_git::Found { path: "plugins/deploys".into(), name: "deploys".into(), description: "Deploys of the web app in the sidebar".into() },
                crate::plugin_git::Found { path: "plugins/jenkins".into(), name: "jenkins".into(), description: "Jenkins builds in awak".into() },
                crate::plugin_git::Found { path: "plugins/standup".into(), name: "standup".into(), description: "A standup note every morning".into() },
            ],
        };
        let _ = gui.update(Msg::GitFound(Ok(found)));
        let _ = gui.update(Msg::GitPick("plugins/jenkins".into(), true));
        let _ = gui.update(Msg::GitPick("plugins/standup".into(), true));
        assert_eq!(gui.git.pick.len(), 2);
        let source = |r: &str, kind: &str, path: &str, error: &str| crate::plugin_git::Source {
            url: "git@example.com:acme/awak-plugins.git".into(),
            git_ref: r.into(),
            path: path.into(),
            commit: "9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d".into(),
            kind: kind.into(),
            auto_update: true,
            checked: "2026-12-15T08:05:00Z".into(),
            error: error.into(),
            error_told: String::new(),
        };
        gui.plugins = vec![
            crate::plugins::View {
                name: "jenkins".into(),
                status: "running".into(),
                info: json!({"version": "0.2.0", "description": "Jenkins builds in awak", "contributes": {}}),
                source: Some(source("main", "branch", "plugins/jenkins", "plugins/jenkins: the build failed")),
                ..Default::default()
            },
            crate::plugins::View {
                name: "deploys".into(),
                status: "running".into(),
                info: json!({"version": "1.0.0", "description": "Deploys of the web app in the sidebar", "contributes": {}}),
                source: Some(source("v1.0.0", "tag", "plugins/deploys", "")),
                ..Default::default()
            },
        ];
        shot_sized(&gui, &out, "plugins-git", 1000.0);
        // Reloading one: its button says so and waits.
        gui.plugins[0].updating = true;
        let _ = gui.update(Msg::PluginRefEdit("jenkins".into(), "release/2.x".into()));
        shot_sized(&gui, &out, "plugins-git-updating", 1000.0);
        // Installed: the form is empty again.
        let _ = gui.update(Msg::GitInstalled(Ok(vec!["jenkins".into(), "standup".into()])));
        assert!(gui.git.url.is_empty() && gui.git.found.is_none() && gui.git.refs.contains_key("jenkins"));
    }

    /// The Replies page with a job's own post in a Teams thread (no message
    /// it answers, no --place): where it goes and which job drafted it, its
    /// two lines in full; then a toast, beside the cards, not over their
    /// Open buttons. PNGs in $AWAK_SNAPSHOTS/replies.
    #[test]
    fn replies_snapshots() {
        use crate::replies::{Draft, Drafter};
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("replies");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-replies-snapshot-data"));
        let link = "https://teams.microsoft.com/l/message/19:abc@thread.tacv2/1797308287247?tenantId=t1&parentMessageId=1797308287247&teamName=Tech&channelName=ci-builds";
        let by = Drafter { chat: "CI speed-up batch 2".into(), crew: Some("Akira".into()), job: Some("CI speed-up batch 2".into()) };
        crate::replies::draft(&app, Draft { link: link.into(), app: "teams".into(), text: "merged, thanks\n~ 🤖".into(), by: Some(by), ..Draft::default() }).unwrap();
        crate::replies::draft(&app, Draft {
            link: "https://acme.slack.com/archives/C0123ABC/p1700000000000001".into(), app: "slack".into(), place: "#ci-builds".into(), from: "Lee".into(),
            message: "Is CI green again?".into(), text: "Yes: the flaky e2e test is fixed in #412.\nThe nightly build passed too.\n🤖 Posted by Claude on my behalf".into(), ..Draft::default()
        }).unwrap();
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::ShowReplies);
        assert_eq!(gui.reply_boxes.len(), 2, "a text box for each");
        assert_eq!(gui.reply_boxes.values().map(|c| c.line_count()).max(), Some(3));
        assert_eq!(view::reply_box_height("one"), view::reply_box_height("a\nb\nc"), "3 lines at least");
        assert!(view::reply_box_height("a\nb\nc\nd") > view::reply_box_height("a\nb\nc") && view::reply_box_height(&"x\n".repeat(40)) == view::reply_box_height(&"x\n".repeat(11)), "it grows, up to 12");
        shot(&gui, &out, "replies-new-post");
        // Typing in it: the edit is what gets sent.
        let id = gui.replies.iter().find(|r| r.new_post()).unwrap().id.clone();
        let _ = gui.update(Msg::ReplyDraft(id.clone(), text_editor::Action::Move(text_editor::Motion::DocumentEnd)));
        let _ = gui.update(Msg::ReplyDraft(id.clone(), text_editor::Action::Edit(text_editor::Edit::Insert('!'))));
        assert_eq!(gui.reply_edits.get(&id).map(String::as_str), Some("merged, thanks\n~ 🤖!"));
        let _ = gui.update(Msg::Toast("Approved: the inbox chat posts it now.".into()));
        assert!(!gui.toasts.is_empty());
        shot(&gui, &out, "replies-toast");
        // Each card's Open still takes the click.
        let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 800.0), gui.view());
        sim.click("Open").unwrap();
        let msgs: Vec<Msg> = sim.into_messages().collect();
        assert!(msgs.iter().any(|m| matches!(m, Msg::OpenUrl(u) if u.contains("slack.com") || u.contains("teams"))), "{msgs:?}");
    }

    /// A pull request link in a reply opens beside the chat (its files and
    /// diff); right-click offers awak or the browser; set to the browser,
    /// a click does not open it here. With AWAK_LIVE_PR=<link>, a real one.
    #[test]
    fn pr_panel_snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("prs");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-pr-snapshot-data"));
        let url = "https://github.com/acme/web/pull/412";
        app.record("a1", json!({"type": "awak_user", "text": "Remove axios from the web app and use our fetch wrapper. Open a draft PR."}));
        app.record("a1", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": format!("Done: axios is gone; every call goes through `$lib/http`.\n\n- Draft PR: {url}")}]}}));
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("a1".into()));
        let pr = crate::prs::Pr {
            repo: "acme/web".into(), number: 412, title: "Replace axios with the fetch wrapper".into(), url: url.into(), branch: "chore/remove-axios".into(),
            base: "main".into(), head: "h412".into(), state: "open".into(), draft: true, additions: 12, deletions: 4, files: 2, checks: Some((6, 0, 1)),
        };
        let f = |path: &str, status: &str, a: u64, d: u64, patch: &str| crate::prs::FileDiff { path: path.into(), status: status.into(), additions: a, deletions: d, patch: Some(patch.into()), previous: None };
        gui.pr_files.insert(pr_key(&pr), Ok(vec![
            f("package.json", "modified", 0, 1, "@@ -3,7 +3,6 @@\n   \"private\": true,\n   \"dependencies\": {\n-    \"axios\": \"^1.7.2\",\n     \"svelte\": \"^5.1.0\","),
            f("src/lib/cart.ts", "modified", 2, 3, "@@ -1,6 +1,5 @@\n-import axios from 'axios'\n+import { http } from '$lib/http'\n \n export async function cart(id: string) {\n-  const r = await axios.get(`/api/cart/${id}`)\n-  return r.data\n+  return http.get<Cart>(`/api/cart/${id}`)\n }"),
        ]));
        gui.pr_info.insert(url.into(), Ok(pr));
        // A click on the link: beside the chat, nothing fetched (it is known).
        let _ = gui.update(Msg::LinkOpen(url.into()));
        assert!(gui.outputs_open && gui.item_tab.as_deref() == Some(url) && gui.item_tabs.len() == 1);
        shot(&gui, &out, "pr-beside-the-chat");
        // A file picked in the list: only its diff below, the list still there.
        let key = gui.pr_info.get(url).and_then(|r| r.as_ref().ok()).map(pr_key).unwrap();
        let _ = gui.update(Msg::PrFile(key.clone(), Some("src/lib/cart.ts".into())));
        assert_eq!(gui.pr_file.get(&key).map(String::as_str), Some("src/lib/cart.ts"));
        shot(&gui, &out, "pr-one-file");
        let _ = gui.update(Msg::PrFile(key.clone(), None));
        assert!(!gui.pr_file.contains_key(&key), "All files");
        // Its edge dragged 300 to the left: 300 wider, kept within the window.
        gui.win_w = 2000.0;
        let w0 = gui.pr_w;
        let _ = gui.update(Msg::PanelGrab);
        let _ = gui.update(Msg::PanelMove(900.0));
        let _ = gui.update(Msg::PanelMove(600.0));
        let _ = gui.update(Msg::PanelDrop);
        assert_eq!(gui.pr_w, w0 + 300.0);
        let _ = gui.update(Msg::PanelGrab);
        let _ = gui.update(Msg::PanelMove(600.0));
        let _ = gui.update(Msg::PanelMove(-2000.0));
        let _ = gui.update(Msg::PanelDrop);
        assert_eq!(gui.pr_w, 2000.0 - 688.0, "the chat keeps its room");
        assert_eq!(panel_width(100.0, 600.0, 1600.0), 240.0);
        assert_eq!(panel_width(900.0, 600.0, 1000.0), 600.0, "a narrow window: not wider, and never narrower than it was");
        // Drawn in a 1280 window: as wide as leaves the chat its 320.
        gui.win_w = 1280.0;
        assert_eq!(gui.side_w(true), 592.0);
        shot(&gui, &out, "pr-panel-wider");
        gui.pr_w = w0;
        // Back to Outputs, then right-click the reply: awak or the browser.
        let _ = gui.update(Msg::ItemTab(None));
        gui.hover_url = Some(url.into());
        let i = gui.logs["a1"].items.len() - 1;
        let _ = gui.update(Msg::Menu(i));
        shot(&gui, &out, "pr-right-click");
        let _ = gui.update(Msg::Menu(i));
        // Closing its tab goes back to Outputs; another chat has none.
        let _ = gui.update(Msg::ItemShow(url.into()));
        let _ = gui.update(Msg::ItemClose(url.into()));
        assert!(gui.item_tab.is_none() && gui.item_tabs.is_empty());
        let _ = gui.update(Msg::ItemShow(url.into()));
        let _ = gui.update(Msg::Select("b2".into()));
        assert!(gui.item_tabs.is_empty() && !gui.outputs_open, "the next chat starts without this one's panel");
        let _ = gui.update(Msg::Select("a1".into()));
        assert!(gui.outputs_open && gui.item_tab.as_deref() == Some(url) && gui.item_tabs.len() == 1, "back on the first chat: its panel as it was left");
        let _ = gui.update(Msg::Select("b2".into()));
        // Set to the browser: a click does not open it beside the chat.
        let mut s = app.settings();
        s.items_in_browser = true;
        app.save_settings(s);
        let _ = gui.update(Msg::Select("a1".into()));
        assert!(gui.app.settings().items_in_browser);
        // A real pull request, read from GitHub.
        if let Ok(live) = std::env::var("AWAK_LIVE_PR") {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let (repo, n) = crate::review::parse_pr(&live).unwrap();
            let p = rt.block_on(crate::prs::pr(&app, &repo, n)).unwrap();
            gui.pr_files.insert(pr_key(&p), rt.block_on(crate::prs::files(&app, &p.repo, p.number)).map_err(|e| e.to_string()));
            let canon = format!("https://github.com/{repo}/pull/{n}");
            gui.pr_info.insert(canon, Ok(p));
            let _ = gui.update(Msg::ItemShow(live));
            shot(&gui, &out, "pr-live");
        }
    }

    /// Tickets and issues beside the chat: keys in a reply and in a
    /// question card (chips) open a Jira ticket's tab; a GitHub issue's
    /// tab; no credentials; Settings → Jira. With AWAK_LIVE_JIRA=<png>, a
    /// real ticket of yours (JIRA_* set), written only there.
    #[test]
    fn ticket_panel_snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("tickets");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-ticket-snapshot-data"));
        let site = "https://acme.atlassian.net";
        let issue_url = "https://github.com/acme/web/issues/77";
        app.record("a1", json!({"type": "awak_user", "text": format!("Sweep the code reviews of epic {site}/browse/PROJ-5500")}));
        app.record("a1", json!({"type": "assistant", "message": {"content": [{"type": "text", "text": format!("Code Review sweep result: of the 16 tickets, 2 have all their PRs merged: **PROJ-5761** and PROJ-5774. PROJ-5514 waits on {issue_url}.")}]}}));
        let question = json!({"request_id": "q9", "tool_name": "AskUserQuestion", "description": "",
            "input": {"questions": [{"question": "Close PROJ-5761 and 5774 now that their PRs are merged?", "options": [
                {"label": "Close PROJ-5761 and 5774"}, {"label": "Close PROJ-5514 now", "description": "Its last PR merged on Friday"},
                {"label": "Retarget the October PRs", "description": "PROJ-5520, 5521"}]}]}, "permission_suggestions": []});
        app.record("a1", json!({"type": "awak_perm", "request": question.clone()}));
        app.update("a1", |w| {
            w.pending = vec![question.clone()];
            w.status = Status::Waiting;
        });
        let (mut gui, _) = Gui::new(app.clone());
        gui.jira_env = Some(crate::jira::EnvStatus::default());
        let _ = gui.update(Msg::Select("a1".into()));
        assert_eq!(gui.jira_site().as_deref(), Some(site), "learned from the chat");
        shot_sized(&gui, &out, "question-with-ticket-chips", 1100.0);
        // A ticket key in the reply: under the pointer, a link to its page.
        let i = gui.logs["a1"].items.iter().rposition(|it| matches!(it, log::Item::Text { .. })).unwrap();
        let log::Item::Text { rich, .. } = &gui.logs["a1"].items[i] else { unreachable!() };
        assert!(rich.urls.contains(&format!("{site}/browse/PROJ-5761")) && rich.urls.contains(&issue_url.to_string()));
        // No credentials: the panel says which variables to set.
        let url = format!("{site}/browse/PROJ-5761");
        let _ = gui.update(Msg::LinkOpen(url.clone()));
        assert!(gui.outputs_open && gui.item_tab.as_deref() == Some(url.as_str()));
        let _ = gui.update(Msg::TicketInfo(url.clone(), Err(crate::jira::Fail::NoToken { site: site.into() })));
        shot(&gui, &out, "ticket-no-credentials");
        // The ticket, read.
        let mut t = crate::jira::parse_ticket(site, &serde_json::from_str(include_str!("testdata/jira-issue.json")).unwrap());
        t.prs = vec![crate::jira::DevPr { url: "https://github.com/acme/web/pull/412".into(), name: "Use the new pricing API".into(), status: "OPEN".into() }];
        gui.ticket_info.insert(url.clone(), Ok(t));
        shot_sized(&gui, &out, "ticket-in-the-panel", 1400.0);
        // A chip: PROJ-5774 opens in a new tab; a sub-task too.
        let _ = gui.update(Msg::LinkOpen(format!("{site}/browse/PROJ-5774")));
        let _ = gui.update(Msg::ItemShow(format!("{site}/browse/PROJ-5762")));
        assert_eq!(gui.item_tabs.len(), 3);
        let _ = gui.update(Msg::ItemClose(format!("{site}/browse/PROJ-5762")));
        let _ = gui.update(Msg::ItemClose(format!("{site}/browse/PROJ-5774")));
        // A GitHub issue.
        let comments: Vec<serde_json::Value> = (1..=12).map(|n| json!({"user": {"login": if n % 2 == 0 { "dana" } else { "sam" }}, "created_at": format!("2026-12-{:02}T10:00:00Z", n), "body": format!("Comment {n}: checked the **cart** total with `round()`.")})).collect();
        let mut issue = crate::items::parse_issue("acme/web", &json!({"number": 77, "title": "Cart total is off by a cent", "html_url": issue_url, "state": "open", "state_reason": null,
            "labels": [{"name": "bug", "color": "d73a4a"}, {"name": "checkout", "color": "0e8a16"}], "assignees": [{"login": "dana"}], "user": {"login": "sam"},
            "created_at": "2026-12-01T08:00:00Z", "updated_at": "2026-12-12T09:30:00Z", "body": "Steps:\n\n1. Add two items at $0.10 and $0.20\n2. The total says $0.31\n\nRelated: PROJ-5514", "comments": 12}), &comments);
        issue.prs = vec!["https://github.com/acme/web/pull/80".into()];
        gui.issue_info.insert(issue_url.into(), Ok(issue));
        let _ = gui.update(Msg::LinkOpen(issue_url.into()));
        assert_eq!(gui.item_tab.as_deref(), Some(issue_url));
        shot_sized(&gui, &out, "issue-in-the-panel", 1400.0);
        let _ = gui.update(Msg::AllComments(issue_url.into()));
        assert!(gui.all_comments.contains(issue_url));
        // Right-click the reply: each item in awak or the browser.
        let _ = gui.update(Msg::ItemTab(None));
        gui.hover_url = None;
        let _ = gui.update(Msg::Menu(i));
        shot(&gui, &out, "ticket-right-click");
        let _ = gui.update(Msg::Menu(i));
        // Another chat starts without these tabs.
        let _ = gui.update(Msg::Select("b2".into()));
        assert!(gui.item_tabs.is_empty());
        // Set to the browser: not beside the chat.
        let mut st = app.settings();
        st.items_in_browser = true;
        app.save_settings(st);
        let _ = gui.update(Msg::Select("a1".into()));
        assert!(gui.app.settings().items_in_browser);
        // Settings → Jira: what the environment has, never the token.
        gui.jira_env = Some(crate::jira::EnvStatus { token_set: true, token_var: "JIRA_TOKEN".into(), email_var: "JIRA_USER".into(), email: "dana@example.com".into(), url_var: "JIRA_URL".into(), url: site.into(), from_shell: true });
        gui.jira_test = Some(Ok("Signed in as Dana Lee (dana@example.com)".into()));
        let _ = gui.update(Msg::JiraSettings);
        assert_eq!((gui.page, gui.settings_tab), (Page::Settings, "jira"));
        shot_sized(&gui, &out, "settings-jira", 1100.0);
        // A real ticket of yours.
        if let Ok(png) = std::env::var("AWAK_LIVE_JIRA") {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let (e, _) = crate::jira::env();
            let auth = crate::jira::auth_for(&e.url, &e.email, e.token.clone(), &e.url).unwrap();
            let key = rt.block_on(crate::jira::first_of_mine(&auth)).unwrap();
            let t = rt.block_on(crate::jira::ticket(&app, &e.url, &key)).unwrap();
            let _ = gui.update(Msg::Select("a1".into()));
            gui.ticket_info.insert(t.url.clone(), Ok(t.clone()));
            let mut st = app.settings();
            st.items_in_browser = false;
            app.save_settings(st);
            let _ = gui.update(Msg::ItemShow(t.url.clone()));
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 1400.0), gui.view());
            let snap = sim.snapshot(&gui.theme).unwrap();
            let p = std::path::PathBuf::from(png);
            let _ = std::fs::remove_file(&p);
            snap.matches_image(&p).unwrap();
        }
    }

    /// A link in a crew member's own chat opens beside it too; not where
    /// there is no panel.
    #[test]
    fn links_open_beside_a_crew_members_chat() {
        let app = sample_app(&crate::test_dir().join("awak-crew-link-data"));
        let (mut gui, _) = Gui::new(app.clone());
        let here = gui.crews.iter().find(|c| c.active()).unwrap().id.clone();
        let gone = gui.crews.iter().find(|c| !c.active()).unwrap().id.clone();
        let _ = gui.open_crew(gone, CrewTab::Chat);
        assert!(gui.chat_shown() && !gui.panel_shown(), "let go: only to read");
        let _ = gui.open_crew(here.clone(), CrewTab::Board);
        assert!(!gui.panel_shown(), "the board");
        let _ = gui.open_crew(here, CrewTab::Chat);
        let url = "https://github.com/acme/web/issues/77";
        let _ = gui.update(Msg::LinkOpen(url.into()));
        assert!(gui.outputs_open && gui.item_tab.as_deref() == Some(url));
    }

    /// A Jenkins run and a job beside the chat, as PNGs in
    /// $AWAK_SNAPSHOTS/jenkins.
    #[test]
    fn jenkins_panel_snapshots() {
        use crate::jenkins_page::{Head, Listing, Miss, Page as JPage, Run, Stage};
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into())).join("jenkins");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-jenkins-snapshot-data"));
        // Known by the review job's address, whatever the host is called.
        let mut st = app.settings();
        st.jenkins_review_job = "https://build.example.com/job/review".into();
        app.save_settings(st);
        let (mut gui, _) = Gui::new(app.clone());
        let _ = gui.update(Msg::Select("a1".into()));
        let url = "https://build.example.com/job/review/12";
        let _ = gui.update(Msg::LinkOpen(format!("{url}/console")));
        assert_eq!(gui.item_tab.as_deref(), Some(url));
        let _ = gui.update(Msg::JenkinsInfo(url.into(), Err(Miss { message: "Jenkins does not show this without signing in.".into(), setup: true })));
        shot(&gui, &out, "not-signed-in");
        let stage = |n: &str, s: &str, ms| Stage { name: n.into(), state: s.into(), ms };
        let run = Run {
            head: Head { url: url.into(), name: "review #12".into(), state: "running".into(), started: 1_798_000_000_000, ms: 83_000 },
            expected_ms: 140_000,
            job: "https://build.example.com/job/review".into(),
            causes: vec!["Started by user Dana Lee".into()],
            params: vec![("PR_URL".into(), "https://github.com/acme/web/pull/412".into())],
            stages: vec![stage("Checkout", "success", 4_000), stage("Review", "running", 79_000)],
            prs: vec!["https://github.com/acme/web/pull/412".into()],
            log: (1..60).map(|n| format!("[review] step {n}: read src/cart/totals.rs\n")).collect(),
            log_cut: true,
            log_size: 90_000,
            ..Run::default()
        };
        let _ = gui.update(Msg::JenkinsInfo(url.into(), Ok(JPage::Run(Box::new(run.clone())))));
        let _ = gui.update(Msg::JenkinsAskStop(url.into()));
        shot_sized(&gui, &out, "running", 1100.0);
        // A poll that fails keeps what is shown, and says so.
        let _ = gui.update(Msg::JenkinsInfo(url.into(), Err(Miss { message: "Jenkins cannot be reached".into(), setup: false })));
        assert!(gui.jenkins_info[url].is_ok() && gui.jenkins_stale.contains_key(url));
        let mut done = run;
        done.head.state = "failed".into();
        done.tests = Some((2, 40));
        let _ = gui.update(Msg::JenkinsStop(url.into(), false));
        let _ = gui.update(Msg::JenkinsInfo(url.into(), Ok(JPage::Run(Box::new(done)))));
        assert!(gui.jenkins_stale.is_empty());
        let _ = gui.update(Msg::AllComments(url.into()));
        shot_sized(&gui, &out, "failed", 1100.0);
        // Its job: the runs, in a tab of its own.
        let job = "https://build.example.com/job/review";
        let _ = gui.update(Msg::ItemShow(job.into()));
        let head = |n: u32, s: &str| Head { url: format!("{job}/{n}"), name: format!("review #{n}"), state: s.into(), started: 1_798_000_000_000, ms: 140_000 };
        let _ = gui.update(Msg::JenkinsInfo(job.into(), Ok(JPage::Job(Listing { url: job.into(), name: "review".into(), runs: vec![head(12, "failed"), head(11, "success")], ..Listing::default() }))));
        assert_eq!(gui.item_tabs.len(), 2);
        shot(&gui, &out, "job");
    }

    /// Settings → General → Updates: the release channel, picked and saved.
    #[test]
    fn release_channel_setting() {
        let app = sample_app(&crate::test_dir().join("awak-channel-test"));
        let (mut gui, _) = Gui::new(app);
        let _ = gui.update(Msg::ShowSettings);
        assert!(!crate::update::beta_channel(&gui.settings), "stable by default");
        {
            let mut sim = iced_test::simulator::Simulator::with_size(iced::Settings::default(), (1280.0, 2400.0), gui.view());
            assert!(sim.find("Release channel").is_ok());
        }
        // (The simulator does not see radio labels: picked as a click would.)
        let _ = gui.update(Msg::SetField(SettingsField::UpdateChannel("beta")));
        assert!(crate::update::beta_channel(&gui.settings));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _guard = rt.enter();
        let _ = gui.update(Msg::SaveSettings);
        assert_eq!(gui.app.settings().update_channel, "beta");
        let _ = gui.update(Msg::SetField(SettingsField::UpdateChannel("stable")));
        let _ = gui.update(Msg::SaveSettings);
        assert_eq!(gui.app.settings().update_channel, "stable");
    }

    #[test]
    fn snapshots() {
        let out = std::path::PathBuf::from(std::env::var("AWAK_SNAPSHOTS").unwrap_or("/tmp/awak-snapshots".into()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-snapshot-data"));
        let (mut gui, _) = Gui::new(app);
        shot(&gui, &out, "empty");
        let _ = gui.update(Msg::Select("a1".into()));
        shot(&gui, &out, "chat");
        // A job named after its whole prompt, at work: one line, nothing on
        // top of the account and mode menus.
        let name = gui.app.get("a1").unwrap().name;
        gui.app.update("a1", |w| {
            w.name = "implement request in this thread https://acme.slack.com/archives/C0AJB45TSNR/p1796018354520129 and the follow ups".into();
            w.status = Status::Working;
        });
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        shot(&gui, &out, "long-title");
        // A trusted chat in a deep folder: the line under the title stays tidy.
        gui.app.update("a1", |w| {
            w.trusted = true;
            w.cwd = "/Users/dev/Library/Application Support/awak/reviews".into();
        });
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        shot(&gui, &out, "header-trusted");
        // Just updated: what is new, unfolded under the sidebar.
        crate::update::set_whats_new("0.3.4", "- What's new after an update: the release notes under the sidebar, until dismissed.\n- Faster checks before a release.");
        let _ = gui.update(Msg::ToggleWhatsNew);
        shot(&gui, &out, "whats-new");
        let _ = gui.update(Msg::DismissWhatsNew);
        assert!(crate::update::whats_new_now().is_none());
        gui.app.update("a1", |w| {
            w.trusted = false;
            w.cwd = "/home/dev/projects/shop".into();
        });
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        gui.app.update("a1", |w| {
            w.name = name;
            w.status = Status::Idle;
        });
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        // A Remote Control chat (a terminal shown as a chat), waiting for an
        // answer given on the phone or in its terminal.
        gui.app.update("c3", |w| {
            w.chat_view = true;
            w.remote_control = true;
            w.remote_url = Some("https://claude.ai/code/session_x".into());
            w.status = Status::Waiting;
            w.activity = "Claude needs your permission to use Bash".into();
        });
        for e in [json!({"type": "awak_user", "text": "Run the unit tests"}), json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Running them now."}, {"type": "tool_use", "id": "rt1", "name": "Bash", "input": {"command": "npm test"}}]}})] {
            gui.app.record("c3", e);
        }
        let ws = gui.app.get("c3").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        let _ = gui.update(Msg::Select("c3".into()));
        shot(&gui, &out, "rc-chat");
        let _ = gui.update(Msg::Select("a1".into()));
        // Switching account: the menu is off and the steps show.
        gui.app.update("a1", |w| w.moving_to = Some("work".into()));
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        shot(&gui, &out, "switching");
        gui.app.update("a1", |w| w.moving_to = None);
        let ws = gui.app.get("a1").unwrap();
        let _ = gui.on_bus(Out::Ws { ws });
        // A notification while typing: top right, the message box stays clear.
        for c in "Half-typed message".chars() {
            let _ = gui.update(Msg::Composer(text_editor::Action::Edit(text_editor::Edit::Insert(c))));
        }
        let _ = gui.notify(Some("b2".into()), "projects-2 finished".into(), "The session ID is b6f7cfa…".into(), false);
        shot(&gui, &out, "toast");
        // With the "⋯" row and its confirmation open: below both.
        (gui.menu, gui.confirm_delete) = (true, true);
        shot(&gui, &out, "toast-menu");
        (gui.menu, gui.confirm_delete) = (false, false);
        gui.toasts.clear();
        // Trusting a chat asks in the middle; it is about that chat only.
        gui.menu = true;
        let _ = gui.update(Msg::Trust(true));
        shot(&gui, &out, "confirm-trust");
        let here = gui.selected.clone().unwrap();
        let _ = gui.update(Msg::ConfirmClose);
        assert!(!gui.confirm_trust && !gui.app.get(&here).unwrap().trusted, "no is no");
        let _ = gui.update(Msg::Trust(true));
        let _ = gui.update(Msg::Select("b2".into()));
        assert!(!gui.confirm_trust, "not carried over to another chat");
        let _ = gui.update(Msg::Select(here));
        gui.menu = false;
        gui.composer = text_editor::Content::new();
        // A sub-agent card, open, in the chat.
        let mut sub = ChatLog::from_events(&subagent_events());
        let id = sub.subs.keys().next().unwrap().clone();
        sub.toggled.insert(id);
        let saved = gui.logs.insert("a1".into(), sub);
        shot(&gui, &out, "subagent");
        // Sub-agents two levels deep (a real recording): while both run, and
        // after both finished (opened).
        let all = subagent2_events();
        gui.logs.insert("a1".into(), ChatLog::from_events(&all[..10]));
        shot(&gui, &out, "nested-running");
        let mut done = ChatLog::from_events(&all);
        let ids: Vec<String> = done.subs.keys().cloned().collect();
        done.toggled.extend(ids);
        gui.logs.insert("a1".into(), done);
        shot(&gui, &out, "nested-done");
        // Making a skill: the button at the bottom of Your prompts, then the
        // draft and the skills on the Skills page.
        let _ = gui.update(Msg::TogglePrompts);
        shot(&gui, &out, "prompts-make-skill");
        let _ = gui.update(Msg::TogglePrompts);
        let md = "---\nname: release-shop\ndescription: Releases the shop app: bumps the version, tags it and watches the release build. Use when asked to release or ship the shop.\n---\n\n## Steps\n1. Bump the version in package.json.\n2. `git tag -a v<version>` and push the tag.\n";
        crate::skills::propose(&gui.app, "a1", md).unwrap();
        gui.skill_drafts = crate::skills::drafts(&gui.app);
        let _ = gui.update(Msg::ShowSkills);
        gui.skills = vec![
            crate::skills::Skill { name: "jira-validation".into(), description: "Checks a Jira ticket has what the team needs before work starts. Use when a ticket is picked up.".into(),
                path: "/home/dev/.claude/skills/jira-validation/SKILL.md".into(), place: crate::skills::Place::Everywhere, accounts: vec!["Default".into(), "work".into()], made: Some("from api · 09 Dec 2026".into()) },
            crate::skills::Skill { name: "wrangler".into(), description: "Cloudflare Workers CLI: deploy, dev, secrets.".into(),
                path: "/home/dev/.claude/plugins/cache/cloudflare/cloudflare/1.0.4/skills/wrangler/SKILL.md".into(), place: crate::skills::Place::Plugin("cloudflare@cloudflare".into()), accounts: vec!["Default".into()], made: None },
            crate::skills::Skill { name: "ci-job".into(), description: "Reads a failed CI job's log and finds the first real error.".into(),
                path: "/home/dev/projects/shop/.claude/skills/ci-job/SKILL.md".into(), place: crate::skills::Place::Project("/home/dev/projects/shop".into()), accounts: vec![], made: None },
        ];
        let id = gui.skill_drafts[0].id.clone();
        let _ = gui.update(Msg::SkillToggle(id));
        shot(&gui, &out, "skills");
        gui.page = Page::Workspace;
        // A plugin: its sidebar section and page, and its settings.
        gui.plugins = vec![crate::plugins::View {
            name: "jenkins".into(),
            status: "running".into(),
            info: json!({"version": "0.1.0", "description": "Jenkins builds in awak",
                "contributes": {"pages": [{"id": "builds", "title": "Jenkins builds", "icon": "🔧"}], "sidebar": {"title": "Jenkins"},
                    "settings": [{"key": "url", "label": "Jenkins URL", "type": "string"}, {"key": "token", "label": "API token", "type": "secret"},
                                 {"key": "crew", "label": "Crew member for failed builds", "type": "string"}]}}),
            sidebar: vec![json!({"id": "deploy-api", "title": "deploy-api", "subtitle": "#412 · 3 min ago", "status": "failed"}),
                          json!({"id": "web", "title": "web", "subtitle": "#88 · building", "status": "running"}),
                          json!({"id": "docs", "title": "docs", "status": "ok"})],
            settings: HashMap::from([("url".into(), "https://ci.example.com".into()), ("crew".into(), "Haruka".into())]),
            secret_set: vec!["token".into()],
            ..Default::default()
        }];
        gui.page = Page::Plugin;
        gui.plugin_page = Some(plugin_view::OpenPage {
            plugin: "jenkins".into(),
            page: "builds".into(),
            view: Some(json!({"title": "Jenkins builds", "blocks": [
                {"type": "text", "text": "3 jobs on https://ci.example.com. Failed builds can go to Haruka."},
                {"type": "items", "items": [
                    {"id": "deploy-api", "title": "deploy-api #412", "subtitle": "failed 3 min ago · main", "status": "failed", "url": "https://ci/job/deploy-api/412",
                     "actions": [{"id": "build", "label": "Rebuild"}, {"id": "crew", "label": "Give to Haruka", "style": "primary"}]},
                    {"id": "web", "title": "web #88", "subtitle": "building, 1 min in", "status": "running", "actions": [{"id": "stop", "label": "Stop", "style": "danger"}]},
                    {"id": "docs", "title": "docs #31", "subtitle": "ok 1 h ago", "status": "ok", "actions": [{"id": "build", "label": "Build"}]}]},
                {"type": "table", "columns": ["Job", "Last", "Took"], "rows": [["deploy-api", "#412", "4m 10s"], ["web", "#88", "…"], ["docs", "#31", "52s"]]},
                {"type": "form", "id": "trigger", "fields": [{"key": "job", "label": "Job", "type": "select", "options": ["deploy-api", "web", "docs"]},
                                                              {"key": "branch", "label": "Branch", "type": "string", "value": "main"}], "submit": "Build"}]})),
            ..Default::default()
        });
        shot(&gui, &out, "plugin-page");
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SettingsTab("plugins"));
        shot(&gui, &out, "plugin-settings");
        let _ = gui.update(Msg::SettingsTab("general"));
        gui.plugins.clear();
        gui.plugin_page = None;
        let _ = gui.update(Msg::Select("a1".into()));
        // A session on the phone: the header's Remote Control link.
        app_rc(&mut gui, "a1");
        shot(&gui, &out, "remote-control");
        // Message marks: ✓✓ read, ✓ with Claude, ⏳ waiting (Edit, Send now).
        gui.app.update("a1", |w| w.status = Status::Working);
        gui.workspaces = gui.app.list();
        gui.logs.insert("a1".into(), ChatLog::from_events(&[
            json!({"type": "awak_user", "text": "Add a discount field to the cart", "uuid": "m1", "held": false}),
            json!({"type": "awak_taken", "uuid": "m1"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "On it: reading the cart code."}]}}),
            json!({"type": "awak_user", "text": "provide enough doc on how to use it", "uuid": "m2", "held": false}),
            json!({"type": "awak_user", "text": "you can publish it to the site", "uuid": "m3", "held": true}),
        ]));
        shot(&gui, &out, "message-marks");
        // The Outputs panel: the links and files a job made.
        gui.logs.insert("a1".into(), ChatLog::from_events(&[
            json!({"type": "awak_user", "text": "Build the shop android app in jenkins. Repo: https://github.com/acme/shop-app, ticket https://acme.atlassian.net/browse/PROJ-5669"}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Write", "input": {"file_path": "/home/dev/projects/shop-app/Jenkinsfile", "content": "…"}}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "gh pr create -R acme/shop-app --draft"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "content": "https://github.com/acme/shop-app/pull/755"}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Done.\n\n- [PR-755 #1](https://ci.example.com/job/GitHub/job/acme/job/TEAM/job/APPS/job/shop-app/job/PR-755/1/): failed on Sonar.\n- [PR-755 #2](https://ci.example.com/job/GitHub/job/acme/job/TEAM/job/APPS/job/shop-app/job/PR-755/2/): SUCCESS, 6m 38s.\n\nFix for the AI agent: https://github.com/acme/ci-jobs/pull/221\nTicket: https://acme.atlassian.net/browse/PROJ-5669\nReport: https://claude.ai/artifact/ExampleArtifact123"}]}}),
        ]));
        gui.outputs_open = true;
        shot(&gui, &out, "outputs");
        gui.outputs_open = false;
        let _ = gui.update(Msg::TogglePrompts);
        shot(&gui, &out, "prompts");
        let _ = gui.update(Msg::PromptsFilter("jenkins".into()));
        shot(&gui, &out, "prompts-filtered");
        let _ = gui.update(Msg::TogglePrompts);
        // Search in the chat: the matches counted, the newest outlined.
        let _ = gui.update(Msg::SearchOpen);
        let sel = gui.selected.clone().unwrap();
        gui.logs.insert(sel, ChatLog::from_events(&[
            json!({"type": "awak_user", "text": "Build the shop app for PR-755 in jenkins"}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "PR-755 #1 failed on Sonar: two new code smells in CartView."}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Fixed both. Running it again."}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "PR-755 #2: SUCCESS, 6m 38s."}]}}),
        ]));
        let _ = gui.update(Msg::SearchText("pr-755".into()));
        let hits = gui.search_hits("pr-755");
        assert!(hits.len() >= 2 && gui.search_hit == hits.len() - 1, "{hits:?}");
        shot(&gui, &out, "search");
        let _ = gui.update(Msg::SearchNext(true));
        assert_eq!(gui.search_hit, hits.len() - 2, "↑: the one before");
        let _ = gui.update(Msg::SearchClose);
        assert!(gui.search.is_none());
        // Reviews: open ones listed, finished ones under History.
        let now = chrono::Utc::now();
        let rv = |n: u64, state: &str, title: &str, by: &str, blockers: serde_json::Value| serde_json::from_value::<crate::review::Review>(json!({
            "url": format!("https://github.com/acme/api/pull/{n}"), "repo": "acme/api", "number": n, "title": title, "author": by,
            "state": state, "started_at": now, "updated_at": now, "blockers": blockers})).unwrap();
        gui.reviews = vec![
            rv(88, "approved", "Cache user lookups", "lee", json!(null)),
            rv(90, "commented", "My own refactor", "me", json!(null)),
            rv(91, "reviewing", "Bump axum", "sam", json!(null)),
            rv(219, "waiting_fix", "Add retry to the upload client", "dana", json!([1, 3])),
        ];
        // A review whose chat asks for a permission: ringed, "has a question".
        gui.reviews[2].workspace = gui.workspaces.iter().find(|w| w.status == Status::Waiting).map(|w| w.id.clone());
        assert!(gui.reviews[2].workspace.is_some(), "the sample has a chat waiting on the user");
        gui.reviews[3].repo = "acme/build-scripts".into();
        gui.review_box = Some("https://github.com/acme/api/pull/92".into());
        gui.show_old_reviews = true;
        shot(&gui, &out, "reviews");
        gui.review_box = None;
        // One opened: its whole title, and its buttons under it.
        let _ = gui.update(Msg::ReviewMore(gui.reviews[3].url.clone()));
        shot(&gui, &out, "reviews-open");
        let _ = gui.update(Msg::ReviewMore(gui.reviews[3].url.clone()));
        // One that needs the user's OK: ringed, with its two buttons.
        let mut ok = rv(94, "waiting_fix", "Change the refund rules", "lee", json!([0, 2]));
        ok.hold = Some("Changes how customers get their money back".into());
        assert!(crate::review::needs_ok(&ok));
        gui.reviews.push(ok);
        shot(&gui, &out, "reviews-ok");
        gui.reviews.pop();
        // Long names, titles and reasons wrap: nothing cut off or drawn
        // under the buttons.
        let mut long = rv(1287, "waiting_fix", "Move the product catalogue to the new search service (12 category pages, with a fallback for each language)", "dana", json!([2, 2]));
        long.repo = "acme/product-catalogue-search-service-api".into();
        long.hold = Some("Changes what customers see in search; needs your OK before approving once the open comments are resolved".into());
        gui.reviews.insert(0, long);
        gui.show_old_reviews = false;
        let _ = gui.update(Msg::ReviewMore(gui.reviews[0].url.clone()));
        shot(&gui, &out, "reviews-long");
        let _ = gui.update(Msg::ReviewMore(gui.reviews[0].url.clone()));
        assert!(gui.review_open.is_empty());
        // Many: two lines each, five of them and what waits on the user.
        let before = gui.reviews.clone();
        for n in 1..=7 {
            let mut r = rv(300 + n, "waiting", "Show delivery dates on the checkout page", "dana", json!(null));
            r.waiting_for = Some("a test order from the new checkout page linked on the PR; docs#12 merged and published".into());
            gui.reviews.push(r);
        }
        shot(&gui, &out, "reviews-many");
        {
            let mut ui = iced_test::simulator(gui.view());
            assert!(ui.find("docs#12").is_err() && ui.find("▸ 5 more").is_ok() && ui.find("api#91").is_ok());
        }
        let _ = gui.update(Msg::ReviewsAll);
        assert!(iced_test::simulator(gui.view()).find("▾ Show fewer").is_ok());
        let _ = gui.update(Msg::ReviewsAll);
        gui.reviews = before;
        gui.reviews.remove(0);
        // Renaming from the title.
        let _ = gui.update(Msg::EditTitle(true));
        shot(&gui, &out, "title-edit");
        let _ = gui.update(Msg::EditTitle(false));
        // A chat stopped by the usage limit: the reason in the sidebar.
        gui.app.update("d4", |w| {
            w.status = Status::Error;
            w.problem = Some("You've hit your 5-hour limit · resets 8:10pm (Asia/Jakarta)".into());
        });
        gui.workspaces = gui.app.list();
        shot(&gui, &out, "problem");
        // A message with a pasted image and a file: a thumbnail and a chip,
        // not their paths.
        let png = crate::uploads::save(&gui.app.data, "pasted-20261124-160027.png", include_bytes!("../../../../assets/icon-512.png")).unwrap();
        let pdf = crate::uploads::save(&gui.app.data, "GCP cost report.pdf", b"%PDF").unwrap();
        let mut att = ChatLog::default();
        crate::complete::learn(&gui.app, "/home/dev/projects/shop", vec!["code-review".into()]);
        att.push(&json!({"type": "awak_user", "text": format!("make this ready https://github.com/acme/shop/pull/8 and do /code-review, check @src/cart.rs too\n{}\n{}", png.display(), pdf.display())}));
        gui.logs.insert("a1".into(), att);
        shot(&gui, &out, "attachments");
        if let Some(l) = saved {
            gui.logs.insert("a1".into(), l);
        }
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
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SetField(SettingsField::WorkerModel("haiku-test".into())));
        shot(&gui, &out, "settings");
        // The release channel, under Updates: Beta picked.
        let _ = gui.update(Msg::SetField(SettingsField::UpdateChannel("beta")));
        shot_sized(&gui, &out, "settings-updates", 1700.0);
        // Leaving with that change not saved: asked first; Discard goes on.
        let _ = gui.update(Msg::ShowSchedules);
        assert_eq!((gui.page, gui.leaving.as_ref().map(|l| l.0)), (Page::Settings, Some(Page::Schedules)), "stays, and asks");
        shot(&gui, &out, "settings-unsaved");
        let _ = gui.update(Msg::StayInSettings);
        assert!(gui.leaving.is_none() && gui.settings.crew_worker_model == "haiku-test", "Stay keeps the change");
        let _ = gui.update(Msg::ShowSchedules);
        let _ = gui.update(Msg::LeaveSettings(false));
        assert_eq!(gui.page, Page::Schedules);
        assert_ne!(gui.app.settings().crew_worker_model, "haiku-test", "discarded");
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SetField(SettingsField::WorkerModel("haiku-test".into())));
        let _ = gui.update(Msg::ShowSchedules);
        // Saving hands queued jobs out (a tokio task).
        let rt = tokio::runtime::Runtime::new().unwrap();
        let entered = rt.enter();
        let _ = gui.update(Msg::LeaveSettings(true));
        drop(entered);
        assert_eq!((gui.page, gui.app.settings().crew_worker_model.as_str()), (Page::Schedules, "haiku-test"), "saved, then gone");
        let _ = gui.update(Msg::ShowSettings);
        // Accounts, plan usage per account, speed and tokens.
        let mut s = gui.app.settings();
        s.accounts = vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: "~/.claude-work".into(), agent: Default::default() }];
        s.account = crate::app::AUTO_ACCOUNT.into();
        s.crew_worker_model = "sonnet".into();
        // Work keeps a buffer in each window: 90% of 5 hours, 70% of its week.
        s.account_caps = [("work".to_string(), 90u8)].into_iter().collect();
        s.account_week_caps = Some([("work".to_string(), 70u8), ("default".to_string(), 95u8)].into_iter().collect());
        s.account_models = HashMap::from([("work".to_string(), "opus".to_string())]);
        s.account_efforts = HashMap::from([("work".to_string(), "high".to_string())]);
        gui.app.save_settings(s);
        let now = chrono::Utc::now().timestamp();
        for (id, u) in [
            ("default", crate::app::Usage { five_hour: Some((0.12, now + 7200)), seven_day: Some((0.42, now + 300_000)), ..Default::default() }),
            ("work", crate::app::Usage { five_hour: Some((0.71, now + 3600)), seven_day: Some((0.2, now + 300_000)), ..Default::default() }),
        ] {
            gui.app.set_usage(Some(id), u.clone());
            gui.usages.insert(id.into(), u);
        }
        let _ = gui.update(Msg::ShowSettings);
        gui.account_status.insert("default".into(), Some(ops::AccountStatus { logged_in: true, email: Some("dev@example.com".into()), slack: Some(false), ..Default::default() }));
        gui.account_status.insert("work".into(), Some(ops::AccountStatus { logged_in: false, email: None, ..Default::default() }));
        // Settings, one tab at a time.
        for tab in ["general", "accounts", "speed", "chat", "jira", "backup"] {
            let _ = gui.update(Msg::SettingsTab(tab));
            shot(&gui, &out, &format!("settings-{tab}"));
        }
        let _ = gui.update(Msg::SettingsTab("general"));
        // Knowledge: a folder, its index and a search.
        let docs = crate::test_dir().join("awak-snapshot-docs");
        let _ = std::fs::remove_dir_all(&docs);
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("billing.md"), "# Billing\n\nInvoices round tax per line, then sum.\nSee compute_invoice_tax in src/billing.rs.\n").unwrap();
        let mut s = gui.app.settings();
        s.knowledge = vec![docs.display().to_string()];
        gui.app.save_settings(s);
        gui.page = Page::Knowledge;
        gui.knowledge.indexes = Some(gui.app.rag.refresh(std::slice::from_ref(&docs)));
        gui.knowledge.query = "invoice tax".into();
        gui.knowledge.hits = Some(gui.app.rag.search(std::slice::from_ref(&docs), "invoice tax", 5));
        assert!(!gui.knowledge.hits.as_ref().unwrap().is_empty(), "knowledge search found nothing");
        shot(&gui, &out, "knowledge");
        // Which account each message went to, and each reply ran on.
        gui.app.insert(serde_json::from_value(json!({"id": "moved", "name": "Add a discount field", "cwd": "/home/dev/projects/shop", "kind": "chat",
            "permission_mode": "default", "status": "idle", "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now()})).unwrap());
        let say = |ev: serde_json::Value| gui.app.record("moved", ev);
        say(json!({"type": "awak_user", "text": "Add a discount field to the cart.", "uuid": "a1", "held": false}));
        say(json!({"type": "awak_taken", "uuid": "a1"}));
        say(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "The field is in the cart form. Next: the tests."}]}}));
        say(json!({"type": "result", "subtype": "success", "result": "The field is in the cart form. Next: the tests.", "is_error": false, "duration_ms": 33_000}));
        say(json!({"type": "awak_note", "text": "Default hit its usage limit: moving to Work, the account with the most plan left, and carrying on."}));
        gui.app.update("moved", |w| w.account = Some("work".into()));
        let say = |ev: serde_json::Value| gui.app.record("moved", ev);
        say(json!({"type": "awak_user", "from": "awak", "text": "Your last account hit its usage limit, so this chat moved to another one. Continue where you left off.", "uuid": "a2", "held": false}));
        say(json!({"type": "awak_taken", "uuid": "a2"}));
        say(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Tests added for the discount field: 6 pass."}]}}));
        say(json!({"type": "result", "subtype": "success", "result": "Tests added for the discount field: 6 pass.", "is_error": false, "duration_ms": 71_000}));
        gui.workspaces = gui.app.list();
        let _ = gui.update(Msg::Select("moved".into()));
        shot(&gui, &out, "message-accounts");
        gui.app.workspaces.lock().unwrap().retain(|w| w.id != "moved");
        gui.workspaces = gui.app.list();
        // The New workspace form offers the accounts.
        let _ = gui.update(Msg::ShowNew);
        let _ = gui.update(Msg::NewAccount(Choice("work".into(), "Work".into())));
        shot_sized(&gui, &out, "new-account", 1000.0);
        let _ = gui.update(Msg::ShowHire);
        let _ = gui.update(Msg::HireName("Maya".into()));
        for c in "Pairs with our junior developers; patient, explains the why.".chars() {
            let _ = gui.update(Msg::HireBrief(text_editor::Action::Edit(text_editor::Edit::Insert(c))));
        }
        let _ = gui.update(Msg::Suggested(crate::crew::suggest_by_keywords(&gui.hire.brief.text())));
        shot(&gui, &out, "hire");
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        shot(&gui, &out, "crew-chat");
        // A character change in words: Claude's proposal, old → new.
        let mut traits = gui.crews[0].traits;
        traits.formality = 4;
        traits.humor = 4;
        gui.char_edit = Some(CharEdit {
            ask: "less formal, a bit of humor; she also reviews infra changes".into(),
            busy: false,
            proposal: Some(crate::crew::Character { preset: "Custom".into(), traits, brief: "Writes and reviews backend and infra changes".into(),
                why: "Less formal with a little humor; infra reviews added to her role.".into() }),
        });
        shot(&gui, &out, "crew-character");
        gui.char_edit = None;
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        shot(&gui, &out, "crew-board");
        // Long instructions: written in the job dialog; closed, the board
        // keeps them (the button counts their lines).
        let _ = gui.update(Msg::JobTitle("security-scan JIRA tickets".into()));
        let _ = gui.update(Msg::JobDialog(true));
        gui.job_prompt = text_editor::Content::with_text("Go through the security scan results and create a JIRA ticket for each finding.\n\nGroup them by service, and decide which channel we should share JIRA tickets in this epic.\n\nList first the assignment list here before real posting. And in the post, mention that this is related to security scan and ask confirmation from @channel if the tickets are confirmed as bug or not.");
        shot(&gui, &out, "crew-job-dialog");
        let _ = gui.update(Msg::JobDialog(false));
        shot(&gui, &out, "crew-board-instructions");
        gui.job_prompt = text_editor::Content::new();
        let _ = gui.update(Msg::JobTitle(String::new()));
        // Pinned while queued and while running: both stay in the sidebar.
        for j in gui.jobs.clone().iter().filter(|j| j.crew == "c1" && matches!(j.column, crate::crew::Column::Backlog | crate::crew::Column::Doing)) {
            let _ = gui.update(Msg::PinJob(j.id.clone(), true));
        }
        gui.jobs = gui.app.jobs.lock().unwrap().clone();
        shot(&gui, &out, "crew-pinned");
        let first = gui.jobs.iter().find(|j| j.crew == "c1" && j.pinned).map(|j| j.id.clone());
        gui.job_menu = first;
        gui.menu_at = iced::Point::new(150.0, 270.0);
        shot(&gui, &out, "crew-job-menu");
        gui.job_menu = None;
        // A job that failed: in the sidebar (⚠, red) until its chat is opened.
        if let Some(j) = gui.app.jobs.lock().unwrap().iter_mut().find(|j| j.crew == "c1" && j.column == crate::crew::Column::Done) {
            j.failed = true;
            j.error_seen = false;
        }
        gui.jobs = gui.app.jobs.lock().unwrap().clone();
        shot(&gui, &out, "job-failed");
        // A job's chat open: its line in the sidebar is highlighted.
        let _ = gui.update(Msg::OpenJob("g7".into()));
        shot(&gui, &out, "job-open");
        let _ = gui.update(Msg::AskFire);
        shot(&gui, &out, "crew-letgo");
        let _ = gui.update(Msg::CancelFire);
        let _ = gui.update(Msg::ShowTeam);
        shot(&gui, &out, "team-board");
        let _ = gui.update(Msg::ToggleArchived);
        let _ = gui.update(Msg::OpenCrew("c3".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Report));
        shot(&gui, &out, "crew-archived");
        // Tokens each chat and job used (and their API price), and checks
        // awak did without AI: the report, the job cards and Usage show them.
        let ids: Vec<String> = gui.app.list().iter().filter(|w| w.crew.is_some() || w.job.is_some()).map(|w| w.id.clone()).collect();
        for (i, id) in ids.iter().enumerate() {
            let n = i as u64 + 1;
            gui.app.update(id, |w| {
                w.last_model = "claude-opus-5-5".into();
                w.tokens_in = 18_000 * n;
                w.tokens_out = 6_500 * n;
                w.tokens_cached = 420_000 * n;
                w.context_tokens = 40_000 + 8_000 * n;
                w.api_usd = crate::cost::turn_usd(&w.last_model, 4_000 * n, 14_000 * n, w.tokens_cached, w.tokens_out);
                w.saved_compact = 360_000 * n;
                w.saved_compact_usd = crate::cost::turn_usd(&w.last_model, 0, 0, w.saved_compact, 0);
                if w.job.is_some() {
                    w.saved_model_usd = 0.85 * n as f64;
                }
            });
        }
        // Searches whose hits came from bigger files than they returned.
        let src = gui.app.data.join("cart.rs");
        std::fs::write(&src, "x".repeat(48_000)).unwrap();
        let hit = crate::rag::Hit { path: src.display().to_string(), start: 1, end: 20, score: 1.0, text: String::new() };
        for _ in 0..41 {
            crate::savings::search(&gui.app, &ids[0], std::slice::from_ref(&hit), &"x".repeat(2_400));
        }
        for (kind, times) in [("pr", 96), ("teams", 140), ("review", 36), ("page", 22)] {
            for i in 0..times {
                crate::savings::avoided(&gui.app, &ids[i % ids.len()], kind);
            }
        }
        gui.workspaces = gui.app.list();
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        let _ = gui.update(Msg::CrewTab(CrewTab::Report));
        shot(&gui, &out, "crew-report");
        let _ = gui.update(Msg::CrewTab(CrewTab::Memory));
        shot(&gui, &out, "crew-memory");
        // The web app served from the window: the strip at the sidebar's foot.
        {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
            rt.block_on(crate::web::serve_window(gui.app.clone(), addr)).unwrap();
            let mut s = gui.app.settings();
            s.serve_web = true;
            gui.app.save_settings(s);
            shot(&gui, &out, "web-on");
            crate::web::stop_window();
            let mut s = gui.app.settings();
            s.serve_web = false;
            gui.app.save_settings(s);
        }
        let _ = gui.update(Msg::ShowUsage);
        shot_sized(&gui, &out, "usage", 1000.0);
        // A range of days: the custom one, typed.
        let _ = gui.update(Msg::UsagePreset("custom"));
        shot_sized(&gui, &out, "usage-range", 1000.0);
        let _ = gui.update(Msg::UsagePreset("all"));
        // A job's chat: what it used, under the message box.
        let _ = gui.update(Msg::OpenJob("g7".into()));
        shot(&gui, &out, "status-line");
        // Routine checks on a chat: a Slack schedule and a page watch, two
        // quiet runs (in the panel only) and one that found something.
        {
            let now = chrono::Utc::now();
            gui.app.schedules.lock().unwrap().push(crate::sched::Schedule {
                id: "rs1".into(), name: crate::review::SLACK_SCHEDULE.into(), cron: "*/5 * * * *".into(), workspace: "d4".into(), prompt: "Check Slack".into(), enabled: true,
                last_run: Some(now - chrono::TimeDelta::minutes(2)), next_run: Some(now + chrono::TimeDelta::minutes(3)), last_error: None, held_since: None, held_told: false,
            });
            gui.watches.push(serde_json::from_value(serde_json::json!({"id": "pw1", "workspace": "d4", "name": "Teams Activity", "url": "https://teams.microsoft.com/v2/", "prompt": "", "every": 5,
                "last": now - chrono::TimeDelta::minutes(1), "next": now + chrono::TimeDelta::minutes(4)})).unwrap());
            for (from, reply) in [("schedule Slack check", "Nothing new in Slack."), ("awak watch", "Nothing to do."), ("schedule Slack check", "Lee asked you to review #256 in #ci-builds: I started the review.")] {
                gui.app.record("d4", serde_json::json!({"type": "awak_user", "text": "Check Slack with the Slack tool for what is new since your last check.", "from": from}));
                gui.app.record("d4", serde_json::json!({"type": "result", "subtype": "success", "result": reply}));
            }
            let _ = gui.update(Msg::Select("d4".into()));
            let _ = gui.update(Msg::ToggleRoutine);
            shot(&gui, &out, "routine");
            let _ = gui.update(Msg::ToggleRoutine);
        }
        // The Concierge and Replies moved above Reviews (Settings → Sidebar).
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SidebarMove(3, true));
        let _ = gui.update(Msg::SidebarMove(2, true));
        let _ = gui.update(Msg::SidebarMove(3, true));
        assert_eq!(gui.settings.sidebar_order(), ["crew", "chats", "replies", "reviews"]);
        shot(&gui, &out, "sidebar-order");
        let _ = gui.select("b2".into());
        let (q1, q2) = ("Which database should the cart use?", "Which checks should run before merging?");
        let _ = gui.update(Msg::Choose("r2".into(), q1.into(), "Postgres".into(), false));
        let _ = gui.update(Msg::Choose("r2".into(), q2.into(), "Lint".into(), true));
        let _ = gui.update(Msg::Choose("r2".into(), q2.into(), "Unit tests".into(), true));
        let _ = gui.update(Msg::TypeAnswer("r2".into(), q2.into(), "security scan".into()));
        shot(&gui, &out, "question");
        gui.page = Page::Workspace;
        let _ = gui.notify(Some("b2".into()), "reviewer finished".into(), "The diff looks good.".into(), false);
        let _ = gui.select("c3".into());
        shot(&gui, &out, "terminal-stopped");
    }

    /// Budgets and forecasts, drawn: the sidebar's forecast line, a chat and
    /// a job paused at a budget with their buttons, the budget fields (job,
    /// crew member, Settings) and the Usage page's forecast. PNGs go to
    /// $AWAK_BUDGET_SNAPSHOTS (default /tmp/awak-budget-snapshots).
    #[test]
    fn budget_snapshots() {
        use crate::budget::Pause;
        let out = std::path::PathBuf::from(std::env::var("AWAK_BUDGET_SNAPSHOTS").unwrap_or("/tmp/awak-budget-snapshots".into()));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let app = sample_app(&crate::test_dir().join("awak-budget-snapshot-data"));
        let mut s = app.settings();
        s.accounts = vec![crate::app::Account { id: "work".into(), name: "Work".into(), config_dir: "~/.claude-work".into(), ..Default::default() }];
        s.day_budget = 10.0;
        app.save_settings(s);
        // The default account: 30 points in the last hour of its 5 hours,
        // so it runs out before the reset; Work, steady and low.
        let now = chrono::Utc::now().timestamp();
        let usage = |short: f64, long: f64| crate::app::Usage { five_hour: Some((short, now + 3 * 3600)), seven_day: Some((long, now + 3 * 86_400)), ..Default::default() };
        crate::budget::note_usage(&app, "default", &usage(0.2, 0.55), now - 3600);
        crate::budget::note_usage(&app, "default", &usage(0.5, 0.62), now);
        crate::budget::note_usage(&app, "work", &usage(0.10, 0.20), now - 3600);
        crate::budget::note_usage(&app, "work", &usage(0.12, 0.21), now);
        for (id, u) in [("default", usage(0.5, 0.62)), ("work", usage(0.12, 0.21))] {
            app.set_usage(Some(id), u);
        }
        crate::usage_db::add(&app, "a1", "default", "turn", crate::usage_db::Add { n: 3, tin: 900_000, tokens: 900_000, usd: 6.4, ..Default::default() });
        // Rina: $2 per job and $8 a day; her running job stopped at its budget.
        {
            let mut crews = app.crews.lock().unwrap();
            crews[0].job_budget = Some(2.0);
            crews[0].day_budget = Some(8.0);
            let mut jobs = app.jobs.lock().unwrap();
            let j = jobs.iter_mut().find(|j| j.id == "j2").unwrap();
            j.column = crate::crew::Column::Backlog;
            j.paused = Some(Pause { scope: "job:j2".into(), what: "this job's budget".into(), limit: 2.0, used: 2.31, day: crate::usage_db::today(), cut: true, held: vec![] });
        }
        app.save_crew();
        app.update("g7", |w| {
            w.status = Status::Idle;
            w.activity.clear();
            w.api_usd = 2.31;
        });
        // The chat "api": paused at awak's day budget, a message waiting.
        app.update("a1", |w| {
            w.status = Status::Idle;
            w.pending.clear();
            w.budget_pause = Some(Pause { scope: "day".into(), what: "awak's budget for today".into(), limit: 10.0, used: 10.4, day: crate::usage_db::today(), cut: false, held: vec![("Run the tests again".into(), Some("reviewer".into()))] });
        });
        let (mut gui, _) = Gui::new(app);
        for id in ["default", "work"] {
            let u = gui.app.usages.lock().unwrap().get(id).cloned().unwrap();
            gui.usages.insert(id.into(), u);
        }
        shot(&gui, &out, "sidebar-forecast");
        let _ = gui.update(Msg::Select("a1".into()));
        shot(&gui, &out, "chat-paused");
        let _ = gui.update(Msg::OpenCrew("c1".into()));
        let _ = gui.update(Msg::CrewTab(CrewTab::Board));
        shot(&gui, &out, "job-paused");
        let _ = gui.update(Msg::CrewBudgetEdit);
        assert_eq!(gui.crew_budget, Some(("$2".to_string(), "$8".to_string())));
        let _ = gui.update(Msg::CrewBudgetDay("20M".into()));
        shot(&gui, &out, "crew-budget");
        let _ = gui.update(Msg::CrewBudgetCancel);
        let _ = gui.update(Msg::JobDialog(true));
        let _ = gui.update(Msg::JobBudget("$5".into()));
        shot(&gui, &out, "job-dialog-budget");
        let _ = gui.update(Msg::JobDialog(false));
        let _ = gui.update(Msg::OpenJob("g7".into()));
        shot(&gui, &out, "job-chat-paused");
        let _ = gui.update(Msg::ShowUsage);
        shot_sized(&gui, &out, "usage-forecast", 1300.0);
        let _ = gui.update(Msg::ShowSettings);
        let _ = gui.update(Msg::SettingsTab("speed"));
        shot_sized(&gui, &out, "settings-budget", 1000.0);
        // Typed in dollars or tokens: kept in dollars.
        let _ = gui.update(Msg::SetField(SettingsField::DayBudget("$12.50".into())));
        assert_eq!(gui.settings.day_budget, 12.5);
        let rate = crate::budget::rate(&gui.app);
        let _ = gui.update(Msg::SetField(SettingsField::DayBudget("20M".into())));
        assert!((gui.settings.day_budget - 20e6 * rate).abs() < 1e-9);
        let _ = gui.update(Msg::SetField(SettingsField::DayBudget("lots".into())));
        assert!((gui.settings.day_budget - 20e6 * rate).abs() < 1e-9, "not a budget: the last one stays until it is");
        let _ = gui.update(Msg::SettingsTab("accounts"));
        shot_sized(&gui, &out, "settings-accounts-forecast", 1000.0);
    }
}
