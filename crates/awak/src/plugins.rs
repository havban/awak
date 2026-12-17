//! Plugins (protocol awak-plugin/1, docs/plugin-api.md): programs in
//! <data>/plugins/<name>/, described by a plugin.json. awak starts each one
//! and talks JSON-RPC 2.0 with it over its stdin/stdout, one message per
//! line. A plugin can add pages, a sidebar section, settings, tools for
//! agents and listen to events; it can ask awak to notify, add crew jobs,
//! send messages and list workspaces and crew.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::app::{Out, Shared};

pub const PROTOCOL: &str = "awak-plugin/1";
const TIMEOUT: Duration = Duration::from_secs(30);

/// plugin.json.
#[derive(Deserialize, Clone, Debug)]
pub struct Manifest {
    pub name: String,
    /// The program and its arguments, relative to the plugin's folder.
    pub command: Command,
    #[serde(default)]
    pub description: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Command {
    One(String),
    Args(Vec<String>),
}

/// What the UI needs to know about a plugin.
#[derive(Serialize, Clone, Debug, Default)]
pub struct View {
    pub name: String,
    pub dir: String,
    /// starting, running, stopped or error.
    pub status: String,
    pub error: String,
    /// Its `initialize` answer: version, description, contributes.
    pub info: Value,
    /// Its sidebar items, as last fetched.
    pub sidebar: Vec<Value>,
    /// Its tools' names.
    pub tools: Vec<String>,
    /// Its settings, secrets left out (`secret_set` says which are set).
    pub settings: HashMap<String, String>,
    pub secret_set: Vec<String>,
    /// Where it came from, when installed from git (plugin_git.rs).
    pub source: Option<crate::plugin_git::Source>,
    /// Being fetched or reinstalled from its repo now.
    pub updating: bool,
}

struct Running {
    name: String,
    dir: PathBuf,
    tx: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    next: AtomicU64,
    state: Mutex<View>,
    tools: Mutex<Vec<Value>>,
}

#[derive(Default)]
pub struct Plugins {
    list: Mutex<Vec<Arc<Running>>>,
    /// The last lines each plugin wrote (stderr and `awak/log`), by name;
    /// kept across restarts, so a crash's last words can be read.
    logs: Mutex<HashMap<String, std::collections::VecDeque<String>>>,
    /// The plugins being updated from their repo.
    updating: Mutex<std::collections::HashSet<String>>,
}

const LOG_LINES: usize = 300;

fn log_line(app: &Shared, name: &str, line: String) {
    tracing::info!("plugin {name}: {line}");
    let mut logs = app.plugins.logs.lock().unwrap();
    let l = logs.entry(name.to_string()).or_default();
    if l.len() == LOG_LINES {
        l.pop_front();
    }
    l.push_back(format!("{} {line}", chrono::Local::now().format("%H:%M:%S")));
}

/// A plugin's last `n` log lines (stderr, `awak/log`, starts and stops).
pub fn logs(app: &Shared, name: &str, n: usize) -> Vec<String> {
    let logs = app.plugins.logs.lock().unwrap();
    let l = logs.get(name).map(|l| l.iter().cloned().collect::<Vec<_>>()).unwrap_or_default();
    l[l.len().saturating_sub(n)..].to_vec()
}

pub fn dir(data: &Path) -> PathBuf {
    data.join("plugins")
}

fn settings_path(plugin_dir: &Path) -> PathBuf {
    plugin_dir.join("settings.json")
}

fn load_settings(plugin_dir: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(settings_path(plugin_dir)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

// ---------------------------------------------------------------- starting

/// Starts every plugin in <data>/plugins.
pub async fn start_all(app: Shared) {
    let Ok(rd) = std::fs::read_dir(dir(&app.data)) else { return };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("plugin.json").is_file()).collect();
    dirs.sort();
    for d in dirs {
        if let Err(e) = start(&app, &d).await {
            tracing::warn!("plugin {}: {e}", d.display());
        }
    }
}

/// Starts (or restarts) the plugin in `plugin_dir`.
pub async fn start(app: &Shared, plugin_dir: &Path) -> anyhow::Result<()> {
    let m: Manifest = serde_json::from_str(&std::fs::read_to_string(plugin_dir.join("plugin.json"))?)
        .map_err(|e| anyhow!("plugin.json: {e}"))?;
    stop(app, &m.name);
    let args = match &m.command {
        Command::One(c) => vec![c.clone()],
        Command::Args(a) => a.clone(),
    };
    let Some((prog, rest)) = args.split_first() else { bail!("plugin.json: empty command") };
    // A relative program is in the plugin's folder.
    let prog = if prog.starts_with("./") || prog.starts_with("../") { plugin_dir.join(prog).display().to_string() } else { prog.clone() };
    let mut cmd = tokio::process::Command::new(&prog);
    cmd.args(rest)
        .current_dir(plugin_dir)
        .env("AWAK_PLUGIN_DIR", plugin_dir)
        .env("AWAK_DATA", &app.data)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // "Text file busy": the program was just written (installed) and is
    // still open for writing somewhere (another thread's fork not yet at
    // exec); it clears in a moment.
    let mut tries = 0;
    let mut child = loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            r => break r.map_err(|e| anyhow!("starting {prog}: {e}"))?,
        }
    };
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let p = Arc::new(Running {
        name: m.name.clone(),
        dir: plugin_dir.to_path_buf(),
        tx,
        pending: Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
        state: Mutex::new(View {
            name: m.name.clone(),
            dir: plugin_dir.display().to_string(),
            status: "starting".into(),
            source: crate::plugin_git::load(plugin_dir),
            ..View::default()
        }),
        tools: Mutex::new(vec![]),
    });
    app.plugins.list.lock().unwrap().push(p.clone());

    let mut stdin = child.stdin.take().unwrap();
    tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if stdin.write_all(format!("{line}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let stderr = child.stderr.take().unwrap();
    let (p2, a2) = (p.clone(), app.clone());
    log_line(app, &m.name, format!("[awak] starting {}", plugin_dir.display()));
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            log_line(&a2, &p2.name, format!("[stderr] {l}"));
            let mut st = p2.state.lock().unwrap();
            st.error = crate::app::shorten(&l, 300);
        }
    });
    let stdout = child.stdout.take().unwrap();
    let (a, p3) = (app.clone(), p.clone());
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            if v.get("method").is_some() {
                // A call or notification from the plugin.
                let (a, p) = (a.clone(), p3.clone());
                tokio::spawn(async move {
                    let r = from_plugin(&a, &p, v["method"].as_str().unwrap_or(""), &v["params"]).await;
                    if let Some(id) = v.get("id").filter(|i| !i.is_null()) {
                        let reply = match r {
                            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": e.to_string()}}),
                        };
                        let _ = p.tx.send(reply.to_string());
                    }
                });
            } else if let Some(id) = v["id"].as_u64()
                && let Some(t) = p3.pending.lock().unwrap().remove(&id) {
                    let _ = t.send(match v.get("error") {
                        Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                        None => Ok(v["result"].clone()),
                    });
                }
        }
        // Its output closed: it ended.
        let code = child.wait().await.ok().and_then(|s| s.code()).map_or("none".into(), |c| c.to_string());
        let stopped = p3.state.lock().unwrap().status == "stopped";
        log_line(&a, &p3.name, if stopped { format!("[awak] stopped (exit code {code})") } else { format!("[awak] exited on its own (code {code})") });
        {
            let mut st = p3.state.lock().unwrap();
            if st.status != "stopped" {
                st.status = "error".into();
                if st.error.is_empty() {
                    st.error = "the plugin stopped".into();
                }
            }
        }
        broadcast(&a);
    });

    // Hello, then what it adds.
    let settings = load_settings(plugin_dir);
    let info = request(&p, "initialize", json!({"protocol": PROTOCOL, "awak": {"version": crate::update::CURRENT}, "settings": settings})).await;
    let mut info = match info {
        Ok(i) => i,
        Err(e) => {
            fail(app, &p, &format!("initialize: {e}"));
            return Ok(());
        }
    };
    if info["protocol"].as_str().is_some_and(|v| v != PROTOCOL) {
        fail(app, &p, &format!("speaks {}, awak speaks {PROTOCOL}", info["protocol"]));
        return Ok(());
    }
    if info["description"].as_str().is_none_or(str::is_empty) {
        info["description"] = json!(m.description);
    }
    let c = info["contributes"].clone();
    if c["tools"] == true
        && let Ok(t) = request(&p, "tools/list", json!({})).await {
            *p.tools.lock().unwrap() = t["tools"].as_array().cloned().unwrap_or_default();
        }
    {
        let mut st = p.state.lock().unwrap();
        st.status = "running".into();
        st.error.clear();
        st.info = info;
        st.tools = p.tools.lock().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect();
    }
    fill_settings(&p);
    if c["sidebar"].is_object() {
        refresh_sidebar(app, &p).await;
    }
    broadcast(app);
    Ok(())
}

fn fail(app: &Shared, p: &Running, why: &str) {
    {
        let mut st = p.state.lock().unwrap();
        st.status = "error".into();
        st.error = why.to_string();
    }
    broadcast(app);
}

/// Stops a plugin (it gets `shutdown`, then its input closes).
pub fn stop(app: &Shared, name: &str) {
    let mut list = app.plugins.list.lock().unwrap();
    if let Some(i) = list.iter().position(|p| p.name == name) {
        let p = list.remove(i);
        p.state.lock().unwrap().status = "stopped".into();
        let _ = p.tx.send(json!({"jsonrpc": "2.0", "method": "shutdown"}).to_string());
    }
}

/// Restarts a plugin by name (its folder may have a new build).
pub async fn restart(app: &Shared, name: &str) -> anyhow::Result<()> {
    let d = get(app, name).map(|p| p.dir.clone()).or_else(|| {
        let d = dir(&app.data).join(name);
        d.join("plugin.json").is_file().then_some(d)
    });
    match d {
        Some(d) => start(app, &d).await,
        None => bail!("no plugin named {name}"),
    }
}

fn get(app: &Shared, name: &str) -> Option<Arc<Running>> {
    app.plugins.list.lock().unwrap().iter().find(|p| p.name == name).cloned()
}

async fn request(p: &Running, method: &str, params: Value) -> Result<Value, String> {
    let id = p.next.fetch_add(1, Ordering::SeqCst);
    let (t, r) = oneshot::channel();
    p.pending.lock().unwrap().insert(id, t);
    if p.tx.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()).is_err() {
        return Err("the plugin is not running".into());
    }
    match tokio::time::timeout(TIMEOUT, r).await {
        Ok(Ok(v)) => v,
        _ => {
            p.pending.lock().unwrap().remove(&id);
            Err(format!("{} did not answer {method}", p.name))
        }
    }
}

fn tell(p: &Running, method: &str, params: Value) {
    let _ = p.tx.send(json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string());
}

// ---------------------------------------------------------------- installing

/// Installs a plugin from a folder with a plugin.json: a Rust project
/// (Cargo.toml) is built (release) first. Copies the program and
/// plugin.json into <data>/plugins/<name>/; with `link`, copies nothing and
/// runs the program from the project's target folder (rebuild, then
/// restart). Returns the plugin's name and folder.
pub fn install(data: &Path, src: &Path, link: bool) -> anyhow::Result<(String, PathBuf)> {
    let src = std::fs::canonicalize(src).map_err(|e| anyhow!("{}: {e}", src.display()))?;
    let manifest_path = src.join("plugin.json");
    let text = std::fs::read_to_string(&manifest_path).map_err(|_| anyhow!("{} has no plugin.json", src.display()))?;
    let mut manifest: Value = serde_json::from_str(&text).map_err(|e| anyhow!("plugin.json: {e}"))?;
    let m: Manifest = serde_json::from_value(manifest.clone()).map_err(|e| anyhow!("plugin.json: {e}"))?;
    if m.name.is_empty() || !m.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("plugin.json: the name must be letters, digits, - or _");
    }
    let prog = match &m.command {
        Command::One(c) => c.clone(),
        Command::Args(a) => a.first().cloned().unwrap_or_default(),
    };
    let dest = dir(data).join(&m.name);
    std::fs::create_dir_all(&dest)?;

    let built = if src.join("Cargo.toml").is_file() {
        // Build it, then find the program in the target folder.
        let profile = if link { "debug" } else { "release" };
        let mut c = std::process::Command::new(cargo());
        c.arg("build").arg("--manifest-path").arg(src.join("Cargo.toml"));
        if !link {
            c.arg("--release");
        }
        let st = c.status().map_err(|e| anyhow!("cargo: {e}"))?;
        if !st.success() {
            bail!("the build failed");
        }
        let out = std::process::Command::new(cargo())
            .args(["metadata", "--format-version", "1", "--no-deps", "--manifest-path"])
            .arg(src.join("Cargo.toml"))
            .output()?;
        let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| anyhow!("cargo metadata: {e}"))?;
        let target = PathBuf::from(meta["target_directory"].as_str().unwrap_or("target"));
        let bin = prog.trim_start_matches("./");
        let path = target.join(profile).join(format!("{bin}{}", std::env::consts::EXE_SUFFIX));
        if !path.is_file() {
            bail!("built, but {} is not there (plugin.json's command must be the binary's name)", path.display());
        }
        Some(path)
    } else {
        None
    };

    if link {
        // Run it where it is: the built binary, or the folder's program.
        let path = built.clone().unwrap_or_else(|| src.join(prog.trim_start_matches("./")));
        manifest["command"] = match &m.command {
            Command::One(_) => json!(path),
            Command::Args(a) => json!(std::iter::once(path.display().to_string()).chain(a.iter().skip(1).cloned()).collect::<Vec<_>>()),
        };
        manifest["linked_from"] = json!(src);
    } else if let Some(bin) = &built {
        let name = bin.file_name().unwrap();
        // Next to the old one, then a rename: a running copy is not overwritten.
        let tmp = dest.join(format!("{}.new", name.to_string_lossy()));
        std::fs::copy(bin, &tmp)?;
        std::fs::rename(&tmp, dest.join(name))?;
    } else {
        // An already built plugin: its files, as they are.
        for e in std::fs::read_dir(&src)?.flatten() {
            let p = e.path();
            if p.is_file() && p.file_name().is_some_and(|n| n != "settings.json" && n != "source.json") {
                std::fs::copy(&p, dest.join(e.file_name()))?;
            }
        }
    }
    std::fs::write(dest.join("plugin.json"), serde_json::to_string_pretty(&manifest)?)?;
    // Installed from a folder now: no longer from git (plugin_git.rs writes
    // its own after this).
    let _ = std::fs::remove_file(crate::plugin_git::source_path(&dest));
    Ok((m.name, dest))
}

fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_default();
        let c = format!("{home}/.cargo/bin/cargo");
        if Path::new(&c).is_file() { c } else { "cargo".into() }
    })
}

/// Removes an installed plugin (stops it first).
pub fn remove(app: &Shared, name: &str) -> anyhow::Result<()> {
    stop(app, name);
    let d = dir(&app.data).join(name);
    if !d.join("plugin.json").is_file() {
        bail!("no plugin named {name}");
    }
    std::fs::remove_dir_all(&d)?;
    // Its repo's clone, if no other plugin comes from there.
    crate::plugin_git::prune(&app.data);
    broadcast(app);
    Ok(())
}

// ---------------------------------------------------------------- the UI

/// Every plugin, for the UI.
pub fn views(app: &Shared) -> Vec<View> {
    let updating = app.plugins.updating.lock().unwrap().clone();
    app.plugins
        .list
        .lock()
        .unwrap()
        .iter()
        .map(|p| {
            let mut v = p.state.lock().unwrap().clone();
            v.updating = updating.contains(&v.name);
            v
        })
        .collect()
}

/// Marks plugins as being updated from their repo (or done), for the UI.
pub fn set_updating(app: &Shared, names: &[String], on: bool) {
    {
        let mut u = app.plugins.updating.lock().unwrap();
        for n in names {
            if on {
                u.insert(n.clone());
            } else {
                u.remove(n);
            }
        }
    }
    broadcast(app);
}

/// Reads a plugin's source.json again (after a check), for the UI.
pub fn refresh_source(app: &Shared, name: &str) {
    if let Some(p) = get(app, name) {
        p.state.lock().unwrap().source = crate::plugin_git::load(&p.dir);
        broadcast(app);
    }
}

fn broadcast(app: &Shared) {
    app.emit(Out::Plugins { list: views(app) });
}

/// Settings for the UI: stored values, secrets left out.
fn fill_settings(p: &Running) {
    let stored = load_settings(&p.dir);
    let mut st = p.state.lock().unwrap();
    let secrets: Vec<String> = st.info["contributes"]["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["type"] == "secret")
        .filter_map(|f| f["key"].as_str().map(str::to_string))
        .collect();
    st.secret_set = secrets.iter().filter(|k| stored.get(*k).is_some_and(|v| !v.is_empty())).cloned().collect();
    st.settings = stored.into_iter().filter(|(k, _)| !secrets.contains(k)).collect();
}

async fn refresh_sidebar(app: &Shared, p: &Running) {
    if let Ok(r) = request(p, "sidebar/get", json!({})).await {
        p.state.lock().unwrap().sidebar = r["items"].as_array().cloned().unwrap_or_default();
        broadcast(app);
    }
}

/// A page's content (blocks), from the plugin.
pub async fn page(app: &Shared, plugin: &str, page: &str) -> anyhow::Result<Value> {
    let p = get(app, plugin).ok_or_else(|| anyhow!("no plugin named {plugin}"))?;
    request(&p, "page/get", json!({"page": page})).await.map_err(|e| anyhow!(e))
}

/// A button or form on a plugin's page or sidebar: {toast, refresh, open}.
pub async fn action(app: &Shared, plugin: &str, call: Value) -> anyhow::Result<Value> {
    let p = get(app, plugin).ok_or_else(|| anyhow!("no plugin named {plugin}"))?;
    let r = request(&p, "action", call).await.map_err(|e| anyhow!(e))?;
    if r["refresh"] == true && p.state.lock().unwrap().info["contributes"]["sidebar"].is_object() {
        refresh_sidebar(app, &p).await;
    }
    Ok(r)
}

/// Saves a plugin's settings (a secret left empty keeps its old value) and
/// tells the plugin.
pub fn save_settings(app: &Shared, plugin: &str, values: HashMap<String, String>) -> anyhow::Result<()> {
    let p = get(app, plugin).ok_or_else(|| anyhow!("no plugin named {plugin}"))?;
    let mut stored = load_settings(&p.dir);
    for (k, v) in values {
        let secret = p.state.lock().unwrap().info["contributes"]["settings"].as_array().into_iter().flatten().any(|f| f["key"] == k.as_str() && f["type"] == "secret");
        if secret && v.is_empty() {
            continue;
        }
        stored.insert(k, v);
    }
    crate::web::write_private(&settings_path(&p.dir), serde_json::to_string_pretty(&stored)?.as_bytes())?;
    tell(&p, "settings/changed", json!({"settings": stored}));
    fill_settings(&p);
    broadcast(app);
    Ok(())
}

// ---------------------------------------------------------------- tools

/// Plugin tools for awak's MCP server, named `<plugin>__<tool>`.
pub fn mcp_tools(app: &Shared) -> Vec<Value> {
    mcp_tools_of(app)
}

pub fn mcp_tools_of(app: &crate::app::App) -> Vec<Value> {
    let list = app.plugins.list.lock().unwrap().clone();
    let mut out = vec![];
    for p in list {
        for t in p.tools.lock().unwrap().iter() {
            let mut t = t.clone();
            let name = format!("{}__{}", p.name, t["name"].as_str().unwrap_or(""));
            t["name"] = json!(name);
            out.push(t);
        }
    }
    out
}

/// An agent calls a plugin tool (`<plugin>__<tool>`): MCP `tools/call` result.
pub async fn call_tool(app: &Shared, full: &str, arguments: Value, workspace: Option<&str>) -> Value {
    let Some((plugin, tool)) = full.split_once("__") else {
        return json!({"content": [{"type": "text", "text": format!("no tool {full}")}], "isError": true});
    };
    let Some(p) = get(app, plugin) else {
        return json!({"content": [{"type": "text", "text": format!("plugin {plugin} is not running")}], "isError": true});
    };
    match request(&p, "tools/call", json!({"name": tool, "arguments": arguments, "workspace": workspace})).await {
        Ok(r) => r,
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    }
}

// ---------------------------------------------------------------- events

/// Forwards awak's events to the plugins that asked for them.
pub async fn run_events(app: Shared) {
    let mut rx = app.tx.subscribe();
    loop {
        match rx.recv().await {
            Ok(Out::Done { id, text }) => {
                let Some(w) = app.get(&id) else { continue };
                let ws = json!({"id": w.id, "name": w.name, "cwd": w.cwd});
                send_event(&app, "chat.finished", json!({"type": "chat.finished", "workspace": ws, "text": text}));
                if let Some(job) = w.job.as_ref().and_then(|j| app.jobs.lock().unwrap().iter().find(|x| &x.id == j).cloned()) {
                    let crew = crate::crew::get(&app, &job.crew).map(|c| c.name).unwrap_or_default();
                    send_event(&app, "job.finished", json!({"type": "job.finished", "job": {"id": job.id, "title": job.title, "crew": crew}, "workspace": ws, "result": text}));
                }
            }
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
}

/// Sends an event to the plugins that asked for its kind; returns their names.
pub fn send_event(app: &Shared, kind: &str, ev: Value) -> Vec<String> {
    let mut to = vec![];
    for p in app.plugins.list.lock().unwrap().iter() {
        let wants = p.state.lock().unwrap().info["contributes"]["events"].as_array().is_some_and(|e| e.iter().any(|x| x == kind));
        if wants {
            tell(p, "event", ev.clone());
            to.push(p.name.clone());
        }
    }
    to
}

// ---------------------------------------------------------------- calls into awak

async fn from_plugin(app: &Shared, p: &Arc<Running>, method: &str, params: &Value) -> anyhow::Result<Value> {
    let s = |k: &str| params[k].as_str().unwrap_or("").to_string();
    match method {
        "awak/notify" => {
            let ws = params["workspace"].as_str().and_then(|w| app.resolve(w)).map(|w| w.id);
            app.notify(ws.as_deref(), s("title"), s("body"));
            Ok(json!({}))
        }
        "awak/refresh" => {
            if params["sidebar"] == true {
                refresh_sidebar(app, p).await;
            }
            if let Some(page) = params["page"].as_str() {
                app.emit(Out::PluginPage { plugin: p.name.clone(), page: page.to_string() });
            }
            Ok(json!({}))
        }
        "awak/log" => {
            log_line(app, &p.name, format!("[log] {}", s("message")));
            Ok(json!({}))
        }
        "awak/workspaces" => Ok(json!(
            app.list()
                .iter()
                .map(|w| json!({"id": w.id, "name": w.name, "cwd": w.cwd, "kind": w.kind, "status": w.status, "crew": w.crew, "job": w.job}))
                .collect::<Vec<_>>()
        )),
        "awak/crew" => {
            let crews = app.crews.lock().unwrap().clone();
            Ok(Value::Array(crews.iter().map(|c| crate::crew::summary(app, c)).collect()))
        }
        "awak/addJob" => {
            let crew = crate::crew::resolve(app, &s("crew")).ok_or_else(|| anyhow!("no crew member {}", s("crew")))?;
            let account = params["account"].as_str().map(str::to_string);
            let jira = params["jira"].as_str().map(str::to_string);
            let j = crate::crew::add_job(app, &crew.id, &s("title"), &s("prompt"), account, jira, None)?;
            Ok(serde_json::to_value(j)?)
        }
        "awak/send" => {
            let text = for_agent(app, &s("workspace"), &p.name, &s("text"));
            let w = crate::ops::deliver(app, &s("workspace"), &text, Some(&p.name)).await?;
            Ok(json!({"workspace": w.name}))
        }
        m => bail!("unknown method {m}"),
    }
}

/// A plugin message longer than this goes to a chat shortened.
const LONG_MESSAGE: usize = 4000;

/// A long plugin message (every run of a build, a whole log) stays in the
/// chat's context for every later turn: a chat gets its start, and the
/// whole text as a file in the uploads folder, which it reads without a
/// permission prompt when it needs more. A terminal (no such folder) and
/// short messages get it as it is.
fn for_agent(app: &Shared, workspace: &str, plugin: &str, text: &str) -> String {
    if text.len() <= LONG_MESSAGE || app.resolve(workspace).is_none_or(|w| w.kind != crate::app::Kind::Chat) {
        return text.to_string();
    }
    let Ok(path) = crate::uploads::save(&app.data, &format!("{plugin}-message.txt"), text.as_bytes()) else {
        return text.to_string();
    };
    let mut cut = LONG_MESSAGE / 2;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let head = text[..cut].rsplit_once('\n').map_or(&text[..cut], |(h, _)| h);
    format!("{}\n\n… (shortened: the whole message, {} characters, is in {}; read it if you need the rest)", head.trim_end(), text.len(), path.display())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Instant;

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            if t.elapsed() > Duration::from_secs(20) {
                panic!("timed out waiting for {what}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Builds the hello example plugin (examples/plugins/hello).
    pub(crate) fn hello_binary() -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = std::process::Command::new(cargo).args(["build", "-q", "-p", "awak-hello-plugin"]).current_dir(&root).status().unwrap();
        assert!(st.success(), "building the hello plugin");
        let target = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("target"));
        target.join("debug/hello-plugin")
    }

    /// Installing: linked from its Rust project (built, run in place), or
    /// copied from a folder with a built plugin; removing.
    /// A long plugin message reaches a chat as its start and the whole
    /// text in a file it can read; a short one, or one for a terminal, as is.
    #[test]
    fn long_plugin_messages_are_shortened_for_chats() {
        let data = crate::test_dir().join(format!("awak-plugin-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        let now = chrono::Utc::now();
        for (id, kind) in [("job", "chat"), ("term", "terminal")] {
            app.insert(serde_json::from_value(json!({"id": id, "name": id, "cwd": "/tmp", "kind": kind, "permission_mode": "default",
                "status": "idle", "created_at": now, "updated_at": now})).unwrap());
        }
        let long: String = (1..=200).map(|i| format!("run #{i}: acme-api passed in 4m10s, 312 tests, 0 failures, é\n")).collect();
        assert_eq!(for_agent(&app, "job", "jenkins", "all 3 runs finished"), "all 3 runs finished");
        assert_eq!(for_agent(&app, "term", "jenkins", &long), long);
        let short = for_agent(&app, "job", "jenkins", &long);
        assert!(short.len() < LONG_MESSAGE && short.starts_with("run #1: acme-api passed"), "{short}");
        let path = short.split(" is in ").nth(1).and_then(|r| r.split(';').next()).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), long, "the whole message is in the file");
        assert!(path.starts_with(&crate::uploads::dir(&app.data).display().to_string()), "readable by every chat without a prompt");
        let _ = std::fs::remove_dir_all(&data);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn install_link_copy_remove() {
        let bin = hello_binary();
        let data = crate::test_dir().join(format!("awak-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/hello");

        let (name, dest) = install(&data, &project, true).unwrap();
        assert_eq!(name, "hello");
        let m: Value = serde_json::from_str(&std::fs::read_to_string(dest.join("plugin.json")).unwrap()).unwrap();
        assert!(m["command"].as_str().unwrap().ends_with("target/debug/hello-plugin"), "runs from the project: {m}");
        assert!(!dest.join("hello-plugin").exists(), "nothing copied");
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        start(&app, &dest).await.unwrap();
        assert_eq!(views(&app)[0].status, "running");
        remove(&app, "hello").unwrap();
        assert!(!dest.exists() && views(&app).is_empty());

        // A folder with a built plugin: copied as it is.
        let built = data.join("built");
        std::fs::create_dir_all(&built).unwrap();
        std::fs::copy(&bin, built.join("hello-plugin")).unwrap();
        std::fs::copy(project.join("plugin.json"), built.join("plugin.json")).unwrap();
        let (_, dest) = install(&data, &built, false).unwrap();
        assert!(dest.join("hello-plugin").is_file() && dest.join("plugin.json").is_file());
        start(&app, &dest).await.unwrap();
        assert_eq!(views(&app)[0].status, "running");
        stop(&app, "hello");
        assert!(install(&data, &data.join("nothing-here"), false).is_err());
        let _ = std::fs::remove_dir_all(&data);
    }

    /// The hello plugin through awak: start, sidebar, page, form, settings
    /// (secret kept from the UI), tool, event, stop.
    #[tokio::test(flavor = "multi_thread")]
    async fn hello_plugin_end_to_end() {
        let bin = hello_binary();
        let data = crate::test_dir().join(format!("awak-plugin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let pdir = dir(&data).join("hello");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("plugin.json"), json!({"name": "hello", "command": [bin]}).to_string()).unwrap();
        let app = std::sync::Arc::new(crate::app::App::load(data.clone(), "claude".into(), String::new()).unwrap());
        tokio::spawn(run_events(app.clone()));
        start_all(app.clone()).await;

        let v = views(&app);
        assert_eq!(v[0].status, "running", "{v:?}");
        assert_eq!(v[0].info["contributes"]["pages"][0]["id"], "main");
        assert_eq!(v[0].tools, ["greet"]);
        assert_eq!(v[0].sidebar.len(), 2);

        let p = page(&app, "hello", "main").await.unwrap();
        assert_eq!(p["title"], "Hello");
        let kinds: Vec<&str> = p["blocks"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "form", "items", "table", "buttons"]);
        assert!(p["blocks"][0]["text"].as_str().unwrap().contains("0 workspaces"), "the plugin asked awak");

        let r = action(&app, "hello", json!({"source": "page:main", "action": "greet", "values": {"name": "Ana"}})).await.unwrap();
        assert_eq!((r["toast"].as_str(), r["refresh"].as_bool()), (Some("Hello Ana!"), Some(true)));
        wait_for("sidebar update", || views(&app)[0].sidebar.iter().any(|i| i["title"] == "1 greeted")).await;

        save_settings(&app, "hello", HashMap::from([("greeting".into(), "Hi".into()), ("token".into(), "s3cret".into())])).unwrap();
        let v = views(&app);
        assert_eq!(v[0].settings.get("greeting").map(String::as_str), Some("Hi"));
        assert!(!v[0].settings.contains_key("token") && v[0].secret_set == ["token"], "the secret stays out of the UI");
        assert!(std::fs::read_to_string(pdir.join("settings.json")).unwrap().contains("s3cret"), "but is stored for the plugin");
        // An empty secret keeps the old one.
        save_settings(&app, "hello", HashMap::from([("token".into(), String::new())])).unwrap();
        assert!(std::fs::read_to_string(pdir.join("settings.json")).unwrap().contains("s3cret"));
        let p = page(&app, "hello", "main").await.unwrap();
        assert!(p["blocks"][0]["text"].as_str().unwrap().contains("Secret set: true"));

        assert!(mcp_tools(&app).iter().any(|t| t["name"] == "hello__greet"));
        let t = call_tool(&app, "hello__greet", json!({"name": "Bob"}), None).await;
        assert_eq!(t["content"][0]["text"], "Hi Bob!");

        let mut bus = app.tx.subscribe();
        let w = crate::ops::create(&app, crate::ops::NewWs { name: Some("api".into()), cwd: data.display().to_string(), kind: Some(crate::app::Kind::Chat), ..Default::default() })
            .await
            .unwrap();
        app.emit(Out::Done { id: w.id.clone(), text: "ok".into() });
        let t = Instant::now();
        let mut got = None;
        while t.elapsed() < Duration::from_secs(10) && got.is_none() {
            if let Ok(Ok(Out::Notify { title, body, .. })) = tokio::time::timeout(Duration::from_millis(200), bus.recv()).await
                && title == "hello plugin" {
                    got = Some(body);
                }
        }
        assert_eq!(got.as_deref(), Some("api finished"), "the plugin heard the event and notified");

        stop(&app, "hello");
        assert!(views(&app).is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }
}
