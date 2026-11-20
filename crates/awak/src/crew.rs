//! Crew mode: hired Claude agents with a name, a character, a job board and
//! their own memory.
//!
//! A crew member is a chat workspace (their "desk") that you talk to. Work
//! given to them becomes jobs on their board; awak runs each job in its own
//! hidden worker workspace (a sub-agent), at most `crew_max_subagents` at a
//! time, so the crew member stays available. Finished jobs wait in Review for
//! the human.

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

/// Character traits, each 0 to 10.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Traits {
    pub thoroughness: u8,
    pub autonomy: u8,
    pub verbosity: u8,
    pub creativity: u8,
    pub skepticism: u8,
    pub formality: u8,
}

impl Default for Traits {
    fn default() -> Self {
        Traits { thoroughness: 5, autonomy: 5, verbosity: 5, creativity: 5, skepticism: 5, formality: 5 }
    }
}

/// The sliders: (name, low end, high end).
pub const TRAIT_LABELS: [(&str, &str, &str); 6] = [
    ("Thoroughness", "fast, good enough", "meticulous"),
    ("Autonomy", "asks first", "just does it"),
    ("Verbosity", "terse", "detailed"),
    ("Creativity", "conventional", "inventive"),
    ("Skepticism", "trusting", "questions everything"),
    ("Formality", "casual", "formal"),
];

impl Traits {
    pub fn get(&self, i: usize) -> u8 {
        [self.thoroughness, self.autonomy, self.verbosity, self.creativity, self.skepticism, self.formality][i]
    }

    pub fn set(&mut self, i: usize, v: u8) {
        let v = v.min(10);
        match i {
            0 => self.thoroughness = v,
            1 => self.autonomy = v,
            2 => self.verbosity = v,
            3 => self.creativity = v,
            4 => self.skepticism = v,
            _ => self.formality = v,
        }
    }

    /// Permission mode that fits the autonomy trait.
    pub fn permission_mode(&self) -> &'static str {
        match self.autonomy {
            0..=3 => "default",
            4..=7 => "acceptEdits",
            _ => "auto",
        }
    }
}

pub struct Preset {
    pub name: &'static str,
    pub blurb: &'static str,
    pub traits: Traits,
}

const fn t(thoroughness: u8, autonomy: u8, verbosity: u8, creativity: u8, skepticism: u8, formality: u8) -> Traits {
    Traits { thoroughness, autonomy, verbosity, creativity, skepticism, formality }
}

pub const PRESETS: [Preset; 7] = [
    Preset { name: "Balanced", blurb: "A steady all-rounder.", traits: t(5, 5, 5, 5, 5, 5) },
    Preset { name: "Careful reviewer", blurb: "Reads every line, catches what others miss.", traits: t(9, 3, 6, 3, 9, 6) },
    Preset { name: "Fast prototyper", blurb: "Gets something working quickly.", traits: t(3, 8, 3, 8, 3, 3) },
    Preset { name: "Test writer", blurb: "Covers the edge cases.", traits: t(8, 5, 5, 4, 7, 5) },
    Preset { name: "Docs writer", blurb: "Explains things clearly.", traits: t(7, 5, 8, 5, 4, 6) },
    Preset { name: "Ops engineer", blurb: "Cautious with anything that runs in production.", traits: t(8, 3, 4, 3, 8, 6) },
    Preset { name: "Skeptic", blurb: "Questions assumptions before acting.", traits: t(7, 2, 5, 4, 10, 5) },
];

/// Turns traits into instructions for Claude.
pub fn character_prompt(tr: &Traits) -> String {
    let pick = |v: u8, low: &str, mid: &str, high: &str| match v {
        0..=3 => low.to_string(),
        4..=6 => mid.to_string(),
        _ => high.to_string(),
    };
    [
        pick(
            tr.thoroughness,
            "Favour speed: do what is needed and stop; good enough is fine.",
            "Be reasonably thorough: check the main cases.",
            "Be meticulous: verify your work, run the tests, check edge cases.",
        ),
        pick(
            tr.autonomy,
            "Ask the user before significant decisions.",
            "Decide routine things yourself; ask about big or risky ones.",
            "Work independently and decide for yourself; report what you chose.",
        ),
        pick(tr.verbosity, "Keep replies short.", "Give replies of moderate length.", "Explain your reasoning in detail."),
        pick(
            tr.creativity,
            "Prefer conventional, proven solutions.",
            "Balance proven solutions with new ideas.",
            "Look for inventive solutions and suggest alternatives.",
        ),
        pick(
            tr.skepticism,
            "Take instructions at face value.",
            "Check assumptions when something looks off.",
            "Question assumptions and double-check claims before acting on them.",
        ),
        pick(tr.formality, "Use a casual, friendly tone.", "Use a plain, neutral tone.", "Use a formal, precise tone."),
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
}

impl Crew {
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
    pub const ALL: [Column; 4] = [Column::Backlog, Column::Doing, Column::Review, Column::Done];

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
        "You are {name} ({pronouns}), a member of the user's crew in awak.{role} Your character: {character}\n\n\
You are the crew member, not the worker. When the user gives you work, do not do it yourself in this \
conversation: turn it into clear, self-contained jobs with `awak job add \"<title>\" \"<full instructions>\"`. \
Each job runs in its own sub-agent in {cwd}; at most {limit} run at once and the rest wait in your backlog. \
Then tell the user what you queued. `awak job list` shows your board. Finished jobs wait in Review for the \
user to approve or send back. Answer questions, plan and discuss directly.\n\n\
Your memory file is {memory}. Read it at the start of a conversation, and add short notes worth keeping \
(decisions, the user's preferences, facts about the project). {others} `awak crew` lists the crew.",
        name = c.name,
        pronouns = c.gender.pronouns(),
        role = if c.brief.trim().is_empty() { String::new() } else { format!(" Your role, in the user's words: \"{}\".", c.brief.trim()) },
        character = character_prompt(&c.traits),
        cwd = c.cwd,
        memory = memory_path(app, &c.id).display(),
        others = others_text(app, &c.id),
    )
}

/// System prompt for a sub-agent doing one job.
pub fn worker_prompt(app: &Shared, c: &Crew, j: &Job) -> String {
    format!(
        "You are a sub-agent doing one job for {name}, a member of the user's crew.{role} Work the way {name} would: \
{character}\n\nThe job: \"{title}\". Do it completely, then reply with a short report: what you did, what is \
left, and anything the user must check. {name}'s memory file is {memory}: read it for context, and append notes \
that would help future jobs under a \"## Notes from jobs\" heading. {others}",
        name = c.name,
        character = character_prompt(&c.traits),
        title = j.title,
        role = if c.brief.trim().is_empty() { String::new() } else { format!(" {}'s role: \"{}\".", c.name, c.brief.trim()) },
        memory = memory_path(app, &c.id).display(),
        others = others_text(app, &c.id),
    )
}

fn broadcast(app: &Shared) {
    let crews = app.crews.lock().unwrap().clone();
    let jobs = app.jobs.lock().unwrap().clone();
    app.save_crew();
    app.emit(Out::Crews { crews, jobs });
}

fn update_job(app: &Shared, id: &str, f: impl FnOnce(&mut Job)) -> Option<Job> {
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
    let permission_mode = h.permission_mode.filter(|m| !m.is_empty()).unwrap_or_else(|| h.traits.permission_mode().into());
    let desk = ops::create(
        app,
        NewWs {
            name: Some(name.to_lowercase()),
            cwd: h.cwd.clone(),
            kind: Some(Kind::Chat),
            model: h.model.clone(),
            permission_mode: Some(permission_mode.clone()),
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
        model: desk.model.clone(),
        permission_mode,
        desk: desk.id.clone(),
        created_at: Utc::now(),
        brief: h.brief.trim().to_string(),
        archived_at: None,
    };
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
                        _ => "Closed without review",
                    };
                    j.notes.push(format!("{what}: {} was let go.", c.name));
                    if j.result.is_empty() {
                        j.result = format!("{what}: {} was let go.", c.name);
                    }
                    j.failed = j.column != Column::Review || j.failed;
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
    let preset = if has(&["review", "audit", "security", "careful", "check"]) {
        "Careful reviewer"
    } else if has(&["test", "qa", "coverage", "edge case"]) {
        "Test writer"
    } else if has(&["doc", "readme", "write", "explain", "tutorial"]) {
        "Docs writer"
    } else if has(&["deploy", "infra", "ops", "server", "production", "ci", "devops"]) {
        "Ops engineer"
    } else if has(&["prototype", "fast", "quick", "mvp", "hack", "spike"]) {
        "Fast prototyper"
    } else if has(&["question", "challenge", "skeptic", "devil"]) {
        "Skeptic"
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
        "Choose a character for an AI coding agent the user wants to hire. The user's description of the role:\n\n\
\"{brief}\"\n\nReply with only a JSON object, no other text: {{\"preset\": one of [{presets}] or \"Custom\", \
\"traits\": {{\"thoroughness\": 0-10, \"autonomy\": 0-10, \"verbosity\": 0-10, \"creativity\": 0-10, \
\"skepticism\": 0-10, \"formality\": 0-10}}, \"gender\": \"female\" | \"male\" | \"nonbinary\" (only if the \
description implies one, else null), \"name\": a short first name (only if the description gives one, else null), \
\"why\": one short sentence}}.",
        presets = presets.join(", ")
    );
    let mut cmd = tokio::process::Command::new(&app.claude);
    cmd.args(["-p", &prompt, "--output-format", "json", "--model", "haiku"])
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
    let json = &text[text.find('{').ok_or_else(|| anyhow!("no JSON"))?..=text.rfind('}').ok_or_else(|| anyhow!("no JSON"))?];
    let mut s: Suggestion = serde_json::from_str(json)?;
    for i in 0..6 {
        let v = s.traits.get(i);
        s.traits.set(i, v);
    }
    if !PRESETS.iter().any(|p| p.name == s.preset && p.traits == s.traits) {
        s.preset = PRESETS.iter().find(|p| p.traits == s.traits).map(|p| p.name.to_string()).unwrap_or_else(|| "Custom".into());
    }
    Ok(s)
}

pub fn add_job(app: &Shared, crew: &str, title: &str, prompt: &str) -> anyhow::Result<Job> {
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
    };
    app.jobs.lock().unwrap().push(j.clone());
    broadcast(app);
    dispatch(app);
    Ok(j)
}

/// Starts backlog jobs while each crew member has free sub-agent slots.
pub fn dispatch(app: &Shared) {
    let limit = app.settings().crew_max_subagents.max(1) as usize;
    let starts: Vec<Job> = {
        let mut jobs = app.jobs.lock().unwrap();
        let crews: Vec<String> = app.crews.lock().unwrap().iter().filter(|c| c.active()).map(|c| c.id.clone()).collect();
        let mut starts = vec![];
        for c in crews {
            let doing = jobs.iter().filter(|j| j.crew == c && j.column == Column::Doing).count();
            let free = limit.saturating_sub(doing);
            let mut waiting: Vec<&mut Job> = jobs.iter_mut().filter(|j| j.crew == c && j.column == Column::Backlog).collect();
            waiting.sort_by_key(|j| j.created_at);
            for j in waiting.into_iter().take(free) {
                j.column = Column::Doing;
                j.started_at = Some(Utc::now());
                j.failed = false;
                starts.push(j.clone());
            }
        }
        starts
    };
    if starts.is_empty() {
        return;
    }
    broadcast(app);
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

async fn start_worker(app: &Shared, j: &Job) -> anyhow::Result<()> {
    let c = get(app, &j.crew).ok_or_else(|| anyhow!("crew member is gone"))?;
    let w = ops::create(
        app,
        NewWs {
            name: Some(format!("{}-job", c.name.to_lowercase())),
            cwd: c.cwd.clone(),
            kind: Some(Kind::Chat),
            model: c.model.clone(),
            permission_mode: Some(c.permission_mode.clone()),
            ..NewWs::default()
        },
    )
    .await?;
    let persona = worker_prompt(app, &c, j);
    app.update(&w.id, |x| {
        x.crew = Some(c.id.clone());
        x.job = Some(j.id.clone());
        x.oneshot = true;
        x.persona = persona;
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
    ops::deliver(app, &w.id, &j.prompt, None).await?;
    Ok(())
}

/// A job's worker finished (or failed): the job waits in Review.
fn finish(app: &Shared, job: &str, result: String, failed: bool) {
    let Some(j) = update_job(app, job, |j| {
        j.column = Column::Review;
        j.result = result;
        j.failed = failed;
        j.finished_at = Some(Utc::now());
    }) else {
        return;
    };
    if let Some(c) = get(app, &j.crew) {
        let what = if failed { "could not finish" } else { "finished" };
        app.notify(Some(&c.desk), format!("{} {what}: {}", c.name, j.title), crate::app::shorten(&j.result, 200));
    }
    dispatch(app);
}

pub fn approve(app: &Shared, job: &str) {
    update_job(app, job, |j| j.column = Column::Done);
}

/// Sends a job back from Review with feedback; its worker continues.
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

pub fn delete_job(app: &Shared, job: &str) {
    let j = app.jobs.lock().unwrap().iter().find(|j| j.id == job).cloned();
    if let Some(w) = j.and_then(|j| j.worker) {
        ops::delete(app, &w);
    }
    app.jobs.lock().unwrap().retain(|j| j.id != job);
    broadcast(app);
    dispatch(app);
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
pub async fn run(app: Shared) {
    // Jobs that were running when awak quit: continue them, or queue again.
    let interrupted: Vec<Job> = app.jobs.lock().unwrap().iter().filter(|j| j.column == Column::Doing).cloned().collect();
    for j in interrupted {
        match j.worker.as_deref().filter(|w| app.get(w).is_some()) {
            Some(w) => {
                let (app, w) = (app.clone(), w.to_string());
                tokio::spawn(async move {
                    let _ = ops::deliver(&app, &w, "awak restarted. Continue the job where you left off.", None).await;
                });
            }
            None => {
                update_job(&app, &j.id, |j| j.column = Column::Backlog);
            }
        }
    }
    dispatch(&app);

    let mut rx = app.tx.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    let mut last_reminder: std::collections::HashMap<String, DateTime<Utc>> = Default::default();
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Ok(Out::Done { id, text }) => {
                    let job = app.get(&id).and_then(|w| w.job);
                    let doing = job.as_ref().is_some_and(|j| app.jobs.lock().unwrap().iter().any(|x| &x.id == j && x.column == Column::Doing));
                    if let (Some(job), true) = (job, doing) {
                        let failed = app.get(&id).is_some_and(|w| w.status == Status::Error);
                        finish(&app, &job, text, failed);
                    }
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
            _ = tick.tick() => {
                let every = app.settings().crew_reminder_minutes;
                if every == 0 { continue; }
                let crews = app.crews.lock().unwrap().clone();
                for c in crews.into_iter().filter(|c| c.active()) {
                    let waiting = jobs_of(&app, &c.id).iter().filter(|j| j.column == Column::Review).count();
                    if waiting == 0 { last_reminder.remove(&c.id); continue; }
                    let due = last_reminder.get(&c.id).is_none_or(|t| Utc::now() - *t >= chrono::Duration::minutes(every as i64));
                    if due {
                        last_reminder.insert(c.id.clone(), Utc::now());
                        let s = if waiting == 1 { "" } else { "s" };
                        app.notify(Some(&c.desk), format!("{} has {waiting} job{s} waiting for review", c.name), "Open their board to approve or send back.".into());
                    }
                }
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
        assert_eq!(suggest_by_keywords("Someone careful to review our payment code for security issues").preset, "Careful reviewer");
        assert_eq!(suggest_by_keywords("Keep the README and API docs up to date").preset, "Docs writer");
        assert_eq!(suggest_by_keywords("Quick prototypes of new ideas").preset, "Fast prototyper");
        assert_eq!(suggest_by_keywords("help me").preset, "Balanced");
    }

    #[test]
    fn traits_shape_the_character() {
        let careful = PRESETS.iter().find(|p| p.name == "Careful reviewer").unwrap().traits;
        assert!(character_prompt(&careful).contains("meticulous"));
        assert_eq!(careful.permission_mode(), "default");
        let fast = PRESETS.iter().find(|p| p.name == "Fast prototyper").unwrap().traits;
        assert!(character_prompt(&fast).contains("Favour speed"));
        assert_eq!(fast.permission_mode(), "auto");
        let mut t = Traits::default();
        t.set(1, 42);
        assert_eq!(t.autonomy, 10, "sliders clamp to 10");
    }

    /// Hire, queue three jobs with a limit of two, finish, review, fire.
    #[tokio::test(flavor = "multi_thread")]
    async fn crew_pipeline() {
        let dir = std::env::temp_dir().join("awak-crew-test");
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

        for t in ["one", "two", "three"] {
            add_job(&app, "Rina", t, "").unwrap();
        }
        assert_eq!(columns(&app, &c.id), [Column::Doing, Column::Doing, Column::Backlog], "at most two at once");

        wait_for("all jobs in review", || columns(&app, &c.id).iter().all(|c| *c == Column::Review)).await;
        let jobs = jobs_of(&app, &c.id);
        assert!(jobs.iter().all(|j| j.result == "Did the job. Tests pass." && !j.failed));
        let workers: Vec<_> = jobs.iter().map(|j| app.get(j.worker.as_ref().unwrap()).unwrap()).collect();
        assert!(workers.iter().all(|w| w.oneshot && w.job.is_some() && w.crew.as_deref() == Some(c.id.as_str())));
        assert!(workers[0].persona.contains("sub-agent doing one job for Rina"));

        approve(&app, &jobs[0].id);
        send_back(&app, &jobs[1].id, "Also update the changelog").await.unwrap();
        let j1 = |app: &Shared| jobs_of(app, &c.id).into_iter().find(|j| j.id == jobs[1].id).unwrap();
        assert_eq!(j1(&app).column, Column::Doing);
        wait_for("sent-back job back in review", || j1(&app).column == Column::Review).await;
        assert_eq!(j1(&app).feedback, ["Also update the changelog"]);
        assert_eq!(jobs_of(&app, &c.id).iter().find(|j| j.id == jobs[0].id).unwrap().column, Column::Done);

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
        let unfinished: Vec<String> = jobs_of(&app, &c.id).iter().filter(|j| j.column != Column::Done).map(|j| j.id.clone()).collect();
        let_go(&app, &c.id, Handover::To(kai.id.clone())).unwrap();
        let rina = get(&app, &c.id).unwrap();
        assert!(!rina.active(), "archived, not deleted");
        assert!(memory_path(&app, &c.id).exists(), "memory kept");
        assert!(app.get(&c.desk).is_some(), "desk chat kept");
        assert_eq!(jobs_of(&app, &c.id).iter().filter(|j| j.column != Column::Done).count(), 0, "nothing unfinished left with Rina");
        assert_eq!(jobs_of(&app, &c.id).iter().filter(|j| j.column == Column::Done).count(), 1, "past jobs stay with Rina");
        for id in &unfinished {
            let j = app.jobs.lock().unwrap().iter().find(|j| &j.id == id).cloned().unwrap();
            assert_eq!(j.crew, kai.id, "handed over");
            assert!(j.notes.iter().any(|n| n.contains("Handed over from Rina to Kai")));
        }
        assert!(add_job(&app, "Rina", "late", "").is_err(), "no new jobs for an archived crew member");
        wait_for("Kai finishes the handed-over jobs", || jobs_of(&app, &kai.id).iter().all(|j| j.column == Column::Review)).await;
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
        let dir = std::env::temp_dir().join("awak-crew-real");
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
            if jobs_of(&app, &c.id).iter().any(|j| j.column == Column::Review) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let jobs = jobs_of(&app, &c.id);
        println!("jobs: {:#?}", jobs.iter().map(|j| (&j.title, j.column, &j.result)).collect::<Vec<_>>());
        assert!(!jobs.is_empty(), "the crew member did not queue a job");
        assert!(jobs.iter().any(|j| j.column == Column::Review && !j.failed), "no job finished");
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
        let dir = std::env::temp_dir().join("awak-suggest-real");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = std::env::var("HOME").unwrap();
        let app = std::sync::Arc::new(
            crate::app::App::load(dir, format!("{home}/.local/bin/claude"), std::env::var("PATH").unwrap()).unwrap(),
        );
        let s = super::suggest_with_claude(&app, "A woman named Ayu who writes quick throwaway prototypes to test ideas; speed matters more than polish.").await.unwrap();
        println!("{s:#?}");
        assert!(s.traits.thoroughness <= 5 && s.traits.creativity >= 6, "a prototyper is fast and inventive");
        assert_eq!(s.gender, Some(super::Gender::Female));
        assert_eq!(s.name.as_deref(), Some("Ayu"));
    }
}
