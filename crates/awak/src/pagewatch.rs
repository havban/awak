//! Watching pages without AI: awak reads a page (Teams' Activity, Slack's,
//! a thread) in the background browser now and then, compares its lines
//! with what it saw before, and only when there is something new sends the
//! new lines to a chat, with what to do about them. Looking costs no
//! tokens; Claude works only on what is new.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::app::Shared;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PageWatch {
    pub id: String,
    /// The chat told about what is new.
    pub workspace: String,
    /// What it is, for the user: "Teams Activity", "the thread of PR #7".
    pub name: String,
    pub url: String,
    /// JavaScript run once the page is loaded (e.g. open Activity).
    #[serde(default)]
    pub prepare: Option<String>,
    /// What the chat is to do with what is new.
    pub prompt: String,
    /// Minutes between looks.
    pub every: u32,
    #[serde(default)]
    pub next: Option<DateTime<Utc>>,
    /// Lines seen so far (the newest last), to tell what is new.
    #[serde(default)]
    pub seen: Vec<String>,
    /// Seen once: from then on, lines not seen before are new.
    #[serde(default)]
    pub started: bool,
    /// New lines not told yet (the chat was busy).
    #[serde(default)]
    pub waiting: Vec<String>,
    /// The last look failed or found it signed out (told once).
    #[serde(default)]
    pub problem: Option<String>,
    /// "pr": a GitHub pull request, read with `gh` (no browser); else a
    /// page in the background browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// When it was last read.
    #[serde(default)]
    pub last: Option<DateTime<Utc>>,
    /// Being read right now.
    #[serde(default)]
    pub checking: bool,
    /// Looked at since this launch: a result from before does not count
    /// (in memory, never read back from the file).
    #[serde(default, skip_deserializing)]
    pub fresh: bool,
    /// A Teams look failed while Teams was still connecting: tried again
    /// shortly, no problem told yet (in memory).
    #[serde(default, skip_deserializing)]
    pub retrying: bool,
    /// A goal the chat works on until a check says it is met (`awak goal`):
    /// `url` is its read-only check command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
}

/// What a goal's check looks for, and how far it got.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Goal {
    /// Text in the check's output when the goal is met ("success").
    pub done: String,
    /// Text when it is not, this time ("failure"); empty: any output without
    /// `done` that changed since the last wake counts as not met.
    #[serde(default)]
    pub failed: String,
    /// Rounds allowed (wake-ups to fix), then the user is told.
    pub rounds: u32,
    /// Rounds used.
    #[serde(default)]
    pub round: u32,
    /// The output that woke the chat last time (not a new result).
    #[serde(default)]
    pub last: String,
}

/// Since this launch, in memory: the watches looked at, those retrying, and
/// each Teams watch's failed looks in a row past the grace.
static LOOKED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
static RETRYING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
static FAILS: LazyLock<Mutex<HashMap<String, u32>>> = LazyLock::new(Default::default);

/// The header of what the extension read through Teams' message service.
const SERVICE: &str = "(from Teams' message service";

/// Failed Teams looks in a row (past the grace) before it is a problem.
const FAILS_TO_TELL: u32 = 2;
/// A Teams look that failed while connecting: tried again this soon.
const RETRY_SECS: i64 = 60;

/// Whether a failed Teams look is still within the grace: the first look
/// since launch, or the extension not connected yet just after launch.
fn grace(first: bool) -> bool {
    // (Tests run no extension: its launch window would cover them all.)
    first || (!cfg!(test) && crate::ext::connecting())
}

/// Where a chat's page watching stands (its dot: green, blue, red).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Looking {
    /// Reading a page right now.
    Checking,
    /// Signed in, waiting for the next look.
    Waiting,
    /// A page cannot be read (signed out, an error).
    Problem,
}

/// What a chat's page watches are doing, for the sidebar: "checked Teams
/// Activity, Slack Activity 15:20 · next 15:25", or what is wrong.
pub fn status_of(list: &[PageWatch], workspace: &str) -> Option<(String, Looking)> {
    let mine: Vec<&PageWatch> = list.iter().filter(|w| w.workspace == workspace).collect();
    if mine.is_empty() {
        return None;
    }
    let hm = |t: DateTime<Utc>| t.with_timezone(&chrono::Local).format("%H:%M").to_string();
    let teams = |w: &PageWatch| w.kind.is_none() && crate::browser::is_teams(&w.url);
    // Trying now wins over what went wrong before: it may be fine already.
    if let Some(w) = mine.iter().find(|w| w.checking) {
        if teams(w) && !w.fresh {
            return Some(("Connecting to Teams…".into(), Looking::Checking));
        }
        return Some((format!("Checking {} now…", w.name.strip_prefix(crate::ops::WATCH).unwrap_or(&w.name)), Looking::Checking));
    }
    if let Some(p) = mine.iter().find_map(|w| w.problem.clone()) {
        return Some((crate::app::shorten(&p, 120), Looking::Problem));
    }
    if mine.iter().any(|w| w.retrying) {
        return Some(("Connecting to Teams… (retrying)".into(), Looking::Waiting));
    }
    let names: Vec<&str> = mine.iter().map(|w| w.name.strip_prefix(crate::ops::WATCH).unwrap_or(&w.name)).collect();
    let last = mine.iter().filter_map(|w| w.last).max();
    let next = mine.iter().filter_map(|w| w.next).min();
    let what = crate::app::shorten(&names.join(", "), 60);
    Some((
        match (last, next) {
            (Some(l), Some(n)) => format!("Watching {what} · next check {} (last {})", hm(n), hm(l)),
            // Asked for (Check now).
            (Some(_), None) => format!("Watching {what} · checking soon"),
            _ => format!("Watching {what} · first check within a minute"),
        },
        Looking::Waiting,
    ))
}

/// When a chat's watched pages are looked at next ("15:25").
pub fn next_of(list: &[PageWatch], workspace: &str) -> Option<String> {
    let next = list.iter().filter(|w| w.workspace == workspace).filter_map(|w| w.next).min()?;
    Some(next.with_timezone(&chrono::Local).format("%H:%M").to_string())
}

/// Looks at a chat's watched pages at the next tick (Check now).
pub fn check_now(app: &Shared, workspace: &str) {
    change(app, |list| {
        for w in list.iter_mut().filter(|w| w.workspace == workspace) {
            w.next = None;
        }
    });
}

/// Lines remembered per page.
const SEEN_MAX: usize = 4000;

static LOCK: Mutex<()> = Mutex::new(());

fn path(app: &Shared) -> std::path::PathBuf {
    app.data.join("pagewatches.json")
}

pub fn load(app: &Shared) -> Vec<PageWatch> {
    let mut list: Vec<PageWatch> = std::fs::read_to_string(path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let (looked, retrying) = (LOOKED.lock().unwrap(), RETRYING.lock().unwrap());
    for w in &mut list {
        w.fresh = looked.contains(&w.id);
        w.retrying = retrying.contains(&w.id);
    }
    list
}

fn save(app: &Shared, list: &[PageWatch]) {
    if let Ok(s) = serde_json::to_string_pretty(list) {
        let tmp = path(app).with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(tmp, path(app));
        }
    }
}

fn change(app: &Shared, f: impl FnOnce(&mut Vec<PageWatch>)) {
    let _g = LOCK.lock().unwrap();
    let mut list = load(app);
    f(&mut list);
    save(app, &list);
    app.emit(crate::app::Out::Watches { list });
}

/// Adds a watch, or updates the one of that workspace and name.
pub fn set(app: &Shared, w: PageWatch) {
    change(app, |list| {
        match list.iter_mut().find(|x| x.workspace == w.workspace && x.name == w.name) {
            Some(x) => {
                // Same page: what was seen stays; the rest follows.
                if x.url != w.url {
                    x.seen.clear();
                    x.started = false;
                }
                x.url = w.url;
                x.prepare = w.prepare;
                x.prompt = w.prompt;
                if x.every != w.every {
                    x.next = None;
                }
                x.every = w.every;
            }
            None => list.push(w),
        }
    });
}

/// Removes watches: those of a workspace whose name passes `which`.
pub fn remove(app: &Shared, workspace: &str, which: impl Fn(&str) -> bool) -> usize {
    let mut n = 0;
    change(app, |list| {
        let before = list.len();
        list.retain(|x| !(x.workspace == workspace && which(&x.name)));
        n = before - list.len();
    });
    n
}

/// A new watch's id.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

/// A page's text as lines worth comparing: no times, dates, counters or
/// one-word labels that change on their own.
pub fn lines(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    for l in text.lines().skip(2) {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        let low = l.to_lowercase();
        let clock = l.chars().all(|c| c.is_ascii_digit() || " :./-,apmAPM".contains(c));
        let label = l.chars().count() < 4
            || matches!(low.as_str(), "today" | "yesterday" | "last read" | "new" | "edited" | "unread" | "now" | "just now")
            || low.ends_with(" ago")
            || low.ends_with(" is typing")
            || low.ends_with(" are typing")
            || low.starts_with("[awak:");
        if clock || label {
            continue;
        }
        if seen.insert(l.clone()) {
            out.push(l);
        }
    }
    out
}

/// The lines of `now` not seen before.
pub fn new_lines(seen: &[String], now: &[String]) -> Vec<String> {
    let known: HashSet<&String> = seen.iter().collect();
    now.iter().filter(|l| !known.contains(l)).cloned().collect()
}

/// What the chat is told: the new lines, then what to do.
fn message(w: &PageWatch, new: &[String]) -> String {
    let mut shown: Vec<String> = new.iter().take(80).map(|l| format!("> {}", crate::app::shorten(l, 400))).collect();
    if new.len() > 80 {
        shown.push(format!("> … and {} more lines", new.len() - 80));
    }
    // An agent's own watch is named after its link: the link says it.
    let what = if w.name.starts_with(crate::ops::WATCH) { w.url.clone() } else { format!("{} ({})", w.name, w.url) };
    let task = crate::review::slack_window(&w.prompt, w.last, Utc::now());
    format!("New at {what}, seen by awak without AI; these are the lines that were not there before:\n{}\n\n{}", shown.join("\n"), task)
}

/// The Teams tab's holder while a watch reads it.
const WATCHER: &str = "awak watch";

/// At launch: a look cut short (awak quit during it) is not still going on;
/// what went wrong last time is not known to be true now; Teams is looked
/// at straight away.
fn startup(app: &Shared) {
    change(app, |list| {
        for w in list.iter_mut() {
            w.checking = false;
            w.problem = None;
            if w.kind.is_none() && crate::browser::is_teams(&w.url) {
                w.next = None;
            }
        }
    });
}

pub async fn run(app: Shared) {
    startup(&app);
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    loop {
        tick.tick().await;
        let browser = app.settings().background_browser;
        let now = Utc::now();
        // Pages need the background browser; pull requests only gh.
        let due: Vec<PageWatch> = load(&app).into_iter().filter(|w| w.next.is_none_or(|n| n <= now) && (browser || w.kind.as_deref() == Some("pr"))).collect();
        for w in due {
            look(&app, &w).await;
        }
    }
}

/// One look at a watched page.
async fn look(app: &Shared, w: &PageWatch) {
    let id = w.id.clone();
    change(app, |list| {
        if let Some(x) = list.iter_mut().find(|x| x.id == id) {
            x.checking = true;
        }
    });
    // Teams: not while a chat is in the middle of something in its tab;
    // looked at again at the next tick instead.
    let teams = w.kind.is_none() && crate::browser::is_teams(&w.url);
    if teams && !crate::ext::try_take(WATCHER).await {
        change(app, |list| {
            if let Some(x) = list.iter_mut().find(|x| x.id == id) {
                x.checking = false;
            }
        });
        crate::browser::step(app, format!("{}: Teams is busy with a chat; looking again shortly", w.name));
        return;
    }
    // A goal: checked only while its chat is not at work on it.
    if w.kind.as_deref() == Some("goal") {
        goal_look(app, w).await;
        return;
    }
    let read = match w.kind.as_deref() {
        Some("pr") => pr_text(app, &w.url).await,
        Some("cmd") => cmd_text(app, w).await,
        _ => crate::browser::snapshot(app, &w.url, w.prepare.as_deref(), 20).await,
    };
    // A command watched until its output says something: nothing to tell
    // before; then once, and the watch ends.
    if w.kind.as_deref() == Some("cmd")
        && let Some(until) = w.prepare.as_deref().filter(|u| !u.is_empty())
        && let Ok(out) = &read
    {
        until_seen(app, w, until, out).await;
        return;
    }
    if teams {
        crate::ext::release(WATCHER);
    }
    judge(app, w, read, teams).await;
}

/// What a look found: what is new told (or kept), a problem told once, and
/// when to look next.
async fn judge(app: &Shared, w: &PageWatch, read: anyhow::Result<String>, teams: bool) {
    let next = Utc::now() + chrono::Duration::minutes(w.every.max(1).into());
    let id = w.id.clone();
    let first = LOOKED.lock().unwrap().insert(id.clone());
    let mut problem = match &read {
        Err(e) => Some(e.to_string()),
        Ok(t) if crate::browser::signed_out(t) => {
            // Where it ended up says why (a login page, an unsupported browser).
            let at = t.lines().nth(1).unwrap_or("").chars().take(90).collect::<String>();
            Some(format!("{}: not signed in (at {at}). Sign in to Teams in the pinned awak tab in Chrome", w.name))
        }
        // Read, but next to nothing there (still loading, or a blank page):
        // not "watching" in green while nothing is seen.
        Ok(t) if w.kind.is_none() && lines(t).len() < 2 => {
            Some(format!("{}: the page came back nearly empty (at {}). Teams may still be loading in the pinned awak tab in Chrome: Check now again", w.name, t.lines().nth(1).unwrap_or("").chars().take(90).collect::<String>()))
        }
        Ok(_) => None,
    };
    let failed = problem.is_some();
    // Teams just after launch (the extension waking, its tab loading cold),
    // or one failure on its own: tried again shortly, nothing told. A link
    // Teams never gave is a problem straight away.
    let mut retry = false;
    if teams && crate::browser::made_up_teams_link(&w.url).is_none() {
        let mut fails = FAILS.lock().unwrap();
        if failed {
            let n = if grace(first) { 0 } else { *fails.entry(id.clone()).and_modify(|n| *n += 1).or_insert(1) };
            if n < FAILS_TO_TELL {
                retry = true;
                problem = None;
            }
        } else {
            fails.remove(&id);
        }
    }
    if retry {
        RETRYING.lock().unwrap().insert(id.clone());
    } else {
        RETRYING.lock().unwrap().remove(&id);
    }
    if problem.is_some() && problem != w.problem {
        app.notify_urgent(Some(&w.workspace), format!("Cannot watch {}", w.name), problem.clone().unwrap_or_default());
    }
    let now_lines = read.ok().filter(|_| !failed).map(|t| lines(&t)).unwrap_or_default();
    crate::browser::step(app, "Comparing with the last check…");
    // Teams lines seen before its message service was read (page text, in
    // another shape): this look learns them again rather than telling every
    // item as new.
    let relearn = teams && w.started && !now_lines.is_empty() && !w.seen.iter().any(|l| l.contains(SERVICE));
    let started = w.started && !relearn;
    let fresh = if started { new_lines(&w.seen, &now_lines) } else { vec![] };
    // Told when the chat is free; meanwhile what is new waits.
    let mut waiting = w.waiting.clone();
    waiting.extend(fresh);
    let free = app.get(&w.workspace).map(|x| crate::ops::unstick(app, x)).is_some_and(|x| {
        !x.busy() && x.pending.is_empty() && x.moving_to.is_none() && !app.is_limited(x.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT))
    });
    let tell = free && !waiting.is_empty();
    let chat = app.get(&w.workspace).map(|x| x.name).unwrap_or_default();
    let name = w.name.strip_prefix(crate::ops::WATCH).unwrap_or(&w.name);
    crate::browser::step(
        app,
        match (&problem, waiting.len(), started) {
            _ if retry => "Connecting to Teams… (retrying)".to_string(),
            (Some(p), _, _) => crate::app::shorten(p, 120),
            (None, _, false) => format!("{name}: first look, {} lines learned", now_lines.len()),
            (None, 0, _) => format!("{name}: nothing new"),
            (None, n, _) if tell => format!("{name}: {n} new lines, waking {chat}"),
            (None, n, _) => format!("{name}: {n} new lines, waiting for {chat} to be free"),
        },
    );
    if tell && let Err(e) = crate::ops::deliver(app, &w.workspace, &message(w, &waiting), Some("awak watch")).await {
        tracing::warn!("page watch {}: {e:#}", w.name);
    }
    // Looked, and nothing to tell: a Claude turn saved.
    if !failed && started && !tell {
        let kind = match w.kind.as_deref() {
            Some("pr") => "pr",
            Some("cmd") => "cmd",
            _ if teams => "teams",
            _ => "page",
        };
        crate::savings::avoided(app, &w.workspace, kind);
    }
    let told_all = tell || waiting.is_empty();
    change(app, |list| {
        if let Some(x) = list.iter_mut().find(|x| x.id == id) {
            x.checking = false;
            if retry {
                x.next = Some(Utc::now() + chrono::Duration::seconds(RETRY_SECS));
            } else {
                x.next = Some(next);
                x.last = Some(Utc::now());
                x.problem = problem;
            }
            if relearn {
                x.seen.clear();
            }
            if !now_lines.is_empty() {
                let mut seen = std::mem::take(&mut x.seen);
                let new = new_lines(&seen, &now_lines);
                seen.extend(new);
                let over = seen.len().saturating_sub(SEEN_MAX);
                seen.drain(..over);
                x.seen = seen;
                x.started = true;
            }
            x.waiting = if tell { vec![] } else { waiting };
        }
    });
    // A followed PR merged or closed, and told: its watches end.
    if crate::ownpr::done(w, &now_lines) && told_all {
        let thread = crate::ownpr::thread_name(&w.url);
        remove(app, &w.workspace, |n| n == w.name || n == thread);
    }
    crate::ops::refresh_watching(app, &w.workspace);
}

/// A watched command's output (`awak watch --cmd`), run by awak in the
/// user's shell (its environment: CI tokens), in the chat's folder; only
/// commands that read (readonly::watchable), checked again here.
async fn cmd_text(app: &Shared, w: &PageWatch) -> anyhow::Result<String> {
    if !crate::readonly::watchable(&w.url) {
        anyhow::bail!("not a read-only command, so awak does not run it: {}", w.url);
    }
    let cwd = app.get(&w.workspace).map(|x| x.cwd).unwrap_or_else(|| ".".into());
    let shell = std::env::var("SHELL").ok().filter(|s| s.ends_with("zsh") || s.ends_with("bash"));
    let mut c = match &shell {
        Some(sh) => {
            let mut c = tokio::process::Command::new(sh);
            c.args(["-ic", &w.url]);
            c
        }
        None => {
            let mut c = tokio::process::Command::new("sh");
            c.args(["-c", &w.url]);
            c
        }
    };
    c.current_dir(crate::ops::expand(&cwd)).env("PATH", &app.path).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(90), c.output()).await.map_err(|_| anyhow::anyhow!("the command took over 90 s"))??;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok(crate::app::shorten(text.trim(), 20_000))
}

/// One check of a goal (`awak goal`), without AI, while its chat is free:
/// met → the chat wraps up once, the user hears, the goal ends; not met,
/// with a result not seen before → the chat works on it (a round), up to
/// its rounds, then the user is told and the goal ends; else (still
/// running) nothing.
async fn goal_look(app: &Shared, w: &PageWatch) {
    let id = w.id.clone();
    let Some(mut g) = w.goal.clone() else { return };
    let busy = app.get(&w.workspace).is_none_or(|x| x.busy() || !x.pending.is_empty() || x.moving_to.is_some());
    let next = Utc::now() + chrono::Duration::minutes(w.every.max(1).into());
    let set_next = |problem: Option<String>, g: Option<Goal>| {
        change(app, |list| {
            if let Some(x) = list.iter_mut().find(|x| x.id == id) {
                x.checking = false;
                x.next = Some(next);
                x.last = Some(Utc::now());
                x.problem = problem;
                if let Some(g) = g {
                    x.goal = Some(g);
                }
            }
        });
    };
    if busy {
        set_next(None, None);
        return;
    }
    let out = match cmd_text(app, w).await {
        Ok(o) => o,
        Err(e) => return set_next(Some(e.to_string()), None),
    };
    let goal = w.prompt.clone();
    let tail = |o: &str| o.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
    let name = app.get(&w.workspace).map(|x| x.name).unwrap_or_default();
    if out.contains(&g.done) {
        let msg = format!("Goal met: {goal}. awak's check (`{}`) now shows \"{}\":\n{}\n\nWrap up: tell the user in a few lines what it took.", w.url, g.done, tail(&out));
        if let Err(e) = crate::ops::deliver(app, &w.workspace, &msg, Some("awak goal")).await {
            tracing::warn!("goal {}: {e:#}", w.name);
        }
        app.notify(Some(&w.workspace), format!("{name}: goal met"), goal.clone());
        remove(app, &w.workspace, |n| n == w.name);
        crate::ops::refresh_watching(app, &w.workspace);
        return;
    }
    let failed = if g.failed.is_empty() { true } else { out.contains(&g.failed) };
    if !failed || out == g.last {
        // Still running, or the result it already worked on.
        crate::savings::avoided(app, &w.workspace, "cmd");
        return set_next(None, None);
    }
    if g.round >= g.rounds {
        app.notify_urgent(Some(&w.workspace), format!("{name}: goal not met after {} rounds", g.rounds), goal.clone());
        app.record(&w.workspace, serde_json::json!({"type": "awak_note", "text": format!("Goal not met after {} rounds, so awak stopped: {goal}. The last check:\n{}", g.rounds, tail(&out))}));
        remove(app, &w.workspace, |n| n == w.name);
        crate::ops::refresh_watching(app, &w.workspace);
        return;
    }
    g.round += 1;
    g.last = out.clone();
    let msg = format!(
        "Goal not met yet (round {} of {}): {goal}. awak's check (`{}`) shows:\n{}\n\nFind why, fix it and push (or whatever it takes), then end your turn: awak checks again by itself, without AI, and wakes you only with a new result. If it cannot be done, say why and run `awak goal --stop`.",
        g.round,
        g.rounds,
        w.url,
        tail(&out)
    );
    set_next(None, Some(g));
    if let Err(e) = crate::ops::deliver(app, &w.workspace, &msg, Some("awak goal")).await {
        tracing::warn!("goal {}: {e:#}", w.name);
    }
}

/// A command watched until its output contains `until`: not there yet, the
/// next look is set; there, the chat hears it once and the watch ends.
async fn until_seen(app: &Shared, w: &PageWatch, until: &str, out: &str) {
    let id = w.id.clone();
    if !out.contains(until) {
        let next = Utc::now() + chrono::Duration::minutes(w.every.max(1).into());
        crate::savings::avoided(app, &w.workspace, "cmd");
        change(app, |list| {
            if let Some(x) = list.iter_mut().find(|x| x.id == id) {
                x.checking = false;
                x.next = Some(next);
                x.last = Some(Utc::now());
                x.problem = None;
                x.started = true;
            }
        });
        crate::browser::step(app, format!("{}: not yet", w.name.strip_prefix(crate::ops::WATCH).unwrap_or(&w.name)));
        return;
    }
    let tail: Vec<&str> = out.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect();
    let msg = format!(
        "awak ran `{}` without AI, and its output now contains \"{until}\":\n{}\n\n{}",
        w.url,
        tail.iter().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n"),
        w.prompt
    );
    if let Err(e) = crate::ops::deliver(app, &w.workspace, &msg, Some("awak watch")).await {
        tracing::warn!("watch {}: {e:#}", w.name);
    }
    remove(app, &w.workspace, |n| n == w.name);
    crate::ops::refresh_watching(app, &w.workspace);
}

/// A pull request as lines (with `gh`, no AI): its state, head commit,
/// reviews, comments and review comments, each a line; a change in any is
/// a new line.
async fn pr_text(app: &Shared, url: &str) -> anyhow::Result<String> {
    let gh = |args: Vec<String>| {
        let mut c = tokio::process::Command::new("gh");
        c.args(args).env("PATH", &app.path).kill_on_drop(true);
        async move {
            let out = tokio::time::timeout(Duration::from_secs(60), c.output()).await??;
            if !out.status.success() {
                anyhow::bail!("gh: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            anyhow::Ok(serde_json::from_slice::<serde_json::Value>(&out.stdout)?)
        }
    };
    let (repo, number) = crate::review::parse_pr(url).ok_or_else(|| anyhow::anyhow!("not a GitHub pull request link: {url}"))?;
    let pr = gh(vec!["pr".into(), "view".into(), url.into(), "--json".into(), "state,headRefOid,reviewDecision,mergeable,comments,reviews".into()]).await?;
    let inline = gh(vec!["api".into(), format!("repos/{repo}/pulls/{number}/comments?per_page=100")]).await.unwrap_or_default();
    let one = |s: &str| crate::app::shorten(&s.split_whitespace().collect::<Vec<_>>().join(" "), 300);
    let mut out = vec![
        String::new(),
        url.to_string(),
        format!("State: {}", pr["state"].as_str().unwrap_or("")),
        format!("Head commit: {}", pr["headRefOid"].as_str().unwrap_or("")),
        format!("Review decision: {}", pr["reviewDecision"].as_str().unwrap_or("none")),
        format!("Mergeable: {}", pr["mergeable"].as_str().unwrap_or("")),
    ];
    for c in pr["comments"].as_array().into_iter().flatten() {
        out.push(format!("Comment by {}: {}", c["author"]["login"].as_str().unwrap_or("?"), one(c["body"].as_str().unwrap_or(""))));
    }
    for r in pr["reviews"].as_array().into_iter().flatten() {
        out.push(format!("Review by {} ({}): {}", r["author"]["login"].as_str().unwrap_or("?"), r["state"].as_str().unwrap_or(""), one(r["body"].as_str().unwrap_or(""))));
    }
    for c in inline.as_array().into_iter().flatten() {
        out.push(format!("Review comment by {} on {}: {}", c["user"]["login"].as_str().unwrap_or("?"), c["path"].as_str().unwrap_or(""), one(c["body"].as_str().unwrap_or(""))));
    }
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_lines_wake() {
        let before = lines("Activity\nhttps://teams.microsoft.com/v2/\n\nToday\n10.21\nPriya S mentioned you in ci-builds\nHi Sam, can we plan all 4 repos together?\n2m ago\nEdited");
        assert_eq!(before, ["Priya S mentioned you in ci-builds", "Hi Sam, can we plan all 4 repos together?"], "no times or labels");
        let after = lines("Activity\nhttps://teams.microsoft.com/v2/\n\nToday\n10.40\nLee replied: PR 617 merged\nPriya S mentioned you in ci-builds\nHi Sam, can we plan all 4 repos together?\n1m ago");
        assert_eq!(new_lines(&before, &after), ["Lee replied: PR 617 merged"]);
        assert!(new_lines(&after, &after).is_empty(), "unchanged: nothing, so no AI");
    }

    /// A PR watch end to end, with a fake gh: the first look learns the PR,
    /// a new comment wakes the chat with that line, nothing new wakes nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pr_watch_wakes_only_on_a_change() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir().join(format!("awak-prwatch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        // gh: the PR as a file says; its review comments: none.
        let pr = dir.join("pr.json");
        std::fs::write(&pr, r#"{"state":"OPEN","headRefOid":"abc","reviewDecision":"CHANGES_REQUESTED","mergeable":"MERGEABLE","comments":[],"reviews":[]}"#).unwrap();
        let gh = dir.join("bin/gh");
        std::fs::write(&gh, format!("#!/bin/sh\nif [ \"$1\" = api ]; then echo '[]'; else cat '{}'; fi\n", pr.display())).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Claude: what it is sent, kept.
        let got = dir.join("got.txt");
        let claude = dir.join("claude");
        std::fs::write(&claude, format!("#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}'; done\n", got.display())).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude.display().to_string(), path).unwrap());
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("pr".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        crate::ops::watch_pr(&app, "pr", "https://github.com/o/r/pull/7", 5, "Re-review when the author pushes.").unwrap();
        let first = load(&app).into_iter().next().unwrap();
        look(&app, &first).await;
        let learned = load(&app).into_iter().next().unwrap();
        assert!(learned.started && learned.problem.is_none() && learned.seen.iter().any(|l| l == "State: OPEN"), "{:?}", learned.seen);
        assert!(!got.exists(), "the first look only learns");
        look(&app, &learned).await;
        assert!(!got.exists(), "nothing new: no Claude turn");
        std::fs::write(&pr, r#"{"state":"OPEN","headRefOid":"def","reviewDecision":"CHANGES_REQUESTED","mergeable":"MERGEABLE","comments":[{"author":{"login":"lee"},"body":"Fixed, please check"}],"reviews":[]}"#).unwrap();
        let again = load(&app).into_iter().next().unwrap();
        look(&app, &again).await;
        for _ in 0..200 {
            // A whole line: the file is there before it is written to.
            if std::fs::read_to_string(&got).is_ok_and(|t| t.ends_with('\n')) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let sent = std::fs::read_to_string(&got).unwrap();
        assert!(sent.contains("Head commit: def") && sent.contains("Comment by lee: Fixed, please check") && sent.contains("Re-review when the author pushes."), "{sent}");
        assert!(!sent.contains("Review decision"), "only what changed");
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sidebar_says_where_it_stands() {
        let w = |name: &str, checking: bool, problem: Option<&str>, last: bool| PageWatch {
            id: name.into(), workspace: "inbox".into(), name: name.into(), url: "https://teams.microsoft.com/v2/".into(), prepare: None,
            prompt: String::new(), every: 5, next: Some(Utc::now() + chrono::Duration::minutes(5)), seen: vec![], started: true,
            waiting: vec![], problem: problem.map(str::to_string), kind: None, last: last.then(Utc::now), checking, fresh: true, retrying: false, goal: None,
        };
        assert_eq!(status_of(&[], "inbox"), None);
        let (line, s) = status_of(&[w("Teams Activity", false, None, true), w("Slack Activity", false, None, true)], "inbox").unwrap();
        assert_eq!(s, Looking::Waiting);
        assert!(line.starts_with("Watching Teams Activity, Slack Activity · next check ") && line.contains("(last "), "{line}");
        let (line, s) = status_of(&[w("Teams Activity", true, None, true)], "inbox").unwrap();
        assert_eq!((line.as_str(), s), ("Checking Teams Activity now…", Looking::Checking));
        // Checking wins over an old problem; the first look of a launch is "connecting".
        let (line, s) = status_of(&[w("Teams Activity", true, Some("Teams does not finish loading"), true)], "inbox").unwrap();
        assert_eq!((line.as_str(), s), ("Checking Teams Activity now…", Looking::Checking));
        let mut cold = w("Teams Activity", true, Some("Teams does not finish loading"), false);
        cold.fresh = false;
        assert_eq!(status_of(&[cold], "inbox").unwrap(), ("Connecting to Teams…".to_string(), Looking::Checking));
        let (line, s) = status_of(&[w("Slack Activity", false, Some("Slack Activity is not signed in in the background browser"), true)], "inbox").unwrap();
        assert_eq!(s, Looking::Problem);
        assert!(line.contains("not signed in"));
    }

    /// Just after launch Teams says "connecting", never last run's error;
    /// a failed look is tried again quietly, and only failures in a row
    /// past the grace are a problem, told once.
    #[tokio::test(flavor = "multi_thread")]
    async fn teams_is_connecting_until_it_really_failed() {
        let dir = crate::test_dir().join(format!("awak-teamsgrace-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "true".into(), std::env::var("PATH").unwrap()).unwrap());
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("inbox".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        let id = format!("grace-{}", std::process::id());
        set(&app, PageWatch {
            id: id.clone(), workspace: w.id.clone(), name: "Teams Activity".into(), url: "https://teams.microsoft.com/v2/".into(), prepare: None,
            prompt: "Handle it.".into(), every: 5, next: Some(Utc::now() + chrono::Duration::minutes(5)), seen: vec!["Lee: hi".into()], started: true,
            waiting: vec![], problem: Some("Teams does not finish loading (last run)".into()), kind: None, last: Some(Utc::now()), checking: false, fresh: false, retrying: false, goal: None,
        });
        // Last run's error, saved: cleared at launch, and Teams is due now.
        startup(&app);
        let mine = || load(&app).into_iter().find(|x| x.id == id).unwrap();
        assert!(mine().problem.is_none() && mine().next.is_none() && !mine().fresh, "{:?}", mine());
        let mut bus = app.tx.subscribe();
        let urgent = |bus: &mut tokio::sync::broadcast::Receiver<crate::app::Out>| {
            let mut n = 0;
            while let Ok(o) = bus.try_recv() {
                if let crate::app::Out::Notify { urgent: true, .. } = o {
                    n += 1;
                }
            }
            n
        };
        let fail = || anyhow::anyhow!("the Teams tab did not answer");
        // The first look of this launch fails: retried soon, nothing told.
        judge(&app, &mine(), Err(fail()), true).await;
        let x = mine();
        assert!(x.problem.is_none() && x.retrying && x.fresh && x.next.is_some_and(|n| n < Utc::now() + chrono::Duration::seconds(90)), "{x:?}");
        assert_eq!(status_of(std::slice::from_ref(&x), &w.id).unwrap(), ("Connecting to Teams… (retrying)".to_string(), Looking::Waiting));
        assert_eq!(urgent(&mut bus), 0, "no notification for a first failure");
        // Past the grace: one failure alone is still retried.
        judge(&app, &mine(), Err(fail()), true).await;
        assert!(mine().problem.is_none() && mine().retrying && urgent(&mut bus) == 0, "{:?}", mine());
        // Two in a row: a problem, told once.
        judge(&app, &mine(), Err(fail()), true).await;
        let x = mine();
        assert!(x.problem.as_deref() == Some("the Teams tab did not answer") && !x.retrying, "{x:?}");
        assert_eq!(status_of(std::slice::from_ref(&x), &w.id).unwrap().1, Looking::Problem);
        assert_eq!(urgent(&mut bus), 1);
        // Trying again wins over the problem.
        let mut c = x.clone();
        c.checking = true;
        assert_eq!(status_of(&[c], &w.id).unwrap(), ("Checking Teams Activity now…".to_string(), Looking::Checking));
        // A good look clears it all.
        judge(&app, &mine(), Ok("Activity | Microsoft Teams\nhttps://teams.microsoft.com/v2/\nLee: hi\nKim: done".into()), true).await;
        let x = mine();
        assert!(x.problem.is_none() && !x.retrying && x.fresh, "{x:?}");
        assert!(!FAILS.lock().unwrap().contains_key(&id));
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Teams watch that saw only page text before: its first look through
    /// the message service learns, and tells nothing as new.
    #[tokio::test(flavor = "multi_thread")]
    async fn teams_lines_from_the_page_are_learned_again() {
        let dir = crate::test_dir().join(format!("awak-relearn-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let got = dir.join("got.txt");
        let claude = dir.join("claude");
        std::fs::write(&claude, format!("#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}'; done\n", got.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("inbox".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        let id = format!("relearn-{}", std::process::id());
        set(&app, PageWatch {
            id: id.clone(), workspace: w.id.clone(), name: "Teams Activity".into(), url: "https://teams.microsoft.com/v2/".into(), prepare: None,
            prompt: "Handle it.".into(), every: 5, next: None, seen: vec!["Lee mentioned you in Release thread".into(), "Almost there…".into()], started: true,
            waiting: vec![], problem: None, kind: None, last: None, checking: false, fresh: false, retrying: false, goal: None,
        });
        let mine = || load(&app).into_iter().find(|x| x.id == id).unwrap();
        let api = "Activity\nhttps://teams.microsoft.com/v2/\nActivity (from Teams' message service)\n2026-12-04T11:19:00Z Lee (mention) in ci-builds: review PR 241? — link: https://teams.microsoft.com/l/message/19%3Aci%40thread.tacv2/1?parentMessageId=1";
        judge(&app, &mine(), Ok(api.into()), true).await;
        let x = mine();
        assert!(x.waiting.is_empty() && !x.seen.iter().any(|l| l.contains("Almost there")) && x.seen.iter().any(|l| l.contains("— link:")), "{x:?}");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!got.exists(), "nothing told as new");
        // From then on, a new item is new.
        judge(&app, &mine(), Ok(format!("{api}\n2026-12-04T11:30:00Z Kim (reply) in ci-builds: done — link: https://teams.microsoft.com/l/message/19%3Aci%40thread.tacv2/2?parentMessageId=1")), true).await;
        for _ in 0..200 {
            // A whole line: the file is there before it is written to.
            if std::fs::read_to_string(&got).is_ok_and(|t| t.ends_with('\n')) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let sent = std::fs::read_to_string(&got).unwrap_or_default();
        assert!(sent.contains("Kim (reply)") && !sent.contains("Lee (mention)"), "{sent}");
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A build watched with a command until it says so: silent before,
    /// then the chat hears it once and the watch ends. A command that writes
    /// is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_is_watched_until_it_says_done() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir().join(format!("awak-cmdwatch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let got = dir.join("got.txt");
        let claude = dir.join("claude");
        std::fs::write(&claude, format!("#!/bin/sh\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> '{}'; echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}'; done\n", got.display())).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("ci".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        assert!(crate::ops::watch_cmd(&app, "ci", "rm -rf build", "", 2, "").is_err(), "writes: refused");
        let status = dir.join("status.json");
        std::fs::write(&status, "{\"building\":true,\"result\":null}").unwrap();
        crate::ops::watch_cmd(&app, "ci", &format!("cat {}", status.display()), "SUCCESS", 2, "Summarize build #4.").unwrap();
        let mine = || load(&app).into_iter().find(|x| x.kind.as_deref() == Some("cmd"));
        look(&app, &mine().unwrap()).await;
        assert!(mine().is_some_and(|x| x.next.is_some()) && !got.exists(), "still building: nothing told");
        std::fs::write(&status, "{\"building\":false,\"result\":\"SUCCESS\"}").unwrap();
        look(&app, &mine().unwrap()).await;
        // The whole message: it arrives a line at a time.
        for _ in 0..200 {
            if std::fs::read_to_string(&got).is_ok_and(|s| s.contains("Summarize build #4.")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let sent = std::fs::read_to_string(&got).unwrap();
        assert!(sent.contains("now contains \\\"SUCCESS\\\"") || sent.contains("now contains"), "{sent}");
        assert!(sent.contains("Summarize build #4.") && sent.contains("SUCCESS"), "{sent}");
        assert!(mine().is_none(), "the watch ends once told");
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A goal: still running → nothing; a new failing result → a round;
    /// the same result again → nothing; past its rounds → the user is told
    /// and it ends; met → the chat wraps up once and it ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_goal_is_worked_on_until_it_holds() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir().join(format!("awak-goal-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let got = dir.join("got.txt");
        let claude = dir.join("claude");
        std::fs::write(&claude, format!("#!/bin/sh\nwhile IFS= read -r line; do sleep 0.2; printf '%s\\n' \"$line\" >> '{}'; echo '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ok\",\"is_error\":false}}'; done\n", got.display())).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), claude.display().to_string(), std::env::var("PATH").unwrap()).unwrap());
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("fix".into()), cwd: dir.join("work").display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() }).await.unwrap();
        let status = dir.join("ci.txt");
        let ask = |rounds| crate::ops::GoalAsk { what: "CI on fix is green".into(), check: format!("cat {}", status.display()), done: "success".into(), failed: "failure".into(), rounds: Some(rounds), every: Some(3), stop: false };
        assert!(crate::ops::goal(&app, "fix", crate::ops::GoalAsk { check: "git push".into(), ..ask(2) }).is_err(), "a check that writes");
        crate::ops::goal(&app, "fix", ask(2)).unwrap();
        let goal = || load(&app).into_iter().find(|x| x.kind.as_deref() == Some("goal"));
        let sent = || std::fs::read_to_string(&got).unwrap_or_default();
        let settle = || async {
            for _ in 0..400 {
                if app.get(&w.id).is_some_and(|x| !x.busy()) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        };
        std::fs::write(&status, "run 1: in_progress").unwrap();
        look(&app, &goal().unwrap()).await;
        assert!(sent().is_empty(), "still running");
        std::fs::write(&status, "run 1: failure (tests)").unwrap();
        look(&app, &goal().unwrap()).await;
        settle().await;
        assert!(sent().contains("Goal not met yet (round 1 of 2)") && sent().contains("run 1: failure"), "{}", sent());
        look(&app, &goal().unwrap()).await;
        settle().await;
        assert_eq!(sent().matches("Goal not met yet").count(), 1, "the same result: not again");
        std::fs::write(&status, "run 2: failure (lint)").unwrap();
        look(&app, &goal().unwrap()).await;
        settle().await;
        assert!(sent().contains("round 2 of 2"));
        std::fs::write(&status, "run 3: failure (lint)").unwrap();
        look(&app, &goal().unwrap()).await;
        settle().await;
        assert!(goal().is_none() && sent().matches("Goal not met yet").count() == 2, "past its rounds: ended, not woken");
        let log = std::fs::read_to_string(app.log_path(&w.id)).unwrap_or_default();
        assert!(log.contains("Goal not met after 2 rounds"));
        // Met: the chat hears once, and it ends.
        crate::ops::goal(&app, "fix", ask(5)).unwrap();
        std::fs::write(&status, "run 4: success").unwrap();
        look(&app, &goal().unwrap()).await;
        settle().await;
        assert!(sent().contains("Goal met: CI on fix is green") && goal().is_none(), "{}", sent());
        assert_eq!(crate::ops::goal(&app, "fix", crate::ops::GoalAsk { stop: true, ..Default::default() }).unwrap(), "No goal to end.");
        crate::chat::stop(&app, &w.id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_message_has_the_lines_and_the_task() {
        let w = PageWatch { id: "a".into(), workspace: "w".into(), name: "Teams Activity".into(), url: "https://teams.microsoft.com/v2/".into(), prepare: None, prompt: "Handle it.".into(), every: 5, next: None, seen: vec![], started: true, waiting: vec![], problem: None, kind: None, last: None, checking: false, fresh: false, retrying: false, goal: None };
        let m = message(&w, &["Lee replied: PR 617 merged".into()]);
        assert!(m.contains("> Lee replied: PR 617 merged") && m.ends_with("Handle it.") && m.contains("without AI"));
    }
}
