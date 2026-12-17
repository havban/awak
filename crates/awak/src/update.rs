//! Self-update from https://awak.sh.
//!
//! The site holds `latest.json` (`{"version", "url"}`, the newest stable
//! release), `beta.json` (the newest prerelease, or the same as latest.json
//! when none is newer) and, per release, `v<version>/` with one binary per
//! platform and `SHA256SUMS`. The beta channel (Settings' `update_channel`)
//! reads beta.json; versions compare as semver, so a beta user switching
//! back to stable waits for a stable version newer than theirs. An update
//! downloads the binary for this platform, checks its SHA-256, and replaces
//! the running executable plus the installed copies (`~/.local/bin/awak`,
//! `~/Applications/awak.app`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// This build is a prerelease (0.4.0-beta.1).
pub const BETA: bool = prerelease(CURRENT);

/// The version as `awak --version` and the about line show it.
pub const LABEL: &str = if BETA { concat!(env!("CARGO_PKG_VERSION"), " (beta)") } else { CURRENT };

const fn prerelease(v: &str) -> bool {
    let b = v.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'-' => return true,
            b'+' => return false,
            _ => i += 1,
        }
    }
    false
}

/// A version with a `-` part is a prerelease (a beta).
pub fn is_beta(version: &str) -> bool {
    prerelease(version.trim())
}

/// The beta channel is on in these settings.
pub fn beta_channel(s: &crate::app::Settings) -> bool {
    s.update_channel == "beta"
}

/// `AWAK_UPDATE_URL` points at another site (tests, a mirror).
pub fn site() -> String {
    std::env::var("AWAK_UPDATE_URL").unwrap_or_else(|_| "https://awak.sh".into()).trim_end_matches('/').into()
}

#[derive(Deserialize, Clone, Debug)]
pub struct Latest {
    pub version: String,
    pub url: String,
}

/// `awak-<version>-macos` (Apple Silicon) or `awak-<version>-linux-<arch>`.
fn asset_name(version: &str) -> anyhow::Result<String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(format!("awak-{version}-macos")),
        ("macos", _) => bail!("there are no prebuilt awak builds for Intel Macs; build from source (see the README)"),
        ("linux", arch @ ("x86_64" | "aarch64")) => Ok(format!("awak-{version}-linux-{arch}")),
        (os, arch) => bail!("no prebuilt awak for {os} {arch}"),
    }
}

/// `candidate` is a later version than `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    compare(candidate, current).is_gt()
}

/// Orders versions as semver does: the numbers first (0.10.0 > 0.9.0),
/// then a prerelease before its release (0.4.0-beta.1 < 0.4.0-beta.2 <
/// 0.4.0); prerelease parts compare as numbers when both are, numbers
/// before words. Build metadata (`+…`) does not count.
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    fn split(v: &str) -> (&str, Option<&str>) {
        let v = v.trim().trim_start_matches('v');
        let v = v.split('+').next().unwrap_or(v);
        v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)))
    }
    let nums = |c: &str, n: usize| {
        let mut v: Vec<u64> = c.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        v.resize(n.max(v.len()), 0);
        v
    };
    let ids = |p: &str| p.split('.').map(|i| i.parse::<u64>().map_err(|_| i.to_string())).collect::<Vec<_>>();
    let ((ac, ap), (bc, bp)) = (split(a), split(b));
    let n = ac.split('.').count().max(bc.split('.').count());
    nums(ac, n).cmp(&nums(bc, n)).then_with(|| match (ap, bp) {
        (None, None) => Equal,
        (None, Some(_)) => Greater,
        (Some(_), None) => Less,
        // Ok (a number) sorts before Err (a word), as semver has it.
        (Some(p), Some(q)) => ids(p).cmp(&ids(q)),
    })
}

fn client() -> reqwest::Client {
    // A download that stalls (no data for 30 s) fails fast, so the retries,
    // the GitHub copy and the newest-release lookup take over; a slow but
    // moving one may take up to 10 minutes.
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .user_agent(concat!("awak/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
}

async fn get(url: &str) -> anyhow::Result<Vec<u8>> {
    // (latest.json; release files go through file_of)
    let resp = client().get(url).send().await.with_context(|| format!("downloading {url}"))?;
    if !resp.status().is_success() {
        bail!("downloading {url}: HTTP {}", resp.status());
    }
    Ok(resp.bytes().await?.to_vec())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The newest published version: the newest stable one, or on the beta
/// channel the newest prerelease if newer (beta.json; a site without it
/// gives latest.json).
pub async fn latest(beta: bool) -> anyhow::Result<Latest> {
    // Ployin caches non-HTML files at the edge; a new query each minute gets
    // a fresh copy.
    let t = chrono::Utc::now().timestamp() / 60;
    if beta && let Ok(l) = get(&format!("{}/beta.json?t={t}", site())).await.and_then(|b| Ok(serde_json::from_slice::<Latest>(&b)?)) {
        return Ok(l);
    }
    let body = get(&format!("{}/latest.json?t={t}", site())).await.map_err(|e| anyhow::anyhow!("could not check {} for updates ({e:#}): check your internet connection", site()))?;
    serde_json::from_slice(&body).context("reading latest.json")
}

/// The newer version, if there is one.
pub async fn check(beta: bool) -> anyhow::Result<Option<Latest>> {
    check_for(CURRENT, beta).await
}

async fn check_for(current: &str, beta: bool) -> anyhow::Result<Option<Latest>> {
    let l = latest(beta).await?;
    // Nothing to offer where there is no prebuilt binary (Intel Macs).
    Ok((newer(&l.version, current) && asset_name(&l.version).is_ok()).then_some(l))
}

/// Writes `bytes` over the executable at `exe` (atomically: write beside it,
/// then rename; a running binary keeps its old file until it exits).
fn replace_exe(exe: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let dir = exe.parent().context("executable has no folder")?;
    let tmp = dir.join(format!(".awak-update-{}", std::process::id()));
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write to {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", exe.display()));
    }
    Ok(())
}

/// Every installed copy that should get the new version: the running binary
/// and, if present, the ones `awak install` made.
fn targets() -> anyhow::Result<Vec<PathBuf>> {
    let exe = std::env::current_exe()?;
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let mut out = vec![exe.clone()];
    for p in [home.join(".local/bin/awak"), home.join("Applications/awak.app/Contents/MacOS/awak")] {
        let same = std::fs::canonicalize(&p).ok() == std::fs::canonicalize(&exe).ok();
        if p.is_file() && !same {
            out.push(p);
        }
    }
    Ok(out)
}

/// Where a release's files are: awak's site, else its GitHub release (the
/// site keeps only the newest stable version and beta, so a version seen
/// a while ago may be gone from it).
fn sources(latest: &Latest) -> [String; 2] {
    [latest.url.trim_end_matches('/').to_string(), format!("https://github.com/havban/awak/releases/download/v{}", latest.version)]
}

/// After an update: the version now running and its release notes, shown
/// until dismissed (whats_new).
static WHATS_NEW: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// The version just updated to and its notes, until dismissed.
pub fn whats_new_now() -> Option<(String, String)> {
    WHATS_NEW.lock().ok().and_then(|w| w.clone())
}

#[cfg(test)]
pub fn set_whats_new(version: &str, notes: &str) {
    *WHATS_NEW.lock().unwrap() = Some((version.into(), notes.into()));
}

pub fn dismiss_whats_new() {
    if let Ok(mut w) = WHATS_NEW.lock() {
        *w = None;
    }
}

/// A release's notes: its GitHub release's text (the tag's message), the
/// title line left out.
async fn notes(version: &str) -> Option<String> {
    let url = format!("https://api.github.com/repos/havban/awak/releases/tags/v{version}");
    let v: serde_json::Value = serde_json::from_slice(&get(&url).await.ok()?).ok()?;
    let body = v["body"].as_str()?;
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("awak ")).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// At start: if awak runs a newer version than last time (it was updated),
/// what is new in it, once: shown under the sidebar and as a notification.
/// The first start of a new install is no update.
pub async fn whats_new(app: crate::app::Shared) {
    let mark = app.data.join("version");
    let before = std::fs::read_to_string(&mark).ok().map(|s| s.trim().to_string());
    if before.as_deref() == Some(CURRENT) {
        return;
    }
    let _ = std::fs::write(&mark, CURRENT);
    // No mark yet: an install from before this note, if it has chats.
    let updated = match &before {
        Some(b) => newer(CURRENT, b),
        None => !app.list().is_empty(),
    };
    if !updated {
        return;
    }
    let notes = notes(CURRENT).await.unwrap_or_default();
    if let Ok(mut w) = WHATS_NEW.lock() {
        *w = Some((CURRENT.to_string(), notes.clone()));
    }
    let first = notes.lines().next().unwrap_or("").trim_start_matches("- ").to_string();
    app.notify(None, format!("Updated to awak {CURRENT}"), if first.is_empty() { "See what's new under the sidebar.".into() } else { first });
}

/// What an update is doing now, for the app to show while it runs.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Progress {
    /// The version being downloaded: the newest, which may be newer than
    /// the one the button offered.
    pub version: String,
    /// What is happening, e.g. "Downloading from awak.sh".
    pub stage: String,
    pub done: u64,
    /// The size, when the server says it.
    pub total: Option<u64>,
}

static PROGRESS: std::sync::Mutex<Option<Progress>> = std::sync::Mutex::new(None);

/// The running update's progress, if one runs.
pub fn progress() -> Option<Progress> {
    PROGRESS.lock().ok().and_then(|p| p.clone())
}

fn set_progress(f: impl FnOnce(&mut Progress)) {
    if let Ok(mut p) = PROGRESS.lock() {
        f(p.get_or_insert_with(Progress::default));
    }
}

fn host_of(url: &str) -> &str {
    if url.contains("github.com") { "GitHub" } else { url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url) }
}

/// How a download went wrong.
enum Fetch {
    /// Not there (404): another source, or a newer version, may have it.
    Missing,
    /// No answer, or the server failed: worth trying again shortly.
    Down(String),
}

async fn fetch(url: &str) -> Result<Vec<u8>, Fetch> {
    let mut resp = client().get(url).send().await.map_err(|e| Fetch::Down(e.to_string()))?;
    match resp.status() {
        s if s.is_success() => {
            let total = resp.content_length();
            set_progress(|p| {
                p.done = 0;
                p.total = total;
            });
            let mut body = Vec::with_capacity(total.unwrap_or(0) as usize);
            while let Some(chunk) = resp.chunk().await.map_err(|e| Fetch::Down(e.to_string()))? {
                body.extend_from_slice(&chunk);
                set_progress(|p| p.done = body.len() as u64);
            }
            Ok(body)
        }
        s if s.as_u16() == 404 || s.as_u16() == 410 => Err(Fetch::Missing),
        s => Err(Fetch::Down(format!("HTTP {s}"))),
    }
}

/// `file` of a release, from the first source that has it; a server that
/// does not answer is tried again after 2, 5 and 15 s.
async fn file_of(latest: &Latest, file: &str) -> Result<Vec<u8>, Fetch> {
    let mut down = None;
    for base in sources(latest) {
        for wait in [0, 2, 5, 15] {
            if wait > 0 {
                let why = down.clone().unwrap_or_default();
                for left in (1..=wait).rev() {
                    set_progress(|p| {
                        p.stage = format!("{} did not answer ({why}); trying again in {left} s", host_of(&base));
                        p.done = 0;
                        p.total = None;
                    });
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
            set_progress(|p| p.stage = format!("{} from {}", if file == "SHA256SUMS" { "Checking" } else { "Downloading" }, host_of(&base)));
            match fetch(&format!("{base}/{file}")).await {
                Ok(b) => return Ok(b),
                Err(Fetch::Missing) => break,
                Err(Fetch::Down(e)) => down = Some(e),
            }
        }
    }
    Err(down.map_or(Fetch::Missing, Fetch::Down))
}

/// What an update installed.
pub struct Installed {
    pub version: String,
    pub paths: Vec<PathBuf>,
}

/// Downloads `latest`, checks it, and installs it. A version that is gone
/// by now (a newer one came out meanwhile) gives way to the newest one.
pub async fn install(latest: &Latest, beta: bool) -> anyhow::Result<Installed> {
    set_progress(|p| *p = Progress { stage: "Looking for the newest release".into(), ..Default::default() });
    let r = install_newest(latest, beta).await;
    if let Ok(mut p) = PROGRESS.lock() {
        *p = None;
    }
    r
}

async fn install_newest(latest: &Latest, beta: bool) -> anyhow::Result<Installed> {
    // The newest now, not the one seen at the last check (a release may
    // have come out since).
    let newest = self::latest(beta).await.ok().filter(|n| newer(&n.version, &latest.version) && asset_name(&n.version).is_ok());
    let latest = newest.as_ref().unwrap_or(latest);
    match install_one(latest).await {
        Err(e) if e.downcast_ref::<Gone>().is_some() => {
            let now = self::latest(beta).await.context("awak's site did not answer: check your internet connection, then try again")?;
            if now.version == latest.version || !newer(&now.version, CURRENT) {
                bail!("awak {} cannot be downloaded right now (not on awak.sh or GitHub); try again in a few minutes", latest.version);
            }
            install_one(&now).await
        }
        r => r,
    }
}

/// A release that neither source has any more.
#[derive(Debug)]
struct Gone;
impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("that version is no longer available")
    }
}
impl std::error::Error for Gone {}

async fn install_one(latest: &Latest) -> anyhow::Result<Installed> {
    set_progress(|p| p.version = latest.version.clone());
    let name = asset_name(&latest.version)?;
    let get = |file: String| async move {
        file_of(latest, &file).await.map_err(|e| match e {
            Fetch::Missing => anyhow::Error::new(Gone),
            Fetch::Down(why) => anyhow::anyhow!("could not reach awak.sh or GitHub ({why}): check your internet connection, then try again"),
        })
    };
    let sums = String::from_utf8(get("SHA256SUMS".into()).await?)?;
    let want = sums
        .lines()
        .find_map(|l| l.split_once(char::is_whitespace).filter(|(_, f)| f.trim().trim_start_matches('*') == name))
        .map(|(h, _)| h.to_lowercase())
        .with_context(|| format!("{name} is not listed in SHA256SUMS"))?;
    let binary = get(name.clone()).await?;
    let got = sha256_hex(&binary);
    if got != want {
        bail!("the download of awak {} did not match its checksum, so it was not installed; try again", latest.version);
    }
    set_progress(|p| p.stage = "Installing".into());
    let paths = targets()?;
    for p in &paths {
        replace_exe(p, &binary)?;
    }
    crate::stats::report("update", &latest.version, Some(CURRENT)).await;
    Ok(Installed { version: latest.version.clone(), paths })
}

/// Starts the (updated) app again and exits this one. The new process waits
/// a moment so this one can release the control socket first.
pub fn restart(app: &crate::app::Shared) -> ! {
    // Its chats' Claudes end first: exiting leaves them running, at work
    // on conversations the next awak resumes in Claudes of its own.
    crate::chat::end_all(app);
    let _ = std::fs::remove_file(&app.socket);
    // `awak serve` as a systemd service: systemd starts it again (a second
    // one started here would race it for the socket).
    // Not a security decision: how this process was started, to start it again the same way.
    let serving = std::env::args().nth(1).as_deref() == Some("serve"); // nosemgrep: rust.lang.security.args.args
    if serving && std::env::var_os("INVOCATION_ID").is_some() {
        std::process::exit(0);
    }
    // Started again the way it was (the app, or `awak serve …`).
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("awak"));
    let _ = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 1; exec \"$0\" \"$@\"", &exe.display().to_string()])
        .args(std::env::args().skip(1)) // nosemgrep: rust.lang.security.args.args
        .stdin(std::process::Stdio::null())
        .spawn();
    std::process::exit(0);
}

/// The channel saved in Settings, read from its file (for the command
/// line; the app saves settings as they change).
pub fn saved_beta(data: &Path) -> bool {
    let v: serde_json::Value = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v["update_channel"] == "beta"
}

/// Sets the channel in the settings file, for when awak is not running
/// (a running one is asked instead, or it would write its own over it).
pub fn save_channel(data: &Path, channel: &str) -> anyhow::Result<()> {
    let file = data.join("settings.json");
    let mut v: serde_json::Value = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).context("reading settings.json")?,
        Err(_) => serde_json::json!({}),
    };
    v["update_channel"] = serde_json::json!(channel);
    std::fs::create_dir_all(data)?;
    std::fs::write(&file, serde_json::to_vec_pretty(&v)?)?;
    Ok(())
}

/// "awak 0.4.0-beta.2 (beta)": a beta is named so.
fn named(version: &str) -> String {
    if is_beta(version) { format!("awak {version} (beta)") } else { format!("awak {version}") }
}

/// `awak update [--check] [--force] [--beta]`; `beta`: the beta channel.
pub async fn cli(check_only: bool, force: bool, beta: bool) -> anyhow::Result<()> {
    let l = latest(beta).await?;
    let available = newer(&l.version, CURRENT);
    // Never back to an older version, even with --force (a beta user on
    // the stable channel waits for a newer stable one).
    let older = newer(CURRENT, &l.version);
    if check_only || !(available || (force && !older)) {
        if available {
            println!("{} is available (you have {CURRENT}). Run: awak update{}", named(&l.version), if beta { " --beta" } else { "" });
        } else if older {
            println!("{} is newer than the newest {} version ({}); updates resume when a newer one is out.", named(CURRENT), if beta { "beta" } else { "stable" }, l.version);
        } else {
            println!("awak {CURRENT} is the latest version.");
        }
        return Ok(());
    }
    println!("Downloading {}…", named(&l.version));
    let done = install(&l, beta).await?;
    for p in &done.paths {
        println!("Updated {}", p.display());
    }
    println!("awak {CURRENT} → {}. Restart the app to use it.", done.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_download_reports_its_progress() {
        let body = vec![7u8; 300_000];
        let served = body.clone();
        let app = axum::Router::new().route("/f", axum::routing::get(move || async move { served }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        set_progress(|p| p.stage = "Downloading".into());
        let got = fetch(&format!("http://{addr}/f")).await.ok().unwrap();
        assert_eq!(got, body);
        let p = progress().unwrap();
        assert_eq!((p.done, p.total), (300_000, Some(300_000)));
        assert_eq!(host_of("https://github.com/havban/awak/releases/download/v1"), "GitHub");
        assert_eq!(host_of("https://awak.sh/v0.3.0"), "awak.sh");
    }

    #[test]
    fn version_order() {
        assert!(newer("0.2.10", "0.2.9"));
        assert!(newer("v0.3.0", "0.2.9"));
        assert!(!newer("0.2.3", "0.2.3"));
        assert!(!newer("0.2.2", "0.2.3"));
        // Prereleases: before their release, after the one before it.
        let order = ["0.3.18", "0.3.19", "0.4.0-alpha", "0.4.0-beta", "0.4.0-beta.1", "0.4.0-beta.2", "0.4.0-beta.10", "0.4.0-beta.x", "0.4.0", "0.4.1", "0.10.0"];
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(compare(a, b), i.cmp(&j), "{a} against {b}");
            }
        }
        assert!(!newer("0.4.0+build.5", "0.4.0") && !newer("0.4", "0.4.0"));
        assert!(is_beta("0.4.0-beta.1") && !is_beta("0.3.19") && !is_beta("0.4.0+exp-1"));
        assert!(!prerelease("0.3.18") && prerelease("0.4.0-beta.1"));
        assert_eq!(LABEL.ends_with(" (beta)"), BETA);
    }

    /// The channels against a site serving latest.json and beta.json.
    #[tokio::test]
    async fn channels() {
        type Files = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>;
        let files: Files = Default::default();
        let served = files.clone();
        let app = axum::Router::new().route(
            "/{file}",
            axum::routing::get(move |axum::extract::Path(f): axum::extract::Path<String>| {
                let served = served.clone();
                async move { served.lock().unwrap().get(&f).cloned().ok_or(axum::http::StatusCode::NOT_FOUND) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        // Only this test reads the variable.
        unsafe { std::env::set_var("AWAK_UPDATE_URL", format!("http://{addr}/")) };
        let put = |name: &str, v: Option<&str>| {
            let mut f = files.lock().unwrap();
            match v {
                Some(v) => f.insert(name.into(), format!(r#"{{"version":"{v}","url":"http://{addr}/v{v}"}}"#)),
                None => f.remove(name),
            };
        };
        let offered = |current: &'static str, beta: bool| async move { check_for(current, beta).await.unwrap().map(|l| l.version) };
        // An old site: latest.json only; the beta channel falls back to it.
        put("latest.json", Some("0.3.19"));
        assert_eq!(latest(true).await.unwrap().version, "0.3.19");
        assert_eq!(offered("0.3.18", true).await.as_deref(), Some("0.3.19"));
        // A beta out: only the beta channel sees it.
        put("beta.json", Some("0.4.0-beta.1"));
        assert_eq!(latest(false).await.unwrap().version, "0.3.19");
        assert_eq!(offered("0.3.18", false).await.as_deref(), Some("0.3.19"));
        assert_eq!(offered("0.3.19", false).await, None);
        assert_eq!(offered("0.3.19", true).await.as_deref(), Some("0.4.0-beta.1"));
        assert_eq!(offered("0.4.0-beta.1", true).await, None);
        // Back on stable from a beta: no downgrade, nor with a stable fix out.
        put("beta.json", Some("0.4.0-beta.2"));
        assert_eq!(offered("0.4.0-beta.1", true).await.as_deref(), Some("0.4.0-beta.2"));
        assert_eq!(offered("0.4.0-beta.2", false).await, None);
        put("latest.json", Some("0.3.20"));
        assert_eq!(offered("0.4.0-beta.2", false).await, None);
        // The release: beta.json names it too, so beta users move to it.
        put("latest.json", Some("0.4.0"));
        put("beta.json", Some("0.4.0"));
        assert_eq!(offered("0.4.0-beta.2", true).await.as_deref(), Some("0.4.0"));
        assert_eq!(offered("0.4.0-beta.2", false).await.as_deref(), Some("0.4.0"));
        // The site down: an error, on either channel.
        files.lock().unwrap().clear();
        assert!(latest(true).await.is_err() && latest(false).await.is_err());
    }

    #[test]
    fn the_channel_in_the_settings_file() {
        let dir = crate::test_dir().join("awak-update-channel");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!saved_beta(&dir));
        save_channel(&dir, "beta").unwrap();
        assert!(saved_beta(&dir));
        // Other settings stay as they were.
        std::fs::write(dir.join("settings.json"), r#"{"backup_hours": 6, "update_channel": "beta"}"#).unwrap();
        save_channel(&dir, "stable").unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!((v["backup_hours"].as_u64(), v["update_channel"].as_str()), (Some(6), Some("stable")));
        assert!(!saved_beta(&dir));
        let s: crate::app::Settings = serde_json::from_value(v).unwrap();
        assert!(!beta_channel(&s) && !beta_channel(&crate::app::Settings::default()));
    }

    #[test]
    fn a_release_has_a_second_source() {
        let l = Latest { version: "0.2.65".into(), url: "https://awak.sh/v0.2.65/".into() };
        assert_eq!(sources(&l), ["https://awak.sh/v0.2.65".to_string(), "https://github.com/havban/awak/releases/download/v0.2.65".to_string()]);
    }

    #[test]
    fn checksums_are_hex_sha256() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn replaces_a_file_in_place() {
        let dir = crate::test_dir().join("awak-update-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("awak");
        std::fs::write(&exe, b"old").unwrap();
        replace_exe(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "temporary file left behind");
    }
}
