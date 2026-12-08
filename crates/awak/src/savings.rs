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
    /// Estimates of other savings that are kept here (the search tool).
    #[serde(default)]
    pub estimates: BTreeMap<String, Kind>,
    /// Tokens and their API price per Claude account, counted turn by turn
    /// on the account that ran it (checks: turns), from accounts_since.
    #[serde(default)]
    pub accounts: BTreeMap<String, Kind>,
    #[serde(default)]
    pub accounts_since: Option<DateTime<Utc>>,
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
    change(app, |s| {
        let k = s.kinds.entry(kind.to_string()).or_default();
        k.checks += 1;
        k.tokens += context;
        k.usd += crate::cost::wake_usd(&model, context);
    });
}

/// The most of a file Claude's Read tool takes in at once (in tokens): a
/// bigger file would not have been read whole either.
const READ_MAX: u64 = 25_000;

/// An agent searched instead of reading: the files its hits came from, read
/// whole (each up to READ_MAX, about 4 bytes a token), minus what the
/// search returned. Priced as new input on the chat's model.
pub fn search(app: &Shared, workspace: &str, hits: &[crate::rag::Hit], returned: &str) {
    let mut files: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    let whole: u64 = files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| (m.len() / 4).min(READ_MAX)).sum();
    let saved = whole.saturating_sub(returned.len() as u64 / 4);
    if saved == 0 {
        return;
    }
    let model = app.get(workspace).map(|w| w.last_model).unwrap_or_default();
    change(app, |s| {
        let k = s.estimates.entry("search".into()).or_default();
        k.checks += 1;
        k.tokens += saved;
        k.usd += crate::cost::turn_usd(&model, saved, 0, 0, 0);
    });
}

/// A turn's tokens (and their API price), on the account that ran it.
pub fn used_by(app: &Shared, account: &str, tokens: u64, usd: f64) {
    change(app, |s| {
        s.accounts_since.get_or_insert_with(Utc::now);
        let k = s.accounts.entry(account.to_string()).or_default();
        k.checks += 1;
        k.tokens += tokens;
        k.usd += usd;
    });
}

fn change(app: &Shared, f: impl FnOnce(&mut Savings)) {
    let _g = LOCK.lock().unwrap();
    let mut s = load(app);
    s.since.get_or_insert_with(Utc::now);
    f(&mut s);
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
        "cmd" => "Commands watched (builds, CI)",
        "review" => "Reviews waiting for fixes",
        "search" => "Search tool: files not read whole",
        "compact" => "Compaction: smaller chats re-read",
        "model" => "Cheaper model for jobs",
        other => other,
    }
}

/// Tokens and their API price, summed.
#[derive(Default, Clone, Copy)]
struct Sum {
    tin: u64,
    tout: u64,
    cached: u64,
    usd: f64,
}

impl Sum {
    fn add(&mut self, w: &crate::app::Workspace) {
        self.tin += w.tokens_in;
        self.tout += w.tokens_out;
        self.cached += w.tokens_cached;
        self.usd += w.api_usd;
    }
    fn tokens(&self) -> u64 {
        self.tin + self.tout + self.cached
    }
    fn json(&self) -> Value {
        json!({"tokens_in": self.tin, "tokens_out": self.tout, "tokens_cached": self.cached, "tokens": self.tokens(), "usd": self.usd})
    }
}

/// Everything the Usage page shows: tokens used (all chats, per crew
/// member, recent jobs), what awak saved, and the two side by side (the
/// same work in bare Claude CLI sessions: used + saved). One pass over the
/// chats, only when the page opens: nothing runs in the background.
pub fn report(app: &Shared) -> Value {
    let all = app.list();
    let mut used = Sum::default();
    let (mut compact, mut compact_usd, mut model_usd) = (0u64, 0f64, 0f64);
    let mut by_crew: std::collections::HashMap<&str, Sum> = Default::default();
    let mut by_job: std::collections::HashMap<&str, Sum> = Default::default();
    for w in &all {
        used.add(w);
        compact += w.saved_compact;
        compact_usd += w.saved_compact_usd;
        model_usd += w.saved_model_usd;
        if let Some(c) = w.crew.as_deref() {
            by_crew.entry(c).or_default().add(w);
        }
        if let Some(j) = w.job.as_deref() {
            by_job.entry(j).or_default().add(w);
        }
    }
    let crews = app.crews.lock().unwrap().clone();
    let crew: Vec<Value> = crews
        .iter()
        .filter_map(|c| {
            let s = by_crew.get(c.id.as_str()).filter(|s| s.tokens() > 0)?;
            let mut v = s.json();
            v["name"] = json!(c.name);
            v["active"] = json!(c.active());
            Some(v)
        })
        .collect();
    let mut jobs = app.jobs.lock().unwrap().clone();
    jobs.sort_by_key(|j| std::cmp::Reverse(j.finished_at.or(j.started_at).unwrap_or(j.created_at)));
    let jobs: Vec<Value> = jobs
        .iter()
        .filter_map(|j| {
            let s = by_job.get(j.id.as_str()).filter(|s| s.tokens() > 0)?;
            let mut v = s.json();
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
    // Other savings, estimated each by its own rule (docs/usage-and-tokens.md);
    // not in the comparison, which counts only checks done without AI.
    let search = s.estimates.get("search").cloned().unwrap_or_default();
    let estimates = json!([
        {"kind": "search", "label": label("search"), "checks": search.checks, "tokens": search.tokens, "usd": search.usd},
        {"kind": "compact", "label": label("compact"), "tokens": compact, "usd": compact_usd},
        {"kind": "model", "label": label("model"), "tokens": 0, "usd": model_usd},
    ]);
    let (saved_tokens, saved_usd) = (s.kinds.values().map(|k| k.tokens).sum::<u64>(), s.kinds.values().map(|k| k.usd).sum::<f64>());
    // Per account: what it ran (since counting began), and its plan windows now.
    let accounts: Vec<Value> = app
        .accounts()
        .into_iter()
        .map(|a| {
            let k = s.accounts.get(&a.id).cloned().unwrap_or_default();
            let (five, week) = app.used(&a.id);
            json!({"id": a.id, "name": a.name, "turns": k.checks, "tokens": k.tokens, "usd": k.usd, "five_hour": five, "week": week, "cap": app.cap(&a.id)})
        })
        .collect();
    json!({
        "used": used.json(),
        "accounts": accounts,
        "accounts_since": s.accounts_since,
        "crew": crew,
        "jobs": jobs,
        "saved": {
            "since": s.since,
            "checks": s.kinds.values().map(|k| k.checks).sum::<u64>(),
            "tokens": saved_tokens,
            "usd": saved_usd,
            "kinds": kinds,
            "estimates": estimates,
        },
        // In dollars: they are counted over the same time as the savings
        // (from awak 0.2.59, or the first check), while the token totals
        // go back to the first run; and dollars weigh tokens fairly (a
        // cache read is a fraction of new input, output several times it).
        "compare": {
            "since": s.since,
            "cli_usd": used.usd + saved_usd,
            "awak_usd": used.usd,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_kept_per_account() {
        let dir = crate::test_dir().join(format!("awak-acctuse-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        used_by(&app, "default", 1000, 0.5);
        used_by(&app, "default", 500, 0.25);
        used_by(&app, "work", 200, 0.1);
        let r = report(&app);
        let d = r["accounts"].as_array().unwrap().iter().find(|a| a["id"] == "default").unwrap().clone();
        assert_eq!((d["turns"].as_u64(), d["tokens"].as_u64(), d["name"].as_str()), (Some(2), Some(1500), Some("Default")));
        assert!((d["usd"].as_f64().unwrap() - 0.75).abs() < 1e-9);
        assert!(r["accounts_since"].is_string());
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        let cli_usd = r["compare"]["cli_usd"].as_f64().unwrap();
        assert!((cli_usd - r["saved"]["usd"].as_f64().unwrap()).abs() < 1e-12, "bare CLI = used + saved, in dollars");
        // A search whose hits come from a 40 KB file and a 400 KB one: each
        // counted whole, the big one only up to what Read takes at once.
        let (small, big) = (dir.join("small.rs"), dir.join("big.log"));
        std::fs::write(&small, vec![b'a'; 40_000]).unwrap();
        std::fs::write(&big, vec![b'b'; 400_000]).unwrap();
        let hit = |p: &std::path::Path| crate::rag::Hit { path: p.display().to_string(), start: 1, end: 9, score: 1.0, text: String::new() };
        search(&app, "nope", &[hit(&small), hit(&big), hit(&small)], &"x".repeat(4_000));
        let r = report(&app);
        let e = &r["saved"]["estimates"];
        assert_eq!(e[0]["tokens"], 10_000 + READ_MAX - 1_000, "{e}");
        assert!((r["compare"]["cli_usd"].as_f64().unwrap() - cli_usd).abs() < 1e-12, "estimates stay out of the comparison");
        // Thousands of chats: one pass, well under a frame.
        for i in 0..3000 {
            let w: crate::app::Workspace = serde_json::from_value(json!({
                "id": format!("w{i}"), "name": format!("w{i}"), "cwd": "/tmp", "kind": "chat", "permission_mode": "default",
                "status": "idle", "created_at": Utc::now(), "updated_at": Utc::now(), "tokens_in": 1000, "api_usd": 0.01,
                "job": format!("j{}", i % 500), "crew": format!("c{}", i % 20)
            }))
            .unwrap();
            app.workspaces.lock().unwrap().push(w);
        }
        let t = std::time::Instant::now();
        let _ = report(&app);
        assert!(t.elapsed() < std::time::Duration::from_millis(50), "{:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
