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
with `awak watch --pr <pull request link>` or `awak watch --page <thread or page link>` and what to do when it changes. \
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
            // Still checking from last time: this check is skipped, not queued.
            // At its account's usage limit: skipped too, not piled up.
            if (s.name == crate::review::INBOX_SCHEDULE || s.name == crate::review::SLACK_SCHEDULE || s.name.starts_with(crate::ops::WATCH))
                && app.get(&s.workspace).is_some_and(|w| {
                    matches!(w.status, crate::app::Status::Working | crate::app::Status::Waiting)
                        || !w.pending.is_empty()
                        || app.is_limited(w.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT))
                })
            {
                continue;
            }
            // A timed watch wakes Claude every time (tokens): what can be
            // watched without AI is moved over by the agent itself.
            let prompt = prompt_of(&s);
            let res = crate::ops::deliver(&app, &s.workspace, &prompt, Some(&format!("schedule {}", s.name))).await;
            let err = res.err().map(|e| e.to_string());
            if let Some(e) = &err {
                tracing::warn!("schedule {}: {e}", s.name);
            }
            app.schedules.lock().unwrap().iter_mut().filter(|x| x.id == s.id).for_each(|x| x.last_error = err.clone());
            crate::ops::refresh_watching(&app, &s.workspace);
        }
        app.save_schedules();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timed_watch_is_told_to_watch_without_ai() {
        let s = |name: &str| Schedule { id: "a".into(), name: name.into(), cron: "*/10 * * * *".into(), workspace: "w".into(), prompt: "Check PR #7".into(), enabled: true, last_run: None, next_run: None, last_error: None };
        let watch = prompt_of(&s("watch: Check PR #7"));
        assert!(watch.starts_with("Check PR #7") && watch.contains("awak watch --pr") && watch.contains("awak watch --page") && watch.contains("never tabs"));
        assert_eq!(prompt_of(&s("morning check")), "Check PR #7", "the user's own schedules as they are");
    }
}
