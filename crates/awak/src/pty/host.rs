//! The terminal host's server (`awak pty-host`): one PTY and screen per
//! session, any number of viewers each, a Unix socket for awak. It ends
//! once it has no sessions left. A new host can take the sessions of a
//! running one over (`--takeover`): their PTYs pass to it over the socket.

use std::collections::HashMap;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde_json::{Value, json};

use super::screen::Screen;
use super::{DATA, EXIT, JSON, SIZE};

/// The answer while the host is ending (the caller starts a new one).
pub const CLOSING: &str = "the terminal host is closing";

/// How long a host with no sessions waits before it ends: at its start
/// (for the first one), and after the last one ended.
const FIRST_GRACE: Duration = Duration::from_secs(10);
const EMPTY_GRACE: Duration = Duration::from_secs(2);

/// Ended sessions' exit statuses kept for `alive`: this many, this long.
const EXITED_KEEP: usize = 256;
const EXITED_FOR: Duration = Duration::from_secs(3600);

/// How long a host handing its sessions over waits for the new one's "k",
/// and how long the new one waits for the old one's ack of it ("A").
const HANDOVER_WAIT: Duration = Duration::from_secs(5);
const ACK_WAIT: Duration = Duration::from_secs(10);

/// A takeover's timings, changed only by tests: the new host's wait before
/// its "k"; the old host's wait for it, and how long it keeps the
/// connection open after giving up (so a late "k" still gets through).
#[derive(Default, Clone, Copy)]
pub struct Timings {
    pub k_delay: Duration,
    pub old_wait: Option<Duration>,
    pub old_linger: Duration,
}

/// Scrollback a new viewer gets with the screen, and a new host.
const VIEWER_HISTORY: usize = 1000;
const HANDOVER_HISTORY: usize = 5000;

type Frame = (u8, Vec<u8>);

struct Inner {
    screen: Screen,
    viewers: Vec<(u64, SyncSender<Frame>)>,
    size: (u16, u16),
}

struct Session {
    id: String,
    pid: u32,
    /// The PTY's master side.
    fd: OwnedFd,
    /// portable-pty's master, kept open for a session this host started.
    _pty: Mutex<Option<Box<dyn portable_pty::MasterPty + Send>>>,
    /// Started by another host: no child to wait for, only its pid to watch.
    adopted: bool,
    /// Bytes to type into it, in order (its writer thread); taken at its
    /// end, which ends that thread.
    input: Mutex<Option<Sender<Vec<u8>>>>,
    inner: Mutex<Inner>,
    /// It ended: nothing more of it is shown or typed.
    stop: AtomicBool,
    /// Its process was waited for: its reader stops (see read).
    reaped: AtomicBool,
    /// Its reader pauses (a handover in progress).
    pause: AtomicBool,
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The host's count of sessions in memory (down when this one is freed).
    live: Arc<AtomicU64>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Session {
    /// What the program wrote: onto the screen and out to every viewer.
    fn output(&self, b: &[u8]) {
        let replies = {
            let mut i = self.inner.lock().unwrap();
            let r = i.screen.feed(b);
            // A viewer too slow to keep up is dropped (it attaches again).
            i.viewers.retain(|(_, tx)| !matches!(tx.try_send((DATA, b.to_vec())), Err(TrySendError::Full(_) | TrySendError::Disconnected(_))));
            r
        };
        if !replies.is_empty() {
            self.send(replies);
        }
    }

    /// Types bytes in (false: it ended).
    fn send(&self, b: Vec<u8>) -> bool {
        self.input.lock().unwrap().as_ref().is_some_and(|tx| tx.send(b).is_ok())
    }

    /// Its writer and its viewers let go: nothing keeps it in memory.
    fn close(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.input.lock().unwrap().take();
    }

    fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(10, 1000), rows.clamp(3, 500));
        let mut i = self.inner.lock().unwrap();
        if i.size == (cols, rows) {
            return;
        }
        i.size = (cols, rows);
        i.screen.resize(cols, rows);
        let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        unsafe { libc::ioctl(self.fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }
}

pub struct Host {
    dir: PathBuf,
    /// This host's id, so `restart` knows the new one from the old.
    uid: String,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    exited: Mutex<HashMap<String, (Option<i32>, Instant)>>,
    closing: AtomicBool,
    /// Handing its sessions over: no new ones meanwhile.
    handing: AtomicBool,
    /// Sessions in memory, ended or not (tests look for leaks with it).
    live: Arc<AtomicU64>,
    handed_over: AtomicBool,
    /// The new host has the sessions (this one may end).
    handover_done: AtomicBool,
    viewer_ids: AtomicU64,
    empty_since: Mutex<Option<Instant>>,
    started: Instant,
}

/// Runs a host on `dir` until it has no sessions left (or hands them over).
/// Returns at once if another host runs there. `takeover`: the running
/// host's sessions move to this one first.
pub fn run(dir: &Path, takeover: bool) -> anyhow::Result<()> {
    run_with(dir, takeover, Timings::default())
}

pub fn run_with(dir: &Path, takeover: bool, t: Timings) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("pty.lock"))?;
    let host = Arc::new(Host {
        dir: dir.to_path_buf(),
        uid: uuid::Uuid::new_v4().to_string(),
        sessions: Default::default(),
        exited: Default::default(),
        closing: AtomicBool::new(false),
        handing: AtomicBool::new(false),
        live: Default::default(),
        handed_over: AtomicBool::new(false),
        handover_done: AtomicBool::new(false),
        viewer_ids: AtomicU64::new(1),
        empty_since: Mutex::new(None),
        started: Instant::now(),
    });
    if takeover {
        // Failed: the old host keeps its sessions and goes on; this one ends.
        host.take_over(t).map_err(|e| anyhow!("takeover: {e:#}"))?;
        // The old host lets go of the lock as it ends, right after.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            bail!("could not lock {}", dir.join("pty.lock").display());
        }
    } else if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        // Another host runs here.
        return Ok(());
    }
    let path = super::socket(dir);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    let ino = std::fs::metadata(&path).map(|m| std::os::unix::fs::MetadataExt::ino(&m)).ok();
    {
        let h = host.clone();
        std::thread::spawn(move || h.watch());
    }
    let me = unsafe { libc::getuid() };
    while !host.closing.load(Ordering::SeqCst) {
        let mut p = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut p, 1, 200) } <= 0 {
            continue;
        }
        let Ok((s, _)) = listener.accept() else { continue };
        // Only this user's own processes (where the system says whose they are).
        if super::peer_uid(&s).is_some_and(|u| u != me) {
            continue;
        }
        let h = host.clone();
        std::thread::spawn(move || h.serve(s));
    }
    drop(listener);
    if host.handed_over.load(Ordering::SeqCst) {
        for _ in 0..60 {
            if host.handover_done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    // A new host may have this path by now: removed only if still ours.
    if !host.handed_over.load(Ordering::SeqCst) && std::fs::metadata(&path).map(|m| std::os::unix::fs::MetadataExt::ino(&m)).ok() == ino {
        let _ = std::fs::remove_file(&path);
    }
    drop(lock);
    Ok(())
}

impl Host {
    /// Ends the host once it has had no sessions for a while, and ends the
    /// sessions taken over from another host when their process does.
    fn watch(self: Arc<Self>) {
        while !self.closing.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(200));
            let gone: Vec<Arc<Session>> = self.sessions.lock().unwrap().values().filter(|s| s.adopted && unsafe { libc::kill(s.pid as i32, 0) } != 0).cloned().collect();
            for s in gone {
                self.end(&s, None);
            }
            let sessions = self.sessions.lock().unwrap();
            let since = *self.empty_since.lock().unwrap();
            let idle = match since {
                _ if !sessions.is_empty() => false,
                Some(t) => t.elapsed() > EMPTY_GRACE,
                None => self.started.elapsed() > FIRST_GRACE,
            };
            if idle {
                self.closing.store(true, Ordering::SeqCst);
            }
        }
    }

    fn get(&self, id: &str) -> anyhow::Result<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned().ok_or_else(|| anyhow!("no such session: {id}"))
    }

    /// A session ended (its process, or killed): out of the list, its
    /// viewers told, its status kept for `alive`.
    fn end(&self, s: &Arc<Session>, status: Option<i32>) {
        {
            let mut all = self.sessions.lock().unwrap();
            if !all.get(&s.id).is_some_and(|x| Arc::ptr_eq(x, s)) {
                return;
            }
            all.remove(&s.id);
            let mut ex = self.exited.lock().unwrap();
            ex.retain(|_, (_, t)| t.elapsed() < EXITED_FOR);
            if ex.len() >= EXITED_KEEP
                && let Some(old) = ex.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone())
            {
                ex.remove(&old);
            }
            ex.insert(s.id.clone(), (status, Instant::now()));
            if all.is_empty() {
                *self.empty_since.lock().unwrap() = Some(Instant::now());
            }
        }
        s.close();
        let viewers = std::mem::take(&mut s.inner.lock().unwrap().viewers);
        for (_, tx) in viewers {
            let _ = tx.try_send((EXIT, status.unwrap_or(0).to_string().into_bytes()));
        }
    }

    /// One connection: requests until it closes, or a terminal after `attach`.
    fn serve(self: Arc<Self>, mut s: UnixStream) {
        loop {
            let Ok((kind, p)) = super::read_frame(&mut s) else { return };
            if kind != JSON {
                return;
            }
            let req: Value = serde_json::from_slice(&p).unwrap_or_default();
            let op = req["op"].as_str().unwrap_or("");
            let reply = match op {
                // Its answer goes out with the screen (attach's own writer).
                "attach" => match s.try_clone().map_err(anyhow::Error::from).and_then(|c| self.attach(&req, c)) {
                    Ok((sess, vid)) => return view(&sess, s, vid),
                    Err(e) => json!({"error": e.to_string()}),
                },
                "handover" => return self.hand_over(&s, &req),
                _ => self.request(op, &req).unwrap_or_else(|e| json!({"error": e.to_string()})),
            };
            if super::write_frame(&mut s, JSON, reply.to_string().as_bytes()).is_err() {
                return;
            }
        }
    }

    fn request(self: &Arc<Self>, op: &str, req: &Value) -> anyhow::Result<Value> {
        let id = req["id"].as_str().unwrap_or("");
        Ok(match op {
            "hello" => json!({"host": self.uid, "pid": std::process::id(), "version": crate::update::CURRENT, "proto": super::PROTO, "live": self.live.load(Ordering::SeqCst)}),
            "spawn" => self.spawn(req)?,
            "write" => {
                let s = self.get(id)?;
                let mode = s.inner.lock().unwrap().screen.mode();
                let mut b = vec![];
                if let Some(t) = req["paste"].as_str() {
                    // As a paste where the program asked for one (Claude's
                    // input box then takes newlines as text).
                    let bracketed = mode.contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
                    if bracketed {
                        b.extend_from_slice(b"\x1b[200~");
                    }
                    b.extend_from_slice(t.replace("\x1b[201~", "").as_bytes());
                    if bracketed {
                        b.extend_from_slice(b"\x1b[201~");
                    }
                }
                if let Some(t) = req["text"].as_str() {
                    b.extend_from_slice(t.as_bytes());
                }
                for k in req["keys"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    b.extend(super::key_bytes(k, mode.contains(alacritty_terminal::term::TermMode::APP_CURSOR)).ok_or_else(|| anyhow!("no such key: {k}"))?);
                }
                if !s.send(b) {
                    bail!("the session is gone");
                }
                json!({"ok": true})
            }
            "resize" => {
                let s = self.get(id)?;
                s.resize(req["cols"].as_u64().unwrap_or(100) as u16, req["rows"].as_u64().unwrap_or(40) as u16);
                json!({"ok": true})
            }
            "capture" => {
                let s = self.get(id)?;
                let mut i = s.inner.lock().unwrap();
                i.screen.tick();
                json!({"text": i.screen.text(req["lines"].as_u64().unwrap_or(0) as usize)})
            }
            "alive" => match self.sessions.lock().unwrap().get(id) {
                Some(s) => json!({"alive": true, "pid": s.pid}),
                None => json!({"alive": false, "status": self.exited.lock().unwrap().get(id).and_then(|e| e.0)}),
            },
            "list" => {
                let all = self.sessions.lock().unwrap();
                let mut v: Vec<Value> = all.values().map(|s| {
                    let (cols, rows) = s.inner.lock().unwrap().size;
                    json!({"id": s.id, "pid": s.pid, "cols": cols, "rows": rows, "viewers": s.inner.lock().unwrap().viewers.len()})
                }).collect();
                v.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
                json!({"sessions": v})
            }
            "kill" => {
                if let Ok(s) = self.get(id) {
                    self.end(&s, None);
                    kill(s.pid);
                }
                json!({"ok": true})
            }
            _ => bail!("unknown request: {op}"),
        })
    }

    /// Starts a session: `cmd` (program and arguments) in `cwd` with `env`
    /// added, on a PTY of `cols`×`rows`.
    fn spawn(self: &Arc<Self>, req: &Value) -> anyhow::Result<Value> {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        let id = req["id"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("no id"))?.to_string();
        let mut all = self.sessions.lock().unwrap();
        if self.closing.load(Ordering::SeqCst) || self.handing.load(Ordering::SeqCst) {
            bail!(CLOSING);
        }
        if all.contains_key(&id) {
            return Ok(json!({"ok": true, "existed": true}));
        }
        let cmd: Vec<&str> = req["cmd"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let (prog, args) = cmd.split_first().ok_or_else(|| anyhow!("no command"))?;
        let cols = req["cols"].as_u64().unwrap_or(200).clamp(10, 1000) as u16;
        let rows = req["rows"].as_u64().unwrap_or(50).clamp(3, 500) as u16;
        let pair = native_pty_system().openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        let mut c = CommandBuilder::new(prog);
        c.args(args);
        let cwd = req["cwd"].as_str().unwrap_or("");
        if Path::new(cwd).is_dir() {
            c.cwd(cwd);
        } else if let Some(h) = std::env::var_os("HOME") {
            c.cwd(h);
        }
        c.env("TERM", "xterm-256color");
        c.env("COLORTERM", "truecolor");
        for kv in req["env"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (kv[0].as_str(), kv[1].as_str()) {
                c.env(k, v);
            }
        }
        let mut child = pair.slave.spawn_command(c)?;
        drop(pair.slave);
        let pid = child.process_id().unwrap_or(0);
        let raw = pair.master.as_raw_fd().ok_or_else(|| anyhow!("no PTY descriptor"))?;
        let fd = dup(raw)?;
        let s = self.add(id.clone(), pid, fd, Some(pair.master), Screen::new(cols, rows), (cols, rows), false);
        all.insert(id.clone(), s.clone());
        self.exited.lock().unwrap().remove(&id);
        drop(all);
        let h = self.clone();
        std::thread::spawn(move || {
            let st = child.wait().ok().map(|st| if st.signal().is_some() { -1 } else { st.exit_code() as i32 });
            h.end(&s, st);
            s.reaped.store(true, Ordering::SeqCst);
        });
        Ok(json!({"ok": true, "pid": pid}))
    }

    /// A session's threads: its writer, its reader.
    #[allow(clippy::too_many_arguments)]
    fn add(self: &Arc<Self>, id: String, pid: u32, fd: OwnedFd, pty: Option<Box<dyn portable_pty::MasterPty + Send>>, screen: Screen, size: (u16, u16), adopted: bool) -> Arc<Session> {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        self.live.fetch_add(1, Ordering::SeqCst);
        let s = Arc::new(Session {
            id,
            pid,
            fd,
            _pty: Mutex::new(pty),
            adopted,
            input: Mutex::new(Some(tx)),
            inner: Mutex::new(Inner { screen, viewers: vec![], size }),
            stop: AtomicBool::new(false),
            reaped: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            reader: Mutex::new(None),
            live: self.live.clone(),
        });
        // The writer holds the session weakly: it ends with its channel
        // (taken at the session's end), or once the session is gone.
        let w = Arc::downgrade(&s);
        std::thread::spawn(move || {
            while let Ok(b) = rx.recv() {
                let Some(s) = w.upgrade() else { return };
                if s.stop.load(Ordering::SeqCst) || write_all(s.fd.as_raw_fd(), &b).is_err() {
                    return;
                }
            }
        });
        self.read(&s);
        s
    }

    /// Starts (or resumes) a session's reader: what its program writes,
    /// until it ends or pauses. A killed session is still read, for nobody,
    /// until its process is gone: on macOS a process cannot finish exiting
    /// while its terminal holds output nobody reads (SIGKILL does not help
    /// then), and anywhere one that writes as it ends would hang.
    fn read(self: &Arc<Self>, s: &Arc<Session>) {
        let (r, h) = (s.clone(), self.clone());
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; 16384];
            let fd = r.fd.as_raw_fd();
            while !r.pause.load(Ordering::SeqCst) {
                let ended = r.stop.load(Ordering::SeqCst);
                if ended && (r.reaped.load(Ordering::SeqCst) || (r.adopted && unsafe { libc::kill(r.pid as i32, 0) } != 0)) {
                    return;
                }
                let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                let n = unsafe { libc::poll(&mut p, 1, 100) };
                if n == 0 || (n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted) {
                    if !ended {
                        r.inner.lock().unwrap().screen.tick();
                    }
                    continue;
                }
                let got = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if got > 0 {
                    if !ended {
                        r.output(&buf[..got as usize]);
                    }
                    continue;
                }
                if got < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                // Its program and everything it started closed the terminal:
                // one taken over ends here, one started here when it is waited for.
                if r.adopted {
                    h.end(&r, None);
                }
                return;
            }
        });
        *s.reader.lock().unwrap() = Some(reader);
    }

    /// `attach`: the session sized to the viewer, which gets the answer
    /// and its screen drawn, then everything it writes.
    fn attach(&self, req: &Value, mut conn: UnixStream) -> anyhow::Result<(Arc<Session>, u64)> {
        let s = self.get(req["id"].as_str().unwrap_or(""))?;
        if let (Some(c), Some(r)) = (req["cols"].as_u64(), req["rows"].as_u64()) {
            s.resize(c as u16, r as u16);
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<Frame>(4096);
        let vid = self.viewer_ids.fetch_add(1, Ordering::SeqCst);
        {
            let mut i = s.inner.lock().unwrap();
            i.screen.tick();
            let _ = tx.try_send((JSON, json!({"ok": true, "viewer": vid}).to_string().into_bytes()));
            let _ = tx.try_send((DATA, i.screen.redraw(VIEWER_HISTORY)));
            i.viewers.push((vid, tx));
        }
        // Its own thread writes to the viewer: one slow to read holds up no one.
        std::thread::spawn(move || {
            while let Ok((k, b)) = rx.recv() {
                if super::write_frame(&mut conn, k, &b).is_err() || k == EXIT {
                    break;
                }
            }
            let _ = conn.shutdown(std::net::Shutdown::Both);
        });
        Ok((s, vid))
    }

    /// Hands every session to the host asking (a new one): their screens
    /// and PTYs. A two-step commit: the new host says it has them all ("k"),
    /// in time; this host acks that ("A") and from then on is done: it ends
    /// and their programs go on there. The new host adopts them only once it
    /// has the ack. If anything fails before the ack, this host keeps them.
    fn hand_over(self: &Arc<Self>, s: &UnixStream, req: &Value) {
        let all: Vec<Arc<Session>> = {
            let m = self.sessions.lock().unwrap();
            if self.handing.swap(true, Ordering::SeqCst) {
                return;
            }
            m.values().cloned().collect()
        };
        // Readers paused, so nothing the programs write is lost meanwhile.
        for x in &all {
            x.pause.store(true, Ordering::SeqCst);
        }
        for x in &all {
            if let Some(r) = x.reader.lock().unwrap().take() {
                let _ = r.join();
            }
        }
        let wait = req["wait_ms"].as_u64().map(|m| Duration::from_millis(m.clamp(100, 5000))).unwrap_or(HANDOVER_WAIT);
        if self.offer(s, &all, wait) {
            self.handed_over.store(true, Ordering::SeqCst);
            let gone: Vec<Arc<Session>> = self.sessions.lock().unwrap().drain().map(|(_, v)| v).collect();
            for x in gone {
                // Its viewers attach again, to the new host.
                x.inner.lock().unwrap().viewers.clear();
                x.close();
            }
            self.closing.store(true, Ordering::SeqCst);
            self.handover_done.store(true, Ordering::SeqCst);
            return;
        }
        tracing::warn!("pty host: the new host did not take the sessions over; keeping them");
        std::thread::sleep(Duration::from_millis(req["linger_ms"].as_u64().unwrap_or(0).min(2000)));
        let _ = s.shutdown(std::net::Shutdown::Both);
        for x in &all {
            x.pause.store(false, Ordering::SeqCst);
            if !x.stop.load(Ordering::SeqCst) {
                self.read(x);
            }
        }
        self.handing.store(false, Ordering::SeqCst);
    }

    /// Sends the sessions' screens and PTYs; true once the new host said it
    /// has them all ("k") within `wait` and this host's ack went out. A "k"
    /// later than that is not read, so never acked.
    fn offer(&self, s: &UnixStream, all: &[Arc<Session>], wait: Duration) -> bool {
        let list: Vec<Value> = all
            .iter()
            .map(|x| {
                let mut i = x.inner.lock().unwrap();
                i.screen.tick();
                json!({"id": x.id, "pid": x.pid, "cols": i.size.0, "rows": i.size.1, "screen": String::from_utf8_lossy(&i.screen.redraw(HANDOVER_HISTORY))})
            })
            .collect();
        let Ok(mut w) = s.try_clone() else { return false };
        if super::write_frame(&mut w, JSON, json!({"sessions": list}).to_string().as_bytes()).is_err() {
            return false;
        }
        if all.iter().any(|x| super::send_fd(s, x.fd.as_raw_fd()).is_err()) {
            return false;
        }
        let deadline = Instant::now() + wait;
        let mut b = [0u8; 1];
        let _ = s.set_read_timeout(Some(wait));
        let mut r = s;
        let k = matches!(std::io::Read::read(&mut r, &mut b), Ok(1)) && b[0] == b'k' && Instant::now() < deadline;
        // A failed ack never reaches the new host, which then adopts
        // nothing: this host keeps them. Sent, this host is committed.
        k && std::io::Write::write_all(&mut r, b"A").is_ok()
    }

    /// Asks the running host for its sessions and adopts them: everything
    /// arrives, it says "k", and adopts only once the old host acked that.
    fn take_over(self: &Arc<Self>, t: Timings) -> anyhow::Result<()> {
        let mut c = super::Client::connect(&self.dir)?;
        let s = c.s.try_clone()?;
        let mut req = json!({"op": "handover"});
        if let Some(w) = t.old_wait {
            req["wait_ms"] = json!(w.as_millis() as u64);
            req["linger_ms"] = json!(t.old_linger.as_millis() as u64);
        }
        super::write_frame(&mut c.s, JSON, req.to_string().as_bytes())?;
        let (k, p) = super::read_frame(&mut c.s)?;
        if k != JSON {
            bail!("unexpected answer to a handover");
        }
        let v: Value = serde_json::from_slice(&p)?;
        let list: Vec<Value> = v["sessions"].as_array().cloned().unwrap_or_default();
        let mut fds = vec![];
        for _ in &list {
            fds.push(super::recv_fd(&s)?);
        }
        std::thread::sleep(t.k_delay);
        // Has them all; adopted once the old host acks (it lets go then).
        std::io::Write::write_all(&mut c.s, b"k")?;
        c.s.set_read_timeout(Some(ACK_WAIT))?;
        let mut a = [0u8; 1];
        if !matches!(std::io::Read::read(&mut c.s, &mut a), Ok(1)) || a[0] != b'A' {
            bail!("the old host did not ack the handover: it keeps its sessions");
        }
        for (x, fd) in list.iter().zip(fds) {
            let (cols, rows) = (x["cols"].as_u64().unwrap_or(100) as u16, x["rows"].as_u64().unwrap_or(40) as u16);
            let mut screen = Screen::new(cols, rows);
            screen.feed(x["screen"].as_str().unwrap_or("").as_bytes());
            let id = x["id"].as_str().unwrap_or("").to_string();
            let sess = self.add(id.clone(), x["pid"].as_u64().unwrap_or(0) as u32, fd, None, screen, (cols, rows), true);
            self.sessions.lock().unwrap().insert(id, sess);
        }
        Ok(())
    }
}

/// A viewer's keys and size changes, until it goes.
fn view(s: &Session, mut c: UnixStream, vid: u64) {
    while let Ok((k, b)) = super::read_frame(&mut c) {
        match k {
            DATA if !super::is_reply(&b) => {
                s.send(b);
            }
            SIZE if b.len() == 4 => s.resize(u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]])),
            _ => {}
        }
    }
    s.inner.lock().unwrap().viewers.retain(|(v, _)| *v != vid);
}

/// Ends a session's process: hang up, then kill what is left.
fn kill(pid: u32) {
    if pid == 0 {
        return;
    }
    let pid = pid as i32;
    unsafe {
        libc::kill(-pid, libc::SIGHUP);
        libc::kill(pid, libc::SIGHUP);
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        unsafe {
            if libc::kill(pid, 0) == 0 {
                libc::kill(-pid, libc::SIGKILL);
                libc::kill(pid, libc::SIGKILL);
            }
        }
    });
}

fn dup(fd: RawFd) -> anyhow::Result<OwnedFd> {
    let d = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if d < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(d) })
}

fn write_all(fd: RawFd, mut b: &[u8]) -> std::io::Result<()> {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        b = &b[n as usize..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Client, DATA, EXIT, SIZE, call, call_running, read_frame, restart, size_payload, write_frame};
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = crate::test_dir().join(format!("awak-pty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A shell that answers each line it reads: "got:<line>", or its size.
    const ECHO: &str = "stty -echo; echo ready; while IFS= read -r l; do if [ \"$l\" = size ]; then echo \"size:$(stty size)\"; else echo \"got:$l\"; fi; done";

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn screen(d: &std::path::Path, id: &str) -> String {
        call_running(d, json!({"op": "capture", "id": id, "lines": 100})).and_then(|v| v["text"].as_str().map(String::from)).unwrap_or_default()
    }

    fn spawn(d: &std::path::Path, id: &str) {
        call(d, json!({"op": "spawn", "id": id, "cwd": d, "cmd": ["/bin/sh", "-c", ECHO], "cols": 80, "rows": 24})).unwrap();
        until("the shell", || screen(d, id).contains("ready"));
    }

    /// A viewer: attached, then reads what it is sent into `out`.
    fn viewer(d: &std::path::Path, id: &str, cols: u16, rows: u16) -> (std::os::unix::net::UnixStream, std::sync::Arc<std::sync::Mutex<Vec<u8>>>) {
        let mut c = Client::connect(d).unwrap();
        c.call(&json!({"op": "attach", "id": id, "cols": cols, "rows": rows})).unwrap();
        let s = c.stream();
        let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (mut r, o) = (s.try_clone().unwrap(), out.clone());
        r.set_read_timeout(None).unwrap();
        std::thread::spawn(move || {
            while let Ok((k, b)) = read_frame(&mut r) {
                if k == DATA || k == EXIT {
                    o.lock().unwrap().extend_from_slice(if k == EXIT { b"<exit>" } else { &b });
                }
            }
        });
        (s, out)
    }

    fn seen(o: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>) -> String {
        String::from_utf8_lossy(&o.lock().unwrap()).into_owned()
    }

    #[test]
    fn sessions_write_capture_resize_and_viewers() {
        let d = dir("basic");
        spawn(&d, "s1");
        assert_eq!(call(&d, json!({"op": "spawn", "id": "s1", "cmd": ["/bin/true"]})).unwrap()["existed"], true, "a running session is not started twice");
        call(&d, json!({"op": "write", "id": "s1", "text": "hello\r"})).unwrap();
        until("hello echoed", || screen(&d, "s1").contains("got:hello"));
        call(&d, json!({"op": "resize", "id": "s1", "cols": 100, "rows": 30})).unwrap();
        call(&d, json!({"op": "write", "id": "s1", "text": "size", "keys": ["Enter"]})).unwrap();
        until("the new size", || screen(&d, "s1").contains("size:30 100"));
        // Two viewers: each gets the screen drawn first, then the same output.
        let (mut a, oa) = viewer(&d, "s1", 100, 30);
        let (b, ob) = viewer(&d, "s1", 100, 30);
        until("both drawn", || seen(&oa).contains("got:hello") && seen(&ob).contains("got:hello"));
        write_frame(&mut a, DATA, b"from-a\r").unwrap();
        until("both see a's line", || seen(&oa).contains("got:from-a") && seen(&ob).contains("got:from-a"));
        // A viewer's answer to a terminal query is not typed in.
        write_frame(&mut a, DATA, b"\x1b[5;1R").unwrap();
        write_frame(&mut a, SIZE, &size_payload(90, 20)).unwrap();
        write_frame(&mut a, DATA, b"size\r").unwrap();
        until("a's size", || screen(&d, "s1").contains("size:20 90"));
        assert!(!screen(&d, "s1").contains("5;1R"));
        assert_eq!(call(&d, json!({"op": "list"})).unwrap()["sessions"][0]["viewers"], 2);
        // Viewers go; the session goes on.
        a.shutdown(std::net::Shutdown::Both).unwrap();
        b.shutdown(std::net::Shutdown::Both).unwrap();
        until("viewers gone", || call(&d, json!({"op": "list"})).unwrap()["sessions"][0]["viewers"] == 0);
        call(&d, json!({"op": "write", "id": "s1", "text": "still\r"})).unwrap();
        until("still running", || screen(&d, "s1").contains("got:still"));
        // A viewer that comes later sees the scrollback too.
        let (_c, oc) = viewer(&d, "s1", 90, 20);
        until("redrawn", || seen(&oc).contains("got:hello") && seen(&oc).contains("got:still"));
        // Killed: gone at once, its viewer told; the host ends when empty.
        call(&d, json!({"op": "kill", "id": "s1"})).unwrap();
        assert_eq!(call_running(&d, json!({"op": "alive", "id": "s1"})).unwrap()["alive"], false);
        until("viewer told", || seen(&oc).ends_with("<exit>"));
        until("host ended", || Client::connect(&d).is_err());
        assert!(!super::super::socket(&d).exists(), "its socket removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_exit_status_is_kept_and_the_socket_is_private() {
        let d = dir("exit");
        spawn(&d, "keep");
        call(&d, json!({"op": "spawn", "id": "x", "cmd": ["/bin/sh", "-c", "exit 3"]})).unwrap();
        until("exited", || call_running(&d, json!({"op": "alive", "id": "x"})).unwrap()["alive"] == false);
        assert_eq!(call_running(&d, json!({"op": "alive", "id": "x"})).unwrap()["status"], 3);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(super::super::socket(&d)).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(call(&d, json!({"op": "write", "id": "nope", "text": "x"})).is_err());
        call(&d, json!({"op": "kill", "id": "keep"})).unwrap();
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A new host takes the sessions over: same process, same screen, and
    /// a viewer of the old host can attach again.
    #[test]
    fn a_host_restart_keeps_its_sessions() {
        let d = dir("restart");
        spawn(&d, "r1");
        call(&d, json!({"op": "write", "id": "r1", "text": "before\r"})).unwrap();
        until("before", || screen(&d, "r1").contains("got:before"));
        let pid = call(&d, json!({"op": "alive", "id": "r1"})).unwrap()["pid"].clone();
        let old = call(&d, json!({"op": "hello"})).unwrap()["host"].clone();
        let (_v, ov) = viewer(&d, "r1", 80, 24);
        restart(&d).unwrap();
        let new = call(&d, json!({"op": "hello"})).unwrap();
        assert_ne!(new["host"], old, "another host answers");
        assert_eq!(call(&d, json!({"op": "alive", "id": "r1"})).unwrap()["pid"], pid, "the same process");
        assert!(screen(&d, "r1").contains("got:before"), "its screen came along");
        call(&d, json!({"op": "write", "id": "r1", "text": "after\r"})).unwrap();
        until("after", || screen(&d, "r1").contains("got:after"));
        until("the old viewer let go", || !seen(&ov).is_empty());
        call(&d, json!({"op": "kill", "id": "r1"})).unwrap();
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn live(d: &std::path::Path) -> u64 {
        call(d, json!({"op": "hello"})).unwrap()["live"].as_u64().unwrap()
    }

    /// Sessions that end (killed, with a viewer or not, or by themselves)
    /// are freed: their threads, PTY and screen. One stays running.
    #[test]
    fn ended_sessions_are_freed() {
        let d = dir("leak");
        spawn(&d, "keep");
        assert_eq!(live(&d), 1);
        for i in 0..6 {
            let id = format!("gone{i}");
            spawn(&d, &id);
            let v = (i % 2 == 0).then(|| viewer(&d, &id, 80, 24));
            call(&d, json!({"op": "write", "id": id, "text": "x\r"})).unwrap();
            call(&d, json!({"op": "kill", "id": id})).unwrap();
            if let Some((_s, o)) = v {
                until("the viewer told", || seen(&o).ends_with("<exit>"));
            }
        }
        call(&d, json!({"op": "spawn", "id": "quits", "cmd": ["/bin/sh", "-c", "echo bye"]})).unwrap();
        until("quits ended", || call_running(&d, json!({"op": "alive", "id": "quits"})).unwrap()["alive"] == false);
        until("all but one freed", || live(&d) == 1);
        call(&d, json!({"op": "write", "id": "keep", "text": "still\r"})).unwrap();
        until("the one left runs", || screen(&d, "keep").contains("got:still"));
        call(&d, json!({"op": "kill", "id": "keep"})).unwrap();
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A killed session's program can finish: what it still writes is read
    /// (and dropped), so it is not stuck on a full terminal, and it is gone
    /// and freed soon after. One that writes without end too.
    #[test]
    fn a_killed_session_that_writes_can_end() {
        let d = dir("drain");
        spawn(&d, "keep");
        let done = d.join("done");
        let last = format!("trap 'i=0; while [ $i -lt 3000 ]; do printf %01000d 7; i=$((i+1)); done; : > {}; exit' HUP; echo ready; while :; do sleep 0.05; done", done.display());
        let pid = |id: &str, sh: &str| call(&d, json!({"op": "spawn", "id": id, "cmd": ["/bin/bash", "-c", sh]})).unwrap()["pid"].as_i64().unwrap() as i32;
        let (a, b) = (pid("last", &last), pid("flood", "trap '' HUP; echo ready; while :; do printf %01000d 7; done"));
        until("ready", || screen(&d, "last").contains("ready"));
        for id in ["last", "flood"] {
            call(&d, json!({"op": "kill", "id": id})).unwrap();
        }
        until("both gone", || [a, b].iter().all(|p| unsafe { libc::kill(*p, 0) } != 0));
        assert!(done.exists(), "it wrote its last and ended by itself");
        until("freed", || live(&d) == 1);
        call(&d, json!({"op": "kill", "id": "keep"})).unwrap();
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A new host that fails partway through a takeover (gone after the
    /// list, or after its PTYs without saying "k"): the old host keeps its
    /// sessions running and goes on.
    #[test]
    fn a_failed_takeover_keeps_the_sessions() {
        let d = dir("failover");
        spawn(&d, "f1");
        for (n, take_fds) in [(1, false), (2, true)] {
            let mut c = Client::connect(&d).unwrap();
            write_frame(&mut c.s, super::super::JSON, json!({"op": "handover"}).to_string().as_bytes()).unwrap();
            let (_, p) = read_frame(&mut c.s).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&p).unwrap();
            assert_eq!(v["sessions"][0]["id"], "f1");
            if take_fds {
                let fd = super::super::recv_fd(&c.s).unwrap();
                drop(fd);
            }
            drop(c);
            call(&d, json!({"op": "write", "id": "f1", "text": format!("after{n}\r")})).unwrap();
            until("still running in the old host", || screen(&d, "f1").contains(&format!("got:after{n}")));
        }
        spawn(&d, "f2");
        assert_eq!(call(&d, json!({"op": "list"})).unwrap()["sessions"].as_array().unwrap().len(), 2, "and it takes new ones");
        for id in ["f1", "f2"] {
            call(&d, json!({"op": "kill", "id": id})).unwrap();
        }
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A "k" that arrives after the old host stopped waiting (while it still
    /// has the connection open): the old host does not ack it and keeps its
    /// sessions with one reader each; the new host adopts nothing and ends.
    #[test]
    fn a_late_k_is_not_acked() {
        let d = dir("lateack");
        spawn(&d, "a1");
        let old = call(&d, json!({"op": "hello"})).unwrap()["host"].clone();
        let (_v, o) = viewer(&d, "a1", 80, 24);
        let t = super::Timings { k_delay: Duration::from_millis(700), old_wait: Some(Duration::from_millis(300)), old_linger: Duration::from_millis(1500) };
        let e = super::run_with(&d, true, t).unwrap_err().to_string();
        assert!(e.contains("did not ack"), "its k was sent, then no ack came: {e}");
        assert_eq!(call(&d, json!({"op": "hello"})).unwrap()["host"], old, "the old host still serves");
        // One reader: every line reaches the old host's viewer and screen.
        for i in 0..20 {
            call(&d, json!({"op": "write", "id": "a1", "text": format!("l{i}\r")})).unwrap();
        }
        until("all lines seen", || (0..20).all(|i| seen(&o).contains(&format!("got:l{i}\r"))));
        until("all lines on screen", || (0..20).all(|i| screen(&d, "a1").contains(&format!("got:l{i}\n"))));
        assert_eq!(live(&d), 1, "nothing adopted twice");
        call(&d, json!({"op": "kill", "id": "a1"})).unwrap();
        until("host ended", || Client::connect(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
