//! Scheduled prompts: send a prompt to a workspace on a cron schedule.

use chrono::{DateTime, Local, Utc};
use croner::Cron;
use serde::{Deserialize, Serialize};

use crate::app::Shared;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    /// Five-field cron expression in the server's local time zone.
    pub cron: String,
    pub workspace: String,
    pub prompt: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_run: Option<DateTime<Utc>>,
    #[serde(default)]
    pub next_run: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Due, but held back since then (its chat busy): tried again each
    /// minute, and the user told once it has been long.
    #[serde(default)]
    pub held_since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub held_told: bool,
}

/// Held back this long: the user is told.
const HELD_TELL: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// Why a check cannot go to its chat now (None: it can). A chat waiting
/// for a message (`awak wait`) is free: the check may be that message.
fn held(app: &Shared, s: &Schedule) -> Option<&'static str> {
    if !(s.name == crate::review::INBOX_SCHEDULE || s.name == crate::review::SLACK_SCHEDULE || s.name.starts_with(crate::ops::WATCH)) {
        return None;
    }
    let w = crate::ops::unstick(app, app.get(&s.workspace)?);
    if w.status == crate::app::Status::Waiting {
        Some("waiting for your answer")
    } else if w.busy() {
        Some("busy with a turn")
    } else if !w.pending.is_empty() {
        Some("busy with queued messages")
    } else if app.is_limited(w.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT)) {
        Some("at its usage limit")
    } else {
        None
    }
}

/// A cron expression in words where it is a plain interval ("every 5 min").
pub fn every(expr: &str) -> String {
    let f: Vec<&str> = expr.split_whitespace().collect();
    match f.as_slice() {
        [m, "*", "*", "*", "*"] if m.starts_with("*/") => format!("every {} min", &m[2..]),
        ["0", h, "*", "*", "*"] if h.starts_with("*/") => format!("every {} h", &h[2..]),
        ["0", "*", "*", "*", "*"] => "every hour".into(),
        _ => expr.to_string(),
    }
}

pub fn parse(expr: &str) -> anyhow::Result<Cron> {
    Cron::new(expr).parse().map_err(|e| anyhow::anyhow!("bad cron expression: {e}"))
}

pub fn next_after(expr: &str, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let c = parse(expr).ok()?;
    c.find_next_occurrence(&after.with_timezone(&Local), false).ok().map(|d| d.with_timezone(&Utc))
}

/// Added to a timed watch's check: how to watch without AI instead.
const WATCH_NOTE: &str = "(From awak: this watch wakes you on a timer, a Claude turn each time. If what it checks is a GitHub \
pull request, a Slack or Teams thread or a web page, switch it now: run `awak watch --stop`, then set one watch per thing \
with `awak watch --pr <pull request link>`, `awak watch --page <thread or page link>` or, for a build or CI run, `awak watch --cmd \"<read-only status command>\" --until \"<text when done>\"`, and what to do when it changes. \
awak then checks them itself, without AI, and wakes you only when something changed. For Teams and Slack use awak's \
background browser tools, never tabs or scripts in the user's own Chrome. Keep a timed watch only for what neither covers.)";

/// What a schedule sends: its prompt, and for a timed watch how to watch
/// without AI instead.
fn prompt_of(s: &Schedule) -> String {
    if s.name.starts_with(crate::ops::WATCH) { format!("{}\n\n{}", s.prompt, WATCH_NOTE) } else { s.prompt.clone() }
}

pub async fn run(app: Shared) {
    {
        let mut list = app.schedules.lock().unwrap();
        for s in list.iter_mut() {
            s.next_run = next_after(&s.cron, Utc::now());
        }
    }
    app.save_schedules();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(15));
    loop {
        tick.tick().await;
        let now = Utc::now();
        let due: Vec<Schedule> = {
            let mut list = app.schedules.lock().unwrap();
            let mut due = vec![];
            for s in list.iter_mut() {
                if s.enabled && s.next_run.is_some_and(|n| n <= now) {
                    due.push(s.clone());
                    s.last_run = Some(now);
                    s.next_run = next_after(&s.cron, now);
                }
            }
            due
        };
        if due.is_empty() {
            continue;
        }
        for s in due {
            // Its chat is busy (still checking from last time, a turn, waiting
            // for the user, at its usage limit): not queued, but tried again
            // in a minute rather than at the next due time, and said why.
            if let Some(why) = held(&app, &s) {
                let mut tell = None;
                for x in app.schedules.lock().unwrap().iter_mut().filter(|x| x.id == s.id) {
                    x.next_run = Some(now + chrono::TimeDelta::minutes(1));
                    x.last_error = Some(format!("held: its chat is {why}"));
                    let since = *x.held_since.get_or_insert(now);
                    if !x.held_told && now - since > HELD_TELL && why != "at its usage limit" {
                        x.held_told = true;
                        tell = Some(since);
                    }
                }
                if let Some(since) = tell {
                    let chat = app.get(&s.workspace).map(|w| w.name).unwrap_or_default();
                    app.notify_urgent(
                        Some(&s.workspace),
                        format!("{} is held back", s.name),
                        format!("{chat} has been {why} since {}; the check runs as soon as it is free.", since.with_timezone(&Local).format("%H:%M")),
                    );
                }
                continue;
            }
            // A timed watch wakes Claude every time (tokens): what can be
            // watched without AI is moved over by the agent itself.
            let prompt = crate::review::slack_window(&prompt_of(&s), s.last_run, Utc::now());
            let res = crate::ops::deliver(&app, &s.workspace, &prompt, Some(&format!("schedule {}", s.name))).await;
            let err = res.err().map(|e| e.to_string());
            if let Some(e) = &err {
                tracing::warn!("schedule {}: {e}", s.name);
            }
            app.schedules.lock().unwrap().iter_mut().filter(|x| x.id == s.id).for_each(|x| {
                x.last_error = err.clone();
                x.held_since = None;
                x.held_told = false;
            });
            crate::ops::refresh_watching(&app, &s.workspace);
        }
        app.save_schedules();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inbox ran `awak wait` and shows as working ("Waiting for …"):
    /// its Slack check and watches still go to it (they are what it waits
    /// for); in a turn, or waiting for the user, they are held.
    #[test]
    fn a_chat_waiting_for_a_message_still_gets_its_checks() {
        let dir = crate::test_dir().join(format!("awak-sched-held-{}", std::process::id()));
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let w: crate::app::Workspace = serde_json::from_value(serde_json::json!({
            "id": "in1", "name": "inbox", "cwd": "/tmp", "kind": "terminal", "permission_mode": "auto",
            "status": "working", "created_at": Utc::now(), "updated_at": Utc::now(), "waiting_for": "the review watch"
        }))
        .unwrap();
        app.workspaces.lock().unwrap().push(w);
        let check = Schedule { id: "s".into(), name: crate::review::SLACK_SCHEDULE.into(), cron: "*/5 * * * *".into(), workspace: "in1".into(), prompt: "check".into(), enabled: true, last_run: None, next_run: None, last_error: None, held_since: None, held_told: false };
        assert_eq!(held(&app, &check), None, "waiting for a message: free");
        app.update("in1", |w| w.waiting_for = None);
        assert_eq!(held(&app, &check), Some("busy with a turn"));
        app.update("in1", |w| w.status = crate::app::Status::Waiting);
        assert_eq!(held(&app, &check), Some("waiting for your answer"));
        // A prompt (typed on the phone) ends the wait, so the turn's end
        // is the end and the chat goes idle.
        app.update("in1", |w| {
            w.status = crate::app::Status::Idle;
            w.waiting_for = Some("x".into());
        });
        crate::ops::hook(&app, "in1", "prompt", &serde_json::json!({"prompt": "check slack"})).unwrap();
        assert_eq!(app.get("in1").unwrap().waiting_for, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_timed_watch_is_told_to_watch_without_ai() {
        let s = |name: &str| Schedule { id: "a".into(), name: name.into(), cron: "*/10 * * * *".into(), workspace: "w".into(), prompt: "Check PR #7".into(), enabled: true, last_run: None, next_run: None, last_error: None, held_since: None, held_told: false };
        let watch = prompt_of(&s("watch: Check PR #7"));
        assert!(watch.starts_with("Check PR #7") && watch.contains("awak watch --pr") && watch.contains("awak watch --page") && watch.contains("never tabs"));
        assert_eq!(prompt_of(&s("morning check")), "Check PR #7", "the user's own schedules as they are");
    }
}
