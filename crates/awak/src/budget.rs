//! Budgets and forecasts. A budget caps what work may use: a job, a crew
//! member's day (their chat and jobs), or all of awak's day. Budgets are
//! kept in dollars at API prices (cost.rs), the one unit that weighs tokens
//! fairly: a token read from the cache costs a tenth of new input, output
//! five times it, so a count of raw tokens says little about what a job
//! used. They can be entered either way: "$5", or "2M" tokens, converted at
//! the rate recent work cost (rate()).
//!
//! Reached, the work pauses instead of going over: the turn under way may
//! finish, unless it runs FAR_OVER the budget, when it is interrupted at its
//! next step (a job's turn is often the whole job). A paused chat starts no
//! new turn on its own: messages from agents and awak wait with the pause
//! until the user raises the budget, lets it go on once, or stops it. The
//! user's own message is a "go on once". Day budgets reset at local
//! midnight, and what they paused goes on then (a setting).
//!
//! Forecasts: when each plan window of each account runs out at the pace
//! of recent use (samples of its percentage, kept as the agent reports
//! them), and the same for the day budget (from the turns' spend).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Out, Shared, Workspace};

/// A turn under way is let finish up to this share of its budget; past it,
/// it is interrupted at its next step.
pub const FAR_OVER: f64 = 1.1;

/// Dollars per token when there is too little recent work to tell: a
/// Claude Code turn is mostly input read from the cache, some new input
/// and a little output (about $0.70 a million on its usual model).
pub const DEFAULT_RATE: f64 = 0.70 / 1_000_000.0;

/// Why work paused, on its chat (and on its job).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Pause {
    /// "job:<id>", "crew:<id>" (a crew member's day) or "day" (awak's day).
    pub scope: String,
    /// The budget, for people: "this job's budget", "Rina's budget for today".
    pub what: String,
    pub limit: f64,
    pub used: f64,
    /// The local day it paused on: a day budget's pause ends after it.
    pub day: String,
    /// Interrupted mid-turn (it ran far over), not let finish.
    #[serde(default)]
    pub cut: bool,
    /// Messages for it from agents and awak, waiting until it goes on:
    /// (text, from).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held: Vec<(String, Option<String>)>,
}

impl Pause {
    /// "Paused: this job's budget of $2.00 reached (used $2.13)".
    pub fn text(&self) -> String {
        format!("Paused: {} of {} reached (used {})", self.what, usd(self.limit), usd(self.used))
    }

    /// A day budget: it ends at midnight.
    pub fn daily(&self) -> bool {
        self.scope == "day" || self.scope.starts_with("crew:")
    }

    /// What "Raise by" adds: half the budget, at least $0.50, rounded.
    pub fn step(&self) -> f64 {
        nice((self.limit * 0.5).max(0.5))
    }
}

/// What the buttons on a paused chat or job do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// Raise the budget that paused it by this many dollars (a day budget:
    /// for today only), and go on.
    Raise(f64),
    /// Go on for one turn, over the budget; it pauses again after it.
    Once,
    /// Stop: what waited is dropped; a job is done, unfinished.
    Stop,
}

/// What awak keeps in memory for budgets and forecasts.
#[derive(Default)]
pub struct State {
    /// Plan usage samples per account, for forecasts (kept in usage_samples.json).
    samples: Mutex<HashMap<String, Vec<Sample>>>,
    /// Spend per turn (when, dollars), for the day budget's forecast.
    spend: Mutex<Vec<(i64, f64)>>,
    /// The turn under way per chat: each step's spend, by message id.
    live: Mutex<HashMap<String, HashMap<String, f64>>>,
    /// Chats let go on for one turn over their budget.
    once: Mutex<HashSet<String>>,
    /// Forecast warnings already given (account and window reset).
    warned: Mutex<HashSet<String>>,
}

/// How full an account's windows were at a time, as reported.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long: Option<f64>,
    /// When each window resets, as reported with it: a reading of another
    /// window (or another account's) is not this one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_reset: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_reset: Option<i64>,
}

/// The local day as usage.db keeps it ("2026-12-15").
pub fn day_of(t: DateTime<Local>) -> String {
    t.format("%Y-%m-%d").to_string()
}

/// "$0.42", "$12.50", "$120".
pub fn usd(x: f64) -> String {
    // An empty sum is -0.0: not "$-0.00".
    let x = x + 0.0;
    if x >= 100.0 { format!("${x:.0}") } else { format!("${x:.2}") }
}

/// Two significant digits: 1.234 → 1.2, 0.5 → 0.5, 37 → 37.
fn nice(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let e = x.log10().floor() as i32 - 1;
    if e < 0 {
        let q = 10f64.powi(-e);
        (x * q).round() / q
    } else {
        let p = 10f64.powi(e);
        (x / p).round() * p
    }
}

/// Dollars per token at the pace of the last week's turns (all chats), or
/// DEFAULT_RATE with too little to go on.
pub fn rate(app: &Shared) -> f64 {
    let to = crate::usage_db::today();
    let from = day_of(Local::now() - chrono::Duration::days(7));
    let (mut tokens, mut dollars) = (0u64, 0f64);
    for r in crate::usage_db::sums(app, &from, &to).into_iter().filter(|r| r.kind == "turn") {
        tokens += r.add.tokens;
        dollars += r.add.usd;
    }
    if tokens < 100_000 || dollars <= 0.0 { DEFAULT_RATE } else { dollars / tokens as f64 }
}

/// A budget as typed: "$5", "5 usd", "0.5$" are dollars; "2M", "500k",
/// "250000", "500k tokens" are tokens, converted at `rate` (dollars per
/// token). Empty or "0": no budget (None).
pub fn parse(text: &str, rate: f64) -> Result<Option<f64>, String> {
    let t = text.trim().to_lowercase().replace([',', '_'], "");
    if t.is_empty() || t == "0" || t == "none" || t == "$0" {
        return Ok(None);
    }
    let bad = || format!("{text:?} is not a budget: say $5 for dollars, or 500k / 2M for tokens");
    let dollars = t.starts_with('$') || t.ends_with('$') || t.ends_with("usd") || t.ends_with("dollars");
    if dollars {
        let n = t.trim_matches('$').trim_end_matches("dollars").trim_end_matches("usd").trim().trim_matches('$');
        let v: f64 = n.parse().map_err(|_| bad())?;
        return if v > 0.0 && v.is_finite() { Ok(Some(v)) } else { Err(bad()) };
    }
    let n = t.trim_end_matches("tokens").trim_end_matches("token").trim();
    let (num, mul) = match n.chars().last() {
        Some('k') => (&n[..n.len() - 1], 1e3),
        Some('m') => (&n[..n.len() - 1], 1e6),
        _ => (n, 1.0),
    };
    let tokens = num.trim().parse::<f64>().map_err(|_| bad())? * mul;
    if !(tokens.is_finite() && tokens >= 1000.0) {
        return Err(format!("{text:?} is too small: say $5 for dollars, or 500k / 2M for tokens"));
    }
    Ok(Some(tokens * rate))
}

/// "$5.00 (≈ 7.1M tokens)": a budget, and about how many tokens at `rate`.
pub fn show(dollars: f64, rate: f64) -> String {
    if rate <= 0.0 {
        return usd(dollars);
    }
    format!("{} (≈ {} tokens)", usd(dollars), crate::savings::k_tokens((dollars / rate) as u64))
}

/// A budget in an input box: dollars, as parse() reads them back.
pub fn input(dollars: Option<f64>) -> String {
    match dollars {
        Some(d) if d > 0.0 => format!("${}", (d * 100.0).round() / 100.0),
        _ => String::new(),
    }
}

// --- What is used ---

/// Today's extra room from "Raise by" on a day budget ("all" or "crew:<id>"),
/// kept in budget.json until the day ends.
#[derive(Serialize, Deserialize, Default)]
struct Raised {
    day: String,
    extra: HashMap<String, f64>,
}

fn raised(app: &Shared, day: &str) -> HashMap<String, f64> {
    let r: Raised = std::fs::read_to_string(app.data.join("budget.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if r.day == day { r.extra } else { HashMap::new() }
}

fn raise_today(app: &Shared, day: &str, key: &str, by: f64) {
    let mut extra = raised(app, day);
    *extra.entry(key.to_string()).or_default() += by;
    let r = Raised { day: day.to_string(), extra };
    if let Ok(s) = serde_json::to_string(&r) {
        let _ = std::fs::write(app.data.join("budget.json"), s);
    }
}

/// The turn under way in a chat: its spend so far (before the turn's end
/// counts it for real).
fn live_of(app: &Shared, id: &str) -> f64 {
    app.budget.live.lock().unwrap().get(id).map(|m| m.values().sum()).unwrap_or(0.0)
}

/// A job's spend: its chats' (the worker, and one it was handed over in),
/// with the turn under way.
pub fn job_used(app: &Shared, job: &str) -> f64 {
    app.list().iter().filter(|w| w.job.as_deref() == Some(job)).map(|w| w.api_usd + live_of(app, &w.id)).sum()
}

/// A day's spend, all of awak's, and per crew member (their chat and jobs),
/// from the day's counts (usage.db), with the turns under way when it is today.
pub fn day_used(app: &Shared, day: &str) -> (f64, HashMap<String, f64>) {
    let list = app.list();
    let crew_of: HashMap<&str, &str> = list.iter().filter_map(|w| Some((w.id.as_str(), w.crew.as_deref()?))).collect();
    let (mut all, mut crew) = (0f64, HashMap::<String, f64>::new());
    for r in crate::usage_db::sums(app, day, day).into_iter().filter(|r| r.kind == "turn") {
        all += r.add.usd;
        if let Some(c) = crew_of.get(r.workspace.as_str()) {
            *crew.entry(c.to_string()).or_default() += r.add.usd;
        }
    }
    if day == crate::usage_db::today() {
        for (id, m) in app.budget.live.lock().unwrap().iter() {
            let x: f64 = m.values().sum();
            all += x;
            if let Some(c) = crew_of.get(id.as_str()) {
                *crew.entry(c.to_string()).or_default() += x;
            }
        }
    }
    (all, crew)
}

/// A job's budget: its own, else its crew member's per-job budget.
pub fn job_budget(app: &Shared, j: &crate::crew::Job) -> Option<f64> {
    j.budget.or_else(|| crate::crew::get(app, &j.crew).and_then(|c| c.job_budget)).filter(|b| *b > 0.0)
}

/// awak's budget for a day, raises included (None: none).
pub fn day_limit(app: &Shared, day: &str) -> Option<f64> {
    let base = app.settings().day_budget;
    (base > 0.0).then(|| base + raised(app, day).get("all").copied().unwrap_or(0.0))
}

/// A crew member's budget for a day, raises included.
pub fn crew_day_limit(app: &Shared, c: &crate::crew::Crew, day: &str) -> Option<f64> {
    c.day_budget.filter(|b| *b > 0.0).map(|b| b + raised(app, day).get(&format!("crew:{}", c.id)).copied().unwrap_or(0.0))
}

/// The first budget work on chat `w` (and its job) has used up to `share`
/// of on `day`: its job's, its crew member's day, awak's day. None: room.
pub fn reached_on(app: &Shared, w: &Workspace, day: &str, share: f64) -> Option<Pause> {
    let pause = |scope: String, what: String, limit: f64, used: f64| Pause { scope, what, limit, used, day: day.to_string(), ..Pause::default() };
    if let Some(j) = w.job.as_deref().and_then(|j| app.jobs.lock().unwrap().iter().find(|x| x.id == j).cloned())
        && let Some(limit) = job_budget(app, &j)
    {
        let used = job_used(app, &j.id);
        if used >= limit * share {
            return Some(pause(format!("job:{}", j.id), "this job's budget".into(), limit, used));
        }
    }
    let (all, crews) = day_used(app, day);
    if let Some(c) = w.crew.as_deref().and_then(|c| crate::crew::get(app, c))
        && let Some(limit) = crew_day_limit(app, &c, day)
    {
        let used = crews.get(&c.id).copied().unwrap_or(0.0);
        if used >= limit * share {
            return Some(pause(format!("crew:{}", c.id), format!("{}'s budget for today", c.name), limit, used));
        }
    }
    if let Some(limit) = day_limit(app, day)
        && all >= limit * share
    {
        return Some(pause("day".into(), "awak's budget for today".into(), limit, all));
    }
    None
}

pub fn reached(app: &Shared, w: &Workspace) -> Option<Pause> {
    reached_on(app, w, &crate::usage_db::today(), 1.0)
}

/// A job that may not start: its own budget used up (it was sent back, or
/// raised less than it used), its crew member's day, or awak's day.
pub fn job_blocked(app: &Shared, j: &crate::crew::Job, crew: &crate::crew::Crew, day: &str) -> Option<Pause> {
    let pause = |scope: String, what: String, limit: f64, used: f64| Pause { scope, what, limit, used, day: day.to_string(), ..Pause::default() };
    if let Some(limit) = j.budget.or(crew.job_budget).filter(|b| *b > 0.0) {
        let used = job_used(app, &j.id);
        if used >= limit {
            return Some(pause(format!("job:{}", j.id), "this job's budget".into(), limit, used));
        }
    }
    let (all, crews) = day_used(app, day);
    if let Some(limit) = crew_day_limit(app, crew, day) {
        let used = crews.get(&crew.id).copied().unwrap_or(0.0);
        if used >= limit {
            return Some(pause(format!("crew:{}", crew.id), format!("{}'s budget for today", crew.name), limit, used));
        }
    }
    match day_limit(app, day) {
        Some(limit) if all >= limit => Some(pause("day".into(), "awak's budget for today".into(), limit, all)),
        _ => None,
    }
}

// --- Pausing and going on ---

/// Pauses a chat at its budget (once: a pause already there stays), with
/// a note in it and one notification.
pub fn pause(app: &Shared, id: &str, p: Pause) {
    let Some(w) = app.get(id) else { return };
    if w.budget_pause.is_some() {
        return;
    }
    let text = p.text();
    app.update(id, |x| x.budget_pause = Some(p.clone()));
    app.record(id, json!({"type": "awak_note", "text": format!("{text}. It starts nothing new until you raise the budget, let it go on once, or stop it.")}));
    let title = match crate::crew::of_workspace(app, id) {
        Some(c) if w.job.is_some() => format!("{} paused a job at its budget", c.name),
        _ => format!("{} paused at its budget", w.name),
    };
    app.notify(Some(id), title, text);
}

/// Each step of a turn (an assistant message with its usage): counted as
/// the turn goes, and a turn far over its budget is interrupted here.
pub fn on_step(app: &Shared, id: &str, v: &Value) {
    let u = &v["message"]["usage"];
    let Some(msg) = v["message"]["id"].as_str().filter(|_| u.is_object()) else { return };
    let Some(w) = app.get(id) else { return };
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cost = crate::cost::turn_usd(&w.last_model, n("input_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"), n("output_tokens"));
    // The same message comes once per content block, its usage repeated.
    app.budget.live.lock().unwrap().entry(id.to_string()).or_default().insert(msg.to_string(), cost);
    if w.budget_pause.as_ref().is_some_and(|p| p.cut) || app.budget.once.lock().unwrap().contains(id) {
        return;
    }
    if let Some(mut p) = reached_on(app, &w, &crate::usage_db::today(), FAR_OVER) {
        p.cut = true;
        if w.budget_pause.is_some() {
            app.update(id, |x| x.budget_pause = Some(Pause { held: x.budget_pause.take().map(|q| q.held).unwrap_or_default(), ..p.clone() }));
        } else {
            pause(app, id, p);
        }
        app.record(id, json!({"type": "awak_note", "text": "Far over its budget: stopped at this step."}));
        crate::chat::interrupt(app, id);
    }
}

/// A turn ended (its tokens counted): the turn's estimate goes, the spend
/// is noted for the day's forecast, and a budget reached pauses the chat.
pub fn after_turn(app: &Shared, id: &str, spent: f64) {
    app.budget.live.lock().unwrap().remove(id);
    if spent > 0.0 {
        let now = Utc::now().timestamp();
        let mut s = app.budget.spend.lock().unwrap();
        s.push((now, spent));
        s.retain(|(t, _)| *t > now - 2 * 86_400);
    }
    // Let go on once: that turn is over (and the messages queued behind
    // it, let go with it); it pauses again if still over.
    if !crate::chat::has_queued(app, id) {
        app.budget.once.lock().unwrap().remove(id);
    } else {
        return;
    }
    if let Some(w) = app.get(id)
        && w.budget_pause.is_none()
        && let Some(p) = reached(app, &w)
    {
        pause(app, id, p);
    }
    emit_forecasts(app);
}

/// A message for chat `w` (ops::deliver): Some when it may go to its
/// agent now (with what waited at the pause, to send after it), None when
/// it waits with the pause. The user's own message (`from` None) always
/// goes: it lets the chat go on once.
pub fn gate(app: &Shared, w: &Workspace, text: &str, from: Option<&str>) -> Option<Vec<(String, Option<String>)>> {
    let over = w.budget_pause.is_some() || reached(app, w).is_some();
    if !over || app.budget.once.lock().unwrap().contains(&w.id) {
        return Some(vec![]);
    }
    if from.is_none() {
        app.budget.once.lock().unwrap().insert(w.id.clone());
        let held = w.budget_pause.as_ref().map(|p| p.held.clone()).unwrap_or_default();
        if w.budget_pause.is_some() {
            app.update(&w.id, |x| x.budget_pause = None);
        }
        return Some(held);
    }
    if w.budget_pause.is_none()
        && let Some(p) = reached(app, w)
    {
        pause(app, &w.id, p);
    }
    app.update(&w.id, |x| {
        if let Some(p) = &mut x.budget_pause {
            p.held.push((text.to_string(), from.map(str::to_string)));
        }
    });
    let who = from.map(|f| format!(" from {f}")).unwrap_or_default();
    app.record(&w.id, json!({"type": "awak_note", "text": format!("A message{who} waits: this chat is paused at its budget.")}));
    None
}

/// Raise, go on once, or stop a paused chat (a job's chat: its job).
pub async fn act(app: &Shared, id: &str, act: Act) -> anyhow::Result<()> {
    let w = app.get(id).ok_or_else(|| anyhow::anyhow!("no such chat"))?;
    if let Some(j) = w.job.clone().filter(|j| app.jobs.lock().unwrap().iter().any(|x| &x.id == j && x.paused.is_some())) {
        return act_job(app, &j, act).await;
    }
    let p = w.budget_pause.clone().ok_or_else(|| anyhow::anyhow!("{} is not paused at a budget", w.name))?;
    apply(app, &p, act)?;
    if act == Act::Stop {
        app.update(id, |x| x.budget_pause = None);
        let n = p.held.len();
        let dropped = if n > 0 { format!(" {n} waiting message{} dropped.", if n == 1 { "" } else { "s" }) } else { String::new() };
        app.record(id, json!({"type": "awak_note", "text": format!("Stopped at its budget.{dropped}")}));
        return Ok(());
    }
    go_on(app, id, &p).await;
    Ok(())
}

/// The same for a job paused at a budget (on the board, or before it started).
pub async fn act_job(app: &Shared, job: &str, act: Act) -> anyhow::Result<()> {
    let j = crate::crew::find_job(app, job).ok_or_else(|| anyhow::anyhow!("no such job"))?;
    let p = j.paused.clone().or_else(|| j.worker.as_deref().and_then(|w| app.get(w)).and_then(|w| w.budget_pause)).ok_or_else(|| anyhow::anyhow!("\"{}\" is not paused at a budget", j.title))?;
    apply(app, &p, act)?;
    let worker = j.worker.clone().filter(|w| app.get(w).is_some());
    if act == Act::Stop {
        if let Some(w) = &worker {
            app.update(w, |x| x.budget_pause = None);
        }
        crate::crew::stop_at_budget(app, &j.id, &p);
        return Ok(());
    }
    match worker {
        // Its chat goes on where it stopped; the job is in progress again.
        Some(w) => {
            crate::crew::resume_paused(app, &j.id);
            let wp = app.get(&w).and_then(|x| x.budget_pause).unwrap_or(p);
            go_on(app, &w, &wp).await;
        }
        // Not started yet: back in the queue.
        None => crate::crew::resume_paused(app, &j.id),
    }
    Ok(())
}

/// The budget side of an action: a raise is saved (a job's on the job, a
/// day's for today), a go-on-once noted.
fn apply(app: &Shared, p: &Pause, act: Act) -> anyhow::Result<()> {
    match act {
        Act::Raise(by) if by > 0.0 => {
            if let Some(j) = p.scope.strip_prefix("job:") {
                // From the budget it had (its own, or its crew member's per job).
                crate::crew::set_job_budget(app, j, Some(p.limit.max(p.used) + by))?;
            } else if let Some(c) = p.scope.strip_prefix("crew:") {
                raise_today(app, &crate::usage_db::today(), &format!("crew:{c}"), by);
            } else {
                raise_today(app, &crate::usage_db::today(), "all", by);
            }
        }
        Act::Raise(_) => anyhow::bail!("raise by more than $0"),
        Act::Once | Act::Stop => {}
    }
    Ok(())
}

/// A paused chat goes on: what waited is sent (or, after a cut turn, a word
/// to carry on). A go-on-once lets the next turn through.
async fn go_on(app: &Shared, id: &str, p: &Pause) {
    app.update(id, |x| x.budget_pause = None);
    if app.get(id).is_some_and(|w| reached(app, &w).is_some()) {
        app.budget.once.lock().unwrap().insert(id.to_string());
    }
    let mut held = p.held.clone();
    if held.is_empty() && p.cut {
        held.push(("The budget allows more now. Continue where you left off.".into(), Some("awak".into())));
    }
    app.record(id, json!({"type": "awak_note", "text": "Going on."}));
    // The first starts the turn; the rest wait for it, as messages do.
    for (text, from) in held {
        if let Err(e) = crate::ops::deliver(app, id, &text, from.as_deref()).await {
            tracing::warn!("{id}: not resumed after its budget: {e:#}");
        }
    }
}

/// Every minute (ops::idle_reaper): a new day ends the day budgets' pauses,
/// and the work they paused goes on (unless the setting says to wait).
pub async fn new_day(app: &Shared, now: DateTime<Local>) {
    if !app.settings().budget_resume_next_day {
        return;
    }
    let today = day_of(now);
    let jobs: Vec<String> = app.jobs.lock().unwrap().iter().filter(|j| j.paused.as_ref().is_some_and(|p| p.daily() && p.day < today)).map(|j| j.id.clone()).collect();
    for j in &jobs {
        let _ = act_job(app, j, Act::Once).await;
    }
    let chats: Vec<Workspace> = app.list().into_iter().filter(|w| w.budget_pause.as_ref().is_some_and(|p| p.daily() && p.day < today)).collect();
    for w in chats {
        let p = w.budget_pause.clone().unwrap_or_default();
        app.record(&w.id, json!({"type": "awak_note", "text": "A new day: the budget is fresh."}));
        go_on(app, &w.id, &p).await;
    }
}

// --- Forecasts ---

/// Where a window (or a budget) is headed at the current pace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outlook {
    /// No use lately: nothing to forecast.
    Idle,
    /// It lasts until it resets.
    UntilReset,
    /// It runs out then (Unix seconds), before it resets.
    RunsOut(i64),
    /// Already at its cap (or used up).
    AtCap,
}

/// A window: how full (0–1), when it resets, its length and where it ends
/// (its cap, or 1.0).
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub used: f64,
    pub reset: i64,
    pub mins: u32,
    pub target: f64,
}

/// When use last fell without a reset, and to what: a bigger plan, or a
/// provider that gave some back. Small corrections are not a fall.
fn fell(samples: &[(i64, f64)]) -> Option<(i64, f64)> {
    samples.windows(2).rev().find(|p| p[0].1 - p[1].1 > 0.05).map(|p| p[1])
}

/// Without the readings that dropped and then jumped straight back: for a
/// while the account's folder was signed in to another account. Neither the
/// drop nor the jump is use.
pub fn without_dips(samples: &[(i64, f64)]) -> Vec<(i64, f64)> {
    let mut out: Vec<(i64, f64)> = vec![];
    let mut i = 0;
    while i < samples.len() {
        if let Some(before) = out.last().map(|s| s.1).filter(|b| b - samples[i].1 > 0.05) {
            let drop = before - samples[i].1;
            let back = (i + 1..samples.len()).find(|j| samples[*j].1 >= before - 0.02);
            if let Some(j) = back.filter(|j| samples[*j].1 - samples[j - 1].1 > drop / 2.0) {
                i = j;
                continue;
            }
        }
        out.push(samples[i]);
        i += 1;
    }
    out
}

/// What was used at a time, between the readings around it.
fn used_at(seen: &[(i64, f64)], t: i64) -> Option<f64> {
    let after = seen.iter().position(|s| s.0 >= t)?;
    let b = seen[after];
    if b.0 == t {
        return Some(b.1);
    }
    let a = *seen.get(after.checked_sub(1)?)?;
    Some(a.1 + (b.1 - a.1) * (t - a.0) as f64 / (b.0 - a.0) as f64)
}

/// The pace a window fills at, per second, from its samples (time, share
/// used) and now: in a window under a day, the last hour's pace (bursts of
/// work average out over it; the day's own budget too); in longer ones,
/// the mean of the last day's pace and the window's so far (a week has
/// nights and weekends a busy hour does not show), and in its first day,
/// what it used so far as that day's use. Too little to tell: the
/// window's own average. After a fall in use, only what came since counts.
fn pace(samples: &[(i64, f64)], w: &Window, now: i64) -> f64 {
    let start = w.reset - w.mins as i64 * 60;
    let mut seen: Vec<(i64, f64)> = samples.iter().copied().filter(|(t, _)| *t >= start && *t < now).collect();
    seen.sort_by_key(|s| s.0);
    seen.push((now, w.used));
    let long = w.mins > 1440;
    let fall = fell(&seen);
    let (start, base) = fall.unwrap_or((start, 0.0));
    let elapsed = (now - start).max(1);
    let over = if long && fall.is_none() { elapsed.max(86_400) } else { elapsed };
    let average = (w.used - base).max(0.0) / over as f64;
    // From the edge of the hour (day), quiet time included; with no reading
    // before it, from the first one after.
    let edge = now - if long { 86_400 } else { 3600 };
    let recent = if edge < start {
        None
    } else {
        used_at(&seen, edge).map(|u| (edge, u)).or(seen.first().copied()).filter(|(t, _)| now - t >= 600).map(|(t, u)| ((w.used - u) / (now - t) as f64).max(0.0))
    };
    match recent {
        Some(r) if !long => r,
        Some(r) => (r + average) / 2.0,
        None if elapsed >= 600 => average,
        None => 0.0,
    }
}

/// When a window runs out at its current pace, if before it resets.
pub fn outlook(samples: &[(i64, f64)], w: &Window, now: i64) -> Outlook {
    if w.used >= w.target {
        return Outlook::AtCap;
    }
    // A window that has reset: empty again, and nothing known of the new one.
    if w.reset > 0 && w.reset <= now {
        return Outlook::Idle;
    }
    let p = pace(samples, w, now);
    // Under a tenth of a percent an hour: idle, not a forecast.
    if p * 3600.0 < 0.001 {
        return Outlook::Idle;
    }
    let out = now + ((w.target - w.used) / p) as i64;
    // In a long window, the last tenth before the reset is as good as lasting:
    // a forecast days ahead is no closer than that.
    let near = if w.mins > 1440 { w.mins as i64 * 6 } else { 0 };
    if w.reset > 0 && out + near >= w.reset { Outlook::UntilReset } else { Outlook::RunsOut(out) }
}

/// "Thu 14:00", or "14:00" today.
pub fn when(t: i64) -> String {
    let t = Local.timestamp_opt(t, 0).single().unwrap_or_else(Local::now);
    if t.date_naive() == Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%a %H:%M").to_string() }
}

/// A forecast in words: "at this pace your week runs out Thu 14:00",
/// "5-hour window: lasts until reset", "week: at its cap"; None when idle.
pub fn describe(name: &str, o: Outlook) -> Option<String> {
    match o {
        Outlook::Idle => None,
        Outlook::UntilReset => Some(format!("{name}: lasts until reset")),
        Outlook::RunsOut(t) => Some(format!("at this pace your {name} runs out {}", when(t))),
        Outlook::AtCap => Some(format!("{name}: at its cap")),
    }
}

/// Notes an account's usage report, for forecasts: at most one sample in
/// five minutes, a month kept (usage_samples.json).
pub fn note_usage(app: &Shared, account: &str, u: &crate::app::Usage, now: i64) {
    let s = Sample { t: now, short: u.five_hour.map(|x| x.0), long: u.seven_day.map(|x| x.0), short_reset: u.five_hour.map(|x| x.1).filter(|r| *r > 0), long_reset: u.seven_day.map(|x| x.1).filter(|r| *r > 0) };
    let all = {
        let mut map = app.budget.samples.lock().unwrap();
        if map.is_empty() {
            *map = std::fs::read_to_string(app.data.join("usage_samples.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        }
        let list = map.entry(account.to_string()).or_default();
        // The last two within five minutes: the latest replaces the last
        // (kept current), so the series keeps its spacing.
        let n = list.len();
        if n >= 2 && list[n - 1].t - list[n - 2].t < 300 {
            list[n - 1] = s;
            return;
        }
        list.push(s);
        list.retain(|x| x.t > now - 31 * 86_400);
        map.clone()
    };
    if let Ok(t) = serde_json::to_string(&all) {
        let _ = std::fs::write(app.data.join("usage_samples.json"), t);
    }
}

pub fn samples_of(app: &Shared, account: &str) -> Vec<Sample> {
    let mut map = app.budget.samples.lock().unwrap();
    if map.is_empty() {
        *map = std::fs::read_to_string(app.data.join("usage_samples.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    }
    map.get(account).cloned().unwrap_or_default()
}

/// An account's forecast for one window.
#[derive(Clone, Debug, Serialize)]
pub struct WindowForecast {
    /// "5-hour window", "week".
    pub name: String,
    /// "5 h", "week".
    pub tag: String,
    pub used: f64,
    pub reset: i64,
    pub target: f64,
    /// "idle", "until_reset", "runs_out", "at_cap".
    pub outlook: &'static str,
    /// When it runs out (Unix seconds), for "runs_out".
    pub at: Option<i64>,
    /// In words (empty when idle).
    pub text: String,
    /// When its use last fell without a reset (0: not known to).
    #[serde(skip)]
    pub fell: i64,
}

impl WindowForecast {
    /// Worth a line under the account's bars: it runs out before it resets.
    pub fn short_of_reset(&self) -> bool {
        self.outlook == "runs_out" || self.outlook == "at_cap"
    }
}

fn outlook_tag(o: Outlook) -> (&'static str, Option<i64>) {
    match o {
        Outlook::Idle => ("idle", None),
        Outlook::UntilReset => ("until_reset", None),
        Outlook::RunsOut(t) => ("runs_out", Some(t)),
        Outlook::AtCap => ("at_cap", None),
    }
}

/// An account's windows and where each is headed (the short one first; a
/// plan with one window, only it).
pub fn account_forecast(app: &Shared, account: &str, now: i64) -> Vec<WindowForecast> {
    let u = app.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
    let samples = samples_of(app, account);
    let mut out = vec![];
    for (long, win) in [(false, u.five_hour), (true, u.seven_day)] {
        let Some((used, reset)) = win else { continue };
        let mins = if long { u.long_mins.unwrap_or(7 * 24 * 60) } else { u.short_mins.unwrap_or(300) };
        let cap = if long { app.week_cap(account) } else { app.cap(account) };
        let used = if reset > 0 && reset <= now { 0.0 } else { used };
        let w = Window { used, reset, mins, target: if long { cap.min(0.99) } else { cap } };
        // The reported reset may differ a little from one report to the next.
        let same = |r: Option<i64>| reset <= 0 || r.is_none_or(|r| (r - reset).abs() < 1800);
        let pts: Vec<(i64, f64)> = samples.iter().filter(|s| same(if long { s.long_reset } else { s.short_reset })).filter_map(|s| Some((s.t, if long { s.long? } else { s.short? }))).collect();
        let pts = without_dips(&pts);
        let o = outlook(&pts, &w, now);
        let name = if long { u.long_name() } else { u.short_name() };
        let (tag, at) = outlook_tag(o);
        out.push(WindowForecast {
            text: match o {
                Outlook::RunsOut(t) if w.target < 0.985 => format!("at this pace your {name} reaches its {:.0}% cap {}", w.target * 100.0, when(t)),
                _ => describe(&name, o).unwrap_or_default(),
            },
            name,
            tag: if long { u.long_tag() } else { u.short_tag() },
            used,
            reset,
            target: w.target,
            outlook: tag,
            at,
            fell: fell(&pts).map_or(0, |x| x.0),
        });
    }
    out
}

/// The day budget's forecast: spent so far today against it, at the last
/// hour's pace of turns. None without a day budget.
pub fn day_forecast(app: &Shared, now: DateTime<Local>) -> Option<(f64, f64, Outlook)> {
    let day = day_of(now);
    let limit = day_limit(app, &day)?;
    let (used, _) = day_used(app, &day);
    let midnight = (now.date_naive() + chrono::Days::new(1)).and_hms_opt(0, 0, 0).and_then(|t| Local.from_local_datetime(&t).single()).map(|t| t.timestamp()).unwrap_or(now.timestamp() + 86_400);
    // The share used after each of today's turns kept in memory, from
    // where the day stood before the first of them.
    let start = midnight - 86_400;
    let spend: Vec<(i64, f64)> = app.budget.spend.lock().unwrap().iter().filter(|(t, _)| *t >= start).copied().collect();
    let mut cum = (used - spend.iter().map(|(_, x)| x).sum::<f64>()).max(0.0);
    let mut pts = vec![];
    if let Some((t, _)) = spend.first() {
        pts.push((t - 1, cum / limit));
    }
    for (t, x) in &spend {
        cum += x;
        pts.push((*t, cum / limit));
    }
    let w = Window { used: used / limit, reset: midnight, mins: 1440, target: 1.0 };
    Some((used, limit, outlook(&pts, &w, now.timestamp())))
}

/// Forecasts for every account, and the day budget's (for the web app).
pub fn forecasts(app: &Shared) -> Value {
    let now = Utc::now().timestamp();
    let accounts: Vec<Value> = app.accounts().iter().map(|a| json!({"id": a.id, "name": a.name, "windows": account_forecast(app, &a.id, now)})).collect();
    let day = day_forecast(app, Local::now()).map(|(used, limit, o)| {
        let (tag, at) = outlook_tag(o);
        json!({"used": used, "limit": limit, "outlook": tag, "at": at, "text": day_text(used, limit, o)})
    });
    json!({"accounts": accounts, "day": day, "rate": rate(app)})
}

/// The day budget in words: "$3.10 of $10.00 today · at this pace it runs
/// out 16:40".
pub fn day_text(used: f64, limit: f64, o: Outlook) -> String {
    let head = format!("{} of {} today", usd(used), usd(limit));
    match o {
        Outlook::RunsOut(t) => format!("{head} · at this pace it runs out {}", when(t)),
        Outlook::UntilReset => format!("{head} · lasts the day"),
        Outlook::AtCap => format!("{head} · reached"),
        Outlook::Idle => head,
    }
}

pub fn emit_forecasts(app: &Shared) {
    app.emit(Out::Forecasts { forecasts: forecasts(app) });
}

/// After a usage report: a sample, the forecasts out to the views, and a
/// warning (once per window) when the long window runs out more than the
/// set hours before it resets.
pub fn on_usage(app: &Shared, account: &str, u: &crate::app::Usage) {
    let now = Utc::now().timestamp();
    note_usage(app, account, u, now);
    emit_forecasts(app);
    let hours = app.settings().forecast_warn_hours;
    if hours == 0 {
        return;
    }
    for f in account_forecast(app, account, now) {
        let Some(at) = f.at.filter(|at| f.reset - at > hours as i64 * 3600) else { continue };
        // Once per window; again if use fell in it (the pace starts anew).
        let key = format!("{account}:{}:{}:{}", f.tag, f.reset, f.fell);
        if !app.budget.warned.lock().unwrap().insert(key) {
            continue;
        }
        let name = app.account(Some(account)).map(|a| a.name).unwrap_or_else(|| "Default".into());
        app.notify(None, format!("{name}: the {} may run out early", f.name), format!("At this pace it runs out {} ({} before it resets).", when(at), hours_text(f.reset - at)));
    }
}

fn hours_text(secs: i64) -> String {
    let h = secs / 3600;
    if h >= 48 { format!("{} days", h / 24) } else { format!("{h} hours") }
}

/// Budgets for the Usage page and `awak usage`: today's, each crew
/// member's, jobs with one, and what is paused.
pub fn report(app: &Shared) -> Value {
    let today = crate::usage_db::today();
    let (all, crews_used) = day_used(app, &today);
    let crews: Vec<Value> = app
        .crews
        .lock()
        .unwrap()
        .clone()
        .iter()
        .filter(|c| c.active() && (c.job_budget.is_some() || c.day_budget.is_some()))
        .map(|c| json!({"id": c.id, "name": c.name, "job": c.job_budget, "day": crew_day_limit(app, c, &today), "day_used": crews_used.get(&c.id).copied().unwrap_or(0.0)}))
        .collect();
    let jobs: Vec<Value> = app
        .jobs
        .lock()
        .unwrap()
        .clone()
        .iter()
        .filter_map(|j| {
            let limit = job_budget(app, j)?;
            (j.column != crate::crew::Column::Done || j.paused.is_some()).then(|| json!({"id": j.id, "title": j.title, "limit": limit, "used": job_used(app, &j.id), "paused": j.paused.as_ref().map(Pause::text), "column": j.column}))
        })
        .collect();
    let paused: Vec<Value> = app.list().iter().filter_map(|w| Some(json!({"id": w.id, "name": w.name, "text": w.budget_pause.as_ref()?.text()}))).collect();
    json!({
        "day": day_limit(app, &today).map(|l| json!({"limit": l, "used": all})),
        "crew": crews,
        "jobs": jobs,
        "paused": paused,
        "rate": rate(app),
    })
}

/// Lines for the Concierge's welcome and `awak usage`: windows that run out
/// before they reset, the day budget, and what is paused at a budget.
pub fn lines(app: &Shared) -> Vec<String> {
    let now = Utc::now().timestamp();
    let mut out = vec![];
    let many = app.accounts().len() > 1;
    for a in app.accounts() {
        for f in account_forecast(app, &a.id, now).into_iter().filter(|f| f.short_of_reset()) {
            out.push(if many { format!("{}: {}.", a.name, f.text) } else { format!("{}.", capital(&f.text)) });
        }
    }
    if let Some((used, limit, o)) = day_forecast(app, Local::now()) {
        out.push(format!("Day budget: {}.", day_text(used, limit, o)));
    }
    let paused = app.list().iter().filter(|w| w.budget_pause.is_some()).count() + app.jobs.lock().unwrap().iter().filter(|j| j.paused.is_some() && j.worker.is_none()).count();
    if paused > 0 {
        out.push(format!("{paused} paused at a budget, waiting for you."));
    }
    out
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    fn near(a: Result<Option<f64>, String>, b: f64) -> bool {
        a.ok().flatten().is_some_and(|a| (a - b).abs() < 1e-9)
    }

    /// Within a second: the pace is a float.
    fn runs_out_at(o: Outlook, t: i64) -> bool {
        matches!(o, Outlook::RunsOut(x) if (x - t).abs() <= 1)
    }

    #[test]
    fn dollars_and_tokens() {
        let rate = 1.0 / 1_000_000.0;
        assert_eq!(parse("$5", rate), Ok(Some(5.0)));
        assert_eq!(parse("0.5$", rate), Ok(Some(0.5)));
        assert_eq!(parse("12 usd", rate), Ok(Some(12.0)));
        assert!(near(parse("2M", rate), 2.0));
        assert!(near(parse("500k tokens", rate), 0.5));
        assert!(near(parse("250,000", rate), 0.25));
        assert_eq!(parse("", rate), Ok(None));
        assert_eq!(parse("0", rate), Ok(None));
        assert!(parse("5", rate).is_err(), "5 tokens is no budget: dollars need a $");
        assert!(parse("lots", rate).is_err());
        assert!(parse("$-3", rate).is_err());
        assert_eq!(show(5.0, 1e-6), "$5.00 (≈ 5.0M tokens)");
        assert_eq!(input(Some(2.5)), "$2.5");
        assert_eq!(parse(&input(Some(2.5)), rate), Ok(Some(2.5)));
        assert_eq!((nice(1.234), nice(0.5), nice(37.4), nice(150.0)), (1.2, 0.5, 37.0, 150.0));
        assert_eq!(Pause { limit: 10.0, ..Pause::default() }.step(), 5.0);
        assert_eq!(Pause { limit: 0.2, ..Pause::default() }.step(), 0.5);
    }

    fn win(used: f64, mins: u32, left: i64, now: i64) -> Window {
        Window { used, reset: now + left, mins, target: 1.0 }
    }

    /// A steady pace: it runs out where the line crosses 100%.
    #[test]
    fn steady_pace() {
        let now = 1_000_000;
        // 5 hours, 2 h in, 40% used, 10 points in the last hour: 60 left take 6 h, past the reset.
        let pts: Vec<(i64, f64)> = (0..=12).map(|i| (now - 2 * H + i * 600, if i < 6 { 0.3 * i as f64 / 6.0 } else { 0.3 + 0.1 * (i - 6) as f64 / 6.0 })).collect();
        assert_eq!(outlook(&pts, &win(0.4, 300, 3 * H, now), now), Outlook::UntilReset);
        // 30 points in the last hour: 60 left take 2 h, an hour before the reset.
        let pts = vec![(now - H, 0.1), (now - H / 2, 0.25)];
        assert!(runs_out_at(outlook(&pts, &win(0.4, 300, 3 * H, now), now), now + 2 * H));
    }

    /// Bursts of work: the hour's pace counts them all, not the last one.
    #[test]
    fn bursty_pace() {
        let now = 1_000_000;
        // Flat, a jump of 20 points, flat again, all within the hour.
        let pts = vec![(now - H, 0.2), (now - 50 * 60, 0.2), (now - 40 * 60, 0.4), (now - 10 * 60, 0.4)];
        let o = outlook(&pts, &win(0.4, 300, 4 * H, now), now);
        assert!(runs_out_at(o, now + 3 * H), "20 points an hour: 60 left take 3 h: {o:?}");
        // The same burst in the last five minutes alone would have said under 30 min.
    }

    #[test]
    fn idle_and_past_the_cap() {
        let now = 1_000_000;
        let flat = vec![(now - H, 0.3), (now - H / 2, 0.3)];
        assert_eq!(outlook(&flat, &win(0.3, 300, 2 * H, now), now), Outlook::Idle, "no use in the last hour");
        assert_eq!(describe("5-hour window", Outlook::Idle), None);
        assert_eq!(outlook(&flat, &Window { used: 0.92, reset: now + H, mins: 300, target: 0.9 }, now), Outlook::AtCap);
        assert_eq!(outlook(&[], &win(1.0, 300, H, now), now), Outlook::AtCap);
        // A window that has reset is not forecast from the old one.
        assert_eq!(outlook(&flat, &win(0.3, 300, -10, now), now), Outlook::Idle);
        // Nothing known yet and just started: no forecast.
        assert_eq!(outlook(&[], &win(0.01, 300, 5 * H - 60, now), now), Outlook::Idle);
    }

    /// A bigger plan puts the week's use back, not its reset: the pace is
    /// what came since, not "none", nor thinned out by the days before.
    #[test]
    fn use_that_fell_starts_the_pace_anew() {
        let now = 10_000_000;
        let pts = vec![(now - 24 * H, 0.70), (now - 20 * H, 0.79), (now - 19 * H, 0.0)];
        // 26 points in 19 h: 74 left take about 54 h.
        let o = outlook(&pts, &win(0.26, 7 * 24 * 60, 90 * H, now), now);
        assert!(matches!(o, Outlook::RunsOut(t) if (t - now - 54 * H).abs() < H), "{o:?}");
        // Not all the way down, and in a short window.
        let o = outlook(&[(now - 2 * H, 0.8), (now - H, 0.2)], &win(0.6, 300, 2 * H, now), now);
        assert!(runs_out_at(o, now + H), "{o:?}");
        // A small correction changes nothing.
        let flat = |b: f64| outlook(&[(now - 24 * H, 0.2), (now - 20 * H, b)], &win(0.6, 7 * 24 * 60, 96 * H, now), now);
        assert_eq!(flat(0.19), flat(0.2));
    }

    /// The account's folder was signed in to another account for a while:
    /// its reading is no reset, and the way back is no use.
    #[test]
    fn a_reading_of_another_account_is_no_reset() {
        let now = 10_000_000;
        let min = |m: i64| now - m * 60;
        // 0.40 a day ago; 08:26 0.50, 08:34 0.00, 11:11 0.53; 16:00 now 0.59.
        let pts = vec![(min(1440), 0.40), (min(454), 0.50), (min(446), 0.0), (min(289), 0.53)];
        let w = win(0.59, 7 * 24 * 60, 48 * H, now);
        assert!(matches!(outlook(&pts, &w, now), Outlook::RunsOut(_)), "as it was");
        assert_eq!(without_dips(&pts), vec![pts[0], pts[1], pts[3]]);
        assert_eq!(outlook(&without_dips(&pts), &w, now), Outlook::UntilReset);
        // Two readings of the other one.
        assert_eq!(without_dips(&[(1, 0.5), (2, 0.1), (3, 0.12), (4, 0.5)]), vec![(1, 0.5), (4, 0.5)]);
        // A real reset fills up again step by step.
        let real: Vec<(i64, f64)> = [0.5, 0.0, 0.1, 0.25, 0.4, 0.55].iter().enumerate().map(|(i, x)| (i as i64, *x)).collect();
        assert_eq!(without_dips(&real), real);
        // Told apart by the reset too, before the account is back.
        let (app, dir, _) = setup("dip");
        let now = Utc::now().timestamp();
        let u = |x: f64, reset: i64| crate::app::Usage { seven_day: Some((x, reset)), ..Default::default() };
        let mine = now + 48 * H;
        note_usage(&app, "default", &u(0.40, mine), now - 24 * H);
        note_usage(&app, "default", &u(0.0, now + 100 * H), now - 7 * H);
        app.set_usage(None, u(0.50, mine + 60));
        let f = &account_forecast(&app, "default", now)[0];
        assert_eq!((f.outlook, f.fell), ("until_reset", 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The last day includes its quiet hours, and a week's first hours do
    /// not stand for the whole week.
    #[test]
    fn quiet_hours_and_a_new_week() {
        let now = 10_000_000;
        let week = 7 * 24 * 60;
        // 13:55 yesterday 0.21, 11:40 today 0.24, 16:00 now 0.32: 0.11 in the day, not 0.44.
        let pts = vec![(now - 26 * H - 300, 0.21), (now - 4 * H - 1200, 0.24)];
        assert!((used_at(&pts, now - 24 * H).unwrap() - 0.2129).abs() < 0.001);
        assert_eq!(outlook(&pts, &win(0.32, week, 5 * 24 * H, now), now), Outlook::UntilReset);
        // 12% in the first 8 hours: a day's use, not a third of one.
        let start = |used: f64| outlook(&[(now - 7 * H, 0.01)], &win(used, week, 160 * H, now), now);
        assert_eq!(start(0.12), Outlook::UntilReset);
        // A 90% cap reached three hours before the reset: no warning.
        let w = |used: f64| Window { target: 0.9, ..win(used, week, 159 * H, now) };
        assert_eq!(outlook(&[], &w(0.12), now), Outlook::UntilReset);
        assert!(matches!(outlook(&[], &w(0.2), now), Outlook::RunsOut(_)));
        assert!(matches!(start(0.5), Outlook::RunsOut(_)), "half of it on the first day still warns");
    }

    /// A week and a 30-day window: the day's pace and the window's average,
    /// mixed (a busy afternoon does not end the week by itself).
    #[test]
    fn long_windows() {
        let now = 10_000_000;
        let week = 7 * 24 * 60;
        // 3 days in, 30% used (10% a day); the last day 20%.
        let pts = vec![(now - 24 * H, 0.1)];
        let w = win(0.3, week, 4 * 24 * H, now);
        // Pace: (20%/day + 10%/day) / 2 = 15%/day; 70% left takes 4.67 days, past the reset in 4.
        assert_eq!(outlook(&pts, &w, now), Outlook::UntilReset);
        let w = win(0.6, week, 4 * 24 * H, now);
        let pts = vec![(now - 24 * H, 0.2)];
        // 40%/day and 20%/day: 30%/day; 40% left lasts 1.33 days.
        match outlook(&pts, &w, now) {
            Outlook::RunsOut(t) => assert!((t - (now + 32 * H)).abs() < 60, "{}", (t - now) / H),
            o => panic!("{o:?}"),
        }
        assert!(describe("week", Outlook::RunsOut(now + 32 * H)).unwrap().starts_with("at this pace your week runs out "));
        // 30 days (Codex's Free plan), 10 days in at 3% a day, steady: lasts.
        let m = 30 * 24 * 60;
        let w = win(0.3, m, 20 * 24 * H, now);
        assert_eq!(outlook(&[(now - 24 * H, 0.27)], &w, now), Outlook::UntilReset);
        // The same window at 6% a day lately: (6 + 3) / 2 = 4.5%/day, 70% left takes 15.6 days, before the reset.
        assert!(matches!(outlook(&[(now - 24 * H, 0.24)], &w, now), Outlook::RunsOut(t) if t < now + 20 * 24 * H));
        // A window with no samples: its own average (a quarter in 10 minutes of a 5-hour window runs out soon).
        assert!(matches!(outlook(&[], &win(0.25, 300, 5 * H - 600, now), now), Outlook::RunsOut(_)));
        assert_eq!(describe("5-hour window", Outlook::UntilReset).as_deref(), Some("5-hour window: lasts until reset"));
    }

    // --- Budgets against a stand-in for Claude ---

    /// A stand-in for `claude -p`: each message is a turn of four steps of
    /// 100k new input each ($0.40 at the default prices, $1.60 a turn).
    /// An interrupt between steps ends the turn there (with what it used).
    fn fake_claude(dir: &std::path::Path) -> (String, std::path::PathBuf) {
        let log = dir.join("stdin.log");
        let p = dir.join("fake-claude-steps");
        let script = r#"#!/bin/bash
echo '{"type":"system","subtype":"init","session_id":"s1","model":"fake"}'
n=0
while IFS= read -r line; do
  echo "$line" >> LOG
  case "$line" in
    *'"type":"user"'*)
      n=$((n+1)); cut=0
      for i in 1 2 3 4; do
        echo '{"type":"assistant","message":{"id":"m'$n'-'$i'","content":[{"type":"tool_use","id":"t'$n'-'$i'","name":"Read","input":{}}],"usage":{"input_tokens":100000,"output_tokens":0}}}'
        echo '{"type":"assistant","message":{"id":"m'$n'-'$i'","content":[{"type":"text","text":"step"}],"usage":{"input_tokens":100000,"output_tokens":0}}}'
        if read -r -t 0.4 next; then echo "$next" >> LOG; case "$next" in *interrupt*) cut=1; break;; esac; fi
      done
      if [ $cut = 1 ]; then
        echo '{"type":"result","subtype":"error_during_execution","result":"","is_error":true,"usage":{"input_tokens":'$((i*100000))'}}'
      else
        echo '{"type":"result","subtype":"success","result":"Done '$n'.","is_error":false,"usage":{"input_tokens":400000}}'
      fi;;
  esac
done
"#;
        std::fs::write(&p, script.replace("LOG", &log.display().to_string())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        (p.display().to_string(), log)
    }

    /// The messages the stand-in got (each one a turn).
    fn turns(log: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(log).unwrap_or_default().lines().filter(|l| l.contains(r#""type":"user""#)).filter_map(|l| serde_json::from_str::<Value>(l).ok()).map(|v| v["message"]["content"].as_str().unwrap_or("").to_string()).collect()
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..300 {
            if f() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    fn setup(name: &str) -> (Shared, std::path::PathBuf, std::path::PathBuf) {
        let dir = crate::test_dir().join(format!("awak-budget-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let (claude, log) = fake_claude(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, std::env::var("PATH").unwrap()).unwrap());
        (app, dir, log)
    }

    fn notes(app: &Shared, id: &str) -> Vec<String> {
        app.events(id, 200).iter().filter(|e| e["type"] == "awak_note").filter_map(|e| e["text"].as_str().map(str::to_string)).collect()
    }

    /// Spend counted from turns: per job, per crew member's day and all of
    /// awak's day; budgets reached in that order; raises for today only;
    /// tokens to dollars at the recent rate.
    #[test]
    fn spend_is_counted_per_job_member_and_day() {
        let (app, dir, _) = setup("count");
        let now = Utc::now();
        let ws = |id: &str, crew: Option<&str>, job: Option<&str>, usd: f64| -> Workspace {
            serde_json::from_value(json!({"id": id, "name": id, "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "idle",
                "created_at": now, "updated_at": now, "crew": crew, "job": job, "api_usd": usd})).unwrap()
        };
        for w in [ws("desk", Some("c1"), None, 0.3), ws("w1", Some("c1"), Some("j1"), 1.2), ws("w2", Some("c1"), Some("j1"), 0.3), ws("solo", None, None, 5.0)] {
            app.insert(w);
        }
        let crew: crate::crew::Crew = serde_json::from_value(json!({"id": "c1", "name": "Rina", "gender": "female", "preset": "Balanced", "traits": {},
            "cwd": "/tmp", "model": null, "permission_mode": "default", "desk": "desk", "created_at": now, "job_budget": 2.0})).unwrap();
        app.crews.lock().unwrap().push(crew.clone());
        let job: crate::crew::Job = serde_json::from_value(json!({"id": "j1", "crew": "c1", "title": "Fix it", "prompt": "Fix it", "column": "doing", "created_at": now})).unwrap();
        app.jobs.lock().unwrap().push(job.clone());
        // A job's spend: all its chats' (a hand-over made a second one).
        assert!((job_used(&app, "j1") - 1.5).abs() < 1e-9);
        assert_eq!(job_budget(&app, &job), Some(2.0), "the crew member's per-job budget");
        // A day: from the day's counts, per crew member by their chats.
        let day = "2026-03-04";
        let turn = |tin, usd| crate::usage_db::Add { n: 1, tin, tokens: tin, usd, ..Default::default() };
        crate::usage_db::add_on(&app, day, "w1", "default", "turn", turn(1_000_000, 0.8));
        crate::usage_db::add_on(&app, day, "desk", "work", "turn", turn(500_000, 0.2));
        crate::usage_db::add_on(&app, day, "solo", "default", "turn", turn(2_000_000, 1.0));
        crate::usage_db::add_on(&app, day, "solo", "default", "check:pr", turn(9_000_000, 9.0));
        crate::usage_db::add_on(&app, "2026-03-05", "w1", "default", "turn", turn(1, 7.0));
        let (all, crews) = day_used(&app, day);
        assert!((all - 2.0).abs() < 1e-9, "turns only, that day only: {all}");
        assert!((crews["c1"] - 1.0).abs() < 1e-9, "the desk and the job's chat: {crews:?}");
        let w1 = app.get("w1").unwrap();
        assert_eq!(reached_on(&app, &w1, day, 1.0), None, "no budget reached");
        // The crew member's day: $1 of $0.90.
        let mut s = app.settings();
        app.crews.lock().unwrap()[0].day_budget = Some(0.9);
        let p = reached_on(&app, &w1, day, 1.0).unwrap();
        assert_eq!((p.scope.as_str(), p.what.as_str()), ("crew:c1", "Rina's budget for today"));
        assert!(p.text().starts_with("Paused: Rina's budget for today of $0.90 reached (used $1.00)"), "{}", p.text());
        // Raised by $0.50 for that day: room again; the next day, not raised.
        raise_today(&app, day, "crew:c1", 0.5);
        assert_eq!(reached_on(&app, &w1, day, 1.0), None);
        assert_eq!(crew_day_limit(&app, &app.crews.lock().unwrap()[0].clone(), "2026-03-05"), Some(0.9));
        // awak's day: $2 of $1.90, for a chat of no crew too.
        s.day_budget = 1.9;
        app.save_settings(s);
        assert_eq!(reached_on(&app, &app.get("solo").unwrap(), day, 1.0).map(|p| p.scope), Some("day".into()));
        assert_eq!(reached_on(&app, &app.get("solo").unwrap(), day, FAR_OVER), None, "under 110%: a turn under way goes on");
        // The job's own budget first: $1.50 of $1.
        app.jobs.lock().unwrap()[0].budget = Some(1.0);
        assert_eq!(reached_on(&app, &w1, day, 1.0).map(|p| p.scope), Some("job:j1".into()));
        // Tokens in dollars at the recent rate: today's turns, $1 for 2M.
        crate::usage_db::add(&app, "solo", "default", "turn", turn(2_000_000, 1.0));
        assert!((rate(&app) - 0.5e-6).abs() < 1e-15, "{}", rate(&app));
        assert!(near(parse("2M", rate(&app)), 1.0));
        assert_eq!(parse("$3", rate(&app)), Ok(Some(3.0)), "dollars stay dollars");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job whose budget is used up is paused at the board instead of
    /// started; raising it lets it start.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_over_budget_does_not_start() {
        let (app, dir, log) = setup("start");
        let c = crate::crew::hire(&app, crate::crew::Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Default::default() }).await.unwrap();
        let mut s = app.settings();
        s.day_budget = 1.0;
        app.save_settings(s);
        crate::usage_db::add(&app, &c.desk, "default", "turn", crate::usage_db::Add { n: 1, usd: 1.2, ..Default::default() });
        let j = crate::crew::add_job_with(&app, &c.id, "Tidy", "Tidy the docs", Default::default()).unwrap();
        let j = crate::crew::find_job(&app, &j.id).unwrap();
        assert_eq!(j.column, crate::crew::Column::Backlog);
        assert_eq!(j.paused.as_ref().map(|p| p.scope.as_str()), Some("day"), "{j:?}");
        assert!(j.worker.is_none() && turns(&log).is_empty(), "nothing started");
        crate::crew::dispatch(&app);
        assert!(turns(&log).is_empty(), "still paused");
        act_job(&app, &j.id, Act::Raise(5.0)).await.unwrap();
        wait_for("the job to start", || turns(&log).len() == 1).await;
        assert_eq!(crate::crew::find_job(&app, &j.id).unwrap().paused, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A job far over its budget is stopped at its next step and paused
    /// (not done, nothing new started, one notification); raised, it goes
    /// on in its chat and finishes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_job_pauses_at_its_budget_and_goes_on_when_raised() {
        let (app, dir, log) = setup("job");
        let mut rx = app.tx.subscribe();
        tokio::spawn(crate::crew::run(app.clone()));
        let c = crate::crew::hire(&app, crate::crew::Hire { name: "Rina".into(), cwd: dir.join("work").display().to_string(), ..Default::default() }).await.unwrap();
        let j = crate::crew::add_job_with(&app, &c.id, "Port the parser", "Port the parser", crate::crew::JobExtra { budget: Some(0.5), ..Default::default() }).unwrap();
        wait_for("the job to pause", || crate::crew::find_job(&app, &j.id).is_some_and(|j| j.paused.is_some())).await;
        let job = crate::crew::find_job(&app, &j.id).unwrap();
        assert_eq!(job.column, crate::crew::Column::Backlog, "paused, not done");
        let worker = job.worker.clone().unwrap();
        let p = app.get(&worker).unwrap().budget_pause.unwrap();
        assert!(p.cut, "stopped mid-turn: two steps ($0.80) passed 110% of $0.50");
        assert_eq!(p.text(), "Paused: this job's budget of $0.50 reached (used $0.80)");
        assert!(std::fs::read_to_string(&log).unwrap().contains("interrupt"), "interrupted at the step");
        assert!((job_used(&app, &j.id) - 0.8).abs() < 1e-9, "the cut turn counted as Claude reported it");
        assert!(notes(&app, &worker).iter().any(|n| n.starts_with("Paused: this job's budget")));
        // Nothing new: the board does not start it again.
        crate::crew::dispatch(&app);
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        assert_eq!(turns(&log).len(), 1);
        let mut told = 0;
        while let Ok(m) = rx.try_recv() {
            if let Out::Notify { title, .. } = m
                && title.contains("paused a job at its budget")
            {
                told += 1;
            }
        }
        assert_eq!(told, 1, "notified once");
        // Raised by $5: from what it used, so $5.80; it goes on and finishes.
        act_job(&app, &j.id, Act::Raise(5.0)).await.unwrap();
        assert_eq!(crate::crew::find_job(&app, &j.id).unwrap().budget, Some(5.8));
        wait_for("the job to finish", || crate::crew::find_job(&app, &j.id).is_some_and(|j| j.column == crate::crew::Column::Done)).await;
        let t = turns(&log);
        assert_eq!(t.len(), 2);
        assert!(t[1].contains("Continue where you left off"), "{t:?}");
        assert!(app.get(&worker).unwrap().budget_pause.is_none());
        assert!(!crate::crew::find_job(&app, &j.id).unwrap().failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat at awak's day budget: the turn under way finishes (under
    /// 110%), then it pauses; an agent's message waits; Continue once lets
    /// one turn through; Stop drops what waits; the user's own message goes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_chat_at_the_day_budget() {
        let (app, dir, log) = setup("chat");
        let mut s = app.settings();
        s.day_budget = 1.5;
        app.save_settings(s);
        let w = crate::ops::create(&app, crate::ops::NewWs { cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        crate::ops::deliver(&app, &w.id, "A", None).await.unwrap();
        wait_for("the pause", || app.get(&w.id).is_some_and(|w| w.budget_pause.is_some())).await;
        let p = app.get(&w.id).unwrap().budget_pause.unwrap();
        assert!(!p.cut, "$1.60 of $1.50 is under 110%: the turn finished");
        assert_eq!((p.scope.as_str(), p.text()), ("day", "Paused: awak's budget for today of $1.50 reached (used $1.60)".to_string()));
        assert!(!std::fs::read_to_string(&log).unwrap().contains("interrupt"));
        // An agent's message waits with the pause.
        crate::ops::deliver(&app, &w.id, "B", Some("rina")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(turns(&log), ["A"]);
        assert_eq!(app.get(&w.id).unwrap().budget_pause.unwrap().held, [("B".to_string(), Some("rina".to_string()))]);
        // Continue once: B goes, as one turn, over the budget; then paused again.
        act(&app, &w.id, Act::Once).await.unwrap();
        wait_for("B's turn", || turns(&log).len() == 2).await;
        assert_eq!(turns(&log)[1], "[from rina] B");
        wait_for("paused again", || app.get(&w.id).is_some_and(|w| w.budget_pause.is_some() && w.status == crate::app::Status::Idle)).await;
        assert_eq!(app.get(&w.id).unwrap().budget_pause.unwrap().used, 3.2, "both turns counted");
        assert!(!std::fs::read_to_string(&log).unwrap().contains("interrupt"), "a go-on-once is not cut short");
        // Stop: what waited is dropped.
        crate::ops::deliver(&app, &w.id, "C", Some("awak")).await.unwrap();
        act(&app, &w.id, Act::Stop).await.unwrap();
        assert!(app.get(&w.id).unwrap().budget_pause.is_none());
        assert!(notes(&app, &w.id).iter().any(|n| n == "Stopped at its budget. 1 waiting message dropped."));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(turns(&log).len(), 2);
        // An agent's message after Stop: still over, so it pauses (and waits) again.
        crate::ops::deliver(&app, &w.id, "D", Some("rina")).await.unwrap();
        assert!(app.get(&w.id).unwrap().budget_pause.is_some());
        // The user's own message goes (once), and D, which waited, after it.
        crate::ops::deliver(&app, &w.id, "E", None).await.unwrap();
        wait_for("E's and D's turns", || turns(&log).len() == 4).await;
        assert_eq!(turns(&log)[2..], ["E", "[from rina] D"]);
        // Paused again after them; raised by $5 for today: room again.
        wait_for("paused after them", || app.get(&w.id).is_some_and(|w| w.status == crate::app::Status::Idle && w.budget_pause.is_some())).await;
        assert_eq!(std::fs::read_to_string(&log).unwrap().matches("interrupt").count(), 0, "D went with E's go-on: not cut short");
        act(&app, &w.id, Act::Raise(5.0)).await.unwrap();
        assert_eq!(day_limit(&app, &crate::usage_db::today()), Some(6.5));
        assert!(app.get(&w.id).unwrap().budget_pause.is_none());
        crate::ops::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Day budgets end at local midnight: what they paused goes on (with the
    /// clock given), unless the setting says to wait; a job's own budget does not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_day_resumes_day_pauses() {
        let (app, dir, log) = setup("day");
        let w = crate::ops::create(&app, crate::ops::NewWs { cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        let other = crate::ops::create(&app, crate::ops::NewWs { name: Some("other".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        let yesterday = Pause { scope: "day".into(), what: "awak's budget for today".into(), limit: 1.0, used: 1.2, day: "2026-03-04".into(), held: vec![("Check the build".into(), Some("rina".into()))], ..Pause::default() };
        app.update(&w.id, |x| x.budget_pause = Some(yesterday.clone()));
        app.update(&other.id, |x| x.budget_pause = Some(Pause { scope: "job:j9".into(), ..yesterday.clone() }));
        let mut s = app.settings();
        s.budget_resume_next_day = false;
        app.save_settings(s.clone());
        let next = Local.with_ymd_and_hms(2026, 3, 5, 0, 1, 0).single().unwrap();
        new_day(&app, next).await;
        assert!(app.get(&w.id).unwrap().budget_pause.is_some(), "the setting is off: it waits");
        s.budget_resume_next_day = true;
        app.save_settings(s);
        // Still the same day: nothing.
        new_day(&app, Local.with_ymd_and_hms(2026, 3, 4, 23, 59, 0).single().unwrap()).await;
        assert!(app.get(&w.id).unwrap().budget_pause.is_some());
        new_day(&app, next).await;
        assert!(app.get(&w.id).unwrap().budget_pause.is_none());
        wait_for("the held message", || turns(&log) == ["[from rina] Check the build"]).await;
        assert!(app.get(&other.id).unwrap().budget_pause.is_some(), "a job's budget does not reset at midnight");
        crate::ops::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The early warning: once per window, and again after its use fell.
    #[test]
    fn warned_again_after_a_bigger_plan() {
        let (app, dir, _) = setup("warn");
        let now = Utc::now().timestamp();
        let u = |long: f64| crate::app::Usage { seven_day: Some((long, now + 4 * 24 * H)), ..Default::default() };
        let mut bus = app.tx.subscribe();
        let mut warned = |long: f64| {
            app.set_usage(None, u(long));
            on_usage(&app, "default", &u(long));
            let mut n = 0;
            while let Ok(o) = bus.try_recv() {
                n += matches!(o, Out::Notify { ref title, .. } if title.contains("may run out early")) as u32;
            }
            n
        };
        note_usage(&app, "default", &u(0.2), now - 20 * H);
        assert_eq!((warned(0.8), warned(0.8)), (1, 0));
        app.budget.samples.lock().unwrap().insert("default".into(), vec![]);
        for (t, x) in [(30, 0.2), (20, 0.8), (10, 0.0)] {
            note_usage(&app, "default", &u(x), now - t * H);
        }
        assert_eq!((warned(0.5), warned(0.5)), (1, 0), "the same reset, a new pace");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plan usage reports become samples (one in five minutes at most), and
    /// the forecast reads them: the sidebar's line only when it runs out
    /// before the reset; a warning once per window.
    #[test]
    fn forecasts_from_reported_usage() {
        let (app, dir, _) = setup("fc");
        let now = Utc::now().timestamp();
        let u = |short: f64, long: f64| crate::app::Usage { five_hour: Some((short, now + 3 * H)), seven_day: Some((long, now + 4 * 24 * H)), ..Default::default() };
        note_usage(&app, "default", &u(0.10, 0.50), now - H);
        note_usage(&app, "default", &u(0.12, 0.50), now - H + 60);
        note_usage(&app, "default", &u(0.40, 0.70), now);
        assert_eq!(samples_of(&app, "default").len(), 2, "the third replaced the second (five minutes apart at most)");
        app.set_usage(None, u(0.40, 0.70));
        let f = account_forecast(&app, "default", now);
        assert_eq!(f.len(), 2);
        // 5 hours: 30 points in the hour, 60 left take 2 h, before the reset in 3.
        assert_eq!((f[0].outlook, f[0].short_of_reset()), ("runs_out", true));
        assert!(f[0].text.starts_with("at this pace your 5-hour window runs out "));
        // Saved: a restart keeps the samples.
        let again = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        assert_eq!(samples_of(&again, "default").len(), 2);
        // The window's cap is the end: at 90% of a 90% cap it is at its cap.
        let mut s = app.settings();
        s.account_caps.insert("default".into(), 40);
        app.save_settings(s);
        assert_eq!(account_forecast(&app, "default", now)[0].outlook, "at_cap");
        // Below its cap: what it reaches is the cap, not the plan's end.
        let mut s = app.settings();
        s.account_caps.insert("default".into(), 50);
        app.save_settings(s);
        assert!(account_forecast(&app, "default", now)[0].text.starts_with("at this pace your 5-hour window reaches its 50% cap "));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
