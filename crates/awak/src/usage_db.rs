//! Usage by day, in SQLite (`usage.db` in awak's data folder): what the
//! Usage page's date range adds up. One row per local day, chat, account
//! and kind, added to as things happen (a year is tens of thousands of
//! small rows), so any filter (days, an account, a chat) is one query.
//!
//! Kinds: `turn` (a Claude turn: tokens and their API price), `check:<kind>`
//! (a check awak did without AI), `estimate:search` (the search tool),
//! `compact` (tokens compaction saved), `model` (the cheaper model's saving).

use std::sync::Mutex;

use rusqlite::{Connection, params};

use crate::app::Shared;

static LOCK: Mutex<()> = Mutex::new(());

fn open(app: &Shared) -> rusqlite::Result<Connection> {
    let c = Connection::open(app.data.join("usage.db"))?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS usage (
            day TEXT NOT NULL,
            workspace TEXT NOT NULL,
            account TEXT NOT NULL,
            kind TEXT NOT NULL,
            n INTEGER NOT NULL DEFAULT 0,
            tin INTEGER NOT NULL DEFAULT 0,
            tout INTEGER NOT NULL DEFAULT 0,
            cached INTEGER NOT NULL DEFAULT 0,
            tokens INTEGER NOT NULL DEFAULT 0,
            usd REAL NOT NULL DEFAULT 0,
            PRIMARY KEY (day, workspace, account, kind)
        ) WITHOUT ROWID;",
    )?;
    Ok(c)
}

/// What one event adds.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Add {
    pub n: u64,
    pub tin: u64,
    pub tout: u64,
    pub cached: u64,
    pub tokens: u64,
    pub usd: f64,
}

/// Today, as the Usage page's dates are: the local day.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Adds to today's row for this chat, account and kind. Never fails the
/// caller: a usage count is not worth an error.
pub fn add(app: &Shared, workspace: &str, account: &str, kind: &str, a: Add) {
    add_on(app, &today(), workspace, account, kind, a);
}

pub fn add_on(app: &Shared, day: &str, workspace: &str, account: &str, kind: &str, a: Add) {
    let _g = LOCK.lock().unwrap();
    let r = open(app).and_then(|c| {
        c.execute(
            "INSERT INTO usage (day, workspace, account, kind, n, tin, tout, cached, tokens, usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (day, workspace, account, kind) DO UPDATE SET
               n = n + excluded.n, tin = tin + excluded.tin, tout = tout + excluded.tout,
               cached = cached + excluded.cached, tokens = tokens + excluded.tokens, usd = usd + excluded.usd",
            params![day, workspace, account, kind, a.n as i64, a.tin as i64, a.tout as i64, a.cached as i64, a.tokens as i64, a.usd],
        )
    });
    if let Err(e) = r {
        tracing::warn!("usage.db: {e}");
    }
}

/// A sum over days: per chat, account and kind.
#[derive(Clone, Debug)]
pub struct Row {
    pub workspace: String,
    pub account: String,
    pub kind: String,
    pub add: Add,
    /// Of `n`, on days that have tokens but no price: their dollars are not
    /// known (not $0).
    pub unpriced: u64,
}

/// The rows for local days `from` to `to` (both included), summed over the days.
pub fn sums(app: &Shared, from: &str, to: &str) -> Vec<Row> {
    let _g = LOCK.lock().unwrap();
    let r = open(app).and_then(|c| {
        let mut q = c.prepare(
            "SELECT workspace, account, kind, SUM(n), SUM(tin), SUM(tout), SUM(cached), SUM(tokens), SUM(usd),
                    SUM(CASE WHEN usd <= 0 AND tokens > 0 THEN n ELSE 0 END)
             FROM usage WHERE day BETWEEN ?1 AND ?2 GROUP BY workspace, account, kind",
        )?;
        let rows = q.query_map(params![from, to], |r| {
            Ok(Row {
                workspace: r.get(0)?,
                account: r.get(1)?,
                kind: r.get(2)?,
                add: Add {
                    n: r.get::<_, i64>(3)? as u64,
                    tin: r.get::<_, i64>(4)? as u64,
                    tout: r.get::<_, i64>(5)? as u64,
                    cached: r.get::<_, i64>(6)? as u64,
                    tokens: r.get::<_, i64>(7)? as u64,
                    usd: r.get(8)?,
                },
                unpriced: r.get::<_, i64>(9)? as u64,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<Row>>>()
    });
    r.unwrap_or_else(|e| {
        tracing::warn!("usage.db: {e}");
        vec![]
    })
}

/// Before this day the days were estimated at the migration (see migrate):
/// None when nothing was.
pub fn estimated_until(app: &Shared) -> Option<String> {
    let _g = LOCK.lock().unwrap();
    open(app).ok()?.query_row("SELECT value FROM meta WHERE key = 'estimated_until'", [], |r| r.get::<_, String>(0)).ok()
}

/// Once, on the first start with usage.db (an awak that kept only totals
/// before): each chat's tokens and price so far, spread over the days it
/// ran, by its finished turns per day in its log (the log has when each
/// turn ended; the totals were kept per chat, not per day). An estimate,
/// said so on the Usage page; checks without AI were not dated, so they
/// count from today. Nothing again after that, and a new install has
/// nothing to spread.
pub fn migrate(app: &Shared) {
    {
        let _g = LOCK.lock().unwrap();
        let Ok(c) = open(app) else { return };
        let done: Option<String> = c.query_row("SELECT value FROM meta WHERE key = 'migrated'", [], |r| r.get(0)).ok();
        if done.is_some() {
            return;
        }
    }
    let today = today();
    let mut any = false;
    for w in app.list() {
        if w.tokens_in + w.tokens_out + w.tokens_cached == 0 && w.api_usd == 0.0 {
            continue;
        }
        let days = turns_per_day(app, &w.id, &today);
        let total: u64 = days.values().sum();
        if total == 0 {
            continue;
        }
        let account = w.account.clone().unwrap_or_else(|| crate::app::DEFAULT_ACCOUNT.into());
        let part = |n: u64, d: u64| ((n as f64) * (d as f64) / (total as f64)).round() as u64;
        for (day, n) in &days {
            let f = *n as f64 / total as f64;
            let (tin, tout, cached) = (part(w.tokens_in, *n), part(w.tokens_out, *n), part(w.tokens_cached, *n));
            add_on(app, day, &w.id, &account, "turn", Add { n: *n, tin, tout, cached, tokens: tin + tout + cached, usd: w.api_usd * f });
            if w.saved_compact > 0 {
                add_on(app, day, &w.id, &account, "compact", Add { tokens: part(w.saved_compact, *n), usd: w.saved_compact_usd * f, ..Add::default() });
            }
            if w.saved_model_usd > 0.0 {
                add_on(app, day, &w.id, &account, "model", Add { usd: w.saved_model_usd * f, ..Add::default() });
            }
        }
        any = true;
    }
    let _g = LOCK.lock().unwrap();
    if let Ok(c) = open(app) {
        let _ = c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('migrated', ?1)", params![today]);
        if any {
            let _ = c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('estimated_until', ?1)", params![today]);
        }
    }
}

/// A chat's finished turns per local day, before `before`, from its log.
fn turns_per_day(app: &Shared, id: &str, before: &str) -> std::collections::BTreeMap<String, u64> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(log) = std::fs::read_to_string(app.log_path(id)) else { return out };
    for v in log.lines().filter(|l| l.contains("\"result\"")).filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()) {
        if v["type"] != "result" || !v["parent_tool_use_id"].is_null() || v["subtype"] == "interim" {
            continue;
        }
        let Some(day) = v["ts"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()) else { continue };
        if day.as_str() < before {
            *out.entry(day).or_insert(0) += 1;
        }
    }
    out
}

/// The first day counted (None: nothing yet).
pub fn first_day(app: &Shared) -> Option<String> {
    let _g = LOCK.lock().unwrap();
    open(app).ok()?.query_row("SELECT MIN(day) FROM usage", [], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An awak that kept totals only: each chat's are spread over the days
    /// its turns ended on, once; today's own turns are not, and a second
    /// start changes nothing.
    #[test]
    fn old_totals_are_spread_over_their_days() {
        let dir = crate::test_dir().join(format!("awak-usagemig-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        let w: crate::app::Workspace = serde_json::from_value(serde_json::json!({"id": "w1", "name": "c", "cwd": "/tmp", "kind": "chat", "permission_mode": "default",
            "status": "idle", "created_at": now, "updated_at": now, "tokens_in": 3000, "tokens_out": 300, "tokens_cached": 30000, "api_usd": 3.0})).unwrap();
        app.insert(w);
        let at = |d: &str| format!("{d}T10:00:00+00:00");
        for (i, d) in ["2026-01-02", "2026-01-02", "2026-01-05"].iter().enumerate() {
            let line = serde_json::json!({"type": "result", "result": "ok", "ts": at(d), "seq": i + 1});
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(app.log_path("w1")).unwrap();
            writeln!(f, "{line}").unwrap();
        }
        migrate(&app);
        let local = |d: &str| chrono::DateTime::parse_from_rfc3339(&at(d)).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string();
        let first = sums(&app, &local("2026-01-02"), &local("2026-01-02"));
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].add.n, first[0].add.tin), (2, 2000), "two of three turns: two thirds");
        assert!((first[0].add.usd - 2.0).abs() < 1e-9);
        assert!((sums(&app, "2026-01-01", "2026-01-31").iter().map(|r| r.add.usd).sum::<f64>() - 3.0).abs() < 1e-9, "all of it, spread");
        assert_eq!(estimated_until(&app), Some(today()));
        migrate(&app);
        assert!((sums(&app, "2026-01-01", "2026-01-31").iter().map(|r| r.add.usd).sum::<f64>() - 3.0).abs() < 1e-9, "once only");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rows_add_up_by_day() {
        let dir = crate::test_dir().join(format!("awak-usagedb-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let turn = Add { n: 1, tin: 100, tout: 10, cached: 1000, tokens: 1110, usd: 0.5 };
        add_on(&app, "2026-01-02", "w1", "default", "turn", turn);
        add_on(&app, "2026-01-02", "w1", "default", "turn", turn);
        add_on(&app, "2026-01-03", "w1", "work", "turn", turn);
        add_on(&app, "2026-02-01", "w2", "default", "check:pr", Add { n: 1, tokens: 30_000, usd: 0.01, ..Add::default() });
        let jan = sums(&app, "2026-01-01", "2026-01-31");
        assert_eq!(jan.len(), 2, "per account: {jan:?}");
        let d = jan.iter().find(|r| r.account == "default").unwrap();
        assert_eq!((d.add.n, d.add.tokens), (2, 2220));
        assert!((d.add.usd - 1.0).abs() < 1e-9);
        assert_eq!(sums(&app, "2026-02-01", "2026-02-01")[0].kind, "check:pr");
        assert_eq!(first_day(&app).as_deref(), Some("2026-01-02"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
