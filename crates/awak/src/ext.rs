//! Teams through the user's own Chrome: the "awak for Teams" extension
//! (crates/awak/extension/) keeps a pinned Teams tab of its own there and
//! asks awak, on 127.0.0.1 only, what to do in it (read a page, type a
//! reply, click a button). awak hands out jobs and waits for the answers;
//! no AI, and nothing leaves the computer. browser.rs sends all Teams work
//! here; the hidden Chrome is only for other sites.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};

use crate::app::Shared;

/// The port the extension calls (its options say the same by default).
pub const PORT: u16 = 3209;

/// The extension's files, written out by "Get the extension".
const FILES: &[(&str, &[u8])] = &[
    ("manifest.json", include_bytes!("../extension/manifest.json")),
    ("background.js", include_bytes!("../extension/background.js")),
    ("hook.js", include_bytes!("../extension/hook.js")),
    ("options.html", include_bytes!("../extension/options.html")),
    ("options.js", include_bytes!("../extension/options.js")),
    ("icons/icon-16.png", include_bytes!("../extension/icons/icon-16.png")),
    ("icons/icon-32.png", include_bytes!("../extension/icons/icon-32.png")),
    ("icons/icon-48.png", include_bytes!("../extension/icons/icon-48.png")),
    ("icons/icon-128.png", include_bytes!("../extension/icons/icon-128.png")),
];

/// The manifest, as text.
fn manifest() -> &'static str {
    std::str::from_utf8(FILES[0].1).unwrap_or_default()
}

/// How long the extension holds a request for the next job.
const POLL: Duration = Duration::from_secs(20);
/// Not heard from in this long: not connected.
const GONE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Ext {
    /// The version the extension in Chrome says it is ("" before 1.0.5,
    /// which said nothing).
    version: Mutex<Option<String>>,
    jobs: Mutex<VecDeque<Value>>,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    seen: Mutex<Option<Instant>>,
    more: Notify,
    next: AtomicU64,
}

static EXT: std::sync::LazyLock<Ext> = std::sync::LazyLock::new(Ext::default);

/// When awak started listening: the extension (its worker woken by
/// Chrome's alarm at most a minute later) reaches it some time after.
static STARTED: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

/// How long a job waits for the extension to come (after awak starts, or
/// after Chrome stopped its worker for a while).
const COMING: Duration = Duration::from_secs(75);

/// The Teams tab is one: a chat's steps there (open, click Reply, attach,
/// type, send) must not be cut into by another chat or a watch moving the
/// tab. A chat holds it from its first Teams step until its turn ends, or
/// HOLD after its last step; the others wait their turn.
#[derive(Default)]
pub struct Lock {
    cur: Mutex<Option<(String, Instant)>>,
    freed: Notify,
}

const HOLD: Duration = Duration::from_secs(90);

static LOCK: std::sync::LazyLock<Lock> = std::sync::LazyLock::new(Lock::default);

impl Lock {
    /// Takes (or keeps) the tab for `owner`, waiting up to `queue`; Err:
    /// who still has it.
    async fn take(&self, owner: &str, queue: Duration) -> Result<(), String> {
        let deadline = Instant::now() + queue;
        loop {
            let freed = self.freed.notified();
            let wake = {
                let mut cur = self.cur.lock().unwrap();
                let now = Instant::now();
                match &*cur {
                    Some((o, until)) if o != owner && *until > now => *until,
                    _ => {
                        *cur = Some((owner.to_string(), now + HOLD));
                        return Ok(());
                    }
                }
            };
            if Instant::now() >= deadline {
                return Err(self.cur.lock().unwrap().as_ref().map(|c| c.0.clone()).unwrap_or_default());
            }
            let _ = tokio::time::timeout_at(wake.min(deadline).into(), freed).await;
        }
    }

    fn release(&self, owner: &str) {
        let mut cur = self.cur.lock().unwrap();
        if cur.as_ref().is_some_and(|c| c.0 == owner) {
            *cur = None;
            self.freed.notify_waiters();
        }
    }
}

/// Takes the Teams tab for a chat (or awak), waiting up to 5 minutes for
/// the one using it; Err: who has it.
pub async fn take(owner: &str) -> Result<(), String> {
    LOCK.take(owner, Duration::from_secs(300)).await
}

/// Takes it only if free now (a watch looks again later instead of waiting).
pub async fn try_take(owner: &str) -> bool {
    LOCK.take(owner, Duration::ZERO).await.is_ok()
}

/// Its turn ended, or a watch has read: the next one may go.
pub fn release(owner: &str) {
    LOCK.release(owner);
}

/// The extension's version that comes with this awak.
pub fn bundled() -> String {
    serde_json::from_str::<Value>(manifest()).ok().and_then(|m| m["version"].as_str().map(str::to_string)).unwrap_or_default()
}

/// Older than this awak's: (the one in Chrome, this awak's). Before 1.0.5
/// the extension did not say its version.
pub fn outdated() -> Option<(String, String)> {
    let have = EXT.version.lock().unwrap().clone()?;
    let want = bundled();
    older(&have, &want).then(|| (if have.is_empty() { "older than 1.0.5".into() } else { have }, want))
}

pub fn older(have: &str, want: &str) -> bool {
    let v = |s: &str| s.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    have.is_empty() || v(have) < v(want)
}

/// What to tell the user about an old extension.
pub fn outdated_note() -> Option<String> {
    outdated().map(|(have, want)| {
        format!("The awak for Teams extension in Chrome is out of date ({have}; this awak comes with {want}). In chrome://extensions, click reload on it (awak keeps the folder {} up to date), or load that folder if yours is elsewhere (or set yours in Settings → Slack and Teams → Extension folder).", folder())
    })
}

/// Whether the extension asked for work lately.
pub fn connected() -> bool {
    EXT.seen.lock().unwrap().is_some_and(|t| t.elapsed() < GONE)
}

/// Not heard from yet, but awak started only just: it is on its way.
pub fn connecting() -> bool {
    !connected() && EXT.seen.lock().unwrap().is_none() && STARTED.elapsed() < Duration::from_secs(180)
}

/// Gives the extension a job and waits for its answer: {ok, error?, title,
/// url, text}.
pub async fn ask(mut job: Value, wait: Duration) -> anyhow::Result<Value> {
    ask_in(&EXT, &mut job, wait).await
}

async fn ask_in(ext: &Ext, job: &mut Value, wait: Duration) -> anyhow::Result<Value> {
    // Not here yet: give it time to come before saying so.
    let until = Instant::now() + COMING.min(wait);
    while !ext.seen.lock().unwrap().is_some_and(|t| t.elapsed() < GONE) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if !ext.seen.lock().unwrap().is_some_and(|t| t.elapsed() < GONE) {
        bail!("the awak for Teams extension is not connected: open Chrome (with the extension on, and the token from awak's Settings → Slack and Teams in its options)");
    }
    let id = ext.next.fetch_add(1, Ordering::Relaxed) + 1;
    job["id"] = json!(id);
    let (tx, rx) = oneshot::channel();
    ext.waiting.lock().unwrap().insert(id, tx);
    ext.jobs.lock().unwrap().push_back(job.clone());
    ext.more.notify_one();
    let r = tokio::time::timeout(wait, rx).await;
    ext.waiting.lock().unwrap().remove(&id);
    ext.jobs.lock().unwrap().retain(|j| j["id"] != json!(id));
    let r = r.map_err(|_| anyhow!("the Teams tab in Chrome did not answer in {} s", wait.as_secs()))?.map_err(|_| anyhow!("the extension went away"))?;
    if r["ok"] != true {
        let err = r["error"].as_str().unwrap_or("the extension could not do it");
        // A job an old extension does not know: say what to do.
        if err.starts_with("unknown job") {
            bail!("{}", outdated_note().unwrap_or_else(|| format!("The awak for Teams extension in Chrome is out of date: reload it in chrome://extensions (awak keeps {} up to date).", folder())));
        }
        bail!("{err}");
    }
    Ok(r)
}

/// The next job, waiting up to POLL for one; Null when none.
async fn next_in(ext: &Ext) -> Value {
    *ext.seen.lock().unwrap() = Some(Instant::now());
    let until = Instant::now() + POLL;
    loop {
        let more = ext.more.notified();
        if let Some(j) = ext.jobs.lock().unwrap().pop_front() {
            return j;
        }
        if tokio::time::timeout_at(until.into(), more).await.is_err() {
            *ext.seen.lock().unwrap() = Some(Instant::now());
            return Value::Null;
        }
    }
}

fn answer_in(ext: &Ext, r: Value) {
    *ext.seen.lock().unwrap() = Some(Instant::now());
    if let Some(tx) = r["id"].as_u64().and_then(|id| ext.waiting.lock().unwrap().remove(&id)) {
        let _ = tx.send(r);
    }
}

#[derive(Clone)]
struct Web {
    token: std::sync::Arc<String>,
}

fn allowed(web: &Web, h: &HeaderMap) -> bool {
    h.get("x-awak-token").and_then(|v| v.to_str().ok()).is_some_and(|t| crate::web::same(t, &web.token))
}

async fn next(State(web): State<Web>, h: HeaderMap) -> Response {
    if !allowed(&web, &h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let version = h.get("x-awak-ext").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    EXT.version.lock().unwrap().replace(version.clone());
    // Older, and able to reload itself (1.0.5 on): once, it picks up the
    // newer files awak wrote to its folder.
    if !version.is_empty() && older(&version, &bundled()) {
        match old_extension(&version) {
            Some("reload") => {
                // Its folder current first, so the reload picks up these files.
                let dir = SYNCED.lock().unwrap().clone();
                if let Some(d) = dir
                    && let Err(e) = sync(&d)
                {
                    tracing::warn!("Teams extension folder {}: {e:#}", d.display());
                }
                EXT.jobs.lock().unwrap().push_front(json!({"id": 0, "kind": "reload"}));
            }
            Some(_) => {
                if let Some(app) = APP.get() {
                    app.notify_urgent(
                        None,
                        format!("The awak for Teams extension is still {version}"),
                        format!("It reloaded but did not update: Chrome loads it from another folder. In chrome://extensions remove it, then Load unpacked: {}", folder()),
                    );
                }
            }
            None => {}
        }
    }
    Json(next_in(&EXT).await).into_response()
}

async fn result(State(web): State<Web>, h: HeaderMap, Json(r): Json<Value>) -> Response {
    if !allowed(&web, &h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    answer_in(&EXT, r);
    StatusCode::NO_CONTENT.into_response()
}

fn router(token: String) -> Router {
    Router::new().route("/ext/next", get(next)).route("/ext/result", post(result)).with_state(Web { token: std::sync::Arc::new(token) })
}

/// Listens for the extension on 127.0.0.1 (AWAK_EXT_PORT overrides the port).
pub async fn serve(app: Shared) {
    std::sync::LazyLock::force(&STARTED);
    let _ = APP.set(app.clone());
    // The extension's folder, kept current: an old extension loaded from
    // it only needs a reload (newer ones reload themselves).
    match dir(&app) {
        Ok(d) => {
            if let Err(e) = sync(&d) {
                tracing::warn!("Teams extension folder {}: {e:#}", d.display());
            }
            *SYNCED.lock().unwrap() = Some(d);
        }
        Err(e) => tracing::warn!("Teams extension folder: {e:#}"),
    }
    let port = std::env::var("AWAK_EXT_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    let token = match crate::web::token(&app.data) {
        Ok(t) => t,
        Err(e) => return tracing::warn!("Teams extension: no token: {e:#}"),
    };
    match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => {
            if let Err(e) = axum::serve(l, router(token)).await {
                tracing::warn!("Teams extension listener: {e}");
            }
        }
        Err(e) => tracing::warn!("Teams extension: cannot listen on 127.0.0.1:{port}: {e}"),
    }
}

/// The folder awak keeps the extension in (for the notes and the reload).
static SYNCED: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// awak, to tell the user (set when it starts listening).
static APP: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();

/// The old version asked to reload, when, and whether the user was told it
/// came back old all the same.
static RELOAD: Mutex<Option<(String, Instant, bool)>> = Mutex::new(None);

/// What to do about an older extension that asks for work: reload it once
/// (it picks up the newer files awak keeps in its folder); back a while
/// later and still old, Chrome loads it from another folder: the user is
/// told, once, which folder to load. None: nothing.
fn old_extension(version: &str) -> Option<&'static str> {
    let mut r = RELOAD.lock().unwrap();
    match r.as_mut() {
        Some((v, at, told)) if v == version => {
            if !*told && at.elapsed() > Duration::from_secs(30) {
                *told = true;
                return Some("tell");
            }
            None
        }
        _ => {
            *r = Some((version.to_string(), Instant::now(), false));
            Some("reload")
        }
    }
}

/// That folder, for the user.
fn folder() -> String {
    SYNCED.lock().unwrap().as_ref().map_or_else(|| "~/Downloads/awak-teams-extension".into(), |d| d.display().to_string())
}

/// The folder awak writes the extension to and keeps up to date: the one
/// set in Settings, else ~/Downloads/awak-teams-extension (Chrome's "Load
/// unpacked" cannot easily reach ~/Library), else awak's data folder.
pub fn dir(app: &Shared) -> anyhow::Result<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    dir_from(app.settings().teams_extension_dir.as_deref(), home.as_deref(), &app.data)
}

/// dir(), from the setting, the home folder and awak's data folder.
pub fn dir_from(set: Option<&str>, home: Option<&std::path::Path>, data: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    match set.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            let p = std::path::PathBuf::from(match (s.strip_prefix('~'), home) {
                (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", h.display()),
                _ => crate::ops::expand(s),
            });
            if !p.is_absolute() {
                bail!("the extension folder must be a full path (like ~/apps/awak-teams-extension), not {s}");
            }
            Ok(p)
        }
        None => Ok(match home.map(|h| h.join("Downloads")).filter(|d| d.is_dir()) {
            Some(d) => d.join("awak-teams-extension"),
            None => data.join("chrome-extension"),
        }),
    }
}

/// The version of the extension in `dir`, if there is one.
fn version_in(dir: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(dir.join("manifest.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|m| m["version"].as_str().map(str::to_string))
}

/// Whether awak may write into `dir`: missing, empty, or awak's extension
/// already. Someone else's files are never written over.
pub fn ours(dir: &std::path::Path) -> anyhow::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    if !dir.is_dir() {
        bail!("{} is a file, not a folder", dir.display());
    }
    let empty = std::fs::read_dir(dir)?.next().is_none();
    let name = std::fs::read_to_string(dir.join("manifest.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|m| m["name"].as_str().map(str::to_string));
    if !empty && name.as_deref() != Some("awak for Teams") {
        bail!("{} has other files in it (not the awak for Teams extension): choose an empty folder, or the one Chrome loads the extension from", dir.display());
    }
    Ok(())
}

/// Writes the extension that comes with this awak into `dir`, each file
/// whole (written aside, then renamed), so Chrome never reads half a file.
fn write_into(dir: &std::path::Path) -> anyhow::Result<()> {
    ours(dir)?;
    std::fs::create_dir_all(dir.join("icons"))?;
    for (name, body) in FILES {
        let to = dir.join(name);
        let tmp = to.with_extension("awak-part");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, &to)?;
    }
    Ok(())
}

/// Rewrites `dir` when the extension there is older than this awak's;
/// Some(version) when it did. A folder with none, or a newer one, is left
/// alone.
pub fn sync(dir: &std::path::Path) -> anyhow::Result<Option<String>> {
    match version_in(dir) {
        Some(v) if older(&v, &bundled()) => {
            write_into(dir)?;
            Ok(Some(bundled()))
        }
        _ => Ok(None),
    }
}

/// Sync now (and a newly chosen folder): this awak's extension written to
/// its folder; the folder and the version written.
pub fn sync_now(app: &Shared) -> anyhow::Result<(std::path::PathBuf, String)> {
    let d = write_files(app)?;
    Ok((d, bundled()))
}

/// After Settings were saved: a new extension folder is written at once.
pub fn settings_saved(app: &Shared, before: &crate::app::Settings) -> Option<anyhow::Result<(std::path::PathBuf, String)>> {
    (before.teams_extension_dir != app.settings().teams_extension_dir).then(|| sync_now(app))
}

/// Get the extension: the copy that comes with this awak (the version it
/// talks to), written to its folder. Returns the folder and where it came
/// from.
pub async fn fetch_files(app: &Shared) -> anyhow::Result<(std::path::PathBuf, &'static str)> {
    Ok((write_files(app)?, "the copy built into awak"))
}

/// Writes the extension's files to its folder (dir) and returns it.
pub fn write_files(app: &Shared) -> anyhow::Result<std::path::PathBuf> {
    let d = dir(app)?;
    write_into(&d)?;
    *SYNCED.lock().unwrap() = Some(d.clone());
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_job_goes_to_the_extension_and_back() {
        let ext = std::sync::Arc::new(Ext::default());
        let mut job = json!({"kind": "read", "url": "https://teams.microsoft.com/v2/"});
        assert!(ask_in(&ext, &mut job.clone(), Duration::from_secs(1)).await.unwrap_err().to_string().contains("not connected"));
        // It comes a moment after the job was asked for: the job waits.
        let e = ext.clone();
        let tab = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let j = next_in(&e).await;
            assert_eq!(j["kind"], "read");
            answer_in(&e, json!({"id": j["id"], "ok": true, "text": "Activity\nLee mentioned you"}));
            let j = next_in(&e).await;
            answer_in(&e, json!({"id": j["id"], "ok": false, "error": "no reply box"}));
        });
        let r = ask_in(&ext, &mut job, Duration::from_secs(5)).await.unwrap();
        assert!(r["text"].as_str().unwrap().contains("Lee"));
        let e = ask_in(&ext, &mut json!({"kind": "type", "text": "hi"}), Duration::from_secs(5)).await.unwrap_err();
        assert_eq!(e.to_string(), "no reply box");
        tab.await.unwrap();
        assert!(ext.jobs.lock().unwrap().is_empty() && ext.waiting.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_unanswered_job_is_taken_back() {
        let ext = Ext::default();
        *ext.seen.lock().unwrap() = Some(Instant::now());
        let e = ask_in(&ext, &mut json!({"kind": "read"}), Duration::from_millis(100)).await.unwrap_err();
        assert!(e.to_string().contains("did not answer"));
        assert!(ext.jobs.lock().unwrap().is_empty(), "not left for the extension to do later");
    }

    #[tokio::test]
    async fn one_chat_at_a_time_in_the_teams_tab() {
        let lock = std::sync::Arc::new(Lock::default());
        lock.take("a", Duration::ZERO).await.unwrap();
        lock.take("a", Duration::ZERO).await.unwrap();
        assert_eq!(lock.take("b", Duration::from_millis(50)).await, Err("a".to_string()), "b waits, then hears who has it");
        let l = lock.clone();
        let b = tokio::spawn(async move { l.take("b", Duration::from_secs(5)).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        lock.release("a");
        assert_eq!(b.await.unwrap(), Ok(()), "a's turn ended: b goes");
        lock.release("a");
        assert!(lock.take("c", Duration::ZERO).await.is_err(), "a cannot free b's hold");
    }

    #[test]
    fn an_old_extension_is_told_from_a_current_one() {
        assert!(older("", "1.0.5"), "said nothing: before 1.0.5");
        assert!(older("1.0.4", "1.0.5") && older("1.0.9", "1.1.0"));
        assert!(!older("1.0.5", "1.0.5") && !older("1.1.0", "1.0.9"));
        assert!(!bundled().is_empty());
    }

    #[test]
    fn the_extension_folder_is_chosen_and_kept_safe() {
        let base = crate::test_dir().join(format!("awak-extdir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (home, data) = (base.join("home"), base.join("data"));
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        // Default, ~ and a full path; a relative one is refused.
        assert_eq!(dir_from(None, Some(&home), &data).unwrap(), home.join("Downloads/awak-teams-extension"));
        assert_eq!(dir_from(None, None, &data).unwrap(), data.join("chrome-extension"));
        assert_eq!(dir_from(Some("~/apps/awak/ext"), Some(&home), &data).unwrap(), home.join("apps/awak/ext"));
        assert_eq!(dir_from(Some("  "), Some(&home), &data).unwrap(), home.join("Downloads/awak-teams-extension"));
        assert_eq!(dir_from(Some("/opt/ext"), Some(&home), &data).unwrap(), std::path::PathBuf::from("/opt/ext"));
        assert!(dir_from(Some("apps/ext"), Some(&home), &data).is_err());
        // Someone else's files: refused, and left as they were.
        let foreign = base.join("foreign");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("notes.txt"), "mine").unwrap();
        assert!(write_into(&foreign).unwrap_err().to_string().contains("other files"));
        assert!(!foreign.join("manifest.json").exists());
        // Another extension's manifest is not awak's either.
        std::fs::write(foreign.join("manifest.json"), r#"{"name":"Other","version":"1.0"}"#).unwrap();
        assert!(ours(&foreign).is_err());
        // Empty or missing: written; then a matching folder is left alone,
        // an older one rewritten.
        let ext = base.join("ext");
        assert_eq!(sync(&ext).unwrap(), None, "no extension there: nothing to sync");
        write_into(&ext).unwrap();
        assert_eq!(version_in(&ext).unwrap(), bundled());
        assert!(std::fs::read_dir(&ext).unwrap().all(|e| !e.unwrap().path().to_string_lossy().ends_with("awak-part")));
        assert_eq!(sync(&ext).unwrap(), None, "same version: left alone");
        std::fs::write(ext.join("manifest.json"), r#"{"name":"awak for Teams","version":"1.0.1"}"#).unwrap();
        assert_eq!(sync(&ext).unwrap(), Some(bundled()));
        assert_eq!(version_in(&ext).unwrap(), bundled());
        std::fs::write(ext.join("manifest.json"), r#"{"name":"awak for Teams","version":"99.0.0"}"#).unwrap();
        assert_eq!(sync(&ext).unwrap(), None, "a newer one: not downgraded");
        // The notes name the folder in use.
        *SYNCED.lock().unwrap() = Some(home.join("apps/awak/ext"));
        assert!(folder().ends_with("apps/awak/ext"));
        *EXT.version.lock().unwrap() = Some("1.0.1".into());
        assert!(outdated_note().unwrap().contains(&home.join("apps/awak/ext").display().to_string()));
        *EXT.version.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_files_are_a_loadable_extension() {
        let m: Value = serde_json::from_str(manifest()).unwrap();
        assert_eq!(m["manifest_version"], 3);
        let has = |f: &str| FILES.iter().any(|(n, _)| *n == f);
        for (name, _) in FILES {
            assert!(manifest().contains(name) || *name == "manifest.json" || *name == "options.js", "{name} is used");
        }
        // Every file the manifest names is in the copy built into awak.
        let mut named: Vec<String> = vec![m["background"]["service_worker"].as_str().unwrap().into(), m["options_page"].as_str().unwrap().into()];
        named.extend(m["content_scripts"].as_array().unwrap().iter().flat_map(|c| c["js"].as_array().unwrap().iter().map(|j| j.as_str().unwrap().to_string())));
        named.extend(m["icons"].as_object().unwrap().values().map(|v| v.as_str().unwrap().to_string()));
        for f in named {
            assert!(has(&f), "{f} is named by the manifest but not built in");
        }
        // The Chrome Web Store's limits.
        assert!(m["description"].as_str().unwrap().chars().count() <= 132);
        assert!(has("icons/icon-128.png"));
        let bg = std::str::from_utf8(FILES[1].1).unwrap();
        assert!(bg.contains("/ext/next") && bg.contains("X-Awak-Token"));
    }
}
