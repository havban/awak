//! Control socket: the `awak` CLI and Claude Code hooks talk to the running
//! app through a Unix socket in the data folder. One JSON request per line,
//! one JSON reply per line.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::app::{Kind, Shared};
use crate::ops::{self, NewWs};

pub fn socket_path(data: &Path) -> PathBuf {
    data.join("awak.sock")
}

/// Binds the socket, refusing to start a second copy of the app.
pub async fn bind(path: &Path) -> anyhow::Result<UnixListener> {
    // One awak per data folder: an exclusive lock the system lets go of when
    // the process ends (a force-quit too). The socket alone is not enough: a
    // frozen awak does not answer on it, and a second one would start.
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path.with_extension("lock"))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            bail!("awak is already running (it may not be responding: quit it, or force-quit it, first)");
        }
        // Held for as long as this awak runs.
        std::mem::forget(lock);
    }
    if path.exists() {
        if UnixStream::connect(path).await.is_ok() {
            bail!("awak is already running (socket {})", path.display());
        }
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(l)
}

pub async fn serve(app: Shared, listener: UnixListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let app = app.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let reply = match serde_json::from_str::<Value>(&line) {
                    Ok(req) => match handle(&app, &req).await {
                        Ok(v) => json!({"ok": true, "data": v}),
                        Err(e) => json!({"ok": false, "error": e.to_string()}),
                    },
                    Err(e) => json!({"ok": false, "error": format!("bad request: {e}")}),
                };
                if w.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
    }
}

fn s<'a>(req: &'a Value, k: &str) -> Option<&'a str> {
    req[k].as_str()
}

pub(crate) async fn handle(app: &Shared, req: &Value) -> anyhow::Result<Value> {
    let need = |k: &str| s(req, k).ok_or_else(|| anyhow!("missing {k}"));
    match need("op")? {
        "list" => Ok(serde_json::to_value(app.list())?),
        "status" => {
            let r = crate::status::report(app, s(req, "workspace"), req["all"] == true);
            Ok(json!({"text": crate::status::text(&r, chrono::Utc::now()), "report": r}))
        }
        "send" => {
            let (w, reply) = ops::send(
                app,
                need("target")?,
                need("text")?,
                s(req, "from"),
                req["wait"].as_bool().unwrap_or(false),
                req["timeout"].as_u64(),
            )
            .await?;
            Ok(json!({"workspace": w.name, "reply": reply}))
        }
        "read" => ops::read(
            app,
            need("target")?,
            req["n"].as_u64().unwrap_or(1) as usize,
            req["screen"].as_bool().unwrap_or(false),
        ),
        // `awak new`: a job on a crew board (see crew::new_job).
        "new_job" => {
            let (c, j) = crate::crew::new_job(app, s(req, "from"), s(req, "crew"), need("cwd")?, s(req, "name"), s(req, "prompt").unwrap_or(""), s(req, "account").map(str::to_string), req["worktree"].as_bool())?;
            if req["pin"] == true {
                crate::crew::set_pinned(app, &j.id, true)?;
            }
            Ok(json!({"id": j.id, "title": j.title, "board": c.name}))
        }
        "new" => {
            let b = NewWs {
                name: s(req, "name").map(str::to_string),
                cwd: need("cwd")?.to_string(),
                kind: Some(if req["terminal"].as_bool().unwrap_or(false) { Kind::Terminal } else { Kind::Chat }),
                model: s(req, "model").map(str::to_string),
                permission_mode: s(req, "mode").map(str::to_string),
                prompt: s(req, "prompt").map(str::to_string),
                from: s(req, "from").and_then(|f| app.resolve(f)).map(|w| w.name),
                oneshot: false,
                effort: s(req, "effort").map(str::to_string),
                account: s(req, "account").map(str::to_string),
            };
            Ok(serde_json::to_value(ops::create(app, b).await?)?)
        }
        "ask" => {
            let b = NewWs {
                cwd: need("cwd")?.to_string(),
                model: s(req, "model").map(str::to_string),
                permission_mode: s(req, "mode").map(str::to_string),
                prompt: Some(need("prompt")?.to_string()),
                from: s(req, "from").and_then(|f| app.resolve(f)).map(|w| w.name),
                ..NewWs::default()
            };
            let (w, reply) = ops::ask(app, b, req["timeout"].as_u64()).await?;
            Ok(json!({"workspace": w.name, "reply": reply}))
        }
        // awak's MCP server: its tool list (search if on, plugins' tools) and
        // plugin tool calls.
        "mcp_tools" => {
            let mut tools = vec![];
            if app.settings().rag {
                tools.push(json!({"name": "search"}));
                // The project map's tools (map/mod.rs); `awak mcp` has their definitions.
                for t in crate::map::TOOLS {
                    tools.push(json!({"name": t}));
                }
            }
            if app.settings().background_browser {
                tools.push(json!({"name": "browser_open", "description": "Open a link and return the page's visible text. Teams links open in awak's pinned Teams tab in the user's Chrome (its extension, signed in); other sites in awak's hidden browser.",
                    "inputSchema": {"type": "object", "properties": {
                        "url": {"type": "string", "description": "https:// link, e.g. https://teams.microsoft.com/v2/ or a message's link"},
                        "wait_seconds": {"type": "integer", "description": "How long to let the page load (default 15)"}}, "required": ["url"]}}));
                tools.push(json!({"name": "browser_type", "description": "Type text into the open page's reply box (in Teams it finds the box itself; click Reply first with browser_click); new lines become line breaks. send: true presses Enter afterwards to send it. Post only in the conversation the user's link points to, once.",
                    "inputSchema": {"type": "object", "properties": {
                        "text": {"type": "string", "description": "The message"},
                        "send": {"type": "boolean", "description": "Press Enter to send it (default false: check the box first with browser_run)"}}, "required": ["text"]}}));
                tools.push(json!({"name": "browser_run", "description": "Run JavaScript in the page open in the background browser (click a chat, scroll up for older messages, expand a thread, click Reply and focus the box), then return its result and the page's text.",
                    "inputSchema": {"type": "object", "properties": {
                        "js": {"type": "string", "description": "An expression or async function body, e.g. document.querySelector('[title=\"Lee\"]').click()"},
                        "wait_seconds": {"type": "integer", "description": "How long to let the page settle after (default 5)"}}, "required": ["js"]}}));
            }
            if app.settings().background_browser {
                tools.push(json!({"name": "browser_reset", "description": "Teams: start over with a new Teams tab in the user's Chrome (awak's own, through its extension), when Teams is stuck (\"We're setting things up for you\", a page that does not load, a message that does not go). Then open your link again.",
                    "inputSchema": {"type": "object", "properties": {}}}));
                tools.push(json!({"name": "browser_post", "description": "Teams: post a message where a Teams link points (a message's link: a reply in its thread; a channel's link: a new post in that channel; a chat's link: the chat), in one step, the way to post in Teams. To @mention someone write `@[Full Name]` exactly as their name shows in that conversation (a real mention that notifies them); in a channel, `@[channel name]` exactly as Teams shows it (e.g. `@[General]`; `@[channel]` also works) mentions the channel and `@[team name]` (or `@[team]`) its team, which can notify everyone there: only when the user asks for it, else mention the people concerned; links become clickable (a bare URL, or [text](url)). It says who was mentioned and which names were not found (those stay plain text). Optionally with a file (its path). Returns how it went; if it says it was not posted, do not post again: tell the user.",
                    "inputSchema": {"type": "object", "properties": {
                        "url": {"type": "string", "description": "The Teams link of the message (or chat) to answer in"},
                        "text": {"type": "string", "description": "The message; new lines are kept; @[Full Name] mentions someone, @[channel] the channel, @[team] the team; URLs become links"},
                        "path": {"type": "string", "description": "Optional: a file to send with it (full path)"}}, "required": ["url", "text"]}}));
                tools.push(json!({"name": "browser_screenshot", "description": "Teams: a picture of awak's Teams tab in Chrome (shown or not), saved as a PNG whose path is returned: read it to see what Teams really shows when something does not work.",
                    "inputSchema": {"type": "object", "properties": {}}}));
                tools.push(json!({"name": "browser_attach", "description": "Teams: attach a file (its path on this computer) to the open reply box. Click Reply first; it is sent with your next browser_type send: true. Up to 20 MB.",
                    "inputSchema": {"type": "object", "properties": {
                        "path": {"type": "string", "description": "The file's full path"}}, "required": ["path"]}}));
                tools.push(json!({"name": "browser_click", "description": "Teams (through the Chrome extension): click the button, tab or item with this name (its label or text, e.g. \"Reply\", \"Activity\", a chat's name), then return the page's text.",
                    "inputSchema": {"type": "object", "properties": {
                        "target": {"type": "string", "description": "What to click, by its visible name or label"}}, "required": ["target"]}}));
            }
            tools.extend(crate::plugins::mcp_tools(app));
            Ok(json!({"tools": tools}))
        }
        "plugin" => {
            let name = s(req, "name").unwrap_or("");
            match need("do")? {
                "list" => Ok(serde_json::to_value(crate::plugins::views(app))?),
                "restart" => {
                    crate::plugins::restart(app, name).await?;
                    Ok(json!({}))
                }
                "remove" => {
                    crate::plugins::remove(app, name)?;
                    Ok(json!({}))
                }
                // For `awak mcp-control`: test a plugin as the UI uses it.
                "install" => {
                    let (data, folder, link) = (app.data.clone(), std::path::PathBuf::from(need("folder")?), req["link"].as_bool().unwrap_or(false));
                    let (name, dest) = tokio::task::spawn_blocking(move || crate::plugins::install(&data, &folder, link)).await??;
                    crate::plugins::start(app, &dest).await?;
                    let view = crate::plugins::views(app).into_iter().find(|v| v.name == name);
                    Ok(json!({"name": name, "dir": dest, "plugin": view}))
                }
                // From git (plugin_git.rs): the plugin folders in a repo, install, update, change the ref.
                "find" => {
                    let (data, url, r) = (app.data.clone(), need("url")?.to_string(), s(req, "ref").unwrap_or("").to_string());
                    Ok(serde_json::to_value(tokio::task::spawn_blocking(move || crate::plugin_git::find(&data, &url, &r)).await??)?)
                }
                "install_git" => {
                    let paths: Vec<String> = serde_json::from_value(req.get("paths").cloned().unwrap_or(json!([])))?;
                    let names = crate::plugin_git::install_and_start(app, need("url")?.to_string(), s(req, "ref").unwrap_or("").to_string(), paths, req["auto_update"].as_bool().unwrap_or(true)).await?;
                    Ok(json!({"names": names}))
                }
                "update" => {
                    let names: Vec<String> = if req["all"] == true {
                        crate::plugin_git::sources(&app.data).into_iter().map(|(n, _)| n).collect()
                    } else {
                        let n = need("name")?.to_string();
                        if crate::plugin_git::load(&crate::plugins::dir(&app.data).join(&n)).is_none() {
                            anyhow::bail!("{n} was not installed from git");
                        }
                        vec![n]
                    };
                    Ok(serde_json::to_value(crate::plugin_git::update(app, names, req["force"] == true).await)?)
                }
                "source" => {
                    let o = crate::plugin_git::change(app, need("name")?, s(req, "ref").map(str::to_string), req["auto_update"].as_bool()).await?;
                    Ok(serde_json::to_value(o)?)
                }
                "logs" => Ok(json!(crate::plugins::logs(app, name, req["n"].as_u64().unwrap_or(50) as usize))),
                "page" => crate::plugins::page(app, name, s(req, "page").unwrap_or("main")).await,
                "action" => {
                    let call = json!({"source": s(req, "source").unwrap_or("page"), "action": need("action")?,
                                      "item": req["item"], "values": req.get("values").cloned().unwrap_or(json!({}))});
                    crate::plugins::action(app, name, call).await
                }
                "settings" => {
                    let values = serde_json::from_value(req["values"].clone())?;
                    crate::plugins::save_settings(app, name, values)?;
                    Ok(serde_json::to_value(crate::plugins::views(app).into_iter().find(|v| v.name == name))?)
                }
                "event" => {
                    let mut ev = req.get("event").cloned().unwrap_or(json!({}));
                    let kind = need("kind")?;
                    ev["type"] = json!(kind);
                    Ok(json!({"sent_to": crate::plugins::send_event(app, kind, ev)}))
                }
                d => anyhow::bail!("unknown plugin action {d}"),
            }
        }
        // `awak update --channel`.
        "update_channel" => {
            let mut st = app.settings();
            st.update_channel = if need("channel")? == "beta" { "beta" } else { "stable" }.into();
            app.save_settings(st);
            Ok(json!({}))
        }
        // Things only the open window can do (gui/control.rs).
        "ui" => app.ui(req["call"].clone()).await,
        "plugin_call" => Ok(crate::plugins::call_tool(app, need("tool")?, req["arguments"].clone(), s(req, "workspace")).await),
        "crew" => {
            let crews = app.crews.lock().unwrap().clone();
            Ok(Value::Array(crews.iter().map(|c| crate::crew::summary(app, c)).collect()))
        }
        "job_add" => {
            let crew = crew_of(app, req)?;
            let budget = crate::budget::parse(s(req, "budget").unwrap_or(""), crate::budget::rate(app)).map_err(|e| anyhow::anyhow!(e))?;
            let mut j = crate::crew::add_job_with(app, &crew.id, need("title")?, s(req, "prompt").unwrap_or(""), crate::crew::JobExtra { account: s(req, "account").map(str::to_string), jira: s(req, "jira").map(str::to_string), budget, worktree: req["worktree"].as_bool(), effort: s(req, "effort").map(str::to_string), ..Default::default() })?;
            if req["pin"] == true {
                crate::crew::set_pinned(app, &j.id, true)?;
                j.pinned = true;
            }
            Ok(serde_json::to_value(j)?)
        }
        // A job pinned to the sidebar (or not): by its id, or its title.
        "job_pin" => {
            let j = crate::crew::find_job(app, need("job")?).ok_or_else(|| anyhow::anyhow!("no job with that id or title (`awak job list` shows them)"))?;
            crate::crew::set_pinned(app, &j.id, req["pinned"] != false)?;
            Ok(json!({"id": j.id, "title": j.title}))
        }
        "job_adopt" => {
            let crew = crew_of(app, req)?;
            let j = crate::crew::adopt(app, need("chat")?, &crew.id, s(req, "title"))?;
            Ok(serde_json::to_value(j)?)
        }
        "usage" => {
            let mut r = crate::savings::report(app);
            r["budgets"] = crate::budget::report(app);
            r["forecasts"] = crate::budget::forecasts(app);
            r["outlook"] = json!(crate::budget::lines(app));
            Ok(r)
        }
        "usage_why" => Ok(crate::why::report(app, req["days"].as_u64().unwrap_or(7) as u32, s(req, "chat"))),
        "posts" => {
            let since = chrono::Utc::now() - chrono::Duration::hours(req["hours"].as_i64().unwrap_or(24));
            let kind = s(req, "app").unwrap_or("");
            Ok(json!(crate::posts::load(app).into_iter().filter(|p| p.at >= since && (kind.is_empty() || p.app == kind)).collect::<Vec<_>>()))
        }
        "job_list" => match crew_of(app, req) {
            Ok(crew) => {
                let (c, jobs) = (crate::crew::summary(app, &crew), crate::crew::jobs_of(app, &crew.id));
                Ok(json!({"crew": c, "jobs": jobs, "boards": [{"crew": c, "jobs": jobs}]}))
            }
            // No crew named, and not asked by one: every board.
            Err(_) if s(req, "crew").is_none() => {
                let crews = app.crews.lock().unwrap().clone();
                Ok(json!({"boards": crews.iter().filter(|c| c.active()).map(|c| json!({"crew": crate::crew::summary(app, c), "jobs": crate::crew::jobs_of(app, &c.id)})).collect::<Vec<_>>()}))
            }
            Err(e) => Err(e),
        },
        "reply" => match need("do")? {
            "draft" => {
                let had = |link: &str| crate::replies::load(app).into_iter().any(|r| r.link == link.trim());
                let link = need("link")?.to_string();
                let before = had(&link);
                let mut d: crate::replies::Draft = serde_json::from_value(req.clone())?;
                // `from` is who wrote the message; `by`, the chat asking.
                d.by = s(req, "by").and_then(|k| crate::replies::drafter(app, k));
                let (mut r, mut send) = crate::replies::draft(app, d)?;
                // Jobs made without asking (Replies: Make jobs for): made now,
                // and the acknowledgement posted by the asking chat.
                let crew = app.settings().auto_job_crew;
                let mut job_for = None;
                if !before && r.job.is_some() && !crate::replies::ask_first(app, &r.app, &r.link) && !crew.trim().is_empty() && crate::crew::resolve(app, crew.trim()).is_some_and(|c| c.active()) {
                    r = crate::replies::make_job_only(app, &r.id, crew.trim(), None, None)?;
                    send = true;
                    job_for = Some(crew.trim().to_string());
                }
                Ok(json!({"reply": r, "send": send, "had": before, "job_for": job_for}))
            }
            "sent" => Ok(serde_json::to_value(crate::replies::sent_at(app, need("id")?, s(req, "error").map(str::to_string), s(req, "link").map(str::to_string), s(req, "by"))?)?),
            "hold" => Ok(serde_json::to_value(crate::replies::hold(app, need("id")?)?)?),
            "list" => {
                let mut list = crate::replies::load(app);
                list.reverse();
                Ok(json!(list.iter().map(crate::replies::summary).collect::<Vec<_>>()))
            }
            d => Err(anyhow!("reply: unknown {d}")),
        },
        "review" => {
            let url = || need("url");
            match need("do")? {
                "start" => Ok(serde_json::to_value(crate::review::start(app, url()?, s(req, "workspace").and_then(|k| app.resolve(k)).map(|w| w.id)).await?)?),
                "result" => Ok(serde_json::to_value(
                    crate::review::result(app, url()?, need("verdict")?, req["findings"].as_u64().unwrap_or(0) as u32, s(req, "summary").unwrap_or(""), s(req, "until")).await?,
                )?),
                "list" => Ok(serde_json::to_value(crate::review::load(app))?),
                "open" => Ok(serde_json::to_value(crate::review::open(app, url()?, s(req, "reply_to").map(str::to_string)).await?)?),
                "dismiss" => Ok(json!(crate::review::dismiss(app, url()?)?)),
                "request" => Ok(json!(crate::review::request(app, url()?, s(req, "reply_to").map(str::to_string), req["again"] == true).await?.map(|w| w.name))),
                "report" => Ok(json!(crate::review::report(app))),
                "work" => Ok(json!(crate::review::work_report(app))),
                "hold" => Ok(json!(crate::review::hold(app, url()?, s(req, "reason").unwrap_or(""))?)),
                "unhold" => Ok(json!(crate::review::unhold(app, url()?)?)),
                "stop" => Ok(json!(crate::review::stop(app, url()?)?)),
                "pause" => Ok(json!(crate::review::pause(app, url()?)?)),
                "resume" => Ok(json!(crate::review::resume(app, url()?).await?)),
                "local" => Ok(json!(crate::review_run::local(app, url()?).await?)),
                "jenkins" => Ok(json!(crate::review_run::retry(app, url()?)?)),
                "logged" => {
                    let ids: Vec<String> = req["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    Ok(json!(crate::review::logged(app, need("ticket")?, &ids)?))
                }
                d => Err(anyhow!("review: unknown {d}")),
            }
        }
        "backup" => {
            let (app2, to) = (app.clone(), s(req, "to").map(str::to_string));
            let f = tokio::task::spawn_blocking(move || crate::backup::make(&app2, &crate::backup::folder(&app2, to.as_deref()))).await??;
            Ok(json!(f.display().to_string()))
        }
        "browser_open" | "browser_run" | "browser_type" | "browser_click" | "browser_reset" | "browser_attach" | "browser_post" | "browser_screenshot" => {
            // Teams: one chat at a time in its tab (ext::Lock).
            let op = s(req, "op").unwrap_or("");
            let teams = match op {
                "browser_open" => crate::browser::is_teams(s(req, "url").unwrap_or("")),
                "browser_post" => true,
                "browser_screenshot" => false,
                "browser_run" => false,
                _ => crate::browser::in_teams(),
            };
            if teams {
                let owner = s(req, "workspace").and_then(|k| app.resolve(k)).map(|w| w.id).unwrap_or_else(|| "agent".into());
                if let Err(holder) = crate::ext::take(&owner).await {
                    let who = app.get(&holder).map(|w| w.name).unwrap_or(holder);
                    bail!("Teams is busy: {who} is using its tab. Try again in a minute; do not send anything meanwhile");
                }
            }
            match op {
                "browser_open" => Ok(json!(crate::browser::open(app, need("url")?, req["wait"].as_u64().unwrap_or(15)).await?)),
                "browser_run" => Ok(json!(crate::browser::run(app, need("js")?, req["wait"].as_u64().unwrap_or(5)).await?)),
                "browser_type" => Ok(json!(crate::browser::type_text(app, need("text")?, req["send"] == true).await?)),
                "browser_click" => Ok(json!(crate::browser::click(need("target")?).await?)),
                "browser_reset" => Ok(json!(crate::browser::reset_teams(app).await?)),
                "browser_post" => Ok(json!(crate::browser::post(app, need("url")?, need("text")?, s(req, "path")).await?)),
                "browser_screenshot" => Ok(json!(crate::browser::screenshot(app).await?)),
                _ => Ok(json!(crate::browser::attach(need("path")?).await?)),
            }
        }
        "publish" => {
            let account = s(req, "workspace").and_then(|k| app.resolve(k)).and_then(|w| w.account);
            let url = crate::publish::publish(app, std::path::Path::new(need("file")?), s(req, "title"), account.as_deref()).await?;
            app.notify_urgent(s(req, "workspace").and_then(|k| app.resolve(k)).map(|w| w.id).as_deref(), "Approve the Artifact on claude.ai".into(), url.clone());
            Ok(json!(url))
        }
        "watch" if s(req, "pr").is_some() && req["stop"] != true => Ok(json!(crate::ops::watch_pr(
            app,
            need("workspace")?,
            need("pr")?,
            req["every"].as_u64().unwrap_or(5) as u32,
            s(req, "what").unwrap_or("")
        )?)),
        "skill" => Ok(json!(crate::skills::propose(app, need("workspace")?, need("text")?)?)),
        "playbook" => crate::playbooks::ipc(app, req).await,
        "goal" => Ok(json!(crate::ops::goal(app, need("workspace")?, serde_json::from_value(req.clone())?)?)),
        "watch" if s(req, "cmd").is_some() && req["stop"] != true => Ok(json!(crate::ops::watch_cmd(
            app,
            need("workspace")?,
            need("cmd")?,
            s(req, "until").unwrap_or(""),
            req["every"].as_u64().unwrap_or(2) as u32,
            s(req, "what").unwrap_or("")
        )?)),
        "watch" if s(req, "page").is_some() && req["stop"] != true => Ok(json!(crate::ops::watch_page(
            app,
            need("workspace")?,
            need("page")?,
            req["every"].as_u64().unwrap_or(5) as u32,
            s(req, "what").unwrap_or("")
        )?)),
        "watch" => Ok(json!(crate::ops::watch(
            app,
            need("workspace")?,
            req["every"].as_u64().unwrap_or(10) as u32,
            s(req, "what").unwrap_or(""),
            req["stop"] == true
        )?)),
        "wait" => {
            // The agent ends its turn waiting for something that will message it.
            let w = app.resolve(need("workspace")?).ok_or_else(|| anyhow!("no such workspace"))?;
            // `awak wait --done`: not waiting any more (shown when its turn ends).
            if req["done"] == true {
                app.update(&w.id, |x| x.waiting_for = None);
                return Ok(Value::Null);
            }
            let what = s(req, "what").unwrap_or("").trim().to_string();
            app.update(&w.id, |x| x.waiting_for = Some(if what.is_empty() { "a message".into() } else { what }));
            Ok(Value::Null)
        }
        "notify" => {
            let w = s(req, "workspace").and_then(|k| app.resolve(k));
            let title = s(req, "title")
                .map(str::to_string)
                .or_else(|| w.as_ref().map(|w| w.name.clone()))
                .unwrap_or_else(|| "awak".into());
            app.notify(w.as_ref().map(|w| w.id.as_str()), title, need("text")?.to_string());
            Ok(Value::Null)
        }
        "interrupt" => {
            let w = app.resolve(need("target")?).ok_or_else(|| anyhow!("no such workspace"))?;
            ops::interrupt(app, &w.id);
            Ok(Value::Null)
        }
        "rag_search" => {
            let hits = ops::rag_search(
                app,
                s(req, "workspace"),
                need("query")?,
                req["k"].as_u64().unwrap_or(8) as usize,
                s(req, "scope").unwrap_or("all"),
            )
            .await?;
            let text = crate::rag::format(&hits);
            if let Some(w) = s(req, "workspace") {
                crate::savings::search(app, w, &hits, &text);
            }
            Ok(json!({"text": text, "hits": hits}))
        }
        // The project map's tools (find_symbol, outline, who_uses, project_map).
        "map" => {
            let tool = need("tool")?.to_string();
            let cwd = s(req, "workspace").and_then(|k| app.resolve(k)).map(|w| w.cwd).or_else(|| s(req, "cwd").map(str::to_string)).unwrap_or_default();
            let (data, args) = (app.data.clone(), req["arguments"].clone());
            let text = tokio::task::spawn_blocking(move || crate::map::call(&data, &cwd, &tool, &args)).await??;
            Ok(json!({"text": text}))
        }
        "hook" => {
            let (ws, event) = (need("workspace")?, need("event")?);
            ops::hook(app, ws, event, &req["payload"])?;
            let context = match (event, app.get(ws), req["payload"]["prompt"].as_str()) {
                ("prompt", Some(w), Some(p)) => crate::status::for_inbox(app, &w, p),
                _ => None,
            };
            Ok(json!({"context": context}))
        }
        other => bail!("unknown op {other}"),
    }
}

/// The crew member a request is about: `crew` (name or id), or the crew
/// member whose desk or worker sent it.
fn crew_of(app: &Shared, req: &Value) -> anyhow::Result<crate::crew::Crew> {
    if let Some(k) = s(req, "crew").filter(|k| !k.is_empty()) {
        return crate::crew::resolve(app, k).ok_or_else(|| anyhow!("no crew member named {k}"));
    }
    s(req, "from")
        .and_then(|w| crate::crew::of_workspace(app, w))
        .ok_or_else(|| anyhow!("say which crew member with --crew <name>"))
}

/// Sends one request to the running app.
pub async fn call(path: &Path, req: Value) -> anyhow::Result<Value> {
    let stream = UnixStream::connect(path)
        .await
        .map_err(|e| anyhow!("cannot reach awak at {} ({e}). Is the app running?", path.display()))?;
    let (r, mut w) = stream.into_split();
    w.write_all(format!("{req}\n").as_bytes()).await?;
    let mut line = String::new();
    BufReader::new(r).read_line(&mut line).await?;
    let v: Value = serde_json::from_str(&line)?;
    if v["ok"] == true {
        Ok(v["data"].clone())
    } else {
        bail!("{}", v["error"].as_str().unwrap_or("error"))
    }
}

/// Exercises the control socket against a real `claude` (costs a few cents
/// with haiku): `cargo test --profile deploy -- --ignored ipc_roundtrip`.
#[cfg(test)]
mod tests {
    /// A second awak on the same data folder is refused, even when the
    /// first one does not answer on its socket (frozen).
    #[tokio::test]
    async fn one_awak_per_data_folder() {
        let dir = crate::test_dir().join(format!("awak-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("awak.sock");
        let first = bind(&sock).await.unwrap();
        // Frozen: its socket gone or unanswered; the lock still holds.
        drop(first);
        let _ = std::fs::remove_file(&sock);
        let e = bind(&sock).await.unwrap_err().to_string();
        assert!(e.contains("already running"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn ipc_roundtrip() {
        let dir = crate::test_dir().join("awak-ipc-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let path = std::env::var("PATH").unwrap();
        let claude = std::env::var("AWAK_CLAUDE").unwrap_or_else(|_| {
            format!("{}/.local/bin/claude", std::env::var("HOME").unwrap())
        });
        let app = std::sync::Arc::new(crate::app::App::load(dir.clone(), claude, path).unwrap());
        let listener = bind(&app.socket).await.unwrap();
        tokio::spawn(serve(app.clone(), listener));
        let sock = app.socket.clone();

        // A second copy must refuse to start.
        assert!(bind(&sock).await.is_err());

        let w = call(&sock, json!({"op": "new", "cwd": dir.join("work").display().to_string(),
                                   "name": "probe", "model": "haiku"}))
        .await
        .unwrap();
        assert_eq!(w["name"], "probe");
        let r = call(&sock, json!({"op": "send", "target": "probe", "text": "Reply with just the word pong",
                                   "wait": true, "timeout": 120}))
        .await
        .unwrap();
        let reply = r["reply"].as_str().unwrap().to_lowercase();
        assert!(reply.contains("pong"), "reply was {reply}");
        let list = call(&sock, json!({"op": "list"})).await.unwrap();
        assert_eq!(list[0]["status"], "idle");
        // Logged in with a Claude plan, Claude reports how much of it is used.
        assert!(app.usage.lock().unwrap().is_some(), "no plan usage reported");
        let read = call(&sock, json!({"op": "read", "target": "probe"})).await.unwrap();
        assert!(read["replies"][0].as_str().unwrap().to_lowercase().contains("pong"));
        // One-time prompt: reply comes back, Claude's process is gone, and the
        // workspace is listed as a quick prompt.
        let r = call(&sock, json!({"op": "ask", "cwd": dir.join("work").display().to_string(),
                                   "model": "haiku", "prompt": "Reply with just the word ping", "timeout": 120}))
        .await
        .unwrap();
        assert!(r["reply"].as_str().unwrap().to_lowercase().contains("ping"), "ask reply was {}", r["reply"]);
        let q = app.resolve(r["workspace"].as_str().unwrap()).unwrap();
        assert!(q.oneshot);
        assert!(!app.procs.lock().unwrap().contains_key(&q.id), "quick prompt process still registered");
        for _ in 0..50 {
            if app.get(&q.id).unwrap().status == crate::app::Status::Stopped {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(app.get(&q.id).unwrap().status, crate::app::Status::Stopped, "claude did not exit");
        let err = call(&sock, json!({"op": "send", "target": "nobody", "text": "x"})).await;
        assert!(err.is_err());
        crate::ops::stop(&app, w["id"].as_str().unwrap());
    }
}
