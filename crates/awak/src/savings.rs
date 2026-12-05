//! Tokens used and saved. Used: what Claude reported for every chat and
//! job, priced at API rates (cost.rs) to compare. Saved: each check awak
//! did itself, without AI (a pull request, a Teams page, a thread, a
//! review waiting for fixes), that would otherwise have been a Claude turn
//! in that chat: counted at the chat's size, read from the cache, plus a
//! short answer. An estimate on the low side (an expired cache costs more).

use std::collections::BTreeMap;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::Shared;

/// A chat whose size is not known yet (it has not run, or runs in the
/// terminal): a fresh Claude Code chat's prompt and tools come to about this.
pub const FLOOR: u64 = 20_000;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Kind {
    pub checks: u64,
    pub tokens: u64,
    pub usd: f64,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Savings {
    pub since: Option<DateTime<Utc>>,
    pub kinds: BTreeMap<String, Kind>,
}

static LOCK: Mutex<()> = Mutex::new(());

fn path(app: &Shared) -> std::path::PathBuf {
    app.data.join("savings.json")
}

pub fn load(app: &Shared) -> Savings {
    std::fs::read_to_string(path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// A check awak did without AI, instead of waking the chat `workspace`.
pub fn avoided(app: &Shared, workspace: &str, kind: &str) {
    let (context, model) = app
        .get(workspace)
        .map(|w| (if w.context_tokens > 0 { w.context_tokens } else { FLOOR }, w.last_model))
        .unwrap_or((FLOOR, String::new()));
    let _g = LOCK.lock().unwrap();
    let mut s = load(app);
    s.since.get_or_insert_with(Utc::now);
    let k = s.kinds.entry(kind.to_string()).or_default();
    k.checks += 1;
    k.tokens += context;
    k.usd += crate::cost::wake_usd(&model, context);
    if let Ok(text) = serde_json::to_string_pretty(&s) {
        let tmp = path(app).with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, path(app));
        }
    }
}

/// 1234567 → "1.2M", 12345 → "12k".
pub fn k_tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// What a kind of check is called on the Usage page.
pub fn label(kind: &str) -> &str {
    match kind {
        "pr" => "Pull requests watched",
        "teams" => "Teams activity read",
        "page" => "Threads and pages watched",
        "review" => "Reviews waiting for fixes",
        other => other,
    }
}

/// Everything the Usage page shows: tokens used (all chats, per crew
/// member, recent jobs) and what awak saved.
pub fn report(app: &Shared) -> Value {
    let all = app.list();
    let tokens = |w: &crate::app::Workspace| w.tokens_in + w.tokens_out + w.tokens_cached;
    let sum = |ws: &[&crate::app::Workspace]| {
        json!({
            "tokens_in": ws.iter().map(|w| w.tokens_in).sum::<u64>(),
            "tokens_out": ws.iter().map(|w| w.tokens_out).sum::<u64>(),
            "tokens_cached": ws.iter().map(|w| w.tokens_cached).sum::<u64>(),
            "tokens": ws.iter().map(|w| tokens(w)).sum::<u64>(),
            "usd": ws.iter().map(|w| w.api_usd).sum::<f64>(),
        })
    };
    let everyone: Vec<&crate::app::Workspace> = all.iter().collect();
    let crews = app.crews.lock().unwrap().clone();
    let crew: Vec<Value> = crews
        .iter()
        .map(|c| {
            let mine: Vec<&crate::app::Workspace> = all.iter().filter(|w| w.crew.as_deref() == Some(c.id.as_str())).collect();
            let mut v = sum(&mine);
            v["name"] = json!(c.name);
            v["active"] = json!(c.active());
            v
        })
        .filter(|v| v["tokens"].as_u64().unwrap_or(0) > 0)
        .collect();
    let mut jobs = app.jobs.lock().unwrap().clone();
    jobs.sort_by_key(|j| std::cmp::Reverse(j.finished_at.or(j.started_at).unwrap_or(j.created_at)));
    let jobs: Vec<Value> = jobs
        .iter()
        .filter_map(|j| {
            let ws: Vec<&crate::app::Workspace> = all.iter().filter(|w| w.job.as_deref() == Some(j.id.as_str())).collect();
            let mut v = sum(&ws);
            if v["tokens"].as_u64().unwrap_or(0) == 0 {
                return None;
            }
            v["title"] = json!(j.title);
            v["crew"] = json!(crews.iter().find(|c| c.id == j.crew).map(|c| c.name.clone()).unwrap_or_default());
            v["column"] = json!(j.column);
            Some(v)
        })
        .take(30)
        .collect();
    let s = load(app);
    let kinds: Vec<Value> = s
        .kinds
        .iter()
        .map(|(k, v)| json!({"kind": k, "label": label(k), "checks": v.checks, "tokens": v.tokens, "usd": v.usd}))
        .collect();
    json!({
        "used": sum(&everyone),
        "crew": crew,
        "jobs": jobs,
        "saved": {
            "since": s.since,
            "checks": s.kinds.values().map(|k| k.checks).sum::<u64>(),
            "tokens": s.kinds.values().map(|k| k.tokens).sum::<u64>(),
            "usd": s.kinds.values().map(|k| k.usd).sum::<f64>(),
            "kinds": kinds,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_without_ai_counts_as_a_turn_saved() {
        let dir = crate::test_dir().join(format!("awak-savings-test-{}", std::process::id()));
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        // An unknown chat counts at the floor, priced as Claude Code's usual model.
        avoided(&app, "nope", "pr");
        avoided(&app, "nope", "pr");
        avoided(&app, "nope", "teams");
        let r = report(&app);
        assert_eq!(r["saved"]["checks"], 3);
        assert_eq!(r["saved"]["tokens"], 3 * FLOOR);
        let usd = r["saved"]["usd"].as_f64().unwrap();
        assert!((usd - 3.0 * crate::cost::wake_usd("", FLOOR)).abs() < 1e-9, "{usd}");
        assert_eq!(r["saved"]["kinds"][0]["label"], "Pull requests watched");
        assert_eq!(r["used"]["tokens"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
