//! Crew mode: hired Claude agents with a name, a character, a job board and
//! their own memory.
//!
//! A crew member is a chat workspace (their "desk") that you talk to. Work
//! given to them becomes jobs on their board; awak runs each job in its own
//! hidden worker workspace (a sub-agent), at most `crew_max_subagents` at a
//! time, so the crew member stays available. Finished jobs go to Done with
//! the human. A job in a git repository gets its own branch and worktree
//! (worktree.rs), so jobs running at once never step on each other.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;

use crate::app::{Kind, Out, Shared, Status};
use crate::ops::{self, NewWs};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Gender {
    #[default]
    Female,
    Male,
    Nonbinary,
}

impl Gender {
    pub const ALL: [Gender; 3] = [Gender::Female, Gender::Male, Gender::Nonbinary];

    pub fn label(self) -> &'static str {
        match self {
            Gender::Female => "Female",
            Gender::Male => "Male",
            Gender::Nonbinary => "Non-binary",
        }
    }

    pub fn pronouns(self) -> &'static str {
        match self {
            Gender::Female => "she/her",
            Gender::Male => "he/him",
            Gender::Nonbinary => "they/them",
        }
    }
}

/// The quality bar every crew member and sub-agent works to. A crew
/// member's character never changes this; it only shapes how they talk.
pub const WORK_STANDARD: &str = "Your personality only shapes how you talk to the user. It never changes how you \
work: every job gets your best. Understand the task fully before changing anything, be thorough, verify your \
work (run the tests and the build, check the result yourself), handle edge cases and errors, question \
assumptions that look wrong, and choose the best solution, not the quickest one. If something unclear really \
matters, ask; otherwise use good judgment and say what you assumed.";

/// Personality: how a crew member communicates, each 0 to 10. It does not
/// affect the quality of their work (see WORK_STANDARD).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct Traits {
    pub verbosity: u8,
    pub formality: u8,
    pub warmth: u8,
    pub directness: u8,
    pub humor: u8,
    /// How often they keep the user posted.
    pub updates: u8,
}

impl Default for Traits {
    fn default() -> Self {
        Traits { verbosity: 5, formality: 5, warmth: 5, directness: 5, humor: 3, updates: 5 }
    }
}

/// The sliders: (name, low end, high end).
pub const TRAIT_LABELS: [(&str, &str, &str); 6] = [
    ("Verbosity", "short and to the point", "explains in detail"),
    ("Formality", "casual", "formal"),
    ("Warmth", "matter-of-fact", "warm and encouraging"),
    ("Directness", "diplomatic", "blunt"),
    ("Humor", "serious", "playful"),
    ("Updates", "reports when done", "keeps you posted"),
];

impl Traits {
    pub fn get(&self, i: usize) -> u8 {
        [self.verbosity, self.formality, self.warmth, self.directness, self.humor, self.updates][i]
    }

    pub fn set(&mut self, i: usize, v: u8) {
        let v = v.min(10);
        match i {
            0 => self.verbosity = v,
            1 => self.formality = v,
            2 => self.warmth = v,
            3 => self.directness = v,
            4 => self.humor = v,
            _ => self.updates = v,
        }
    }
}

pub struct Preset {
    pub name: &'static str,
    pub blurb: &'static str,
    pub traits: Traits,
}

const fn t(verbosity: u8, formality: u8, warmth: u8, directness: u8, humor: u8, updates: u8) -> Traits {
    Traits { verbosity, formality, warmth, directness, humor, updates }
}

pub const PRESETS: [Preset; 7] = [
    Preset { name: "Balanced", blurb: "Clear and friendly, without fuss.", traits: t(5, 5, 5, 5, 3, 5) },
    Preset { name: "Straight shooter", blurb: "Short, blunt, no small talk.", traits: t(2, 4, 3, 9, 1, 3) },
    Preset { name: "Mentor", blurb: "Explains the why, patient and encouraging.", traits: t(8, 5, 8, 4, 3, 6) },
    Preset { name: "Professional", blurb: "Formal, precise and to the point.", traits: t(4, 9, 4, 6, 0, 5) },
    Preset { name: "Cheerful", blurb: "Upbeat and warm, with a light touch of humor.", traits: t(5, 2, 9, 4, 7, 6) },
    Preset { name: "Quiet", blurb: "Says little, reports when the work is done.", traits: t(2, 5, 4, 6, 1, 1) },
    Preset { name: "Chatty", blurb: "Keeps you posted on every step.", traits: t(7, 3, 7, 5, 5, 10) },
];

/// Turns the personality into instructions on how to talk to the user.
pub fn character_prompt(tr: &Traits) -> String {
    let pick = |v: u8, low: &str, mid: &str, high: &str| match v {
        0..=3 => low.to_string(),
        4..=6 => mid.to_string(),
        _ => high.to_string(),
    };
    [
        pick(tr.verbosity, "Keep replies short and to the point.", "Give replies of moderate length.", "Explain things in detail, including the why."),
        pick(tr.formality, "Use a casual tone.", "Use a plain, neutral tone.", "Use a formal, precise tone."),
        pick(tr.warmth, "Be matter-of-fact.", "Be friendly.", "Be warm and encouraging."),
        pick(tr.directness, "Be diplomatic when giving bad news or disagreeing.", "Be honest and clear.", "Be blunt: say plainly what is wrong or what you think."),
        pick(tr.humor, "Stay serious.", "A little humor is fine.", "Feel free to be playful and joke."),
        pick(
            tr.updates,
            "Only report when work is done or you need something.",
            "Give an update at important moments.",
            "Keep the user posted on each step.",
        ),
    ]
    .join(" ")
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Crew {
    pub id: String,
    pub name: String,
    pub gender: Gender,
    pub preset: String,
    pub traits: Traits,
    pub cwd: String,
    pub model: Option<String>,
    pub permission_mode: String,
    /// The crew member's own chat workspace.
    pub desk: String,
    pub created_at: DateTime<Utc>,
    /// What the user said they need this crew member for (their role).
    #[serde(default)]
    pub brief: String,
    /// Let go: kept read-only with their past jobs, chats and memory.
    #[serde(default)]
    pub archived_at: Option<DateTime<Utc>>,
    /// Claude account for their chat and jobs: an id or "auto" (each job
    /// takes the account with the most plan left). None: the setting.
    #[serde(default)]
    pub account: Option<String>,
    /// Which avatar: bumped by "New look" (see avatar.rs).
    #[serde(default)]
    pub look: u32,
    /// Their jobs get a worktree each (in a git repository); None: the
    /// setting (`job_worktrees`).
    #[serde(default)]
    pub worktree: Option<bool>,
    /// Budget for each of their jobs that has none of its own, and for all
    /// their work in a day (their chat and jobs), in dollars at API prices
    /// (budget.rs). None: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_budget: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_budget: Option<f64>,
}

impl Crew {
    /// Their portrait, as SVG.
    pub fn avatar(&self) -> String {
        crate::avatar::svg(&self.name, self.gender, self.look)
    }

    pub fn active(&self) -> bool {
        self.archived_at.is_none()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    #[default]
    Backlog,
    Doing,
    Review,
    Done,
}

impl Column {

    pub fn label(self) -> &'static str {
        match self {
            Column::Backlog => "Backlog",
            Column::Doing => "Doing",
            Column::Review => "Review",
            Column::Done => "Done",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Job {
    pub id: String,
    pub crew: String,
    pub title: String,
    pub prompt: String,
    pub column: Column,
    #[serde(default)]
    pub failed: bool,
    /// The worker workspace running (or that ran) the job.
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub result: String,
    /// Feedback sent back from Review.
    #[serde(default)]
    pub feedback: Vec<String>,
    /// History notes (hand-overs, stops).
    #[serde(default)]
    pub notes: Vec<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
    /// Claude account for this job's sub-agent (an id or "auto"); None:
    /// the crew member's.
    #[serde(default)]
    pub account: Option<String>,
    /// Kept in the sidebar after it is done, like a running job.
    #[serde(default)]
    pub pinned: bool,
    /// Its failure was seen (its chat opened); until then it stays in the
    /// sidebar. Jobs from before this was kept count as seen.
    #[serde(default = "seen_by_default")]
    pub error_seen: bool,
    /// Jira project whose ticket for this job the worker finds or creates.
    #[serde(default)]
    pub jira: Option<String>,
    /// Its own branch and worktree (in a git repository); None: the crew
    /// member's choice. Jobs from before worktrees have none (absent: false).
    #[serde(default = "no_worktree")]
    pub worktree: Option<bool>,
    /// Its branch and worktree, once made (when it first starts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<crate::worktree::Tree>,
    /// Its budget in dollars at API prices (budget.rs); None: its crew
    /// member's per-job budget, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
    /// Paused at a budget: in the backlog, started (or continued) only when
    /// the user raises it or lets it go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<crate::budget::Pause>,
    /// The folder the job works in; None: the crew member's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The model for this job; None: the crew worker model (or the crew
    /// member's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its own effort (ops::EFFORTS); None: the setting for jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The playbook run this job is one repository of (playbooks.rs): its
    /// steps are sent one at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

fn no_worktree() -> Option<bool> {
    Some(false)
}

/// Whether a job gets its own worktree: the job's choice, else its crew
/// member's, else the setting.
pub fn wants_worktree(app: &Shared, c: &Crew, j: &Job) -> bool {
    j.worktree.or(c.worktree).unwrap_or_else(|| app.settings().job_worktrees)
}

/// What else a new job can carry besides its title and instructions.
#[derive(Clone, Debug, Default)]
pub struct JobExtra {
    pub account: Option<String>,
    /// The Jira project ("" for none; None: the setting).
    pub jira: Option<String>,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub run: Option<String>,
    /// Its own branch and worktree or not; None: the crew member's choice.
    pub worktree: Option<bool>,
    /// Its budget in dollars (None: the crew member's per job; budget.rs).
    pub budget: Option<f64>,
}

/// What the hire form sends.
#[derive(Clone, Debug, Default)]
pub struct Hire {
    pub brief: String,
    pub name: String,
    pub gender: Gender,
    pub preset: String,
    pub traits: Traits,
    pub cwd: String,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub account: Option<String>,
    /// The avatar picked on the hire form.
    pub look: u32,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

pub fn memory_dir(app: &Shared) -> PathBuf {
    app.data.join("crew")
}

pub fn memory_path(app: &Shared, crew: &str) -> PathBuf {
    memory_dir(app).join(crew).join("MEMORY.md")
}

/// The crew's shared memory: the user's standing rules for everyone.
pub fn team_memory_path(app: &Shared) -> PathBuf {
    memory_dir(app).join("TEAM.md")
}

/// Makes the shared memory file if there is none.
pub fn ensure_team_memory(app: &Shared) {
    let p = team_memory_path(app);
    if !p.exists() {
        let _ = std::fs::create_dir_all(memory_dir(app));
        let _ = std::fs::write(&p, "# Team memory\n\nThe user's standing rules and preferences for the whole crew.\n");
    }
}

/// The shared memory, for a crew member's (`write`) or a job's prompt.
fn team_text(app: &Shared, write: bool) -> String {
    let p = team_memory_path(app);
    if write {
        format!(
            "The crew's shared memory is {}: read it at the start of a conversation and follow it. When the user \
gives a rule or preference meant for everyone (\"always …\", \"never …\", how the team works), add it there, short \
and dated, instead of only in your own memory; notes about your own work stay in your file.",
            p.display()
        )
    } else {
        format!("The crew's shared memory is {}: read it first and follow the user's rules in it.", p.display())
    }
}

/// Watches the crew's shared memory (TEAM.md): when it changes (and then
/// stays the same a few seconds, so a burst of edits counts once), the crew
/// chats at work are told to read it again now, and idle ones before their
/// next message (no turn is started just for it).
#[derive(Default)]
pub struct TeamWatch {
    seen: Option<std::time::SystemTime>,
    changed: Option<(std::time::SystemTime, std::time::Instant)>,
}

impl TeamWatch {
    pub fn check(&mut self, app: &Shared) {
        let Ok(at) = std::fs::metadata(team_memory_path(app)).and_then(|m| m.modified()) else { return };
        let Some(seen) = self.seen else {
            self.seen = Some(at);
            return;
        };
        if at == seen {
            self.changed = None;
            return;
        }
        match self.changed {
            Some((t, since)) if t == at && since.elapsed() >= Duration::from_secs(8) => {
                self.seen = Some(at);
                self.changed = None;
                team_changed(app);
            }
            Some((t, _)) if t == at => {}
            _ => self.changed = Some((at, std::time::Instant::now())),
        }
    }
}

/// What a crew chat is told when the shared memory changed.
pub fn team_note(app: &Shared) -> String {
    format!(
        "The crew's shared memory changed: read {} again now and follow it from here on (its rules apply to what you do next, \
including work already under way).",
        team_memory_path(app).display()
    )
}

/// TEAM.md changed: a crew chat in one of its steps hears it now (Claude
/// reads it when the step ends, in the same turn); every other one with its
/// next message, so no turn is started only for this.
fn team_changed(app: &Shared) {
    let note = format!("[from awak] {}", team_note(app));
    for w in app.list().into_iter().filter(|w| w.crew.is_some() && !w.archived) {
        if w.kind == crate::app::Kind::Chat && crate::chat::send_in_step(app, &w, &note) {
            if w.team_stale {
                app.update(&w.id, |x| x.team_stale = false);
            }
        } else if !w.team_stale {
            app.update(&w.id, |x| x.team_stale = true);
        }
    }
}

/// A crew member's memory with the shared one after it, for the Memory tab.
pub fn memory_view(app: &Shared, crew: &str) -> String {
    let own = std::fs::read_to_string(memory_path(app, crew)).unwrap_or_else(|_| "(no memory yet)".into());
    let team = std::fs::read_to_string(team_memory_path(app)).unwrap_or_default();
    if team.trim().is_empty() {
        return own;
    }
    format!("{}\n\n---\n\n{}\n\n_Shared by the whole crew: {}_", own.trim_end(), team.trim(), team_memory_path(app).display())
}

/// What a chat is called where people see it (awak's header, the Claude
/// app's Remote Control list): a job's title, a crew member's name for
/// their own chat, else the workspace's name.
pub fn title_of(app: &Shared, w: &crate::app::Workspace) -> String {
    if let Some(job) = &w.job
        && let Some(t) = app.jobs.lock().unwrap().iter().find(|j| &j.id == job).map(|j| j.title.clone())
    {
        return t;
    }
    if let Some(c) = w.crew.as_deref().and_then(|c| get(app, c)) {
        return c.name;
    }
    w.name.clone()
}

pub fn get(app: &Shared, id: &str) -> Option<Crew> {
    app.crews.lock().unwrap().iter().find(|c| c.id == id).cloned()
}

/// Finds a crew member by id or (case-insensitive) name.
pub fn resolve(app: &Shared, key: &str) -> Option<Crew> {
    let list = app.crews.lock().unwrap();
    let hit = |c: &&Crew| c.id == key || c.name.eq_ignore_ascii_case(key);
    list.iter().filter(|c| c.active()).find(hit).or_else(|| list.iter().find(hit)).cloned()
}

/// The crew member a workspace belongs to (their desk or one of their workers).
pub fn of_workspace(app: &Shared, ws: &str) -> Option<Crew> {
    let crew = app.get(ws)?.crew?;
    get(app, &crew)
}

pub fn jobs_of(app: &Shared, crew: &str) -> Vec<Job> {
    app.jobs.lock().unwrap().iter().filter(|j| j.crew == crew).cloned().collect()
}

fn others_text(app: &Shared, me: &str) -> String {
    let list = app.crews.lock().unwrap().clone();
    let others: Vec<String> = list
        .iter()
        .filter(|c| c.id != me && c.active())
        .map(|c| format!("- {} ({}): {}", c.name, c.preset, memory_path(app, &c.id).display()))
        .collect();
    if others.is_empty() {
        "You are the only crew member so far.".into()
    } else {
        format!("The other crew members and their memory files (read them, never edit them):\n{}", others.join("\n"))
    }
}

/// System prompt for a crew member's desk.
pub fn desk_prompt(app: &Shared, c: &Crew) -> String {
    let limit = app.settings().crew_max_subagents;
    format!(
        "You are {name} ({pronouns}), a member of the user's crew in awak.{role}\n\nHow you talk to the user: \
{character}\n\n{standard} The same goes for the jobs you plan: give each one clear, complete instructions so \
the sub-agent can do its best work.\n\n\
You are the crew member, not the worker. When the user gives you work, do not do it yourself in this \
conversation: turn it into clear, self-contained jobs with `awak job add \"<title>\" \"<full instructions>\"`. \
Each job runs in its own sub-agent in {cwd}{trees}; at most {limit} run at once and the rest wait in your backlog. \
Then tell the user what you queued. `awak job list` shows your board. Finished jobs go to Done with their \
result; the user can send one back with feedback. Answer questions, plan and discuss directly.\n\n\
Your memory file is {memory}. Read it at the start of a conversation, and add short notes worth keeping \
(decisions, the user's preferences, facts about the project). {team} {others} `awak crew` lists the crew.",
        name = c.name,
        pronouns = c.gender.pronouns(),
        role = if c.brief.trim().is_empty() { String::new() } else { format!(" Your role, in the user's words: \"{}\".", c.brief.trim()) },
        character = character_prompt(&c.traits),
        standard = WORK_STANDARD,
        cwd = c.cwd,
        trees = if c.worktree.unwrap_or_else(|| app.settings().job_worktrees) {
            " (in a git repository: on its own branch, in its own worktree, so jobs never step on each other or on the \
user's checkout; `--no-worktree` makes a job work in the folder itself, e.g. on the branch checked out there)"
        } else {
            " (in the folder itself; `--worktree` gives a job its own branch and worktree)"
        },
        memory = memory_path(app, &c.id).display(),
        team = team_text(app, true),
        others = others_text(app, &c.id),
    )
}

/// System prompt for a sub-agent doing one job.
pub fn worker_prompt(app: &Shared, c: &Crew, j: &Job) -> String {
    format!(
        "You are a sub-agent doing one job for {name}, a member of the user's crew.{role}\n\n{standard}\n\nThe job: \
\"{title}\". Do it completely, then reply with a report: what you did, how you verified it, what is left, and \
anything the user must check. Write the report the way {name} talks: {character} {name}'s memory file is {memory}: read it for context, and append notes \
that would help future jobs under a \"## Notes from jobs\" heading. {team} {others}\n\nIf you need a decision or \
information only the user has, ask with the AskUserQuestion tool and wait for the answer: the user answers it in awak \
and the job stays in progress. Never end your reply with a question instead, because the end of your reply is \
taken as the finished job. Ask only what really matters; decide the rest yourself and say what you assumed.{tree}",
        tree = j.tree.as_ref().filter(|t| !t.removed).map(tree_prompt).unwrap_or_default(),
        name = c.name,
        character = character_prompt(&c.traits),
        title = j.title,
        standard = WORK_STANDARD,
        role = if c.brief.trim().is_empty() { String::new() } else { format!(" {}'s role: \"{}\".", c.name, c.brief.trim()) },
        memory = memory_path(app, &c.id).display(),
        team = team_text(app, false),
        others = others_text(app, &c.id),
    )
}

/// What a worker in its own worktree is told about it.
fn tree_prompt(t: &crate::worktree::Tree) -> String {
    format!(
        "\n\nYou work in your own git worktree, {cwd}, on branch {branch} (made for this job from {base}; other agents \
work in parallel in worktrees of their own). Commit your work there, on this branch; when the job calls for a pull \
request, push this branch (`git push -u origin {branch}`) and open the pull request from it. Never switch or check \
out another branch in it, and never change anything in the main checkout at {repo}: it is the user's. If the job \
builds on another branch, merge or rebase that branch into yours.",
        cwd = t.cwd,
        branch = t.branch,
        base = t.base,
        repo = t.repo,
    )
}

fn broadcast(app: &Shared) {
    let crews = app.crews.lock().unwrap().clone();
    let jobs = app.jobs.lock().unwrap().clone();
    app.save_crew();
    app.emit(Out::Crews { crews, jobs });
}

pub(crate) fn update_job(app: &Shared, id: &str, f: impl FnOnce(&mut Job)) -> Option<Job> {
    let j = {
        let mut list = app.jobs.lock().unwrap();
        let j = list.iter_mut().find(|j| j.id == id)?;
        f(j);
        j.clone()
    };
    broadcast(app);
    Some(j)
}

/// Rewrites every desk's prompt (it lists the other crew members). Takes
/// effect the next time that crew member's Claude starts.
fn refresh_desks(app: &Shared) {
    let crews = app.crews.lock().unwrap().clone();
    for c in crews.iter().filter(|c| c.active()) {
        let p = desk_prompt(app, c);
        app.update(&c.desk, |w| w.persona = p);
    }
}

pub async fn hire(app: &Shared, h: Hire) -> anyhow::Result<Crew> {
    let name = h.name.trim().to_string();
    if name.is_empty() {
        bail!("the crew member needs a name");
    }
    if resolve(app, &name).is_some_and(|c| c.active()) {
        bail!("there is already a crew member named {name}");
    }
    let id = new_id();
    // Personality never affects how they work, permissions included.
    let permission_mode = h.permission_mode.filter(|m| !m.is_empty()).unwrap_or_else(|| app.settings().permission_mode);
    let desk = ops::create(
        app,
        NewWs {
            name: Some(name.to_lowercase()),
            cwd: h.cwd.clone(),
            kind: Some(Kind::Chat),
            model: h.model.clone(),
            permission_mode: Some(permission_mode.clone()),
            account: h.account.clone(),
            ..NewWs::default()
        },
    )
    .await?;
    let c = Crew {
        id: id.clone(),
        name: name.clone(),
        gender: h.gender,
        preset: if h.preset.is_empty() { "Custom".into() } else { h.preset },
        traits: h.traits,
        cwd: desk.cwd.clone(),
        model: h.model.filter(|m| !m.trim().is_empty()),
        permission_mode,
        desk: desk.id.clone(),
        created_at: Utc::now(),
        brief: h.brief.trim().to_string(),
        archived_at: None,
        account: h.account.clone().filter(|a| !a.trim().is_empty()),
        look: h.look,
        worktree: None,
        job_budget: None,
        day_budget: None,
    };
    ensure_team_memory(app);
    let mem = memory_path(app, &id);
    std::fs::create_dir_all(mem.parent().unwrap())?;
    if !mem.exists() {
        std::fs::write(&mem, format!("# {name}'s memory\n\nNotes {name} keeps between conversations.\n"))?;
    }
    app.crews.lock().unwrap().push(c.clone());
    app.update(&desk.id, |w| w.crew = Some(id.clone()));
    refresh_desks(app);
    broadcast(app);
    Ok(c)
}

/// What happens to a crew member's unfinished jobs when they are let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handover {
    /// Move them to this crew member (queued and running ones restart there).
    To(String),
    /// Stop them.
    Stop,
}

/// Lets a crew member go. Every unfinished job is handed over or stopped;
/// nothing keeps running. The crew member is archived: their past jobs,
/// chats and memory stay, read-only.
pub fn let_go(app: &Shared, id: &str, handover: Handover) -> anyhow::Result<()> {
    let c = get(app, id).ok_or_else(|| anyhow!("no such crew member"))?;
    let target = match &handover {
        Handover::To(t) => {
            let t = get(app, t).filter(|t| t.active() && t.id != c.id).ok_or_else(|| anyhow!("hand over to someone still on the crew"))?;
            Some(t)
        }
        Handover::Stop => None,
    };
    // Stop running sub-agents first (their chats are kept).
    let running: Vec<String> =
        jobs_of(app, id).iter().filter(|j| j.column == Column::Doing).filter_map(|j| j.worker.clone()).collect();
    for w in running {
        ops::stop(app, &w);
    }
    {
        let mut jobs = app.jobs.lock().unwrap();
        for j in jobs.iter_mut().filter(|j| j.crew == id && j.column != Column::Done) {
            match &target {
                Some(t) => {
                    j.notes.push(format!("Handed over from {} to {}.", c.name, t.name));
                    j.crew = t.id.clone();
                    if j.column == Column::Doing {
                        j.column = Column::Backlog;
                        j.worker = None;
                        j.prompt = format!("{}\n\n(Taken over from {}: an earlier attempt was stopped part-way; check the current state first.)", j.prompt, c.name);
                    }
                }
                None => {
                    let what = match j.column {
                        Column::Backlog => "Not started",
                        Column::Doing => "Stopped part-way",
                        _ => "Closed",
                    };
                    j.notes.push(format!("{what}: {} was let go.", c.name));
                    if j.result.is_empty() {
                        j.result = format!("{what}: {} was let go.", c.name);
                    }
                    j.failed = j.column != Column::Review || j.failed;
                    // (Review is gone; old files may still hold it.)
                    j.column = Column::Done;
                    j.finished_at.get_or_insert_with(Utc::now);
                }
            }
        }
    }
    ops::stop(app, &c.desk);
    if let Some(x) = app.crews.lock().unwrap().iter_mut().find(|x| x.id == id) {
        x.archived_at = Some(Utc::now());
    }
    refresh_desks(app);
    broadcast(app);
    dispatch(app);
    // Stopped jobs' worktrees: cleaned up, or kept with what is unsaved.
    if handover == Handover::Stop {
        let ids: Vec<String> = jobs_of(app, id).into_iter().filter(|j| j.tree.as_ref().is_some_and(|t| !t.removed)).map(|j| j.id).collect();
        let app = app.clone();
        std::thread::spawn(move || ids.iter().for_each(|j| settle_tree(&app, j)));
    }
    Ok(())
}

/// What awak suggests for a hire, from a description of the role.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Suggestion {
    pub preset: String,
    pub traits: Traits,
    #[serde(default)]
    pub gender: Option<Gender>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub why: String,
}

/// Picks a character from keywords (used when Claude cannot be asked).
pub fn suggest_by_keywords(brief: &str) -> Suggestion {
    let b = brief.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| b.contains(w));
    let preset = if has(&["blunt", "direct", "no fluff", "no small talk", "straight", "to the point", "terse"]) {
        "Straight shooter"
    } else if has(&["teach", "explain", "mentor", "learn", "junior", "patient", "why"]) {
        "Mentor"
    } else if has(&["formal", "professional", "client", "enterprise", "precise"]) {
        "Professional"
    } else if has(&["cheerful", "fun", "friendly", "upbeat", "joke", "humor", "humour"]) {
        "Cheerful"
    } else if has(&["quiet", "silent", "only when done", "don't bother", "do not bother", "minimal"]) {
        "Quiet"
    } else if has(&["update", "posted", "progress", "chatty", "every step"]) {
        "Chatty"
    } else {
        "Balanced"
    };
    let p = PRESETS.iter().find(|p| p.name == preset).unwrap();
    Suggestion { preset: preset.into(), traits: p.traits, gender: None, name: None, why: format!("Picked from keywords: {}", p.blurb) }
}

/// Asks Claude to pick a character for a role description; falls back to
/// keywords if that does not work.
pub async fn suggest(app: &Shared, brief: &str) -> Suggestion {
    match suggest_with_claude(app, brief).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("character suggestion: {e}");
            suggest_by_keywords(brief)
        }
    }
}

async fn suggest_with_claude(app: &Shared, brief: &str) -> anyhow::Result<Suggestion> {
    let presets: Vec<String> = PRESETS.iter().map(|p| format!("{} ({})", p.name, p.blurb)).collect();
    let prompt = format!(
        "Choose the personality of an AI coding agent the user wants to hire. The personality is only how the agent \
communicates with the user (tone, length, warmth, directness, humor, how often it gives updates); every agent \
works to the same highest standard, so do not encode work quality or caution in it. If the description says \
nothing about communication, pick what suits working with someone in that role. The user's description:\n\n\
\"{brief}\"\n\nReply with only a JSON object, no other text: {{\"preset\": one of [{presets}] or \"Custom\", \
\"traits\": {{\"verbosity\": 0-10, \"formality\": 0-10, \"warmth\": 0-10, \"directness\": 0-10, \
\"humor\": 0-10, \"updates\": 0-10}}, \"gender\": \"female\" | \"male\" | \"nonbinary\" (only if the \
description implies one, else null), \"name\": a short first name (only if the description gives one, else null), \
\"why\": one short sentence about the personality}}.",
        presets = presets.join(", ")
    );
    let mut s: Suggestion = serde_json::from_str(&ask_json(app, &prompt).await?)?;
    s.preset = fit_preset(&s.preset, &mut s.traits);
    Ok(s)
}

/// A one-off question to Claude (haiku) whose answer is a JSON object.
async fn ask_json(app: &Shared, prompt: &str) -> anyhow::Result<String> {
    let mut cmd = tokio::process::Command::new(&app.claude);
    cmd.args(["-p", prompt, "--output-format", "json", "--model", "haiku"])
        .env("PATH", &app.path)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if !crate::app::use_api_key() {
        for k in crate::app::API_KEY_VARS {
            cmd.env_remove(k);
        }
    }
    let out = tokio::time::timeout(Duration::from_secs(90), cmd.output()).await??;
    let v: Value = serde_json::from_slice(&out.stdout)?;
    let text = v["result"].as_str().ok_or_else(|| anyhow!("no result"))?;
    Ok(text[text.find('{').ok_or_else(|| anyhow!("no JSON"))?..=text.rfind('}').ok_or_else(|| anyhow!("no JSON"))?].to_string())
}

/// Traits kept to 0-10, and the preset's name only when they are its
/// traits (else the one they match, or Custom).
fn fit_preset(name: &str, traits: &mut Traits) -> String {
    for i in 0..6 {
        let v = traits.get(i);
        traits.set(i, v);
    }
    if PRESETS.iter().any(|p| p.name == name && p.traits == *traits) {
        return name.to_string();
    }
    PRESETS.iter().find(|p| p.traits == *traits).map(|p| p.name.to_string()).unwrap_or_else(|| "Custom".into())
}

/// A crew member's character after a change asked in words: Claude's
/// proposal, not saved (`set_character` saves it).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Character {
    pub preset: String,
    pub traits: Traits,
    /// Their role (what they are for).
    pub brief: String,
    #[serde(default)]
    pub why: String,
}

/// Asks Claude to change a crew member's character as the user says
/// ("less formal, more humor", "also reviews infra"): only how they talk
/// and their role, never how well they work.
pub async fn suggest_character(app: &Shared, id: &str, ask: &str) -> anyhow::Result<Character> {
    let c = get(app, id).ok_or_else(|| anyhow!("no such crew member"))?;
    let ask = ask.trim();
    if ask.is_empty() {
        bail!("say what should change");
    }
    let presets: Vec<String> = PRESETS.iter().map(|p| format!("{} ({})", p.name, p.blurb)).collect();
    let prompt = format!(
        "An AI coding agent named {name} has this character. Personality (how it communicates with the user, 0-10): \
{traits}. Preset: {preset}. Role: \"{brief}\".\n\nThe user wants this change: \"{ask}\"\n\n\
Change only what the user asks for and keep the rest. The personality is only how the agent communicates \
(tone, length, warmth, directness, humor, how often it gives updates); every agent works to the same highest \
standard, so never encode work quality or caution in it. The role says what the agent is for; change it only if \
the user asks about its work or focus, and then keep it short, in the user's terms. Reply with only a JSON \
object, no other text: {{\"preset\": one of [{presets}] or \"Custom\", \"traits\": {{\"verbosity\": 0-10, \
\"formality\": 0-10, \"warmth\": 0-10, \"directness\": 0-10, \"humor\": 0-10, \"updates\": 0-10}}, \
\"brief\": the role, \"why\": one short sentence on what changed}}.",
        name = c.name,
        traits = serde_json::to_string(&c.traits)?,
        preset = c.preset,
        brief = c.brief,
        presets = presets.join(", ")
    );
    let mut ch: Character = serde_json::from_str(&ask_json(app, &prompt).await?)?;
    ch.preset = fit_preset(&ch.preset, &mut ch.traits);
    ch.brief = ch.brief.trim().to_string();
    Ok(ch)
}

/// Saves a crew member's character. Their chat picks it up when Claude next
/// starts (now, if it is idle); new jobs at once, running ones keep theirs.
pub fn set_character(app: &Shared, id: &str, ch: &Character) -> anyhow::Result<Crew> {
    let mut traits = ch.traits;
    let preset = fit_preset(&ch.preset, &mut traits);
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id && c.active()).ok_or_else(|| anyhow!("no such crew member"))?;
        c.traits = traits;
        c.preset = preset;
        c.brief = ch.brief.trim().to_string();
        c.clone()
    };
    let p = desk_prompt(app, &c);
    app.update(&c.desk, |w| w.persona = p);
    let idle = app.get(&c.desk).is_some_and(|w| !matches!(w.status, crate::app::Status::Working | crate::app::Status::Waiting));
    if idle && app.procs.lock().unwrap().contains_key(&c.desk) {
        crate::chat::stop(app, &c.desk);
    }
    broadcast(app);
    Ok(c)
}

/// `jira`: the Jira project for the job's ticket; "" for none; None: the
/// setting (a ticket for every job, or none). `worktree`: its own branch
/// and worktree or not; None: the crew member's choice.
pub fn add_job(app: &Shared, crew: &str, title: &str, prompt: &str, account: Option<String>, jira: Option<String>, worktree: Option<bool>) -> anyhow::Result<Job> {
    add_job_with(app, crew, title, prompt, JobExtra { account, jira, worktree, ..JobExtra::default() })
}

/// A job with its own folder, model or playbook run (and the rest of
/// `add_job`).
pub fn add_job_with(app: &Shared, crew: &str, title: &str, prompt: &str, x: JobExtra) -> anyhow::Result<Job> {
    let c = resolve(app, crew).filter(|c| c.active()).ok_or_else(|| anyhow!("no crew member named {crew}"))?;
    let title = title.trim();
    if title.is_empty() {
        bail!("a job needs a title");
    }
    let prompt = if prompt.trim().is_empty() { title.to_string() } else { prompt.trim().to_string() };
    let j = Job {
        id: new_id(),
        crew: c.id.clone(),
        title: title.to_string(),
        prompt,
        column: Column::Backlog,
        failed: false,
        worker: None,
        result: String::new(),
        feedback: vec![],
        notes: vec![],
        created_at: Utc::now(),
        started_at: None,
        finished_at: None,
        account: x.account.map(|a| a.trim().to_string()).filter(|a| !a.is_empty()),
        pinned: false,
        error_seen: true,
        jira: jira_of(app, x.jira),
        worktree: x.worktree,
        tree: None,
        cwd: x.cwd,
        model: x.model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
        effort: ops::effort(x.effort.as_deref())?,
        run: x.run,
        budget: x.budget.filter(|b| *b > 0.0),
        paused: None,
    };
    app.jobs.lock().unwrap().push(j.clone());
    broadcast(app);
    dispatch(app);
    Ok(j)
}

/// `awak new`: always a job on a crew board. Whose: `crew` if named, else
/// the crew member the caller (`from`, their chat or job) belongs to, else
/// the least busy one (fewest jobs in progress or waiting). Work in another
/// folder than the member's says where. A plain chat is the awak window's.
#[allow(clippy::too_many_arguments)]
pub fn new_job(app: &Shared, from: Option<&str>, crew: Option<&str>, cwd: &str, name: Option<&str>, prompt: &str, account: Option<String>, worktree: Option<bool>) -> anyhow::Result<(Crew, Job)> {
    let c = match crew {
        Some(n) => resolve(app, n).filter(|c| c.active()).ok_or_else(|| anyhow!("no crew member named {n}"))?,
        None => match from.and_then(|f| app.resolve(f)).and_then(|w| of_workspace(app, &w.id)).filter(|c| c.active()) {
            Some(c) => c,
            None => least_busy(app).ok_or_else(|| anyhow!("`awak new` adds a job for the crew, and there is no crew yet: hire a crew member first, or use the awak window for a plain chat"))?,
        },
    };
    let title = name.map(|n| n.replace(['-', '_'], " ")).unwrap_or_else(|| crate::app::shorten(prompt, 60));
    let elsewhere = std::fs::canonicalize(cwd).ok() != std::fs::canonicalize(crate::ops::expand(&c.cwd)).ok();
    let prompt = if elsewhere { format!("Work in {cwd}.\n\n{prompt}") } else { prompt.to_string() };
    // It works there (in its own worktree of that folder's repository).
    let cwd = elsewhere.then(|| std::fs::canonicalize(cwd).map(|p| p.display().to_string()).unwrap_or_else(|_| cwd.to_string()));
    let j = add_job_with(app, &c.id, &title, &prompt, JobExtra { account, cwd, worktree, ..JobExtra::default() })?;
    Ok((c, j))
}

/// The active crew member with the fewest jobs in progress or waiting.
pub fn least_busy(app: &Shared) -> Option<Crew> {
    let busy = |c: &Crew| app.jobs.lock().unwrap().iter().filter(|j| j.crew == c.id && matches!(j.column, Column::Doing | Column::Backlog)).count();
    let crews: Vec<Crew> = app.crews.lock().unwrap().iter().filter(|c| c.active()).cloned().collect();
    crews.into_iter().min_by_key(busy)
}

/// An existing chat made a crew member's job (one started as a plain chat
/// by mistake): on their board, in progress while it works, done with its
/// last reply when it has finished. It keeps its conversation.
pub fn adopt(app: &Shared, chat: &str, crew: &str, title: Option<&str>) -> anyhow::Result<Job> {
    let c = resolve(app, crew).filter(|c| c.active()).ok_or_else(|| anyhow!("no crew member named {crew}"))?;
    let w = app.resolve(chat).ok_or_else(|| anyhow!("no chat named {chat}"))?;
    if w.kind != Kind::Chat || w.job.is_some() || w.id == c.desk {
        bail!("{} cannot become a job (a terminal, a job already, or a crew member's own chat)", w.name);
    }
    let busy = matches!(w.status, Status::Working | Status::Waiting);
    let now = Utc::now();
    let j = Job {
        id: new_id(),
        crew: c.id.clone(),
        title: title.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&w.name).to_string(),
        prompt: app.prompts(&w.id).first().map(|(t, _)| t.clone()).unwrap_or_else(|| w.name.clone()),
        column: if busy { Column::Doing } else { Column::Done },
        failed: false,
        worker: Some(w.id.clone()),
        result: if busy { String::new() } else { w.preview.clone() },
        feedback: vec![],
        notes: vec![],
        created_at: now,
        started_at: Some(now),
        finished_at: (!busy).then_some(now),
        account: w.account.clone(),
        pinned: false,
        error_seen: true,
        jira: None,
        // It keeps working where it was.
        worktree: Some(false),
        tree: None,
        cwd: None,
        model: None,
        effort: None,
        run: None,
        budget: None,
        paused: None,
    };
    app.update(&w.id, |x| {
        x.crew = Some(c.id.clone());
        x.job = Some(j.id.clone());
        x.oneshot = true;
    });
    app.jobs.lock().unwrap().push(j.clone());
    broadcast(app);
    Ok(j)
}

fn jira_of(app: &Shared, asked: Option<String>) -> Option<String> {
    let s = app.settings();
    let key = match asked {
        Some(k) => k,
        None if s.jira_for_jobs => s.jira_project,
        None => String::new(),
    };
    Some(key.trim().to_uppercase()).filter(|k| !k.is_empty())
}

/// What a worker is sent: the job, and for a job with a Jira project, how
/// to find or make its ticket first.
fn work_prompt(j: &Job) -> String {
    // "Work in <folder>." means its worktree of that folder now.
    let prompt = match (&j.tree, &j.cwd) {
        (Some(t), Some(f)) if !t.removed => match j.prompt.strip_prefix(&format!("Work in {f}.")) {
            Some(rest) => format!("Work in {} (your own worktree of {f}).{rest}", t.cwd),
            None => j.prompt.clone(),
        },
        _ => j.prompt.clone(),
    };
    match &j.jira {
        None => prompt,
        Some(p) => format!(
            "{}\n\n[Jira] Before you start, find this job's ticket in Jira project {p}: a ticket key or link in the job \
above is it; else search {p} for an open ticket about the same work (by the title's key words). If none fits, create \
one: a Task, the job's title as summary, the job as description, assigned to me. Give the ticket as a link in your \
first reply. When you finish, comment on it with what you did (with links to pull requests, builds and the like). Use \
the Jira access you have (a Jira skill, tool or command line, else Jira's REST API with credentials from your \
environment); with none, say so once and do the job anyway.",
            prompt
        ),
    }
}

/// Starts backlog jobs while each crew member has free sub-agent slots.
pub fn dispatch(app: &Shared) {
    let limit = app.settings().crew_max_subagents.max(1) as usize;
    let day = crate::usage_db::today();
    let (starts, paused) = {
        let mut jobs = app.jobs.lock().unwrap();
        let crews: Vec<Crew> = app.crews.lock().unwrap().iter().filter(|c| c.active()).cloned().collect();
        let (mut starts, mut paused) = (vec![], vec![]);
        for c in crews {
            let doing = jobs.iter().filter(|j| j.crew == c.id && j.column == Column::Doing).count();
            let mut free = limit.saturating_sub(doing);
            // Paused at a budget: they wait for the user, not for a slot.
            let mut waiting: Vec<&mut Job> = jobs.iter_mut().filter(|j| j.crew == c.id && j.column == Column::Backlog && j.paused.is_none()).collect();
            waiting.sort_by_key(|j| j.created_at);
            for j in waiting {
                if free == 0 {
                    break;
                }
                // Its budget (or its crew member's day, or awak's) used up:
                // paused instead of started.
                if let Some(p) = crate::budget::job_blocked(app, j, &c, &day) {
                    j.notes.push(p.text());
                    j.paused = Some(p);
                    paused.push((j.clone(), c.clone()));
                    continue;
                }
                free -= 1;
                j.column = Column::Doing;
                j.started_at = Some(Utc::now());
                j.failed = false;
                starts.push(j.clone());
            }
        }
        (starts, paused)
    };
    if starts.is_empty() && paused.is_empty() {
        return;
    }
    broadcast(app);
    for (j, c) in paused {
        let open = j.worker.as_deref().filter(|w| app.get(w).is_some()).unwrap_or(&c.desk).to_string();
        app.notify(Some(&open), format!("{} paused a job at its budget", c.name), format!("{}: {}", j.title, j.paused.as_ref().map(|p| p.text()).unwrap_or_default()));
    }
    for j in starts {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(e) = start_worker(&app, &j).await {
                tracing::warn!("job {}: {e}", j.title);
                finish(&app, &j.id, format!("Could not start the job: {e}"), true);
            }
        });
    }
}

/// A job about to start in a git repository gets its branch and worktree,
/// or its own back (after a restart, a hand-over or a send-back). When that
/// fails it works in the folder itself, as jobs did before, and says why.
async fn prepare_tree(app: &Shared, c: &Crew, j: &Job) -> Job {
    if !wants_worktree(app, c, j) {
        return j.clone();
    }
    let root = app.data.join("worktrees");
    let folder = PathBuf::from(ops::expand(j.cwd.as_deref().unwrap_or(&c.cwd)));
    let (tree, id, title) = (j.tree.clone(), j.id.clone(), j.title.clone());
    let made = tokio::task::spawn_blocking(move || {
        let _one = tree_lock();
        match tree {
            Some(mut t) => crate::worktree::restore(&mut t).map(|_| Some(t)),
            None => crate::worktree::create(&root, &folder, &id, &title),
        }
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r);
    match made {
        Ok(Some(t)) => update_job(app, &j.id, |x| x.tree = Some(t.clone())).unwrap_or_else(|| Job { tree: Some(t), ..j.clone() }),
        Ok(None) => j.clone(),
        Err(e) => {
            tracing::warn!("job {}: no worktree: {e:#}", j.title);
            let note = format!("Could not make its own worktree ({e}); it works in the folder itself.");
            update_job(app, &j.id, |x| {
                x.notes.push(note);
                if let Some(t) = x.tree.as_mut() {
                    t.removed = true;
                }
            })
            .unwrap_or_else(|| j.clone())
        }
    }
}

async fn start_worker(app: &Shared, j: &Job) -> anyhow::Result<()> {
    let c = get(app, &j.crew).ok_or_else(|| anyhow!("crew member is gone"))?;
    let j = &prepare_tree(app, &c, j).await;
    let tree = j.tree.clone().filter(|t| !t.removed);
    // Routine jobs can run on a cheaper model than the crew member's chat;
    // a job may name its own (a playbook's).
    let worker_model = app.settings().crew_worker_model;
    let model = match &j.model {
        Some(m) => Some(m.clone()),
        // Not a crew member's that is only the setting for new work: its
        // account may have its own.
        None if worker_model.trim().is_empty() => c.model.clone().filter(|m| m.trim() != app.settings().model.trim()),
        None => Some(worker_model),
    };
    let w = ops::create(
        app,
        NewWs {
            name: Some(job_ws_name(&c.name, &j.title)),
            cwd: tree.as_ref().map(|t| t.cwd.clone()).or_else(|| j.cwd.clone()).unwrap_or_else(|| c.cwd.clone()),
            kind: Some(Kind::Chat),
            model,
            effort: j.effort.clone(),
            permission_mode: Some(c.permission_mode.clone()),
            account: j.account.clone().or_else(|| c.account.clone()),
            ..NewWs::default()
        },
    )
    .await?;
    if let Some(t) = &tree {
        // The user trusted the repository: its worktree is the same code.
        crate::trust::inherit(app, w.account.as_deref(), &t.repo, &t.path);
    }
    let persona = worker_prompt(app, &c, j);
    // A crew member whose chat is trusted has trusted jobs too.
    let desk = app.get(&c.desk);
    let trusted = desk.as_ref().is_some_and(|d| d.trusted);
    let allow = desk.map(|d| d.allow).unwrap_or_default();
    app.update(&w.id, |x| {
        x.crew = Some(c.id.clone());
        x.job = Some(j.id.clone());
        x.oneshot = true;
        x.persona = persona;
        x.trusted = trusted;
        x.allow = allow;
    });
    // Attach to the job only if it is still running for this crew member
    // and nobody else took it: it may have been stopped, handed over or
    // removed (with the crew member) while the workspace was being created.
    let attached = {
        let mut jobs = app.jobs.lock().unwrap();
        match jobs.iter_mut().find(|x| x.id == j.id && x.crew == c.id && x.column == Column::Doing && x.worker.is_none()) {
            Some(x) => {
                x.worker = Some(w.id.clone());
                true
            }
            None => false,
        }
    };
    if !attached {
        ops::delete(app, &w.id);
        return Ok(());
    }
    broadcast(app);
    // A playbook's job gets its steps one at a time (some run by awak
    // itself); the first may wait for the user's OK.
    let first = match &j.run {
        Some(_) => crate::playbooks::begin(app, &j.id).await,
        None => Some(work_prompt(j)),
    };
    if let Some(first) = first {
        ops::deliver(app, &w.id, &first, None).await?;
    }
    Ok(())
}

/// A job's worker finished (or failed): the job goes to Done with its
/// result. (There is no review step; the user can send a job back.)
fn seen_by_default() -> bool {
    true
}

/// A job's chat was opened: its failure (if any) has been seen, so it
/// leaves the sidebar (unless pinned).
pub fn error_seen(app: &Shared, worker: &str) {
    let job = app.jobs.lock().unwrap().iter().find(|j| j.worker.as_deref() == Some(worker) && j.failed && !j.error_seen).map(|j| j.id.clone());
    if let Some(job) = job {
        update_job(app, &job, |j| j.error_seen = true);
    }
}

pub(crate) fn finish(app: &Shared, job: &str, result: String, failed: bool) {
    let Some(j) = update_job(app, job, |j| {
        j.column = Column::Done;
        j.result = result;
        j.failed = failed;
        // A failure stays in the sidebar until its chat is opened.
        j.error_seen = !failed;
        j.finished_at = Some(Utc::now());
    }) else {
        return;
    };
    if let Some(c) = get(app, &j.crew) {
        let what = if failed { "could not finish" } else { "finished" };
        // A click opens the job's own chat (its result is there), not the desk.
        let open = j.worker.as_deref().filter(|w| app.get(w).is_some()).unwrap_or(&c.desk);
        app.notify(Some(open), format!("{} {what}: {}", c.name, j.title), crate::app::shorten(&crate::app::plain(&j.result), 200));
    }
    if j.tree.as_ref().is_some_and(|t| !t.removed) {
        let (app, id) = (app.clone(), j.id.clone());
        tokio::task::spawn_blocking(move || settle_tree(&app, &id));
    }
    if j.run.is_some() {
        crate::playbooks::job_finished(app, &j);
    }
    dispatch(app);
}

/// Git work on jobs' worktrees, one at a time (checks, clean-ups,
/// restores), so a clean-up never races a restore.
static TREE_OPS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tree_lock() -> std::sync::MutexGuard<'static, ()> {
    TREE_OPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A removed worktree's project map (map/) is of no use any more.
fn forget_map(app: &Shared, t: &crate::worktree::Tree) {
    let db = crate::map::db_path(&app.data, std::path::Path::new(&t.path));
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
}

/// A finished job's worktree goes when nothing would be lost (no
/// uncommitted changes; its commits merged or pushed); else it is kept,
/// and its card says why. Not while its chat is still at work. Blocking
/// (git).
pub fn settle_tree(app: &Shared, job: &str) {
    let _one = tree_lock();
    let Some(j) = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned() else { return };
    let Some(mut t) = j.tree.clone().filter(|t| !t.removed) else { return };
    let busy = j.worker.as_deref().and_then(|w| app.get(w)).is_some_and(|w| matches!(w.status, Status::Working | Status::Waiting));
    // A job paused at its budget is back in the backlog, not done: it goes
    // on in its worktree later, so the worktree stays.
    if !matches!(j.column, Column::Done | Column::Review) || j.paused.is_some() || busy {
        return;
    }
    crate::worktree::check(&mut t);
    let mut note = None;
    if !t.removed && t.saved() {
        match crate::worktree::remove(&mut t, false) {
            Ok(()) => {
                // Its chat's Claude ran there: it starts again (in the
                // worktree, brought back) with the next message.
                if let Some(w) = &j.worker {
                    ops::stop(app, w);
                }
                forget_map(app, &t);
                note = Some(format!("Worktree removed: nothing in it was unsaved (branch {}).", t.branch));
            }
            Err(e) => t.kept = Some(e.to_string()),
        }
    } else if !t.removed {
        t.kept = t.unsaved();
    }
    if j.tree.as_ref() != Some(&t) {
        update_job(app, job, |x| {
            x.tree = Some(t);
            x.notes.extend(note);
        });
    }
}

/// Every minute: each live worktree's state for the cards (uncommitted,
/// ahead, unpushed), finished jobs' worktrees cleaned up once nothing would
/// be lost, and `git worktree prune` for ones deleted by hand. Blocking.
pub fn refresh_trees(app: &Shared) {
    let jobs: Vec<Job> = app.jobs.lock().unwrap().iter().filter(|j| j.tree.is_some()).cloned().collect();
    let mut repos = std::collections::BTreeSet::new();
    for j in jobs {
        let Some(t) = &j.tree else { continue };
        repos.insert(t.repo.clone());
        if t.removed {
            continue;
        }
        if matches!(j.column, Column::Done | Column::Review) {
            settle_tree(app, &j.id);
            continue;
        }
        let _one = tree_lock();
        let mut t = t.clone();
        if crate::worktree::check(&mut t) {
            update_job(app, &j.id, |x| {
                if x.tree.as_ref().is_some_and(|y| y.path == t.path) {
                    x.tree = Some(t);
                }
            });
        }
    }
    for r in repos {
        crate::worktree::prune(std::path::Path::new(&r));
    }
}

/// A job's chat about to start where its worktree was removed (it was
/// cleaned up when the job finished; now there is more to do): the
/// worktree comes back, same folder and branch. Blocking (git).
pub fn restore_cwd(app: &Shared, w: &crate::app::Workspace) {
    let Some(job) = &w.job else { return };
    if std::path::Path::new(&w.cwd).is_dir() {
        return;
    }
    let _one = tree_lock();
    let Some(mut t) = app.jobs.lock().unwrap().iter().find(|j| &j.id == job).and_then(|j| j.tree.clone()) else { return };
    if !w.cwd.starts_with(&t.path) {
        return;
    }
    match crate::worktree::restore(&mut t) {
        Ok(()) => {
            update_job(app, job, |x| {
                x.tree = Some(t);
                x.notes.push("Worktree brought back for more work.".into());
            });
        }
        Err(e) => tracing::warn!("job {job}: worktree not restored: {e:#}"),
    }
}

/// The user removes a job's worktree (its card's "Remove worktree"):
/// over uncommitted changes only with `force`, their second confirmation.
/// The branch stays when it has commits of its own. Blocking (git).
pub fn remove_tree(app: &Shared, job: &str, force: bool) -> anyhow::Result<Job> {
    let _one = tree_lock();
    let j = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned().ok_or_else(|| anyhow!("no such job"))?;
    let mut t = j.tree.clone().filter(|t| !t.removed).ok_or_else(|| anyhow!("this job has no worktree"))?;
    if j.column == Column::Doing {
        bail!("the job is still running: stop it first");
    }
    if let Some(w) = &j.worker {
        ops::stop(app, w);
    }
    crate::worktree::remove(&mut t, force)?;
    forget_map(app, &t);
    let note = format!("Worktree removed{}.", if force { ", its uncommitted changes discarded" } else { "" });
    update_job(app, job, |x| {
        x.tree = Some(t);
        x.notes.push(note);
    })
    .ok_or_else(|| anyhow!("no such job"))
}

/// Whether a crew member's jobs get a worktree each: Some(on), or None for
/// the setting. Their next jobs follow it; their chat hears from its next start.
pub fn set_worktree(app: &Shared, id: &str, on: Option<bool>) -> anyhow::Result<Crew> {
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id && c.active()).ok_or_else(|| anyhow!("no such crew member"))?;
        c.worktree = on;
        c.clone()
    };
    refresh_desks(app);
    broadcast(app);
    Ok(c)
}

/// A running job stopped at its budget: back in the backlog, paused, its
/// chat kept to go on in (budget::act_job).
fn pause_job(app: &Shared, job: &str, p: crate::budget::Pause) {
    let note = p.text();
    update_job(app, job, |j| {
        j.column = Column::Backlog;
        j.notes.push(note.clone());
        j.paused = Some(p);
    });
    dispatch(app);
}

/// A paused job goes on: its chat's (in progress again), or, not started
/// yet, back in the queue.
pub fn resume_paused(app: &Shared, job: &str) {
    let started = update_job(app, job, |j| {
        j.paused = None;
        if j.worker.is_some() {
            j.column = Column::Doing;
            j.failed = false;
            j.started_at = Some(Utc::now());
        }
    });
    if started.is_some_and(|j| j.worker.is_none()) {
        dispatch(app);
    }
}

/// "Stop" on a job paused at its budget: done, unfinished.
pub fn stop_at_budget(app: &Shared, job: &str, p: &crate::budget::Pause) {
    update_job(app, job, |j| j.paused = None);
    finish(app, job, format!("Stopped at its budget: {} (used {}).", crate::budget::usd(p.limit), crate::budget::usd(p.used)), true);
}

/// A job's own budget, in dollars (None: its crew member's per job).
pub fn set_job_budget(app: &Shared, job: &str, budget: Option<f64>) -> anyhow::Result<Job> {
    let j = find_job(app, job).ok_or_else(|| anyhow!("no such job"))?;
    update_job(app, &j.id, |j| j.budget = budget.filter(|b| *b > 0.0)).ok_or_else(|| anyhow!("no such job"))
}

/// A crew member's budgets: per job (for jobs without their own) and per
/// day, in dollars; None: none.
pub fn set_budgets(app: &Shared, id: &str, job: Option<f64>, day: Option<f64>) -> anyhow::Result<Crew> {
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id && c.active()).ok_or_else(|| anyhow!("no such crew member"))?;
        c.job_budget = job.filter(|b| *b > 0.0);
        c.day_budget = day.filter(|b| *b > 0.0);
        c.clone()
    };
    broadcast(app);
    // A budget raised (or removed) may let paused jobs start.
    dispatch(app);
    Ok(c)
}

/// Sends a finished job back with feedback; its worker continues.
pub async fn send_back(app: &Shared, job: &str, feedback: &str) -> anyhow::Result<()> {
    let j = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned().ok_or_else(|| anyhow!("no such job"))?;
    let feedback = feedback.trim();
    if feedback.is_empty() {
        bail!("write what should change");
    }
    match j.worker.as_deref().filter(|w| app.get(w).is_some()) {
        Some(w) => {
            update_job(app, job, |j| {
                j.column = Column::Doing;
                j.failed = false;
                j.feedback.push(feedback.to_string());
                j.started_at = Some(Utc::now());
            });
            ops::deliver(app, w, &format!("Feedback on your work: {feedback}"), None).await?;
        }
        None => {
            // No worker left: queue it again with the feedback added.
            update_job(app, job, |j| {
                j.column = Column::Backlog;
                j.feedback.push(feedback.to_string());
                j.prompt = format!("{}\n\nFeedback on an earlier attempt: {feedback}", j.prompt);
            });
            dispatch(app);
        }
    }
    Ok(())
}

/// A job's chat is named after the job ("haruka-gcp-cost-reduction"), so
/// lists say what it is about; its page shows the full title.
fn job_ws_name(crew: &str, title: &str) -> String {
    let slug: String = title.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let slug: Vec<&str> = slug.split('-').filter(|p| !p.is_empty()).collect();
    let mut slug = slug.join("-");
    if slug.chars().count() > 40 {
        slug = slug.chars().take(40).collect::<String>().trim_end_matches('-').to_string();
    }
    let crew = crew.to_lowercase();
    if slug.is_empty() { format!("{crew}-job") } else { format!("{crew}-{slug}") }
}

/// Whether a job matches a search: every word of `q` is in its title,
/// instructions, result or feedback (any case).
pub fn job_matches(j: &Job, q: &str) -> bool {
    let hay = format!("{}\n{}\n{}\n{}", j.title, j.prompt, j.result, j.feedback.join("\n")).to_lowercase();
    q.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

/// Gives a job a new title; its chat is renamed to match.
pub fn rename_job(app: &Shared, job: &str, title: &str) -> anyhow::Result<Job> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        bail!("a job needs a title");
    }
    let j = update_job(app, job, |j| j.title = title.clone()).ok_or_else(|| anyhow!("no such job"))?;
    if let (Some(w), Some(c)) = (&j.worker, get(app, &j.crew)) {
        ops::rename(app, w, &job_ws_name(&c.name, &title));
    }
    Ok(j)
}

/// Hands a job to another crew member, whatever its column: it goes on
/// their board, and its chat (if it has one) becomes theirs: their name,
/// personality and trust, from its next start.
pub fn move_job(app: &Shared, job: &str, to: &str) -> anyhow::Result<Job> {
    let c = resolve(app, to).filter(|c| c.active()).ok_or_else(|| anyhow!("no crew member named {to}"))?;
    let before = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned().ok_or_else(|| anyhow!("no such job"))?;
    if before.crew == c.id {
        return Ok(before);
    }
    let from = get(app, &before.crew).map(|x| x.name).unwrap_or_default();
    let j = update_job(app, job, |j| j.crew = c.id.clone()).ok_or_else(|| anyhow!("no such job"))?;
    if let Some(w) = &j.worker {
        let persona = worker_prompt(app, &c, &j);
        let desk = app.get(&c.desk);
        let (trusted, allow) = (desk.as_ref().is_some_and(|d| d.trusted), desk.map(|d| d.allow).unwrap_or_default());
        app.update(w, |x| {
            x.crew = Some(c.id.clone());
            x.persona = persona;
            x.trusted = trusted;
            x.allow = allow;
        });
        ops::rename(app, w, &job_ws_name(&c.name, &j.title));
        app.record(w, serde_json::json!({"type": "awak_note", "text": format!("Moved from {from} to {}: their way of working from Claude's next start.", c.name)}));
    }
    broadcast(app);
    dispatch(app);
    Ok(j)
}

/// Keeps a job in the sidebar (or not) after it is done.
/// A job by its id (or the start of it), else by its title: the newest of
/// that title, any case.
pub fn find_job(app: &Shared, key: &str) -> Option<Job> {
    let key = key.trim();
    let jobs = app.jobs.lock().unwrap();
    jobs.iter()
        .find(|j| j.id == key || (key.len() >= 6 && j.id.starts_with(key)))
        .or_else(|| jobs.iter().filter(|j| j.title.eq_ignore_ascii_case(key)).max_by_key(|j| j.created_at))
        .cloned()
}

pub fn set_pinned(app: &Shared, job: &str, pinned: bool) -> anyhow::Result<()> {
    update_job(app, job, |j| j.pinned = pinned).ok_or_else(|| anyhow!("no such job"))?;
    broadcast(app);
    Ok(())
}

pub fn delete_job(app: &Shared, job: &str) {
    let j = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned();
    // Its worktree goes with it when nothing would be lost; else the job
    // stays (stopped, in Done) so its card says so and offers to remove it.
    if let Some(mut t) = j.as_ref().and_then(|j| j.tree.clone()).filter(|t| !t.removed) {
        let _one = tree_lock();
        if let Some(w) = j.as_ref().and_then(|j| j.worker.as_deref()) {
            ops::stop(app, w);
        }
        crate::worktree::check(&mut t);
        if let Some(why) = t.unsaved().filter(|_| !t.removed) {
            t.kept = Some(why.clone());
            update_job(app, job, |x| {
                if x.column != Column::Done {
                    x.column = Column::Done;
                    x.failed = true;
                    x.error_seen = true;
                    x.finished_at = Some(Utc::now());
                    if x.result.is_empty() {
                        x.result = "Stopped part-way.".into();
                    }
                }
                x.notes.push(format!("Stopped; its worktree was kept: {why}."));
                x.tree = Some(t);
            });
            dispatch(app);
            return;
        }
        if crate::worktree::remove(&mut t, false).is_ok() {
            forget_map(app, &t);
        }
    }
    if let Some(w) = j.and_then(|j| j.worker) {
        ops::delete(app, &w);
    }
    app.jobs.lock().unwrap().retain(|j| j.id != job);
    broadcast(app);
    dispatch(app);
}

/// A message to a finished job's sub-agent puts the job back in progress;
/// it finishes again (with the new result) when the sub-agent's turn ends.
pub fn reopen_for(app: &Shared, worker: &str) {
    let Some(job) = app.get(worker).and_then(|w| w.job) else { return };
    let finished = app.jobs.lock().unwrap().iter().any(|j| j.id == job && matches!(j.column, Column::Done | Column::Review));
    if finished {
        update_job(app, &job, |j| {
            j.column = Column::Doing;
            j.failed = false;
            j.started_at = Some(Utc::now());
        });
    }
}

/// Moves a crew member to another folder (their chat and new jobs work
/// there). Claude keeps conversations per folder, so their chat starts a new
/// conversation; their memory file carries over. Running jobs finish where
/// they started.
/// The account a crew member's new jobs start on: an id, "auto" (the one
/// with the most room left when each job starts), or None (Settings).
/// Their own chat moves with it when it is idle (else it stays, and says so).
pub fn set_account(app: &Shared, id: &str, account: Option<String>) -> anyhow::Result<Crew> {
    let account = account.map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    if let Some(a) = account.as_deref().filter(|a| *a != crate::app::AUTO_ACCOUNT)
        && !app.accounts().iter().any(|x| x.id == a)
    {
        bail!("no such account");
    }
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id && c.active()).ok_or_else(|| anyhow!("no such crew member"))?;
        c.account = account.clone();
        c.clone()
    };
    app.save_crew();
    broadcast(app);
    let wanted = account.unwrap_or_else(|| app.settings().account);
    if let Err(e) = ops::set_account(app, &c.desk, &wanted) {
        app.record(&c.desk, serde_json::json!({"type": "awak_note", "text": format!("New jobs use the new account; this chat stays where it is for now ({e}).")}));
    }
    Ok(c)
}

pub fn set_folder(app: &Shared, id: &str, folder: &str) -> anyhow::Result<Crew> {
    let dir = std::fs::canonicalize(ops::expand(folder.trim())).map_err(|e| anyhow!("{folder}: {e}"))?;
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let cwd = dir.display().to_string();
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id && c.active()).ok_or_else(|| anyhow!("no such crew member"))?;
        if c.cwd == cwd {
            return Ok(c.clone());
        }
        c.cwd = cwd.clone();
        c.clone()
    };
    ops::stop(app, &c.desk);
    app.update(&c.desk, |w| {
        w.cwd = cwd.clone();
        w.session_id = None;
        w.branch = crate::app::git_branch(&cwd);
    });
    app.record(&c.desk, serde_json::json!({"type": "awak_clear", "reason": format!("now working in {cwd}")}));
    refresh_desks(app);
    broadcast(app);
    Ok(c)
}

/// A new avatar for a crew member.
pub fn new_look(app: &Shared, id: &str) -> anyhow::Result<Crew> {
    let c = {
        let mut crews = app.crews.lock().unwrap();
        let c = crews.iter_mut().find(|c| c.id == id).ok_or_else(|| anyhow!("no such crew member"))?;
        c.look = c.look.wrapping_add(1);
        c.clone()
    };
    broadcast(app);
    Ok(c)
}

/// Board summary for `awak job list` and `awak crew`.
pub fn summary(app: &Shared, c: &Crew) -> Value {
    let jobs = jobs_of(app, &c.id);
    let n = |col| jobs.iter().filter(|j| j.column == col).count();
    serde_json::json!({
        "id": c.id, "name": c.name, "gender": c.gender, "pronouns": c.gender.pronouns(), "character": c.preset,
        "folder": c.cwd, "memory": memory_path(app, &c.id), "backlog": n(Column::Backlog),
        "doing": n(Column::Doing), "review": n(Column::Review), "done": n(Column::Done),
    })
}

/// Watches workers finish, resumes interrupted jobs, and reminds the human
/// about jobs waiting for review.
/// Crew members hired before personalities were only about communication
/// had work-style presets ("Careful reviewer", …); they get "Balanced".
fn migrate(app: &Shared) {
    let mut changed = false;
    // There is no review step any more: jobs that waited in Review are done.
    for j in app.jobs.lock().unwrap().iter_mut().filter(|j| j.column == Column::Review) {
        j.column = Column::Done;
        changed = true;
    }
    for c in app.crews.lock().unwrap().iter_mut() {
        if c.preset != "Custom" && !PRESETS.iter().any(|p| p.name == c.preset) {
            c.preset = "Balanced".into();
            c.traits = Traits::default();
            changed = true;
        }
    }
    if changed {
        app.save_crew();
    }
}

/// What a job cut off by awak's quit is told after the restart.
pub const RESUME: &str = "awak restarted, which cut your turn off. Continue the job where you left off. Sub-agents and \
background tasks you started stopped with it: if a sub-agent's result is not in this conversation, start that sub-agent \
again. Do not repeat steps that already went through (posts, comments, pushes): check first.";

/// The jobs in progress at a restart: those without a chat go back to the
/// queue; returns the chats of those whose turn the quit cut off (only
/// these are told to carry on: a turn that had ended, idle or watching,
/// needs no turn just to say nothing changed).
fn after_restart(app: &Shared) -> Vec<String> {
    let doing: Vec<Job> = app.jobs.lock().unwrap().iter().filter(|j| j.column == Column::Doing).cloned().collect();
    let cut_off = app.cut_off.lock().unwrap().clone();
    let mut resume = vec![];
    for j in doing {
        match j.worker.as_deref().filter(|w| app.get(w).is_some()) {
            Some(w) if cut_off.contains(w) => resume.push(w.to_string()),
            Some(_) => {}
            None => {
                update_job(app, &j.id, |j| j.column = Column::Backlog);
            }
        }
    }
    resume
}

pub async fn run(app: Shared) {
    migrate(&app);
    ensure_team_memory(&app);
    // Desk prompts follow the current wording (work standard, personality).
    refresh_desks(&app);
    // Jobs whose turn awak's quit cut off carry on; the others wait for
    // their next message, watch or timer as before. Without a chat: queued again.
    for w in after_restart(&app) {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(e) = ops::deliver(&app, &w, RESUME, None).await {
                app.record(&w, serde_json::json!({"type": "awak_note", "text": format!("Not told to carry on after the restart: {e:#}")}));
            }
        });
    }
    dispatch(&app);

    let mut rx = app.tx.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    let mut team_tick = tokio::time::interval(Duration::from_secs(5));
    let mut team = TeamWatch::default();
    loop {
        tokio::select! {
            _ = team_tick.tick() => team.check(&app),
            m = rx.recv() => match m {
                Ok(Out::Done { id, text }) => {
                    let job = app.get(&id).and_then(|w| w.job);
                    let doing = job.as_ref().is_some_and(|j| app.jobs.lock().unwrap().iter().any(|x| &x.id == j && x.column == Column::Doing));
                    if let (Some(job), true) = (job, doing) {
                        // Cut short at its budget: paused, not done.
                        if let Some(p) = app.get(&id).and_then(|w| w.budget_pause).filter(|p| p.cut) {
                            pause_job(&app, &job, p);
                        } else {
                            let failed = app.get(&id).is_some_and(|w| w.status == Status::Error);
                            let playbook = app.jobs.lock().unwrap().iter().any(|x| x.id == job && x.run.is_some());
                            if playbook && !failed {
                                // A playbook's step is done: the next one goes, or the job finishes.
                                let app = app.clone();
                                tokio::spawn(async move { crate::playbooks::step_done(&app, &job, &text).await });
                            } else {
                                finish(&app, &job, text, failed);
                            }
                        }
                    }
                }
                // A finished job's chat at work again (a message, or Claude
                // carrying on when background sub-agents report back): the
                // job is in progress again, and done again when that ends.
                // Not for a compaction (e.g. before a move to another
                // account): it ends without a Done, so the job would stay
                // in progress with nothing running.
                Ok(Out::Ws { ws }) if ws.job.is_some() && matches!(ws.status, Status::Working | Status::Waiting) && !crate::chat::compacting(&app, &ws.id) => {
                    reopen_for(&app, &ws.id);
                }
                Ok(Out::Ws { ws }) if ws.job.is_some() && ws.status == Status::Error => {
                    let job = ws.job.clone().unwrap();
                    let doing = app.jobs.lock().unwrap().iter().any(|x| x.id == job && x.column == Column::Doing);
                    if doing {
                        finish(&app, &job, "Claude stopped with an error before finishing.".into(), true);
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            // Jobs' worktrees: their state for the cards, clean-ups, prune.
            _ = tick.tick() => {
                let app = app.clone();
                tokio::task::spawn_blocking(move || refresh_trees(&app));
            }
        }
    }
}

/// A random name for the hire form.
pub fn random_name(gender: Gender, taken: &[String]) -> String {
    let names: &[&str] = match gender {
        Gender::Female => &["Rina", "Maya", "Sari", "Nadia", "Lena", "Ayu", "Clara", "Dewi", "Mira", "Tara"],
        Gender::Male => &["Arif", "Bima", "Leo", "Dimas", "Tomas", "Raka", "Evan", "Yusuf", "Owen", "Hugo"],
        Gender::Nonbinary => &["Kai", "Robin", "Sam", "Alex", "Noor", "Ari", "Jules", "Remy", "Sky", "Quinn"],
    };
    let free: Vec<&&str> = names.iter().filter(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n))).collect();
    let pool = if free.is_empty() { names.iter().collect() } else { free };
    let i = (Utc::now().timestamp_subsec_nanos() as usize) % pool.len();
    pool[i].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A stand-in for `claude -p` in stream-json mode: answers every message
    /// after a second, then exits when its input closes.
    fn fake_claude(dir: &std::path::Path) -> String {
        let p = dir.join("fake-claude");
        std::fs::write(
            &p,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"fake\"}'\n\
             while IFS= read -r line; do sleep 1; \
             echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Did the job. Tests pass.\",\"is_error\":false}'; done\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn columns(app: &Shared, crew: &str) -> Vec<Column> {
        let mut v: Vec<(DateTime<Utc>, Column)> = jobs_of(app, crew).iter().map(|j| (j.created_at, j.column)).collect();
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }

    #[test]
    fn keywords_pick_a_character() {
        assert_eq!(suggest_by_keywords("Reviews our payment code; be blunt, no fluff").preset, "Straight shooter");
        assert_eq!(suggest_by_keywords("Pair with our junior devs and explain the why").preset, "Mentor");
        assert_eq!(suggest_by_keywords("Writes docs for an enterprise client").preset, "Professional");
        assert_eq!(suggest_by_keywords("Reviews our payment code for security issues").preset, "Balanced", "the role alone says nothing about tone");
    }

    #[test]
    fn personality_is_only_communication() {
        let blunt = PRESETS.iter().find(|p| p.name == "Straight shooter").unwrap().traits;
        assert!(character_prompt(&blunt).contains("blunt"));
        let mentor = PRESETS.iter().find(|p| p.name == "Mentor").unwrap().traits;
        assert!(character_prompt(&mentor).contains("in detail"));
        // No personality says anything that lowers the quality of the work.
        for p in &PRESETS {
            let text = character_prompt(&p.traits).to_lowercase();
            for word in ["speed", "good enough", "quick", "skip", "without verifying"] {
                assert!(!text.contains(word), "{}: {word}", p.name);
            }
        }
        let mut t = Traits::default();
        t.set(1, 42);
        assert_eq!(t.formality, 10, "sliders clamp to 10");
    }

    /// Crew members hired with the old work-style characters still load.
    #[test]
    fn old_crew_files_load() {
        let old = r#"[{"id": "c1", "name": "Rina", "gender": "female", "preset": "Careful reviewer",
            "traits": {"thoroughness": 9, "autonomy": 3, "verbosity": 6, "creativity": 3, "skepticism": 9, "formality": 6},
            "cwd": "/tmp", "model": null, "permission_mode": "default", "desk": "f6", "created_at": "2026-11-19T10:00:00Z"}]"#;
        let crews: Vec<Crew> = serde_json::from_str(old).unwrap();
        assert_eq!(crews[0].traits.verbosity, 6, "kept what still means the same");
        assert_eq!(crews[0].traits.formality, 6);
        let dir = crate::test_dir().join("awak-migrate-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crews.json"), old).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir, "claude".into(), String::new()).unwrap());
        migrate(&app);
        assert_eq!(get(&app, "c1").unwrap().preset, "Balanced");
    }

    /// A stand-in for claude that reports a big context until it is sent
    /// /compact, and logs which config folder (account) each input ran on.
    fn compacting_claude(dir: &std::path::Path) -> String {
        let p = dir.join("fake-claude-compact");
        std::fs::write(
            &p,
            r#"#!/bin/sh
ctx=200000
echo '{"type":"system","subtype":"init","session_id":"s1","model":"fake"}'
while IFS= read -r line; do
  echo "${CLAUDE_CONFIG_DIR:-default} $line" >> "$LOG"
  case "$line" in
    *'"/compact"'*)
      sleep 1
      echo '{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual","pre_tokens":'$ctx',"post_tokens":6000}}'
      ctx=6000
      echo '{"type":"result","subtype":"success","result":"","is_error":false}' ;;
    *)
      echo '{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":'$ctx',"output_tokens":10}}}'
      echo '{"type":"result","subtype":"success","result":"ok","is_error":false}' ;;
  esac
done
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn search_matches_every_word_anywhere() {
        let j = Job {
            id: "j".into(), crew: "c".into(), title: "GCP Cost reduction".into(), prompt: "Check the FinOps hub".into(),
            column: Column::Done, failed: false, worker: None, result: "Saved $248 a day on idle VMs".into(),
            feedback: vec!["also the IPs".into()], notes: vec![], created_at: Utc::now(), started_at: None, finished_at: None,
            account: None, pinned: false, error_seen: true, jira: None, worktree: None, tree: None, cwd: None, model: None, effort: None, run: None, budget: None, paused: None,
        };
        assert!(job_matches(&j, "gcp"));
        assert!(job_matches(&j, "finops idle"), "words from the instructions and the result");
        assert!(job_matches(&j, "IPs"), "feedback too");
        assert!(!job_matches(&j, "gcp jenkins"), "every word must match");
        assert!(job_matches(&j, "  "), "an empty search keeps everything");
    }

    /// With auto-approval on, a read-only command is allowed by awak and
    /// noted; a write still waits for the user.
    #[tokio::test(flavor = "multi_thread")]
    async fn read_only_commands_are_allowed() {
        let dir = crate::test_dir().join("awak-readonly-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let log = dir.join("stdin.log");
        let p = dir.join("fake-claude-perm");
        std::fs::write(
            &p,
            format!(
                r#"#!/bin/sh
echo '{{"type":"system","subtype":"init","session_id":"s1","model":"fake"}}'
while IFS= read -r line; do
  echo "$line" >> {log}
  case "$line" in
    *'"type":"user"'*)
      echo '{{"type":"control_request","request_id":"r1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"git log --oneline | head -3"}}}}}}'
      echo '{{"type":"control_request","request_id":"r2","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"rm -rf build"}}}}}}' ;;
  esac
done
"#,
                log = log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), p.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings { auto_approve_readonly: true, ..Default::default() });
        let w = ops::create(&app, NewWs { cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..NewWs::default() }).await.unwrap();
        ops::deliver(&app, &w.id, "look around", None).await.unwrap();
        wait_for("the write to wait", || app.get(&w.id).is_some_and(|w| w.pending.len() == 1)).await;
        let w2 = app.get(&w.id).unwrap();
        assert_eq!(w2.pending[0]["request_id"], "r2", "rm still asks");
        wait_for("the allow to reach claude", || std::fs::read_to_string(&log).is_ok_and(|s| s.contains("control_response"))).await;
        let sent = std::fs::read_to_string(&log).unwrap();
        assert!(sent.contains(r#""request_id":"r1""#) && sent.contains(r#""behavior":"allow""#), "{sent}");
        assert!(!sent.contains(r#""request_id":"r2""#), "nothing answered for rm");
        let notes: Vec<String> = app.events(&w.id, 50).iter().filter(|e| e["type"] == "awak_note").filter_map(|e| e["text"].as_str().map(str::to_string)).collect();
        assert!(notes.iter().any(|n| n.starts_with("Auto-allowed (read-only) Bash: git log")), "{notes:?}");
        ops::stop(&app, &w.id);
    }

    /// "Always allow … here" remembers the command for this workspace; a
    /// trusted workspace allows everything but still asks the user questions.
    #[tokio::test(flavor = "multi_thread")]
    async fn always_allow_rules_and_trust() {
        let dir = crate::test_dir().join("awak-trust-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let log = dir.join("stdin.log");
        let p = dir.join("fake-claude-ask");
        let req = |id: &str, tool: &str, input: &str| format!(r#"echo '{{"type":"control_request","request_id":"{id}","request":{{"subtype":"can_use_tool","tool_name":"{tool}","input":{input}}}}}'"#);
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\necho '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"fake\"}}'\nwhile IFS= read -r line; do\n  echo \"$line\" >> {log}\n  case \"$line\" in\n    *'\"content\":\"A'*) {a} ;;\n    *'\"content\":\"B'*) {b1}; {b2} ;;\n    *'\"content\":\"C'*) {c1}; {c2} ;;\n    *'\"request_id\":\"r1\"'*|*'\"request_id\":\"r3\"'*) echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}' ;;\n  esac\ndone\n",
                log = log.display(),
                a = req("r1", "Bash", r#"{"command":"cd x && gh pr merge 3 --squash"}"#),
                b1 = req("r2", "Bash", r#"{"command":"gh pr merge 5 --squash"}"#),
                b2 = req("r3", "Bash", r#"{"command":"rm -rf build"}"#),
                c1 = req("r4", "Bash", r#"{"command":"rm -rf build"}"#),
                c2 = req("r5", "AskUserQuestion", r#"{"questions":[{"question":"Which?","options":[{"label":"x"}]}]}"#),
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), p.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let w = ops::create(&app, NewWs { cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..NewWs::default() }).await.unwrap();
        let pending = |app: &Shared| app.get(&w.id).unwrap().pending.iter().map(|p| p["request_id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let answered = |id: &str| std::fs::read_to_string(&log).unwrap_or_default().contains(&format!(r#""request_id":"{id}""#));

        // Asks; "Always allow" remembers `gh pr merge` here.
        ops::deliver(&app, &w.id, "A", None).await.unwrap();
        wait_for("r1 to ask", || pending(&app) == ["r1"]).await;
        assert_eq!(app.get(&w.id).unwrap().pending[0]["awak_rules"], json!(["Bash:gh pr merge"]));
        crate::chat::answer(&app, &w.id, "r1", "always", None, None).unwrap();
        assert_eq!(app.get(&w.id).unwrap().allow, ["Bash:gh pr merge"]);

        // Another merge goes through by itself; rm still asks.
        ops::deliver(&app, &w.id, "B", None).await.unwrap();
        wait_for("rm to ask", || pending(&app) == ["r3"]).await;
        wait_for("r2 allowed", || answered("r2")).await;
        assert!(!answered("r3"));
        crate::chat::answer(&app, &w.id, "r3", "deny", None, None).unwrap();

        // Trusted: rm goes through; a question still waits.
        ops::trust(&app, &w.id, true);
        ops::deliver(&app, &w.id, "C", None).await.unwrap();
        wait_for("the question to wait", || pending(&app) == ["r5"]).await;
        wait_for("r4 allowed", || answered("r4")).await;
        let notes_of = |app: &crate::app::Shared| -> Vec<String> { app.events(&w.id, 80).iter().filter(|e| e["type"] == "awak_note").filter_map(|e| e["text"].as_str().map(str::to_string)).collect() };
        // The note is written just after the answer: wait for it (slow machines).
        wait_for("the trusted note", || notes_of(&app).iter().any(|n| n.starts_with("Auto-allowed (trusted workspace)"))).await;
        let notes = notes_of(&app);
        assert!(notes.iter().any(|n| n.starts_with("Auto-allowed (allowed here) Bash: gh pr merge 5")), "{notes:?}");
        assert!(notes.iter().any(|n| n.starts_with("Auto-allowed (trusted workspace) Bash: rm -rf build")), "{notes:?}");
        ops::remove_rule(&app, &w.id, "Bash:gh pr merge");
        assert!(app.get(&w.id).unwrap().allow.is_empty());
        ops::stop(&app, &w.id);
    }

    /// Over the limit, the next message is preceded by /compact, which is
    /// not a reply of its own; moving a big chat compacts on the old account.
    #[tokio::test(flavor = "multi_thread")]
    async fn compacts_before_message_and_move() {
        let dir = crate::test_dir().join("awak-compact-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let log = dir.join("inputs.log");
        // SAFETY: tests in this module that read LOG run after this point only.
        unsafe { std::env::set_var("LOG", &log) };
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), compacting_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { accounts: vec![acct("work"), acct("home")], compact_at_tokens: 150_000, ..Default::default() });
        let w = ops::create(&app, NewWs { cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), account: Some("work".into()), ..NewWs::default() }).await.unwrap();
        let mut bus = app.tx.subscribe();
        let get = |app: &Shared| app.get(&w.id).unwrap();

        ops::deliver(&app, &w.id, "first", None).await.unwrap();
        // Idle shows a moment before the turn is wrapped up: a message in
        // between joins that turn, with no /compact before it.
        let at_rest = |app: &Shared| get(app).status == Status::Idle && !crate::chat::is_busy(app, &w.id);
        wait_for("first reply", || at_rest(&app)).await;
        assert_eq!(get(&app).context_tokens, 200_010);

        ops::deliver(&app, &w.id, "second", None).await.unwrap();
        wait_for("second reply", || at_rest(&app) && get(&app).context_tokens < 10_000).await;
        let inputs = std::fs::read_to_string(&log).unwrap();
        let order: Vec<&str> = inputs.lines().map(|l| if l.contains("/compact") { "compact" } else if l.contains("second") { "second" } else { "first" }).collect();
        assert_eq!(order, ["first", "compact", "second"], "compacted before the second message");
        let mut dones = 0;
        while let Ok(o) = bus.try_recv() {
            if matches!(o, Out::Done { .. }) {
                dones += 1;
            }
        }
        assert_eq!(dones, 2, "the compaction is not a reply of its own");
        let notes: Vec<String> = app.events(&w.id, 100).iter().filter(|e| e["type"] == "awak_note").filter_map(|e| e["text"].as_str().map(str::to_string)).collect();
        assert!(notes.iter().any(|n| n == "Compacted: 200k → 6k context"), "{notes:?}");

        // Two messages close together over the limit: one /compact, not two
        // (the second waits behind the first one's compaction).
        app.update(&w.id, |x| x.context_tokens = 180_000);
        ops::deliver(&app, &w.id, "third", None).await.unwrap();
        ops::deliver(&app, &w.id, "fourth", None).await.unwrap();
        wait_for("both replies", || std::fs::read_to_string(&log).unwrap().contains("fourth") && get(&app).status == Status::Idle).await;
        let compacts = std::fs::read_to_string(&log).unwrap().lines().filter(|l| l.contains("/compact")).count();
        assert_eq!(compacts, 2, "one for 'second', one for 'third'; none more for 'fourth'");
        assert!(!app.events(&w.id, 200).iter().any(|e| e["type"] == "assistant" && e.to_string().contains("Not enough messages")));

        // A sub-agent's context is not the conversation's.
        let before = get(&app).context_tokens;
        crate::chat::handle_for_test(&app, &w.id, json!({"type": "assistant", "parent_tool_use_id": "toolu_x",
            "message": {"content": [{"type": "text", "text": "diff read"}], "usage": {"input_tokens": 400000, "output_tokens": 10}}}));
        assert_eq!(get(&app).context_tokens, before);
        app.update(&w.id, |x| x.status = Status::Idle);

        // Grow it again, then move to "home": /compact runs on work first.
        app.update(&w.id, |x| x.context_tokens = 90_000);
        ops::set_account(&app, &w.id, "home").unwrap();
        wait_for("moved to home", || get(&app).account.as_deref() == Some("home")).await;
        let last = std::fs::read_to_string(&log).unwrap().lines().last().unwrap().to_string();
        assert!(last.contains("cfg-work") && last.contains("/compact"), "compacted on the old account: {last}");
        assert_eq!(get(&app).status, Status::Stopped, "stopped after the move; resumes on home with the next message");

        // Archive hides it.
        ops::archive(&app, &w.id, true);
        assert!(get(&app).archived);
    }

    /// A crew job moves at an account's cap too, with its next message, also
    /// while it waits for something: once, compacted first, and the message
    /// is answered on the new account. A finished one does not move or start
    /// by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_moves_at_the_cap_and_back() {
        let dir = crate::test_dir().join(format!("awak-jobcap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let log = dir.join("inputs.log");
        let claude = std::fs::read_to_string(compacting_claude(&dir)).unwrap().replace("$LOG", &log.display().to_string()).replace("      echo '{\"type\":\"assistant\"", "      sleep 1\n      echo '{\"type\":\"assistant\"");
        let bin = dir.join("job-claude");
        std::fs::write(&bin, claude).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), bin.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings {
            accounts: vec![acct("work"), acct("home")], account_order: ["work", "home", "default"].map(String::from).to_vec(),
            accounts_in_order: true, account: "auto".into(), account_caps: std::collections::HashMap::from([("work".into(), 90)]),
            auto_switch_account: true, compact_on_switch: true, ..Default::default()
        });
        let used = |x: f64| app.set_usage(Some("work"), crate::app::Usage { five_hour: Some((x, Utc::now().timestamp() + 3600)), ..Default::default() });
        let w = ops::create(&app, NewWs { cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..NewWs::default() }).await.unwrap();
        app.update(&w.id, |x| {
            x.oneshot = true;
            x.job = Some("j1".into());
        });
        let get = || app.get(&w.id).unwrap();
        let on = || get().account.unwrap_or_default();
        let sent = |what: &str| std::fs::read_to_string(&log).unwrap_or_default().lines().filter(|l| l.contains(what)).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(on(), "work");
        ops::deliver(&app, &w.id, "first step", None).await.unwrap();
        // Its Claude closes when it is done.
        wait_for("the first turn", || get().status == Status::Stopped).await;
        // Past the cap: finished, it stays and does nothing.
        used(0.93);
        crate::chat::cap_check(&app, "work");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!((on().as_str(), sent("/compact").len(), crate::chat::running_pub(&app, &w.id)), ("work", 0, false));
        // Sent on below its cap, it waits for a build (`awak wait`, its
        // Claude stays open); then the cap: the build's message moves it.
        used(0.5);
        ops::deliver(&app, &w.id, "start the build", None).await.unwrap();
        app.update(&w.id, |x| x.waiting_for = Some("the build".into()));
        wait_for("it waits", || get().activity == "Waiting for the build").await;
        assert!(crate::chat::running_pub(&app, &w.id));
        used(0.93);
        ops::deliver(&app, &w.id, "build passed", Some("awak")).await.unwrap();
        wait_for("the build's turn", || on() == "home" && !sent("build passed").is_empty() && get().status == Status::Stopped).await;
        assert!(sent("/compact").iter().all(|l| l.contains("cfg-work")) && sent("/compact").len() == 1, "{:?}", sent("/compact"));
        let got = sent("build passed");
        // (Its text has line breaks: the account is on the line it starts on.)
        let all = std::fs::read_to_string(&log).unwrap();
        let before = &all[..all.find("build passed").unwrap()];
        assert!(got.len() == 1 && before.rfind("cfg-home") > before.rfind("cfg-work"), "once, on the new account: {all}");
        // Mid-turn it never moves.
        used(0.1);
        ops::deliver(&app, &w.id, "one more", None).await.unwrap();
        assert_eq!(app.back_to(&get()).as_deref(), Some("work"));
        ops::deliver(&app, &w.id, "a word while it works", None).await.unwrap();
        assert_eq!(on(), "home");
        wait_for("that turn", || !sent("a word while").is_empty() && get().status == Status::Stopped).await;
        // Its next message takes it back.
        ops::deliver(&app, &w.id, "last step", None).await.unwrap();
        wait_for("back on work", || on() == "work" && !sent("last step").is_empty() && get().status == Status::Stopped).await;
        let got = sent("last step");
        assert!(got.len() == 1 && got[0].contains("cfg-work"), "{got:?}");
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A finished job moved to the phone (Remote Control) is still a job:
    /// writing there puts it in progress, finishing there makes it done
    /// again with the new result, with one notification.
    #[tokio::test(flavor = "multi_thread")]
    async fn job_continued_on_phone() {
        let dir = crate::test_dir().join("awak-jobphone-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        add_job(&app, "Rina", "Merge PR 4", "", None, None, None).unwrap();
        wait_for("job done", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        let wid = jobs_of(&app, &c.id)[0].worker.clone().unwrap();

        ops::to_phone(&app, &wid).await.unwrap();
        let w = app.get(&wid).unwrap();
        assert!(w.kind == Kind::Terminal && w.remote_control, "a terminal with Remote Control");
        let mut bus = app.tx.subscribe();
        ops::hook(&app, &wid, "prompt", &json!({"prompt": "merge it now"})).unwrap();
        wait_for("in progress again", || jobs_of(&app, &c.id)[0].column == Column::Doing).await;
        // Claude's idle reminder asks nothing: no notification (counted below).
        // It also says the turn is over, when its Stop never came: idle.
        ops::hook(&app, &wid, "notification", &json!({"message": "Claude is waiting for your input", "notification_type": "idle_prompt"})).unwrap();
        assert_eq!(app.get(&wid).unwrap().status, crate::app::Status::Idle);
        ops::hook(&app, &wid, "stop", &json!({"last_assistant_message": "Merged PR 4 from the phone."})).unwrap();
        wait_for("done again", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        assert_eq!(jobs_of(&app, &c.id)[0].result, "Merged PR 4 from the phone.");
        let mut notes = vec![];
        while let Ok(o) = bus.try_recv() {
            if let Out::Notify { title, id, .. } = o {
                assert_eq!(id.as_deref(), Some(w.id.as_str()), "a click opens the job's chat");
                notes.push(title);
            }
        }
        assert_eq!(notes, ["Rina finished: Merge PR 4"], "one notification");
        ops::stop(&app, &wid);
    }

    /// A running job moved to the phone: its step is cut short, it goes on
    /// in a Remote Control session told to continue, and stays in progress.
    #[tokio::test(flavor = "multi_thread")]
    async fn running_job_continued_on_phone() {
        let dir = crate::test_dir().join("awak-busyphone-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let log = dir.join("typed.log");
        let p = dir.join("fake-claude-both");
        // `-p`: the chat (busy, never answers). Otherwise: the interactive
        // Claude, which shows a Remote Control address and logs what is typed.
        std::fs::write(
            &p,
            format!(
                r#"#!/bin/sh
case " $* " in
  *" -p "*) echo '{{"type":"system","subtype":"init","session_id":"s9","model":"fake"}}'; while IFS= read -r l; do :; done ;;
  *) echo "/remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_TESTPHONE1"
     while IFS= read -r l; do echo "$l" >> {log}; done ;;
esac
"#,
                log = log.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), p.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        add_job(&app, "Rina", "Long review", "", None, None, None).unwrap();
        wait_for("job running", || jobs_of(&app, &c.id)[0].worker.as_ref().and_then(|w| app.get(w)).is_some_and(|w| w.status == Status::Working)).await;
        let wid = jobs_of(&app, &c.id)[0].worker.clone().unwrap();

        ops::to_phone(&app, &wid).await.unwrap();
        let w = app.get(&wid).unwrap();
        assert!(w.kind == Kind::Terminal && w.remote_control);
        assert_eq!(w.remote_url.as_deref(), Some("https://claude.ai/code/session_TESTPHONE1"));
        wait_for("told to go on", || std::fs::read_to_string(&log).is_ok_and(|s| s.contains("Go on with the task where you stopped"))).await;
        assert_eq!(jobs_of(&app, &c.id)[0].column, Column::Doing, "still in progress");
        ops::hook(&app, &wid, "stop", &json!({"last_assistant_message": "Review finished on the phone."})).unwrap();
        wait_for("done", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        assert_eq!(jobs_of(&app, &c.id)[0].result, "Review finished on the phone.");
        ops::stop(&app, &wid);
    }

    /// A job on its own account, its chat named after it, pinned when done;
    /// then its chat moves to another account and keeps its conversation.
    /// A chat's title where people see it: a job's title, a crew member's
    /// name for their own chat, else its name.
    #[test]
    fn chats_are_titled_as_shown() {
        let dir = crate::test_dir().join(format!("awak-title-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = Utc::now();
        let ws = |job: Option<&str>| -> crate::app::Workspace {
            serde_json::from_value(serde_json::json!({"id": "w", "name": "haruka-job", "cwd": "/tmp", "kind": "chat",
                "permission_mode": "default", "status": "idle", "job": job, "created_at": now, "updated_at": now})).unwrap()
        };
        app.jobs.lock().unwrap().push(serde_json::from_value(serde_json::json!({"id": "j1", "crew": "c1", "title": "GCP Cost reduction",
            "prompt": "", "column": "doing", "created_at": now})).unwrap());
        assert_eq!(title_of(&app, &ws(Some("j1"))), "GCP Cost reduction");
        assert_eq!(title_of(&app, &ws(None)), "haruka-job");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TEAM.md changed: idle crew chats hear it before their next message
    /// (none is woken for it); chats outside the crew are left alone.
    #[test]
    fn team_memory_changes_reach_the_crew() {
        let dir = crate::test_dir().join(format!("awak-team-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let now = Utc::now();
        for (id, crew) in [("desk1", Some("c1")), ("plain", None)] {
            let w: crate::app::Workspace = serde_json::from_value(serde_json::json!({"id": id, "name": id, "cwd": "/tmp", "kind": "chat",
                "permission_mode": "default", "status": "idle", "crew": crew, "created_at": now, "updated_at": now})).unwrap();
            app.insert(w);
        }
        team_changed(&app);
        assert!(app.get("desk1").unwrap().team_stale, "the idle crew chat hears it before its next message");
        assert!(!app.get("plain").unwrap().team_stale, "not a crew chat");
        assert!(team_note(&app).contains("TEAM.md") && team_note(&app).contains("read"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// After a restart only jobs whose turn the quit cut off are told to go
    /// on: by the status saved at the quit, or, for a chat whose Claude
    /// ended with an error as awak quit, by its log. Idle, watching and
    /// waiting jobs are left alone; a job without its chat is queued again.
    /// A job whose turn ended while a sub-agent ran (an interim result last)
    /// was cut off too, even when it also waits for a message: the
    /// sub-agent stopped with Claude, and its report never comes.
    #[test]
    fn only_cut_off_jobs_resume_after_a_restart() {
        let dir = crate::test_dir().join(format!("awak-restart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = dir.join("data");
        std::fs::create_dir_all(data.join("logs")).unwrap();
        let now = Utc::now();
        let ws = |id: &str, status: &str, extra: serde_json::Value| {
            let mut w = json!({"id": id, "name": id, "cwd": "/tmp", "kind": "chat", "permission_mode": "default",
                "status": status, "job": format!("j-{id}"), "crew": "c1", "created_at": now, "updated_at": now});
            w.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            w
        };
        let list = json!([
            ws("working", "working", json!({})),
            ws("asking", "waiting", json!({})),
            ws("idle", "idle", json!({})),
            ws("watching", "idle", json!({"watching": "next 14:10"})),
            ws("waits", "working", json!({"waiting_for": "the build"})),
            ws("killed", "error", json!({})),
            ws("failed", "error", json!({})),
            ws("subagent", "working", json!({"waiting_for": "the research agent", "activity": "Waiting for 1 background task"})),
            ws("subagent-err", "error", json!({})),
        ]);
        std::fs::write(data.join("workspaces.json"), list.to_string()).unwrap();
        let log = |id: &str, lines: &[serde_json::Value]| {
            std::fs::write(data.join("logs").join(format!("{id}.jsonl")), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        };
        // Its Claude died with awak in the middle of a turn.
        log("killed", &[json!({"type": "awak_user", "text": "go", "held": false}), json!({"type": "result", "result": "done"}),
            json!({"type": "awak_user", "text": "next", "held": false}), json!({"type": "assistant"}), json!({"type": "awak_exit", "ok": false})]);
        // The turn ended with an error before awak quit.
        log("failed", &[json!({"type": "awak_user", "text": "go", "held": false}), json!({"type": "result", "result": "API error", "is_error": true}),
            json!({"type": "awak_exit", "ok": false})]);
        // Waiting on a sub-agent (Claude carried on by itself after an earlier one).
        let interim = json!({"type": "result", "subtype": "interim", "result": "Waiting on the research agent.", "background": 1});
        log("subagent", &[json!({"type": "awak_user", "text": "go", "held": false}), json!({"type": "result", "result": "done"}), interim.clone()]);
        log("subagent-err", &[json!({"type": "awak_user", "text": "go", "held": false}), json!({"type": "result", "result": "done"}), interim,
            json!({"type": "awak_exit", "ok": false})]);
        let job = |id: &str, worker: &str| json!({"id": id, "crew": "c1", "title": id, "prompt": "", "column": "doing", "worker": worker, "created_at": now});
        let mut jobs: Vec<serde_json::Value> = ["working", "asking", "idle", "watching", "waits", "killed", "failed", "subagent", "subagent-err"].iter().map(|w| job(&format!("j-{w}"), w)).collect();
        jobs.push(job("j-gone", "nowhere"));
        std::fs::write(data.join("jobs.json"), serde_json::Value::Array(jobs).to_string()).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(data, "claude".into(), String::new()).unwrap());
        let mut resumed = after_restart(&app);
        resumed.sort();
        assert_eq!(resumed, ["asking", "killed", "subagent", "subagent-err", "working"]);
        assert!(RESUME.contains("sub-agent") && RESUME.contains("start that sub-agent again"), "{RESUME}");
        // Their chats say why their Claude stopped; the others say nothing.
        crate::chat::note_cut_off(&app);
        let noted = |id: &str| app.events(id, 20).iter().any(|e| e["type"] == "awak_note" && e["text"].as_str().is_some_and(|t| t.contains("cut off")));
        assert!(noted("subagent") && noted("working") && !noted("idle") && !noted("waits"));
        let column = |id: &str| app.jobs.lock().unwrap().iter().find(|j| j.id == id).unwrap().column;
        assert_eq!(column("j-gone"), Column::Backlog, "no chat: queued again");
        assert_eq!(column("j-idle"), Column::Doing, "left as it was");
        assert_eq!(app.get("working").unwrap().status, Status::Stopped, "its Claude is gone either way");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A shared-memory change starts no turn: it is said with the chat's
    /// next message (here a watch's), in that one message, once.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_team_note_rides_on_the_next_message() {
        let dir = crate::test_dir().join(format!("awak-team-ride-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude, std::env::var("PATH").unwrap()).unwrap());
        let w = ops::create(&app, NewWs { cwd: dir.join("work").display().to_string(), kind: Some(Kind::Chat), ..NewWs::default() }).await.unwrap();
        app.update(&w.id, |x| x.crew = Some("c1".into()));
        team_changed(&app);
        assert!(app.get(&w.id).unwrap().team_stale, "idle: nothing sent now");
        assert!(app.events(&w.id, 50).iter().all(|e| e["type"] != "awak_user"));
        ops::deliver(&app, &w.id, "Watch: is PROJ-7 merged?", Some("schedule watch: PROJ-7")).await.unwrap();
        wait_for("the turn to end", || app.get(&w.id).is_some_and(|w| w.status == Status::Idle)).await;
        let sent: Vec<String> = app.events(&w.id, 50).iter().filter(|e| e["type"] == "awak_user").filter_map(|e| e["text"].as_str().map(str::to_string)).collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].starts_with("[from schedule watch: PROJ-7] Watch: is PROJ-7 merged?") && sent[0].contains("shared memory changed"), "{}", sent[0]);
        assert_eq!(app.events(&w.id, 50).iter().filter(|e| e["type"] == "result").count(), 1, "one turn");
        assert!(!app.get(&w.id).unwrap().team_stale);
        ops::deliver(&app, &w.id, "and now?", None).await.unwrap();
        wait_for("the second turn", || app.events(&w.id, 50).iter().filter(|e| e["type"] == "result").count() == 2).await;
        let last = app.events(&w.id, 50).into_iter().rev().find(|e| e["type"] == "awak_user").unwrap();
        assert_eq!(last["text"], "and now?", "said once");
        ops::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `awak new` from a crew member's job becomes a job on their board (not
    /// a chat outside the crew); a chat started outside it can be adopted.
    #[tokio::test(flavor = "multi_thread")]
    async fn new_work_from_the_crew_stays_on_the_board() {
        let dir = crate::test_dir().join(format!("awak-crewnew-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        let c = hire(&app, Hire { name: "Haruka".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let other = dir.join("other").display().to_string();
        let r = crate::ipc::handle(&app, &json!({"op": "new_job", "name": "ui-main-remove-axios", "cwd": other, "prompt": "Raise a PR that removes axios", "from": c.desk})).await.unwrap();
        assert!(r["board"] == "Haruka", "{r}");
        let jobs = jobs_of(&app, &c.id);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].title, "ui main remove axios");
        assert!(jobs[0].prompt.starts_with(&format!("Work in {other}.")) && jobs[0].prompt.contains("removes axios"));
        assert!(!app.list().iter().any(|w| w.name == "ui-main-remove-axios"), "no chat outside the crew");
        // Without a crew member calling: the least busy one; `--crew` wins.
        let k = hire(&app, Hire { name: "Kenji".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let r = crate::ipc::handle(&app, &json!({"op": "new_job", "cwd": other, "prompt": "Bump the lockfile"})).await.unwrap();
        assert_eq!(r["board"], "Kenji", "{r}");
        let r = crate::ipc::handle(&app, &json!({"op": "new_job", "cwd": other, "prompt": "Tidy the docs", "crew": "Haruka", "from": k.desk})).await.unwrap();
        assert_eq!(r["board"], "Haruka", "{r}");
        // Pinned to the sidebar when asked: at once (--pin), or later by
        // its id or title.
        let r = crate::ipc::handle(&app, &json!({"op": "job_add", "crew": "Kenji", "title": "Measure the boot time", "pin": true})).await.unwrap();
        assert_eq!(r["pinned"], true);
        assert!(find_job(&app, r["id"].as_str().unwrap()).unwrap().pinned);
        let r = crate::ipc::handle(&app, &json!({"op": "new_job", "cwd": other, "prompt": "Explore SSR", "name": "explore-ssr", "pin": true})).await.unwrap();
        assert!(find_job(&app, r["id"].as_str().unwrap()).unwrap().pinned, "awak new --pin");
        crate::ipc::handle(&app, &json!({"op": "job_pin", "job": "bump the LOCKFILE"})).await.unwrap();
        assert!(find_job(&app, "Bump the lockfile").unwrap().pinned, "by its title, any case");
        crate::ipc::handle(&app, &json!({"op": "job_pin", "job": "Bump the lockfile", "pinned": false})).await.unwrap();
        assert!(!find_job(&app, "Bump the lockfile").unwrap().pinned, "--off");
        assert!(crate::ipc::handle(&app, &json!({"op": "job_pin", "job": "no such job"})).await.is_err());
        // The window's and other tools' `new` is still a plain chat.
        let r = crate::ipc::handle(&app, &json!({"op": "new", "name": "plain-one", "cwd": other, "from": c.desk})).await.unwrap();
        assert!(app.list().iter().any(|w| w.name == "plain-one" && w.crew.is_none()), "{r}");
        // A chat started outside the crew can be adopted.
        let plain = ops::create(&app, crate::ops::NewWs { name: Some("stray".into()), cwd: other.clone(), ..Default::default() }).await.unwrap();
        let j = adopt(&app, "stray", "Haruka", Some("Remove axios")).unwrap();
        let w = app.get(&plain.id).unwrap();
        assert_eq!((w.crew.as_deref(), w.job.as_deref(), j.worker.as_deref(), j.title.as_str()), (Some(c.id.as_str()), Some(j.id.as_str()), Some(plain.id.as_str()), "Remove axios"));
        assert!(jobs_of(&app, &c.id).iter().any(|x| x.id == j.id));
        assert!(adopt(&app, "stray", "Haruka", None).is_err(), "a job already");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `awak new` with no crew at all: says so, nothing is made.
    #[tokio::test(flavor = "multi_thread")]
    async fn new_job_needs_a_crew() {
        let dir = crate::test_dir().join(format!("awak-nocrew-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        let e = crate::ipc::handle(&app, &json!({"op": "new_job", "cwd": dir.display().to_string(), "prompt": "x"})).await.unwrap_err();
        assert!(e.to_string().contains("hire a crew member first"), "{e}");
        assert!(app.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crew member's account: Auto starts each job on the account with the
    /// most room left; an unknown one is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn crew_account_auto_picks_by_room() {
        let dir = crate::test_dir().join(format!("awak-crewacct-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { crew_max_subagents: 1, accounts: vec![acct("work"), acct("home")], ..Default::default() });
        let later = chrono::Utc::now().timestamp() + 3600;
        app.set_usage(Some("default"), crate::app::Usage { five_hour: Some((0.9, later)), seven_day: None, ..Default::default() });
        app.set_usage(Some("work"), crate::app::Usage { five_hour: Some((0.6, later)), seven_day: None, ..Default::default() });
        app.set_usage(Some("home"), crate::app::Usage { five_hour: Some((0.1, later)), seven_day: None, ..Default::default() });
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Haruka".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        assert!(set_account(&app, &c.id, Some("nope".into())).is_err());
        assert_eq!(set_account(&app, &c.id, Some("auto".into())).unwrap().account.as_deref(), Some("auto"));
        add_job(&app, "Haruka", "Check the build", "", None, None, None).unwrap();
        wait_for("job done", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        let w = app.get(jobs_of(&app, &c.id)[0].worker.as_ref().unwrap()).unwrap();
        assert_eq!(w.account.as_deref(), Some("home"), "the most room left");
        assert_eq!(set_account(&app, &c.id, Some(String::new())).unwrap().account, None, "back to Settings");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job whose account hits its usage limit moves to another account
    /// and carries on (not just "Claude stopped with an error").
    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_at_the_limit_moves_on() {
        let dir = crate::test_dir().join(format!("awak-joblimit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\n\
            while IFS= read -r line; do\n\
              case \"$CLAUDE_CONFIG_DIR\" in *cfg-work)\n\
                echo '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"You’ve hit your 5-hour limit · resets 2:40pm (Asia/Jakarta)\"}]}}'\n\
                echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"You’ve hit your 5-hour limit · resets 2:40pm (Asia/Jakarta)\",\"is_error\":true}'; exit 1;;\n\
              esac\n\
              echo '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"Validated.\",\"is_error\":false}'\n\
            done\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { crew_max_subagents: 1, accounts: vec![acct("work"), acct("home")], ..Default::default() });
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Akira".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        add_job(&app, "Akira", "jira validation skill", "", Some("work".into()), None, None).unwrap();
        for _ in 0..100 {
            let j = jobs_of(&app, &c.id)[0].clone();
            if j.column == Column::Done && j.result == "Validated." {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let j = jobs_of(&app, &c.id)[0].clone();
        let w = app.get(j.worker.as_ref().unwrap()).unwrap();
        let log = std::fs::read_to_string(app.log_path(&w.id)).unwrap();
        assert_eq!((j.result.as_str(), j.failed), ("Validated.", false), "{log}");
        assert_ne!(w.account.as_deref(), Some("work"), "moved off the account at its limit");
        assert!(log.contains("WORK hit its usage limit: moving to"), "it says so");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn job_account_pin_and_move() {
        let dir = crate::test_dir().join("awak-jobacct-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, std::env::var("PATH").unwrap()).unwrap());
        let acct = |id: &str| crate::app::Account { id: id.into(), name: id.to_uppercase(), config_dir: dir.join(format!("cfg-{id}")).display().to_string(), agent: Default::default() };
        app.save_settings(crate::app::Settings { crew_max_subagents: 1, accounts: vec![acct("work"), acct("home")], ..Default::default() });
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();

        let j = add_job(&app, "Rina", "Check  the GCP cost", "", Some("work".into()), None, None).unwrap();
        assert_eq!(j.account.as_deref(), Some("work"));
        wait_for("job done", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        let w = app.get(jobs_of(&app, &c.id)[0].worker.as_ref().unwrap()).unwrap();
        assert_eq!(w.account.as_deref(), Some("work"), "the job's account, not the crew member's");
        assert_eq!(w.name, "rina-check-the-gcp-cost");

        set_pinned(&app, &j.id, true).unwrap();
        assert!(jobs_of(&app, &c.id)[0].pinned);

        // Its chat starts working again without a message (Claude carrying
        // on after background sub-agents): the job is in progress again.
        app.update(&w.id, |x| x.status = crate::app::Status::Working);
        wait_for("job back in progress", || jobs_of(&app, &c.id)[0].column == Column::Doing).await;
        assert!(jobs_of(&app, &c.id)[0].pinned, "still pinned for when it is done again");
        app.update(&w.id, |x| x.status = crate::app::Status::Idle);
        let mut bus = app.tx.subscribe();
        app.emit(Out::Done { id: w.id.clone(), text: "Done again.".into() });
        wait_for("job done again", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        let mut notes = vec![];
        while let Ok(o) = bus.try_recv() {
            if let Out::Notify { title, id, .. } = o {
                assert_eq!(id.as_deref(), Some(w.id.as_str()), "a click opens the job's chat");
                notes.push(title);
            }
        }
        assert_eq!(notes, ["Rina finished: Check  the GCP cost"], "one notification per finished job");
        assert_eq!(jobs_of(&app, &c.id)[0].result, "Done again.");

        // Renaming the job renames its chat too.
        rename_job(&app, &j.id, "  GCP   cost review ").unwrap();
        assert_eq!(jobs_of(&app, &c.id)[0].title, "GCP cost review");
        assert_eq!(app.get(&w.id).unwrap().name, "rina-gcp-cost-review");
        assert!(rename_job(&app, &j.id, "   ").is_err(), "a job needs a title");

        // Its conversation lives in the work account's folder; moving the chat
        // to "home" copies it there and keeps the session.
        let sid = w.session_id.clone().expect("a session");
        let conv = dir.join("cfg-work/projects/-tmp-work");
        std::fs::create_dir_all(&conv).unwrap();
        std::fs::write(conv.join(format!("{sid}.jsonl")), "{}\n").unwrap();
        ops::set_account(&app, &w.id, "home").unwrap();
        let moved = app.get(&w.id).unwrap();
        assert_eq!(moved.account.as_deref(), Some("home"));
        assert_eq!(moved.session_id.as_deref(), Some(sid.as_str()), "conversation kept");
        let slug = ops::project_slug(&moved.cwd);
        assert!(dir.join(format!("cfg-home/projects/{slug}/{sid}.jsonl")).is_file(), "copied to where Claude looks on the new account");
        // Compacting before a move back is not work on the job: it stays done
        // (a compaction ends without a Done, so it would stay in progress).
        crate::chat::compact(&app, &app.get(&w.id).unwrap(), Some("work".into())).unwrap();
        wait_for("moved after compacting", || app.get(&w.id).unwrap().account.as_deref() == Some("work")).await;
        assert_eq!(jobs_of(&app, &c.id)[0].column, Column::Done, "compacting reopened the job");

        // On Remote Control (shown as a chat): changing the account ends it
        // and moves the chat.
        app.update(&w.id, |x| {
            x.kind = crate::app::Kind::Terminal;
            x.chat_view = true;
            x.remote_control = true;
            x.status = crate::app::Status::Idle;
        });
        ops::set_account(&app, &w.id, "home").unwrap();
        let moved = app.get(&w.id).unwrap();
        assert_eq!((moved.kind, moved.chat_view, moved.remote_control), (crate::app::Kind::Chat, false, false), "Remote Control ended");
        assert_eq!(moved.account.as_deref(), Some("home"));
        // Busy chats do not move.
        app.update(&w.id, |x| x.status = crate::app::Status::Working);
        assert!(ops::set_account(&app, &w.id, "work").is_err());

        // Handed to another crew member: on their board, its chat theirs.
        let b = hire(&app, Hire { name: "Budi".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let moved = move_job(&app, &j.id, "Budi").unwrap();
        assert_eq!(moved.crew, b.id);
        let chat = app.get(&w.id).unwrap();
        assert_eq!(chat.crew.as_deref(), Some(b.id.as_str()));
        assert!(chat.name.starts_with("budi-"), "{}", chat.name);
        assert!(app.events(&w.id, 5).iter().any(|e| e["text"].as_str().is_some_and(|t| t.starts_with("Moved from Rina to Budi"))));
        assert!(move_job(&app, &j.id, "Nobody").is_err());
    }

    /// A request for work in Slack or Teams: proposed as a job, never sent
    /// by itself; made into a job for the crew member the user picks, with
    /// the thread to report back to.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_request_becomes_a_job() {
        let dir = crate::test_dir().join(format!("awak-reqjob-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings { crew_max_subagents: 1, ..Default::default() });
        hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let d = |link: &str, kind: &str, job: Option<&str>| crate::replies::Draft {
            link: link.into(),
            app: "teams".into(),
            place: "ci-builds".into(),
            kind: kind.into(),
            from: "Priya".into(),
            message: "Can we plan all 4 repositories together?".into(),
            text: "Picked up as a job.\n🤖 Posted by Claude on my behalf".into(),
            job: job.map(str::to_string),
            job_prompt: job.map(|_| "Make the planning stage analyse all repositories of a ticket together.".to_string()),
            ..crate::replies::Draft::default()
        };
        // A job request waits, even as a direct message.
        let (r, now) = crate::replies::draft(&app, d("https://teams.microsoft.com/l/message/1", "dm", Some("Plan multi-repo tickets together"))).unwrap();
        assert!(!now && r.job.is_some(), "a job request always waits");
        // An answer in a channel: waits, unless answers go by themselves.
        let (_, now) = crate::replies::draft(&app, d("https://teams.microsoft.com/l/message/2", "channel", None)).unwrap();
        assert!(!now);
        let mut st = app.settings();
        st.auto_send_answers = true;
        app.save_settings(st);
        let (_, now) = crate::replies::draft(&app, d("https://teams.microsoft.com/l/message/3", "channel", None)).unwrap();
        assert!(now, "answers go by themselves");
        let (_, now) = crate::replies::draft(&app, d("https://teams.microsoft.com/l/message/4", "dm", Some("Another job"))).unwrap();
        assert!(!now, "job requests still wait");

        let made = crate::replies::make_job(&app, &r.id, "Rina", Some("Plan multi-repo tickets as one".into()), None).await.unwrap();
        let idea = made.job.unwrap();
        assert_eq!((idea.crew.as_deref(), idea.title.as_str()), (Some("Rina"), "Plan multi-repo tickets as one"));
        let job = app.jobs.lock().unwrap().iter().find(|j| Some(&j.id) == idea.id.as_ref()).cloned().unwrap();
        assert_eq!(job.title, "Plan multi-repo tickets as one");
        assert!(job.prompt.contains("https://teams.microsoft.com/l/message/1") && job.prompt.contains("post a short update in that thread"), "{}", job.prompt);
        assert!(crate::replies::make_job(&app, &r.id, "Rina", None, None).await.is_err(), "made once");

        // Jobs made without asking: the inbox's draft makes it at once, and
        // the inbox chat posts the acknowledgement itself.
        let mut st = app.settings();
        st.auto_job_crew = "Rina".into();
        app.save_settings(st);
        let draft = serde_json::json!({"op": "reply", "do": "draft", "link": "https://x.slack.com/archives/C1/p9", "app": "slack",
            "kind": "channel", "from": "Lee", "message": "Can you fix the missing jira widget?", "text": "On it.",
            "job": "Fix the missing jira widget", "job_prompt": "Find why the widget shows missing jira and open a PR."});
        let out = crate::ipc::handle(&app, &draft).await.unwrap();
        assert_eq!((out["send"].as_bool(), out["job_for"].as_str()), (Some(true), Some("Rina")));
        assert!(app.jobs.lock().unwrap().iter().any(|j| j.title == "Fix the missing jira widget"), "made at once");
        let again = crate::ipc::handle(&app, &draft).await.unwrap();
        assert_eq!(again["had"], true, "once per message");
        assert_eq!(app.jobs.lock().unwrap().iter().filter(|j| j.title == "Fix the missing jira widget").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed job stays in the sidebar until its chat is opened; a job
    /// that failed before this was kept counts as seen.
    #[tokio::test(flavor = "multi_thread")]
    async fn failed_job_stays_until_opened() {
        let dir = crate::test_dir().join(format!("awak-failseen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let j = add_job(&app, "Rina", "Deploy it", "", None, None, None).unwrap();
        wait_for("job done", || jobs_of(&app, &c.id)[0].column == Column::Done).await;
        assert!(jobs_of(&app, &c.id)[0].error_seen, "a job that finished well has nothing to see");
        finish(&app, &j.id, "Claude stopped with an error before finishing.".into(), true);
        assert!(!jobs_of(&app, &c.id)[0].error_seen, "failed: stays in the sidebar");
        let worker = jobs_of(&app, &c.id)[0].worker.clone().unwrap();
        ops::seen(&app, &worker);
        assert!(jobs_of(&app, &c.id)[0].error_seen, "its chat opened: seen");
        let old: Job = serde_json::from_value(json!({"id": "o", "crew": "c", "title": "t", "prompt": "", "column": "done", "failed": true, "created_at": Utc::now()})).unwrap();
        assert!(old.error_seen, "an old failure is not brought back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A character change: Claude's proposal (the preset follows the
    /// traits), then saved, and their chat's prompt says the new role.
    #[tokio::test(flavor = "multi_thread")]
    async fn character_change_in_words() {
        let dir = crate::test_dir().join(format!("awak-character-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        // A Claude answering one-off questions with a proposal.
        let fake = dir.join("fake-claude");
        std::fs::write(&fake, "#!/bin/sh\necho '{\"type\":\"result\",\"result\":\"Here: {\\\"preset\\\": \\\"Professional\\\", \\\"traits\\\": {\\\"verbosity\\\": 4, \\\"formality\\\": 3, \\\"warmth\\\": 4, \\\"directness\\\": 6, \\\"humor\\\": 12, \\\"updates\\\": 5}, \\\"brief\\\": \\\" Reviews backend and infra PRs \\\", \\\"why\\\": \\\"Less formal, more humor.\\\"}\"}'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), fake.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let c = hire(&app, Hire { name: "Haruka".into(), cwd: dir.join("work").display().to_string(), preset: "Professional".into(),
            traits: PRESETS[3].traits, brief: "Reviews backend PRs".into(), ..Hire::default() }).await.unwrap();
        assert!(suggest_character(&app, &c.id, "  ").await.is_err(), "say what should change");
        let ch = suggest_character(&app, &c.id, "less formal, more humor, also infra").await.unwrap();
        assert_eq!((ch.traits.formality, ch.traits.humor), (3, 10), "kept to 0-10");
        assert_eq!(ch.preset, "Custom", "no longer the Professional preset's traits");
        assert_eq!((ch.brief.as_str(), ch.why.as_str()), ("Reviews backend and infra PRs", "Less formal, more humor."));
        assert_eq!(get(&app, &c.id).unwrap().traits, PRESETS[3].traits, "a proposal is not saved");

        let saved = set_character(&app, &c.id, &ch).unwrap();
        assert_eq!((saved.preset.as_str(), saved.traits.humor, saved.brief.as_str()), ("Custom", 10, "Reviews backend and infra PRs"));
        assert!(app.crews.lock().unwrap().iter().any(|x| x.id == c.id && x.traits.humor == 10));
        assert!(std::fs::read_to_string(dir.join("crews.json")).unwrap().contains("Reviews backend and infra PRs"), "saved to disk");
        assert!(app.get(&c.desk).unwrap().persona.contains("Reviews backend and infra PRs"), "their chat's prompt");

        // The shared memory: in every crew member's and job's prompt, and
        // shown after their own memory.
        let team = team_memory_path(&app);
        assert!(team.is_file(), "made at hire");
        assert!(app.get(&c.desk).unwrap().persona.contains(&format!("shared memory is {}", team.display())));
        std::fs::write(&team, "# Team memory\n\n- 2026-11-25: always post the findings on someone else's PR\n").unwrap();
        let shown = memory_view(&app, &c.id);
        assert!(shown.starts_with("# Haruka's memory") && shown.contains("always post the findings"), "{shown}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hire, queue three jobs with a limit of two, finish, review, fire.
    #[tokio::test(flavor = "multi_thread")]
    async fn crew_pipeline() {
        let dir = crate::test_dir().join("awak-crew-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let claude = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings { crew_max_subagents: 2, ..Default::default() });
        tokio::spawn(run(app.clone()));

        let c = hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let desk = app.get(&c.desk).unwrap();
        assert_eq!(desk.crew.as_deref(), Some(c.id.as_str()));
        assert!(desk.persona.contains("You are Rina"), "desk prompt");
        assert!(memory_path(&app, &c.id).exists(), "memory file");
        assert!(hire(&app, Hire { name: "rina".into(), cwd: dir.display().to_string(), ..Hire::default() }).await.is_err(), "names are unique");

        let mut bus = app.tx.subscribe();
        for t in ["one", "two", "three"] {
            add_job(&app, "Rina", t, "", None, None, None).unwrap();
        }
        assert_eq!(columns(&app, &c.id), [Column::Doing, Column::Doing, Column::Backlog], "at most two at once");

        wait_for("all jobs done", || columns(&app, &c.id).iter().all(|c| *c == Column::Done)).await;
        // One notification per finished job, from the crew member, not a
        // second one from the job's chat.
        // A job shows done just before its notification goes out: wait for
        // all three, then a moment more for any duplicate.
        let mut finished = vec![];
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        while finished.len() < 3 {
            match tokio::time::timeout_at(until, bus.recv()).await {
                Ok(Ok(Out::Notify { title, .. })) if title.contains("finished") => finished.push(title),
                Ok(Ok(_)) => {}
                _ => break,
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        while let Ok(o) = bus.try_recv() {
            if let Out::Notify { title, .. } = o
                && title.contains("finished") {
                    finished.push(title);
                }
        }
        finished.sort();
        assert_eq!(finished, ["Rina finished: one", "Rina finished: three", "Rina finished: two"]);
        let jobs = jobs_of(&app, &c.id);
        assert!(jobs.iter().all(|j| j.result == "Did the job. Tests pass." && !j.failed));
        let workers: Vec<_> = jobs.iter().map(|j| app.get(j.worker.as_ref().unwrap()).unwrap()).collect();
        assert!(workers.iter().all(|w| w.oneshot && w.job.is_some() && w.crew.as_deref() == Some(c.id.as_str())));
        assert!(workers[0].persona.contains("sub-agent doing one job for Rina"));
        assert!(workers[0].persona.contains(WORK_STANDARD), "every sub-agent gets the full work standard");
        assert!(desk.persona.contains(WORK_STANDARD), "so does every crew member");

        // No review step: a finished job can still be sent back with feedback.
        send_back(&app, &jobs[1].id, "Also update the changelog").await.unwrap();
        let j1 = |app: &Shared| jobs_of(app, &c.id).into_iter().find(|j| j.id == jobs[1].id).unwrap();
        assert_eq!(j1(&app).column, Column::Doing);
        wait_for("sent-back job done again", || j1(&app).column == Column::Done).await;
        assert_eq!(j1(&app).feedback, ["Also update the changelog"]);
        assert_eq!(jobs_of(&app, &c.id).iter().find(|j| j.id == jobs[0].id).unwrap().column, Column::Done);
        // Writing to a finished job's sub-agent puts the job back in progress.
        let j0 = |app: &Shared| jobs_of(app, &c.id).into_iter().find(|j| j.id == jobs[0].id).unwrap();
        ops::deliver(&app, jobs[0].worker.as_ref().unwrap(), "One more thing: add a test.", None).await.unwrap();
        assert_eq!(j0(&app).column, Column::Doing, "a message reopens the job");
        wait_for("reopened job done again", || j0(&app).column == Column::Done).await;

        // A crew member adds jobs through the socket, from their desk.
        let listener = crate::ipc::bind(&app.socket).await.unwrap();
        tokio::spawn(crate::ipc::serve(app.clone(), listener));
        let r = crate::ipc::call(&app.socket, json!({"op": "job_add", "from": c.desk, "title": "from the desk"})).await.unwrap();
        assert_eq!(r["crew"], c.id.as_str());
        let list = crate::ipc::call(&app.socket, json!({"op": "job_list", "crew": "Rina"})).await.unwrap();
        assert_eq!(list["jobs"].as_array().unwrap().len(), 4);

        // Let go while the job just added is starting: hand everything
        // unfinished over to Kai.
        let kai = hire(&app, Hire { name: "Kai".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.unwrap();
        let before: Vec<String> = jobs_of(&app, &c.id).iter().filter(|j| j.column != Column::Done).map(|j| j.id.clone()).collect();
        let_go(&app, &c.id, Handover::To(kai.id.clone())).unwrap();
        // What was handed over: the jobs not done when Rina left (one may
        // finish between the look above and the handover).
        let unfinished: Vec<String> = jobs_of(&app, &kai.id).iter().map(|j| j.id.clone()).collect();
        assert!(unfinished.iter().all(|id| before.contains(id)), "only unfinished jobs move");
        let rina = get(&app, &c.id).unwrap();
        assert!(!rina.active(), "archived, not deleted");
        assert!(memory_path(&app, &c.id).exists(), "memory kept");
        assert!(app.get(&c.desk).is_some(), "desk chat kept");
        assert_eq!(jobs_of(&app, &c.id).iter().filter(|j| j.column != Column::Done).count(), 0, "nothing unfinished left with Rina");
        assert_eq!(jobs_of(&app, &c.id).iter().filter(|j| j.column == Column::Done).count(), 4 - unfinished.len(), "finished jobs stay with Rina");
        for id in &unfinished {
            let j = app.jobs.lock().unwrap().iter().find(|j| &j.id == id).cloned().unwrap();
            assert_eq!(j.crew, kai.id, "handed over");
            assert!(j.notes.iter().any(|n| n.contains("Handed over from Rina to Kai")));
        }
        assert!(add_job(&app, "Rina", "late", "", None, None, None).is_err(), "no new jobs for an archived crew member");
        wait_for("Kai finishes the handed-over jobs", || jobs_of(&app, &kai.id).iter().all(|j| j.column == Column::Done)).await;
        assert!(hire(&app, Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Hire::default() }).await.is_ok(), "the name is free again");

        // Each job ran once: one worker per job (the hand-over restarted the
        // one that was starting, it did not run twice).
        for id in &unfinished {
            let workers = app.list().iter().filter(|w| w.job.as_deref() == Some(id.as_str())).count();
            assert!(workers <= 2, "job {id} has {workers} workers");
        }

        // Let go without hand-over: everything unfinished is stopped.
        let_go(&app, &kai.id, Handover::Stop).unwrap();
        assert!(jobs_of(&app, &kai.id).iter().all(|j| j.column == Column::Done), "all closed");
        let gone = [c.id.clone(), kai.id.clone()];
        wait_for("no Claude running for anyone let go", || {
            let running: Vec<String> = app.procs.lock().unwrap().keys().cloned().collect();
            app.list().iter().filter(|w| w.crew.as_ref().is_some_and(|x| gone.contains(x))).all(|w| !running.contains(&w.id))
        })
        .await;
        // Nobody's worker picks up a job afterwards.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(app.jobs.lock().unwrap().iter().filter(|j| gone.contains(&j.crew)).all(|j| j.column != Column::Doing));
    }

    /// A stand-in for Claude that works in git where it runs, as the job
    /// says: MAKE_DIRTY leaves a file uncommitted, MAKE_COMMIT commits one,
    /// MAKE_PUSH pushes the branch, GO_SLOW takes its time.
    fn git_claude(dir: &std::path::Path) -> String {
        let p = dir.join("git-claude");
        std::fs::write(
            &p,
            "#!/bin/sh\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"model\":\"fake\"}'\n\
             while IFS= read -r line; do \
             case \"$line\" in *MAKE_DIRTY*) echo draft > draft.txt;; esac; \
             case \"$line\" in *MAKE_COMMIT*) echo $$ > \"work-$$.txt\"; git add . && git -c user.name=T -c user.email=t@example.com -c commit.gpgsign=false commit -qm work;; esac; \
             case \"$line\" in *MAKE_PUSH*) git push -q origin HEAD;; esac; \
             case \"$line\" in *GO_SLOW*) sleep 4;; *) sleep 1;; esac; \
             echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"result\\\":\\\"Done in $(pwd) on $(git branch --show-current 2>/dev/null)\\\",\\\"is_error\\\":false}\"; done\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    fn job(app: &Shared, id: &str) -> Job {
        app.jobs.lock().unwrap().iter().find(|j| j.id == id).cloned().unwrap()
    }

    /// A worktree per job: in a git repository each job runs on its own
    /// branch in its own worktree (two at once on one repository: two);
    /// clean, merged or pushed ones go when done, ones with unsaved work stay
    /// (and say so) until removed on purpose; they come back for more work,
    /// survive a restart, and ones deleted by hand are pruned.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_worktree_per_job() {
        use crate::worktree::tests::{fixture, sh};
        let dir = crate::test_dir().join(format!("awak-crew-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (repo, _remote) = fixture(&dir.join("git"));
        let (other, _) = fixture(&dir.join("git2"));
        let plain = dir.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let data = std::fs::canonicalize(dir.join("data")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), git_claude(&dir), std::env::var("PATH").unwrap()).unwrap());
        app.save_settings(crate::app::Settings { crew_max_subagents: 4, ..Default::default() });
        assert!(app.settings().job_worktrees, "on by default");
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire { name: "Rina".into(), cwd: repo.display().to_string(), ..Hire::default() }).await.unwrap();
        assert!(app.get(&c.desk).unwrap().persona.contains("on its own branch, in its own worktree"), "the crew member knows");

        // Two jobs at once on one repository: two branches, two worktrees.
        let a = add_job(&app, "Rina", "Tidy the README", "Look around. GO_SLOW", None, None, None).unwrap();
        let b = add_job(&app, "Rina", "Draft the cart", "Start it. MAKE_DIRTY GO_SLOW", None, None, None).unwrap();
        wait_for("both started", || [&a.id, &b.id].iter().all(|id| job(&app, id).worker.is_some())).await;
        let (ja, jb) = (job(&app, &a.id), job(&app, &b.id));
        let (ta, tb) = (ja.tree.clone().unwrap(), jb.tree.clone().unwrap());
        assert_ne!(ta.path, tb.path);
        assert_eq!(ta.branch, format!("awak/{}-tidy-the-readme", &a.id[..6]));
        assert!(ta.path.starts_with(&data.join("worktrees").display().to_string()), "under awak's data folder: {}", ta.path);
        for (j, t) in [(&ja, &ta), (&jb, &tb)] {
            let w = app.get(j.worker.as_ref().unwrap()).unwrap();
            assert_eq!(w.cwd, t.cwd, "the worker runs in its worktree");
            assert_eq!(w.branch.as_deref(), Some(t.branch.as_str()));
            assert!(w.persona.contains(&format!("on branch {}", t.branch)) && w.persona.contains("Never switch"), "told where it works");
        }
        assert_eq!(sh(&repo, &["branch", "--show-current"]), "main", "the main checkout is untouched");
        assert_eq!(sh(&repo, &["status", "--porcelain"]), "");

        // Stopped while it has uncommitted work: kept, on the board.
        wait_for("the draft written", || std::path::Path::new(&tb.path).join("draft.txt").exists()).await;
        delete_job(&app, &b.id);
        let jb = job(&app, &b.id);
        assert!(jb.column == Column::Done && jb.failed, "stays on the board");
        assert_eq!(jb.tree.as_ref().unwrap().kept.as_deref(), Some("1 uncommitted change"));
        assert!(std::path::Path::new(&tb.path).join("draft.txt").exists());
        // Removing it: not over its changes unless forced (the second "yes").
        assert!(remove_tree(&app, &b.id, false).is_err());
        assert!(std::path::Path::new(&tb.path).exists());
        let jb = remove_tree(&app, &b.id, true).unwrap();
        assert!(jb.tree.as_ref().unwrap().removed && !std::path::Path::new(&tb.path).exists());

        // Done, clean, nothing of its own: the worktree and the branch go.
        wait_for("tidy done and cleaned", || job(&app, &a.id).tree.is_some_and(|t| t.removed)).await;
        assert!(!std::path::Path::new(&ta.path).exists());
        assert!(sh(&repo, &["branch", "--list", &ta.branch]).is_empty(), "a branch with nothing of its own goes");

        // Committed, not pushed: kept, and says so. Pushed: removed, the
        // branch stays; a send-back brings the worktree back.
        let k = add_job(&app, "Rina", "Keep it", "MAKE_COMMIT", None, None, None).unwrap();
        let p = add_job(&app, "Rina", "Ship it", "MAKE_COMMIT MAKE_PUSH", None, None, None).unwrap();
        wait_for("kept", || job(&app, &k.id).tree.is_some_and(|t| t.kept.is_some())).await;
        let tk = job(&app, &k.id).tree.unwrap();
        assert_eq!((tk.kept.as_deref(), tk.ahead, tk.unpushed, tk.removed), (Some("1 unpushed commit"), 1, 1, false));
        wait_for("shipped and cleaned", || job(&app, &p.id).tree.is_some_and(|t| t.removed)).await;
        let tp = job(&app, &p.id).tree.unwrap();
        assert!(!sh(&repo, &["branch", "--list", &tp.branch]).is_empty(), "a pushed branch stays");
        assert!(job(&app, &p.id).notes.iter().any(|n| n.starts_with("Worktree removed")));
        send_back(&app, &p.id, "Also the changelog").await.unwrap();
        wait_for("back in its worktree", || std::path::Path::new(&tp.path).is_dir()).await;
        wait_for("done again", || job(&app, &p.id).column == Column::Done).await;
        assert!(job(&app, &p.id).result.contains(&tp.branch), "it worked on its branch again: {}", job(&app, &p.id).result);

        // Not a git repository: as before. Settings off; a crew member's
        // and a job's own choice over it.
        hire(&app, Hire { name: "Kai".into(), cwd: plain.display().to_string(), ..Hire::default() }).await.unwrap();
        let n = add_job(&app, "Kai", "Plain", "", None, None, None).unwrap();
        wait_for("plain started", || job(&app, &n.id).worker.is_some()).await;
        assert!(job(&app, &n.id).tree.is_none());
        assert_eq!(app.get(&job(&app, &n.id).worker.unwrap()).unwrap().cwd, std::fs::canonicalize(&plain).unwrap().display().to_string());
        let mut s = app.settings();
        s.job_worktrees = false;
        app.save_settings(s);
        let started = |id: &str| job(&app, id).worker.is_some();
        let off = add_job(&app, "Rina", "Setting off", "", None, None, None).unwrap();
        wait_for("off started", || started(&off.id)).await;
        assert!(job(&app, &off.id).tree.is_none(), "the setting");
        assert_eq!(app.get(&job(&app, &off.id).worker.unwrap()).unwrap().cwd, c.cwd, "in the folder itself");
        let on = add_job(&app, "Rina", "Job says yes", "", None, None, Some(true)).unwrap();
        wait_for("on started", || started(&on.id)).await;
        assert!(job(&app, &on.id).tree.is_some(), "the job's own choice");
        set_worktree(&app, &c.id, Some(true)).unwrap();
        let mine = add_job(&app, "Rina", "Member says yes", "", None, None, None).unwrap();
        let no = add_job(&app, "Rina", "Job says no", "", None, None, Some(false)).unwrap();
        wait_for("both started", || started(&mine.id) && started(&no.id)).await;
        assert!(job(&app, &mine.id).tree.is_some(), "the crew member's choice over the setting");
        assert!(job(&app, &no.id).tree.is_none(), "the job's over the crew member's");
        // Jobs from before worktrees keep working as they did.
        let old: Job = serde_json::from_value(json!({"id": "old1", "crew": c.id, "title": "Old", "prompt": "x", "column": "backlog", "created_at": Utc::now()})).unwrap();
        assert_eq!(old.worktree, Some(false));
        assert!(!wants_worktree(&app, &get(&app, &c.id).unwrap(), &old));

        // `awak new --cwd` another repository: a worktree of that one.
        let r = crate::ipc::handle(&app, &json!({"op": "new_job", "cwd": other.display().to_string(), "prompt": "Bump it", "crew": "Rina"})).await.unwrap();
        let id = r["id"].as_str().unwrap().to_string();
        wait_for("other started", || started(&id)).await;
        let t = job(&app, &id).tree.unwrap();
        assert_eq!(t.repo, other.display().to_string());
        let w = job(&app, &id).worker.unwrap();
        // Sent just after the worker is attached.
        wait_for("its first message", || !app.prompts(&w).is_empty()).await;
        let first = app.prompts(&w).first().map(|x| x.0.clone()).unwrap_or_default();
        assert!(first.starts_with(&format!("Work in {} (your own worktree of {}).", t.cwd, other.display())), "{first}");
        // The CLI's flag.
        let r = crate::ipc::handle(&app, &json!({"op": "job_add", "crew": "Rina", "title": "Flagged", "worktree": false})).await.unwrap();
        assert_eq!(r["worktree"], false);

        // Deleted by hand: seen as removed, and pruned.
        wait_for("all done", || jobs_of(&app, &c.id).iter().all(|j| j.column == Column::Done)).await;
        std::fs::remove_dir_all(&tk.path).unwrap();
        tokio::task::spawn_blocking({
            let app = app.clone();
            move || refresh_trees(&app)
        })
        .await
        .unwrap();
        assert!(job(&app, &k.id).tree.unwrap().removed);
        assert!(!sh(&repo, &["worktree", "list"]).contains(&tk.path), "pruned");

        // A restart: the jobs keep their branches and worktrees.
        app.save_crew();
        let again = crate::app::App::load(data.clone(), git_claude(&dir), std::env::var("PATH").unwrap()).unwrap();
        let reloaded = again.jobs.lock().unwrap().iter().find(|j| j.id == on.id).cloned().unwrap();
        assert_eq!(reloaded.tree, job(&app, &on.id).tree);
        assert!(reloaded.tree.is_some());
        // Paused at its budget: it goes on later, so its worktree stays.
        let slow = add_job(&app, "Rina", "Long one", "GO_SLOW", None, None, Some(true)).unwrap();
        wait_for("long one started", || started(&slow.id)).await;
        let pause = crate::budget::Pause { scope: format!("job:{}", slow.id), what: "this job's budget".into(), limit: 1.0, used: 1.2, day: String::new(), cut: true, held: vec![] };
        pause_job(&app, &slow.id, pause);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let app2 = app.clone();
        let id2 = slow.id.clone();
        tokio::task::spawn_blocking(move || refresh_trees(&app2)).await.unwrap();
        settle_tree(&app, &id2);
        let t = job(&app, &slow.id).tree.unwrap();
        assert!(job(&app, &slow.id).paused.is_some() && !t.removed && std::path::Path::new(&t.path).is_dir(), "kept for when it goes on");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// With the real `claude` (haiku, a few cents): a crew member asked for work
/// queues a job instead of doing it, and a sub-agent does the job.
/// `cargo build --profile deploy && cargo test --profile deploy -- --ignored crew_real_claude`
#[cfg(test)]
mod real {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn crew_real_claude() {
        let dir = crate::test_dir().join("awak-crew-real");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let home = std::env::var("HOME").unwrap();
        // The desk runs `awak job add`: put the awak binary on its PATH.
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy");
        let path = format!("{}:{}", bin.canonicalize().unwrap().display(), std::env::var("PATH").unwrap());
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), format!("{home}/.local/bin/claude"), path).unwrap());
        let listener = crate::ipc::bind(&app.socket).await.unwrap();
        tokio::spawn(crate::ipc::serve(app.clone(), listener));
        tokio::spawn(run(app.clone()));
        let c = hire(&app, Hire {
            name: "Rina".into(),
            cwd: dir.join("work").display().to_string(),
            model: Some("haiku".into()),
            permission_mode: Some("bypassPermissions".into()),
            ..Hire::default()
        })
        .await
        .unwrap();
        ops::deliver(&app, &c.desk, "Please get a file hello.txt created in the project folder, containing the word hi.", None).await.unwrap();
        for _ in 0..180 {
            if jobs_of(&app, &c.id).iter().any(|j| j.column == Column::Done) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let jobs = jobs_of(&app, &c.id);
        println!("jobs: {:#?}", jobs.iter().map(|j| (&j.title, j.column, &j.result)).collect::<Vec<_>>());
        assert!(!jobs.is_empty(), "the crew member did not queue a job");
        assert!(jobs.iter().any(|j| j.column == Column::Done && !j.failed), "no job finished");
        let hello = std::fs::read_to_string(dir.join("work/hello.txt")).unwrap_or_default();
        assert!(hello.contains("hi"), "hello.txt: {hello:?}");
        for w in app.list() {
            crate::ops::stop(&app, &w.id);
        }
    }
}

/// `cargo test --profile deploy -- --ignored suggest_real --nocapture`
#[cfg(test)]
mod suggest_real {
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn suggest_real() {
        let dir = crate::test_dir().join("awak-suggest-real");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = std::env::var("HOME").unwrap();
        let app = std::sync::Arc::new(
            crate::app::App::load(dir, format!("{home}/.local/bin/claude"), std::env::var("PATH").unwrap()).unwrap(),
        );
        let s = super::suggest_with_claude(&app, "A woman named Ayu who pairs with our junior developers: patient, explains the why, never condescending.").await.unwrap();
        println!("{s:#?}");
        assert!(s.traits.verbosity >= 6 && s.traits.warmth >= 6, "a patient mentor explains and is warm");
        assert_eq!(s.gender, Some(super::Gender::Female));
        assert_eq!(s.name.as_deref(), Some("Ayu"));
    }

    /// A character change in words, by real Claude: only what was asked.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn character_real() {
        let dir = crate::test_dir().join("awak-character-real");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let home = std::env::var("HOME").unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), format!("{home}/.local/bin/claude"), std::env::var("PATH").unwrap()).unwrap());
        let c = super::hire(&app, super::Hire { name: "Haruka".into(), cwd: dir.join("work").display().to_string(), preset: "Professional".into(),
            traits: super::PRESETS[3].traits, brief: "Reviews our backend PRs".into(), ..super::Hire::default() }).await.unwrap();
        let ch = super::suggest_character(&app, &c.id, "less formal and a bit of humor; she also reviews infra changes now").await.unwrap();
        println!("{ch:#?}");
        assert!(ch.traits.formality < c.traits.formality && ch.traits.humor > c.traits.humor, "what was asked");
        assert_eq!((ch.traits.verbosity, ch.traits.warmth), (c.traits.verbosity, c.traits.warmth), "the rest kept");
        assert!(ch.brief.to_lowercase().contains("infra") && ch.brief.to_lowercase().contains("backend"), "role widened, not replaced");
    }

    /// A job's Jira project: the setting by default, the job's own choice
    /// over it; the worker is told to find or create the ticket.
    #[test]
    fn jobs_find_their_jira_ticket() {
        let dir = crate::test_dir().join(format!("awak-jira-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        assert_eq!(super::jira_of(&app, None), None, "off by default");
        assert_eq!(super::jira_of(&app, Some("ops ".into())).as_deref(), Some("OPS"));
        app.save_settings(crate::app::Settings { jira_project: "PROJ".into(), jira_for_jobs: true, ..Default::default() });
        assert_eq!(super::jira_of(&app, None).as_deref(), Some("PROJ"));
        assert_eq!(super::jira_of(&app, Some(String::new())), None, "a job can turn it off");
        let mut j = super::Job {
            id: "j".into(), crew: "c".into(), title: "Fix login".into(), prompt: "Fix the login page".into(), column: super::Column::Backlog,
            failed: false, worker: None, result: String::new(), feedback: vec![], notes: vec![], created_at: chrono::Utc::now(),
            started_at: None, finished_at: None, account: None, pinned: false, error_seen: true, jira: None, worktree: None, tree: None, cwd: None, model: None, effort: None, run: None, budget: None, paused: None,
        };
        assert_eq!(super::work_prompt(&j), "Fix the login page");
        j.jira = Some("PROJ".into());
        let p = super::work_prompt(&j);
        assert!(p.starts_with("Fix the login page\n\n[Jira]") && p.contains("Jira project PROJ") && p.contains("create"), "{p}");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
