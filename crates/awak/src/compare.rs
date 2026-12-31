//! Claude, Codex and Antigravity side by side (Usage → Agents compared):
//! what a finished job cost on each, how long the agent worked on it, how
//! often it came back, and how much work a plan's window holds.
//!
//! Each agent counts tokens its own way, so tokens are shown but compared
//! only per finished job; dollars are the same tokens at each maker's API
//! prices (cost.rs). Jobs that ran on more than one agent count for none.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::agent::Agent;
use crate::app::{App, Shared};
use crate::usage_db::{Add, Row};

/// Fewer finished jobs than this on an agent say little.
pub const ENOUGH: usize = 5;
/// Less of a window than this says little about what a full one holds.
const ENOUGH_WINDOW: f64 = 0.10;
const FROM: &str = "0000-01-01";
const TO: &str = "9999-12-31";

/// A turn ended: how long it took, and whether it failed.
pub fn turn_ended(app: &Shared, workspace: &str, account: &str, ms: u64, failed: bool) {
    crate::usage_db::add(app, workspace, account, "time", Add { n: 1, tokens: ms, ..Add::default() });
    if failed {
        crate::usage_db::add(app, workspace, account, "failed", Add { n: 1, ..Add::default() });
    }
}

/// An account ran into its usage limit in this chat.
pub fn limit_hit(app: &Shared, workspace: &str, account: &str) {
    crate::usage_db::add(app, workspace, account, "limit", Add { n: 1, ..Add::default() });
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

/// How much of a window was used over these readings (time, share used), in
/// windows: every rise counts, and after a reset what is used since.
fn windows_used(readings: &[(i64, f64)]) -> f64 {
    readings.windows(2).map(|p| if p[1].1 >= p[0].1 { p[1].1 - p[0].1 } else { p[1].1 }).sum()
}

fn day_of(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).map(|d| crate::budget::day_of(d.with_timezone(&chrono::Local))).unwrap_or_default()
}

/// What an account's long window (Claude's week) holds, at API prices: the
/// dollars of the days between its readings, over the share they used.
/// None: too little of it was used to say.
fn plan(app: &Shared, account: &str, from: &str, to: &str) -> Option<Value> {
    let all: Vec<(i64, f64)> = crate::budget::samples_of(app, account).iter().filter_map(|s| s.long.map(|l| (s.t, l))).collect();
    let all = crate::budget::without_dips(&all);
    // Whole days only: the first day's readings start in its middle.
    let first = all.first().map(|s| day_of(s.0))?;
    let last_before = all.iter().rposition(|s| { let d = day_of(s.0); d == first || d.as_str() < from });
    let readings: Vec<(i64, f64)> = all.iter().enumerate().filter(|(i, s)| Some(*i) >= last_before && day_of(s.0).as_str() <= to).map(|(_, s)| *s).collect();
    let used = windows_used(&readings);
    if used < ENOUGH_WINDOW {
        return None;
    }
    let start = readings.get(1).map(|s| day_of(s.0))?;
    let (mut usd, mut turns, mut unpriced) = (0.0, 0, 0);
    for r in crate::usage_db::sums(app, start.as_str(), to).iter().filter(|r| r.account == account && r.kind == "turn") {
        usd += r.add.usd;
        turns += r.add.n;
        unpriced += r.unpriced;
    }
    // Turns whose price is not known used the window too: with more than a
    // few of them the dollars say too little.
    if usd <= 0.0 || unpriced * 20 > turns {
        return None;
    }
    let u = app.usages.lock().unwrap().get(account).cloned().unwrap_or_default();
    let days = u.long_mins.unwrap_or(7 * 24 * 60) as f64 / 1440.0;
    let holds = usd / used;
    Some(json!({"window": u.long_tag(), "used": used, "usd": usd, "holds_usd": holds, "month_usd": holds * 30.0 / days}))
}

/// The comparison for local days `from` to `to` (None: all time): one entry
/// per agent that has an account, Claude first.
pub fn report(app: &Shared, range: Option<&(String, String)>) -> Value {
    let (from, to) = range.map_or((FROM, TO), |(f, t)| (f.as_str(), t.as_str()));
    let all = crate::usage_db::sums(app, FROM, TO);
    let rows = if range.is_some() { crate::usage_db::sums(app, from, to) } else { all.clone() };
    let accounts = app.accounts();
    let agent_of = |app: &App, id: &str| accounts.iter().any(|a| a.id == id).then(|| app.agent_of(Some(id)));

    // Jobs finished in these days, with all they used, by the one agent
    // that ran them.
    let job_of: HashMap<String, String> = app.list().into_iter().filter_map(|w| Some((w.id, w.job?))).collect();
    let mut by_job: HashMap<&str, Vec<&Row>> = HashMap::new();
    for r in &all {
        if let Some(j) = job_of.get(&r.workspace) {
            by_job.entry(j).or_default().push(r);
        }
    }
    #[derive(Default)]
    struct Jobs {
        n: usize,
        failed: usize,
        sent_back: usize,
        usd: Vec<f64>,
        tokens: Vec<f64>,
        minutes: Vec<f64>,
    }
    let mut jobs: BTreeMap<u8, Jobs> = BTreeMap::new();
    let mut mixed = 0;
    let mut unpriced_jobs = 0;
    for j in app.jobs.lock().unwrap().iter() {
        let Some(day) = j.finished_at.map(|t| day_of(t.timestamp())) else { continue };
        if day.as_str() < from || day.as_str() > to || matches!(j.column, crate::crew::Column::Backlog | crate::crew::Column::Doing) && !j.failed {
            continue;
        }
        let Some(rows) = by_job.get(j.id.as_str()) else { continue };
        let turns: Vec<&&Row> = rows.iter().filter(|r| r.kind == "turn").collect();
        let mut agents: Vec<Agent> = turns.iter().filter_map(|r| agent_of(app, &r.account)).collect();
        agents.dedup();
        let Some(agent) = agents.first().copied() else { continue };
        if agents.iter().any(|a| *a != agent) {
            mixed += 1;
            continue;
        }
        let e = jobs.entry(agent as u8).or_default();
        e.n += 1;
        e.failed += j.failed as usize;
        e.sent_back += (!j.feedback.is_empty()) as usize;
        // A job with turns that have no price did not cost less: no price.
        if turns.iter().any(|r| r.unpriced > 0) {
            unpriced_jobs += 1;
        } else {
            e.usd.push(turns.iter().map(|r| r.add.usd).sum());
            // The same jobs as the costs, so the two rows go together.
            e.tokens.push(turns.iter().map(|r| r.add.tokens as f64).sum());
        }
        let ms: u64 = rows.iter().filter(|r| r.kind == "time").map(|r| r.add.tokens).sum();
        if ms > 0 {
            e.minutes.push(ms as f64 / 60_000.0);
        }
    }

    let agents: Vec<Value> = [Agent::Claude, Agent::Codex, Agent::Antigravity]
        .into_iter()
        .filter(|g| accounts.iter().any(|a| a.agent == *g))
        .map(|g| {
            let sum = |kind: &str| {
                rows.iter().filter(|r| r.kind == kind && agent_of(app, &r.account) == Some(g)).fold(Add::default(), |mut s, r| {
                    s.n += r.add.n;
                    s.tin += r.add.tin;
                    s.tout += r.add.tout;
                    s.cached += r.add.cached;
                    s.tokens += r.add.tokens;
                    s.usd += r.add.usd;
                    s
                })
            };
            let unpriced: u64 = rows.iter().filter(|r| r.kind == "turn" && agent_of(app, &r.account) == Some(g)).map(|r| r.unpriced).sum();
            let priced = sum("turn").n.saturating_sub(unpriced);
            let (turn, time, failed, limit) = (sum("turn"), sum("time"), sum("failed"), sum("limit"));
            let j = jobs.remove(&(g as u8)).unwrap_or_default();
            let share = |n: usize, of: usize| (of > 0).then_some(n as f64 / of as f64);
            let plans: Vec<Value> = accounts
                .iter()
                .filter(|a| a.agent == g)
                .filter_map(|a| {
                    let mut p = plan(app, &a.id, from, to)?;
                    p["name"] = json!(a.name);
                    Some(p)
                })
                .collect();
            json!({
                "agent": g, "name": g.to_string(),
                "turns": turn.n, "tokens": turn.tokens, "tokens_in": turn.tin, "tokens_out": turn.tout, "tokens_cached": turn.cached, "usd": turn.usd,
                "usd_per_turn": (priced > 0).then_some(turn.usd / priced as f64),
                "cached_share": (turn.tin + turn.cached > 0).then_some(turn.cached as f64 / (turn.tin + turn.cached) as f64),
                "seconds_per_turn": (time.n > 0).then_some(time.tokens as f64 / 1000.0 / time.n as f64),
                "failed_turns": (time.n > 0).then_some(failed.n as f64 / time.n as f64),
                // Counted since the same version as the working time: before, nothing.
                "limits": (time.n + limit.n > 0).then_some(limit.n), "unpriced_turns": unpriced,
                "jobs": j.n, "enough": j.n >= ENOUGH, "enough_priced": j.usd.len() >= ENOUGH,
                "job_usd": median(j.usd), "job_tokens": median(j.tokens), "job_minutes": median(j.minutes),
                "jobs_failed": share(j.failed, j.n), "jobs_sent_back": share(j.sent_back, j.n),
                "plans": plans,
            })
        })
        .collect();
    let comparable = agents.iter().filter(|a| a["enough"] == true).count() >= 2;
    let unpriced_turns: u64 = agents.iter().filter_map(|a| a["unpriced_turns"].as_u64()).sum();
    json!({"agents": agents, "comparable": comparable, "mixed_jobs": mixed, "enough_jobs": ENOUGH, "unpriced_note": unpriced_note(unpriced_jobs, unpriced_turns)})
}

fn unpriced_note(jobs: u64, turns: u64) -> Option<String> {
    let count = |n: u64, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
    let left: Vec<String> = [count(jobs, "job"), count(turns, "turn")].into_iter().flatten().collect();
    (!left.is_empty()).then(|| format!("Left out of the costs and the tokens of a job, as no price was recorded for them: {}.", left.join(" and ")))
}

/// The table both apps show: a row's label, then one text per agent, and
/// which agent is best (only once there are enough jobs to say).
pub fn table(r: &Value) -> Vec<Value> {
    let empty = vec![];
    let agents = r["agents"].as_array().unwrap_or(&empty);
    let usd = |x: f64| if x >= 100.0 { format!("${x:.0}") } else { format!("${x:.2}") };
    let pct = |x: f64| format!("{:.0}%", x * 100.0);
    let k = |x: f64| crate::savings::k_tokens(x as u64);
    let mut out = vec![];
    let mut row = |label: &str, key: &str, show: &dyn Fn(f64) -> String, judged: bool| {
        let vals: Vec<Option<f64>> = agents.iter().map(|a| a[key].as_f64()).collect();
        // Lower is better in every judged row; a tie names nobody.
        let enough = if key == "job_usd" { "enough_priced" } else { "enough" };
        let judge = |i: usize| (judged && agents[i][enough] == true).then(|| vals[i]).flatten();
        let low = (0..vals.len()).filter_map(judge).min_by(f64::total_cmp);
        let of: Vec<usize> = (0..vals.len()).filter(|i| judge(*i).is_some()).collect();
        let at: Vec<usize> = of.iter().copied().filter(|i| judge(*i) == low).collect();
        let best = if of.len() >= 2 && at.len() == 1 { Some(at[0]) } else { None };
        out.push(json!({"label": label, "cells": vals.iter().map(|v| v.map_or_else(|| "—".to_string(), show)).collect::<Vec<_>>(), "best": best}));
    };
    row("Finished jobs", "jobs", &|x| format!("{x:.0}"), false);
    row("Cost of a job, at API prices", "job_usd", &usd, true);
    row("Tokens of a job", "job_tokens", &k, false);
    row("Agent's working time on a job", "job_minutes", &|x| if x < 1.0 { "under 1 min".into() } else { format!("{x:.0} min") }, true);
    row("Jobs you sent back", "jobs_sent_back", &pct, true);
    row("Jobs that failed", "jobs_failed", &pct, true);
    row("Cost of a turn, at API prices", "usd_per_turn", &usd, false);
    row("Input read from cache", "cached_share", &pct, false);
    row("Times a plan ran out, since awak 0.6", "limits", &|x| format!("{x:.0}"), false);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_does_not_hide_use() {
        assert!((windows_used(&[(1, 0.2), (2, 0.5), (3, 0.9), (4, 0.1), (5, 0.3)]) - 1.0).abs() < 1e-9);
        assert_eq!(windows_used(&[(1, 0.4)]), 0.0);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![4.0, 1.0]), Some(2.5));
        assert_eq!(median(vec![]), None);
    }

    /// Jobs count for the one agent that ran them; a job that changed agent
    /// for none; nobody is best before there are enough jobs; a plan's window
    /// is priced from the days its readings cover.
    #[test]
    fn agents_side_by_side() {
        let dir = crate::test_dir().join(format!("awak-compare-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        assert_eq!(report(&app, None)["agents"].as_array().unwrap().len(), 1, "only the agents with an account");
        app.save_settings(crate::app::Settings {
            accounts: vec![crate::app::Account { id: "cx".into(), name: "Codex".into(), config_dir: "/tmp/cx".into(), agent: Agent::Codex }],
            ..Default::default()
        });
        let now = chrono::Utc::now();
        let job = |n: usize, parts: &[(&str, f64)], back: bool| {
            let (w, j) = (format!("w{n}"), format!("j{n}"));
            app.insert(serde_json::from_value(json!({"id": w, "name": w, "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now, "job": j})).unwrap());
            app.jobs.lock().unwrap().push(serde_json::from_value(json!({"id": j, "crew": "c", "title": j, "prompt": "", "column": "done", "created_at": now, "finished_at": now, "feedback": if back { vec!["again"] } else { vec![] }})).unwrap());
            for (account, usd) in parts {
                crate::usage_db::add(&app, &w, account, "turn", Add { n: 1, tin: 100, tout: 10, cached: 300, tokens: 410, usd: *usd });
                turn_ended(&app, &w, account, 120_000, false);
            }
        };
        for n in 0..5 {
            job(n, &[("default", 2.0)], n == 0);
        }
        for n in 5..9 {
            job(n, &[("cx", 1.0)], false);
        }
        job(20, &[("default", 50.0), ("cx", 50.0)], false);
        limit_hit(&app, "w5", "cx");
        let r = report(&app, None);
        let (claude, codex) = (&r["agents"][0], &r["agents"][1]);
        assert_eq!((claude["jobs"].as_u64(), codex["jobs"].as_u64(), r["mixed_jobs"].as_u64()), (Some(5), Some(4), Some(1)));
        assert_eq!((claude["job_usd"].as_f64(), claude["jobs_sent_back"].as_f64(), claude["job_minutes"].as_f64()), (Some(2.0), Some(0.2), Some(2.0)));
        assert_eq!((codex["limits"].as_u64(), claude["cached_share"].as_f64()), (Some(1), Some(0.75)));
        let cost = |r: &Value| table(r).into_iter().find(|t| t["label"].as_str().unwrap().starts_with("Cost of a job")).unwrap();
        assert_eq!((r["comparable"].clone(), cost(&r)["best"].clone()), (json!(false), Value::Null), "4 jobs on Codex: too few");
        job(9, &[("cx", 1.0)], false);
        let r = report(&app, None);
        assert_eq!((r["comparable"].clone(), cost(&r)["best"].clone()), (json!(true), json!(1)));
        assert_eq!(cost(&r)["cells"], json!(["$2.00", "$1.00"]));
        // Turns without a price are left out of the costs, not counted as $0.
        for n in 30..40 {
            job(n, &[("default", 0.0)], false);
        }
        let r = report(&app, None);
        let claude = &r["agents"][0];
        assert_eq!((claude["jobs"].as_u64(), claude["job_usd"].as_f64(), claude["usd_per_turn"].as_f64()), (Some(15), Some(2.0), Some(10.0)));
        assert_eq!(r["unpriced_note"], "Left out of the costs and the tokens of a job, as no price was recorded for them: 10 jobs and 10 turns.");
        assert_eq!((unpriced_note(1, 0).unwrap().ends_with(": 1 job."), unpriced_note(0, 0)), (true, None));
        // Nothing was counted in those days: not "0 times".
        assert_eq!(report(&app, Some(&("2020-01-01".into(), "2020-01-02".into())))["agents"][0]["limits"], Value::Null);
        // Days without any of it.
        assert_eq!(report(&app, Some(&("2020-01-01".into(), "2020-01-02".into())))["agents"][0]["turns"], 0);
        // A plan: $30 over two whole days that used 0.6 of a week (with a
        // reset); the first reading's own day is not counted.
        let t = |d: i64| now.timestamp() - d * 86_400;
        let day = |d: i64| day_of(t(d));
        app.save_settings(crate::app::Settings { accounts: vec![crate::app::Account { id: "p".into(), name: "P".into(), config_dir: "/tmp/p".into(), agent: Agent::Claude }], ..Default::default() });
        for (d, x) in [(5, 0.5), (4, 0.8), (3, 0.3)] {
            crate::budget::note_usage(&app, "p", &crate::app::Usage { seven_day: Some((x, 0)), ..Default::default() }, t(d));
        }
        for (d, usd) in [(5, 99.0), (4, 10.0), (3, 20.0)] {
            crate::usage_db::add_on(&app, &day(d), "w0", "p", "turn", Add { n: 1, usd, ..Default::default() });
        }
        let p = plan(&app, "p", FROM, TO).unwrap();
        assert!((p["used"].as_f64().unwrap() - 0.6).abs() < 1e-9 && (p["holds_usd"].as_f64().unwrap() - 50.0).abs() < 1e-6, "{p}");
        assert!(plan(&app, "default", FROM, TO).is_none());
        crate::usage_db::add_on(&app, &day(3), "w1", "p", "turn", Add { n: 3, tokens: 1000, ..Default::default() });
        assert!(plan(&app, "p", FROM, TO).is_none(), "most of its turns have no price");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
