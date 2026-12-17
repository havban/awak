//! Scheduled prompts: send a prompt to a workspace on a cron schedule.

use chrono::{DateTime, Local, Utc};
use croner::Cron;
use serde::{Deserialize, Serialize};

use serde_json::Value;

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
background browser tools, never tabs or scripts in the user's own Chrome. Keep a timed watch only for what neither covers. \
Nothing changed since your last look: reply only \"Nothing changed.\" (awak then looks less often until something does).)";

/// What a schedule sends: its prompt, and for a timed watch how to watch
/// without AI instead.
fn prompt_of(s: &Schedule) -> String {
    if s.name.starts_with(crate::ops::WATCH) { format!("{}\n\n{}", s.prompt, WATCH_NOTE) } else { s.prompt.clone() }
}

/// A check's reply that says it found nothing (what a watch and the Slack
/// check are told to answer then): short, and saying so.
pub fn nothing_new(reply: &str) -> bool {
    let t = reply.trim().to_lowercase();
    t.len() <= 300 && t.lines().count() <= 2 && ["nothing changed", "nothing new", "no change"].iter().any(|p| t.contains(p))
}

/// Minutes between runs of a plain interval ("*/5 * * * *", "0 */2 * * *").
fn interval_minutes(cron: &str) -> Option<i64> {
    let f: Vec<&str> = cron.split_whitespace().collect();
    match f.as_slice() {
        ["*", "*", "*", "*", "*"] => Some(1),
        ["0", "*", "*", "*", "*"] => Some(60),
        [m, "*", "*", "*", "*"] => m.strip_prefix("*/")?.parse().ok(),
        ["0", h, "*", "*", "*"] => h.strip_prefix("*/")?.parse::<i64>().ok().map(|h| h * 60),
        _ => None,
    }
}

/// How far a check that keeps finding nothing may stretch its interval:
/// a timed watch to 8x, the Slack check to 4x, and neither past an hour
/// (unless set longer to begin with).
fn backoff_cap(s: &Schedule) -> Option<u32> {
    if s.name.starts_with(crate::ops::WATCH) {
        Some(8)
    } else if s.name == crate::review::SLACK_SCHEDULE {
        Some(4)
    } else {
        None
    }
}

/// The wait before a check after `quiet` checks in a row found nothing:
/// doubled each time, up to the cap.
fn backoff_minutes(base: i64, quiet: u32, cap: u32) -> i64 {
    let most = base.max((base * cap as i64).min(60));
    (base << quiet.min(10)).min(most)
}

/// How many of this schedule's checks in a row, the latest last, found
/// nothing, with no other message or turn in the chat since, and when the
/// latest was sent. Anything else in between (the user, a plugin, a change)
/// starts the count over.
fn quiet_streak(s: &Schedule, newest_first: &[Value]) -> (u32, Option<DateTime<Utc>>) {
    let prefix = format!("[from schedule {}]", s.name);
    let (mut n, mut last, mut answered) = (0, None, None);
    for e in newest_first {
        match e["type"].as_str() {
            Some("result") if e["subtype"] != "interim" => {
                if answered.is_some() {
                    break;
                }
                let quiet = nothing_new(e["result"].as_str().unwrap_or(""));
                if !quiet {
                    break;
                }
                answered = Some(quiet);
            }
            Some("awak_user") => {
                let text = e["text"].as_str().unwrap_or("");
                if answered.is_none() || !text.starts_with(&prefix) {
                    break;
                }
                n += 1;
                if last.is_none() {
                    last = e["ts"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
                }
                answered = None;
            }
            _ => {}
        }
    }
    (n, last)
}

/// When a due check should wait instead (it found nothing the last times):
/// the time to run it then.
fn backed_off(app: &Shared, s: &Schedule, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (cap, base) = (backoff_cap(s)?, interval_minutes(&s.cron)?);
    let mut events = app.events(&s.workspace, 400);
    events.reverse();
    let (quiet, last) = quiet_streak(s, &events);
    if quiet == 0 {
        return None;
    }
    let at = last? + chrono::TimeDelta::minutes(backoff_minutes(base, quiet, cap));
    // A few seconds early is on time (the scheduler ticks every 15 s).
    (at - chrono::TimeDelta::seconds(30) > now).then_some(at)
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
            // It found nothing the last times: it looks less often until
            // something changes (it is never skipped, only later).
            if let Some(at) = backed_off(&app, &s, now) {
                for x in app.schedules.lock().unwrap().iter_mut().filter(|x| x.id == s.id) {
                    x.next_run = Some(at);
                    x.last_run = s.last_run;
                }
                crate::ops::refresh_watching(&app, &s.workspace);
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
    fn quiet_replies_and_intervals() {
        assert!(nothing_new("Nothing changed."));
        assert!(nothing_new("Nothing new in Slack."));
        assert!(nothing_new("PR #7 still open, CI pending: nothing changed since my last update."));
        assert!(!nothing_new("CI failed on the api tests: I fixed the flaky one and pushed."));
        assert!(!nothing_new(&format!("Nothing changed in the PR.\n\n{}", "but the build broke, so I looked into it. ".repeat(10))), "a long reply did something");
        assert_eq!(interval_minutes("*/5 * * * *"), Some(5));
        assert_eq!(interval_minutes("0 */2 * * *"), Some(120));
        assert_eq!(interval_minutes("0 * * * *"), Some(60));
        assert_eq!(interval_minutes("30 9 * * 1-5"), None, "not an interval: never stretched");
        // 5 min: 10, 20, 40, then at most 40 (8x); the Slack check at most 20 (4x).
        let watch: Vec<i64> = (1..6).map(|q| backoff_minutes(5, q, 8)).collect();
        assert_eq!(watch, [10, 20, 40, 40, 40]);
        assert_eq!(backoff_minutes(5, 9, 4), 20);
        assert_eq!(backoff_minutes(20, 3, 8), 60, "never past an hour");
        assert_eq!(backoff_minutes(90, 3, 8), 90, "a long interval stays as set");
    }

    /// A timed watch that keeps finding nothing waits longer each time;
    /// anything else in its chat (the user, a change found) starts it over.
    #[test]
    fn a_quiet_watch_backs_off_and_a_change_resets_it() {
        let dir = crate::test_dir().join(format!("awak-sched-backoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let s = Schedule { id: "a".into(), name: "watch: PROJ-7".into(), cron: "*/5 * * * *".into(), workspace: "w1".into(), prompt: "Check".into(), enabled: true, last_run: None, next_run: None, last_error: None, held_since: None, held_told: false };
        let check = |app: &crate::app::App, reply: &str| {
            app.record("w1", serde_json::json!({"type": "awak_user", "text": "[from schedule watch: PROJ-7] Check", "held": false}));
            app.record("w1", serde_json::json!({"type": "result", "result": reply}));
        };
        let now = Utc::now();
        assert_eq!(backed_off(&app, &s, now), None, "no history: on time");
        check(&app, "Nothing changed.");
        let sent = now;
        let at = backed_off(&app, &s, now + chrono::TimeDelta::minutes(5)).expect("one quiet check: waits");
        assert!((at - sent - chrono::TimeDelta::minutes(10)).num_seconds().abs() < 5, "{at} {sent}");
        assert_eq!(backed_off(&app, &s, sent + chrono::TimeDelta::minutes(10)), None, "on time at the doubled interval");
        check(&app, "Nothing changed.");
        let at = backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)).unwrap();
        assert!((at - Utc::now() - chrono::TimeDelta::minutes(20)).num_seconds().abs() < 5, "two quiet checks: 20 min");
        // The user wrote in between: on the set interval again.
        app.record("w1", serde_json::json!({"type": "awak_user", "text": "also check the docs", "held": false}));
        assert_eq!(backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)), None);
        app.record("w1", serde_json::json!({"type": "result", "result": "Done."}));
        check(&app, "Nothing changed.");
        assert!(backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)).is_some());
        // Something changed: on time again.
        check(&app, "PROJ-7 merged; I closed the job's branch.");
        assert_eq!(backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)), None);
        // The user's own schedules are never stretched.
        let mine = Schedule { name: "morning check".into(), ..s.clone() };
        app.record("w1", serde_json::json!({"type": "awak_user", "text": "[from schedule morning check] Check", "held": false}));
        app.record("w1", serde_json::json!({"type": "result", "result": "Nothing new."}));
        assert_eq!(backed_off(&app, &mine, Utc::now() + chrono::TimeDelta::minutes(5)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Concierge's Slack check stretches the same way (to 4x), on its
    /// "Nothing new in Slack." answer.
    #[test]
    fn a_quiet_slack_check_backs_off() {
        let dir = crate::test_dir().join(format!("awak-sched-slack-backoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let s = Schedule { id: "s".into(), name: crate::review::SLACK_SCHEDULE.into(), cron: "*/5 * * * *".into(), workspace: "in1".into(), prompt: "check".into(), enabled: true, last_run: None, next_run: None, last_error: None, held_since: None, held_told: false };
        for _ in 0..5 {
            app.record("in1", serde_json::json!({"type": "awak_user", "text": format!("[from schedule {}] check", crate::review::SLACK_SCHEDULE), "held": false}));
            app.record("in1", serde_json::json!({"type": "result", "result": "Nothing new in Slack."}));
        }
        let at = backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)).unwrap();
        assert!((at - Utc::now() - chrono::TimeDelta::minutes(20)).num_seconds().abs() < 5, "capped at 4x");
        // Teams woke it with something new in between: on time.
        app.record("in1", serde_json::json!({"type": "awak_user", "text": "[from awak watch] Teams Activity: new", "held": false}));
        app.record("in1", serde_json::json!({"type": "result", "result": "Drafted a reply to Dana."}));
        assert_eq!(backed_off(&app, &s, Utc::now() + chrono::TimeDelta::minutes(5)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_timed_watch_is_told_to_watch_without_ai() {
        let s = |name: &str| Schedule { id: "a".into(), name: name.into(), cron: "*/10 * * * *".into(), workspace: "w".into(), prompt: "Check PR #7".into(), enabled: true, last_run: None, next_run: None, last_error: None, held_since: None, held_told: false };
        let watch = prompt_of(&s("watch: Check PR #7"));
        assert!(watch.starts_with("Check PR #7") && watch.contains("awak watch --pr") && watch.contains("awak watch --page") && watch.contains("never tabs"));
        assert!(watch.contains("reply only \"Nothing changed.\"") && nothing_new("Nothing changed."), "told how to say it found nothing");
        assert_eq!(prompt_of(&s("morning check")), "Check PR #7", "the user's own schedules as they are");
    }
}
