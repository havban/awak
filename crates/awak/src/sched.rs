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
            if (s.name == crate::review::INBOX_SCHEDULE || s.name.starts_with(crate::ops::WATCH))
                && app.get(&s.workspace).is_some_and(|w| {
                    matches!(w.status, crate::app::Status::Working | crate::app::Status::Waiting)
                        || !w.pending.is_empty()
                        || app.is_limited(w.account.as_deref().unwrap_or(crate::app::DEFAULT_ACCOUNT))
                })
            {
                continue;
            }
            let res = crate::ops::deliver(&app, &s.workspace, &s.prompt, Some(&format!("schedule {}", s.name))).await;
            let err = res.err().map(|e| e.to_string());
            if let Some(e) = &err {
                tracing::warn!("schedule {}: {e}", s.name);
            }
            app.schedules.lock().unwrap().iter_mut().filter(|x| x.id == s.id).for_each(|x| x.last_error = err.clone());
        }
        app.save_schedules();
    }
}
