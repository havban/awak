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

/// A turn's tokens, and what compaction and the cheaper model saved in it.
#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug)]
pub struct Chat {
    pub tin: u64,
    pub tout: u64,
    pub cached: u64,
    pub usd: f64,
    #[serde(default)]
    pub compact: u64,
    #[serde(default)]
    pub compact_usd: f64,
    #[serde(default)]
    pub model_usd: f64,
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
    let usd = crate::cost::wake_usd(&model, context);
    change(app, |s| {
        let k = s.kinds.entry(kind.to_string()).or_default();
        k.checks += 1;
        k.tokens += context;
        k.usd += usd;
    });
    let one = crate::usage_db::Add { n: 1, tokens: context, usd, ..Default::default() };
    crate::usage_db::add(app, workspace, &account_of(app, workspace), &format!("check:{kind}"), one);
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
    let usd = crate::cost::turn_usd(&model, saved, 0, 0, 0);
    change(app, |s| {
        let k = s.estimates.entry("search".into()).or_default();
        k.checks += 1;
        k.tokens += saved;
        k.usd += usd;
    });
    let one = crate::usage_db::Add { n: 1, tokens: saved, usd, ..Default::default() };
    crate::usage_db::add(app, workspace, &account_of(app, workspace), "estimate:search", one);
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

/// A chat's turn, on today's count (usage.db): its tokens and price on the
/// account that ran it, and what compaction and the cheaper model saved.
pub fn turn(app: &Shared, workspace: &str, account: &str, t: Chat) {
    use crate::usage_db::{Add, add};
    add(app, workspace, account, "turn", Add { n: 1, tin: t.tin, tout: t.tout, cached: t.cached, tokens: t.tin + t.tout + t.cached, usd: t.usd });
    if t.compact > 0 {
        add(app, workspace, account, "compact", Add { tokens: t.compact, usd: t.compact_usd, ..Add::default() });
    }
    if t.model_usd > 0.0 {
        add(app, workspace, account, "model", Add { usd: t.model_usd, ..Add::default() });
    }
}

/// The account a chat runs on (the default login: "default").
fn account_of(app: &Shared, workspace: &str) -> String {
    app.get(workspace).and_then(|w| w.account).unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into())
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

/// The project map's effect, per repository: the input tokens of an
/// average turn (new and read from cache) in its chats, before the map was
/// first built and since (its day counts as after). Chats deleted since
/// are not counted: the day-by-day rows know a chat by its id only.
pub fn map_compare(app: &Shared) -> Vec<Value> {
    let maps = crate::map::all(&app.data);
    if maps.is_empty() {
        return vec![];
    }
    let chats: Vec<(String, std::path::PathBuf)> = app.list().into_iter().filter_map(|w| Some((w.id, std::fs::canonicalize(&w.cwd).ok()?))).collect();
    let mut out = vec![];
    for (root, built) in maps {
        let Ok(t) = chrono::DateTime::parse_from_rfc3339(&built) else { continue };
        let day = t.with_timezone(&chrono::Local).date_naive();
        let before_day = (day - chrono::Days::new(1)).format("%Y-%m-%d").to_string();
        let root_path = std::path::Path::new(&root);
        let mine: std::collections::HashSet<&str> = chats.iter().filter(|(_, cwd)| cwd.starts_with(root_path)).map(|(id, _)| id.as_str()).collect();
        if mine.is_empty() {
            continue;
        }
        let side = |from: &str, to: &str| {
            let (mut n, mut tin, mut cached) = (0u64, 0u64, 0u64);
            for r in crate::usage_db::sums(app, from, to).into_iter().filter(|r| r.kind == "turn" && mine.contains(r.workspace.as_str())) {
                n += r.add.n;
                tin += r.add.tin;
                cached += r.add.cached;
            }
            let per = |x: u64| x.checked_div(n).unwrap_or(0);
            json!({"turns": n, "input_per_turn": per(tin + cached), "new_input_per_turn": per(tin)})
        };
        let (before, after) = (side("0000-01-01", &before_day), side(&day.format("%Y-%m-%d").to_string(), "9999-12-31"));
        if before["turns"] == 0 && after["turns"] == 0 {
            continue;
        }
        let (b, a) = (before["input_per_turn"].as_u64().unwrap_or(0), after["input_per_turn"].as_u64().unwrap_or(0));
        let change = (b > 0 && a > 0).then(|| ((a as f64 / b as f64 - 1.0) * 100.0).round());
        out.push(json!({
            "root": root,
            "name": root_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "built": day.format("%Y-%m-%d").to_string(),
            "before": before,
            "after": after,
            "change_pct": change,
        }));
    }
    out
}

/// Everything the Usage page shows: tokens used (all chats, per crew
/// member, recent jobs), what awak saved, and the two side by side (the
/// same work in bare Claude CLI sessions: used + saved). One pass over the
/// chats, only when the page opens: nothing runs in the background.
pub fn report(app: &Shared) -> Value {
    report_in(app, None)
}

/// The report for local days `from` to `to` (both included, "2026-12-11"),
/// from the day-by-day counts; None: all time. Recent jobs are the ones
/// last updated in that range; jobs are listed the costliest first.
pub fn report_in(app: &Shared, range: Option<(String, String)>) -> Value {
    let all = app.list();
    let s = load(app);
    let in_range = |day: &str| range.as_ref().is_none_or(|(f, t)| day >= f.as_str() && day <= t.as_str());
    let rows = range.as_ref().map(|(f, t)| crate::usage_db::sums(app, f, t)).unwrap_or_default();
    let mut used = Sum::default();
    let (mut compact, mut compact_usd, mut model_usd) = (0u64, 0f64, 0f64);
    let mut by_crew: std::collections::HashMap<String, Sum> = Default::default();
    let mut by_job: std::collections::HashMap<String, Sum> = Default::default();
    let mut add = |w: &crate::app::Workspace, sum: Sum| {
        used.tin += sum.tin;
        used.tout += sum.tout;
        used.cached += sum.cached;
        used.usd += sum.usd;
        for (map, key) in [(&mut by_crew, w.crew.clone()), (&mut by_job, w.job.clone())] {
            if let Some(k) = key {
                let e = map.entry(k).or_default();
                e.tin += sum.tin;
                e.tout += sum.tout;
                e.cached += sum.cached;
                e.usd += sum.usd;
            }
        }
    };
    if range.is_none() {
        for w in &all {
            let mut one = Sum::default();
            one.add(w);
            add(w, one);
            compact += w.saved_compact;
            compact_usd += w.saved_compact_usd;
            model_usd += w.saved_model_usd;
        }
    } else {
        for r in &rows {
            match r.kind.as_str() {
                "compact" => {
                    compact += r.add.tokens;
                    compact_usd += r.add.usd;
                }
                "model" => model_usd += r.add.usd,
                "turn" => {
                    let Some(w) = all.iter().find(|w| w.id == r.workspace) else { continue };
                    add(w, Sum { tin: r.add.tin, tout: r.add.tout, cached: r.add.cached, usd: r.add.usd });
                }
                _ => {}
            }
        }
    }
    let crews = app.crews.lock().unwrap().clone();
    let crew: Vec<Value> = crews
        .iter()
        .filter_map(|c| {
            let s = by_crew.get(&c.id).filter(|s| s.tokens() > 0)?;
            let mut v = s.json();
            v["name"] = json!(c.name);
            v["active"] = json!(c.active());
            Some(v)
        })
        .collect();
    // Jobs: all time, the 30 last updated; in a range, the ones last
    // updated in it, with all they used. The costliest first.
    let mut whole: std::collections::HashMap<&str, Sum> = Default::default();
    for w in &all {
        if let Some(j) = w.job.as_deref() {
            whole.entry(j).or_default().add(w);
        }
    }
    let mut jobs = app.jobs.lock().unwrap().clone();
    let updated = |j: &crate::crew::Job| j.finished_at.or(j.started_at).unwrap_or(j.created_at);
    jobs.sort_by_key(|j| std::cmp::Reverse(updated(j)));
    let mut jobs: Vec<Value> = jobs
        .iter()
        .filter(|j| in_range(&updated(j).with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()))
        .filter_map(|j| {
            let s = whole.get(j.id.as_str()).filter(|s| s.tokens() > 0)?;
            let mut v = s.json();
            v["title"] = json!(j.title);
            v["crew"] = json!(crews.iter().find(|c| c.id == j.crew).map(|c| c.name.clone()).unwrap_or_default());
            v["column"] = json!(j.column);
            v["updated"] = json!(updated(j));
            Some(v)
        })
        .take(if range.is_none() { 30 } else { 200 })
        .collect();
    jobs.sort_by(|a, b| b["usd"].as_f64().unwrap_or(0.0).partial_cmp(&a["usd"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
    // Checks without AI, other savings and accounts: all time, or the days.
    let (kinds_map, estimates_map, accounts_map) = if range.is_none() {
        (s.kinds.clone(), s.estimates.clone(), s.accounts.clone())
    } else {
        let (mut kinds, mut estimates, mut accounts): (BTreeMap<String, Kind>, BTreeMap<String, Kind>, BTreeMap<String, Kind>) = Default::default();
        for r in &rows {
            let (map, key) = if let Some(k) = r.kind.strip_prefix("check:") {
                (&mut kinds, k.to_string())
            } else if let Some(k) = r.kind.strip_prefix("estimate:") {
                (&mut estimates, k.to_string())
            } else if r.kind == "turn" {
                (&mut accounts, r.account.clone())
            } else {
                continue;
            };
            let e = map.entry(key).or_default();
            e.checks += r.add.n;
            e.tokens += r.add.tokens;
            e.usd += r.add.usd;
        }
        (kinds, estimates, accounts)
    };
    let kinds: Vec<Value> = kinds_map
        .iter()
        .map(|(k, v)| json!({"kind": k, "label": label(k), "checks": v.checks, "tokens": v.tokens, "usd": v.usd}))
        .collect();
    // Other savings, estimated each by its own rule (docs/usage-and-tokens.md);
    // not in the comparison, which counts only checks done without AI.
    let search = estimates_map.get("search").cloned().unwrap_or_default();
    let estimates = json!([
        {"kind": "search", "label": label("search"), "checks": search.checks, "tokens": search.tokens, "usd": search.usd},
        {"kind": "compact", "label": label("compact"), "tokens": compact, "usd": compact_usd},
        {"kind": "model", "label": label("model"), "tokens": 0, "usd": model_usd},
    ]);
    let (saved_tokens, saved_usd) = (kinds_map.values().map(|k| k.tokens).sum::<u64>(), kinds_map.values().map(|k| k.usd).sum::<f64>());
    // Per account: what it ran (since counting began), and its plan windows now.
    let accounts: Vec<Value> = app
        .accounts()
        .into_iter()
        .map(|a| {
            let k = accounts_map.get(&a.id).cloned().unwrap_or_default();
            let (five, week) = app.used(&a.id);
            // Its windows by name: Claude's 5 hours and week, or another plan's.
            let u = app.usages.lock().unwrap().get(&a.id).cloned().unwrap_or_default();
            json!({"id": a.id, "name": a.name, "agent": a.agent, "turns": k.checks, "tokens": k.tokens, "usd": k.usd, "five_hour": five, "week": week, "cap": app.cap(&a.id), "week_cap": app.week_cap(&a.id),
                "short": u.short_tag(), "long": u.long_tag(), "has_short": u.five_hour.is_some()})
        })
        .collect();
    let mut agents = crate::compare::report(app, range.as_ref());
    agents["table"] = json!(crate::compare::table(&agents));
    // Where the numbers start: all time, or the range (day-by-day counts
    // begin on their first day).
    let since = match &range {
        None => json!(s.since),
        Some((f, _)) => json!(f),
    };
    json!({
        // All time, whatever the range: it compares before and after a date.
        "maps": map_compare(app),
        "range": range.as_ref().map(|(f, t)| json!({"from": f, "to": t})),
        "days_from": crate::usage_db::first_day(app),
        "estimated_until": crate::usage_db::estimated_until(app),
        "used": used.json(),
        "accounts": accounts,
        "agents": agents,
        "accounts_since": if range.is_none() { json!(s.accounts_since) } else { since.clone() },
        "crew": crew,
        "jobs": jobs,
        "saved": {
            "since": since,
            "checks": kinds_map.values().map(|k| k.checks).sum::<u64>(),
            "tokens": saved_tokens,
            "usd": saved_usd,
            // Of what the same work would cost without awak (bare CLI
            // sessions: what awak used plus what it saved), in dollars.
            "percent": if used.usd + saved_usd > 0.0 { (saved_usd / (used.usd + saved_usd) * 100.0).round() } else { 0.0 },
            "kinds": kinds,
            "estimates": estimates,
        },
        // In dollars: they are counted over the same time as the savings
        // (from awak 0.2.59, or the first check), while the token totals
        // go back to the first run; and dollars weigh tokens fairly (a
        // cache read is a fraction of new input, output several times it).
        "compare": {
            "since": since,
            "cli_usd": used.usd + saved_usd,
            "awak_usd": used.usd,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_by_date() {
        let dir = crate::test_dir().join(format!("awak-usedate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: crate::app::Workspace = serde_json::from_value(json!({"id": "w1", "name": "c", "cwd": "/tmp", "kind": "chat", "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now, "api_usd": 9.0, "tokens_in": 9000})).unwrap();
        app.insert(w);
        // Today: one turn, one account, one check without AI.
        turn(&app, "w1", "work", Chat { tin: 100, tout: 10, cached: 1000, usd: 0.5, ..Chat::default() });
        used_by(&app, "work", 1110, 0.5);
        app.update("w1", |w| w.context_tokens = 30_000);
        avoided(&app, "w1", "pr");
        // An earlier day, written as it would have been.
        crate::usage_db::add_on(&app, "2026-01-02", "w1", "default", "turn", crate::usage_db::Add { n: 1, tin: 1, tout: 1, cached: 1, tokens: 3, usd: 2.0 });
        let today = crate::usage_db::today();
        let r = report_in(&app, Some((today.clone(), today.clone())));
        assert_eq!(r["used"]["tokens"].as_u64(), Some(1110), "today's turn only: {}", r["used"]);
        assert!((r["used"]["usd"].as_f64().unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(r["saved"]["checks"].as_u64(), Some(1));
        // The share saved: of what the work would cost without awak.
        let (u, sv) = (r["used"]["usd"].as_f64().unwrap(), r["saved"]["usd"].as_f64().unwrap());
        assert_eq!(r["saved"]["percent"].as_f64().unwrap(), if u + sv > 0.0 { (sv / (u + sv) * 100.0).round() } else { 0.0 });
        assert_eq!(r["accounts"].as_array().unwrap().iter().find(|a| a["id"] == "work").map(|a| a["tokens"].as_u64()), None, "no such account in settings: not listed");
        let jan = report_in(&app, Some(("2026-01-01".into(), "2026-01-31".into())));
        assert!((jan["used"]["usd"].as_f64().unwrap() - 2.0).abs() < 1e-9 && jan["saved"]["checks"].as_u64() == Some(0));
        assert_eq!(jan["days_from"].as_str(), Some("2026-01-02"));
        // All time: the chats' own totals, as before.
        assert!((report(&app)["used"]["usd"].as_f64().unwrap() - 9.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Input per turn in a repository's chats, before its map and after.
    #[test]
    fn the_map_before_and_after() {
        let dir = crate::test_dir().join(format!("awak-mapcmp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "fn a() {}\n").unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(dir.join("data"), "claude".into(), String::new()).unwrap());
        let root = crate::map::root_of(&repo).unwrap();
        crate::map::update(&app.data, &root).unwrap();
        let now = chrono::Utc::now();
        for (id, cwd) in [("w1", repo.join("src")), ("w2", dir.clone())] {
            let w: crate::app::Workspace = serde_json::from_value(json!({"id": id, "name": id, "cwd": cwd, "kind": "chat", "permission_mode": "default", "status": "idle", "created_at": now, "updated_at": now})).unwrap();
            app.insert(w);
        }
        let turn = |tin, cached| crate::usage_db::Add { n: 1, tin, cached, ..Default::default() };
        crate::usage_db::add_on(&app, "2026-01-02", "w1", "default", "turn", turn(1000, 9000));
        crate::usage_db::add_on(&app, "2026-01-03", "w1", "default", "turn", turn(3000, 7000));
        crate::usage_db::add_on(&app, &crate::usage_db::today(), "w1", "default", "turn", turn(500, 4500));
        crate::usage_db::add_on(&app, &crate::usage_db::today(), "w2", "default", "turn", turn(99_999, 0));
        let m = map_compare(&app);
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!((m[0]["before"]["turns"].as_u64(), m[0]["before"]["input_per_turn"].as_u64(), m[0]["before"]["new_input_per_turn"].as_u64()), (Some(2), Some(10_000), Some(2000)));
        assert_eq!((m[0]["after"]["turns"].as_u64(), m[0]["after"]["input_per_turn"].as_u64()), (Some(1), Some(5000)), "the other folder's chat is not counted");
        assert_eq!(m[0]["change_pct"].as_f64(), Some(-50.0));
        assert_eq!(report(&app)["maps"].as_array().map(|a| a.len()), Some(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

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
        // The best of a few: a busy machine is not a slow report.
        let took = (0..5).map(|_| {
            let t = std::time::Instant::now();
            let _ = report(&app);
            t.elapsed()
        });
        let best = took.min().unwrap();
        assert!(best < std::time::Duration::from_millis(50), "{best:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
