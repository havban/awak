//! A background browser for reading Teams (and other sites the user is
//! signed in to) without opening tabs in their Chrome: headless Chrome on a
//! copy of their Chrome profile, so it has their sign-ins. Chrome locks a
//! profile while it runs and refuses remote control of the usual one, so
//! awak copies it (without caches) into its own folder, once; sign-ins then
//! renew in the copy. Agents use it through awak's MCP server
//! (browser_open, browser_run), over Chrome's DevTools protocol.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::process::Child;
use tokio_tungstenite::tungstenite::Message;

use crate::app::Shared;

/// The running headless Chrome (one for awak).
#[derive(Default)]
pub struct Browser {
    child: Option<Child>,
    port: u16,
}

/// Page text longer than this is cut (the end kept: the newest messages).
const MAX_TEXT: usize = 60_000;

/// Chrome, Chromium or Edge on this computer (AWAK_CHROME overrides).
pub fn chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AWAK_CHROME") {
        return Some(p.into());
    }
    let mut c: Vec<PathBuf> = vec![
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(),
        "/Applications/Chromium.app/Contents/MacOS/Chromium".into(),
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge".into(),
    ];
    for dir in std::env::var("PATH").unwrap_or_default().split(':') {
        for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
            c.push(Path::new(dir).join(name));
        }
    }
    c.into_iter().find(|p| p.is_file())
}

/// The user's Chrome folder, the one with "Local State" (AWAK_CHROME_PROFILE
/// overrides).
pub fn profile_source() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AWAK_CHROME_PROFILE") {
        return Some(p.into());
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    [home.join("Library/Application Support/Google/Chrome"), home.join(".config/google-chrome"), home.join(".config/chromium")]
        .into_iter()
        .find(|p| p.join("Local State").is_file())
}

/// A Chrome profile: its folder ("Default", "Profile 1") and what Chrome
/// calls it (its name, and the account signed in to it).
#[derive(serde::Serialize, Clone, Debug)]
pub struct Profile {
    pub dir: String,
    pub name: String,
    pub user: String,
}

/// The user's Chrome profiles, the last used first (from "Local State").
pub fn profiles() -> Vec<Profile> {
    let Some(src) = profile_source() else { return vec![] };
    let state: Value = std::fs::read_to_string(src.join("Local State")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let last = state["profile"]["last_used"].as_str().unwrap_or("Default").to_string();
    let mut list: Vec<Profile> = state["profile"]["info_cache"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(dir, _)| src.join(dir).is_dir())
        .map(|(dir, v)| Profile { dir: dir.clone(), name: v["name"].as_str().unwrap_or(dir).to_string(), user: v["user_name"].as_str().unwrap_or("").to_string() })
        .collect();
    list.sort_by_key(|p| (p.dir != last, p.dir.clone()));
    if list.is_empty() && src.join("Default").is_dir() {
        list.push(Profile { dir: "Default".into(), name: "Default".into(), user: String::new() });
    }
    list
}

/// The profile to copy: the one chosen in Settings, else the last used.
pub fn chosen_profile(app: &Shared) -> String {
    let want = app.settings().background_browser_profile;
    let all = profiles();
    all.iter().find(|p| !want.is_empty() && p.dir == want).or(all.first()).map(|p| p.dir.clone()).unwrap_or_else(|| "Default".into())
}

/// Folders not worth copying: caches, rebuilt by Chrome.
const SKIP: &[&str] = &["Cache", "Code Cache", "GPUCache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "GrShaderCache", "ShaderCache", "GraphiteDawnCache", "Media Cache", "CacheStorage", "ScriptCache", "Crashpad", "component_crx_cache", "extensions_crx_cache", "Safe Browsing", "OptimizationGuidePredictionModels", "optimization_guide_model_store", "screen_ai", "WasmTtsEngine", "Extensions"];

/// A file's bytes only. std::fs::copy on macOS copies its metadata too
/// (extended attributes such as com.apple.macl, flags), which macOS can
/// refuse with "Operation not permitted" even with Full Disk Access.
fn copy_file(from: &Path, to: &Path) -> std::io::Result<u64> {
    let mut r = std::fs::File::open(from)?;
    let mut w = std::fs::File::create(to)?;
    std::io::copy(&mut r, &mut w)
}

fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<u64> {
    std::fs::create_dir_all(to).map_err(|e| anyhow!("making {}: {e}", to.display()))?;
    let mut n = 0;
    // A folder macOS will not let awak read (os error 1) is left out: the
    // sign-ins are in the profile's own files, not in every folder.
    let entries = match std::fs::read_dir(from) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("background browser: not copied {}: {e}", from.display());
            return Ok(0);
        }
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let name_s = name.to_string_lossy();
        if SKIP.contains(&name_s.as_ref()) || name_s.starts_with("Singleton") {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            n += copy_dir(&src, &dst).unwrap_or(0);
        } else if ft.is_file() {
            // A file Chrome is writing right now may fail: the rest still helps.
            if let Ok(b) = copy_file(&src, &dst) {
                n += b;
            }
        }
    }
    Ok(n)
}

/// Copies the user's Chrome profile (its "Local State" and the profile
/// folder) into awak's folder. Returns the copy and its size in bytes.
pub fn copy_profile(app: &Shared, profile: &str) -> anyhow::Result<(PathBuf, u64)> {
    let src = profile_source().ok_or_else(|| anyhow!("no Chrome profile found on this computer (set AWAK_CHROME_PROFILE)"))?;
    let dst = app.data.join("browser");
    let _ = std::fs::remove_dir_all(&dst);
    std::fs::create_dir_all(&dst).map_err(|e| anyhow!("making {}: {e}", dst.display()))?;
    let state = src.join("Local State");
    copy_file(&state, &dst.join("Local State")).map_err(|e| anyhow!("copying the Chrome profile ({}): {e}", state.display()))?;
    if !src.join(profile).is_dir() {
        bail!("Chrome has no profile folder {profile} in {}", src.display());
    }
    let n = copy_dir(&src.join(profile), &dst.join(profile))?;
    if n == 0 {
        bail!("could not read the Chrome profile {} (macOS refused it, or it is empty)", src.join(profile).display());
    }
    std::fs::write(dst.join("awak-profile"), profile)?;
    Ok((dst, n))
}

/// The DevTools port of the running browser, starting it (and copying the
/// profile, the first time) if needed.
async fn port(app: &Shared) -> anyhow::Result<u16> {
    let mut b = app.browser.lock().await;
    if let Some(c) = b.child.as_mut()
        && c.try_wait()?.is_none()
    {
        return Ok(b.port);
    }
    let chrome = chrome().ok_or_else(|| anyhow!("Chrome is not installed here (set AWAK_CHROME to its program)"))?;
    let dir = app.data.join("browser");
    let copied = std::fs::read_to_string(dir.join("awak-profile")).unwrap_or_default();
    // Its own profile (signed in with Sign in…), or a copy of the user's
    // (copied again when the choice changed). A copy macOS refuses falls
    // back to its own profile: the user signs in once there.
    let profile = if copied.trim() == OWN {
        "Default".to_string()
    } else {
        let p = chosen_profile(app);
        if !dir.join(&p).is_dir() || copied.trim() != p {
            if let Err(e) = copy_profile(app, &p) {
                tracing::warn!("background browser: copying the Chrome profile: {e}; using its own profile");
                use_own_profile(app)?;
                "Default".to_string()
            } else {
                p
            }
        } else {
            p
        }
    };
    let profile = profile.as_str();
    let _ = std::fs::remove_file(dir.join("DevToolsActivePort"));
    let mut cmd = tokio::process::Command::new(&chrome);
    cmd.arg("--headless=new")
        .arg(format!("--user-data-dir={}", dir.display()))
        .arg(format!("--profile-directory={profile}"))
        .args(["--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1", "--no-first-run", "--no-default-browser-check", "--window-size=1400,1000"])
        // Nothing that touches Chrome's app: on a Mac, macOS blames awak
        // ("awak was prevented from modifying apps") for Chrome updating
        // itself or making a signed copy of its app at launch.
        .args(["--disable-background-networking", "--disable-component-update", "--disable-sync", "--no-service-autorun", "--disable-features=MacAppCodeSignClone"])
        .arg("about:blank")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true);
    // What Chrome says, for when it does not start.
    let log = app.data.join("browser.log");
    cmd.stderr(std::fs::File::create(&log).map(std::process::Stdio::from).unwrap_or_else(|_| std::process::Stdio::null()));
    let _ = std::fs::remove_file(dir.join("SingletonLock"));
    // Root (a container) has no sandbox to give Chrome.
    if std::env::var("USER").is_ok_and(|u| u == "root") {
        cmd.arg("--no-sandbox");
    }
    let mut child = cmd.spawn().map_err(|e| anyhow!("starting Chrome ({}): {e}", chrome.display()))?;
    // Chrome writes the port it took to DevToolsActivePort.
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(Some(st)) = child.try_wait() {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            let tail: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
            bail!("the background browser exited at once ({st}): {}", tail[tail.len().saturating_sub(6)..].join(" | "));
        }
        if let Some(p) = std::fs::read_to_string(dir.join("DevToolsActivePort")).ok().and_then(|s| s.lines().next()?.trim().parse().ok()) {
            b.child = Some(child);
            b.port = p;
            return Ok(p);
        }
    }
    let _ = child.kill().await;
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    let tail: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
    bail!(
        "the background browser ({}) did not start{}",
        chrome.display(),
        if tail.is_empty() { String::new() } else { format!(": {}", tail[tail.len().saturating_sub(6)..].join(" | ")) }
    )
}

/// awak-profile says this when the background browser has a profile of its
/// own (signed in with Sign in…), not a copy of the user's.
const OWN: &str = "own";

/// A profile of its own, empty until the user signs in (Sign in…).
fn use_own_profile(app: &Shared) -> anyhow::Result<()> {
    let dir = app.data.join("browser");
    if std::fs::read_to_string(dir.join("awak-profile")).unwrap_or_default().trim() != OWN {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(dir.join("Default"))?;
    std::fs::write(dir.join("awak-profile"), OWN)?;
    Ok(())
}

/// Sign in…: the background browser's profile in a Chrome window the user
/// can see, on Teams and Slack, to sign in there once. The hidden one is
/// stopped meanwhile (one Chrome per profile); it starts again on the next
/// look, with those sign-ins. No copy of the user's own Chrome profile.
pub async fn sign_in_window(app: &Shared) -> anyhow::Result<()> {
    stop(app).await;
    use_own_profile(app)?;
    let chrome = chrome().ok_or_else(|| anyhow!("Chrome is not installed here (set AWAK_CHROME to its program)"))?;
    let dir = app.data.join("browser");
    std::process::Command::new(&chrome)
        .arg(format!("--user-data-dir={}", dir.display()))
        .args(["--profile-directory=Default", "--no-first-run", "--no-default-browser-check", "--new-window"])
        .args(["--disable-background-networking", "--disable-component-update", "--disable-features=MacAppCodeSignClone"])
        .arg("https://teams.microsoft.com/v2/")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("opening Chrome ({}): {e}", chrome.display()))?;
    Ok(())
}

/// Stops the browser (a new profile copy, or awak quitting).
pub async fn stop(app: &Shared) {
    if let Some(mut c) = app.browser.lock().await.child.take() {
        let _ = c.kill().await;
    }
}

/// The page tab's DevTools connection.
async fn page(port: u16) -> anyhow::Result<String> {
    let list: Value = reqwest::get(format!("http://127.0.0.1:{port}/json/list")).await?.json().await?;
    list.as_array()
        .into_iter()
        .flatten()
        .find(|t| t["type"] == "page")
        .and_then(|t| t["webSocketDebuggerUrl"].as_str().map(str::to_string))
        .ok_or_else(|| anyhow!("the background browser has no page"))
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// One DevTools command and its result.
async fn cdp(ws: &mut Ws, id: u64, method: &str, params: Value) -> anyhow::Result<Value> {
    ws.send(Message::text(json!({"id": id, "method": method, "params": params}).to_string())).await?;
    let wait = async {
        while let Some(m) = ws.next().await {
            if let Message::Text(t) = m? {
                let v: Value = serde_json::from_str(&t)?;
                if v["id"] == id {
                    if let Some(e) = v.get("error") {
                        bail!("{method}: {}", e["message"].as_str().unwrap_or("failed"));
                    }
                    return Ok(v["result"].clone());
                }
            }
        }
        bail!("the background browser closed")
    };
    tokio::time::timeout(Duration::from_secs(30), wait).await?
}

/// The page's visible text, once it stops changing (or after `wait`).
async fn settled_text(ws: &mut Ws, next: &mut u64, wait: Duration) -> anyhow::Result<(String, String, String)> {
    let start = std::time::Instant::now();
    let (mut last, mut same) = (String::new(), 0);
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        *next += 1;
        let r = cdp(ws, *next, "Runtime.evaluate", json!({"expression": "JSON.stringify([document.title, location.href, document.body ? document.body.innerText : ''])", "returnByValue": true})).await?;
        let [title, url, text]: [String; 3] = serde_json::from_str(r["result"]["value"].as_str().unwrap_or("[]")).unwrap_or_default();
        same = if text == last && !text.trim().is_empty() { same + 1 } else { 0 };
        last = text;
        if same >= 2 || start.elapsed() > wait {
            return Ok((title, url, last));
        }
        let _ = (&title, &url);
    }
}

fn shape(title: &str, url: &str, text: &str) -> String {
    let text = text.trim();
    let text = if text.len() > MAX_TEXT {
        let mut cut = text.len() - MAX_TEXT;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        format!("[…the start is cut]\n{}", &text[cut..])
    } else {
        text.to_string()
    };
    // Signed out: say so, so the agent tells the user what to do.
    let lower = text.to_lowercase();
    let note = if url.contains("login.microsoftonline.com")
        || url.contains("/login")
        || url.contains("/signin")
        || lower.contains("pick an account")
        || lower.contains("sign in to your account")
        || lower.contains("sign in to slack")
        || lower.contains("sign in to your workspace")
    {
        "\n\n[awak: the background browser is not signed in here. Tell the user to press Sign in… in awak (Settings → Slack and Teams) and sign in to this site in the window it opens.]"
    } else {
        ""
    };
    format!("{title}\n{url}\n\n{text}{note}")
}

/// Opens `url` in the background browser and returns its visible text.
pub async fn open(app: &Shared, url: &str, wait_secs: u64) -> anyhow::Result<String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("only web links (https://…)");
    }
    let port = port(app).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(page(port).await?).await?;
    let mut next = 1;
    cdp(&mut ws, next, "Page.navigate", json!({"url": url})).await?;
    let (title, now, text) = settled_text(&mut ws, &mut next, Duration::from_secs(wait_secs.clamp(3, 60))).await?;
    Ok(shape(&title, &now, &text))
}

/// Types `text` into what has focus in the open page (a reply box made
/// ready with run), as typed keys, so editors like Teams' see it; then
/// Enter if `send`. Returns the page's text after.
pub async fn type_text(app: &Shared, text: &str, send: bool) -> anyhow::Result<String> {
    let port = port(app).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(page(port).await?).await?;
    let mut next = 1;
    let focused = cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": "(() => { const e = document.activeElement; return !!e && e !== document.body && (e.isContentEditable || /^(INPUT|TEXTAREA)$/.test(e.tagName)); })()", "returnByValue": true})).await?;
    if focused["result"]["value"] != true {
        bail!("nothing to type into has focus: focus the reply box first with browser_run (click Reply, then the box)");
    }
    // Lines as Shift+Enter, so a message is not sent line by line.
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            next += 1;
            cdp(&mut ws, next, "Input.dispatchKeyEvent", json!({"type": "keyDown", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "modifiers": 8, "text": "\r"})).await?;
            next += 1;
            cdp(&mut ws, next, "Input.dispatchKeyEvent", json!({"type": "keyUp", "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "modifiers": 8})).await?;
        }
        if !line.is_empty() {
            next += 1;
            cdp(&mut ws, next, "Input.insertText", json!({"text": line})).await?;
        }
    }
    if send {
        tokio::time::sleep(Duration::from_millis(300)).await;
        for t in ["keyDown", "keyUp"] {
            next += 1;
            cdp(&mut ws, next, "Input.dispatchKeyEvent", json!({"type": t, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": if t == "keyDown" { "\r" } else { "" }})).await?;
        }
    }
    let (title, now, page) = settled_text(&mut ws, &mut next, Duration::from_secs(4)).await?;
    Ok(format!("{} {} characters.\n\n{}", if send { "Typed and sent" } else { "Typed (not sent)" }, text.chars().count(), shape(&title, &now, &page)))
}

/// The text of a page's main part (its conversation, not the side lists),
/// read in a tab of its own that is closed after, so the tab agents use is
/// left alone. `prepare` runs first (e.g. a click on Teams' Activity).
/// Read by awak itself: no AI.
pub async fn snapshot(app: &Shared, url: &str, prepare: Option<&str>, wait_secs: u64) -> anyhow::Result<String> {
    let port = port(app).await?;
    let client = reqwest::Client::new();
    let t: Value = client
        .put(format!("http://127.0.0.1:{port}/json/new?{url}"))
        .send()
        .await
        .map_err(|e| anyhow!("opening a tab in the background browser: {e}"))?
        .json()
        .await?;
    let (Some(ws_url), Some(tid)) = (t["webSocketDebuggerUrl"].as_str(), t["id"].as_str()) else { bail!("the background browser did not open a tab") };
    let tid = tid.to_string();
    let read = async {
        let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await?;
        let mut next = 1;
        let (_, _, _) = settled_text(&mut ws, &mut next, Duration::from_secs(wait_secs.clamp(3, 60))).await?;
        if let Some(js) = prepare {
            next += 1;
            cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true})).await?;
            settled_text(&mut ws, &mut next, Duration::from_secs(15)).await?;
        }
        next += 1;
        let main = "(() => { const m = document.querySelector('[role=\"main\"]') || document.body; return JSON.stringify([location.href, m ? m.innerText : '']); })()";
        let r = cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": main, "returnByValue": true})).await?;
        let [now, text]: [String; 2] = serde_json::from_str(r["result"]["value"].as_str().unwrap_or("[]")).unwrap_or_default();
        anyhow::Ok(shape("", &now, &text))
    }
    .await;
    let _ = client.get(format!("http://127.0.0.1:{port}/json/close/{tid}")).send().await;
    read
}

/// Teams and Slack web addresses (the user's Chrome must not be used for them).
const CHAT_HOSTS: &[&str] = &["teams.microsoft.com", "teams.live.com", "teams.cloud.microsoft", ".slack.com", "app.slack.com"];

/// With the background browser on, a call that would open or drive Teams or
/// Slack in the user's own Chrome (a shell command, Claude in Chrome) is
/// refused, with what to use instead (`awak hook guard`, a PreToolUse hook:
/// it runs whatever the chat's permission mode). None: allowed.
pub fn guard(tool: &str, input: &Value) -> Option<String> {
    const USE: &str = "Use awak's background browser for Teams and Slack, not the user's Chrome: mcp__awak__browser_open \
(a link; returns the page's text), mcp__awak__browser_run (JavaScript in that page: open a chat, click Reply, focus the box) \
and mcp__awak__browser_type (types into the focused box; send: true sends). For Slack, use the Slack tool (its connector). \
If you do not have those tools, tell the user to restart this chat (⋯ → Stop process), which loads them.";
    let text = input.to_string().to_lowercase();
    let chat_site = CHAT_HOSTS.iter().any(|h| text.contains(h));
    if tool.starts_with("mcp__claude-in-chrome__") || tool.starts_with("mcp__claude_in_chrome__") {
        return chat_site.then(|| format!("Blocked: Teams/Slack in the user's Chrome. {USE}"));
    }
    if tool != "Bash" {
        return None;
    }
    let cmd = input["command"].as_str().unwrap_or("").to_lowercase();
    // The user's Chrome driven over its debugging port, at all.
    if ["localhost:9222", "127.0.0.1:9222", "remote-debugging-port=9222"].iter().any(|p| cmd.contains(p)) {
        return Some(format!("Blocked: driving the user's Chrome. {USE}"));
    }
    if !CHAT_HOSTS.iter().any(|h| cmd.contains(h)) {
        return None;
    }
    // A Teams or Slack link: fine to pass to awak, gh, git or an API call;
    // anything else (open, osascript, a helper script) would use a browser.
    let fine = cmd.split(['|', ';', '&', '\n']).map(str::trim).filter(|p| !p.is_empty()).all(|p| {
        let first = p.split_whitespace().find(|w| !w.contains('=')).unwrap_or("");
        let prog = first.rsplit('/').next().unwrap_or(first);
        !CHAT_HOSTS.iter().any(|h| p.contains(h)) || matches!(prog, "awak" | "gh" | "git" | "curl" | "wget" | "jq" | "echo" | "printf" | "grep")
    });
    (!fine).then(|| format!("Blocked: opening Teams/Slack outside awak's background browser. {USE}"))
}

/// Whether Teams and Slack are signed in in the background browser: each
/// read once (no AI). (name, signed in, what was wrong).
pub async fn connections(app: &Shared) -> Vec<(String, bool, String)> {
    let mut out = vec![];
    for (name, url) in [("Teams", "https://teams.microsoft.com/v2/")] {
        out.push(match snapshot(app, url, None, 20).await {
            Ok(t) if t.contains("[awak: the background browser is not signed in here") => (name.to_string(), false, "not signed in: press Sign in… (Settings → Slack and Teams)".to_string()),
            Ok(_) => (name.to_string(), true, String::new()),
            Err(e) => (name.to_string(), false, e.to_string()),
        });
    }
    out
}

/// Runs JavaScript in the page that is open (to click a chat, scroll up for
/// older messages, expand a thread), then returns its result and the text.
pub async fn run(app: &Shared, js: &str, wait_secs: u64) -> anyhow::Result<String> {
    let port = port(app).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(page(port).await?).await?;
    let mut next = 1;
    let r = cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true})).await?;
    let result = r["result"]["value"].to_string();
    let (title, now, text) = settled_text(&mut ws, &mut next, Duration::from_secs(wait_secs.clamp(1, 60))).await?;
    Ok(format!("Result: {result}\n\n{}", shape(&title, &now, &text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_without_caches() {
        let dir = std::env::temp_dir().join(format!("awak-browser-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src/Default");
        for d in ["Local Storage/leveldb", "IndexedDB/x", "Cache/Cache_Data", "Service Worker/CacheStorage"] {
            std::fs::create_dir_all(src.join(d)).unwrap();
        }
        std::fs::write(src.join("Cookies"), "c").unwrap();
        std::fs::write(src.join("Local Storage/leveldb/000003.log"), "tokens").unwrap();
        std::fs::write(src.join("Cache/Cache_Data/big"), "x".repeat(1000)).unwrap();
        std::fs::write(dir.join("src/SingletonLock"), "").unwrap();
        copy_dir(&src, &dir.join("dst/Default")).unwrap();
        let d = dir.join("dst/Default");
        assert!(d.join("Cookies").is_file() && d.join("Local Storage/leveldb/000003.log").is_file() && d.join("IndexedDB/x").is_dir());
        assert!(!d.join("Cache").exists() && !d.join("Service Worker/CacheStorage").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_teams_out_of_the_users_chrome() {
        let bash = |c: &str| guard("Bash", &json!({"command": c}));
        assert!(bash("open -a 'Google Chrome' 'https://teams.microsoft.com/l/message/19:abc/123'").is_some());
        assert!(bash("bash /tmp/mrj/nav.sh https://teams.microsoft.com/l/message/1").is_some(), "its own helper scripts");
        assert!(bash("osascript -e 'tell application \"Google Chrome\" to open location \"https://acme.slack.com/archives/C1/p2\"'").is_some());
        assert!(bash("curl -s localhost:9222/json/list").is_some(), "the user's Chrome over its debugging port");
        assert!(bash("awak reply draft --link https://teams.microsoft.com/l/message/1 --text ok").is_none());
        assert!(bash("gh pr comment 7 --body 'see https://acme.slack.com/archives/C1/p2'").is_none());
        assert!(bash("ls -la && git status").is_none());
        assert!(guard("mcp__claude-in-chrome__navigate", &json!({"url": "https://teams.microsoft.com/v2/"})).is_some());
        assert!(guard("mcp__claude-in-chrome__navigate", &json!({"url": "https://github.com/o/r/pull/7"})).is_none(), "other sites stay");
        assert!(guard("mcp__awak__browser_open", &json!({"url": "https://teams.microsoft.com/v2/"})).is_none());
        assert!(bash("open https://teams.microsoft.com/v2/").unwrap().contains("mcp__awak__browser_open"));
    }

    #[test]
    fn says_when_signed_out() {
        assert!(shape("Sign in", "https://login.microsoftonline.com/common/oauth2", "Pick an account").contains("not signed in"));
        assert!(!shape("Chat | Teams", "https://teams.microsoft.com/v2/", "Lee: PR 617 merged").contains("not signed in"));
        let long = "a".repeat(MAX_TEXT + 10) + "NEWEST";
        assert!(shape("t", "u", &long).ends_with("NEWEST"), "the end (newest messages) is kept");
    }
}
