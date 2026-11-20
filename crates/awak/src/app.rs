//! Shared state: workspaces, live processes, the event bus and persistence.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::chat::ChatProc;
use crate::sched::Schedule;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Claude in stream-json mode, rendered as a chat.
    #[default]
    Chat,
    /// Claude's own TUI in a tmux session, rendered with xterm.js.
    Terminal,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// No process running.
    Stopped,
    /// Process running, waiting for a prompt.
    Idle,
    /// Claude is working on a turn.
    Working,
    /// Claude needs the human (permission prompt, question).
    Waiting,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub kind: Kind,
    #[serde(default)]
    pub model: Option<String>,
    pub permission_mode: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub unread: u32,
    /// Last reply, shortened, shown in the sidebar.
    #[serde(default)]
    pub preview: String,
    /// What Claude is doing right now ("Writing hello.txt").
    #[serde(default)]
    pub activity: String,
    /// Open permission requests (chat workspaces).
    #[serde(default)]
    pub pending: Vec<Value>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub cost_usd: f64,
    /// A one-time prompt: Claude exits after replying, and the sidebar lists
    /// it under "Quick prompts" instead of with the workspaces.
    #[serde(default)]
    pub oneshot: bool,
    /// Extra system prompt (crew members and their workers).
    #[serde(default)]
    pub persona: String,
    /// Crew member this workspace belongs to (their desk or a job worker).
    #[serde(default)]
    pub crew: Option<String>,
    /// The job this worker runs.
    #[serde(default)]
    pub job: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// How much of the Claude plan's limits is used, as Claude reports it after
/// each turn. Only subscription logins (Pro/Max) report this.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// Share of the 5-hour window used, 0.0 to 1.0, and when it resets
    /// (Unix seconds).
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

/// Defaults for new workspaces and quick prompts (Settings page).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Folder the "New workspace" form starts in; empty: the last one used.
    pub folder: String,
    /// Model; empty: Claude Code's default.
    pub model: String,
    pub permission_mode: String,
    pub kind: Kind,
    pub quick_folder: String,
    pub quick_model: String,
    pub quick_permission_mode: String,
    /// Jobs each crew member runs at once.
    pub crew_max_subagents: u8,
    /// Minutes between reminders about jobs waiting for review (0: never).
    pub crew_reminder_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            folder: String::new(),
            model: String::new(),
            permission_mode: "default".into(),
            kind: Kind::Chat,
            quick_folder: String::new(),
            quick_model: String::new(),
            quick_permission_mode: "default".into(),
            crew_max_subagents: 3,
            crew_reminder_minutes: 30,
        }
    }
}

/// Credentials that would make Claude bill an API account instead of the
/// user's Claude plan. awak removes them unless AWAK_USE_API_KEY=1.
pub const API_KEY_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

pub fn use_api_key() -> bool {
    std::env::var("AWAK_USE_API_KEY").is_ok_and(|v| v == "1" || v == "true")
}

/// Messages pushed to every browser over /ws (and used internally).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Out {
    /// A workspace changed.
    Ws { ws: Workspace },
    Del { id: String },
    /// A stored transcript event.
    Ev { id: String, ev: Value },
    /// Streaming text, not stored.
    Delta { id: String, text: String },
    Notify { id: Option<String>, title: String, body: String },
    Scheds { list: Vec<Schedule> },
    /// Plan usage reported by Claude (subscription logins only).
    Usage { usage: Usage },
    /// Crew members and their jobs changed.
    Crews { crews: Vec<crate::crew::Crew>, jobs: Vec<crate::crew::Job> },
    /// A turn finished; `text` is the final reply.
    Done { id: String, text: String },
}

pub struct App {
    pub data: PathBuf,
    pub socket: PathBuf,
    pub bin: PathBuf,
    pub claude: String,
    /// PATH for Claude processes: the login shell's PATH, so a GUI started
    /// from Finder or a desktop launcher finds the same tools as a terminal.
    pub path: String,
    pub tx: broadcast::Sender<Out>,
    pub workspaces: Mutex<Vec<Workspace>>,
    pub procs: Mutex<HashMap<String, ChatProc>>,
    pub schedules: Mutex<Vec<Schedule>>,
    pub usage: Mutex<Option<Usage>>,
    pub settings: Mutex<Settings>,
    pub crews: Mutex<Vec<crate::crew::Crew>>,
    pub jobs: Mutex<Vec<crate::crew::Job>>,
    /// Last event sequence number (microseconds, kept increasing), so a view
    /// that loaded the log from disk can skip events it already has.
    seq: Mutex<u64>,
}

pub type Shared = Arc<App>;

impl App {
    pub fn load(data: PathBuf, claude: String, path: String) -> anyhow::Result<Self> {
        std::fs::create_dir_all(data.join("logs"))?;
        let mut workspaces: Vec<Workspace> = read_json(&data.join("workspaces.json")).unwrap_or_default();
        for w in &mut workspaces {
            // Chat processes died with the old server; tmux sessions may live on.
            if w.kind == Kind::Chat || !crate::term::alive(&w.id) {
                w.status = Status::Stopped;
            }
            w.pending.clear();
            w.activity.clear();
        }
        let schedules: Vec<Schedule> = read_json(&data.join("schedules.json")).unwrap_or_default();
        let settings: Settings = read_json(&data.join("settings.json")).unwrap_or_default();
        let crews: Vec<crate::crew::Crew> = read_json(&data.join("crews.json")).unwrap_or_default();
        let jobs: Vec<crate::crew::Job> = read_json(&data.join("jobs.json")).unwrap_or_default();
        let (tx, _) = broadcast::channel(1024);
        Ok(App {
            socket: crate::ipc::socket_path(&data),
            data,
            bin: std::env::current_exe()?,
            claude,
            path,
            tx,
            workspaces: Mutex::new(workspaces),
            procs: Mutex::new(HashMap::new()),
            schedules: Mutex::new(schedules),
            usage: Mutex::new(None),
            settings: Mutex::new(settings),
            crews: Mutex::new(crews),
            jobs: Mutex::new(jobs),
            seq: Mutex::new(0),
        })
    }

    pub fn emit(&self, out: Out) {
        let _ = self.tx.send(out);
    }

    pub fn get(&self, id: &str) -> Option<Workspace> {
        self.workspaces.lock().unwrap().iter().find(|w| w.id == id).cloned()
    }

    /// Finds a workspace by id, id prefix or (case-insensitive) name.
    pub fn resolve(&self, key: &str) -> Option<Workspace> {
        let list = self.workspaces.lock().unwrap();
        list.iter()
            .find(|w| w.id == key)
            .or_else(|| list.iter().find(|w| w.name.eq_ignore_ascii_case(key)))
            .or_else(|| {
                let m: Vec<_> = list.iter().filter(|w| w.id.starts_with(key)).collect();
                if m.len() == 1 { Some(m[0]) } else { None }
            })
            .cloned()
    }

    pub fn list(&self) -> Vec<Workspace> {
        self.workspaces.lock().unwrap().clone()
    }

    pub fn insert(&self, w: Workspace) {
        self.workspaces.lock().unwrap().push(w.clone());
        self.save();
        self.emit(Out::Ws { ws: w });
    }

    pub fn remove(&self, id: &str) {
        self.workspaces.lock().unwrap().retain(|w| w.id != id);
        self.save();
        let _ = std::fs::remove_file(self.log_path(id));
        self.emit(Out::Del { id: id.to_string() });
    }

    /// Applies `f` to a workspace, saves and broadcasts it.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Workspace)) -> Option<Workspace> {
        let w = {
            let mut list = self.workspaces.lock().unwrap();
            let w = list.iter_mut().find(|w| w.id == id)?;
            f(w);
            w.updated_at = Utc::now();
            w.clone()
        };
        self.save();
        self.emit(Out::Ws { ws: w.clone() });
        Some(w)
    }

    fn save(&self) {
        let list = self.workspaces.lock().unwrap().clone();
        write_json(&self.data.join("workspaces.json"), &list);
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn save_settings(&self, s: Settings) {
        write_json(&self.data.join("settings.json"), &s);
        *self.settings.lock().unwrap() = s;
    }

    pub fn save_crew(&self) {
        let crews = self.crews.lock().unwrap().clone();
        let jobs = self.jobs.lock().unwrap().clone();
        write_json(&self.data.join("crews.json"), &crews);
        write_json(&self.data.join("jobs.json"), &jobs);
    }

    pub fn save_schedules(&self) {
        let list = self.schedules.lock().unwrap().clone();
        write_json(&self.data.join("schedules.json"), &list);
        self.emit(Out::Scheds { list });
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.data.join("logs").join(format!("{id}.jsonl"))
    }

    /// Appends an event to the workspace transcript and broadcasts it.
    pub fn record(&self, id: &str, mut ev: Value) {
        let seq = {
            let mut last = self.seq.lock().unwrap();
            *last = (Utc::now().timestamp_micros().max(0) as u64).max(*last + 1);
            *last
        };
        if let Some(o) = ev.as_object_mut() {
            o.insert("ts".into(), json!(Utc::now().to_rfc3339()));
            o.insert("seq".into(), json!(seq));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path(id)) {
            let _ = writeln!(f, "{ev}");
        }
        self.emit(Out::Ev { id: id.to_string(), ev });
    }

    /// The last `limit` transcript events.
    pub fn events(&self, id: &str, limit: usize) -> Vec<Value> {
        let text = std::fs::read_to_string(self.log_path(id)).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Asks the GUI to show a notification. The GUI skips it when the user
    /// is already looking at that workspace.
    pub fn notify(&self, id: Option<&str>, title: String, body: String) {
        self.emit(Out::Notify { id: id.map(str::to_string), title, body });
    }

    /// Environment for Claude processes, so they can run `awak` to talk to
    /// other workspaces.
    pub fn child_env(&self, w: &Workspace) -> Vec<(String, String)> {
        let dir = self.bin.parent().map(Path::to_path_buf).unwrap_or_default();
        vec![
            ("AWAK_SOCKET".into(), self.socket.display().to_string()),
            ("AWAK_WORKSPACE".into(), w.id.clone()),
            ("AWAK_WORKSPACE_NAME".into(), w.name.clone()),
            ("PATH".into(), format!("{}:{}", dir.display(), self.path)),
        ]
    }

    pub fn system_prompt(&self, w: &Workspace) -> String {
        let crew = if w.persona.is_empty() { String::new() } else { format!("{}\n\n", w.persona) };
        crew + &format!(
            "You are running inside awak, a workspace manager for Claude Code agents. \
This workspace is named \"{name}\" (id {id}). Other agents run in other workspaces. \
The `awak` command lets you coordinate with them:\n\
- `awak list` shows all workspaces with status and last reply.\n\
- `awak send <name> \"message\"` sends a message to another agent (it arrives as a user turn). \
Add `--wait` to block until that agent finishes its turn and print its reply.\n\
- `awak read <name>` prints another agent's latest reply.\n\
- `awak new --name <name> --cwd <dir> \"prompt\"` starts a new agent.\n\
- `awak notify \"text\"` sends a notification to the human.\n\
Messages from other agents start with [from <name>]. Only use these commands when the task calls for coordination.",
            name = w.name,
            id = w.id
        )
    }
}

pub fn shorten(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}

fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn write_json<T: Serialize>(p: &Path, v: &T) {
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

pub fn git_branch(cwd: &str) -> Option<String> {
    let out = std::process::Command::new("git").args(["-C", cwd, "branch", "--show-current"]).output().ok()?;
    let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !b.is_empty()).then_some(b)
}
