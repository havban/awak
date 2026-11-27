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
    /// Recent failed sign-ins, from anywhere.
    pub failures: Arc<std::sync::Mutex<Vec<std::time::Instant>>>,
}

/// Failed sign-ins allowed in `LOCK_WINDOW` before sign-in is refused for
/// everyone until the window has passed. The token is 192 random bits, so
/// this only stops noise; it never locks out a session that is signed in.
const MAX_FAILURES: usize = 10;
const LOCK_WINDOW: Duration = Duration::from_secs(15 * 60);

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

/// The access token for the web app, made on first use.
pub fn token(data: &FsPath) -> anyhow::Result<String> {
    let p = data.join("web-token");
    if let Ok(t) = std::fs::read_to_string(&p) {
        if t.trim().len() >= 20 {
            return Ok(t.trim().to_string());
        }
    }
    let mut bytes = [0u8; 24];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    use base64::Engine as _;
    let t = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    std::fs::create_dir_all(data)?;
    write_private(&p, t.as_bytes())?;
    Ok(t)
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
        .route("/api/crew/random-name", post(random_name))
        .route("/api/avatar/{id}", get(avatar))
        .route("/api/avatar-preview", get(avatar_preview))
        .route("/api/crew/{id}/jobs", post(job_add))
        .route("/api/reviews", post(review_open))
        .route("/api/reviews/dismiss", post(review_dismiss))
        .route("/api/crew/{id}/let-go", post(let_go))
        .route("/api/jobs/{id}/send-back", post(job_send_back))
        .route("/api/jobs/{id}", delete(job_delete))
        .route("/api/jobs/{id}/pin", post(job_pin))
        .route("/api/jobs/{id}/rename", post(job_rename))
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

/// awak can be reached from the internet (behind a proxy), so: no framing by
/// other sites, no MIME sniffing, no referrer, and API answers never cached.
async fn security_headers(req: Request, next: Next) -> Response {
    let api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::X_FRAME_OPTIONS, header::HeaderValue::from_static("DENY"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, header::HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, header::HeaderValue::from_static("no-referrer"));
    if api {
        h.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store, private"));
    }
    res
}

fn same(a: &str, b: &str) -> bool {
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
    let locked = {
        let mut f = web.failures.lock().unwrap();
        f.retain(|t| t.elapsed() < LOCK_WINDOW);
        f.len() >= MAX_FAILURES
    };
    if locked {
        return (StatusCode::TOO_MANY_REQUESTS, "Too many wrong tokens. Sign-in is paused for 15 minutes.").into_response();
    }
    if !same(b.token.trim(), &web.token) {
        web.failures.lock().unwrap().push(std::time::Instant::now());
        tracing::warn!("failed sign-in from {}", client_ip(&headers));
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
        "workspaces": app.list(), "reviews": crate::review::load(app), "schedules": scheds, "crews": crews, "jobs": jobs, "usage": usage,
        "settings": app.settings(), "defaults": Settings::default(), "home": std::env::var("HOME").unwrap_or_default(),
        "host": hostname(), "version": crate::update::CURRENT, "terminal": term::available(),
        "presets": presets, "traits": traits, "modes": modes, "genders": genders,
        "push_key": web.push.public, "push_subs": web.push.count(),
        "accounts": app.accounts(), "usages": app.usages.lock().unwrap().clone(),
    }))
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
    permission_mode: Option<String>,
    /// Another Claude account: an id, "default" or "auto".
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
    if let Some(a) = p.account {
        ops::set_account(&web.app, &w.id, &a).map_err(bad)?;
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
    web.app.update(&id, |w| w.mcp_issues.clear());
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

async fn settings(State(web): State<Web>, Json(mut s): Json<Settings>) -> Res<Json<Settings>> {
    ops::normalize_settings(&web.app, &mut s).map_err(bad)?;
    web.app.save_settings(s.clone());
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
}

async fn job_add(State(web): State<Web>, Path(id): Path<String>, Json(b): Json<JobBody>) -> Res<Json<Value>> {
    if b.title.trim().is_empty() {
        return Err(bad("a job needs a title"));
    }
    let mut j = crew::add_job(&web.app, &id, &b.title, &b.prompt, b.account, b.jira).map_err(bad)?;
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

async fn review_dismiss(State(web): State<Web>, Json(b): Json<ReviewBody>) -> Res<Json<Value>> {
    crate::review::dismiss(&web.app, &b.url).map_err(bad)?;
    Ok(Json(Value::Null))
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

/// Attaches a browser terminal (xterm.js) to the workspace's tmux session.
/// Messages from the browser: {"i": "keys"} and {"r": [cols, rows]}.
async fn term_loop(app: Shared, id: String, socket: WebSocket) {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let Some(w) = app.get(&id) else { return };
    if !term::alive(&id) {
        let (a, w2) = (app.clone(), w.clone());
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || term::start(&a, &w2)).await {
            tracing::warn!("start terminal: {e}");
            return;
        }
    }
    let pty = match native_pty_system().openpty(PtySize { rows: 40, cols: 100, pixel_width: 0, pixel_height: 0 }) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("openpty: {e}");
            return;
        }
    };
    let (prog, args) = term::attach_command(&id);
    let mut cmd = CommandBuilder::new(prog);
    cmd.args(args);
    cmd.env("TERM", "xterm-256color");
    let mut child = match pty.slave.spawn_command(cmd) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("attach tmux: {e}");
            return;
        }
    };
    drop(pty.slave);
    let master = pty.master;
    let (Ok(mut reader), Ok(mut writer)) = (master.try_clone_reader(), master.take_writer()) else {
        let _ = child.kill();
        return;
    };
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16384];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out_tx.blocking_send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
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
            if writer.write_all(s.as_bytes()).is_err() {
                break;
            }
        } else if let Some(r) = v["r"].as_array() {
            let cols = r.first().and_then(Value::as_u64).unwrap_or(100).clamp(20, 500) as u16;
            let rows = r.get(1).and_then(Value::as_u64).unwrap_or(40).clamp(5, 200) as u16;
            let _ = master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }
    }
    // Detaching leaves Claude running in tmux.
    let _ = child.kill();
    send_task.abort();
}
