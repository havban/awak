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

/// Says what the background browser is doing now (the UI shows it while a
/// look or a Test runs); "" when done.
pub fn step(app: &Shared, text: impl Into<String>) {
    app.emit(crate::app::Out::BrowserStep { text: text.into() });
}

/// A link's site, for the steps ("teams.microsoft.com").
fn host(url: &str) -> String {
    url.split("//").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_string()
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
    // Its own profile, signed in with Sign in… (no copy of the user's).
    use_own_profile(app)?;
    let dir = app.data.join("browser");
    let profile = "Default";
    let _ = std::fs::remove_file(dir.join("DevToolsActivePort"));
    free_profile(&dir).await?;
    let mut cmd = tokio::process::Command::new(&chrome);
    cmd.arg("--headless=new")
        .arg(format!("--user-data-dir={}", dir.display()))
        .arg(format!("--profile-directory={profile}"))
        .args(["--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1", "--no-first-run", "--no-default-browser-check", "--window-size=1400,1000"])
        // The sign-in window uses the same: cookies it saves are readable here.
        .arg("--use-mock-keychain")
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
    // A normal Chrome's name, not HeadlessChrome: Microsoft's sign-in can
    // treat a headless one as an unsupported browser and ask to sign in.
    if let Some(ua) = user_agent(&chrome) {
        cmd.arg(format!("--user-agent={ua}"));
    }
    // Root (a container) has no sandbox to give Chrome.
    if std::env::var("USER").is_ok_and(|u| u == "root") {
        cmd.arg("--no-sandbox");
    }
    step(app, "Starting the hidden browser…");
    let mut child = cmd.spawn().map_err(|e| anyhow!("starting Chrome ({}): {e}", chrome.display()))?;
    step(app, "Waiting for Chrome to be ready…");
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

/// Who has the profile open (Chrome's SingletonLock: "host-pid"): a hidden
/// Chrome left by an earlier awak (it can outlive an update's restart) is
/// closed; the sign-in window is left open, and said so. Without this,
/// Chrome exits at once with 21, the profile being in use.
async fn free_profile(dir: &Path) -> anyhow::Result<()> {
    let Some(pid) = std::fs::read_link(dir.join("SingletonLock"))
        .ok()
        .and_then(|t| t.to_string_lossy().rsplit('-').next().and_then(|p| p.parse::<u32>().ok()))
    else {
        return Ok(());
    };
    let cmd = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "command="]).output().ok();
    let line = cmd.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    // Not running (a stale lock Chrome clears itself), or not ours.
    if line.trim().is_empty() || !line.contains(&dir.display().to_string()) {
        return Ok(());
    }
    if !line.contains("--headless") {
        bail!("the Teams sign-in window is still open: close it once you are signed in, and awak checks Teams again");
    }
    tracing::info!("background browser: closing a hidden Chrome left by an earlier awak (pid {pid})");
    let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let alive = std::process::Command::new("kill").args(["-0", &pid.to_string()]).status().is_ok_and(|s| s.success());
        if !alive {
            return Ok(());
        }
    }
    let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).status();
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(())
}

/// The user agent a normal (not headless) Chrome of this version sends.
fn user_agent(chrome: &Path) -> Option<String> {
    let out = std::process::Command::new(chrome).arg("--version").output().ok()?;
    let said = String::from_utf8_lossy(&out.stdout);
    let version = said.split_whitespace().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.'))?;
    let os = if cfg!(target_os = "macos") { "Macintosh; Intel Mac OS X 10_15_7" } else { "X11; Linux x86_64" };
    Some(format!("Mozilla/5.0 ({os}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version} Safari/537.36"))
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
async fn settled_text(app: &Shared, ws: &mut Ws, next: &mut u64, wait: Duration) -> anyhow::Result<(String, String, String)> {
    let start = std::time::Instant::now();
    let (mut last, mut same) = (String::new(), 0);
    loop {
        tokio::time::sleep(Duration::from_millis(700)).await;
        *next += 1;
        let r = cdp(ws, *next, "Runtime.evaluate", json!({"expression": "JSON.stringify([document.title, location.href, document.body ? document.body.innerText : ''])", "returnByValue": true})).await?;
        let [title, url, text]: [String; 3] = serde_json::from_str(r["result"]["value"].as_str().unwrap_or("[]")).unwrap_or_default();
        // Teams shows a splash for a long while (20–40 s in a fresh
        // browser): not loaded until it has some text of its own, or a
        // sign-in page.
        let teams = url.contains("teams.microsoft.com") || url.contains("teams.cloud.microsoft");
        let enough = !teams || text.trim().chars().count() > 300;
        same = if text == last && !text.trim().is_empty() && enough { same + 1 } else { 0 };
        let what = if teams { "Teams".to_string() } else { host(&url) };
        step(app, format!("Waiting for {what} to load · {} s · {} characters so far…", start.elapsed().as_secs(), text.trim().chars().count()));
        last = text;
        if same >= 2 || start.elapsed() > wait {
            return Ok((title, url, last));
        }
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

/// The sign-in note's wording after "[awak: ".
const SIGNED_OUT: &str = "the background browser is not signed in here. Tell the user to press Sign in… in awak (Settings → Slack and Teams) and sign in to this site in the window it opens.]";

/// Whether a page read says it is not signed in.
pub fn signed_out(text: &str) -> bool {
    text.contains("[awak: the background browser is not signed in here") || text.contains("[awak: the Teams tab awak uses in Chrome")
}

/// Teams always goes to the Chrome extension (ext.rs).
fn via_ext(url: &str) -> bool {
    is_teams(url)
}

/// The page agents last opened is the extension's Teams tab, so typing and
/// clicking go there too.
static EXT_PAGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A page the extension read, shaped like one read here.
fn ext_page(r: &Value) -> String {
    let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
    shape(&s("title"), &s("url"), &s("text")).replace(SIGNED_OUT, "the Teams tab awak uses in Chrome (pinned, on the left) is not signed in. Tell the user to sign in to Teams in that tab.]")
}

/// Opens `url` in the background browser and returns its visible text.
pub async fn open(app: &Shared, url: &str, wait_secs: u64) -> anyhow::Result<String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("only web links (https://…)");
    }
    if is_slack(url) {
        bail!("Slack goes through the Slack connector (its MCP tools, e.g. slack_read_thread), not the browser: read and post there");
    }
    if let Some(e) = made_up_teams_link(url) {
        bail!(e);
    }
    let ext = via_ext(url);
    EXT_PAGE.store(ext, std::sync::atomic::Ordering::Relaxed);
    if ext {
        let r = crate::ext::ask(json!({"kind": "read", "url": url}), Duration::from_secs(240)).await?;
        return Ok(ext_page(&r));
    }
    let port = port(app).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(page(port).await?).await?;
    let mut next = 1;
    cdp(&mut ws, next, "Page.navigate", json!({"url": url})).await?;
    let wait = if is_teams(url) { wait_secs.max(45) } else { wait_secs };
    let (title, now, text) = settled_text(app, &mut ws, &mut next, Duration::from_secs(wait.clamp(3, 90))).await?;
    Ok(shape(&title, &now, &text))
}

/// Types `text` into what has focus in the open page (a reply box made
/// ready with run), as typed keys, so editors like Teams' see it; then
/// Enter if `send`. Returns the page's text after.
pub async fn type_text(app: &Shared, text: &str, send: bool) -> anyhow::Result<String> {
    if EXT_PAGE.load(std::sync::atomic::Ordering::Relaxed) {
        let r = crate::ext::ask(json!({"kind": "type", "text": text, "send": send}), Duration::from_secs(200)).await?;
        return Ok(format!("{} {} characters.\n\n{}", if send { "Typed and sent" } else { "Typed (not sent)" }, text.chars().count(), ext_page(&r)));
    }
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
    let (title, now, page) = settled_text(app, &mut ws, &mut next, Duration::from_secs(4)).await?;
    Ok(format!("{} {} characters.\n\n{}", if send { "Typed and sent" } else { "Typed (not sent)" }, text.chars().count(), shape(&title, &now, &page)))
}

/// The text of a page's main part (its conversation, not the side lists),
/// read in a tab of its own that is closed after, so the tab agents use is
/// left alone. `prepare` runs first (e.g. a click on Teams' Activity).
/// Read by awak itself: no AI.
pub async fn snapshot(app: &Shared, url: &str, prepare: Option<&str>, wait_secs: u64) -> anyhow::Result<String> {
    if let Some(e) = made_up_teams_link(url) {
        bail!(e);
    }
    if via_ext(url) {
        step(app, format!("Asking the Teams tab in Chrome to read {}…", host(url)));
        let r = crate::ext::ask(json!({"kind": "read", "url": url, "activity": prepare.is_some(), "check": true}), Duration::from_secs(240)).await?;
        return Ok(ext_page(&r));
    }
    let port = port(app).await?;
    step(app, format!("Opening {}…", host(url)));
    let client = reqwest::Client::new();
    let t: Value = client
        .put(format!("http://127.0.0.1:{port}/json/new?about:blank"))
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
        // Opened here, not with the new tab: Chrome left some of those blank.
        cdp(&mut ws, next, "Page.navigate", json!({"url": url})).await?;
        let wait = if is_teams(url) { wait_secs.max(45) } else { wait_secs };
        let (_, _, _) = settled_text(app, &mut ws, &mut next, Duration::from_secs(wait.clamp(3, 90))).await?;
        if let Some(js) = prepare {
            step(app, "Opening Activity…");
            next += 1;
            cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true})).await?;
            settled_text(app, &mut ws, &mut next, Duration::from_secs(15)).await?;
        }
        step(app, "Reading the page…");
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

fn is_slack(url: &str) -> bool {
    host(url).ends_with("slack.com")
}

/// The page agents work in is the extension's Teams tab.
pub fn in_teams() -> bool {
    EXT_PAGE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn is_teams(url: &str) -> bool {
    url.contains("teams.microsoft.com") || url.contains("teams.cloud.microsoft") || url.contains("teams.live.com")
}

/// Why a Teams address is not one to open or watch: only Teams' home and
/// the links Teams itself gives (/l/…: a message's, chat's, channel's,
/// meeting's, file's) say where to go; one put together from a name or a
/// time leads nowhere. (Posting takes only message, chat and channel links.)
pub fn made_up_teams_link(url: &str) -> Option<String> {
    if !is_teams(url) {
        return None;
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let tail = rest.find('/').map_or("", |i| &rest[i..]);
    let path = tail.split(['?', '#']).next().unwrap_or("");
    let home = matches!(path, "" | "/" | "/v2" | "/v2/") && !tail.contains('#');
    let link = path.starts_with("/l/") && path.len() > 3;
    (!home && !link).then(|| format!("not a Teams message, chat or channel link ({url}): use the link on the item's Activity line (awak lists each with its link), or ask the user for the message's \"Copy link\". Never build a link yourself."))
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
    if !crate::ext::connected() {
        step(app, "Waiting for the Chrome extension to connect…");
        for _ in 0..150 {
            if crate::ext::connected() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }
    if !crate::ext::connected() {
        return vec![("Teams".into(), false, "the awak for Teams extension is not connected: open Chrome, and check the extension has awak's token (Settings → Slack and Teams → Get the extension)".into())];
    }
    for (name, url) in [("Teams", "https://teams.microsoft.com/v2/")] {
        // Its activity feed: through Teams' message service, as the checks read it.
        out.push(match snapshot(app, url, Some("activity"), 20).await {
            Ok(t) if signed_out(&t) => (name.to_string(), false, "not signed in: sign in to Teams in awak's Teams tab in Chrome".to_string()),
            Ok(_) => (name.to_string(), true, String::new()),
            Err(e) => (name.to_string(), false, e.to_string()),
        });
    // How awak's Teams tab looks (for the step line, and why it failed).
    if let Ok(line) = teams_status().await {
        step(app, line.clone());
        if let Some(t) = out.iter_mut().find(|t| t.0 == "Teams" && !t.1) {
            t.2 = format!("{} ({line})", t.2);
        }
    }
    }
    out
}

/// Posts `text` where a Teams link points (a channel post's thread, or a
/// chat): one call to Teams' message service from inside the Teams tab,
/// else opened and typed. A file goes the typed way (attached first).
pub async fn post(app: &Shared, link: &str, text: &str, file: Option<&str>) -> anyhow::Result<String> {
    if !is_teams(link) {
        bail!("browser_post is for Teams links (a message's or chat's link)");
    }
    // Only Teams' own links say where to post; a link put together from a
    // channel name or a time does not.
    if !["/l/message/", "/l/chat/", "/l/channel/"].iter().any(|p| link.contains(p)) || made_up_teams_link(link).is_some() {
        bail!("not a Teams message, chat or channel link ({link}): use the link on the item's Activity line (awak lists each with its link), or ask the user for the message's \"Copy link\". Never build a link yourself.");
    }
    EXT_PAGE.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(f) = file {
        open(app, link, 15).await?;
        let _ = click("Reply").await;
        attach(f).await?;
        return type_text(app, text, true).await;
    }
    // An extension from before 1.0.17 posts the text as it is: no
    // `@[Name]` brackets or link markup left in it then, and said so.
    let old = crate::ext::outdated().is_some_and(|(have, _)| crate::ext::older(&have, "1.0.17"));
    let text = if old { plain_markup(text) } else { text.to_string() };
    step(app, "Posting to Teams…");
    let r = crate::ext::ask(json!({"kind": "post", "link": link, "text": text}), Duration::from_secs(240)).await;
    step(app, "");
    let r = r?;
    let how = if r["how"] == "direct" { "posted directly" } else { "typed and sent in the page" };
    let note = if old { " The Teams extension is out of date, so @mentions went as plain names and links as text: the user should reload it in chrome://extensions." } else { "" };
    let said = r["text"].as_str().unwrap_or("").lines().next().unwrap_or("");
    let id = said.split_once("(message ").and_then(|t| t.1.split_once(')')).map_or("", |t| t.0);
    let own = if r["how"] == "direct" { message_link(link, id) } else { None };
    Ok(format!("Posted ({how}). {said}{note}{}", own.map(|l| format!(" {ITS_LINK}{l}")).unwrap_or_default()))
}

/// What comes before a new message's own link in `post`'s answer (posts.rs
/// reads it there).
pub const ITS_LINK: &str = "Its link: ";

/// The link of a message just posted (its id) where `at` points: a new
/// post in a channel starts a thread, a reply keeps its thread's root.
fn message_link(at: &str, id: &str) -> Option<String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let u = reqwest::Url::parse(at).ok()?;
    let p: Vec<&str> = u.path().trim_matches('/').split('/').collect();
    let ["l", kind @ ("channel" | "message" | "chat"), conversation, rest @ ..] = p.as_slice() else { return None };
    let get = |k: &str| u.query_pairs().find(|q| q.0 == k).map(|q| q.1.to_string()).filter(|v| !v.is_empty());
    let mut out = u.clone();
    out.set_fragment(None);
    out.set_path(&format!("/l/message/{conversation}/{id}"));
    out.set_query(None);
    let lower = conversation.to_ascii_lowercase();
    let channel = [".tacv2", ".skype"].iter().any(|e| lower.ends_with(&format!("@thread{e}")) || lower.ends_with(&format!("%40thread{e}")));
    // As the extension's target(): in a channel's thread, under its root.
    let root = match *kind {
        "channel" => Some(id.to_string()),
        _ if channel => Some(get("parentMessageId").or_else(|| rest.first().filter(|m| m.chars().all(|c| c.is_ascii_digit())).map(|m| m.to_string())).filter(|r| r != "0")?),
        _ => None,
    };
    let mut q = out.query_pairs_mut();
    for k in ["tenantId", "groupId"] {
        if let Some(v) = get(k) {
            q.append_pair(k, &v);
        }
    }
    match root {
        Some(root) => {
            q.append_pair("parentMessageId", &root);
        }
        None => {
            q.append_pair("context", r#"{"contextType":"chat"}"#);
        }
    }
    drop(q);
    Some(out.to_string())
}

/// `@[Name]` as "@Name" and `[text](link)` as "text (link)", for an
/// extension that would post them as they are.
pub fn plain_markup(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('[') {
        let (before, from) = rest.split_at(i);
        out.push_str(before);
        let close = from.find(']');
        match close {
            Some(c) if before.ends_with('@') && !from[1..c].contains('\n') => {
                out.push_str(&from[1..c]);
                rest = &from[c + 1..];
            }
            Some(c) if from[c + 1..].starts_with("(http") && from[c + 1..].contains(')') => {
                let end = c + 1 + from[c + 1..].find(')').unwrap_or(0);
                out.push_str(&format!("{} {}", &from[1..c], &from[c + 1..=end]));
                rest = &from[end + 1..];
            }
            _ => {
                out.push('[');
                rest = &from[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Attaches a file to the reply box open in the Teams tab (click Reply
/// first); sent with the next browser_type send. Up to 20 MB.
pub async fn attach(path: &str) -> anyhow::Result<String> {
    if !EXT_PAGE.load(std::sync::atomic::Ordering::Relaxed) {
        bail!("browser_attach is for Teams through the Chrome extension: open the Teams link first, and click Reply");
    }
    let p = std::path::Path::new(path);
    let bytes = std::fs::read(p).map_err(|e| anyhow!("reading {path}: {e}"))?;
    if bytes.len() > 20 * 1024 * 1024 {
        bail!("{path} is over 20 MB: share a link to it instead");
    }
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv",
        "txt" | "md" | "log" => "text/plain",
        "html" => "text/html",
        "zip" => "application/zip",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    };
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let r = crate::ext::ask(json!({"kind": "attach", "name": name, "mime": mime, "data": data}), Duration::from_secs(200)).await?;
    Ok(format!("Attached {name} to the reply box (it goes with your next browser_type send).\n\n{}", ext_page(&r)))
}

/// What awak's Teams tab in Chrome shows (the extension's status job), in a
/// line: where it is, how far Teams got, whether posting can sign in.
pub async fn teams_status() -> anyhow::Result<String> {
    let r = crate::ext::ask(json!({"kind": "status"}), Duration::from_secs(30)).await?;
    Ok(status_line(&r))
}

fn status_line(r: &Value) -> String {
    if r["tab"] == "none" {
        return "Teams tab: not open yet (it opens with the next Teams step)".into();
    }
    if let Some(e) = r["error"].as_str() {
        return format!("Teams tab: cannot read it ({e})");
    }
    let state = if r["splash"] == true {
        "stuck on \"We're setting things up for you\"".to_string()
    } else if r["textLength"].as_u64().unwrap_or(0) < 300 {
        format!("nearly empty (at {})", r["url"].as_str().unwrap_or("?"))
    } else {
        "loaded".to_string()
    };
    let posting = if r["hookAuth"] == true || r["storedAuth"] == true { "found" } else { "not found yet" };
    format!(
        "Teams {}: {state}; {}; sign-in for posting {posting}",
        if r["tab"] == "own window" { "window" } else { "tab" },
        if r["visibility"] == "visible" { "shown" } else { "in the background" }
    )
}

/// A picture of awak's Teams tab (shown or not), saved as a PNG; the path.
pub async fn screenshot(app: &Shared) -> anyhow::Result<String> {
    let r = crate::ext::ask(json!({"kind": "screenshot"}), Duration::from_secs(60)).await?;
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode(r["png"].as_str().unwrap_or(""))?;
    let dir = app.data.join("uploads");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("teams-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&path, png)?;
    Ok(format!("Screenshot of the Teams tab: {} (read it to see what Teams shows).", path.display()))
}

/// Reconnect Teams: the extension closes its Teams tab, opens a new one and
/// waits until Teams has loaded (stuck on "We're setting things up", or
/// sending into nowhere); then the Teams watches look again.
pub async fn reset_teams(app: &Shared) -> anyhow::Result<String> {
    step(app, "Reconnecting Teams: a new Teams tab in Chrome…");
    let r = crate::ext::ask(json!({"kind": "reset"}), Duration::from_secs(240)).await;
    step(app, "");
    let r = r?;
    EXT_PAGE.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Ok(s) = teams_status().await {
        step(app, s);
    }
    for w in crate::pagewatch::load(app).into_iter().filter(|w| is_teams(&w.url)) {
        crate::pagewatch::check_now(app, &w.workspace);
    }
    Ok(format!("Teams reconnected: a new Teams tab, loaded.\n\n{}", ext_page(&r)))
}

/// Clicks what is named `target` (its label or text) in the Teams tab the
/// extension keeps, then returns the page's text.
pub async fn click(target: &str) -> anyhow::Result<String> {
    if !(EXT_PAGE.load(std::sync::atomic::Ordering::Relaxed)) {
        bail!("browser_click is for Teams through the Chrome extension (open a Teams link first); elsewhere use browser_run");
    }
    let r = crate::ext::ask(json!({"kind": "click", "target": target}), Duration::from_secs(200)).await?;
    Ok(format!("Clicked \"{target}\".\n\n{}", ext_page(&r)))
}

/// Runs JavaScript in the page that is open (to click a chat, scroll up for
/// older messages, expand a thread), then returns its result and the text.
pub async fn run(app: &Shared, js: &str, wait_secs: u64) -> anyhow::Result<String> {
    if EXT_PAGE.load(std::sync::atomic::Ordering::Relaxed) {
        bail!("Teams here goes through the Chrome extension, which cannot run JavaScript: use browser_click (a button's or item's name, e.g. \"Reply\") and browser_type (finds the reply box itself)");
    }
    let port = port(app).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(page(port).await?).await?;
    let mut next = 1;
    let r = cdp(&mut ws, next, "Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true})).await?;
    let result = r["result"]["value"].to_string();
    let (title, now, text) = settled_text(app, &mut ws, &mut next, Duration::from_secs(wait_secs.clamp(1, 60))).await?;
    Ok(format!("Result: {result}\n\n{}", shape(&title, &now, &text)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn markup_is_plain_for_an_old_extension() {
        assert_eq!(
            super::plain_markup("@[Shelly] the PR is merged: [PR 7](https://github.com/o/r/pull/7)\n- see [1] and a@b"),
            "@Shelly the PR is merged: PR 7 (https://github.com/o/r/pull/7)\n- see [1] and a@b"
        );
    }

    use super::*;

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
        assert!(is_slack("https://acme.slack.com/archives/C1/p2") && !is_slack("https://teams.microsoft.com/l/message/1"));
    }

    #[test]
    fn a_new_message_has_its_link() {
        let l = |at: &str, id: &str| message_link(at, id);
        assert_eq!(
            l("https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/ci-builds?groupId=g1&tenantId=t1&ngc=true", "1796293294966").as_deref(),
            Some("https://teams.microsoft.com/l/message/19%3Aabc%40thread.tacv2/1796293294966?tenantId=t1&groupId=g1&parentMessageId=1796293294966"),
            "a new post starts its thread"
        );
        assert_eq!(l("https://teams.microsoft.com/l/message/19:abc@thread.tacv2/20?parentMessageId=10", "30").as_deref(), Some("https://teams.microsoft.com/l/message/19:abc@thread.tacv2/30?parentMessageId=10"), "a reply keeps its root");
        assert!(l("https://teams.microsoft.com/l/message/19:abc@thread.skype/20", "30").unwrap().ends_with("/30?parentMessageId=20"));
        assert!(l("https://teams.microsoft.com/l/chat/19:lee_kim@unq.gbl.spaces/0", "30").unwrap().contains("/l/message/19:lee_kim@unq.gbl.spaces/30?context="));
        assert_eq!(l("https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/x", ""), None, "no id: none made up");
        assert_eq!(l("https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/x", "../1"), None);
    }

    #[test]
    fn made_up_teams_links_are_refused() {
        for ok in [
            "https://teams.microsoft.com/v2/",
            "https://teams.microsoft.com/v2",
            "https://teams.microsoft.com/",
            "https://teams.cloud.microsoft",
            "https://teams.cloud.microsoft/?tenantId=t",
            "https://teams.microsoft.com/l/message/19:abc@thread.tacv2/1796293294966?parentMessageId=1796293294966",
            "https://teams.microsoft.com/l/chat/19:lee_kim@unq.gbl.spaces/0",
            "https://teams.live.com/l/channel/19%3Aabc%40thread.tacv2/ci-builds?groupId=g",
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%7d",
            "https://teams.microsoft.com/l/team/19%3aabc%40thread.tacv2/conversations?groupId=g",
            "https://example.com/v2/#chat=anything",
        ] {
            assert!(made_up_teams_link(ok).is_none(), "{ok}");
        }
        for bad in [
            "https://teams.microsoft.com/v2/#chat=release-team/msg=lee-1201",
            "https://teams.microsoft.com/_#/conversations/ci-builds?ctx=channel",
            "https://teams.cloud.microsoft/v2/chat/lee",
        ] {
            let e = made_up_teams_link(bad).unwrap_or_default();
            assert!(e.contains("Never build a link yourself") && e.contains(bad), "{bad}: {e}");
        }
    }

    #[test]
    fn looks_like_a_normal_chrome() {
        let dir = crate::test_dir().join(format!("awak-ua-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("chrome");
        std::fs::write(&fake, "#!/bin/sh\necho 'Google Chrome 156.0.8078.47 '\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test starting a process at the same moment can hold the
        // new file open, and Linux then refuses to run it: once more.
        let ua = (0..50)
            .find_map(|_| {
                user_agent(&fake).or_else(|| {
                    std::thread::sleep(Duration::from_millis(20));
                    None
                })
            })
            .unwrap();
        assert!(ua.contains("Chrome/156.0.8078.47 Safari/537.36") && !ua.contains("Headless"), "{ua}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_when_signed_out() {
        assert!(shape("Sign in", "https://login.microsoftonline.com/common/oauth2", "Pick an account").contains("not signed in"));
        assert!(!shape("Chat | Teams", "https://teams.microsoft.com/v2/", "Lee: PR 617 merged").contains("not signed in"));
        assert!(shape("Slack", "https://slack.com/signin", "Sign in to Slack").contains("not signed in"));
        let long = "a".repeat(MAX_TEXT + 10) + "NEWEST";
        assert!(shape("t", "u", &long).ends_with("NEWEST"), "the end (newest messages) is kept");
    }

    #[test]
    fn says_how_the_teams_tab_looks() {
        let stuck = status_line(&json!({"tab": "tab", "splash": true, "visibility": "hidden", "textLength": 34, "hookAuth": false, "storedAuth": false}));
        assert_eq!(stuck, "Teams tab: stuck on \"We're setting things up for you\"; in the background; sign-in for posting not found yet");
        let ok = status_line(&json!({"tab": "own window", "splash": false, "visibility": "visible", "textLength": 5000, "hookAuth": true}));
        assert!(ok.starts_with("Teams window: loaded; shown; sign-in for posting found"), "{ok}");
        assert!(status_line(&json!({"tab": "none"})).contains("not open yet"));
    }


    #[tokio::test]
    async fn posting_needs_a_real_teams_link() {
        let dir = crate::test_dir().join(format!("awak-postlink-test-{}", std::process::id()));
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let e = post(&app, "https://teams.microsoft.com/v2/#channel=ci-builds/msg=Lee-2026-12-04T11:19", "hi", None).await.unwrap_err().to_string();
        assert!(e.contains("Never build a link yourself"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

}
